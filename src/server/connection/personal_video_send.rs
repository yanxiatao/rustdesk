use std::{collections::HashSet, sync::Arc, time::Duration};

use base::message_proto::{video_frame::Union, Message};
use hbb_common::{
    anyhow::{anyhow, ensure, Context},
    log,
    protobuf::Message as _,
    tokio::{self, sync::mpsc, time::Instant},
    webrtc::WebRTCStream,
    ResultType,
};

const MIN_KEYFRAME_BYTES: u32 = 2 * 128 * 1024;
pub(super) const LOW_BANDWIDTH_KBPS: u32 = 8_000;

type QueuedVideo = (tokio::time::Instant, Arc<Message>);

const MAX_QUEUED_VIDEO_AGE: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(super) struct VideoFreshness {
    needs_keyframe: HashSet<i32>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum VideoAdmission {
    Send,
    Drop,
    Refresh(usize),
}

impl VideoFreshness {
    pub(super) fn admit(
        &mut self,
        message: &Message,
        age: Duration,
        expire: bool,
    ) -> VideoAdmission {
        if !expire && self.needs_keyframe.is_empty() {
            return VideoAdmission::Send;
        }
        let video = message.video_frame();
        let encoded = match video.union.as_ref() {
            Some(
                Union::Vp8s(frames)
                | Union::Vp9s(frames)
                | Union::Av1s(frames)
                | Union::H264s(frames)
                | Union::H265s(frames),
            ) => frames,
            _ => {
                self.needs_keyframe.remove(&video.display);
                return VideoAdmission::Send;
            }
        };
        let key = encoded.frames.first().is_some_and(|frame| frame.key);
        if expire && age >= MAX_QUEUED_VIDEO_AGE && video.personal_display_probe == 0 {
            let newly_waiting = self.needs_keyframe.insert(video.display);
            return if newly_waiting || key {
                VideoAdmission::Refresh(video.display as usize)
            } else {
                VideoAdmission::Drop
            };
        }
        if key {
            self.needs_keyframe.remove(&video.display);
        } else if self.needs_keyframe.contains(&video.display) {
            return VideoAdmission::Drop;
        }
        VideoAdmission::Send
    }
}

pub(super) struct WeakVideoWrite {
    queued_at: Instant,
    started_at: Instant,
    display: usize,
    bytes: u32,
}

impl WeakVideoWrite {
    pub(super) fn new(queued_at: Instant, message: &Message) -> Self {
        Self {
            queued_at,
            started_at: Instant::now(),
            display: message.video_frame().display as usize,
            bytes: message.cached_size(),
        }
    }

    pub(super) fn finish(self, connection: i32) {
        let elapsed = self.started_at.elapsed();
        let queue_age = self.started_at.saturating_duration_since(self.queued_at);
        if self.bytes > 0 {
            crate::server::video_service::VIDEO_QOS
                .lock()
                .unwrap()
                .personal_video_write(connection, self.bytes, elapsed);
        }
        crate::server::video_service::notify_video_frame_fetched(
            self.display,
            connection,
            Some(self.queued_at.into()),
        );
        log::trace!(
            target: "personal_video",
            "Personal video sent: id={connection}, display={}, bytes={}, queued={queue_age:?}, write={elapsed:?}",
            self.display,
            self.bytes,
        );
    }
}

pub(super) async fn prefetch_while_sending(
    write: impl std::future::Future<Output = ResultType<()>>,
    incoming: &mut mpsc::UnboundedReceiver<QueuedVideo>,
    next: &mut Option<QueuedVideo>,
    notify: impl FnOnce(tokio::time::Instant, &Message),
) -> ResultType<()> {
    tokio::pin!(write);
    tokio::select! {
        biased;
        result = &mut write => result,
        Some((instant, message)) = incoming.recv() => {
            notify(instant, &message);
            // Finish the SCTP fragments before making another message available to send.
            write.await?;
            *next = Some((instant, message));
            Ok(())
        }
    }
}

pub(super) struct VideoSender {
    stream: WebRTCStream,
    messages: mpsc::Sender<Arc<Message>>,
    finished: mpsc::Receiver<ResultType<()>>,
    sending: bool,
}

impl VideoSender {
    pub(super) fn needs_separate_send(message: &Message, limited: bool) -> bool {
        if !message.has_video_frame() {
            return false;
        }
        // With a saturated SCTP queue, even a small delta can block the input reader.
        if limited {
            return true;
        }
        // Only offload keyframes at least twice the SCTP pending queue capacity (128 KiB).
        // The personal video services cache the protobuf size before dispatching the frame.
        if message.cached_size() < MIN_KEYFRAME_BYTES {
            return false;
        }
        matches!(
            message.video_frame().union.as_ref(),
            Some(Union::Vp8s(frames) | Union::Vp9s(frames) | Union::Av1s(frames)
                | Union::H264s(frames) | Union::H265s(frames)) if frames.frames.iter().any(|frame| frame.key)
        )
    }

    pub(super) fn new(stream: &WebRTCStream) -> Self {
        let mut writer = stream.clone();
        let (messages, mut queued) = mpsc::channel::<Arc<Message>>(1);
        let (results, finished) = mpsc::channel(1);
        tokio::spawn(async move {
            while let Some(message) = queued.recv().await {
                let result = writer.send(message.as_ref()).await;
                let failed = result.is_err();
                if results.send(result).await.is_err() || failed {
                    break;
                }
            }
        });
        Self {
            stream: stream.clone(),
            messages,
            finished,
            sending: false,
        }
    }

    pub(super) fn is_sending(&self) -> bool {
        self.sending
    }

    pub(super) fn start(&mut self, message: Arc<Message>) -> ResultType<()> {
        ensure!(!self.sending, "Previous video message is still sending");
        self.messages
            .try_send(message)
            .map_err(|error| anyhow!("Video sender unavailable: {error}"))?;
        self.sending = true;
        Ok(())
    }

    pub(super) async fn finish(&mut self) -> ResultType<()> {
        let result = self.finished.recv().await.context("Video sender stopped")?;
        self.sending = false;
        result
    }
}

impl Drop for VideoSender {
    fn drop(&mut self) {
        if self.sending {
            // A WebRTC send is not cancel-safe. Close the data channel so a partial message
            // cannot be followed by any more writes when the session ends during a send.
            self.stream.close_detached();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base::message_proto::{EncodedVideoFrame, EncodedVideoFrames, VideoFrame};

    #[test]
    fn personal_weak_video_waits_for_a_new_keyframe_only_on_the_affected_display() {
        fn frame(display: i32, key: bool) -> Message {
            let mut message = Message::new();
            let video = message.mut_video_frame();
            video.display = display;
            video.set_h265s(EncodedVideoFrames {
                frames: vec![EncodedVideoFrame {
                    key,
                    ..Default::default()
                }],
                ..Default::default()
            });
            message
        }

        let mut freshness = VideoFreshness::default();
        assert_eq!(
            freshness.admit(&frame(2, false), MAX_QUEUED_VIDEO_AGE, true),
            VideoAdmission::Refresh(2)
        );
        assert_eq!(
            freshness.admit(&frame(2, false), Duration::ZERO, false),
            VideoAdmission::Drop
        );
        assert_eq!(
            freshness.admit(&frame(3, false), Duration::ZERO, true),
            VideoAdmission::Send
        );
        let mut probe = frame(2, true);
        probe.mut_video_frame().personal_display_probe = 7;
        assert_eq!(
            freshness.admit(&probe, MAX_QUEUED_VIDEO_AGE, true),
            VideoAdmission::Send
        );
        assert_eq!(
            freshness.admit(&frame(2, false), Duration::ZERO, true),
            VideoAdmission::Send
        );
    }

    #[tokio::test]
    async fn blocked_write_accepts_only_one_next_message_and_preserves_order() {
        let (tx, mut incoming) = mpsc::unbounded_channel();
        let mut next = None;
        for display in [2, 1] {
            let mut message = Message::new();
            message.mut_video_frame().display = display;
            tx.send((tokio::time::Instant::now(), Arc::new(message)))
                .unwrap();
        }
        let (release, blocked) = tokio::sync::oneshot::channel();
        let write = async { Ok(blocked.await?) };
        prefetch_while_sending(write, &mut incoming, &mut next, |_, message| {
            assert_eq!(message.video_frame().display, 2);
            release.send(()).unwrap();
        })
        .await
        .unwrap();
        assert_eq!(next.take().unwrap().1.video_frame().display, 2);
        let failed = async { Err(anyhow!("closed")) };
        assert!(prefetch_while_sending(failed, &mut incoming, &mut next, |_, _| {
            panic!("Acknowledged another frame after the send failed")
        })
        .await
        .is_err());
        assert!(next.is_none());
        assert_eq!(incoming.try_recv().unwrap().1.video_frame().display, 1);
    }

    #[test]
    fn limited_stream_keeps_small_prediction_sends_out_of_the_input_loop() {
        let mut video = VideoFrame::new();
        video.set_h265s(EncodedVideoFrames {
            frames: vec![EncodedVideoFrame {
                data: vec![1; 780].into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let mut message = Message::new();
        message.set_video_frame(video);
        message.compute_size();

        assert!(VideoSender::needs_separate_send(&message, true));
        assert!(!VideoSender::needs_separate_send(&message, false));
        assert!(!VideoSender::needs_separate_send(&Message::new(), true));
    }
}
