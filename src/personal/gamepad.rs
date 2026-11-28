use super::session::{self, Command};
use hbb_common::{anyhow::anyhow, log, ResultType};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};
use vigem_client::{Client, TargetId, XButtons, XGamepad, XRequestNotification, Xbox360Wired};

pub(crate) struct Gamepads {
    sender: mpsc::SyncSender<Command>,
    active: Arc<AtomicBool>,
}

impl Drop for Gamepads {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

fn next_command(
    receiver: &mpsc::Receiver<Command>,
    active: &AtomicBool,
) -> Result<Command, mpsc::RecvTimeoutError> {
    let command = receiver.recv_timeout(Duration::from_millis(8));
    if active.load(Ordering::Acquire) {
        command
    } else {
        Err(mpsc::RecvTimeoutError::Disconnected)
    }
}

fn reply(sender: &crate::server::Sender, value: serde_json::Value) {
    if sender
        .send((
            hbb_common::tokio::time::Instant::now(),
            Arc::new(session::message(value.to_string())),
        ))
        .is_err()
    {
        log::trace!("Gamepad connection closed");
    }
}

struct Pad {
    target: Xbox360Wired<Client>,
    notification: std::pin::Pin<Box<XRequestNotification>>,
}

impl Pad {
    fn open(active: &AtomicBool) -> ResultType<Option<Self>> {
        let client =
            Client::connect().map_err(|error| anyhow!("需要安装 ViGEmBus 1.22.0：{error}"))?;
        let mut target = Xbox360Wired::new(client, TargetId::XBOX360_WIRED);
        if !active.load(Ordering::Acquire) {
            return Ok(None);
        }
        target.plugin()?;
        target.wait_ready()?;
        if !active.load(Ordering::Acquire) {
            target.unplug()?;
            return Ok(None);
        }
        let mut notification = Box::pin(target.request_notification()?);
        notification.as_mut().request();
        Ok(Some(Self {
            target,
            notification,
        }))
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        if let Err(error) = self.target.update(&XGamepad::default()) {
            hbb_common::throttled_log!(
                Duration::from_secs(5),
                warn,
                "Failed to neutralize gamepad: {error}"
            );
        }
        if let Err(error) = self.target.unplug() {
            hbb_common::throttled_log!(
                Duration::from_secs(5),
                warn,
                "Failed to unplug gamepad: {error}"
            );
        }
    }
}

impl Gamepads {
    pub(crate) fn start(replies: crate::server::Sender) -> ResultType<Self> {
        let (sender, receiver) = mpsc::sync_channel::<Command>(32);
        let active = Arc::new(AtomicBool::new(true));
        let worker_active = Arc::clone(&active);
        thread::Builder::new().name("personal-gamepad".into()).spawn(move || {
            let mut pads: [Option<Pad>; 4] = std::array::from_fn(|_| None);
            loop {
                match next_command(&receiver, &worker_active) {
                    Ok(Command::Gamepad { index, connected, buttons, lx, ly, rx, ry, lt, rt }) => {
                        let result = (|| -> ResultType<()> {
                            let slot = pads.get_mut(index as usize).ok_or_else(|| anyhow!("无效手柄槽位"))?;
                            if !connected {
                                slot.take();
                                reply(&replies, serde_json::json!({"type":"gamepad_status", "index":index, "connected":false}));
                                return Ok(());
                            }
                            if slot.is_none() {
                                let Some(pad) = Pad::open(&worker_active)? else {
                                    return Ok(());
                                };
                                *slot = Some(pad);
                                reply(&replies, serde_json::json!({"type":"gamepad_status", "index":index, "connected":true}));
                            }
                            let pad = slot.as_mut().ok_or_else(|| anyhow!("手柄已断开"))?;
                            if !worker_active.load(Ordering::Acquire) {
                                return Ok(());
                            }
                            pad.target.update(&XGamepad {
                                buttons: XButtons(buttons as u16), left_trigger: lt as u8, right_trigger: rt as u8,
                                thumb_lx: lx as i16, thumb_ly: ly as i16, thumb_rx: rx as i16, thumb_ry: ry as i16,
                            })?;
                            Ok(())
                        })();
                        if let Err(error) = result {
                            if let Some(pad) = pads.get_mut(index as usize) { pad.take(); }
                            hbb_common::throttled_log!(Duration::from_secs(5), warn, "Gamepad {index}: {error}");
                            reply(&replies, serde_json::json!({"type":"error", "index":index, "message":error.to_string()}));
                        }
                    }
                    Ok(_) => log::error!("Non-gamepad command sent to gamepad worker"),
                    Err(mpsc::RecvTimeoutError::Timeout) => {},
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                for (index, slot) in pads.iter_mut().enumerate() {
                    let Some(pad) = slot.as_mut() else { continue; };
                    match pad.notification.as_mut().poll(false) {
                        Ok(Some(state)) => {
                            reply(&replies, serde_json::json!({"type":"rumble", "index":index, "large":state.large_motor, "small":state.small_motor}));
                            pad.notification.as_mut().request();
                        }
                        Ok(None) => {},
                        Err(error) => {
                            hbb_common::throttled_log!(Duration::from_secs(5), warn, "Gamepad feedback failed: {error}");
                            reply(&replies, serde_json::json!({"type":"error", "index":index, "message":error.to_string()}));
                            slot.take();
                        }
                    }
                }
            }
        })?;
        Ok(Self { sender, active })
    }

    pub(crate) fn send(&self, command: Command) -> ResultType<()> {
        self.sender
            .try_send(command)
            .map_err(|error| anyhow!("手柄队列不可用：{error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoked_gamepads_discard_already_queued_input() {
        let (sender, receiver) = mpsc::sync_channel(2);
        let active = Arc::new(AtomicBool::new(true));
        let gamepads = Gamepads {
            sender,
            active: Arc::clone(&active),
        };
        for buttons in [1, 2] {
            gamepads
                .send(Command::Gamepad {
                    index: 0,
                    connected: true,
                    buttons,
                    lx: 0,
                    ly: 0,
                    rx: 0,
                    ry: 0,
                    lt: 0,
                    rt: 0,
                })
                .unwrap();
        }
        assert!(matches!(
            next_command(&receiver, &active),
            Ok(Command::Gamepad { buttons: 1, .. })
        ));
        drop(gamepads);
        assert!(matches!(
            next_command(&receiver, &active),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }
}
