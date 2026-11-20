use hbb_common::{log, ResultType};
use std::{ptr, sync::Mutex};
use windows::{
    core::PCWSTR,
    Win32::{
        Media::Audio::{
            eMultimedia, eRender, Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator,
            MMDeviceEnumerator,
        },
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_MULTITHREADED,
        },
    },
};

struct Output {
    id: Vec<u16>,
    previous: bool,
    sessions: usize,
}

static OUTPUT: Mutex<Option<Output>> = Mutex::new(None);

pub struct MuteGuard;

struct Com;

impl Com {
    fn enter() -> ResultType<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        }
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

impl MuteGuard {
    pub fn start() -> ResultType<Self> {
        let mut output = OUTPUT.lock().unwrap();
        if let Some(active) = output.as_mut() {
            active.sessions += 1;
            return Ok(Self);
        }
        let _com = Com::enter()?;
        let value = unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let id = device.GetId()?;
            let mut wide = id.as_wide().to_vec();
            CoTaskMemFree(Some(id.as_ptr().cast()));
            wide.push(0);
            let previous = volume.GetMute()?.as_bool();
            if !previous {
                volume.SetMute(true, ptr::null())?;
            }
            Output {
                id: wide,
                previous,
                sessions: 1,
            }
        };
        *output = Some(value);
        Ok(Self)
    }
}

impl Drop for MuteGuard {
    fn drop(&mut self) {
        let release = || -> ResultType<()> {
            let mut output = OUTPUT.lock().unwrap();
            let Some(active) = output.as_mut() else {
                return Ok(());
            };
            active.sessions -= 1;
            if active.sessions != 0 {
                return Ok(());
            }
            let active = output
                .take()
                .ok_or_else(|| hbb_common::anyhow::anyhow!("Muted audio endpoint was lost"))?;
            if !active.previous {
                let _com = Com::enter()?;
                unsafe {
                    let devices: IMMDeviceEnumerator =
                        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                    let device = devices.GetDevice(PCWSTR::from_raw(active.id.as_ptr()))?;
                    let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
                    volume.SetMute(false, ptr::null())?;
                }
            }
            Ok(())
        };
        let task = move || {
            if let Err(err) = release() {
                log::error!("Failed to restore the personal session audio endpoint: {err:#}");
            }
        };
        match hbb_common::tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(task);
            }
            Err(_) => task(),
        }
    }
}
