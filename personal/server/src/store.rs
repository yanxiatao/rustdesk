use anyhow::{bail, ensure, Context, Result};
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use rustdesk_personal_protocol::{Roles, Secret, VERSION};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const MAX_DEVICES: usize = 32;
pub const CODE_TTL: u64 = 600;

#[derive(Clone, Serialize, Deserialize)]
pub struct WakeTarget {
    pub mac: [u8; 6],
    pub via: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Record {
    pub public_key: Secret,
    pub token_verifier: Secret,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrollment_salt: Option<Secret>,
    pub alias: String,
    pub platform: String,
    pub roles: Roles,
    pub tags: Vec<String>,
    pub note: String,
    pub wake: Option<WakeTarget>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PairCode {
    pub verifier: Secret,
    pub roles: Roles,
    pub expires: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace_verifier: Option<Secret>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct FixedCode {
    salt: Secret,
    verifier: Secret,
    roles: Roles,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Data {
    pub version: u16,
    pub devices: BTreeMap<String, Record>,
    pub codes: Vec<PairCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_code: Option<FixedCode>,
}

pub struct Store {
    path: PathBuf,
    _lock: File,
    pub data: Data,
}

impl Store {
    pub fn open(dir: &Path, create: bool) -> Result<Self> {
        let lock = dir.join("state.lock");
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = options.open(lock).context("open state lock")?;
        fs2::FileExt::try_lock_exclusive(&lock)
            .context("another server or command owns the state")?;
        let path = dir.join("devices.json");
        let data = match fs::read(&path) {
            Ok(bytes) => {
                ensure!(bytes.len() <= 128 * 1024, "state file exceeds size limit");
                serde_json::from_slice::<Data>(&bytes).context("invalid device state")?
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && create => Data {
                version: VERSION,
                devices: BTreeMap::new(),
                codes: Vec::new(),
                fixed_code: None,
            },
            Err(err) => return Err(err).context("open device state"),
        };
        ensure!(data.version == VERSION, "unsupported state version");
        ensure!(data.devices.len() <= MAX_DEVICES, "too many paired devices");
        Ok(Self {
            path,
            _lock: lock,
            data,
        })
    }

    pub fn replace(&mut self, data: Data) -> Result<()> {
        let parent = self.path.parent().context("state directory is missing")?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(file.as_file_mut(), &data)?;
        file.as_file_mut().write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(&self.path).context("replace device state")?;
        // Once rename succeeds, live authorization decisions must follow the new file.
        self.data = data;
        #[cfg(unix)]
        if let Err(err) = File::open(parent).and_then(|dir| dir.sync_all()) {
            log::error!("failed to sync state directory after rename: {err}");
        }
        Ok(())
    }

    pub fn create_code(&mut self, roles: Roles) -> Result<Secret> {
        self.issue_code(roles, None)
    }

    pub fn recovery_code(&mut self, replace_id: Option<&str>) -> Result<Secret> {
        let replace_verifier = if let Some(id) = replace_id {
            let device = self.data.devices.get(id).context("找不到要替换的设备 ID")?;
            Some(device.token_verifier)
        } else {
            ensure!(
                self.data.devices.len() < MAX_DEVICES,
                "设备已满，请在 recover <状态目录> 后加 --replace <丢失的设备 ID>"
            );
            None
        };
        let roles = Roles {
            admin: true,
            control: true,
            host: true,
        };
        self.issue_code(roles, replace_verifier)
    }

    fn issue_code(&mut self, roles: Roles, replace_verifier: Option<Secret>) -> Result<Secret> {
        let mut next = self.data.clone();
        let now = unix_time();
        next.codes.retain(|entry| entry.expires > now);
        if next.codes.len() >= MAX_DEVICES {
            bail!("too many outstanding codes");
        }
        let code = random::<32>()?;
        next.codes.push(PairCode {
            verifier: verifier(&code),
            roles,
            expires: now + CODE_TTL,
            replace_verifier,
        });
        self.replace(next)?;
        Ok(code)
    }

    pub fn set_fixed_code(&mut self, roles: Roles, code: &str) -> Result<()> {
        let salt = random::<32>()?;
        let mut next = self.data.clone();
        next.fixed_code = Some(FixedCode {
            salt,
            verifier: code_tag(code.as_bytes(), &salt),
            roles,
        });
        self.replace(next)
    }

    pub fn clear_fixed_code(&mut self) -> Result<()> {
        if self.data.fixed_code.is_some() {
            let mut next = self.data.clone();
            next.fixed_code = None;
            self.replace(next)?;
        }
        Ok(())
    }

    pub fn fixed_code_roles(&self, code: &str) -> Option<Roles> {
        let fixed = self.data.fixed_code.as_ref()?;
        hmac::verify(
            &hmac::Key::new(hmac::HMAC_SHA256, code.as_bytes()),
            &fixed.salt,
            &fixed.verifier,
        )
        .ok()?;
        Some(fixed.roles)
    }
}

pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut output = [0; N];
    SystemRandom::new()
        .fill(&mut output)
        .map_err(|_| anyhow::anyhow!("system random source failed"))?;
    Ok(output)
}

pub fn verifier(secret: &Secret) -> Secret {
    code_tag(secret, b"rd-personal/auth/v1")
}

pub fn enrollment_token(retry_key: &Secret, salt: &Secret) -> Secret {
    code_tag(retry_key, salt)
}

fn code_tag(secret: &[u8], domain: &[u8]) -> Secret {
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret), domain);
    let mut output = [0; 32];
    output.copy_from_slice(tag.as_ref());
    output
}

pub fn verify(secret: &Secret, expected: &Secret) -> bool {
    hmac::verify(
        &hmac::Key::new(hmac::HMAC_SHA256, secret),
        b"rd-personal/auth/v1",
        expected,
    )
    .is_ok()
}

pub fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

pub fn valid_text(text: &str, max: usize) -> bool {
    text.len() <= max && !text.chars().any(char::is_control)
}
