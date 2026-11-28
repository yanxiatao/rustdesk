#[cfg(all(windows, feature = "vram", feature = "hwcodec"))]
#[path = "personal_video_benchmark/gpu.rs"]
mod gpu;

#[cfg(all(windows, feature = "vram", feature = "hwcodec"))]
#[path = "personal_video_benchmark/high_rate.rs"]
mod high_rate;

#[cfg(feature = "hwcodec")]
#[path = "../../../src/server/video_service/personal_budget.rs"]
mod pacing;

#[cfg(feature = "hwcodec")]
mod benchmark {
    use base::message_proto::{video_frame::Union, Message, VideoFrame};
    use hbb_common::{
        anyhow::{anyhow, bail, ensure, Context},
        bytes::Bytes,
        protobuf::Message as _,
        serde_json::{self, json, Value},
        ResultType,
    };
    use hwcodec::{
        common::{Quality::Quality_Default, RateControl::RC_CBR},
        ffmpeg::AVPixelFormat,
        ffmpeg_ram::encode::{EncodeContext, Encoder as NativeRamEncoder},
    };
    use scrap::{
        codec::{base_bitrate, Encoder, EncoderCfg, BR_BALANCED},
        hwcodec::HwRamEncoderConfig,
        vpxcodec::{VpxEncoderConfig, VpxNoOutput, VpxVideoCodecId},
        EncodeInput, EncodeYuvFormat, Pixfmt,
    };
    use std::{
        fs::{self, File},
        io::{BufWriter, Write},
        num::NonZeroU32,
        path::{Path, PathBuf},
        process::Command,
        time::{Duration, Instant},
    };

    const WIDTH: usize = 1280;
    const HEIGHT: usize = 720;
    const FPS: usize = 30;
    const FRAMES: usize = 270;
    const DIGITS: [[u8; 7]; 10] = [
        [14, 17, 19, 21, 25, 17, 14],
        [4, 12, 4, 4, 4, 4, 14],
        [14, 17, 1, 2, 4, 8, 31],
        [30, 1, 1, 14, 1, 1, 30],
        [2, 6, 10, 18, 31, 2, 2],
        [31, 16, 16, 30, 1, 1, 30],
        [14, 16, 16, 30, 17, 17, 14],
        [31, 1, 2, 4, 8, 8, 8],
        [14, 17, 17, 14, 17, 17, 14],
        [14, 17, 17, 15, 1, 1, 14],
    ];

    #[derive(Clone, Copy)]
    struct Codec {
        name: &'static str,
        hardware: Option<&'static str>,
        extension: &'static str,
        baseline_repeats: usize,
        trial_budgets: &'static [usize],
        repeat_step: usize,
        vram: bool,
    }

    const CODECS: [Codec; 4] = [
        Codec {
            name: "VP8",
            hardware: None,
            extension: "ivf",
            baseline_repeats: 20,
            trial_budgets: &[18, 16, 12, 8],
            repeat_step: 3,
            vram: false,
        },
        Codec {
            name: "VP9",
            hardware: None,
            extension: "ivf",
            baseline_repeats: 20,
            trial_budgets: &[18, 16, 12, 8],
            repeat_step: 3,
            vram: false,
        },
        Codec {
            name: "H264",
            hardware: Some("h264_nvenc"),
            extension: "h264",
            baseline_repeats: 60,
            trial_budgets: &[45, 30, 20, 16],
            repeat_step: 1,
            vram: false,
        },
        Codec {
            name: "H265",
            hardware: Some("hevc_nvenc"),
            extension: "hevc",
            baseline_repeats: 60,
            trial_budgets: &[45, 40, 36, 34, 32, 30, 20, 16],
            repeat_step: 1,
            vram: false,
        },
    ];

    impl Codec {
        fn new_encoder(self, width: usize, height: usize, quality: f32) -> ResultType<Encoder> {
            let config = match self.hardware {
                Some(name) => EncoderCfg::HWRAM(HwRamEncoderConfig {
                    name: name.to_owned(),
                    mc_name: None,
                    width,
                    height,
                    quality,
                    keyframe_interval: None,
                }),
                None => EncoderCfg::VPX(VpxEncoderConfig {
                    width: width as _,
                    height: height as _,
                    quality,
                    codec: if self.name == "VP8" {
                        VpxVideoCodecId::VP8
                    } else {
                        VpxVideoCodecId::VP9
                    },
                    keyframe_interval: None,
                }),
            };
            Encoder::new(config, false)
        }
    }

    #[derive(Clone, Copy)]
    enum Scene {
        Static,
        Scroll,
        Motion,
    }

    impl Scene {
        fn name(self) -> &'static str {
            match self {
                Self::Static => "静态文字",
                Self::Scroll => "滚动后静止",
                Self::Motion => "持续运动",
            }
        }

        fn motion_end(self) -> usize {
            match self {
                Self::Static => 0,
                Self::Scroll => 59,
                Self::Motion => FRAMES - 1,
            }
        }
    }

    fn text_pixels(width: usize, height: usize) -> Vec<u8> {
        let mut pixels = vec![225u8; width * height];
        for row in 0..22 {
            let scale = [1, 2, 3, 4][row % 4];
            for column in 0..40 {
                let x = 90 + column * (scale * 6 + 3);
                let y = 100 + row * 24;
                let glyph = DIGITS[(row + column * 3) % DIGITS.len()];
                for (dy, mask) in glyph.iter().copied().enumerate() {
                    for dx in 0..5 {
                        if mask & (1 << (4 - dx)) == 0 {
                            continue;
                        }
                        for sy in 0..scale {
                            let offset = (y + dy * scale + sy) * width + x + dx * scale;
                            pixels[offset..offset + scale].fill(24 + (row % 4) as u8 * 20);
                        }
                    }
                }
            }
        }
        pixels
    }

    fn yuv_buffer(format: &EncodeYuvFormat) -> ResultType<Vec<u8>> {
        let size = match format.pixfmt {
            Pixfmt::I420 => format.v + format.stride[2] * (format.h / 2),
            Pixfmt::NV12 => format.u + format.stride[1] * (format.h / 2),
            _ => bail!("unexpected benchmark input: {:?}", format.pixfmt),
        };
        Ok(vec![128; size])
    }

    fn draw_frame(
        input: &mut [u8],
        format: &EncodeYuvFormat,
        base: &[u8],
        frame: usize,
        motion: bool,
    ) {
        let (width, height) = (format.w, format.h);
        for (y, row) in input[..format.stride[0] * height]
            .chunks_exact_mut(format.stride[0])
            .enumerate()
        {
            let start = ((y + frame * 3) % height) * width;
            row[..width].copy_from_slice(&base[start..start + width]);
        }
        if motion {
            let x = frame * 19 % (width - 200);
            let y = frame * 13 % (height - 120);
            for line in y..y + 120 {
                let offset = line * format.stride[0] + x;
                input[offset..offset + 200].fill(32 + (frame % 175) as u8);
            }
        }
    }

    fn write_ivf_header(writer: &mut BufWriter<File>, codec: Codec) -> ResultType<()> {
        writer.write_all(b"DKIF\0\0\x20\0")?;
        writer.write_all(if codec.name == "VP8" {
            b"VP80"
        } else {
            b"VP90"
        })?;
        writer.write_all(&(WIDTH as u16).to_le_bytes())?;
        writer.write_all(&(HEIGHT as u16).to_le_bytes())?;
        writer.write_all(&1000u32.to_le_bytes())?;
        writer.write_all(&1u32.to_le_bytes())?;
        writer.write_all(&[0; 8])?;
        Ok(())
    }

    fn encoded_frames(frame: &VideoFrame) -> ResultType<&[base::message_proto::EncodedVideoFrame]> {
        match frame.union.as_ref() {
            Some(Union::Vp8s(v) | Union::Vp9s(v) | Union::H264s(v) | Union::H265s(v)) => {
                Ok(&v.frames)
            }
            _ => bail!("unexpected benchmark output"),
        }
    }

    fn text_quality(
        path: &Path,
        count: usize,
        input: &[u8],
        stride: usize,
    ) -> ResultType<(f64, f64)> {
        let output = Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-i"])
            .arg(path)
            .args([
                "-vf",
                &format!("select=eq(n\\,{}),format=yuv420p", count - 1),
                "-frames:v",
                "1",
                "-f",
                "rawvideo",
                "-",
            ])
            .output()
            .context("start FFmpeg decoder")?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        ensure!(
            output.stdout.len() >= WIDTH * HEIGHT,
            "decoder returned no final frame"
        );
        let mut absolute = 0_u64;
        let mut squared = 0_u64;
        let mut sample_count = 0_u32;
        for y in 80..640 {
            for x in 80..1120 {
                let error = input[y * stride + x].abs_diff(output.stdout[y * WIDTH + x]) as u64;
                absolute += error;
                squared += error * error;
                sample_count += 1;
            }
        }
        let rmse = (squared as f64 / f64::from(sample_count)).sqrt();
        Ok((absolute as f64 / f64::from(sample_count), rmse))
    }

    struct Sample {
        total_bytes: u64,
        mae: f64,
        metrics: Value,
    }

    fn compare_scene(
        output: &Path,
        codec: Codec,
        scene: Scene,
        budget: usize,
    ) -> ResultType<Sample> {
        let path = output.join(format!(
            "{}-{}-{budget}.{}",
            codec.name,
            scene.motion_end(),
            codec.extension
        ));
        #[cfg(all(windows, feature = "vram"))]
        let mut gpu = codec
            .vram
            .then(|| super::gpu::OffscreenGpu::new(WIDTH, HEIGHT))
            .transpose()?;
        #[cfg(all(windows, feature = "vram"))]
        let mut encoder = match gpu.as_ref() {
            Some(gpu) => gpu.encoder(codec.extension == "hevc")?,
            None => codec.new_encoder(WIDTH, HEIGHT, BR_BALANCED)?,
        };
        #[cfg(not(all(windows, feature = "vram")))]
        let mut encoder = codec.new_encoder(WIDTH, HEIGHT, BR_BALANCED)?;
        let bitrate = encoder.bitrate();
        let mut stream = BufWriter::new(File::create(&path)?);
        if codec.extension == "ivf" {
            write_ivf_header(&mut stream, codec)?;
        }
        let base = text_pixels(WIDTH, HEIGHT);
        let format = if codec.vram {
            EncodeYuvFormat {
                pixfmt: Pixfmt::NV12,
                w: WIDTH,
                h: HEIGHT,
                stride: vec![WIDTH, WIDTH],
                u: WIDTH * HEIGHT,
                v: 0,
            }
        } else {
            encoder.yuvfmt()
        };
        let mut pixels = yuv_buffer(&format)?;
        let motion_end = scene.motion_end();
        let first_repeat = motion_end + 3;
        let ticks = (0..=motion_end)
            .chain((0..budget).map(|index| first_repeat + index * codec.repeat_step))
            .take_while(|tick| *tick < FRAMES);
        let mut encoded_nanos = 0u128;
        let mut samples = Vec::new();
        let mut first_second = 0u64;
        let mut total_bytes = 0u64;
        let mut count = 0usize;
        for tick in ticks {
            if tick <= motion_end {
                draw_frame(
                    &mut pixels,
                    &format,
                    &base,
                    tick,
                    matches!(scene, Scene::Motion),
                );
                #[cfg(all(windows, feature = "vram"))]
                if let Some(gpu) = gpu.as_mut() {
                    gpu.upload_luma(&pixels, format.stride[0]);
                }
            }
            let input = EncodeInput::YUV(&pixels);
            #[cfg(all(windows, feature = "vram"))]
            let input = match (gpu.as_ref(), tick > motion_end) {
                (Some(_), true) => EncodeInput::Repeat,
                (Some(gpu), false) => EncodeInput::Texture((gpu.texture(), 0)),
                (None, _) => input,
            };
            let pts = (tick * 1000 / FPS) as i64;
            let start = Instant::now();
            let video = encoder.encode_to_message(input, pts);
            let elapsed = start.elapsed().as_nanos();
            encoded_nanos += elapsed;
            let video = match video {
                Ok(video) => video,
                Err(error) if error.is::<VpxNoOutput>() => continue,
                Err(error) => return Err(error),
            };
            for packet in encoded_frames(&video)? {
                if codec.extension == "ivf" {
                    stream.write_all(&(packet.data.len() as u32).to_le_bytes())?;
                    stream.write_all(&(packet.pts as u64).to_le_bytes())?;
                }
                stream.write_all(&packet.data)?;
                count += 1;
            }
            let mut message = Message::new();
            message.set_video_frame(video);
            let bytes = message.compute_size();
            total_bytes += bytes;
            if pts < 1000 {
                first_second += bytes;
            }
            samples.push(json!({"时间ms": pts, "视频消息字节": bytes, "编码纳秒": elapsed as u64}));
        }
        stream.flush()?;
        drop(stream);
        ensure!(count > 0, "encoder returned no frame");
        let (mae, rmse) = text_quality(&path, count, &pixels, format.stride[0])?;
        Ok(Sample {
            total_bytes,
            mae,
            metrics: json!({
                "编码器": codec.hardware.unwrap_or(codec.name), "目标码率kbps": bitrate,
                "输入": if codec.vram { "D3D11 Texture / Repeat" } else { "YUV" },
                "补帧预算": budget, "首秒视频字节": first_second, "全段视频字节": total_bytes,
                "编码输出帧数": count, "编码耗时ms": encoded_nanos as f64 / 1_000_000.0,
                "文字区域平均绝对误差": mae, "文字区域均方根误差": rmse, "视频消息": samples,
            }),
        })
    }

    fn high_mode(width: usize, height: usize, fps: usize) -> ResultType<Value> {
        let codec = CODECS[3];
        let mut encoder = codec.new_encoder(width, height, BR_BALANCED)?;
        let target = encoder.bitrate();
        let format = encoder.yuvfmt();
        let base = text_pixels(width, height);
        let mut inputs = [yuv_buffer(&format)?, yuv_buffer(&format)?];
        draw_frame(&mut inputs[0], &format, &base, 0, true);
        draw_frame(&mut inputs[1], &format, &base, 1, true);
        let mut elapsed = Duration::ZERO;
        let mut count = 0;
        let mut bytes = 0u64;
        let mut timestamps = Vec::new();
        for index in 0..fps {
            let input = EncodeInput::YUV(&inputs[index % 2]);
            let start = Instant::now();
            let frame = encoder.encode_to_message(input, (index * 1000 / fps) as i64)?;
            elapsed += start.elapsed();
            for packet in encoded_frames(&frame)? {
                timestamps.push(packet.pts);
                count += 1;
            }
            let mut message = Message::new();
            message.set_video_frame(frame);
            bytes += message.compute_size();
        }
        Ok(json!({
            "编码器": "hevc_nvenc", "宽": width, "高": height, "输入FPS": fps,
            "编码配置FPS": scrap::hwcodec::DEFAULT_FPS, "目标码率kbps": target,
            "编码帧数": count, "视频消息字节": bytes, "编码耗时ms": elapsed.as_secs_f64() * 1000.0,
            "处理帧率": count as f64 / elapsed.as_secs_f64(), "时间戳ms": timestamps,
        }))
    }

    fn paced_budget(fps: usize, limit: Option<u32>, enforce: bool) -> ResultType<Value> {
        let base = base_bitrate(WIDTH as u32, HEIGHT as u32) as f32;
        let quality = limit.map_or(BR_BALANCED, |kbps| {
            BR_BALANCED.min(kbps as f32 / (base * 2.0))
        });
        let mut encoder = CODECS[3].new_encoder(WIDTH, HEIGHT, quality)?;
        let format = encoder.yuvfmt();
        let source = text_pixels(WIDTH, HEIGHT);
        let mut frames = Vec::with_capacity(120);
        for index in 0..frames.capacity() {
            let mut frame = yuv_buffer(&format)?;
            draw_frame(&mut frame, &format, &source, index, true);
            frames.push(frame);
        }
        let mut timeline_bytes = [0_u64; 4];
        let mut wall_bytes = Vec::with_capacity(4);
        let mut output_frames = 0usize;
        let mut first_keyframe_bytes = 0;
        let start = Instant::now();
        let end = start + Duration::from_secs(timeline_bytes.len() as u64);
        let period = Duration::from_secs(1) / fps as u32;
        #[cfg(windows)]
        let mut frame_pacer = super::pacing::HighFpsPacer::default();
        let budget_limit = limit.filter(|_| enforce).and_then(NonZeroU32::new);
        let mut next = start;
        while next < end {
            let remaining = next.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                std::thread::sleep(remaining);
            }
            let captured = Instant::now();
            if captured >= end {
                break;
            }
            let offset = captured.duration_since(start);
            let capture_pts = offset.as_millis() as i64;
            let index = (offset.as_nanos() * fps as u128 / 1_000_000_000) as usize;
            let frame = encoder
                .encode_to_message(EncodeInput::YUV(&frames[index % frames.len()]), capture_pts)?;
            let packets = encoded_frames(&frame)?;
            let contains_keyframe = packets.iter().any(|packet| packet.key);
            output_frames += packets.len();
            let mut message = Message::new();
            message.set_video_frame(frame);
            let bytes = message.compute_size();
            if first_keyframe_bytes == 0 && contains_keyframe {
                first_keyframe_bytes = bytes;
            }
            timeline_bytes[offset.as_secs() as usize] += bytes;
            let queued = Instant::now();
            let wall_second = queued.duration_since(start).as_secs() as usize;
            if wall_bytes.len() <= wall_second {
                wall_bytes.resize(wall_second + 1, 0);
            }
            wall_bytes[wall_second] += bytes;
            let mut budget = super::pacing::FrameByteBudget::default();
            budget.charge(bytes);
            #[cfg(windows)]
            let capture_wait = frame_pacer.remaining(captured, queued, period);
            #[cfg(not(windows))]
            let capture_wait = period.saturating_sub(queued.duration_since(captured));
            next = queued + capture_wait.max(budget.remaining(budget_limit, captured, queued));
        }
        let seconds = start
            .elapsed()
            .as_secs_f64()
            .max(timeline_bytes.len() as f64);
        Ok(json!({
            "输入FPS": fps, "帧数": output_frames, "用户预算kbps": limit,
            "编码器目标kbps": encoder.bitrate(), "编码配置FPS": scrap::hwcodec::DEFAULT_FPS,
            "字节节拍": enforce, "首个关键帧视频消息字节": first_keyframe_bytes,
            "实时时间秒": seconds, "循环素材帧数": frames.len(), "输出FPS": output_frames as f64 / seconds,
            "视频消息每墙钟秒字节": wall_bytes,
            "视频消息每输入秒字节": timeline_bytes,
        }))
    }

    fn compare_nominal_fps(output: &Path, nominal_fps: i32) -> ResultType<Value> {
        let input_fps = 480;
        let target_kbps = 750;
        let mut encoder = NativeRamEncoder::new(EncodeContext {
            name: "hevc_nvenc".to_owned(),
            mc_name: None,
            width: WIDTH as i32,
            height: HEIGHT as i32,
            pixfmt: AVPixelFormat::AV_PIX_FMT_NV12,
            align: scrap::HW_STRIDE_ALIGN as i32,
            fps: nominal_fps,
            gop: i32::MAX,
            rc: RC_CBR,
            quality: Quality_Default,
            kbs: target_kbps,
            q: -1,
            thread_count: scrap::codec::codec_thread_num(16) as i32,
        })
        .map_err(|_| anyhow!("NVENC refused {nominal_fps} FPS"))?;
        let format = EncodeYuvFormat {
            pixfmt: Pixfmt::NV12,
            w: WIDTH,
            h: HEIGHT,
            stride: encoder
                .linesize
                .iter()
                .map(|stride| *stride as usize)
                .collect(),
            u: encoder.offset[0] as usize,
            v: 0,
        };
        let source = text_pixels(WIDTH, HEIGHT);
        let frames: Vec<Vec<u8>> = (0..120)
            .map(|index| {
                let mut frame = yuv_buffer(&format)?;
                draw_frame(&mut frame, &format, &source, index, true);
                Ok::<_, hbb_common::anyhow::Error>(frame)
            })
            .collect::<ResultType<_>>()?;

        let path = output.join(format!("nvenc-750k-nominal-{nominal_fps}.hevc"));
        let mut stream = BufWriter::new(File::create(&path)?);
        let mut total = [0_u64; 4];
        let mut first_key = 0;
        let mut count = 0;
        let mut encode_time = Duration::ZERO;
        for index in 0..input_fps * total.len() {
            let pts = (index * 1000 / input_fps) as i64;
            let start = Instant::now();
            let packets = encoder
                .encode(&frames[index % frames.len()], pts)
                .map_err(|code| anyhow!("NVENC encode at {nominal_fps} FPS: {code}"))?;
            encode_time += start.elapsed();
            let mut encoded = Vec::with_capacity(packets.len());
            for frame in packets {
                ensure!(
                    frame.pts == pts,
                    "NVENC changed ms PTS {pts} to {}",
                    frame.pts
                );
                stream.write_all(&frame.data)?;
                count += 1;
                encoded.push(base::message_proto::EncodedVideoFrame {
                    data: Bytes::copy_from_slice(&frame.data),
                    pts: frame.pts,
                    key: frame.key == 1,
                    ..Default::default()
                });
            }
            if !encoded.is_empty() {
                let key = encoded.iter().any(|frame| frame.key);
                let mut video = VideoFrame::new();
                video.set_h265s(base::message_proto::EncodedVideoFrames {
                    frames: encoded,
                    ..Default::default()
                });
                let mut message = Message::new();
                message.set_video_frame(video);
                let bytes = message.compute_size();
                if key && first_key == 0 {
                    first_key = bytes;
                }
                total[index / input_fps] += bytes;
            }
        }
        stream.flush()?;
        drop(stream);
        ensure!(count == input_fps * total.len(), "missing encoded frames");
        let final_source = &frames[(count - 1) % frames.len()];
        let (mae, rmse) = text_quality(&path, count, final_source, format.stride[0])?;
        Ok(json!({
            "后端": "hevc_nvenc", "编码配置FPS": nominal_fps, "输入FPS": input_fps,
            "编码目标kbps": target_kbps, "输出帧数": count, "毫秒PTS保持不变": true,
            "首个关键帧视频消息字节": first_key, "视频消息每输入秒字节": total,
            "处理FPS": count as f64 / encode_time.as_secs_f64(),
            "文字区域平均绝对误差": mae, "文字区域均方根误差": rmse,
        }))
    }

    pub fn run() -> ResultType<()> {
        let output = PathBuf::from(
            std::env::args_os()
                .nth(1)
                .ok_or_else(|| anyhow!("provide an output directory"))?,
        );
        fs::create_dir_all(&output)?;
        let requested_codecs: Vec<_> = std::env::args().skip(2).collect();
        #[cfg(all(windows, feature = "vram"))]
        if let Some(args) = requested_codecs.strip_prefix(&["--high-rate".to_owned()]) {
            return super::high_rate::run(&output, args);
        }
        let mut report =
            json!({"高帧率与8K": [], "实际节拍与码率": [], "名义FPS对比": [], "省流": {}});
        for (width, height, fps) in [(1280, 720, 480), (1920, 1080, 480), (7680, 4320, 30)] {
            let result = high_mode(width, height, fps).unwrap_or_else(|error| {
                json!({"宽": width, "高": height, "输入FPS": fps, "错误": error.to_string()})
            });
            println!(
                "{}×{} @ {}: {}",
                width,
                height,
                fps,
                result.get("处理帧率").unwrap_or(&result)
            );
            if let Some(results) = report["高帧率与8K"].as_array_mut() {
                results.push(result);
            }
        }
        let output_report = output.join("rustdesk-离屏视频基准.json");
        fs::write(&output_report, serde_json::to_vec_pretty(&report)?)?;
        for (fps, limit, enforce) in [
            (30, None, false),
            (480, None, false),
            (480, Some(1000), false),
            (480, Some(1000), true),
            (480, Some(8000), true),
        ] {
            let result = paced_budget(fps, limit, enforce)?;
            println!("真实节拍 {result}");
            report["实际节拍与码率"]
                .as_array_mut()
                .context("paced report is not an array")?
                .push(result);
        }
        for fps in [30, 480] {
            let result = compare_nominal_fps(&output, fps)
                .unwrap_or_else(|error| json!({"编码配置FPS": fps, "错误": error.to_string()}));
            println!("名义FPS {result}");
            report["名义FPS对比"]
                .as_array_mut()
                .context("nominal FPS report is not an array")?
                .push(result);
        }
        fs::write(&output_report, serde_json::to_vec_pretty(&report)?)?;

        if requested_codecs.iter().any(|name| name == "--pace-only") {
            return Ok(());
        }
        let codecs = CODECS;
        #[cfg(all(windows, feature = "vram"))]
        let codecs = codecs.iter().copied().chain([
            Codec {
                name: "H264-VRAM",
                vram: true,
                ..CODECS[2]
            },
            Codec {
                name: "H265-VRAM",
                vram: true,
                ..CODECS[3]
            },
        ]);
        for codec in codecs {
            if !requested_codecs.is_empty()
                && !requested_codecs.iter().any(|name| name == codec.name)
            {
                continue;
            }
            let mut previous = Vec::new();
            for scene in [Scene::Static, Scene::Scroll, Scene::Motion] {
                previous.push((
                    scene,
                    compare_scene(&output, codec, scene, codec.baseline_repeats)?,
                ));
            }
            let mut results = Vec::new();
            for &budget in codec.trial_budgets {
                let mut passed = true;
                let mut saved = false;
                let mut scenarios = serde_json::Map::new();
                for (scene, before) in &previous {
                    let after = compare_scene(&output, codec, *scene, budget)?;
                    let quality_ok = after.mae - before.mae <= 0.25;
                    let savings = 1.0 - after.total_bytes as f64 / before.total_bytes as f64;
                    passed &= quality_ok;
                    saved |= savings > 0.0;
                    println!(
                        "{} {} {}: {:.2}% / ΔMAE {:.3}",
                        codec.name,
                        scene.name(),
                        budget,
                        savings * 100.0,
                        after.mae - before.mae
                    );
                    scenarios.insert(scene.name().to_owned(), json!({
                        "原补帧": before.metrics, "省流补帧": after.metrics,
                        "省流比例": savings, "平均误差变化": after.mae - before.mae, "画质通过": quality_ok,
                    }));
                }
                results.push(json!({"试验补帧预算": budget, "画质与字节通过": passed && saved, "场景": scenarios}));
            }
            report["省流"][codec.name] = json!(results);
            fs::write(&output_report, serde_json::to_vec_pretty(&report)?)?;
        }
        Ok(())
    }
}

#[cfg(feature = "hwcodec")]
fn main() -> hbb_common::ResultType<()> {
    benchmark::run()
}

#[cfg(not(feature = "hwcodec"))]
fn main() {
    eprintln!("This benchmark requires the hwcodec feature.");
    std::process::exit(2);
}
