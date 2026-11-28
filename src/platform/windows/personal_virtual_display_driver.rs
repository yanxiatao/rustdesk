use super::{installer_shell, is_cur_exe_the_installed, is_elevated, ResultType};
use crate::{platform::win_device, virtual_display_manager::is_virtual_display_supported};
use hbb_common::{anyhow::Context, bail, log};
use std::{
    env, fs, io, mem,
    path::{Path, PathBuf},
};
use winapi::shared::{
    cfg::{CM_PROB_NEED_RESTART, DN_STARTED},
    winerror::ERROR_SUCCESS_REBOOT_REQUIRED,
};
use windows::{
    core::w,
    Win32::{
        Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL, WAIT_ABANDONED, WAIT_OBJECT_0},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
        UI::Shell::FOLDERID_ProgramFiles,
    },
};
use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};

pub(crate) const INSTALL_ARG: &str = "--install-personal-virtual-display-driver";
const HARDWARE_ID: &str = r"Root\MttVDD";
pub(crate) const HARDWARE_IDS: [&str; 2] = [HARDWARE_ID, "MttVDD"];
const DRIVER_DIR: &str = "mttvdd";
const INF: &str = "MttVDD.inf";
const PROFILE: &str = "vdd_settings.xml";
const VENDOR_KEY: &str = r"SOFTWARE\MikeTheTech\VirtualDisplayDriver";
const VENDOR_PATH_VALUE: &str = "VDDPATH";

pub(crate) fn supported() -> bool {
    cfg!(target_arch = "x86_64") && is_virtual_display_supported()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ready,
    Missing,
    Incomplete(u32, &'static str),
    RestartRequired,
}

impl State {
    fn label(self) -> &'static str {
        match self {
            Self::Ready => "installed",
            Self::Missing | Self::Incomplete(..) => "not-installed",
            Self::RestartRequired => "restart-required",
        }
    }
}

fn read_state() -> ResultType<State> {
    Ok(match win_device::display_driver_status(&HARDWARE_IDS)? {
        Some((_, CM_PROB_NEED_RESTART, _)) => State::RestartRequired,
        Some((flags, 0, _)) if flags & DN_STARTED != 0 => State::Ready,
        Some((_, problem, id)) => State::Incomplete(problem, id),
        None => State::Missing,
    })
}

fn packaged_inf() -> ResultType<PathBuf> {
    let executable = env::current_exe()?;
    let driver = executable
        .parent()
        .context("无法读取 RustDesk 个人版的安装目录")?
        .join(DRIVER_DIR);
    for file in [INF, "mttvdd.cat", "MttVDD.dll", PROFILE] {
        if !driver.join(file).is_file() {
            bail!("安装目录缺少 Virtual Display Driver 文件 {file}，请重新安装 Windows x64 个人版");
        }
    }
    Ok(driver.join(INF))
}

fn profile_file_exists(path: &Path) -> io::Result<bool> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} 不是文件", path.display()),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn has_existing_profile() -> ResultType<bool> {
    let value = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(VENDOR_KEY)
        .and_then(|key| key.get_value::<String, _>(VENDOR_PATH_VALUE));
    match value {
        Ok(path) => {
            let directory = Path::new(&path);
            if !directory.is_absolute() || !profile_file_exists(&directory.join(PROFILE))? {
                bail!("现有 Virtual Display Driver 配置路径 {path} 缺少 {PROFILE}，请在原驱动设置中补全配置或重置配置路径");
            }
            return Ok(true);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("无法读取现有的 Virtual Display Driver 配置路径"),
    }
    let default = Path::new(r"C:\VirtualDisplayDriver");
    if profile_file_exists(&default.join(PROFILE))? {
        return Ok(true);
    }
    if profile_file_exists(&default.join("option.txt"))? {
        bail!("Virtual Display Driver 使用旧版 option.txt，请在原驱动设置中迁移到 {PROFILE} 并添加所需的高刷模式");
    }
    Ok(false)
}

fn set_profile(source: &Path) -> ResultType<Option<(RegKey, String)>> {
    if has_existing_profile()? {
        return Ok(None);
    }
    let directory = installer_shell::get_known_folder(&FOLDERID_ProgramFiles)?
        .join("RustDeskPersonal Display Driver");
    let bytes = fs::read(source)?;
    let profile = directory.join(PROFILE);
    match fs::create_dir(&directory) {
        Ok(()) => {
            if let Err(error) = fs::write(&profile, &bytes) {
                if let Err(cleanup) = fs::remove_file(&profile) {
                    if cleanup.kind() != io::ErrorKind::NotFound {
                        log::warn!("Remove incomplete Virtual Display Driver profile: {cleanup}");
                    }
                }
                if let Err(cleanup) = fs::remove_dir(&directory) {
                    log::warn!(
                        "Remove incomplete Virtual Display Driver profile directory: {cleanup}"
                    );
                }
                return Err(error).context("无法写入个人版高刷配置");
            }
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if fs::read(profile)? != bytes {
                bail!(
                    "Virtual Display Driver 的个人版配置已存在且内容有变化，请核对 {}",
                    directory.display()
                );
            }
        }
        Err(error) => return Err(error).context("无法创建个人版高刷配置目录"),
    }
    let path = directory
        .into_os_string()
        .into_string()
        .map_err(|_| hbb_common::anyhow::anyhow!("个人版高刷配置路径无法转换为 Unicode"))?;
    let (key, _) = RegKey::predef(HKEY_LOCAL_MACHINE).create_subkey(VENDOR_KEY)?;
    match key.get_raw_value(VENDOR_PATH_VALUE) {
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            key.set_value(VENDOR_PATH_VALUE, &path)?;
            Ok(Some((key, path)))
        }
        Err(error) => Err(error).context("无法读取现有的 Virtual Display Driver 配置路径"),
    }
}

fn install() -> ResultType<State> {
    let state = read_state()?;
    if matches!(state, State::Ready | State::RestartRequired) {
        return Ok(state);
    }
    if !is_elevated(None)? {
        bail!("请在被控端的设置中安装虚拟显示驱动");
    }
    let _operation = lock_installation()?;
    let state = read_state()?;
    if matches!(state, State::Ready | State::RestartRequired) {
        return Ok(state);
    }
    let inf = packaged_inf()?;
    let inf_path = inf.to_str().context("虚拟显示驱动路径无法转换为 Unicode")?;
    let profile = set_profile(&inf.with_file_name(PROFILE))?;
    let result = if let State::Incomplete(_, id) = state {
        win_device::update_display_driver(inf_path, id)
    } else {
        let mut reboot = false;
        unsafe { win_device::install_driver(inf_path, HARDWARE_ID, &mut reboot) }.map(|()| reboot)
    };
    let reboot = match result {
        Ok(reboot) => reboot,
        Err(error) => {
            if let Some((key, path)) = profile {
                let restore = key
                    .get_value::<String, _>(VENDOR_PATH_VALUE)
                    .and_then(|current| {
                        if current == path {
                            key.delete_value(VENDOR_PATH_VALUE)?;
                        }
                        Ok(())
                    });
                if let Err(error) = restore {
                    log::warn!("Restore Virtual Display Driver profile after installation failure: {error}");
                }
            }
            return Err(error.into());
        }
    };
    if reboot {
        return Ok(State::RestartRequired);
    }
    for _ in 0..30 {
        let state = read_state()?;
        if matches!(state, State::Ready | State::RestartRequired) {
            return Ok(state);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    match read_state()? {
        State::Incomplete(problem, _) => bail!("Windows 未启动虚拟显示驱动，PnP 问题代码 {problem}"),
        State::Missing => bail!("Windows 未枚举 Virtual Display Driver 适配器"),
        state => Ok(state),
    }
}

struct InstallLock(HANDLE);

impl Drop for InstallLock {
    fn drop(&mut self) {
        if let Err(error) = unsafe { ReleaseMutex(self.0) } {
            log::warn!("Release Virtual Display Driver installation mutex: {error}");
        }
        if let Err(error) = unsafe { CloseHandle(self.0) } {
            log::warn!("Close Virtual Display Driver installation mutex: {error}");
        }
    }
}

fn lock_installation() -> ResultType<InstallLock> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:P(A;;GA;;;SY)(A;;GA;;;BA)"),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )?;
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    let handle = unsafe {
        CreateMutexW(
            Some(&attributes),
            false,
            w!("Global\\RustDeskPersonalMttVddInstall"),
        )
    };
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    let handle = handle?;
    match unsafe { WaitForSingleObject(handle, 5_000) } {
        WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(InstallLock(handle)),
        status => {
            unsafe { CloseHandle(handle) }?;
            bail!(
                "无法获取 Virtual Display Driver 安装锁，Windows 等待状态 {:#x}",
                status.0
            );
        }
    }
}

pub(crate) fn ensure_ready() -> ResultType<()> {
    if !supported() {
        bail!("此 Windows 版本或架构不支持个人版高刷虚拟显示驱动");
    }
    let state = read_state()?;
    match state {
        State::Ready => Ok(()),
        State::RestartRequired => bail!("虚拟显示驱动需要重启 Windows 后才能使用"),
        State::Missing | State::Incomplete(..) => {
            bail!("请在 Windows 被控端的「设置 → 常规 → 高刷虚拟显示驱动」安装 Virtual Display Driver")
        }
    }
}

pub(crate) fn install_command() -> i32 {
    if !supported() || !is_cur_exe_the_installed() {
        return 50;
    }
    match install() {
        Ok(State::Ready) => 0,
        Ok(State::RestartRequired) => ERROR_SUCCESS_REBOOT_REQUIRED as i32,
        Ok(state) => {
            log::error!(
                "Unexpected Virtual Display Driver status after install: {}",
                state.label()
            );
            1
        }
        Err(error) => {
            log::error!("Failed to install Virtual Display Driver: {error:#}");
            error
                .chain()
                .find_map(
                    |cause| match cause.downcast_ref::<win_device::DeviceError>() {
                        Some(win_device::DeviceError::WinApiLastErr(_, error)) => {
                            error.raw_os_error()
                        }
                        _ => None,
                    },
                )
                .filter(|code| *code != 0)
                .unwrap_or(1)
        }
    }
}

#[cfg(feature = "flutter")]
pub(crate) fn settings(install_requested: bool) -> String {
    let read = || -> ResultType<State> {
        let state = read_state()?;
        if matches!(state, State::Missing | State::Incomplete(..)) {
            packaged_inf()?;
            has_existing_profile()?;
        }
        Ok(state)
    };
    if !supported() || !is_cur_exe_the_installed() {
        return serde_json::json!({ "status": "unavailable" }).to_string();
    }
    let current = match read() {
        Ok(state) => state,
        Err(error) => {
            log::warn!("Read Virtual Display Driver state: {error:#}");
            return serde_json::json!({
                "status": "unavailable", "error": format!("{error:#}")
            })
            .to_string();
        }
    };
    if !install_requested || matches!(current, State::Ready | State::RestartRequired) {
        return serde_json::json!({ "status": current.label() }).to_string();
    }
    let run = || -> ResultType<State> {
        let executable = env::current_exe()?;
        let process = installer_shell::launch_elevated(&executable, INSTALL_ARG, true)
            .context("未能启动虚拟显示驱动安装，请确认 Windows 管理员授权")?;
        let exit = process.wait()?;
        if exit == ERROR_SUCCESS_REBOOT_REQUIRED {
            return Ok(State::RestartRequired);
        }
        if exit != 0 {
            bail!("Windows 虚拟显示驱动安装失败，错误代码 {exit:#x}");
        }
        let result = read_state()?;
        if matches!(result, State::Missing | State::Incomplete(..)) {
            bail!("安装完成后 Windows 仍未启动 Virtual Display Driver");
        }
        Ok(result)
    };
    match run() {
        Ok(state) => serde_json::json!({ "status": state.label() }).to_string(),
        Err(error) => {
            log::warn!("Virtual Display Driver installation: {error:#}");
            serde_json::json!({
                "status": current.label(), "error": format!("{error:#}")
            })
            .to_string()
        }
    }
}
