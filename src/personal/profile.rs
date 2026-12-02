use super::{protocol, Access, Profile, Reply};
use hbb_common::{
    anyhow::Context,
    config::{load_path, Config, Config2},
    log,
    sodiumoxide::crypto::{auth::hmacsha256, hash::sha256, sign},
    ResultType,
};

const OPTION: &str = "personal-server-profile";

#[derive(serde::Deserialize)]
pub struct Enrollment {
    pub host: String,
    pub control_port: Option<u16>,
    pub relay_port: Option<u16>,
    pub ca_der: String,
    pub code: String,
    pub alias: String,
}

pub fn current() -> ResultType<Option<Profile>> {
    let option = Config::get_option(OPTION);
    if option.is_empty() {
        return Ok(None);
    }
    let bytes = crate::decode64(&option).context("invalid personal profile storage")?;
    let bytes = protect(&bytes, false)?;
    Ok(Some(serde_json::from_slice(&bytes)?))
}

pub async fn enroll(input: Enrollment) -> ResultType<()> {
    if current()?.is_some() {
        hbb_common::bail!("Remove the existing personal profile before pairing again");
    }
    let platform = if cfg!(windows) { "Windows" } else { "Android" };
    let id = Config::get_id();
    let raw_code = input.code.trim();
    let code = if raw_code.len() == 64 && raw_code.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        let mut bytes = [0; 32];
        hex::decode_to_slice(raw_code, &mut bytes)?;
        protocol::EnrollmentCode::Generated(bytes)
    } else {
        hbb_common::anyhow::ensure!(
            protocol::valid_fixed_code(raw_code),
            protocol::Rejection::InvalidFixedCode.to_string()
        );
        protocol::EnrollmentCode::Fixed(raw_code.to_owned())
    };
    let (secret_key, public_key) = Config::get_key_pair();
    let public_key = public_key
        .try_into()
        .map_err(|_| hbb_common::anyhow::anyhow!("Invalid device public key"))?;
    let secret_key = sign::SecretKey::from_slice(&secret_key).context("Invalid device signing key")?;
    // Recovering the enrollment after a restart requires the same local identity.
    if load_path::<Config>(Config::file()).is_empty() {
        log::warn!("Personal enrollment requires a saved local device identity");
        hbb_common::bail!("本机设备身份尚未保存，稍后重试配对");
    }
    let ca_der = crate::decode64(input.ca_der.trim())?;
    let control_port = input.control_port.unwrap_or(protocol::CONTROL_PORT);
    let relay_port = input.relay_port.unwrap_or(protocol::RELAY_PORT);
    let host = input
        .host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let transcript = serde_json::to_vec(&(
        "rd-personal/enrollment-retry/v1",
        &host,
        control_port,
        &ca_der,
        &id,
        &code,
    ))?;
    let key = hmacsha256::Key(sha256::hash(secret_key.as_ref()).0);
    let retry_key = hmacsha256::authenticate(&transcript, &key).0;
    let (_, reply) = protocol::network::open_control(
        &host,
        control_port,
        ca_der.clone(),
        Access::EnrollRecoverable {
            id: id.clone(),
            code,
            public_key,
            alias: input.alias,
            platform: platform.to_owned(),
            retry_key,
        },
    )
    .await?;
    let Reply::Enrolled { token, .. } = reply else {
        hbb_common::bail!("Unexpected enrollment reply");
    };
    let config = Profile {
        host,
        control_port,
        relay_port,
        ca_der,
        id,
        token,
    };
    save(crate::encode64(protect(
        &serde_json::to_vec(&config)?,
        true,
    )?))
    .await
}

/// A transport failure leaves the profile intact for a retry or a confirmed local removal.
pub async fn forget() -> ResultType<Option<String>> {
    let Some(profile) = current()? else {
        return Ok(None);
    };
    match protocol::network::open_control(
        &profile.host,
        profile.control_port,
        profile.ca_der,
        Access::Unpair {
            id: profile.id,
            token: profile.token,
        },
    )
    .await
    {
        Ok((_, Reply::Saved)) => {}
        Ok(_) => hbb_common::bail!("Unexpected unpair response"),
        Err(error) => match error
            .get_ref()
            .and_then(|reason| reason.downcast_ref::<protocol::Rejection>())
        {
            // An earlier attempt or another administrator may have revoked this credential.
            Some(protocol::Rejection::Unauthorized) => {}
            Some(protocol::Rejection::Conflict) => {
                hbb_common::bail!("请先配对另一台管理员设备，再取消本机配对");
            }
            Some(_) => return Err(error).context("服务端拒绝取消本机配对"),
            None => {
                log::warn!("Cannot confirm removal from personal server: {error}");
                return Ok(Some(error.to_string()));
            }
        },
    }
    forget_local().await?;
    Ok(None)
}

pub(super) async fn forget_local() -> ResultType<()> {
    save(String::new()).await
}

async fn save(value: String) -> ResultType<()> {
    hbb_common::tokio::task::spawn_blocking(move || -> ResultType<()> {
        let path = Config2::file();
        let previous = stored_profile(&path)?;
        #[cfg(windows)]
        {
            let mut options = crate::ipc::get_options();
            if value.is_empty() {
                options.remove(OPTION);
            } else {
                options.insert(OPTION.to_owned(), value.clone());
            }
            crate::ipc::set_options(options)?;
        }
        Config::set_option(OPTION.to_owned(), value.clone());
        match stored_profile(&path) {
            Ok(stored) if stored.as_ref() == (!value.is_empty()).then_some(&value) => Ok(()),
            Ok(stored) => {
                log::warn!("Personal pairing credential change was not persisted");
                Config::set_option(OPTION.to_owned(), stored.unwrap_or_default());
                hbb_common::bail!("本机配对凭据变更未保存");
            }
            Err(error) => {
                log::warn!("Could not verify personal pairing credential change: {error:#}");
                Config::set_option(OPTION.to_owned(), previous.unwrap_or_default());
                Err(error)
            }
        }
    })
    .await?
}

fn stored_profile(path: &std::path::Path) -> ResultType<Option<String>> {
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("无法读取本机配对配置"),
    };
    #[derive(serde::Deserialize)]
    struct DiskOptions {
        #[serde(default)]
        options: std::collections::HashMap<String, String>,
    }
    let mut config: DiskOptions = hbb_common::toml::from_str(&contents)
        .map_err(|_| hbb_common::anyhow::anyhow!("无法解析本机配对配置"))?;
    Ok(config.options.remove(OPTION))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguish_removed_credential_from_unreadable_options() -> ResultType<()> {
        let path = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::write(&path, format!("[options]\n{OPTION} = 'credential'\n"))?;
        assert_eq!(stored_profile(&path)?.as_deref(), Some("credential"));
        std::fs::write(&path, "options = false")?;
        assert!(stored_profile(&path).is_err());
        std::fs::write(&path, "[options]\n")?;
        assert_eq!(stored_profile(&path)?, None);
        std::fs::remove_file(path)?;
        Ok(())
    }
}

#[cfg(windows)]
fn protect(bytes: &[u8], seal: bool) -> ResultType<Vec<u8>> {
    use std::{io, ptr, slice};
    use winapi::um::{
        dpapi::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_LOCAL_MACHINE,
            CRYPTPROTECT_UI_FORBIDDEN,
        },
        winbase::LocalFree,
        wincrypt::DATA_BLOB,
    };
    let mut source = DATA_BLOB {
        cbData: u32::try_from(bytes.len())?,
        pbData: bytes.as_ptr() as *mut _,
    };
    let mut output = DATA_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };
    let result = unsafe {
        if seal {
            CryptProtectData(
                &mut source,
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_LOCAL_MACHINE | CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &mut source,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if result == 0 {
        return Err(io::Error::last_os_error())
            .context("Windows DPAPI failed to protect the personal profile");
    }
    let bytes = unsafe {
        let bytes = slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        bytes
    };
    Ok(bytes)
}

#[cfg(target_os = "android")]
fn protect(bytes: &[u8], seal: bool) -> ResultType<Vec<u8>> {
    let value = scrap::android::ffi::personal_credential(&crate::encode64(bytes), seal)?;
    Ok(crate::decode64(&value)?)
}

#[cfg(not(any(windows, target_os = "android")))]
fn protect(_bytes: &[u8], _seal: bool) -> ResultType<Vec<u8>> {
    hbb_common::bail!("Personal client credentials are supported on Windows and Android")
}
