use super::{installer_shell, validate_install_app_name, ResultType};
use hbb_common::{anyhow::Context, bail};
use std::io;
use windows::Win32::Foundation::ERROR_SERVICE_DOES_NOT_EXIST;
use windows_service::{
    service::{ServiceAccess, ServiceStartType},
    service_manager::{ServiceManager, ServiceManagerAccess},
};
use winreg::{
    enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY},
    RegKey,
};

fn install_state(name: &str) -> String {
    format!(r"Software\{name}\InstallState\{name}")
}

// Manual Stop removes the SCM registration. Keep its start mode in the
// machine's install state until Start creates the service again.
pub(super) fn remember_before_removal(name: &str) -> ResultType<String> {
    let Some(enabled) = read_autostart(name)? else {
        return Ok(String::new());
    };
    validate_install_app_name(name)?;
    let mode = if enabled { "auto" } else { "demand" };
    Ok(format!(
        "reg add \"HKLM\\{}\" /reg:64 /v ServiceStartMode /t REG_SZ /d {mode} /f\r\nif errorlevel 1 exit /b %errorlevel%\r\n",
        install_state(name),
    ))
}

pub(super) fn registration_is_manual(name: &str) -> ResultType<bool> {
    if let Some(enabled) = read_autostart(name)? {
        return Ok(!enabled);
    }
    let stored = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(install_state(name), KEY_READ | KEY_WOW64_64KEY)
        .and_then(|key| key.get_value::<String, _>("ServiceStartMode"));
    match stored {
        Ok(mode) if mode == "demand" || mode == "disabled" => Ok(true),
        Ok(mode) if mode == "auto" => Ok(false),
        Ok(mode) => bail!("Unexpected saved Windows service start mode: {mode}"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn read_autostart(name: &str) -> ResultType<Option<bool>> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    match manager.open_service(name, ServiceAccess::QUERY_CONFIG) {
        Ok(service) => Ok(Some(
            service.query_config()?.start_type == ServiceStartType::AutoStart,
        )),
        Err(windows_service::Error::Winapi(error))
            if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST.0 as i32) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn service_autostart(enabled: Option<bool>) -> ResultType<Option<bool>> {
    let name = crate::get_app_name();
    let current = read_autostart(&name)?;
    let Some(enabled) = enabled else {
        return Ok(current);
    };
    if current.context("Windows service is not installed")? == enabled {
        return Ok(current);
    }

    validate_install_app_name(&name)?;
    let executable = installer_shell::get_system_executable("sc.exe")?;
    let mode = if enabled { "auto" } else { "demand" };
    let arguments = format!("config \"{name}\" start= {mode}");
    let exit = installer_shell::launch_elevated(&executable, &arguments, false)?.wait()?;
    if exit != 0 {
        bail!("Windows could not change the service start type (error {exit})");
    }

    let saved = read_autostart(&name)?;
    if saved != Some(enabled) {
        bail!("Windows did not apply the requested service start type");
    }
    Ok(saved)
}
