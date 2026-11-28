use super::{decode, decoder, status, valid_packet, PersonalMicFrame, QUEUE_FRAMES, SAMPLE_RATE};
use crate::{
    audio_resampler::{AudioResampler, AudioResamplerConfig},
    server::Sender,
};
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
};
use hbb_common::{anyhow::anyhow, bail, log, tokio::sync::oneshot, ResultType};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

static CABLE_IN_USE: AtomicBool = AtomicBool::new(false);
const IDLE_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Debug, hbb_common::thiserror::Error)]
#[error("Windows 缺少可用的 VB-CABLE。请在被控端安装官方驱动并重启，随后在游戏或会议中选择 CABLE Output。")]
pub(crate) struct CableMissing;

struct CableLease;

impl CableLease {
    fn acquire() -> ResultType<Self> {
        CABLE_IN_USE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| anyhow!("VB-CABLE 已被另一个远控会话使用"))?;
        Ok(Self)
    }
}

impl Drop for CableLease {
    fn drop(&mut self) {
        CABLE_IN_USE.store(false, Ordering::Release);
    }
}

pub(crate) struct Sink {
    pub(crate) run: u64,
    sender: mpsc::SyncSender<PersonalMicFrame>,
    cancelled: Arc<AtomicBool>,
}

impl Sink {
    pub(crate) async fn start(run: u64, events: Sender) -> ResultType<Self> {
        let lease = CableLease::acquire()?;
        let (sender, receiver) = mpsc::sync_channel(QUEUE_FRAMES);
        let (ready, opened) = oneshot::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stopped = cancelled.clone();
        std::thread::Builder::new()
            .name("personal-microphone".into())
            .spawn(move || {
                let renderer = Renderer::open(stopped.clone());
                match renderer {
                    Ok(mut renderer) => {
                        if ready.send(Ok(())).is_ok() {
                            let rendered = renderer.run(run, &receiver, &events, &stopped);
                            drop(renderer);
                            drop(lease);
                            stopped.store(true, Ordering::Release);
                            if let Err(error) = rendered {
                                log::warn!("Personal microphone stopped: {error:#}");
                                if let Err(failure) = send_status(&events, run, "error", &error.to_string()) {
                                    log::trace!("Closed session could not receive microphone error: {failure}");
                                }
                            }
                        }
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
            })?;
        hbb_common::tokio::time::timeout(Duration::from_secs(3), opened)
            .await
            .map_err(|_| anyhow!("打开 Windows 的 VB-CABLE 超时"))???;
        Ok(Self {
            run,
            sender,
            cancelled,
        })
    }

    pub(crate) fn frame(&self, frame: PersonalMicFrame) -> ResultType<()> {
        if frame.run != self.run {
            return Ok(());
        }
        if !valid_packet(&frame.opus) {
            bail!("无效的虚拟麦克风数据包");
        }
        match self.sender.try_send(frame) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => {
                hbb_common::throttled_log!(
                    Duration::from_secs(5),
                    debug,
                    "VB-CABLE Opus queue is full"
                );
            }
            Err(mpsc::TrySendError::Disconnected(_)) if self.stopped() => {
                log::trace!("Discarded microphone frame after the renderer reported its failure");
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                bail!("Windows 虚拟麦克风播放线程意外退出");
            }
        }
        Ok(())
    }

    pub(crate) fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

fn send_status(events: &Sender, run: u64, state: &str, detail: &str) -> ResultType<()> {
    let msg = crate::personal::session::message(status(run, state, detail));
    events.send((hbb_common::tokio::time::Instant::now(), Arc::new(msg)))?;
    Ok(())
}

struct RenderBuffer {
    samples: VecDeque<f32>,
    capacity: usize,
    wrote_pcm: bool,
    committed: bool,
    error: Option<String>,
}

impl RenderBuffer {
    fn new(capacity: usize) -> Self {
        Self {
            samples: VecDeque::with_capacity(capacity),
            capacity,
            wrote_pcm: false,
            committed: false,
            error: None,
        }
    }

    fn push(&mut self, samples: &[f32]) {
        let samples = &samples[samples.len().saturating_sub(self.capacity)..];
        let dropped = (self.samples.len() + samples.len()).saturating_sub(self.capacity);
        self.samples.drain(..dropped);
        self.samples.extend(samples);
    }

    fn fill<T: FromSample<f32> + Copy>(&mut self, output: &mut [T], channels: usize) {
        // The pinned WASAPI backend invokes this again only after the previous
        // callback's ReleaseBuffer succeeded.
        self.committed |= self.wrote_pcm;
        for frame in output.chunks_mut(channels) {
            let sample = self.samples.pop_front();
            self.wrote_pcm |= sample.is_some();
            frame.fill(T::from_sample_(sample.unwrap_or(0.)));
        }
    }
}

struct Renderer {
    _stream: Stream,
    buffer: Arc<Mutex<RenderBuffer>>,
    resampler: AudioResampler,
}

impl Renderer {
    fn open(cancelled: Arc<AtomicBool>) -> ResultType<Self> {
        let host = cpal::default_host();
        let mut cables = host
            .output_devices()?
            .filter(|device| is_cable(device, "cable input"));
        let device = cables.next().ok_or(CableMissing)?;
        if cables.next().is_some() {
            bail!("发现多个同名 CABLE Input。请在 Windows 中仅启用一个 VB-CABLE。");
        }
        if !host
            .input_devices()?
            .any(|device| is_cable(&device, "cable output"))
        {
            return Err(CableMissing.into());
        }
        if host
            .default_output_device()
            .is_some_and(|device| is_cable(&device, "cable input"))
        {
            bail!("CABLE Input 当前是 Windows 默认播放设备。请将默认播放改回扬声器或耳机。");
        }
        let format = device.default_output_config()?;
        let config = format.config();
        let capacity = config.sample_rate.0 as usize / 50 * QUEUE_FRAMES;
        let buffer = Arc::new(Mutex::new(RenderBuffer::new(capacity)));
        let stream = match format.sample_format() {
            SampleFormat::F32 => output::<f32>(&device, &config, &buffer, cancelled)?,
            SampleFormat::I16 => output::<i16>(&device, &config, &buffer, cancelled)?,
            SampleFormat::I32 => output::<i32>(&device, &config, &buffer, cancelled)?,
            other => bail!("VB-CABLE 播放端的混音格式不受支持：{other:?}"),
        };
        let resampler = AudioResampler::new(AudioResamplerConfig {
            input_rate: SAMPLE_RATE,
            output_rate: config.sample_rate.0,
            channels: 1,
        })?;
        stream.play()?;
        Ok(Self {
            _stream: stream,
            buffer,
            resampler,
        })
    }

    fn run(
        &mut self,
        run: u64,
        receiver: &mpsc::Receiver<PersonalMicFrame>,
        events: &Sender,
        cancelled: &AtomicBool,
    ) -> ResultType<()> {
        let mut decoder = decoder()?;
        let mut last_packet = Instant::now();
        let mut reported = false;
        loop {
            let packet = receiver.recv_timeout(Duration::from_millis(20));
            if cancelled.load(Ordering::Acquire)
                || matches!(packet, Err(mpsc::RecvTimeoutError::Disconnected))
                || events.is_closed()
            {
                return Ok(());
            }
            {
                let mut buffer = self.buffer.lock().unwrap();
                if let Some(error) = buffer.error.take() {
                    bail!("VB-CABLE 播放失败：{error}");
                }
                if !reported && buffer.committed {
                    send_status(events, run, "active", "")?;
                    reported = true;
                }
            }
            match packet {
                Ok(frame) => {
                    let samples = self.resampler.process(&decode(&mut decoder, &frame)?)?;
                    self.buffer.lock().unwrap().push(&samples);
                    last_packet = Instant::now();
                }
                Err(_) if last_packet.elapsed() >= IDLE_TIMEOUT => {
                    bail!("未收到手机的虚拟麦克风音频");
                }
                Err(_) => {}
            }
        }
    }
}

fn is_cable(device: &Device, endpoint: &str) -> bool {
    device.name().is_ok_and(|name| cable_name(&name, endpoint))
}

fn cable_name(name: &str, endpoint: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with(&format!("{endpoint} (")) && name.contains("vb-audio virtual cable")
}

fn output<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: &StreamConfig,
    buffer: &Arc<Mutex<RenderBuffer>>,
    cancelled: Arc<AtomicBool>,
) -> ResultType<Stream> {
    let channels = config.channels as usize;
    let pcm = buffer.clone();
    let errors = buffer.clone();
    Ok(device.build_output_stream(
        config,
        move |output: &mut [T], _| {
            if cancelled.load(Ordering::Acquire) {
                output.fill(T::from_sample(0.));
                return;
            }
            pcm.lock().unwrap().fill(output, channels);
        },
        move |error| {
            errors.lock().unwrap().error = Some(error.to_string());
        },
        None,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_queue_reports_unexpected_exit_without_replacing_a_reported_device_error() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let stopped = Arc::new(AtomicBool::new(false));
        let sink = Sink {
            run: 42,
            sender,
            cancelled: stopped.clone(),
        };
        drop(receiver);
        let frame = PersonalMicFrame {
            run: 42,
            opus: vec![1].into(),
            ..Default::default()
        };
        assert!(sink.frame(frame.clone()).is_err());
        stopped.store(true, Ordering::Release);
        assert!(sink.stopped());
        assert!(sink.frame(frame).is_ok());
    }

    #[test]
    fn cable_endpoints_match_vb_audio_and_the_correct_direction() {
        let devices = [
            "Speakers (Realtek(R) Audio)",
            "CABLE Input (Custom Device)",
            "CABLE Output (VB-Audio Virtual Cable)",
            "CABLE Input (2- VB-Audio Virtual Cable)",
        ];
        let selected = devices
            .iter()
            .filter(|name| cable_name(name, "cable input"))
            .copied()
            .collect::<Vec<_>>();
        assert_eq!(selected, ["CABLE Input (2- VB-Audio Virtual Cable)"]);
        assert!(cable_name(devices[2], "cable output"));
        assert!(!cable_name(devices[3], "cable output"));
    }

    #[test]
    fn decoded_audio_fills_the_render_buffer_and_the_next_callback_confirms_commit() {
        let mut pcm = [0f32; super::super::FRAME_SAMPLES];
        let input = std::array::from_fn(|i| {
            ((i as f32 * std::f32::consts::TAU * 440. / SAMPLE_RATE as f32).sin() * 12_000.) as i16
        });
        let mut encoder = super::super::encoder().unwrap();
        let mut decoder = decoder().unwrap();
        let frame = super::super::encode(&mut encoder, 42, &input).unwrap();
        let mut buffer = RenderBuffer::new(pcm.len());
        buffer.fill(&mut pcm, 1);
        assert!(pcm.iter().all(|&sample| sample == 0.));
        assert!(!buffer.committed);
        let decoded = decode(&mut decoder, &frame).unwrap();
        buffer.push(&decoded);
        let mut output = [0f32; super::super::FRAME_SAMPLES * 2];
        buffer.fill(&mut output, 2);
        assert!(!buffer.committed);
        assert!(output.iter().any(|&sample| sample.abs() > 0.05));
        assert!(output.chunks_exact(2).all(|frame| frame[0] == frame[1]));
        buffer.fill(&mut output, 2);
        assert!(buffer.committed);
        assert!(output.iter().all(|&sample| sample == 0.));
    }
}
