use super::*;
use crate::personal::{
    microphone::{status, CableMissing, Sink},
    session,
};
use hbb_common::anyhow::anyhow;

impl Connection {
    fn personal_microphone_allowed(&self) -> bool {
        self.personal_grant.is_some()
            && self.is_authed_remote_conn()
            && self.peer_keyboard_enabled()
            && self.audio
    }

    pub(super) async fn handle_personal_microphone(&mut self, run: u64, enabled: bool) {
        self.release_stopped_personal_microphone();
        let state = if !enabled {
            if self
                .personal_microphone
                .as_ref()
                .is_some_and(|sink| sink.run == run)
            {
                self.personal_microphone.take();
            }
            Ok("off")
        } else if !self.personal_microphone_allowed() {
            Err(anyhow!("此会话没有远控和音频权限"))
        } else if self.voice_calling {
            Err(anyhow!("请先结束 RustDesk 语音通话"))
        } else if self.personal_microphone.is_some() {
            Err(anyhow!("此会话已有麦克风转发"))
        } else if let Some(events) = self.inner.tx.clone() {
            Sink::start(run, events).await.map(|sink| {
                self.personal_microphone = Some(sink);
                "ready"
            })
        } else {
            Err(anyhow!("远控会话已关闭"))
        };
        let response = match state {
            Ok(state) => status(run, state, ""),
            Err(error) => {
                hbb_common::throttled_log!(
                    std::time::Duration::from_secs(5),
                    warn,
                    "Failed to start virtual microphone: {error:#}"
                );
                let state = if error.is::<CableMissing>() {
                    "missing_driver"
                } else {
                    "error"
                };
                status(run, state, &error.to_string())
            }
        };
        self.send(session::message(response)).await;
    }

    pub(super) async fn handle_personal_mic_frame(&mut self, frame: PersonalMicFrame) {
        self.release_stopped_personal_microphone();
        if !self.personal_microphone_allowed() {
            self.stop_personal_microphone("被控端已撤销麦克风转发权限")
                .await;
        } else if let Some(sink) = &self.personal_microphone {
            if let Err(error) = sink.frame(frame) {
                hbb_common::throttled_log!(
                    std::time::Duration::from_secs(5),
                    warn,
                    "Invalid virtual microphone frame: {error:#}"
                );
                self.stop_personal_microphone(&error.to_string()).await;
            }
        }
    }

    pub(super) fn release_stopped_personal_microphone(&mut self) {
        if self.personal_microphone.as_ref().is_some_and(Sink::stopped) {
            self.personal_microphone.take();
        }
    }

    pub(super) async fn stop_personal_microphone(&mut self, message: &str) {
        if let Some(sink) = self.personal_microphone.take() {
            let run = sink.run;
            drop(sink);
            self.send(session::message(status(run, "error", message)))
                .await;
        }
    }
}
