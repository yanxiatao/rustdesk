use base::message_proto::{video_frame::Union, VideoFrame};
use hbb_common::{anyhow::ensure, bytes::Bytes, ResultType};

const MIN_FILLER_BYTES: usize = 32;
const MAX_FILLER_BYTES: usize = 2 * 1024 * 1024;
const MAX_RESTORED_BYTES: usize = 16 * 1024 * 1024;
const FILLER_NAL_HEADER: [u8; 4] = [0, 0, 1, 12];

fn ends_with_filler_header(data: &[u8]) -> bool {
    let Some(first_nal) = data
        .strip_prefix(&[0, 0, 0, 1])
        .or_else(|| data.strip_prefix(&[0, 0, 1]))
    else {
        return false;
    };
    first_nal.len() > FILLER_NAL_HEADER.len()
        && matches!(first_nal[0] & 31, 1..=11 | 13..=23)
        && first_nal[0] & 128 == 0
        && first_nal.ends_with(&FILLER_NAL_HEADER)
}

pub(crate) fn pack(video: &VideoFrame) -> Option<VideoFrame> {
    let Union::H264s(original) = video.union.as_ref()? else {
        return None;
    };
    let original_size = original
        .frames
        .iter()
        .fold(0usize, |size, frame| size.saturating_add(frame.data.len()));
    if original_size > MAX_RESTORED_BYTES {
        return None;
    }
    let mut packed = None;
    let mut remaining = MAX_FILLER_BYTES;
    for (index, frame) in original.frames.iter().enumerate() {
        if remaining <= MIN_FILLER_BYTES || frame.personal_h264_filler != 0 {
            continue;
        }
        let Some(body) = frame.data.strip_suffix(&[0x80]) else {
            continue;
        };
        let Some(last_non_ff) = body.iter().rposition(|&byte| byte != 0xff) else {
            continue;
        };
        let header_end = last_non_ff + 1;
        let filler = body.len() - header_end;
        if !(MIN_FILLER_BYTES..remaining).contains(&filler)
            || !ends_with_filler_header(&body[..header_end])
        {
            continue;
        }
        let new_frame = &mut packed
            .get_or_insert_with(|| video.clone())
            .mut_h264s()
            .frames[index];
        new_frame.data = frame.data.slice(..header_end);
        new_frame.personal_h264_filler = filler as u32;
        remaining -= filler + 1;
    }
    packed
}

pub(crate) fn restore(video: &mut VideoFrame) -> ResultType<()> {
    let frames = match video.union.as_mut() {
        Some(Union::H264s(frames)) => &mut frames.frames,
        Some(
            Union::Vp8s(frames) | Union::Vp9s(frames) | Union::H265s(frames) | Union::Av1s(frames),
        ) => {
            ensure!(
                frames
                    .frames
                    .iter()
                    .all(|frame| frame.personal_h264_filler == 0),
                "H.264 filler metadata on a different codec"
            );
            return Ok(());
        }
        _ => return Ok(()),
    };
    if !frames.iter().any(|frame| frame.personal_h264_filler != 0) {
        return Ok(());
    }
    let mut restored_size = 0usize;
    let mut added = 0usize;
    // Validate the whole video message before allocating any expanded frame.
    for frame in frames.iter() {
        let filler = frame.personal_h264_filler as usize;
        if filler != 0 {
            ensure!(
                (MIN_FILLER_BYTES..MAX_FILLER_BYTES).contains(&filler)
                    && ends_with_filler_header(&frame.data),
                "Invalid H.264 filler length or NAL header"
            );
            added = added.saturating_add(filler + 1);
        }
        restored_size = restored_size.saturating_add(frame.data.len());
    }
    ensure!(
        added <= MAX_FILLER_BYTES && restored_size.saturating_add(added) <= MAX_RESTORED_BYTES,
        "Expanded H.264 video message exceeds the size limit"
    );
    for frame in frames {
        let filler = frame.personal_h264_filler as usize;
        if filler != 0 {
            let mut data = Vec::with_capacity(frame.data.len() + filler + 1);
            data.extend_from_slice(&frame.data);
            data.resize(data.len() + filler, 0xff);
            data.push(0x80);
            frame.data = Bytes::from(data);
            frame.personal_h264_filler = 0;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base::message_proto::{EncodedVideoFrame, EncodedVideoFrames};
    use hbb_common::protobuf::Message as _;

    fn frame(start: &[u8], filler: usize) -> EncodedVideoFrame {
        let mut data = vec![0, 0, 0, 1, 0x65, 0xaa, 0x80];
        data.extend_from_slice(start);
        data.push(12);
        data.resize(data.len() + filler, 0xff);
        data.push(0x80);
        EncodedVideoFrame {
            data: data.into(),
            key: true,
            pts: 123,
            ..Default::default()
        }
    }

    #[test]
    fn packed_protobuf_restores_exact_nal_bytes_and_keyframe_metadata() {
        let mut original = VideoFrame {
            display: 2,
            personal_display_probe: 77,
            ..Default::default()
        };
        original.set_h264s(EncodedVideoFrames {
            frames: vec![
                frame(&[0, 0, 0, 1], 4096),
                frame(&[0, 0, 1], 512),
                frame(&[0, 0, 1], 8),
                EncodedVideoFrame {
                    data: Bytes::from_static(&[0, 0, 0, 1, 12]),
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        let original_wire = original.write_to_bytes().unwrap();
        let packed_wire = pack(&original).unwrap().write_to_bytes().unwrap();
        assert!(original_wire.len() - packed_wire.len() > 4500);
        let mut decoded = VideoFrame::parse_from_bytes(&packed_wire).unwrap();
        restore(&mut decoded).unwrap();
        assert_eq!(decoded.write_to_bytes().unwrap(), original_wire);
    }

    #[test]
    fn rejects_malformed_batches_before_restoring_any_payload() {
        let mut video = VideoFrame::new();
        video.mut_h264s().frames = vec![
            frame(&[0, 0, 1], MAX_FILLER_BYTES / 2),
            frame(&[0, 0, 1], 32),
        ];
        let mut packed = pack(&video).unwrap();
        packed.mut_h264s().frames[1].personal_h264_filler = (MAX_FILLER_BYTES / 2) as u32;
        let bad = packed.write_to_bytes().unwrap();
        assert!(restore(&mut packed).is_err());
        assert_eq!(packed.write_to_bytes().unwrap(), bad);
        let invalid = &mut packed.mut_h264s().frames[1];
        invalid.data = Bytes::from_static(&[0, 0, 0, 1, 12]);
        invalid.personal_h264_filler = 32;
        assert!(restore(&mut packed).is_err());
    }
}
