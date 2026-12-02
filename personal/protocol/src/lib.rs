use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

#[cfg(feature = "network")]
pub mod network;

pub const VERSION: u16 = 1;
pub const CONTROL_PORT: u16 = 21116;
pub const RELAY_PORT: u16 = 21117;
pub const HEARTBEAT_SECS: u64 = 15;
pub const LEASE_SECS: u64 = 45;
pub const MAX_FRAME: usize = 96 * 1024;
pub const MAX_SIGNAL: usize = 32 * 1024;

pub type Secret = [u8; 32];
pub type SessionId = [u8; 16];

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub enum EnrollmentCode {
    Generated(Secret),
    Fixed(String),
}

pub fn valid_fixed_code(code: &str) -> bool {
    code.len() <= 256
        && (12..=64).contains(&code.chars().count())
        && code == code.trim()
        && !code.chars().any(char::is_control)
        && !(code.len() == 64 && code.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roles {
    pub admin: bool,
    pub control: bool,
    pub host: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub alias: String,
    pub platform: String,
    pub tags: Vec<String>,
    pub note: String,
    pub roles: Roles,
    pub online: bool,
    pub last_seen: Option<u64>,
    pub wake_configured: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    Desktop,
    Files,
    Terminal,
    Tunnel,
    ExtendedDisplay,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum Ice {
    Offer(String),
    Answer(String),
    Candidate(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelaySide {
    #[default]
    Controller,
    Host,
}

impl RelaySide {
    pub fn index(self) -> usize {
        match self {
            Self::Controller => 0,
            Self::Host => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rejection {
    Version,
    Unauthorized,
    Invalid,
    InvalidFixedCode,
    FixedPairingRate,
    Busy,
    Offline,
    Conflict,
    RelayFull,
    WakeUnavailable,
    Internal,
}

impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Version => "Unsupported personal server protocol version",
            Self::Unauthorized => "Device is not authorized",
            Self::Invalid => "Invalid personal server request",
            Self::InvalidFixedCode => "Use a 12–64 character fixed pairing code. A 64-digit hexadecimal code is reserved for temporary codes.",
            Self::FixedPairingRate => "Too many fixed pairing attempts. Try again in one minute or use a temporary code.",
            Self::Busy => "Personal server is busy",
            Self::Offline => "Device is offline",
            Self::Conflict => "Device is already paired or operation conflicts with its role",
            Self::RelayFull => "Personal relay is at capacity",
            Self::WakeUnavailable => "No configured way to wake this device",
            Self::Internal => "Personal server error",
        })
    }
}

impl std::error::Error for Rejection {}

#[derive(Serialize, Deserialize)]
pub struct Hello {
    pub version: u16,
    pub request: Access,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Access {
    Enroll {
        code: EnrollmentCode,
        id: String,
        public_key: Secret,
        alias: String,
        platform: String,
    },
    EnrollRecoverable {
        code: EnrollmentCode,
        id: String,
        public_key: Secret,
        alias: String,
        platform: String,
        retry_key: Secret,
    },
    Authenticate {
        id: String,
        token: Secret,
        listen: bool,
        #[serde(default)]
        trickle_ice: bool,
    },
    Unpair {
        id: String,
        token: Secret,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Ping,
    Devices,
    CreateCode {
        roles: Roles,
    },
    SetFixedCode {
        roles: Roles,
        code: String,
    },
    ClearFixedCode,
    Edit {
        id: String,
        alias: String,
        tags: Vec<String>,
        note: String,
        roles: Roles,
    },
    Revoke {
        id: String,
    },
    Connect {
        target: String,
        kind: SessionKind,
    },
    Signal {
        session: SessionId,
        ice: Ice,
    },
    UseRelay {
        session: SessionId,
    },
    SelectDirect {
        session: SessionId,
    },
    Close {
        session: SessionId,
    },
    GetWake {
        id: String,
    },
    SetWake {
        id: String,
        mac: Option<[u8; 6]>,
        via: Option<String>,
    },
    Wake {
        id: String,
    },
    WakeResult {
        request: SessionId,
        sent: bool,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Reply {
    Enrolled {
        token: Secret,
        roles: Roles,
    },
    Authenticated {
        roles: Roles,
    },
    Error {
        reason: Rejection,
    },
    Pong,
    Devices {
        devices: Vec<Device>,
    },
    PairCode {
        code: Secret,
        valid_seconds: u64,
    },
    Saved,
    Session {
        session: SessionId,
        peer: String,
        peer_ip: std::net::IpAddr,
        peer_key: Secret,
        kind: SessionKind,
        side: RelaySide,
        #[serde(default)]
        trickle_ice: bool,
    },
    Signal {
        session: SessionId,
        ice: Ice,
    },
    Direct {
        session: SessionId,
    },
    Relay {
        session: SessionId,
        ticket: Secret,
        side: RelaySide,
        bitrate_mbps: u32,
    },
    Closed {
        session: SessionId,
    },
    SendWake {
        request: SessionId,
        mac: [u8; 6],
    },
    WakeConfiguration {
        mac: Option<[u8; 6]>,
        via: Option<String>,
        router_available: bool,
    },
    WakeSent,
}

#[derive(Serialize, Deserialize)]
pub struct RelayHello {
    pub session: SessionId,
    pub side: RelaySide,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RelayReply {
    Challenge { nonce: Secret },
    Ready,
    Error { reason: Rejection },
}

pub fn relay_proof_input(hello: &RelayHello, nonce: &Secret) -> [u8; 70] {
    let mut input = [0; 70];
    input[..21].copy_from_slice(b"rd-personal/relay/v1\0");
    input[21..37].copy_from_slice(&hello.session);
    input[37] = hello.side.index() as u8;
    input[38..].copy_from_slice(nonce);
    input
}

pub async fn read<T: DeserializeOwned>(io: &mut (impl AsyncRead + Unpin)) -> io::Result<T> {
    let len = io.read_u32().await? as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid frame length",
        ));
    }
    let mut data = vec![0; len];
    io.read_exact(&mut data).await?;
    serde_json::from_slice(&data).map_err(io::Error::other)
}

#[derive(Default)]
pub struct Reader {
    prefix: [u8; 4],
    header_bytes: usize,
    payload: Vec<u8>,
    payload_bytes: usize,
}

impl Reader {
    pub async fn read<T: DeserializeOwned>(
        &mut self,
        io: &mut (impl AsyncRead + Unpin),
    ) -> io::Result<T> {
        while self.header_bytes < self.prefix.len() {
            self.header_bytes += read_some(io, &mut self.prefix[self.header_bytes..]).await?;
        }
        if self.payload.is_empty() {
            let len = u32::from_be_bytes(self.prefix) as usize;
            if len == 0 || len > MAX_FRAME {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid frame length",
                ));
            }
            self.payload.resize(len, 0);
        }
        while self.payload_bytes < self.payload.len() {
            self.payload_bytes += read_some(io, &mut self.payload[self.payload_bytes..]).await?;
        }
        let value = serde_json::from_slice(&self.payload).map_err(io::Error::other)?;
        *self = Self::default();
        Ok(value)
    }
}

async fn read_some(io: &mut (impl AsyncRead + Unpin), data: &mut [u8]) -> io::Result<usize> {
    let size = io.read(data).await?;
    if size == 0 {
        Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "connection closed during a frame",
        ))
    } else {
        Ok(size)
    }
}

pub async fn write<T: Serialize>(
    io: &mut (impl AsyncWrite + Unpin),
    message: &T,
) -> io::Result<()> {
    let mut data = Vec::with_capacity(128);
    data.extend_from_slice(&[0; 4]);
    serde_json::to_writer(&mut data, message).map_err(io::Error::other)?;
    let len = data.len() - 4;
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "frame exceeds limit",
        ));
    }
    data[..4].copy_from_slice(&(len as u32).to_be_bytes());
    io.write_all(&data).await?;
    io.flush().await
}
