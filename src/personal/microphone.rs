#[cfg(any(target_os = "android", test))]
use base::message_proto::Message;
use base::message_proto::PersonalMicFrame;
#[cfg(any(windows, test))]
use hbb_common::bail;
use hbb_common::ResultType;
use magnum_opus::Channels;
#[cfg(any(windows, test))]
use magnum_opus::Decoder;
#[cfg(any(target_os = "android", test))]
use magnum_opus::{Application, Encoder};

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
pub(crate) use android::Capture;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{CableMissing, Sink};

const SAMPLE_RATE: u32 = 48_000;
const FRAME_SAMPLES: usize = 960;
const MAX_PACKET: usize = 1275;
const QUEUE_FRAMES: usize = 8;

#[cfg(any(target_os = "android", test))]
fn encoder() -> ResultType<Encoder> {
    Ok(Encoder::new(
        SAMPLE_RATE,
        Channels::Mono,
        Application::Voip,
    )?)
}

#[cfg(any(target_os = "android", test))]
fn encode(
    encoder: &mut Encoder,
    run: u64,
    pcm: &[i16; FRAME_SAMPLES],
) -> ResultType<PersonalMicFrame> {
    let mut opus = [0; MAX_PACKET];
    let size = encoder.encode(pcm, &mut opus)?;
    Ok(PersonalMicFrame {
        run,
        opus: opus[..size].to_vec().into(),
        ..Default::default()
    })
}

#[cfg(any(windows, test))]
fn decoder() -> ResultType<Decoder> {
    Ok(Decoder::new(SAMPLE_RATE, Channels::Mono)?)
}

#[cfg(any(windows, test))]
fn decode(decoder: &mut Decoder, frame: &PersonalMicFrame) -> ResultType<[f32; FRAME_SAMPLES]> {
    if !valid_packet(&frame.opus) {
        bail!("无效的虚拟麦克风数据包");
    }
    let mut pcm = [0.; FRAME_SAMPLES];
    if decoder.decode_float(&frame.opus, &mut pcm, false)? != FRAME_SAMPLES {
        bail!("虚拟麦克风音频帧时长无效");
    }
    Ok(pcm)
}

#[cfg(any(windows, test))]
fn valid_packet(opus: &[u8]) -> bool {
    !opus.is_empty() && opus.len() <= MAX_PACKET
}

#[cfg(any(target_os = "android", test))]
pub(crate) fn audio_message(frame: PersonalMicFrame) -> Message {
    let mut message = Message::new();
    message.set_personal_mic_frame(frame);
    message
}

pub(crate) fn status(run: u64, state: &str, detail: &str) -> String {
    serde_json::json!({
        "type": "microphone",
        "run": run,
        "state": state,
        "message": detail
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_pcm_round_trips_through_the_session_packet() {
        let mut encoder = encoder().unwrap();
        let mut decoder = decoder().unwrap();
        let mut decoded = Vec::new();
        for block in 0..8 {
            let pcm = std::array::from_fn(|offset| {
                let phase = (block * FRAME_SAMPLES + offset) as f32 * std::f32::consts::TAU * 440.
                    / SAMPLE_RATE as f32;
                (phase.sin() * 12000.) as i16
            });
            let frame = encode(&mut encoder, 42, &pcm).unwrap();
            let message = audio_message(frame);
            use hbb_common::protobuf::Message as _;
            let received = Message::parse_from_bytes(&message.write_to_bytes().unwrap()).unwrap();
            let frame = received.personal_mic_frame();
            assert_eq!(frame.run, 42);
            decoded.extend(decode(&mut decoder, frame).unwrap());
        }
        let samples = &decoded[FRAME_SAMPLES * 2..];
        let rms = (samples.iter().map(|sample| sample * sample).sum::<f32>()
            / samples.len() as f32)
            .sqrt();
        let transitions = samples
            .windows(2)
            .filter(|pair| pair[0] <= 0. && pair[1] > 0.)
            .count();
        assert!((0.15..0.36).contains(&rms));
        assert!((49..56).contains(&transitions));
        assert!(decode(&mut decoder, &PersonalMicFrame::new()).is_err());
    }
}
