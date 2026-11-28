use super::*;

fn session(cap: u32, abr: bool) -> VideoQoS {
    let mut qos = super::smoke::session(cap, Quality::Balanced);
    let joined = qos.now();
    qos.users.get_mut(&1).unwrap().joined_at = Some(joined);
    qos.abr_config = abr;
    qos.new_display("startup".to_owned());
    qos.set_support_changing_quality("startup", true);
    qos
}

fn reply(qos: &mut VideoQoS, delay: u32) {
    qos.user_network_delay(1, delay);
    let ratio = qos.ratio();
    qos.store_bitrate((6000.0 * ratio) as u32);
    qos.update_display_data("startup", qos.fps() as usize);
    qos.advance_ms(1000);
}

#[cfg(feature = "personal")]
#[test]
fn lan_bitrate_follows_all_viewers_and_respects_quality_and_limits() {
    let mut qos = session(120, true);
    let stream_ratio = |qos: &mut VideoQoS| qos.personal_stream_ratio(1920, 1080);
    qos.personal_lan_high_bitrate(1, true);
    assert!((stream_ratio(&mut qos) - 4.0).abs() < 0.001);
    qos.on_connection_open(2);
    assert_eq!(stream_ratio(&mut qos), BR_BALANCED);
    qos.on_connection_close(2);
    qos.personal_bitrate_limit(1, Some(2_000));
    assert!(stream_ratio(&mut qos) * scrap::codec::base_bitrate(1920, 1080) as f32 <= 2_000.0);
    qos.personal_bitrate_limit(1, None);
    qos.user_image_quality(1, ImageQuality::Best.value());
    assert_eq!(stream_ratio(&mut qos), 10.0);
    qos.user_image_quality(1, 25 << 8);
    assert_eq!(stream_ratio(&mut qos), 0.5);
    qos.user_image_quality(1, ImageQuality::Low.value());
    assert_eq!(stream_ratio(&mut qos), BR_SPEED);
    qos.user_image_quality(1, ImageQuality::Balanced.value());
    qos.personal_lan_high_bitrate(1, false);
    assert_eq!(stream_ratio(&mut qos), BR_BALANCED);
}

#[cfg(all(windows, feature = "personal"))]
#[test]
fn healthy_windows_session_reaches_the_480_fps_request() {
    let mut qos = session(MAX_FPS, true);
    qos.advance_ms(10);
    for _ in 0..20 {
        reply(&mut qos, 10);
    }
    assert_eq!(qos.fps(), 480);
}

#[cfg(all(windows, feature = "personal"))]
#[test]
fn healthy_lan_reaches_high_refresh_sooner_after_route_confirmation() {
    for cap in [120, 240, 280] {
        let run = |confirmed_lan: bool, delay: u32| {
            let mut qos = session(cap, true);
            let mut trace = Vec::new();
            for probe in 0..12 {
                if probe == 1 {
                    qos.personal_lan_high_bitrate(1, confirmed_lan);
                }
                reply(&mut qos, delay);
                trace.push(qos.fps());
                if qos.fps() == cap {
                    break;
                }
            }
            trace
        };
        let ordinary = run(false, 10);
        let lan = run(true, 10);
        assert_eq!(lan.first(), Some(&INIT_FPS));
        assert_eq!(lan.last(), Some(&cap));
        assert!(lan.len() < ordinary.len());
        assert_eq!(run(true, 100), run(false, 100));
        println!("{cap} FPS: {ordinary:?} -> {lan:?}");
    }
}

#[cfg(all(windows, feature = "personal", feature = "vram"))]
#[test]
fn high_refresh_capture_follows_the_requested_fps_and_stream_budget() {
    let mut qos = session(90, true);
    assert!(qos.fps() < 90);
    for (limit, use_wgc) in [(None, true), (Some(500_000), true), (Some(8_000), false)] {
        qos.personal_bitrate_limit(1, limit);
        assert_eq!(qos.personal_prefers_high_refresh_capture(), use_wgc);
    }
    qos.personal_bitrate_limit(1, None);
    qos.user_custom_fps(1, 120);
    assert!(qos.personal_prefers_high_refresh_capture());
    qos.user_custom_fps(1, 89);
    assert!(!qos.personal_prefers_high_refresh_capture());
}

#[cfg(all(windows, feature = "personal", feature = "vram"))]
#[test]
fn high_refresh_capture_requires_all_watchers_to_request_it() {
    let mut qos = session(280, true);
    qos.on_connection_open(2);
    assert!(!qos.personal_prefers_high_refresh_capture());
    qos.user_custom_fps(2, 480);
    assert!(qos.personal_prefers_high_refresh_capture());
    qos.personal_data_saver(2, true);
    assert!(!qos.personal_prefers_high_refresh_capture());
}

#[cfg(all(windows, feature = "personal", feature = "hwcodec"))]
#[test]
fn capped_nvenc_uses_one_nominal_rate_across_bandwidth_changes() {
    let mut qos = session(480, false);
    qos.personal_data_saver(1, true);
    for (limit, nominal) in [
        (None, None),
        (Some(8_000), Some(45)),
        (Some(1_000), Some(45)),
        (None, None),
        (Some(100_000), None),
    ] {
        qos.personal_bitrate_limit(1, limit);
        let effective_budget = qos.personal_stream_budget_kbps();
        assert_eq!(effective_budget.map(std::num::NonZeroU32::get), limit);
        assert_eq!(
            qos.personal_limited_nvenc_fps((1280, 720), false),
            nominal,
        );
        assert_eq!(
            qos.personal_limited_nvenc_fps((1920, 1080), false),
            nominal.map(|_| 60),
        );
    }
    qos.personal_bitrate_limit(1, Some(8_000));
    qos.user_delay_response_elapsed(1, 2500);
    assert_eq!(
        qos.personal_limited_nvenc_fps((1280, 720), false),
        Some(45),
    );
    assert_eq!(
        qos.personal_limited_nvenc_fps((1080, 1920), false),
        Some(60),
    );
    for _ in 0..40 {
        reply(&mut qos, 10);
    }
    assert_eq!(qos.fps(), 480);
}

#[cfg(all(windows, feature = "personal", feature = "hwcodec"))]
#[test]
fn capped_nvenc_keeps_the_original_nominal_rate_outside_the_tested_workload() {
    let mut qos = session(144, false);
    qos.personal_bitrate_limit(1, Some(1_000));
    let dimensions = (1280, 720);
    assert_eq!(qos.personal_limited_nvenc_fps(dimensions, false), Some(45));
    assert_eq!(qos.personal_limited_nvenc_fps((1920, 1080), false), None);
    assert_eq!(qos.personal_limited_nvenc_fps(dimensions, true), None);
    qos.user_record(1, true);
    assert_eq!(qos.personal_limited_nvenc_fps(dimensions, false), None);
    qos.user_record(1, false);
    qos.user_image_quality(1, ImageQuality::Best.value());
    assert_eq!(qos.personal_limited_nvenc_fps(dimensions, false), None);
    qos.user_image_quality(1, ImageQuality::Balanced.value());
    qos.user_custom_fps(1, 120);
    assert_eq!(qos.personal_limited_nvenc_fps(dimensions, false), None);

    let full_hd = (1920, 1080);
    qos.personal_data_saver(1, true);
    qos.user_image_quality(1, 50 << 8);
    qos.user_custom_fps(1, 60);
    assert_eq!(qos.personal_limited_nvenc_fps(full_hd, false), Some(60));
    assert_eq!(qos.personal_limited_nvenc_fps(full_hd, true), None);
    qos.user_custom_fps(1, 30);
    for (kbps, expected) in [(4_000, Some(60)), (4_001, None)] {
        qos.personal_bitrate_limit(1, Some(kbps));
        assert_eq!(
            qos.personal_limited_nvenc_fps(full_hd, false),
            expected,
        );
    }
    qos.user_custom_fps(1, 24);
    assert_eq!(qos.personal_limited_nvenc_fps(full_hd, false), None);
    qos.user_custom_fps(1, 60);
    qos.on_connection_open(2);
    qos.user_custom_fps(2, 60);
    assert_eq!(qos.personal_limited_nvenc_fps(full_hd, false), None);
    qos.personal_data_saver(2, true);
    assert_eq!(qos.personal_limited_nvenc_fps(full_hd, false), Some(60));
}

#[cfg(all(windows, feature = "personal", feature = "hwcodec"))]
#[test]
fn rebuilding_a_second_display_preserves_the_full_hd_encoder_mode() {
    let mut qos = session(30, true);
    qos.personal_data_saver(1, true);
    qos.personal_bitrate_limit(1, Some(6_000));
    qos.new_display("second".to_owned());
    assert_eq!(qos.personal_stream_budget_kbps().unwrap().get(), 3_000);
    assert_eq!(qos.personal_limited_nvenc_fps((1920, 1080), false), None);
    qos.remove_display("second");
    assert_eq!(qos.personal_stream_budget_kbps().unwrap().get(), 6_000);
    assert_eq!(qos.personal_limited_nvenc_fps((1920, 1080), false), None);
}

#[test]
fn clean_startup_reaches_the_cap_without_waiting_for_slow_growth() {
    println!("| cap | base RTT ms | ABR | replies to cap | FPS after each reply |");
    println!("|---|---|---|---|---|");
    for (cap, budget) in [(3, 1), (15, 1), (30, 2), (60, 4), (120, 6)] {
        for base in [10, 150, 300, 600] {
            for abr in [false, true] {
                let mut qos = session(cap, abr);
                qos.advance_ms(base as u64);
                let mut trace = Vec::new();
                for n in 1..=budget {
                    reply(&mut qos, base);
                    let fps = qos.fps();
                    assert!(fps <= cap);
                    if n == 1 {
                        assert!(fps <= INIT_FPS.min(cap), "keep the first-second guard");
                    }
                    trace.push(fps);
                }
                println!("| {cap} | {base} | {abr} | {budget} | {trace:?} |");
                assert_eq!(qos.fps(), cap, "base={base} ABR={abr}: {trace:?}");
                assert_eq!(qos.ratio(), Quality::Balanced.ratio());
            }
        }
    }
}

#[test]
fn an_unclean_startup_reply_disables_faster_growth() {
    for excess in [50, 149, 150, 400] {
        let mut qos = session(120, false);
        reply(&mut qos, 10);
        reply(&mut qos, 10 + excess);
        for _ in 0..15 {
            let before = qos.fps();
            reply(&mut qos, 10);
            assert!(
                qos.fps() <= before + (before / 5).max(6),
                "excess={excess}: startup acceleration restarted: {before} -> {}",
                qos.fps()
            );
        }
    }
}

#[test]
fn constrained_startup_does_not_leave_a_large_queue() {
    use super::sim::{self, EncoderModel};
    for cap in [30, 60, 120] {
        for encoder in [EncoderModel::Cbr, EncoderModel::FixedRate] {
            for seed in sim::SEEDS {
                let mut sc = sim::scenarios()
                    .into_iter()
                    .find(|sc| sc.name == "bandwidth_halved_30")
                    .unwrap();
                sc.limit = cap;
                sc.encoder = encoder;
                sc.seed = seed;
                sc.link.capacity_kbps = vec![(0, 2500.0)];
                let report = sim::run(&sc);
                let startup_queue = report
                    .trace
                    .iter()
                    .filter(|(t, ..)| *t < 15_000)
                    .map(|(_, _, queue, _)| *queue)
                    .max()
                    .unwrap();
                println!("startup limited cap={cap} seed={seed} frame_budget={} peak_queue_ms={startup_queue} queue_p95_ms={} age_p95_ms={}", encoder == EncoderModel::FixedRate, report.queue_p95_ms, report.frame_age_p95_ms);
                assert!(
                    startup_queue < 4000,
                    "cap={cap} seed={seed}: {startup_queue}"
                );
                assert!(report.queue_p95_ms < 3000);
                assert!(report.frame_age_p95_ms < 3000);
                assert!(report
                    .trace
                    .iter()
                    .all(|(_, fps, _, _)| (5..=cap).contains(fps)));
            }
        }
    }
}
