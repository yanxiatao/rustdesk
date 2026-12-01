use std::{io, ops::ControlFlow, pin::Pin, task::Poll};

use base::message_proto::Message;
use hbb_common::{
    anyhow::ensure,
    bytes::{Bytes, BytesMut},
    futures::{future::poll_fn, Sink, Stream},
    protobuf::Message as _,
    tcp::FramedStream,
    ResultType,
};

pub(super) fn queue_video(stream: &mut FramedStream, message: &Message) -> ResultType<()> {
    ensure!(
        stream.0.write_buffer().is_empty(),
        "Pending relay TCP write"
    );
    let data = message.write_to_bytes()?;
    let Some(key) = stream.2.as_mut() else {
        hbb_common::anyhow::bail!("Relay video requires an authenticated stream");
    };
    Pin::new(&mut stream.0).start_send(Bytes::from(key.enc(&data)))?;
    Ok(())
}

pub(super) async fn next_while_flushing(
    stream: &mut FramedStream,
) -> ControlFlow<io::Result<()>, Option<io::Result<BytesMut>>> {
    poll_fn(|cx| {
        if let Poll::Ready(result) = Pin::new(&mut stream.0).poll_flush(cx) {
            return Poll::Ready(ControlFlow::Break(result));
        }
        Pin::new(&mut stream.0).poll_next(cx).map(|mut result| {
            if let (Some(Ok(data)), Some(key)) = (&mut result, &mut stream.2) {
                if let Err(err) = key.dec(data) {
                    return ControlFlow::Continue(Some(Err(err)));
                }
            }
            ControlFlow::Continue(result)
        })
    })
    .await
}

#[cfg(test)]
mod measurement;

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::{sodiumoxide::crypto::secretbox::Key, tcp::KxTranscript, tokio};

    #[tokio::test]
    async fn personal_weak_video_tcp_reads_input_while_video_cannot_flush() -> ResultType<()> {
        let (a, b) = tokio::io::duplex(64);
        let address = "127.0.0.1:0".parse()?;
        let mut host = FramedStream::from(a, address);
        let mut controller = FramedStream::from(b, address);
        let transcript = KxTranscript {
            initiator_pk: &[1; 32],
            responder_pk: &[2; 32],
            advertised: 1,
            picked: 1,
        };
        host.set_key_split(Key([11; 32]), false, &transcript)?;
        controller.set_key_split(Key([11; 32]), true, &transcript)?;

        let mut video = Message::new();
        video.mut_audio_frame().data = vec![17; 2048].into();
        queue_video(&mut host, &video)?;
        let mut input = Message::new();
        input.mut_mouse_event().x = 33;
        controller.send(&input).await?;
        let event = next_while_flushing(&mut host).await;
        let ControlFlow::Continue(Some(packet)) = event else {
            hbb_common::bail!("Reverse input should arrive before the video write completes");
        };
        assert_eq!(Message::parse_from_bytes(&packet?)?, input);

        let (event, received) = tokio::join!(next_while_flushing(&mut host), controller.next());
        assert!(matches!(event, ControlFlow::Break(Ok(()))));
        assert_eq!(
            Message::parse_from_bytes(&received.expect("video message")?)?,
            video
        );
        Ok(())
    }
}
