use hbb_common::{log, ResultType};
use scrap::{hwcodec::DecodedRamFrame, ImageFormat, ImageRgb};
use std::{
    sync::mpsc::{self, SyncSender},
    thread::{self, JoinHandle},
    time::Duration,
};

pub(super) struct Renderer {
    input: SyncSender<(usize, DecodedRamFrame)>,
    worker: JoinHandle<()>,
}

impl Renderer {
    pub(super) fn start(
        mut present: impl FnMut(usize, &mut ImageRgb) + Send + 'static,
    ) -> ResultType<Self> {
        // A handoff without buffering overlaps decoding and conversion without
        // queueing extra frames or waiting for a subsequent frame to present.
        let (input, frames) = mpsc::sync_channel::<(usize, DecodedRamFrame)>(0);
        let worker = thread::Builder::new()
            .name("h265-rgb".into())
            .spawn(move || {
                let mut rgb = ImageRgb::new(ImageFormat::ARGB, crate::get_dst_align_rgba());
                while let Ok((display, frame)) = frames.recv() {
                    match frame.to_rgb(&mut rgb) {
                        Ok(()) => present(display, &mut rgb),
                        Err(err) => hbb_common::throttled_log!(
                            Duration::from_secs(5),
                            warn,
                            "H.265 color conversion failed for display {display}: {err}"
                        ),
                    }
                }
            })?;
        Ok(Self { input, worker })
    }

    pub(super) fn render(&self, display: usize, frame: DecodedRamFrame) -> ResultType<()> {
        self.input
            .send((display, frame))
            .map_err(|_| hbb_common::anyhow::anyhow!("H.265 render worker exited"))
    }

    pub(super) fn finish(self) {
        drop(self.input);
        if self.worker.join().is_err() {
            log::error!("H.265 render worker panicked");
        }
    }
}
