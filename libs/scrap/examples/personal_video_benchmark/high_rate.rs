use super::gpu::{BgraSource, OffscreenGpu};
#[path = "named_pipe.rs"]
mod named_pipe;
use base::message_proto::Message;
use hbb_common::{
    anyhow::{bail, ensure, Context},
    protobuf::Message as _,
    serde_json::{self, json, Value},
    ResultType,
};
use scrap::{
    codec::{Encoder, EncoderCfg, BR_BALANCED},
    hwcodec::{HwRamEncoderConfig, DEFAULT_FPS},
    EncodeInput, EncodeYuvFormat, Pixfmt,
};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

const MARGIN_X: usize = 252;
const MARGIN_Y: usize = 512;
const NANOS_PER_SECOND: u64 = 1_000_000_000;

struct Scene {
    stride: usize,
    rows: usize,
    luma: Vec<u8>,
    high_motion: bool,
}

impl Scene {
    fn new(width: usize, height: usize, high_motion: bool) -> Self {
        let stride = width + MARGIN_X;
        let rows = height + MARGIN_Y;
        let luma = (0..rows)
            .flat_map(|y| {
                (0..stride).map(move |x| {
                    let tile = (x / 117 * 5 + y / 83 * 3) % 7;
                    let even_stroke = (x / 2 + y / 7 + tile) % 5 < 2;
                    let text = y % 23 < 11 && x % (31 + tile * 2) < 22 && even_stroke;
                    let shape = (x / 7 + y / 11) % 41 < 11;
                    if text && tile < 3 {
                        29 + tile as u8 * 17
                    } else if tile < 3 {
                        223 - (y % 9) as u8
                    } else if shape {
                        66 + tile as u8 * 18 + ((x / 3 + y / 5) % 37) as u8
                    } else {
                        45 + ((x / 4 + y / 3 + tile * 9) % 145) as u8
                    }
                })
            })
            .collect();
        Self {
            stride,
            rows,
            luma,
            high_motion,
        }
    }

    fn offset(&self, slot: usize) -> (usize, usize) {
        let (step_x, step_y) = if self.high_motion { (23, 11) } else { (1, 1) };
        (
            slot * step_x % (MARGIN_X + 1),
            slot * step_y % (MARGIN_Y + 1),
        )
    }

    fn bgra(&self) -> Vec<u8> {
        self.luma
            .iter()
            .enumerate()
            .flat_map(|(index, &luma)| {
                let gray = (((i32::from(luma) - 16) * 255 + 109) / 219).clamp(0, 255);
                let (x, y) = (index % self.stride, index / self.stride);
                let tile = ((x / 117 * 5 + y / 83 * 3) % 7) as i32;
                if self.high_motion && tile >= 3 {
                    return [
                        (gray + 28 * (tile - 4)).clamp(0, 255) as u8,
                        (gray + 12 * (tile - 5)).clamp(0, 255) as u8,
                        (gray - 34 * (tile - 4)).clamp(0, 255) as u8,
                        255,
                    ];
                }
                [gray as u8, gray as u8, gray as u8, 255]
            })
            .collect()
    }

    fn copy_y(&self, slot: usize, output: &mut [u8], stride: usize, width: usize) {
        let (left, top) = self.offset(slot);
        for (y, row) in output.chunks_exact_mut(stride).enumerate() {
            let start = (top + y) * self.stride + left;
            row[..width].copy_from_slice(&self.luma[start..start + width]);
        }
    }
}

enum Feed {
    Ram {
        format: EncodeYuvFormat,
        yuv: Vec<u8>,
    },
    Gpu {
        gpu: OffscreenGpu,
        source: BgraSource,
    },
}

impl Feed {
    fn new(
        mode: &str,
        width: usize,
        height: usize,
        scene: &Scene,
        nominal_fps: u32,
        quality: f32,
    ) -> ResultType<(Self, Encoder)> {
        match mode {
            "ram" => {
                let encoder = Encoder::new_with_nvenc_fps(
                    EncoderCfg::HWRAM(HwRamEncoderConfig {
                        name: "hevc_nvenc".to_owned(),
                        mc_name: None,
                        width,
                        height,
                        quality,
                        keyframe_interval: None,
                    }),
                    false,
                    nominal_fps,
                )?;
                let format = encoder.yuvfmt();
                ensure!(format.pixfmt == Pixfmt::NV12, "expected NV12 input");
                let yuv = vec![128; format.u + format.stride[1] * (height / 2)];
                Ok((Self::Ram { format, yuv }, encoder))
            }
            "d3d11" | "d3d11-h264" => {
                let gpu = OffscreenGpu::new(width, height)?;
                let source = gpu.create_bgra_source(&scene.bgra(), scene.stride, scene.rows)?;
                let mut config = gpu.encoder_config(mode == "d3d11");
                if let EncoderCfg::VRAM(config) = &mut config {
                    config.quality = quality;
                }
                let encoder = Encoder::new_with_nvenc_fps(config, false, nominal_fps)?;
                Ok((Self::Gpu { gpu, source }, encoder))
            }
            _ => bail!("unknown input {mode}; expected ram, d3d11 or d3d11-h264"),
        }
    }

    fn input(&mut self, scene: &Scene, slot: usize) -> EncodeInput<'_> {
        match self {
            Self::Ram { format, yuv } => {
                scene.copy_y(
                    slot,
                    &mut yuv[..format.stride[0] * format.h],
                    format.stride[0],
                    format.w,
                );
                EncodeInput::YUV(yuv)
            }
            Self::Gpu { gpu, source } => {
                let (left, top) = scene.offset(slot);
                gpu.copy_bgra_source(source, left, top);
                EncodeInput::Texture((gpu.texture(), 0))
            }
        }
    }
}

fn elapsed_ns(start: Instant) -> u64 {
    start.elapsed().as_nanos() as u64
}

fn wait_until(origin: Instant, deadline_ns: u64, spin: bool) {
    loop {
        let remaining = deadline_ns.saturating_sub(elapsed_ns(origin));
        if remaining == 0 {
            return;
        }
        if !spin {
            std::thread::sleep(Duration::from_nanos(remaining));
        } else if remaining > 500_000 {
            std::thread::sleep(Duration::from_nanos(remaining - 500_000));
        } else {
            std::hint::spin_loop();
        }
    }
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThread() -> winapi::shared::ntdef::HANDLE;
    fn QueryThreadCycleTime(thread: winapi::shared::ntdef::HANDLE, cycles: &mut u64) -> i32;
}

fn thread_cycles() -> ResultType<u64> {
    let mut cycles = 0;
    if unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(cycles)
}

fn statistics(mut observations: Vec<u64>) -> Value {
    observations.sort_unstable();
    let percentile =
        |percent: usize| observations[(observations.len() * percent).div_ceil(100) - 1];
    json!({
        "p50": percentile(50), "p95": percentile(95), "p99": percentile(99),
        "max": observations[observations.len() - 1],
    })
}

struct Sample {
    slot: usize,
    released_ns: u64,
    submitted_ns: u64,
    ready_ns: u64,
    encoded_ns: u64,
    complete_ns: u64,
    wire_bytes: usize,
    keyframe: bool,
    pts_ms: i64,
}

impl Sample {
    fn json(&self) -> Value {
        json!([
            self.slot,
            self.released_ns,
            self.submitted_ns,
            self.ready_ns,
            self.encoded_ns,
            self.complete_ns,
            self.wire_bytes,
            self.keyframe,
            self.pts_ms,
        ])
    }
}

pub fn run(output: &Path, args: &[String]) -> ResultType<()> {
    let [mode, height_arg, cadence, seconds_arg, rest @ ..] = args else {
        bail!("usage: personal_video_benchmark <output> --high-rate <ram|d3d11|d3d11-h264> <576|720|1080|4320> <unlimited|paced|paced-sleep|paced-service|paced-service-lan|paced-service-phase|paced-service-phase-lan|burst> <2..60 seconds> [nominal fps [quality % [source fps]]]");
    };
    ensure!(
        rest.len() <= 3,
        "expected nominal FPS, quality and source FPS"
    );
    let nominal_fps = rest
        .first()
        .map(|v| v.parse())
        .transpose()?
        .unwrap_or(DEFAULT_FPS as u32);
    ensure!(nominal_fps > 0, "nominal FPS must be positive");
    let quality_percent = rest.get(1).map(|v| v.parse::<u32>()).transpose()?;
    ensure!(
        quality_percent.map_or(true, |v| (1..=2000).contains(&v)),
        "quality must be 1–2000%"
    );
    let quality = quality_percent.map_or(BR_BALANCED, |v| v as f32 * 2.0 / 100.0);
    let (width, height, fps) = match height_arg.as_str() {
        "576" => (1024, 576, None),
        "720" => (1280, 720, Some(480)),
        "1080" => (1920, 1080, Some(280)),
        "4320" => (7680, 4320, None),
        _ => bail!("expected 576, 720, 1080 or 4320"),
    };
    let service_pacing = matches!(
        cadence.as_str(),
        "paced-service" | "paced-service-lan" | "paced-service-phase" | "paced-service-phase-lan"
    );
    let (paced, spin) = match cadence.as_str() {
        "paced" => (true, true),
        "paced-sleep" => (true, false),
        _ if service_pacing => (true, false),
        "burst" | "unlimited" => (false, false),
        _ => bail!("unknown pacing mode {cadence}"),
    };
    let early_wake = matches!(
        cadence.as_str(),
        "paced-service-lan" | "paced-service-phase-lan"
    );
    let keep_phase = matches!(
        cadence.as_str(),
        "paced-service-phase" | "paced-service-phase-lan"
    );
    let unlimited = cadence == "unlimited";
    let fps = if unlimited {
        ensure!(rest.len() < 3, "unlimited mode has no source FPS");
        None
    } else {
        let fps = rest
            .get(2)
            .map(|v| v.parse())
            .transpose()?
            .or(fps)
            .context("fixed-rate tests require a source FPS")?;
        ensure!((1..=480).contains(&fps), "source FPS must be 1–480");
        Some(fps)
    };
    let hevc = mode != "d3d11-h264";
    ensure!(
        hevc || nominal_fps == DEFAULT_FPS as u32,
        "nominal FPS overrides require HEVC NVENC"
    );
    let seconds = seconds_arg.parse::<usize>()?;
    ensure!((2..=60).contains(&seconds), "expected 2..60 seconds");
    let scheduled = fps.map(|fps| fps * seconds);
    let period_ns = fps.map(|fps| NANOS_PER_SECOND / fps as u64);
    let duration_ns = seconds as u64 * NANOS_PER_SECOND;
    let service_period = fps.map_or(Duration::ZERO, |fps| {
        Duration::from_secs_f32(1.0 / fps as f32)
    });
    let scene = Scene::new(width, height, quality_percent.is_some() && mode != "ram");
    let (mut feed, mut encoder) = Feed::new(mode, width, height, &scene, nominal_fps, quality)?;
    let stream_capacity = fps
        .filter(|_| service_pacing)
        .map_or(4 * 1024 * 1024, |fps| {
            (encoder.bitrate() as usize * fps * seconds * 160).div_ceil(nominal_fps as usize)
        });
    let mut stream = Vec::with_capacity(stream_capacity);
    let mut stream_frames = 0;
    let mut samples = Vec::with_capacity(scheduled.unwrap_or(1_000 * seconds));
    let mut last_slot = 0;
    let mut phase = super::pacing::HighFpsPacer::default();
    let mut spin_wait_ns = 0_u64;
    let mut pipe = named_pipe::FramePipe::open()?;
    let cycles_before = thread_cycles()?;
    let origin = Instant::now();
    while scheduled.map_or(true, |scheduled| last_slot < scheduled) {
        let paced_fps = fps.filter(|_| paced);
        if let Some(fps) = paced_fps {
            wait_until(
                origin,
                (last_slot as u64 * NANOS_PER_SECOND).div_ceil(fps as u64),
                spin,
            );
        }
        let began = elapsed_ns(origin);
        if unlimited && began >= duration_ns {
            break;
        }
        let slot = if let Some(fps) = paced_fps {
            (began * fps as u64 / NANOS_PER_SECOND) as usize
        } else {
            last_slot
        };
        if scheduled.is_some_and(|scheduled| slot >= scheduled) {
            break;
        }
        let released_ns = fps.map_or(began, |fps| {
            (slot as u64 * NANOS_PER_SECOND).div_ceil(fps as u64)
        });
        let input = feed.input(&scene, slot);
        let ready_ns = elapsed_ns(origin);
        let pts = (released_ns / 1_000_000) as i64;
        let video = encoder
            .encode_to_message(input, pts)
            .with_context(|| format!("encode {mode} {width}x{height} slot {slot}"))?;
        let encoded_ns = elapsed_ns(origin);
        let frames = if hevc { video.h265s() } else { video.h264s() };
        let [packet] = frames.frames.as_slice() else {
            bail!("expected one video access unit at slot {slot}");
        };
        ensure!(packet.pts == pts, "PTS mismatch at slot {slot}");
        let keyframe = packet.key;
        let mut message = Message::new();
        message.set_video_frame(video);
        let wire = message.write_to_bytes()?;
        let complete_ns = elapsed_ns(origin);
        let video = message.video_frame();
        let frames = if hevc { video.h265s() } else { video.h264s() };
        let packet = &frames.frames[0];
        if let Some(pipe) = pipe.as_mut() {
            pipe.write(slot as u64, pts as u64, keyframe, &packet.data)?;
        }
        if !unlimited || (stream_frames == samples.len() && stream.len() < 8 * 1024 * 1024) {
            stream.extend_from_slice(&packet.data);
            stream_frames += 1;
        }
        samples.push(Sample {
            slot,
            released_ns,
            submitted_ns: began,
            ready_ns,
            encoded_ns,
            complete_ns,
            wire_bytes: wire.len(),
            keyframe,
            pts_ms: pts,
        });
        last_slot = slot + 1;
        if service_pacing {
            let finished = Instant::now();
            let started = origin + Duration::from_nanos(began);
            let remaining = if keep_phase {
                phase.remaining_on_phase(started, finished, service_period)
            } else {
                phase.remaining(started, finished, service_period)
            };
            if !remaining.is_zero() {
                if early_wake {
                    spin_wait_ns +=
                        super::pacing::wait_with_short_tail(finished + remaining).as_nanos() as u64;
                } else {
                    std::thread::sleep(remaining);
                }
            }
        }
    }
    if paced {
        wait_until(origin, duration_ns, spin);
    }
    let total_ns = elapsed_ns(origin);
    drop(pipe);
    let thread_cycles = thread_cycles()?.saturating_sub(cycles_before);
    let bitrate = encoder.bitrate();
    drop(encoder);
    ensure!(samples.len() > 1, "no steady-state frames");

    let full_seconds = (total_ns / NANOS_PER_SECOND) as usize;
    let mut by_second = vec![0_usize; full_seconds + 1];
    let mut bytes_by_second = vec![0_usize; full_seconds + 1];
    let steady = &samples[1..];
    for sample in &samples {
        let second = (sample.complete_ns / NANOS_PER_SECOND) as usize;
        by_second[second] += 1;
        bytes_by_second[second] += sample.wire_bytes;
    }
    let misses = period_ns.filter(|_| paced).map(|period| {
        samples
            .iter()
            .filter(|sample| sample.complete_ns > sample.released_ns + period)
            .count()
    });
    let codec = if hevc { "hevc_nvenc" } else { "h264_nvenc" };
    let report = json!({
        "输入": mode, "宽": width, "高": height, "目标FPS": fps, "编码器": codec,
        "模式": cadence, "计划秒数": seconds, "帧周期纳秒": period_ns,
        "编码器名义FPS": nominal_fps, "编码目标千比特每秒": bitrate, "自定义画质百分比": quality_percent,
        "编码线程周期": thread_cycles, "自旋纳秒": spin_wait_ns,
        "计划帧数": scheduled, "提交帧数": samples.len(), "输出帧数": samples.len(),
        "跳过的输入槽": scheduled.map(|scheduled| scheduled - samples.len()), "超过截止时间": misses,
        "总时长纳秒": total_ns, "吞吐帧率": samples.len() as f64 * NANOS_PER_SECOND as f64 / total_ns as f64,
        "每个墙钟秒输出帧数": by_second, "每个墙钟秒消息字节数": bytes_by_second,
        "末窗口不满一秒": total_ns % NANOS_PER_SECOND != 0,
        "首帧纳秒": samples[0].complete_ns - samples[0].submitted_ns,
        "稳定送料纳秒": statistics(steady.iter().map(|s| s.ready_ns - s.submitted_ns).collect()),
        "稳定编码纳秒": statistics(steady.iter().map(|s| s.encoded_ns - s.ready_ns).collect()),
        "稳定序列化纳秒": statistics(steady.iter().map(|s| s.complete_ns - s.encoded_ns).collect()),
        "稳定帧处理纳秒": statistics(steady.iter().map(|s| s.complete_ns - s.submitted_ns).collect()),
        "基于计划时刻的稳定输出纳秒": paced.then(|| statistics(
            steady.iter().map(|s| s.complete_ns - s.released_ns).collect()
        )),
        "稳定提交迟到纳秒": paced.then(|| statistics(
            steady.iter().map(|s| s.submitted_ns - s.released_ns).collect()
        )),
        "编码器待输出帧数": 0, "保存码流样本帧数": stream_frames,
        "逐帧字段": ["输入槽", "计划释放ns", "实际提交ns", "送入编码器ns", "编码返回ns", "消息就绪ns", "消息字节", "关键帧", "PTS毫秒"],
        "逐帧": samples.iter().map(Sample::json).collect::<Vec<_>>(),
    });
    let extension = if hevc { "hevc" } else { "h264" };
    fs::write(output.join(format!("{codec}.{extension}")), stream)?;
    // Preserve references for equally spaced decoded samples without timing disk writes.
    let mut references = Vec::new();
    if scene.high_motion {
        fs::write(output.join("source.bgra"), scene.bgra())?;
    } else if !unlimited {
        let mut luma = vec![0; width * height];
        let quality_samples = 16.min(samples.len());
        for index in 0..quality_samples {
            let index = index * (samples.len() - 1) / (quality_samples - 1);
            scene.copy_y(samples[index].slot, &mut luma, width, width);
            fs::write(output.join(format!("reference-{index}.y")), &luma)?;
            references.push(index);
        }
    }
    fs::write(
        output.join("references.json"),
        serde_json::to_vec(&references)?,
    )?;
    fs::write(
        output.join("timing.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    println!(
        "{mode} {width}x{height} {cadence}: {:.1} FPS, {} outputs (target {scheduled:?}), p95={} ns, p99={} ns",
        report["吞吐帧率"].as_f64().context("missing throughput")?,
        samples.len(),
        report["稳定帧处理纳秒"]["p95"],
        report["稳定帧处理纳秒"]["p99"]
    );
    Ok(())
}
