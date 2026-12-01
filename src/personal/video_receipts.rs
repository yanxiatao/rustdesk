use std::time::Duration;

use hbb_common::{
    log,
    tokio::{self, sync::watch, time},
    webrtc::{WebRTCFeedback, WebRTCStream},
    ResultType,
};

pub(crate) const CAPABILITY: &str = "personal_video_receipts";
pub(crate) const RELAY_CAPABILITY: &str = "personal_relay_video_receipts";
const CHANNEL_ID: u16 = 10;
const SEND_INTERVAL: Duration = Duration::from_millis(33);
const RETRY_TICKS: u8 = 3;

pub(crate) async fn open(stream: &mut WebRTCStream) -> ResultType<WebRTCFeedback> {
    time::timeout(
        Duration::from_secs(2),
        stream.open_feedback_channel(CAPABILITY, CHANNEL_ID),
    )
    .await?
}

pub(crate) fn send_receipts(channel: WebRTCFeedback) -> watch::Sender<u64> {
    let (sender, mut newest) = watch::channel(0);
    tokio::spawn(async move {
        // The channel is negotiated once. A session using a fast preset can stay idle.
        if newest.changed().await.is_err() {
            return;
        }
        let mut tick = time::interval(SEND_INTERVAL);
        tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        let mut last = 0;
        let mut idle_ticks = 0;
        loop {
            tick.tick().await;
            if newest.has_changed().is_err() {
                break;
            }
            let receipt = *newest.borrow_and_update();
            if receipt == 0 {
                continue;
            }
            if receipt == last {
                idle_ticks += 1;
                if idle_ticks < RETRY_TICKS {
                    continue;
                }
            }
            if let Err(err) = channel.send(receipt).await {
                log::warn!("Personal video receipt channel closed: {err:#}");
                break;
            }
            last = receipt;
            idle_ticks = 0;
        }
    });
    sender
}

#[derive(Default)]
pub(crate) struct RelayFeedback {
    newest: u64,
    sent: u64,
    last: Option<time::Instant>,
}

impl RelayFeedback {
    pub(crate) fn observe(&mut self, value: u64) {
        self.newest = self.newest.max(value);
    }

    pub(crate) fn deadline(&self) -> Option<time::Instant> {
        (self.newest > self.sent).then(|| {
            self.last
                .map_or_else(time::Instant::now, |last| last + SEND_INTERVAL)
        })
    }

    pub(crate) fn attach(&mut self, message: &mut base::message_proto::Message) {
        if self
            .deadline()
            .is_some_and(|until| until <= time::Instant::now())
        {
            message.personal_relay_video_receipt = self.newest;
            self.sent = self.newest;
            self.last = Some(time::Instant::now());
        }
    }
}

#[cfg(any(windows, test))]
pub(crate) mod window {
    use super::*;

    const MAX_BYTES: u64 = 48 * 1024;
    const STALL_TIMEOUT: Duration = Duration::from_secs(10);
    // Account for the sequence field and enclosing message length varint.
    const WIRE_OVERHEAD: u64 = 16;

    pub(crate) struct Window {
        max_bytes: u64,
        sent: u64,
        confirmed: u64,
        last_progress: Option<time::Instant>,
    }

    impl Default for Window {
        fn default() -> Self {
            Self {
                max_bytes: MAX_BYTES,
                sent: 0,
                confirmed: 0,
                last_progress: None,
            }
        }
    }

    impl Window {
        pub(crate) fn relay(limit_kbps: u32) -> Self {
            // About 160 ms of the granted rate, with a finite TCP backlog.
            Self {
                max_bytes: (u64::from(limit_kbps) * 20).clamp(MAX_BYTES, 128 * 1024),
                ..Self::default()
            }
        }

        pub(crate) fn has_pending(&self) -> bool {
            self.sent > self.confirmed
        }

        pub(crate) fn can_send(&self, bytes: u32) -> bool {
            let in_flight = self.sent - self.confirmed;
            in_flight == 0 || in_flight + u64::from(bytes) + WIRE_OVERHEAD <= self.max_bytes
        }

        pub(crate) fn reserve(&mut self, bytes: u32) -> u64 {
            if self.sent == self.confirmed {
                self.last_progress = Some(time::Instant::now());
            }
            self.sent += u64::from(bytes) + WIRE_OVERHEAD;
            self.sent
        }

        pub(crate) fn confirm(&mut self, receipt: u64) {
            if receipt > self.confirmed && receipt <= self.sent {
                self.confirmed = receipt;
                self.last_progress = (self.confirmed < self.sent).then(time::Instant::now);
            }
        }

        pub(crate) fn deadline(&self) -> Option<time::Instant> {
            self.last_progress.map(|instant| instant + STALL_TIMEOUT)
        }

        pub(crate) async fn receive(&self, channel: &WebRTCFeedback) -> ResultType<u64> {
            if let Some(deadline) = self.deadline() {
                Ok(time::timeout_at(deadline, channel.receive()).await??)
            } else {
                channel.receive().await
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn personal_weak_video_cumulative_receipt_only_releases_sent_bytes() {
            let mut window = Window::default();
            let first = window.reserve(20_000);
            let second = window.reserve(20_000);
            assert!(!window.can_send(10_000));
            window.confirm(second + 1);
            assert!(!window.can_send(10_000));
            window.confirm(second);
            window.confirm(first);
            assert!(window.can_send(64 * 1024));
            window.reserve(64 * 1024);
            assert!(!window.can_send(1));
        }
    }
}

#[cfg(all(windows, test))]
mod measurement;
