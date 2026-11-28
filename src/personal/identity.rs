use super::{Grant, RelaySide, Secret};
use hbb_common::{
    anyhow::{anyhow, Context},
    config::Config,
    sodiumoxide::crypto::{box_, sign},
    tcp::{self, KxTranscript},
    tokio::time,
    ResultType, Stream,
};
use std::time::Duration;

#[derive(serde::Serialize, serde::Deserialize)]
struct Proof {
    ephemeral: Secret,
    signature: Vec<u8>,
    sealed_key: Vec<u8>,
}

async fn send(stream: &mut Stream, message: &Proof) -> ResultType<()> {
    stream.send_raw(serde_json::to_vec(message)?).await
}

async fn receive(stream: &mut Stream) -> ResultType<Proof> {
    let bytes = stream
        .next()
        .await
        .context("peer closed during identity verification")??;
    Ok(serde_json::from_slice(&bytes)?)
}

async fn verify_inner(
    stream: &mut Stream,
    grant: &Grant,
    side: RelaySide,
    local_key: &sign::SecretKey,
) -> ResultType<()> {
    let remote_key = sign::PublicKey(grant.peer_key);
    let (ephemeral, secret) = box_::gen_keypair();
    let own_fp = stream.dtls_fingerprint(true).await;
    let peer_fp = stream.dtls_fingerprint(false).await;
    if stream.is_webrtc() && (own_fp.is_none() || peer_fp.is_none()) {
        hbb_common::bail!("DTLS verification data is unavailable");
    }
    let (controller_fp, host_fp) = if side == RelaySide::Controller {
        (own_fp, peer_fp)
    } else {
        (peer_fp, own_fp)
    };
    let scope = serde_json::to_vec(&(
        "rd-personal/identity/v1",
        grant.session,
        grant.kind,
        stream.is_webrtc(),
        controller_fp,
        host_fp,
    ))?;
    let mut transcript = scope;
    let (a, b, key) = if side == RelaySide::Host {
        transcript.extend_from_slice(&ephemeral.0);
        send(
            stream,
            &Proof {
                ephemeral: ephemeral.0,
                signature: sign::sign_detached(&transcript, local_key)
                    .to_bytes()
                    .to_vec(),
                sealed_key: Vec::new(),
            },
        )
        .await?;
        let proof = receive(stream).await?;
        transcript.extend_from_slice(&proof.ephemeral);
        transcript.extend_from_slice(&proof.sealed_key);
        validate(&proof.signature, &transcript, &remote_key)?;
        let key = tcp::Encrypt::decode(&proof.sealed_key, &proof.ephemeral, &secret)?;
        (proof.ephemeral, ephemeral.0, key)
    } else {
        let hello = receive(stream).await?;
        if !hello.sealed_key.is_empty() {
            hbb_common::bail!("Unexpected data in controlled-device identity frame");
        }
        transcript.extend_from_slice(&hello.ephemeral);
        validate(&hello.signature, &transcript, &remote_key)?;
        let (asymmetric, sealed, key) = crate::create_symmetric_key_msg(hello.ephemeral);
        let ephemeral: Secret = asymmetric
            .as_ref()
            .try_into()
            .context("invalid ephemeral key")?;
        transcript.extend_from_slice(&ephemeral);
        transcript.extend_from_slice(&sealed);
        send(
            stream,
            &Proof {
                ephemeral,
                signature: sign::sign_detached(&transcript, local_key)
                    .to_bytes()
                    .to_vec(),
                sealed_key: sealed.into(),
            },
        )
        .await?;
        (ephemeral, hello.ephemeral, key)
    };
    let version = if stream.is_webrtc() {
        0
    } else {
        tcp::KX_VERSION_LATEST
    };
    stream.set_negotiated_key(
        key,
        side == RelaySide::Controller,
        &KxTranscript {
            initiator_pk: &a,
            responder_pk: &b,
            advertised: version,
            picked: version,
        },
    )?;
    if !stream.is_secured() {
        hbb_common::bail!("Personal session encryption is required");
    }
    Ok(())
}

pub async fn verify(stream: &mut Stream, grant: &Grant, side: RelaySide) -> ResultType<()> {
    let local_key = Config::get_key_pair().0;
    let local_key =
        sign::SecretKey::from_slice(&local_key).context("invalid device signing key")?;
    stream.set_max_packet_length(4096);
    time::timeout(
        Duration::from_secs(6),
        verify_inner(stream, grant, side, &local_key),
    )
    .await
    .context("peer identity verification timed out")??;
    stream.set_max_packet_length(usize::MAX);
    Ok(())
}

fn validate(raw: &[u8], transcript: &[u8], key: &sign::PublicKey) -> ResultType<()> {
    let signature =
        sign::Signature::from_bytes(raw).map_err(|_| anyhow!("invalid peer identity signature"))?;
    if !sign::verify_detached(&signature, transcript, key) {
        hbb_common::bail!("Peer identity does not match its enrolled key");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::tokio::{
        self,
        net::{TcpListener, TcpStream},
    };
    use rustdesk_personal_protocol::SessionKind;

    #[tokio::test]
    async fn personal_relay_requires_matching_peer_keys() -> ResultType<()> {
        hbb_common::sodiumoxide::init().map_err(|_| anyhow!("libsodium initialization failed"))?;
        let (host_pk, host_sk) = sign::gen_keypair();
        let (controller_pk, controller_sk) = sign::gen_keypair();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let grant = |side, peer_key| Grant {
            session: [21; 16],
            peer: "device".to_owned(),
            peer_ip: addr.ip(),
            peer_key,
            kind: SessionKind::Desktop,
            side,
            relay_bitrate_kbps: Some(6400),
            trickle_ice: false,
        };
        let mut host_grant = grant(RelaySide::Host, controller_pk.0);
        let controller_grant = grant(RelaySide::Controller, host_pk.0);
        let (socket, (accepted, peer)) =
            tokio::try_join!(TcpStream::connect(addr), listener.accept())?;
        let mut controller = Stream::Tcp(tcp::FramedStream::from(socket, addr));
        let mut host = Stream::Tcp(tcp::FramedStream::from(accepted, peer));
        tokio::try_join!(
            verify_inner(
                &mut controller,
                &controller_grant,
                RelaySide::Controller,
                &controller_sk
            ),
            verify_inner(&mut host, &host_grant, RelaySide::Host, &host_sk),
        )?;
        assert!(controller.is_secured() && host.is_secured());
        controller
            .send_raw(b"personal ciphertext framing".to_vec())
            .await?;
        assert_eq!(
            host.next().await.context("test stream closed")??.as_ref(),
            b"personal ciphertext framing"
        );

        let (socket, (accepted, peer)) =
            tokio::try_join!(TcpStream::connect(addr), listener.accept())?;
        let mut controller = Stream::Tcp(tcp::FramedStream::from(socket, addr));
        let mut host = Stream::Tcp(tcp::FramedStream::from(accepted, peer));
        host_grant.peer_key = host_pk.0;
        let (_, rejection) = tokio::join!(
            verify_inner(
                &mut controller,
                &controller_grant,
                RelaySide::Controller,
                &controller_sk
            ),
            verify_inner(&mut host, &host_grant, RelaySide::Host, &host_sk),
        );
        assert!(rejection.is_err());
        assert!(!host.is_secured());
        Ok(())
    }
}
