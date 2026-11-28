use std::{
    convert::TryFrom,
    fs::{File, OpenOptions},
    io::{self, Write},
};

#[link(name = "kernel32")]
extern "system" {
    fn QueryPerformanceCounter(ticks: *mut i64) -> i32;
}

pub(super) struct FramePipe(File);

impl FramePipe {
    pub(super) fn open() -> io::Result<Option<Self>> {
        std::env::var_os("PERSONAL_HOST_LAN_PIPE")
            .map(|name| OpenOptions::new().write(true).open(name).map(Self))
            .transpose()
    }

    pub(super) fn write(
        &mut self,
        slot: u64,
        pts_ms: u64,
        key: bool,
        bytes: &[u8],
    ) -> io::Result<()> {
        let len = u32::try_from(bytes.len())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let mut header = [0u8; 32];
        header[..8].copy_from_slice(&slot.to_le_bytes());
        header[8..16].copy_from_slice(&pts_ms.to_le_bytes());
        header[16..20].copy_from_slice(&len.to_le_bytes());
        header[20..24].copy_from_slice(&u32::from(key).to_le_bytes());
        let mut ticks = 0i64;
        if unsafe { QueryPerformanceCounter(&mut ticks) } == 0 {
            return Err(io::Error::last_os_error());
        }
        header[24..].copy_from_slice(&ticks.to_le_bytes());
        self.0.write_all(&header)?;
        self.0.write_all(bytes)
    }
}
