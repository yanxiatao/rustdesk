use base::message_proto::{Message, VoiceCallRequest, VoiceCallResponse};
use hbb_common::get_time;
use scrap::CodecFormat;
use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct QualityStatus {
    pub speed: Option<String>,
    #[cfg(feature = "personal")]
    pub video_bitrate_kbps: Option<u64>,
    #[cfg(feature = "personal")]
    pub received_fps: Option<HashMap<usize, i32>>,
    #[cfg(feature = "personal")]
    pub requested_fps: Option<usize>,
    #[cfg(feature = "personal")]
    pub effective_fps: Option<usize>,
    #[cfg(feature = "personal")]
    pub image_quality: Option<String>,
    #[cfg(feature = "personal")]
    pub fps_limited_by_decoder: bool,
    #[cfg(all(target_os = "android", feature = "personal"))]
    pub personal_stream_policy: Option<&'static str>,
    pub fps: HashMap<usize, i32>,
    pub delay: Option<i32>,
    pub target_bitrate: Option<i32>,
    pub codec_format: Option<CodecFormat>,
    pub chroma: Option<String>,
}

#[inline]
pub fn new_voice_call_request(is_connect: bool) -> Message {
    let mut req = VoiceCallRequest::new();
    req.is_connect = is_connect;
    req.req_timestamp = get_time();
    let mut msg = Message::new();
    msg.set_voice_call_request(req);
    msg
}

#[inline]
pub fn new_voice_call_response(request_timestamp: i64, accepted: bool) -> Message {
    let mut resp = VoiceCallResponse::new();
    resp.accepted = accepted;
    resp.req_timestamp = request_timestamp;
    resp.ack_timestamp = get_time();
    let mut msg = Message::new();
    msg.set_voice_call_response(resp);
    msg
}
