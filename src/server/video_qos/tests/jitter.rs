use super::*;

fn abr_session() -> VideoQoS {
    let mut qos = stable_qos();
    qos.new_display("test".to_owned());
    qos.set_support_changing_quality("test", true);
    qos.store_bitrate(4000);
    // Linux skips the first-reply adjustment; exercise it on every platform.
    qos.first_reply_adjusts_ratio = true;
    qos.advance_ms(4000);
    qos
}

#[cfg(feature = "personal")]
#[test]
fn small_relay_budget_applies_on_startup_and_congestion_can_reduce_it_further() {
    let mut qos = abr_session();
    let width = 7680;
    let height = 4320;
    let relay_limit = 800;
    qos.set_personal_dimensions("test", width, height);
    qos.personal_bitrate_limit(1, Some(relay_limit));
    let base = scrap::codec::base_bitrate(width, height) as f32;
    let startup = qos.personal_stream_ratio(width, height);
    let startup_kbps = (startup * base) as u32;
    assert!(startup_kbps > 0 && startup_kbps <= relay_limit);
    assert!(startup < BR_MIN_HIGH_RESOLUTION);
    qos.store_bitrate(startup_kbps);

    for _ in 0..3 {
        qos.user_network_delay(1, 400);
    }
    let reduced = qos.personal_stream_ratio(width, height);
    assert!(reduced < startup, "{reduced} vs {startup}");
    assert!(reduced * base >= 1.0);
    assert_eq!(qos.personal_stream_ratio(width, height), reduced);

    qos.personal_bitrate_limit(1, None);
    let after_clear = qos.personal_stream_ratio(width, height);
    assert_eq!(after_clear, reduced);
    for _ in 0..20 {
        qos.advance_ms(3000);
        qos.user_network_delay(1, 10);
        let target = qos.personal_stream_ratio(width, height);
        qos.store_bitrate((target * base) as u32);
        qos.update_display_data("test", 90);
    }
    assert!(qos.personal_stream_ratio(width, height) > after_clear);
}

#[test]
fn bitrate_reduction_precedes_ordinary_fps_reduction() {
    let mut qos = abr_session();
    let ratio = qos.ratio();
    qos.user_network_delay(1, 400);
    assert_eq!(qos.fps(), FPS);
    assert_eq!(qos.ratio(), ratio);
    qos.user_network_delay(1, 400);
    assert_eq!(qos.fps(), FPS);
    assert!(qos.ratio() < ratio);
    qos.user_network_delay(1, 400);
    assert_eq!(qos.fps(), FPS);
    qos.user_network_delay(1, 400);
    assert!(qos.fps() < FPS);
}

#[cfg(feature = "personal")]
#[test]
fn personal_remote_congestion_trades_quality_before_the_30_fps_target() {
    for (cap, limit, saver) in [
        (60, Some(4_000), false),
        (30, None, false),
        (24, None, true),
    ] {
        let mut qos = abr_session();
        qos.set_personal_dimensions("test", 1920, 1080);
        qos.personal_bitrate_limit(1, limit);
        qos.personal_data_saver(1, saver);
        qos.user_custom_fps(1, cap);
        qos.user_image_quality(1, 50 << 8);
        for _ in 0..20 {
            qos.user_network_delay(1, 10);
        }
        assert_eq!(qos.fps(), cap);
        let target = qos.personal_stream_ratio(1920, 1080);
        let floor = cap.min(30);
        for _ in 0..6 {
            qos.advance_ms(1000);
            qos.user_network_delay(1, 610);
            qos.update_display_data("test", qos.fps() as usize);
            assert!((floor..=cap).contains(&qos.fps()));
        }
        assert!(qos.personal_stream_ratio(1920, 1080) < target);
        qos.user_delay_response_elapsed(1, 2_500);
        assert_eq!(qos.fps(), floor);
        qos.user_delay_response_elapsed(1, 3_500);
        assert!(qos.fps() < floor);
        for _ in 0..20 {
            qos.user_network_delay(1, 10);
        }
        assert_eq!(qos.fps(), cap);
        for second in 1..=30 {
            qos.advance_ms(1000);
            qos.user_network_delay(1, 600 + second * 100);
            qos.update_display_data("test", qos.fps() as usize);
        }
        assert!(
            qos.fps() < floor,
            "a growing queue must still drain at minimum quality"
        );
    }
}

#[test]
fn unavailable_abr_or_minimum_bitrate_does_not_prevent_fps_reduction() {
    for mode in ["disabled", "unsupported", "minimum"] {
        let mut qos = abr_session();
        match mode {
            "disabled" => qos.abr_config = false,
            "unsupported" => qos.set_support_changing_quality("test", false),
            "minimum" => qos.ratio = BR_MIN_HIGH_RESOLUTION,
            _ => unreachable!(),
        }
        for _ in 0..3 {
            qos.user_network_delay(1, 400);
        }
        assert!(qos.fps() < FPS, "{mode}");
    }
}

#[test]
fn severe_delay_and_timeout_bypass_bitrate_cooldown() {
    let mut qos = abr_session();
    qos.adjust_ratio_instant = qos.now();
    qos.user_network_delay(1, 1200);
    assert_eq!(qos.fps(), 15);
    qos.user_delay_response_elapsed(1, 2500);
    assert_eq!(qos.fps(), 7);
}

#[test]
fn a_single_stall_does_not_cut_bitrate() {
    // One probe out for 2.5 s, then its late reply: jitter, not congestion.
    let mut qos = abr_session();
    let ratio = qos.ratio();
    qos.user_delay_response_elapsed(1, 2500);
    qos.advance_ms(1000);
    qos.update_display_data("test", 30);
    assert_eq!(qos.ratio(), ratio, "the timeout tick alone");
    qos.user_network_delay(1, 2600);
    assert_eq!(qos.ratio(), ratio, "the late reply alone");
    qos.user_network_delay(1, 400);
    assert!(qos.ratio() < ratio, "a second bad reply confirms");
}

#[test]
fn a_stall_beyond_three_seconds_cuts_bitrate() {
    let mut qos = abr_session();
    let ratio = qos.ratio();
    qos.user_delay_response_elapsed(1, 2001);
    qos.update_display_data("test", 30);
    assert_eq!(qos.ratio(), ratio);
    qos.advance_ms(1000);
    qos.user_delay_response_elapsed(1, 3001);
    qos.update_display_data("test", 30);
    assert!(qos.ratio() < ratio, "still out at the next tick");
}

#[test]
fn viewers_confirm_congestion_independently() {
    let mut qos = stable_qos();
    qos.users.insert(2, UserData::default());
    for _ in 0..30 {
        qos.user_network_delay(2, 10);
        qos.user_network_delay(1, 10);
    }
    for id in [1, 2, 1, 2] {
        qos.user_network_delay(id, 400);
        assert_eq!(qos.fps(), FPS);
    }
    qos.user_network_delay(2, 10);
    qos.user_network_delay(1, 400);
    assert!(qos.fps() < FPS);
    qos.user_custom_fps(2, 12);
    qos.user_network_delay(1, 10);
    assert_eq!(qos.fps(), 12);
}

#[test]
fn a_congested_viewer_does_not_lower_another_viewers_target() {
    let mut qos = stable_qos();
    qos.users.insert(2, UserData::default());
    for _ in 0..30 {
        qos.user_network_delay(2, 10);
        qos.user_network_delay(1, 10);
    }
    assert_eq!(qos.fps(), FPS);
    // Viewer 1 congests; the stream follows the slowest viewer.
    for _ in 0..2 {
        qos.user_network_delay(1, 1200);
    }
    assert_eq!(qos.fps(), 8);
    // Viewer 2 is fine and keeps its own target rather than inheriting viewer 1's.
    qos.user_network_delay(2, 10);
    assert_eq!(qos.users[&2].delay.fps, Some(FPS));
    // Once viewer 1 restores, the stream is back at once.
    for _ in 0..3 {
        qos.user_network_delay(1, 10);
    }
    assert_eq!(qos.fps(), FPS);
}
