use super::{wrap_hresult, ComPtr, Display};
use hbb_common::log;
use std::{
    ffi::c_void,
    io, mem, ptr,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
use winapi::{
    shared::{
        dxgi1_6::{IDXGIOutput6, IID_IDXGIOutput6, DXGI_OUTPUT_DESC1},
        dxgitype::{DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_MODE_ROTATION_IDENTITY},
        minwindef::{FARPROC, HMODULE},
    },
    um::{
        d3d11::ID3D11Device,
        libloaderapi::{FreeLibrary, GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
    },
};
use windows::{
    core::{IInspectable, Interface, RuntimeName, GUID, HRESULT},
    Foundation::{TimeSpan, TypedEventHandler},
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
            GraphicsCaptureSession, IDirect3D11CaptureFramePoolStatics2, IGraphicsCaptureSession5,
            IGraphicsCaptureSessionStatics,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Graphics::{
            Direct3D11::{ID3D11Device as WinDevice, ID3D11Texture2D},
            Dxgi::IDXGIDevice,
            Gdi::HMONITOR,
        },
        System::WinRT::{
            Direct3D11::IDirect3DDxgiInterfaceAccess,
            Graphics::Capture::IGraphicsCaptureItemInterop,
        },
    },
};

const FRAME_BUFFERS: i32 = 3;
const CHECK_OUTPUT_INTERVAL: Duration = Duration::from_secs(1);

struct SystemLibrary(HMODULE);

impl SystemLibrary {
    fn open(name: &str) -> io::Result<Self> {
        let name: Vec<_> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let handle =
            unsafe { LoadLibraryExW(name.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    fn proc(&self, name: &[u8]) -> io::Result<FARPROC> {
        let name = std::ffi::CStr::from_bytes_with_nul(name)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let proc = unsafe { GetProcAddress(self.0, name.as_ptr()) };
        if proc.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(proc)
    }
}

impl Drop for SystemLibrary {
    fn drop(&mut self) {
        if unsafe { FreeLibrary(self.0) } == 0 {
            log::debug!("释放 WGC 系统库失败: {}", io::Error::last_os_error());
        }
    }
}

type RoInitialize = unsafe extern "system" fn(i32) -> HRESULT;
type RoUninitialize = unsafe extern "system" fn();
type WindowsCreateString = unsafe extern "system" fn(*const u16, u32, *mut *mut c_void) -> HRESULT;
type WindowsDeleteString = unsafe extern "system" fn(*mut c_void) -> HRESULT;
type RoGetActivationFactory =
    unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
type CreateDirect3DDevice = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;

// Resolve the WinRT entry points only when selecting WGC. Older Windows must
// still be able to load the executable and use Desktop Duplication or GDI.
struct WinRt {
    uninitialize: RoUninitialize,
    create_string: WindowsCreateString,
    delete_string: WindowsDeleteString,
    get_factory: RoGetActivationFactory,
    create_device: CreateDirect3DDevice,
    _combase: SystemLibrary,
    _d3d11: SystemLibrary,
}

impl WinRt {
    fn new() -> io::Result<Self> {
        let combase = SystemLibrary::open("combase.dll")?;
        let d3d11 = SystemLibrary::open("d3d11.dll")?;
        let initialize: RoInitialize = unsafe { mem::transmute(combase.proc(b"RoInitialize\0")?) };
        let uninitialize = unsafe { mem::transmute(combase.proc(b"RoUninitialize\0")?) };
        let create_string = unsafe { mem::transmute(combase.proc(b"WindowsCreateString\0")?) };
        let delete_string = unsafe { mem::transmute(combase.proc(b"WindowsDeleteString\0")?) };
        let get_factory = unsafe { mem::transmute(combase.proc(b"RoGetActivationFactory\0")?) };
        let create_device =
            unsafe { mem::transmute(d3d11.proc(b"CreateDirect3D11DeviceFromDXGIDevice\0")?) };
        // RO_INIT_MULTITHREADED. S_FALSE still requires a matching RoUninitialize.
        unsafe { initialize(1) }
            .ok()
            .map_err(|error| capture_error("RoInitialize", error))?;
        Ok(Self {
            uninitialize,
            create_string,
            delete_string,
            get_factory,
            create_device,
            _combase: combase,
            _d3d11: d3d11,
        })
    }

    unsafe fn factory<C: RuntimeName, T: Interface>(&self) -> io::Result<T> {
        let name: Vec<_> = C::NAME.encode_utf16().collect();
        let mut string = ptr::null_mut();
        (self.create_string)(name.as_ptr(), name.len() as u32, &mut string)
            .ok()
            .map_err(|error| capture_error("WindowsCreateString", error))?;
        let mut factory = ptr::null_mut();
        let result = (self.get_factory)(string, &T::IID, &mut factory);
        if let Err(error) = (self.delete_string)(string).ok() {
            log::debug!("释放 WGC WinRT 类名失败: {error}");
        }
        result.ok().map_err(|error| capture_error(C::NAME, error))?;
        interface_from_result(factory, C::NAME)
    }
}

impl Drop for WinRt {
    fn drop(&mut self) {
        unsafe { (self.uninitialize)() };
    }
}

#[derive(Default)]
struct FrameSignal {
    pending: bool,
    closed: bool,
}

type Notify = Arc<(Mutex<FrameSignal>, Condvar)>;

pub(super) struct Capture {
    frames: FramePool,
    output: ComPtr<IDXGIOutput6>,
    last_output_check: Instant,
}

struct FramePool {
    texture: Option<ID3D11Texture2D>,
    held_frame: Option<Direct3D11CaptureFrame>,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    item: GraphicsCaptureItem,
    frame_token: Option<i64>,
    closed_token: Option<i64>,
    notify: Notify,
    size: SizeInt32,
    last_timestamp: Option<i64>,
    _apartment: WinRt,
}

impl Capture {
    pub(super) unsafe fn new(
        display: &Display,
        device: *mut ID3D11Device,
    ) -> io::Result<Option<Self>> {
        let mut output = ptr::null_mut();
        if (*display.inner.0).QueryInterface(&IID_IDXGIOutput6, &mut output) < 0 {
            return Ok(None);
        }
        let output = ComPtr(output.cast::<IDXGIOutput6>());
        let expected_size = SizeInt32 {
            Width: display.width(),
            Height: display.height(),
        };
        if !output_supports_capture(&output, expected_size)? {
            return Ok(None);
        }
        let apartment = WinRt::new()?;
        let statics: IGraphicsCaptureSessionStatics =
            apartment.factory::<GraphicsCaptureSession, _>()?;
        let mut supported = false;
        (statics.vtable().IsSupported)(statics.as_raw(), &mut supported)
            .ok()
            .map_err(|error| capture_error("IsSupported", error))?;
        if !supported {
            return Ok(None);
        }
        let factory: IGraphicsCaptureItemInterop = apartment.factory::<GraphicsCaptureItem, _>()?;
        let item: GraphicsCaptureItem = factory
            .CreateForMonitor(HMONITOR(display.hmonitor().cast()))
            .map_err(|error| capture_error("CreateForMonitor", error))?;
        let size = item
            .Size()
            .map_err(|error| capture_error("GraphicsCaptureItem.Size", error))?;
        if size != expected_size {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "WGC 捕获对象的尺寸与显示器不一致",
            ));
        }
        Ok(Some(Self {
            frames: FramePool::new(apartment, item, device, size)?,
            output,
            last_output_check: Instant::now(),
        }))
    }

    pub(super) fn frame(&mut self, timeout: Duration) -> io::Result<(*mut c_void, usize)> {
        if self.last_output_check.elapsed() >= CHECK_OUTPUT_INTERVAL {
            self.last_output_check = Instant::now();
            if !output_supports_capture(&self.output, self.frames.size)? {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "WGC 显示器的尺寸、旋转或色彩模式已变化",
                ));
            }
        }
        self.frames.frame(timeout)
    }
}

impl FramePool {
    unsafe fn new(
        apartment: WinRt,
        item: GraphicsCaptureItem,
        device: *mut ID3D11Device,
        size: SizeInt32,
    ) -> io::Result<Self> {
        let raw_device = device.cast::<c_void>();
        let device = WinDevice::from_raw_borrowed(&raw_device)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "WGC 缺少 D3D11 设备"))?;
        let dxgi_device: IDXGIDevice = device
            .cast()
            .map_err(|error| capture_error("IDXGIDevice", error))?;
        let mut interop = ptr::null_mut();
        (apartment.create_device)(dxgi_device.as_raw(), &mut interop)
            .ok()
            .map_err(|error| capture_error("CreateDirect3D11DeviceFromDXGIDevice", error))?;
        let interop: IDirect3DDevice =
            interface_from_result::<IInspectable>(interop, "CreateDirect3D11DeviceFromDXGIDevice")?
                .cast()
                .map_err(|error| capture_error("IDirect3DDevice", error))?;
        let statics: IDirect3D11CaptureFramePoolStatics2 =
            apartment.factory::<Direct3D11CaptureFramePool, _>()?;
        let mut pool = ptr::null_mut();
        (statics.vtable().CreateFreeThreaded)(
            statics.as_raw(),
            interop.as_raw(),
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            FRAME_BUFFERS,
            size,
            &mut pool,
        )
        .ok()
        .map_err(|error| capture_error("CreateFreeThreaded", error))?;
        let pool: Direct3D11CaptureFramePool = interface_from_result(pool, "CreateFreeThreaded")?;
        let session = pool
            .CreateCaptureSession(&item)
            .map_err(|error| capture_error("CreateCaptureSession", error))?;
        let mut capture = Self {
            texture: None,
            held_frame: None,
            pool,
            session,
            item,
            frame_token: None,
            closed_token: None,
            notify: Notify::default(),
            size,
            last_timestamp: None,
            _apartment: apartment,
        };
        capture.start()?;
        Ok(capture)
    }

    fn start(&mut self) -> io::Result<()> {
        self.session
            .SetIsCursorCaptureEnabled(false)
            .map_err(|error| capture_error("IsCursorCaptureEnabled", error))?;
        if self.session.cast::<IGraphicsCaptureSession5>().is_ok() {
            self.session
                .SetMinUpdateInterval(TimeSpan { Duration: 0 })
                .map_err(|error| capture_error("MinUpdateInterval", error))?;
        }
        let notify = self.notify.clone();
        self.frame_token = Some(
            self.pool
                .FrameArrived(&TypedEventHandler::new(move |_, _| {
                    notify.0.lock().unwrap().pending = true;
                    notify.1.notify_one();
                    Ok(())
                }))
                .map_err(|error| capture_error("FrameArrived", error))?,
        );
        let notify = self.notify.clone();
        self.closed_token = Some(
            self.item
                .Closed(&TypedEventHandler::new(move |_, _| {
                    notify.0.lock().unwrap().closed = true;
                    notify.1.notify_one();
                    Ok(())
                }))
                .map_err(|error| capture_error("GraphicsCaptureItem.Closed", error))?,
        );
        self.session
            .StartCapture()
            .map_err(|error| capture_error("StartCapture", error))
    }

    fn next(&self) -> io::Result<Option<Direct3D11CaptureFrame>> {
        let mut frame = ptr::null_mut();
        unsafe {
            (self.pool.vtable().TryGetNextFrame)(self.pool.as_raw(), &mut frame)
                .ok()
                .map_err(|error| capture_error("TryGetNextFrame", error))?;
            // WinRT returns a null interface with S_OK when the pool is empty.
            Ok((!frame.is_null()).then(|| Direct3D11CaptureFrame::from_raw(frame)))
        }
    }

    fn wait_for_frame(&self, deadline: Instant) -> io::Result<bool> {
        let signal = self.notify.0.lock().unwrap();
        let (mut signal, _) = self
            .notify
            .1
            .wait_timeout_while(
                signal,
                deadline.saturating_duration_since(Instant::now()),
                |signal| !signal.pending && !signal.closed,
            )
            .unwrap();
        if signal.closed {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "WGC 捕获对象已关闭",
            ));
        }
        Ok(mem::take(&mut signal.pending))
    }

    fn frame(&mut self, timeout: Duration) -> io::Result<(*mut c_void, usize)> {
        self.texture = None;
        self.held_frame = None;
        let deadline = Instant::now() + timeout;
        let mut newest = loop {
            {
                let mut signal = self.notify.0.lock().unwrap();
                if signal.closed {
                    return Err(io::Error::new(
                        io::ErrorKind::ConnectionReset,
                        "WGC 捕获对象已关闭",
                    ));
                }
                signal.pending = false;
            }
            if let Some(frame) = self.next()? {
                break frame;
            }
            if Instant::now() >= deadline || !self.wait_for_frame(deadline)? {
                return Err(io::ErrorKind::WouldBlock.into());
            }
        };
        for _ in 1..FRAME_BUFFERS {
            let Some(frame) = self.next()? else {
                break;
            };
            newest = frame;
        }
        let size = newest
            .ContentSize()
            .map_err(|error| capture_error("ContentSize", error))?;
        if size != self.size {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "WGC 捕获尺寸已改变",
            ));
        }
        let timestamp = newest
            .SystemRelativeTime()
            .map_err(|error| capture_error("SystemRelativeTime", error))?
            .Duration;
        if self.last_timestamp.is_some_and(|last| timestamp <= last) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let surface = newest
            .Surface()
            .and_then(|surface| surface.cast::<IDirect3DDxgiInterfaceAccess>())
            .map_err(|error| capture_error("IDirect3DDxgiInterfaceAccess", error))?;
        let texture: ID3D11Texture2D = unsafe { surface.GetInterface() }
            .map_err(|error| capture_error("ID3D11Texture2D", error))?;
        let raw = texture.as_raw();
        self.held_frame = Some(newest);
        self.texture = Some(texture);
        self.last_timestamp = Some(timestamp);
        Ok((raw, 0))
    }
}

impl Drop for FramePool {
    fn drop(&mut self) {
        self.texture = None;
        self.held_frame = None;
        if let Some(token) = self.frame_token {
            if let Err(error) = self.pool.RemoveFrameArrived(token) {
                log::debug!("注销 WGC 帧通知失败: {error}");
            }
        }
        if let Some(token) = self.closed_token {
            if let Err(error) = self.item.RemoveClosed(token) {
                log::debug!("注销 WGC 关闭通知失败: {error}");
            }
        }
        if let Err(error) = self.session.Close() {
            log::debug!("关闭 WGC 会话失败: {error}");
        }
        if let Err(error) = self.pool.Close() {
            log::debug!("关闭 WGC 帧池失败: {error}");
        }
    }
}

fn output_supports_capture(output: &ComPtr<IDXGIOutput6>, size: SizeInt32) -> io::Result<bool> {
    if output.is_null() {
        return Ok(false);
    }
    let mut desc = mem::MaybeUninit::<DXGI_OUTPUT_DESC1>::uninit();
    unsafe {
        wrap_hresult((*output.0).GetDesc1(desc.as_mut_ptr()))?;
        let desc = desc.assume_init();
        let rect = desc.DesktopCoordinates;
        Ok(desc.AttachedToDesktop != 0
            && desc.Rotation == DXGI_MODE_ROTATION_IDENTITY
            && desc.BitsPerColor == 8
            && rect.right - rect.left == size.Width
            && rect.bottom - rect.top == size.Height
            && desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709)
    }
}

fn capture_error(operation: &str, error: windows::core::Error) -> io::Error {
    io::Error::new(
        io::ErrorKind::ConnectionReset,
        format!("WGC {operation}: {error}"),
    )
}

unsafe fn interface_from_result<T: Interface>(raw: *mut c_void, operation: &str) -> io::Result<T> {
    if raw.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionReset,
            format!("WGC {operation} 未返回接口"),
        ));
    }
    Ok(T::from_raw(raw))
}
