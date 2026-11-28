use super::windows;
use crate::{
    personal::session::DisplayMode,
    platform::{
        win_device,
        windows::personal_virtual_display_driver::{self, HARDWARE_IDS},
    },
    server::portable_service,
};
use hbb_common::{
    anyhow::{anyhow, Context},
    bail, log, ResultType,
};
use std::{
    fmt, io,
    mem::{size_of, zeroed},
    ptr::null_mut,
    sync::{Arc, Mutex},
};
use winapi::{
    shared::{
        ntdef::{LONG, LUID},
        winerror::ERROR_INSUFFICIENT_BUFFER,
    },
    um::{
        cfgmgr32::{
            CM_Get_DevNode_Registry_PropertyW, CM_DRP_HARDWAREID, CR_NO_SUCH_VALUE, CR_SUCCESS,
        },
        wingdi::{
            DEVMODEW, DISPLAYCONFIG_ADAPTER_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME,
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
            DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
            DISPLAYCONFIG_MODE_INFO_TYPE_TARGET, DISPLAYCONFIG_PATH_ACTIVE,
            DISPLAYCONFIG_PATH_CLONE_GROUP_INVALID, DISPLAYCONFIG_PATH_DESKTOP_IMAGE_IDX_INVALID,
            DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_PATH_MODE_IDX_INVALID,
            DISPLAYCONFIG_PATH_SOURCE_MODE_IDX_INVALID, DISPLAYCONFIG_PATH_SUPPORT_VIRTUAL_MODE,
            DISPLAYCONFIG_PATH_TARGET_MODE_IDX_INVALID, DISPLAYCONFIG_ROTATION,
            DISPLAYCONFIG_ROTATION_IDENTITY, DISPLAYCONFIG_ROTATION_ROTATE270,
            DISPLAYCONFIG_ROTATION_ROTATE90, DISPLAYCONFIG_SCALING_PREFERRED,
            DISPLAYCONFIG_SCANLINE_ORDERING_UNSPECIFIED, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
            DISPLAYCONFIG_TOPOLOGY_ID, DISPLAYCONFIG_VIDEO_SIGNAL_INFO, DM_DISPLAYFREQUENCY,
            DM_DISPLAYORIENTATION, DM_PELSHEIGHT, DM_PELSWIDTH, QDC_ALL_PATHS,
            QDC_ONLY_ACTIVE_PATHS, QDC_VIRTUAL_MODE_AWARE, SDC_ALLOW_CHANGES, SDC_APPLY,
            SDC_USE_SUPPLIED_DISPLAY_CONFIG, SDC_VALIDATE, SDC_VIRTUAL_MODE_AWARE,
        },
        winuser::{
            ChangeDisplaySettingsExW, EnumDisplaySettingsExW, CDS_TEST, DISP_CHANGE_SUCCESSFUL,
            EDS_ROTATEDMODE, ENUM_CURRENT_SETTINGS,
        },
    },
};

const DEFAULT_MODE: DisplayMode = DisplayMode {
    width: 1920,
    height: 1080,
    hz: 60,
};
struct ReservationState {
    name: Option<String>,
    restore_after_release: Option<(usize, usize)>,
}

impl ReservationState {
    fn owns(&self, name: &str) -> bool {
        self.name
            .as_ref()
            .is_some_and(|leased| windows::is_device_name(leased, name))
    }

    fn defer_restore(&mut self, name: &str, width: usize, height: usize) -> bool {
        if !self.owns(name) {
            return false;
        }
        self.restore_after_release = Some((width, height));
        true
    }

    fn release(&mut self) -> Option<(String, (usize, usize))> {
        let name = self.name.take()?;
        self.restore_after_release.take().map(|size| (name, size))
    }
}

static RESERVED_DISPLAY: Mutex<ReservationState> = Mutex::new(ReservationState {
    name: None,
    restore_after_release: None,
});

pub(crate) struct ExtensionDisplay(Arc<DisplayTarget>);

impl ExtensionDisplay {
    pub(crate) fn create() -> ResultType<Self> {
        if personal_virtual_display_driver::supported()
            && crate::platform::windows::is_physical_console_session() == Some(true)
        {
            ensure_headless_display()?;
        }
        Self::create_with_mode(DEFAULT_MODE)
    }

    pub(crate) fn create_with_mode(mode: DisplayMode) -> ResultType<Self> {
        mode.validate()?;
        let (reservation, target) = reserve()?;
        let previous = target.snapshot()?;

        let display = Arc::new(DisplayTarget {
            target,
            lease: Mutex::new(Some(SessionLease {
                original: previous,
                _reservation: reservation,
            })),
        });
        display.update_mode(mode)?;
        Ok(Self(display))
    }

    pub(crate) fn target(&self) -> Arc<DisplayTarget> {
        Arc::clone(&self.0)
    }

    pub(crate) fn matches(&self, name: &str) -> bool {
        windows::is_device_name(&self.0.target.name, name)
    }

    pub(crate) fn remove(&mut self) -> ResultType<()> {
        let mut lease = self.0.lease.lock().unwrap();
        if let Some(active) = lease.as_ref() {
            self.0.target.restore(&active.original)?;
            lease.take();
        }
        Ok(())
    }
}

pub(crate) fn active_vdd_name() -> ResultType<Option<String>> {
    Ok(active_target()?.map(|target| target.name))
}

#[derive(Debug)]
pub(crate) struct HeadlessProbeFailed;

impl fmt::Display for HeadlessProbeFailed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("无法检查 Windows 无屏显示拓扑")
    }
}

pub(crate) fn ensure_headless_display() -> ResultType<Option<String>> {
    let lease = RESERVED_DISPLAY.lock().unwrap();
    let (paths, _) = active_display_config().context(HeadlessProbeFailed)?;
    let mut connected = paths.iter().filter(|path| is_connected_path(path));
    if let Some(path) = connected.next() {
        if connected.next().is_none() {
            return is_vdd_adapter(&path.targetInfo.adapterId)
                .and_then(|is_vdd| is_vdd.then(|| source_name(path)).transpose())
                .context(HeadlessProbeFailed);
        }
        return Ok(None);
    }
    if lease.name.is_some() {
        return Ok(None);
    }

    personal_virtual_display_driver::ensure_ready()?;
    let (paths, _) = query_display_config(QDC_ALL_PATHS)?;
    if paths.iter().any(is_connected_path) {
        return Ok(None);
    }
    let path = headless_activation_path(&paths, is_vdd_adapter)?
        .ok_or_else(|| anyhow!("Windows 未提供可启用的高刷虚拟屏"))?;
    let flags = SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VIRTUAL_MODE_AWARE | SDC_ALLOW_CHANGES;
    let set_config = |action| {
        let mut path = path;
        let status = unsafe { SetDisplayConfig(1, &mut path, 0, null_mut(), flags | action) };
        if status == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status))
        }
    };
    set_config(SDC_VALIDATE).context("Windows 预检无屏显示拓扑失败")?;
    let same_target = |other: &DISPLAYCONFIG_PATH_INFO| {
        other.targetInfo.id == path.targetInfo.id
            && adapter_key(&other.targetInfo.adapterId) == adapter_key(&path.targetInfo.adapterId)
    };
    // SetDisplayConfig replaces the topology. Recheck for hot-plug changes before applying.
    let (paths, _) = query_display_config(QDC_ALL_PATHS)?;
    if paths.iter().any(is_connected_path) {
        return Ok(None);
    }
    if !paths.iter().any(|other| {
        same_target(other)
            && other.targetInfo.targetAvailable != 0
            && other.sourceInfo.id == path.sourceInfo.id
            && adapter_key(&other.sourceInfo.adapterId) == adapter_key(&path.sourceInfo.adapterId)
    }) {
        bail!("Windows 显示拓扑已变化，无法启用高刷虚拟屏");
    }
    set_config(SDC_APPLY).context("Windows 启用无屏虚拟显示器失败")?;

    let (paths, _) = active_display_config()?;
    let active = paths
        .iter()
        .find(|active| is_connected_path(active) && same_target(active))
        .ok_or_else(|| anyhow!("Windows 未将高刷虚拟屏加入活动桌面"))?;
    Ok(Some(source_name(active)?))
}

fn is_connected_path(path: &DISPLAYCONFIG_PATH_INFO) -> bool {
    path.flags & DISPLAYCONFIG_PATH_ACTIVE != 0 && path.targetInfo.targetAvailable != 0
}

fn headless_activation_path(
    paths: &[DISPLAYCONFIG_PATH_INFO],
    mut is_vdd: impl FnMut(&LUID) -> ResultType<bool>,
) -> ResultType<Option<DISPLAYCONFIG_PATH_INFO>> {
    for path in paths.iter().filter(|path| {
        path.targetInfo.targetAvailable != 0 && path.flags & DISPLAYCONFIG_PATH_ACTIVE == 0
    }) {
        if !is_vdd(&path.targetInfo.adapterId)? {
            continue;
        }
        let mut path = *path;
        path.flags |= DISPLAYCONFIG_PATH_ACTIVE;
        // An inactive path has no modes. Let Windows pick the source and target modes.
        if path.flags & DISPLAYCONFIG_PATH_SUPPORT_VIRTUAL_MODE != 0 {
            path.sourceInfo
                .set_cloneGroupId(DISPLAYCONFIG_PATH_CLONE_GROUP_INVALID);
            path.sourceInfo
                .set_sourceModeInfoIdx(DISPLAYCONFIG_PATH_SOURCE_MODE_IDX_INVALID);
            path.targetInfo
                .set_desktopModeInfoIdx(DISPLAYCONFIG_PATH_DESKTOP_IMAGE_IDX_INVALID);
            path.targetInfo
                .set_targetModeInfoIdx(DISPLAYCONFIG_PATH_TARGET_MODE_IDX_INVALID);
        } else {
            path.sourceInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            path.targetInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        }
        path.targetInfo.rotation = DISPLAYCONFIG_ROTATION_IDENTITY;
        path.targetInfo.scaling = DISPLAYCONFIG_SCALING_PREFERRED;
        path.targetInfo.refreshRate.Numerator = 0;
        path.targetInfo.refreshRate.Denominator = 0;
        path.targetInfo.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING_UNSPECIFIED;
        return Ok(Some(path));
    }
    Ok(None)
}

pub(crate) struct VddReservation(());

impl Drop for VddReservation {
    fn drop(&mut self) {
        let mut reservation = RESERVED_DISPLAY.lock().unwrap();
        if let Some((name, (width, height))) = reservation.release() {
            if let Err(error) = crate::platform::change_resolution(&name, width, height) {
                log::error!(
                    "Failed to restore resolution of '{name}' to {width}x{height}: {error}"
                );
            }
        }
    }
}

pub(crate) fn reserve_for_privacy() -> ResultType<(VddReservation, String)> {
    let (reservation, target) = reserve()?;
    Ok((reservation, target.name))
}

fn reserve() -> ResultType<(VddReservation, Target)> {
    personal_virtual_display_driver::ensure_ready()?;
    let mut reservation = RESERVED_DISPLAY.lock().unwrap();
    if reservation.name.is_some() {
        bail!("高刷虚拟屏已被另一会话占用");
    }
    let target = active_target()?.ok_or_else(|| {
        anyhow!(
            "Windows 未启用高刷虚拟屏。请在被控端的显示设置中启用虚拟屏，有实体屏时请选择扩展显示"
        )
    })?;
    reservation.name = Some(target.name.clone());
    Ok((VddReservation(()), target))
}

pub(crate) fn normal_resolution_use(name: &str) -> ResultType<impl Drop> {
    let reservation = RESERVED_DISPLAY.lock().unwrap();
    if reservation.owns(name) {
        bail!("高刷虚拟屏正在由会话使用，请通过会话的超级屏设置调整分辨率");
    }
    Ok(reservation)
}

pub(crate) fn restore_normal_resolution(name: &str, width: usize, height: usize) -> ResultType<()> {
    let mut reservation = RESERVED_DISPLAY.lock().unwrap();
    if reservation.defer_restore(name, width, height) {
        return Ok(());
    }
    crate::platform::change_resolution(name, width, height)
}

pub(crate) struct DisplayTarget {
    target: Target,
    lease: Mutex<Option<SessionLease>>,
}

struct SessionLease {
    original: Snapshot,
    _reservation: VddReservation,
}

impl DisplayTarget {
    pub(crate) fn mode(&self) -> ResultType<DisplayMode> {
        let lease = self.lease.lock().unwrap();
        if lease.is_none() {
            bail!("会话虚拟屏已关闭");
        }
        Ok(self.target.snapshot()?.mode)
    }

    pub(crate) fn update_mode(&self, requested: DisplayMode) -> ResultType<DisplayMode> {
        requested.validate()?;
        let lease = self.lease.lock().unwrap();
        if lease.is_none() {
            bail!("会话虚拟屏已关闭");
        }
        let previous = self.target.snapshot()?;
        if previous.mode == requested {
            return Ok(previous.mode);
        }
        portable_service::client::check_personal_display_capacity(
            requested.width,
            requested.height,
            |name| windows::is_device_name(&self.target.name, name),
        )?;
        let device = self.target.device_name();
        let mut candidate = find_mode(&device, requested)?;
        if let Err(error) = self.target.apply_mode(&mut candidate, requested) {
            if let Err(restore) = self.target.restore(&previous) {
                bail!("{error:#}。恢复原显示模式失败（{restore:#}）");
            }
            return Err(error);
        }
        Ok(previous.mode)
    }
}

impl Drop for DisplayTarget {
    fn drop(&mut self) {
        let Some(lease) = self.lease.get_mut().unwrap().take() else {
            return;
        };
        let target = self.target.clone();
        let release = move || {
            if let Err(error) = target.restore(&lease.original) {
                log::error!("Failed to restore the personal virtual display mode: {error:#}");
            }
            drop(lease);
        };
        match hbb_common::tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(release);
            }
            Err(_) => release(),
        }
    }
}

struct Snapshot {
    settings: DEVMODEW,
    mode: DisplayMode,
}

#[derive(Clone)]
struct Target {
    adapter: (i32, u32),
    source_id: u32,
    target_id: u32,
    name: String,
}

impl Target {
    fn device_name(&self) -> Vec<u16> {
        self.name.encode_utf16().chain(Some(0)).collect()
    }

    fn active_path<'a>(
        &self,
        paths: &'a [DISPLAYCONFIG_PATH_INFO],
        modes: &[DISPLAYCONFIG_MODE_INFO],
    ) -> ResultType<&'a DISPLAYCONFIG_PATH_INFO> {
        let path = select_target_path(paths, modes, |adapter| {
            Ok(adapter_key(adapter) == self.adapter)
        })?
        .ok_or_else(|| anyhow!("Windows 已断开高刷虚拟屏或改变显示拓扑"))?;
        if path.sourceInfo.id != self.source_id
            || path.targetInfo.id != self.target_id
            || source_name(path)? != self.name
        {
            bail!("Windows 已断开高刷虚拟屏或改变显示拓扑");
        }
        Ok(path)
    }

    fn snapshot(&self) -> ResultType<Snapshot> {
        let (paths, modes) = active_display_config()?;
        let path = self.active_path(&paths, &modes)?;
        let target = &path.targetInfo;
        let index = if path.flags & DISPLAYCONFIG_PATH_SUPPORT_VIRTUAL_MODE == 0 {
            target.modeInfoIdx
        } else {
            target.targetModeInfoIdx()
        };
        let signal = modes
            .get(index as usize)
            .filter(|mode| {
                mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET
                    && mode.id == target.id
                    && adapter_key(&mode.adapterId) == self.adapter
            })
            .map(|mode| unsafe { &mode.u.targetMode().targetVideoSignalInfo })
            .ok_or_else(|| anyhow!("Windows 未返回高刷虚拟屏的实际信号模式"))?;
        let settings = read_mode(&self.device_name(), ENUM_CURRENT_SETTINGS, 0)
            .ok_or_else(|| anyhow!("无法读取高刷虚拟屏的桌面模式"))?;
        let mode = confirmed_mode(&settings, signal, target.rotation)?;
        Ok(Snapshot { settings, mode })
    }

    fn apply_mode(&self, candidate: &mut DEVMODEW, requested: DisplayMode) -> ResultType<()> {
        let device = self.device_name();
        candidate.dmFields =
            DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_DISPLAYORIENTATION;
        for (flags, operation) in [(CDS_TEST, "预检"), (0, "应用")] {
            if flags == 0 {
                let (paths, modes) = active_display_config()?;
                self.active_path(&paths, &modes)?;
            }
            let result = unsafe {
                ChangeDisplaySettingsExW(device.as_ptr(), candidate, null_mut(), flags, null_mut())
            };
            if result != DISP_CHANGE_SUCCESSFUL {
                let DisplayMode { width, height, hz } = requested;
                bail!("Windows {operation}高刷虚拟屏模式 {width}×{height} @ {hz} Hz 失败（错误 {result}）");
            }
        }
        let actual = self.snapshot()?.mode;
        if actual != requested {
            bail!(
                "Windows 实际应用 {}×{} @ {} Hz",
                actual.width,
                actual.height,
                actual.hz
            );
        }
        Ok(())
    }

    fn restore(&self, original: &Snapshot) -> ResultType<()> {
        let orientation = |settings: &DEVMODEW| unsafe { settings.u1.s2().dmDisplayOrientation };
        if !self.snapshot().is_ok_and(|current| {
            current.mode == original.mode
                && orientation(&current.settings) == orientation(&original.settings)
        }) {
            let mut settings = original.settings;
            self.apply_mode(&mut settings, original.mode)?;
        }
        Ok(())
    }
}

fn confirmed_mode(
    settings: &DEVMODEW,
    signal: &DISPLAYCONFIG_VIDEO_SIGNAL_INFO,
    rotation: DISPLAYCONFIG_ROTATION,
) -> ResultType<DisplayMode> {
    let (width, height) = (settings.dmPelsWidth, settings.dmPelsHeight);
    let mut signal_size = (signal.activeSize.cx, signal.activeSize.cy);
    if matches!(
        rotation,
        DISPLAYCONFIG_ROTATION_ROTATE90 | DISPLAYCONFIG_ROTATION_ROTATE270
    ) {
        signal_size = (signal_size.1, signal_size.0);
    }
    if (width, height) != signal_size {
        bail!(
            "Windows 桌面为 {width}×{height}，高刷虚拟屏的实际信号尺寸为 {}×{}",
            signal_size.0,
            signal_size.1
        );
    }
    let hz = settings.dmDisplayFrequency;
    let divider = unsafe { signal.u.AdditionalSignalInfo().vSyncFreqDivider() }.max(1);
    let denominator = u64::from(signal.vSyncFreq.Denominator) * u64::from(divider);
    let numerator = u64::from(signal.vSyncFreq.Numerator);
    if numerator == 0 || denominator == 0 {
        bail!("Windows 未返回高刷虚拟屏的实际刷新率");
    }
    // GDI may label a fractional rate such as 59.94 with either integer.
    if ![
        numerator / denominator,
        (numerator + denominator / 2) / denominator,
    ]
    .contains(&u64::from(hz))
    {
        bail!(
            "Windows 桌面显示 {hz} Hz，虚拟屏实际刷新率为 {:.2} Hz",
            numerator as f64 / denominator as f64
        );
    }
    Ok(DisplayMode { width, height, hz })
}

fn read_mode(device: &[u16], index: u32, flags: u32) -> Option<DEVMODEW> {
    let mut mode: DEVMODEW = unsafe { zeroed() };
    mode.dmSize = size_of::<DEVMODEW>() as _;
    (unsafe { EnumDisplaySettingsExW(device.as_ptr(), index, &mut mode, flags) } != 0)
        .then_some(mode)
}

fn find_mode(device: &[u16], requested: DisplayMode) -> ResultType<DEVMODEW> {
    let DisplayMode { width, height, hz } = requested;
    let mut rates = Vec::new();
    for mode in (0..).map_while(|index| read_mode(device, index, EDS_ROTATEDMODE)) {
        if (mode.dmPelsWidth, mode.dmPelsHeight) == (width, height) {
            if mode.dmDisplayFrequency == hz {
                return Ok(mode);
            }
            rates.push(mode.dmDisplayFrequency);
        }
    }
    if rates.is_empty() {
        bail!("高刷虚拟屏未公布 {width}×{height} @ {hz} Hz。请检查被控端的虚拟屏配置");
    }
    rates.sort_unstable();
    rates.dedup();
    let rates = rates
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join("、");
    bail!("高刷虚拟屏未公布 {width}×{height} @ {hz} Hz。Windows 列出的此尺寸刷新率为 {rates} Hz");
}

fn adapter_key(adapter: &LUID) -> (i32, u32) {
    (adapter.HighPart, adapter.LowPart)
}

fn active_target() -> ResultType<Option<Target>> {
    let (paths, modes) = active_display_config()?;
    let Some(path) = select_target_path(&paths, &modes, is_vdd_adapter)? else {
        return Ok(None);
    };
    let source_info = &path.sourceInfo;
    let target_info = &path.targetInfo;
    Ok(Some(Target {
        adapter: adapter_key(&target_info.adapterId),
        source_id: source_info.id,
        target_id: target_info.id,
        name: source_name(path)?,
    }))
}

fn select_target_path<'a>(
    paths: &'a [DISPLAYCONFIG_PATH_INFO],
    modes: &[DISPLAYCONFIG_MODE_INFO],
    mut is_vdd: impl FnMut(&LUID) -> ResultType<bool>,
) -> ResultType<Option<&'a DISPLAYCONFIG_PATH_INFO>> {
    let mut candidates = None;
    for path in paths
        .iter()
        .filter(|path| path.targetInfo.targetAvailable != 0)
    {
        if !is_vdd(&path.targetInfo.adapterId)? {
            continue;
        }
        if candidates.is_some() {
            bail!("Windows 启用了多个高刷虚拟屏，请保留一个");
        }
        // CCD reports cloned sources with the same desktop position, even across adapters.
        let position = source_position(path, modes)?;
        for other in paths.iter().filter(|other| !std::ptr::eq(path, *other)) {
            if source_position(other, modes)? == position {
                bail!("高刷虚拟屏正在复制另一个显示器。请在 Windows 显示设置中选择扩展显示");
            }
        }
        candidates = Some(path);
    }
    Ok(candidates)
}

fn source_position(
    path: &DISPLAYCONFIG_PATH_INFO,
    modes: &[DISPLAYCONFIG_MODE_INFO],
) -> ResultType<(i32, i32)> {
    let source = &path.sourceInfo;
    let index = if path.flags & DISPLAYCONFIG_PATH_SUPPORT_VIRTUAL_MODE == 0 {
        source.modeInfoIdx
    } else {
        source.sourceModeInfoIdx()
    };
    let mode = modes
        .get(index as usize)
        .filter(|mode| {
            mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
                && mode.id == source.id
                && adapter_key(&mode.adapterId) == adapter_key(&source.adapterId)
        })
        .ok_or_else(|| anyhow!("Windows 未返回桌面显示器的位置"))?;
    let position = unsafe { mode.u.sourceMode().position };
    Ok((position.x, position.y))
}

fn is_vdd_adapter(adapter: &LUID) -> ResultType<bool> {
    let mut info: DISPLAYCONFIG_ADAPTER_NAME = unsafe { zeroed() };
    info.header._type = DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME;
    info.header.size = size_of::<DISPLAYCONFIG_ADAPTER_NAME>() as _;
    info.header.adapterId = *adapter;
    let status = unsafe { DisplayConfigGetDeviceInfo(&mut info.header) };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status))
            .context("读取 Windows 显示适配器身份失败");
    }
    let instance = win_device::device_interface_instance(&info.adapterDevicePath)?;
    let mut ids = [0u16; 1024];
    let mut len = size_of::<[u16; 1024]>() as u32;
    let status = unsafe {
        CM_Get_DevNode_Registry_PropertyW(
            instance,
            CM_DRP_HARDWAREID,
            null_mut(),
            ids.as_mut_ptr().cast(),
            &mut len,
            0,
        )
    };
    match status {
        CR_NO_SUCH_VALUE => Ok(false),
        CR_SUCCESS => Ok(win_device::matching_hardware_id(&ids, &HARDWARE_IDS).is_some()),
        _ => bail!("读取 Windows 显示适配器硬件 ID 失败（错误 {status:#x}）"),
    }
}

fn source_name(path: &DISPLAYCONFIG_PATH_INFO) -> ResultType<String> {
    let source = &path.sourceInfo;
    let mut info: DISPLAYCONFIG_SOURCE_DEVICE_NAME = unsafe { zeroed() };
    info.header._type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
    info.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as _;
    info.header.adapterId = source.adapterId;
    info.header.id = source.id;
    let status = unsafe { DisplayConfigGetDeviceInfo(&mut info.header) };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status))
            .context("读取高刷虚拟屏桌面显示器名称失败");
    }
    let name = String::from_utf16_lossy(&info.viewGdiDeviceName);
    let name = name.trim_end_matches('\0');
    if name.is_empty() {
        bail!("Windows 未返回高刷虚拟屏的桌面显示器名称");
    }
    Ok(name.to_owned())
}

#[link(name = "user32")]
extern "system" {
    fn GetDisplayConfigBufferSizes(flags: u32, paths: *mut u32, modes: *mut u32) -> LONG;
    fn QueryDisplayConfig(
        flags: u32,
        path_count: *mut u32,
        paths: *mut DISPLAYCONFIG_PATH_INFO,
        mode_count: *mut u32,
        modes: *mut DISPLAYCONFIG_MODE_INFO,
        topology: *mut DISPLAYCONFIG_TOPOLOGY_ID,
    ) -> LONG;
    fn DisplayConfigGetDeviceInfo(request: *mut DISPLAYCONFIG_DEVICE_INFO_HEADER) -> LONG;
    fn SetDisplayConfig(
        path_count: u32,
        paths: *mut DISPLAYCONFIG_PATH_INFO,
        mode_count: u32,
        modes: *mut DISPLAYCONFIG_MODE_INFO,
        flags: u32,
    ) -> LONG;
}

fn active_display_config(
) -> ResultType<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    query_display_config(QDC_ONLY_ACTIVE_PATHS)
}

fn query_display_config(
    flags: u32,
) -> ResultType<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    let flags = flags | QDC_VIRTUAL_MODE_AWARE;
    for _ in 0..3 {
        let mut path_count = 0;
        let mut mode_count = 0;
        let status =
            unsafe { GetDisplayConfigBufferSizes(flags, &mut path_count, &mut mode_count) };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status))
                .context("读取 Windows 显示拓扑大小失败");
        }
        path_count = path_count.max(1);
        mode_count = mode_count.max(1);
        let mut paths = vec![unsafe { zeroed() }; path_count as usize];
        let mut modes = vec![unsafe { zeroed() }; mode_count as usize];
        let status = unsafe {
            QueryDisplayConfig(
                flags,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                null_mut(),
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER as LONG {
            continue;
        }
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status)).context("读取 Windows 显示拓扑失败");
        }
        paths.truncate(path_count as usize);
        modes.truncate(mode_count as usize);
        return Ok((paths, modes));
    }
    bail!("Windows 显示拓扑正在改变");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_both_registered_virtual_display_ids() {
        for (property, expected) in [
            ("ROOT\\MTTVDD\0\0", Some(r"Root\MttVDD")),
            ("other\0mttvdd\0\0", Some("MttVDD")),
            ("MttVDD2\0\0", None),
        ] {
            let ids: Vec<u16> = property.encode_utf16().collect();
            assert_eq!(win_device::matching_hardware_id(&ids, &HARDWARE_IDS), expected);
        }
    }

    #[test]
    fn ordinary_resolution_is_restored_once_after_the_same_display_lease() {
        let mut reservation = ReservationState {
            name: Some("DISPLAY2".into()),
            restore_after_release: None,
        };
        assert!(!reservation.defer_restore("DISPLAY1", 1280, 720));
        assert!(reservation.defer_restore("DISPLAY2", 1920, 1080));
        assert_eq!(
            reservation.release(),
            Some(("DISPLAY2".into(), (1920, 1080)))
        );
        assert!(!reservation.defer_restore("DISPLAY2", 1920, 1080));
        assert!(reservation.release().is_none());
    }

    fn path(
        adapter: u32,
        source: u32,
        target: u32,
        index: u32,
        left: i32,
    ) -> (DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_MODE_INFO) {
        let mut path: DISPLAYCONFIG_PATH_INFO = unsafe { zeroed() };
        path.targetInfo.adapterId.LowPart = adapter;
        path.targetInfo.targetAvailable = 1;
        path.targetInfo.id = target;
        path.sourceInfo.adapterId.LowPart = adapter;
        path.sourceInfo.id = source;
        path.flags = DISPLAYCONFIG_PATH_SUPPORT_VIRTUAL_MODE;
        path.sourceInfo.set_sourceModeInfoIdx(index);

        let mut mode: DISPLAYCONFIG_MODE_INFO = unsafe { zeroed() };
        mode.infoType = DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE;
        mode.id = source;
        mode.adapterId.LowPart = adapter;
        unsafe { mode.u.sourceMode_mut().position.x = left };
        (path, mode)
    }

    #[test]
    fn headless_activation_selects_only_an_available_inactive_mttvdd_target() {
        let is_virtual = |adapter: &LUID| Ok(adapter.LowPart == 2);
        let (physical, _) = path(1, 0, 1, 0, 0);
        let (mut unavailable, _) = path(2, 0, 2, 0, 0);
        unavailable.targetInfo.targetAvailable = 0;
        let (mut active, _) = path(2, 0, 3, 0, 0);
        active.flags |= DISPLAYCONFIG_PATH_ACTIVE;
        let others = [physical, unavailable, active];
        assert!(headless_activation_path(&others, is_virtual)
            .unwrap()
            .is_none());

        let (mut virtual_display, _) = path(2, 0, 4, 0, 0);
        for flags in [0, DISPLAYCONFIG_PATH_SUPPORT_VIRTUAL_MODE] {
            virtual_display.flags = flags;
            let selected =
                headless_activation_path(&[physical, unavailable, virtual_display], is_virtual)
                    .unwrap()
                    .unwrap();
            assert!(is_connected_path(&selected));
            assert_eq!(selected.targetInfo.id, 4);
            assert_eq!(
                selected.sourceInfo.modeInfoIdx,
                DISPLAYCONFIG_PATH_MODE_IDX_INVALID
            );
            assert_eq!(
                selected.targetInfo.modeInfoIdx,
                DISPLAYCONFIG_PATH_MODE_IDX_INVALID
            );
        }
    }

    #[test]
    fn selects_the_virtual_screen_with_or_without_a_physical_screen() {
        let is_virtual = |adapter: &LUID| Ok(adapter.LowPart == 2);
        let (headless, headless_mode) = path(2, 0, 3, 0, 0);
        let (physical, physical_mode) = path(1, 0, 1, 0, 0);
        let (virtual_display, virtual_mode) = path(2, 0, 3, 1, 1920);
        for (paths, modes) in [
            (vec![headless], vec![headless_mode]),
            (
                vec![physical, virtual_display],
                vec![physical_mode, virtual_mode],
            ),
        ] {
            let target = select_target_path(&paths, &modes, is_virtual)
                .unwrap()
                .unwrap();
            assert_eq!(target.targetInfo.id, 3);
        }
        assert!(
            select_target_path(&[physical], &[physical_mode], is_virtual)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn rejects_copied_or_multiple_virtual_screens() {
        let is_virtual = |adapter: &LUID| Ok(adapter.LowPart == 2);
        let (physical, physical_mode) = path(1, 0, 1, 0, 0);
        let (clone, clone_mode) = path(2, 0, 2, 1, 0);
        assert!(
            select_target_path(&[physical, clone], &[physical_mode, clone_mode], is_virtual)
                .is_err()
        );

        let (virtual_display, virtual_mode) = path(2, 0, 3, 0, 0);
        let (second_display, second_mode) = path(2, 1, 4, 1, 1920);
        assert!(select_target_path(
            &[virtual_display, second_display],
            &[virtual_mode, second_mode],
            is_virtual
        )
        .is_err());
    }

    #[test]
    fn confirms_the_signal_size_and_refresh_for_a_rotated_360_hz_screen() {
        use winapi::um::wingdi::DISPLAYCONFIG_ROTATION_IDENTITY;

        let mut settings: DEVMODEW = unsafe { zeroed() };
        settings.dmPelsWidth = 1080;
        settings.dmPelsHeight = 1920;
        settings.dmDisplayFrequency = 360;
        let mut signal: DISPLAYCONFIG_VIDEO_SIGNAL_INFO = unsafe { zeroed() };
        signal.activeSize.cx = 1920;
        signal.activeSize.cy = 1080;
        signal.vSyncFreq.Numerator = 360;
        signal.vSyncFreq.Denominator = 1;
        assert!(confirmed_mode(&settings, &signal, DISPLAYCONFIG_ROTATION_IDENTITY).is_err());
        assert_eq!(
            confirmed_mode(&settings, &signal, DISPLAYCONFIG_ROTATION_ROTATE90).unwrap(),
            DisplayMode {
                width: 1080,
                height: 1920,
                hz: 360
            },
        );
        signal.vSyncFreq.Numerator = 60;
        assert!(confirmed_mode(&settings, &signal, DISPLAYCONFIG_ROTATION_ROTATE90).is_err());
    }
}
