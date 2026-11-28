use hbb_common::{
    anyhow::{bail, ensure},
    ResultType,
};
use hwcodec::{common::DataFormat, vram::FeatureContext};
use scrap::{
    codec::{Encoder, EncoderCfg, BR_BALANCED},
    vram::{Driver, VRamEncoderConfig},
    AdapterDevice,
};
use std::{ffi::c_void, mem, ptr};
use winapi::{
    shared::{
        dxgi::{CreateDXGIFactory1, IDXGIFactory1},
        dxgiformat::DXGI_FORMAT_B8G8R8A8_UNORM,
        dxgitype::DXGI_SAMPLE_DESC,
        winerror::DXGI_ERROR_NOT_FOUND,
    },
    um::{d3d11::*, d3dcommon::D3D_DRIVER_TYPE_UNKNOWN, unknwnbase::IUnknown},
    Interface,
};

struct Com<T>(*mut T);

impl<T> Drop for Com<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { (*(self.0 as *mut IUnknown)).Release() };
        }
    }
}

pub struct OffscreenGpu {
    texture: Com<ID3D11Texture2D>,
    context: Com<ID3D11DeviceContext>,
    device: Com<ID3D11Device>,
    luid: i64,
    bgra: Vec<u8>,
    width: usize,
    height: usize,
}

pub struct BgraSource {
    texture: Com<ID3D11Texture2D>,
}

impl OffscreenGpu {
    pub fn new(width: usize, height: usize) -> ResultType<Self> {
        unsafe {
            let mut factory = Com(ptr::null_mut::<IDXGIFactory1>());
            let status = CreateDXGIFactory1(
                &IDXGIFactory1::uuidof(),
                (&mut factory.0 as *mut *mut IDXGIFactory1).cast(),
            );
            ensure!(status == 0, "create DXGI factory: {status:#x}");
            for index in 0.. {
                let mut adapter = Com(ptr::null_mut());
                let status = (*factory.0).EnumAdapters1(index, &mut adapter.0);
                if status == DXGI_ERROR_NOT_FOUND {
                    break;
                }
                ensure!(status == 0, "enumerate DXGI adapters: {status:#x}");
                let mut desc = mem::zeroed();
                ensure!((*adapter.0).GetDesc1(&mut desc) == 0, "read DXGI adapter");
                if desc.VendorId != 0x10de {
                    continue;
                }
                let luid =
                    ((desc.AdapterLuid.HighPart as i64) << 32) | desc.AdapterLuid.LowPart as i64;
                let mut device = Com(ptr::null_mut());
                let mut context = Com(ptr::null_mut());
                let status = D3D11CreateDevice(
                    adapter.0 as _,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    ptr::null_mut(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                    ptr::null_mut(),
                    0,
                    D3D11_SDK_VERSION,
                    &mut device.0,
                    ptr::null_mut(),
                    &mut context.0,
                );
                ensure!(status == 0, "create D3D11 device: {status:#x}");
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: width as _,
                    Height: height as _,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET,
                    CPUAccessFlags: 0,
                    MiscFlags: D3D11_RESOURCE_MISC_SHARED,
                };
                let mut texture = Com(ptr::null_mut());
                let status = (*device.0).CreateTexture2D(&desc, ptr::null(), &mut texture.0);
                ensure!(status == 0, "create offscreen texture: {status:#x}");
                return Ok(Self {
                    texture,
                    context,
                    device,
                    luid,
                    width,
                    height,
                    bgra: vec![255; width * height * 4],
                });
            }
        }
        bail!("no NVIDIA D3D11 adapter")
    }

    pub fn encoder(&self, hevc: bool) -> ResultType<Encoder> {
        Encoder::new(self.encoder_config(hevc), false)
    }

    pub fn encoder_config(&self, hevc: bool) -> EncoderCfg {
        EncoderCfg::VRAM(VRamEncoderConfig {
            device: AdapterDevice {
                device: self.device.0.cast(),
                vendor_id: 0x10de,
                luid: self.luid,
            },
            width: self.width,
            height: self.height,
            quality: BR_BALANCED,
            feature: FeatureContext {
                driver: Driver::FFMPEG,
                vendor: Driver::NV,
                luid: self.luid,
                data_format: if hevc {
                    DataFormat::H265
                } else {
                    DataFormat::H264
                },
            },
            keyframe_interval: None,
        })
    }

    pub fn upload_luma(&mut self, pixels: &[u8], stride: usize) {
        let gray: [u8; 256] = std::array::from_fn(|value| {
            (((value as i32 - 16) * 255 + 109) / 219).clamp(0, 255) as u8
        });
        for (source, dest) in pixels
            .chunks_exact(stride)
            .zip(self.bgra.chunks_exact_mut(self.width * 4))
        {
            for (&luma, pixel) in source.iter().zip(dest.chunks_exact_mut(4)) {
                pixel[..3].fill(gray[luma as usize]);
            }
        }
        unsafe {
            (*self.context.0).UpdateSubresource(
                self.texture.0.cast(),
                0,
                ptr::null(),
                self.bgra.as_ptr().cast(),
                (self.width * 4) as _,
                0,
            );
        }
    }

    pub fn texture(&self) -> *mut c_void {
        self.texture.0.cast()
    }

    pub fn create_bgra_source(
        &self,
        pixels: &[u8],
        width: usize,
        height: usize,
    ) -> ResultType<BgraSource> {
        ensure!(pixels.len() == width * height * 4, "wrong BGRA source size");
        let mut desc = unsafe { mem::zeroed() };
        unsafe { (*self.texture.0).GetDesc(&mut desc) };
        desc.Width = width as _;
        desc.Height = height as _;
        desc.Usage = D3D11_USAGE_IMMUTABLE;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
        desc.MiscFlags = 0;
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: (width * 4) as _,
            SysMemSlicePitch: 0,
        };
        let mut source = Com(ptr::null_mut());
        let status = unsafe { (*self.device.0).CreateTexture2D(&desc, &data, &mut source.0) };
        ensure!(status == 0, "create immutable BGRA source: {status:#x}");
        Ok(BgraSource { texture: source })
    }

    pub fn copy_bgra_source(&self, source: &BgraSource, left: usize, top: usize) {
        let area = D3D11_BOX {
            left: left as _,
            top: top as _,
            front: 0,
            right: (left + self.width) as _,
            bottom: (top + self.height) as _,
            back: 1,
        };
        unsafe {
            (*self.context.0).CopySubresourceRegion(
                self.texture.0.cast(),
                0,
                0,
                0,
                0,
                source.texture.0.cast(),
                0,
                &area,
            );
        }
    }
}
