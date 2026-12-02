use base::message_proto::{Message, PersonalSession};
use hbb_common::{bail, ResultType};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DisplayMode {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
}

impl DisplayMode {
    pub fn validate(self) -> ResultType<()> {
        let Self { width, height, hz } = self;
        if !(240..=8192).contains(&width)
            || !(240..=8192).contains(&height)
            || width.max(height) < 320
            || width % 2 != 0
            || height % 2 != 0
            || u64::from(width) * u64::from(height) > 7680 * 4320
        {
            bail!("虚拟屏需要偶数宽高，短边至少 240、长边至少 320，单边最多 8192，总像素最多 7680×4320");
        }
        if !(1..=480).contains(&hz) {
            bail!("虚拟屏刷新率必须在 1–480 Hz 之间");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Command {
    Gamepad {
        index: u32,
        connected: bool,
        buttons: u32,
        lx: i32,
        ly: i32,
        rx: i32,
        ry: i32,
        lt: u32,
        rt: u32,
    },
    Display {
        enabled: bool,
        width: u32,
        height: u32,
        hz: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<u64>,
    },
    DisplayConfirm {
        request_id: u64,
        width: u32,
        height: u32,
    },
    Microphone {
        run: u64,
        enabled: bool,
    },
    CursorTracking {
        enabled: bool,
    },
}

const MAX_SESSION_JSON: usize = 4096;

pub(crate) fn validate_peer_event(value: &str) -> ResultType<()> {
    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum PeerEvent {
        Display,
        DisplayTarget,
        EncodedSize,
        Microphone,
        GamepadStatus,
        Rumble,
        CursorTracking { x: i32, y: i32 },
        Error,
    }

    if value.len() > MAX_SESSION_JSON {
        bail!("个人会话响应过长");
    }
    if let PeerEvent::CursorTracking { x, y } = serde_json::from_str::<PeerEvent>(value)? {
        // The cursor service uses this sentinel when no desktop position is available.
        hbb_common::anyhow::ensure!(x != i32::MIN && y != i32::MIN, "无效的指针坐标");
    }
    Ok(())
}

pub(crate) fn parse(value: &str) -> ResultType<Command> {
    if value.len() > MAX_SESSION_JSON {
        bail!("个人会话指令过长");
    }
    let command: Command = serde_json::from_str(value)?;
    match &command {
        Command::Microphone { run: 0, .. } => bail!("无效的麦克风会话标识"),
        Command::Display {
            request_id: Some(0),
            ..
        }
        | Command::DisplayConfirm { request_id: 0, .. } => bail!("无效的虚拟屏请求标识"),
        Command::Gamepad {
            index,
            buttons,
            lx,
            ly,
            rx,
            ry,
            lt,
            rt,
            ..
        } => {
            if *index >= 4
                || buttons & !0xf3ff != 0
                || [lx, ly, rx, ry]
                    .iter()
                    .any(|axis| !(-32768..=32767).contains(*axis))
                || *lt > 255
                || *rt > 255
            {
                bail!("手柄状态超出有效范围");
            }
        }
        Command::Display {
            enabled: true,
            width,
            height,
            hz,
            ..
        } => {
            DisplayMode {
                width: *width,
                height: *height,
                hz: *hz,
            }
            .validate()?;
        }
        _ => {}
    }
    Ok(command)
}

#[cfg(any(windows, test))]
pub(crate) fn command_error(value: &str, error: &hbb_common::anyhow::Error) -> Message {
    #[derive(Deserialize)]
    struct Correlation<'a> {
        op: &'a str,
        request_id: Option<u64>,
    }

    let correlation = if value.len() <= MAX_SESSION_JSON {
        serde_json::from_str::<Correlation>(value).ok()
    } else {
        None
    };
    let op = correlation.as_ref().map(|r| r.op).filter(|op| {
        matches!(*op, "display" | "display_confirm" | "gamepad" | "microphone")
    });
    message(serde_json::json!({
        "type": "error", "op": op, "request_id": correlation.and_then(|r| r.request_id),
        "message": error.to_string()
    }).to_string())
}

pub(crate) fn display_confirmation(request_id: u64, width: usize, height: usize) -> Message {
    message(
        serde_json::json!({
            "op": "display_confirm", "request_id": request_id, "width": width, "height": height
        })
        .to_string(),
    )
}

pub(crate) fn message(value: String) -> Message {
    let mut message = Message::new();
    message.set_personal_session(PersonalSession {
        json: value,
        ..Default::default()
    });
    message
}

pub(crate) fn command_message(value: &str) -> ResultType<Message> {
    Ok(message(serde_json::to_string(&parse(value)?)?))
}

#[cfg(all(feature = "flutter", any(test, all(target_os = "android", feature = "hwcodec"))))]
pub(crate) fn refresh_android_video_renderer(sessions: Vec<crate::flutter::FlutterSession>) {
    use crate::client::{Data, Interface, LoginConfigHandler};

    for session in sessions {
        if session.is_default() && session.connection_round_state.lock().unwrap().is_connected() {
            session.send(Data::ResetDecoder(None));
            session.send(Data::Message(LoginConfigHandler::refresh()));
        }
    }
}

pub(crate) fn deliver(peer: &str, value: &str) {
    #[cfg(feature = "flutter")]
    if let Some(session) = crate::flutter::sessions::get_session_by_peer_id(
        peer.to_owned(),
        hbb_common::rendezvous_proto::ConnType::DEFAULT_CONN,
    ) {
        session.push_event("personal_session", &[("json", value)], &[]);
    }
    #[cfg(not(feature = "flutter"))]
    hbb_common::log::warn!("Personal session event for {peer}: {value}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "flutter")]
    #[test]
    fn replacement_android_renderer_reopens_connected_desktop_streams_with_keyframes() {
        use crate::{client::Data, flutter::FlutterSession};
        use hbb_common::{rendezvous_proto::ConnType, tokio::sync::mpsc};

        let desktop = FlutterSession::default();
        let files = FlutterSession::default();
        files.lc.write().unwrap().conn_type = ConnType::FILE_TRANSFER;
        let (desktop_tx, mut desktop_rx) = mpsc::unbounded_channel();
        let (files_tx, mut files_rx) = mpsc::unbounded_channel();
        *desktop.sender.write().unwrap() = Some(desktop_tx);
        *files.sender.write().unwrap() = Some(files_tx);
        for session in [&desktop, &files] {
            session.connection_round_state.lock().unwrap().set_connected();
        }

        refresh_android_video_renderer(vec![desktop, files]);

        assert!(matches!(desktop_rx.try_recv(), Ok(Data::ResetDecoder(None))));
        assert!(matches!(desktop_rx.try_recv(), Ok(Data::Message(msg)) if msg.misc().refresh_video()));
        assert!(files_rx.try_recv().is_err());
    }

    #[test]
    fn peer_events_accept_server_reports_and_reject_local_render_events() {
        for kind in ["display", "display_target", "encoded_size", "microphone", "gamepad_status", "rumble", "error"] {
            let report = serde_json::json!({"type": kind, "display": 0}).to_string();
            assert!(validate_peer_event(&report).is_ok(), "{kind}");
        }
        for kind in ["video_texture", "decoded_size", "video_stats"] {
            assert!(validate_peer_event(&serde_json::json!({"type": kind}).to_string()).is_err());
        }
    }

    #[test]
    fn only_bounded_commands_supply_error_correlation() {
        let request = r#"{"op":"display","request_id":17}"#;
        let response = |input: &str| {
            let error = parse(input).unwrap_err();
            let reply = command_error(input, &error);
            serde_json::from_str::<serde_json::Value>(&reply.personal_session().json).unwrap()
        };
        assert_eq!(response(request)["request_id"], 17);
        let large = format!("{request}{}", " ".repeat(MAX_SESSION_JSON));
        let reply = response(&large);
        assert!(reply["op"].is_null() && reply["request_id"].is_null());
        assert!(reply.to_string().len() < MAX_SESSION_JSON);
    }

    #[test]
    fn input_and_display_requests_validate_the_actual_payload() {
        let valid = r#"{"op":"gamepad","index":0,"connected":true,"buttons":4096,"lx":-32768,"ly":32767,"rx":0,"ry":0,"lt":255,"rt":0}"#;
        let message = command_message(valid).unwrap();
        assert!(matches!(
            parse(&message.personal_session().json).unwrap(),
            Command::Gamepad { lx: -32768, .. }
        ));
        assert!(parse(&valid.replace("4096", "1024")).is_err());
        assert!(parse(&valid.replace("255", "256")).is_err());
    }

    #[test]
    fn display_requests_round_trip_custom_modes_and_reject_invalid_geometry() {
        let request = |width: u32, height: u32, hz: u32| {
            command_message(
                &serde_json::json!({
                    "op": "display", "enabled": true, "width": width, "height": height, "hz": hz
                })
                .to_string(),
            )
        };
        for (width, height, hz) in [(7680, 4320, 480), (4320, 7680, 360), (8192, 2160, 165)] {
            let message = request(width, height, hz).unwrap();
            assert!(matches!(
                parse(&message.personal_session().json),
                Ok(Command::Display { width: w, height: h, hz: r, .. }) if (w, h, r) == (width, height, hz)
            ));
        }
        for (width, height, hz) in [
            (8194, 2160, 60),
            (8192, 4320, 60),
            (5121, 2880, 60),
            (240, 240, 60),
            (7680, 4320, 481),
            (1920, 1080, 0),
            (u32::MAX, u32::MAX, u32::MAX),
        ] {
            assert!(request(width, height, hz).is_err(), "{width}×{height}@{hz}");
        }
    }

    #[test]
    fn display_confirmation_returns_the_decoded_size_to_the_request_owner() {
        let message = display_confirmation(17, 7680, 4320);
        assert!(matches!(
            parse(&message.personal_session().json),
            Ok(Command::DisplayConfirm {
                request_id: 17,
                width: 7680,
                height: 4320
            })
        ));
        let legacy = command_message(
            r#"{"op":"display","enabled":true,"width":1920,"height":1080,"hz":60}"#,
        )
        .unwrap();
        assert!(matches!(
            parse(&legacy.personal_session().json),
            Ok(Command::Display {
                request_id: None,
                ..
            })
        ));
        assert!(parse(&display_confirmation(0, 7680, 4320).personal_session().json).is_err());
    }
}
