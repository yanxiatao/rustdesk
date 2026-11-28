use base::message_proto::Message;
use hbb_common::{
    bytes::BytesMut,
    protobuf::{self, Message as _},
};

pub(super) fn parse_direct_packet(packet: BytesMut) -> protobuf::Result<Message> {
    // Message.video_frame is field 6 with the length-delimited wire type.
    const VIDEO_FRAME_TAG: u8 = (6 << 3) | 2;
    // WebRTC returns a slice of its 256 KiB scratch buffer for a single fragment.
    // Restrict sharing to substantial slices and leave fragment reassembly buffers with WebRTC.
    if (32 * 1024..=60_000).contains(&packet.len()) && packet.first() == Some(&VIDEO_FRAME_TAG) {
        Message::parse_from_tokio_bytes(&packet.freeze())
    } else {
        Message::parse_from_bytes(&packet)
    }
}
