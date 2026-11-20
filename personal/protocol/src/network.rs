use crate::{
    relay_proof_input, Access, Hello, RelayHello, RelayReply, RelaySide, Reply, Request, Secret,
    SessionId, VERSION,
};
use ring::hmac;
use std::{io, sync::Arc, time::Duration};
use tokio::{net::TcpStream, time};
use tokio_rustls::{
    client::TlsStream,
    rustls::{
        self,
        pki_types::{CertificateDer, ServerName},
    },
    TlsConnector,
};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub type Control = TlsStream<TcpStream>;

pub async fn open_control(
    host: &str,
    port: u16,
    root_cert: Vec<u8>,
    request: Access,
) -> io::Result<(Control, Reply)> {
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from(root_cert))
        .map_err(io::Error::other)?;
    let name = ServerName::try_from(host.to_owned()).map_err(io::Error::other)?;
    let mut cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(io::Error::other)?
    .with_root_certificates(roots)
    .with_no_client_auth();
    cfg.alpn_protocols = vec![b"rd-personal/1".to_vec()];
    time::timeout(CONNECT_TIMEOUT, async {
        let socket = TcpStream::connect((host, port)).await?;
        socket.set_nodelay(true)?;
        let mut stream = TlsConnector::from(Arc::new(cfg))
            .connect(name, socket)
            .await?;
        if stream.get_ref().1.alpn_protocol() != Some(b"rd-personal/1") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid TLS application protocol",
            ));
        }
        crate::write(
            &mut stream,
            &Hello {
                version: VERSION,
                request,
            },
        )
        .await?;
        let reply = crate::read(&mut stream).await?;
        if let Reply::Error { reason } = reply {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, reason));
        }
        Ok((stream, reply))
    })
    .await?
}

pub async fn call(stream: &mut Control, request: Request) -> io::Result<Reply> {
    time::timeout(CONNECT_TIMEOUT, async {
        crate::write(stream, &request).await?;
        let reply = crate::read(stream).await?;
        if let Reply::Error { reason } = reply {
            return Err(io::Error::other(reason));
        }
        Ok(reply)
    })
    .await?
}

pub async fn open_relay(
    host: &str,
    port: u16,
    session: SessionId,
    side: RelaySide,
    ticket: Secret,
) -> io::Result<TcpStream> {
    time::timeout(CONNECT_TIMEOUT, async {
        let mut socket = TcpStream::connect((host, port)).await?;
        socket.set_nodelay(true)?;
        let hello = RelayHello { session, side };
        crate::write(&mut socket, &hello).await?;
        let RelayReply::Challenge { nonce } = crate::read(&mut socket).await? else {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "relay challenge was refused",
            ));
        };
        let proof = hmac::sign(
            &hmac::Key::new(hmac::HMAC_SHA256, &ticket),
            &relay_proof_input(&hello, &nonce),
        );
        let mut bytes: Secret = [0; 32];
        bytes.copy_from_slice(proof.as_ref());
        crate::write(&mut socket, &bytes).await?;
        match crate::read(&mut socket).await? {
            RelayReply::Ready => Ok(socket),
            RelayReply::Error { reason } => {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, reason))
            }
            RelayReply::Challenge { .. } => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected second relay challenge",
            )),
        }
    })
    .await?
}
