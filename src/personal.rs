#[cfg(windows)]
pub(crate) mod audio;
#[cfg(any(target_os = "android", windows, test))]
pub(crate) mod microphone;
mod identity;
mod profile;
pub(crate) mod session;
#[cfg(any(target_os = "android", test))]
pub(crate) mod stream_policy;

#[cfg(windows)]
pub(crate) fn trace_video_frame(stage: &str, video: &base::message_proto::VideoFrame) {
    use base::message_proto::video_frame::Union::*;
    if let Some(Vp8s(frames) | Vp9s(frames) | Av1s(frames) | H264s(frames) | H265s(frames)) =
        video.union.as_ref()
    {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let timestamp = START.get_or_init(std::time::Instant::now).elapsed().as_micros();
        for frame in &frames.frames {
            hbb_common::log::trace!(
                target: "personal_video",
                "stage={stage} display={} pts_ms={} key={} local_us={timestamp}",
                video.display, frame.pts, frame.key,
            );
        }
    }
}
pub(crate) mod video_filler;
pub(crate) mod video_receipts;
#[cfg(windows)]
pub(crate) mod gamepad;

use hbb_common::{
    anyhow::{anyhow, Context},
    bail,
    config::Config,
    log, tcp,
    tokio::{
        self,
        io::{split, AsyncRead, AsyncWrite},
        sync::{mpsc, oneshot, watch},
        time::{self, Instant},
    },
    webrtc::WebRTCStream,
    ResultType, Stream,
};
use rustdesk_personal_protocol::{
    self as protocol, network, Access, Ice, RelaySide, Reply, Request, Secret, SessionId,
    SessionKind, HEARTBEAT_SECS, LEASE_SECS,
};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    time::Duration,
};

const DIRECT_BUDGET: Duration = Duration::from_secs(7);
pub(crate) const LEGACY_VIDEO_FPS: i32 = 144;
pub(crate) const MAX_VIDEO_FPS: i32 = 480;
pub(crate) const HOST_VIDEO_FPS: i32 = if cfg!(windows) {
    MAX_VIDEO_FPS
} else {
    LEGACY_VIDEO_FPS
};
pub(crate) const DEFAULT_VIDEO_FPS_OPTION: &str = "personal-default-fps";
pub(crate) const DATA_SAVER_OPTION: &str = "personal-data-saver";

#[derive(Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
struct Profile {
    host: String,
    control_port: u16,
    relay_port: u16,
    ca_der: Vec<u8>,
    id: String,
    token: Secret,
}

#[derive(Clone)]
pub struct Grant {
    session: SessionId,
    pub peer: String,
    peer_ip: IpAddr,
    peer_key: Secret,
    pub kind: SessionKind,
    pub relay_bitrate_kbps: Option<u32>,
    side: RelaySide,
    trickle_ice: bool,
}

impl Grant {
    fn read(reply: Reply) -> ResultType<Self> {
        let Reply::Session {
            session,
            peer,
            peer_ip,
            peer_key,
            kind,
            side,
            trickle_ice,
        } = reply
        else {
            bail!("Expected a personal session grant");
        };
        Ok(Self {
            session,
            peer,
            peer_ip,
            peer_key,
            kind,
            side,
            trickle_ice,
            relay_bitrate_kbps: None,
        })
    }

    pub fn permits_login(&self, login: &base::message_proto::LoginRequest) -> bool {
        use base::message_proto::login_request::Union;
        login.my_id == self.peer
            && match (self.kind, &login.union) {
                (SessionKind::Desktop | SessionKind::ExtendedDisplay, None) => true,
                (SessionKind::Files, Some(Union::FileTransfer(_))) => true,
                (SessionKind::Terminal, Some(Union::Terminal(_))) => true,
                (SessionKind::Tunnel, Some(Union::PortForward(tunnel))) => tunnel.multiplex,
                _ => false,
            }
    }
}

pub struct Lease {
    _stop: oneshot::Sender<()>,
}

impl Profile {
    async fn auth(&self, listen: bool) -> ResultType<(network::Control, protocol::Roles)> {
        if self.id != Config::get_id() {
            bail!("The device ID changed. Re-pair the device");
        }
        let (wire, reply) = network::open_control(
            &self.host,
            self.control_port,
            self.ca_der.clone(),
            Access::Authenticate {
                id: self.id.clone(),
                token: self.token,
                listen,
                trickle_ice: true,
            },
        )
        .await?;
        let Reply::Authenticated { roles } = reply else {
            bail!("Unexpected personal authentication reply")
        };
        Ok((wire, roles))
    }

    fn configure_ice(wire: &network::Control) -> ResultType<()> {
        // STUN authorization uses the signaling connection's address family.
        let value = format!("stun:{}", wire.get_ref().0.peer_addr()?);
        if Config::get_option("ice-servers") != value {
            Config::set_option("ice-servers".to_owned(), value);
        }
        Ok(())
    }
}

struct Pc(Option<WebRTCStream>);

impl Pc {
    async fn new(offer: &str) -> ResultType<Self> {
        Ok(Self(Some(
            WebRTCStream::new(offer, false, DIRECT_BUDGET.as_millis() as u64).await?,
        )))
    }

    fn get(&mut self) -> ResultType<&mut WebRTCStream> {
        self.0.as_mut().context("ICE connection already consumed")
    }

    fn take(&mut self) -> ResultType<WebRTCStream> {
        self.0.take().context("ICE connection already consumed")
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        if let Some(stream) = self.0.take() {
            stream.close_detached();
        }
    }
}

impl From<&Grant> for Request {
    fn from(grant: &Grant) -> Self {
        Request::Close {
            session: grant.session,
        }
    }
}

pub async fn dial(
    target: &str,
    kind: SessionKind,
    force_relay: bool,
    stage: impl Fn(&'static str),
) -> ResultType<(Stream, bool, Vec<u8>, Lease)> {
    let profile =
        profile::current()?.context("Pair this device with your personal server first")?;
    stage("authenticating");
    let (mut wire, _) = profile.auth(false).await?;
    stage("requesting");
    let grant = Grant::read(
        network::call(
            &mut wire,
            Request::Connect {
                target: target.to_owned(),
                kind,
            },
        )
        .await?,
    )?;
    if grant.peer != target || grant.side != RelaySide::Controller || grant.kind != kind {
        bail!("Unexpected personal session grant scope");
    }

    stage("negotiating");
    let mut pcs = None;
    let mut direct_endpoint = None;
    let mut reader = protocol::Reader::default();
    if !force_relay {
        Profile::configure_ice(&wire)?;
        if let Some(pc) = initiator_ice(&mut wire, &mut reader, &grant).await? {
            pcs = Some(Pc(Some(pc)));
        }
    }
    let direct = pcs.is_some();
    let stream = if let Some(mut pc) = pcs {
        let pc_stream = pc.get()?.clone();
        let mut stream = Stream::WebRTC(pc_stream.clone());
        identity::verify(&mut stream, &grant, RelaySide::Controller).await?;
        send(
            &mut wire,
            &Request::SelectDirect {
                session: grant.session,
            },
        )
        .await?;
        wait_direct(&mut wire, &mut reader, &grant).await?;
        direct_endpoint = Some(pc.take()?);
        stream
    } else {
        stage("relay");
        send(
            &mut wire,
            &Request::UseRelay {
                session: grant.session,
            },
        )
        .await?;
        let mut stream = dial_relay(&mut wire, &mut reader, &profile, &grant).await?;
        identity::verify(&mut stream, &grant, RelaySide::Controller).await?;
        stream
    };

    let (stop, discarded) = oneshot::channel();
    let session = grant.session;
    tokio::spawn(async move {
        if let Err(err) = supervise(wire, session, discarded).await {
            log::info!("Personal session authorization ended: {err:#}");
        }
        if let Some(pc) = direct_endpoint {
            pc.close_detached();
        }
    });
    Ok((
        stream,
        direct,
        grant.peer_key.to_vec(),
        Lease { _stop: stop },
    ))
}

async fn initiator_ice(
    wire: &mut (impl AsyncRead + AsyncWrite + Unpin),
    reader: &mut protocol::Reader,
    grant: &Grant,
) -> ResultType<Option<WebRTCStream>> {
    let deadline = Instant::now() + DIRECT_BUDGET;
    let mut pc = match time::timeout_at(deadline, Pc::new("")).await {
        Ok(Ok(pc)) => pc,
        Ok(Err(err)) => {
            log::info!("Personal ICE setup failed, requesting relay: {err:#}");
            return Ok(None);
        }
        Err(err) => {
            log::debug!("P2P setup timed out: {err}");
            return Ok(None);
        }
    };
    let connection = pc.get()?.clone();
    let offer = match time::timeout_at(deadline, personal_ice_endpoint(&connection, grant.trickle_ice)).await {
        Ok(Ok(offer)) => offer,
        result => {
            log::debug!("Personal ICE offer gathering failed, requesting relay: {result:?}");
            return Ok(None);
        }
    };
    send(
        wire,
        &Request::Signal {
            session: grant.session,
            ice: Ice::Offer(offer),
        },
    )
    .await?;
    // A one-shot host starts gathering only after receiving the complete offer.
    let deadline = if grant.trickle_ice { deadline } else { Instant::now() + DIRECT_BUDGET };
    let timer = time::sleep_until(deadline);
    tokio::pin!(timer);
    let mut candidates = connection.take_local_ice_rx().context("Missing local ICE candidates")?;
    let mut pending = connection.clone();
    let connected = pending.wait_connected(0);
    tokio::pin!(connected);
    let mut gathering = grant.trickle_ice;
    let mut before_answer = Some(Vec::<String>::new());
    let mut early_sent = 0;
    loop {
        tokio::select! {
            _ = &mut timer => {
                log::debug!("Personal ICE timed out (answer received: {}), requesting relay", before_answer.is_none());
                return Ok(None);
            }
            outcome = &mut connected, if before_answer.is_none() => match outcome {
                Ok(()) => return Ok(Some(pc.take()?)),
                Err(err) => {
                    log::info!("ICE could not connect, requesting relay: {err:#}");
                    return Ok(None);
                }
            },
            // Leave room in a legacy host's eight-message mailbox while it creates the answer.
            local = candidates.recv(), if gathering && (before_answer.is_none() || early_sent < 4) => match local {
                Some(candidate) => {
                    if before_answer.is_some() { early_sent += 1; }
                    send(wire, &candidate_signal(grant, candidate)).await?;
                }
                None => gathering = false,
            },
            reply = reader.read::<Reply>(wire) => match reply? {
                Reply::Signal { session, ice: Ice::Answer(answer) }
                    if session == grant.session && before_answer.is_some() => {
                        connection.set_remote_endpoint(&answer).await?;
                        for candidate in before_answer.take().unwrap_or_default() {
                            connection.add_remote_ice_candidate(&candidate).await?;
                        }
                        timer.as_mut().reset(Instant::now() + DIRECT_BUDGET);
                    }
                Reply::Signal { session, ice: Ice::Candidate(candidate) }
                    if session == grant.session => {
                        if let Some(early) = before_answer.as_mut() {
                            if !grant.trickle_ice || early.len() >= 32 {
                                bail!("Unexpected ICE candidates before the answer");
                            }
                            early.push(candidate);
                        } else {
                            connection.add_remote_ice_candidate(&candidate).await?;
                        }
                    }
                Reply::Error { reason } => return Err(reason.into()),
                Reply::Closed { .. } => bail!("Personal session was revoked"),
                _ => bail!("Unexpected P2P signaling message"),
            },
        }
    }
}

fn candidate_signal(grant: &Grant, candidate: String) -> Request {
    Request::Signal {
        session: grant.session,
        ice: Ice::Candidate(candidate),
    }
}

async fn personal_ice_endpoint(connection: &WebRTCStream, trickle: bool) -> ResultType<String> {
    if trickle {
        Ok(connection.local_endpoint().to_owned())
    } else {
        connection.get_local_endpoint().await
    }
}

async fn send(wire: &mut (impl AsyncWrite + Unpin), request: &Request) -> ResultType<()> {
    time::timeout(network::CONNECT_TIMEOUT, protocol::write(wire, request)).await??;
    Ok(())
}

async fn wait_direct(
    wire: &mut network::Control,
    reader: &mut protocol::Reader,
    grant: &Grant,
) -> ResultType<()> {
    time::timeout(network::CONNECT_TIMEOUT, async {
        loop {
            match reader.read::<Reply>(wire).await? {
                Reply::Signal { session, ice: Ice::Candidate(_) } if session == grant.session => {}
                Reply::Direct { session } if session == grant.session => return Ok(()),
                Reply::Error { reason } => return Err(reason.into()),
                _ => bail!("Personal direct session was not authorized"),
            }
        }
    })
    .await?
}

async fn dial_relay(
    wire: &mut network::Control,
    reader: &mut protocol::Reader,
    profile: &Profile,
    grant: &Grant,
) -> ResultType<Stream> {
    time::timeout(network::CONNECT_TIMEOUT, async {
        loop {
            match reader.read::<Reply>(wire).await? {
                Reply::Signal { session, .. } if session == grant.session => continue,
                Reply::Relay {
                    session,
                    ticket,
                    side,
                    ..
                } if session == grant.session && side == grant.side => {
                    return open_relay(profile, grant, ticket).await
                }
                Reply::Error { reason } => return Err(reason.into()),
                _ => bail!("Personal relay was not authorized"),
            };
        }
    })
    .await?
}

async fn open_relay(profile: &Profile, grant: &Grant, ticket: Secret) -> ResultType<Stream> {
    let socket = network::open_relay(
        &profile.host,
        profile.relay_port,
        grant.session,
        grant.side,
        ticket,
    )
    .await?;
    let addr = socket.local_addr()?;
    Ok(Stream::Tcp(tcp::FramedStream::from(socket, addr)))
}

async fn supervise(
    mut wire: network::Control,
    session: SessionId,
    mut discarded: oneshot::Receiver<()>,
) -> ResultType<()> {
    let (mut reader, mut writer) = split(&mut wire);
    let res = tokio::select! {
        _ = &mut discarded => Ok(()),
        result = async {
            loop {
                match time::timeout(Duration::from_secs(LEASE_SECS), protocol::read::<Reply>(&mut reader)).await?? {
                    Reply::Pong => {}
                    Reply::Signal { session: id, ice: Ice::Candidate(_) } if id == session => {}
                    Reply::Closed { session: id } if id == session => bail!("Session was closed by the personal server"),
                    _ => bail!("Unexpected personal control message"),
                }
            }
        } => result,
        result = async {
            let mut interval = time::interval_at(Instant::now() + Duration::from_secs(HEARTBEAT_SECS),
                Duration::from_secs(HEARTBEAT_SECS));
            loop {
                interval.tick().await;
                time::timeout(network::CONNECT_TIMEOUT, protocol::write(&mut writer, &Request::Ping)).await??;
            }
        } => result,
    };
    if res.is_ok() {
        send(&mut wire, &Request::Close { session }).await?;
    }
    res
}

pub async fn run_host(server: crate::server::ServerPtr) {
    let mut delay = Duration::from_secs(1);
    loop {
        let result = match profile::current() {
            Ok(Some(profile)) if config_host_enabled() => host_loop(profile, server.clone()).await,
            Ok(_) => {
                time::sleep(Duration::from_secs(2)).await;
                continue;
            }
            Err(err) => Err(err),
        };
        if let Err(err) = result {
            hbb_common::throttled_log!(
                Duration::from_secs(30),
                warn,
                "Personal host control connection ended: {err:#}"
            );
        }
        time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(10));
    }
}

fn config_host_enabled() -> bool {
    !hbb_common::config::is_outgoing_only()
        && Config::get_option("stop-service") != "Y"
        && !crate::platform::installing_service()
}

async fn host_loop(profile: Profile, server: crate::server::ServerPtr) -> ResultType<()> {
    let (wire, _) = profile.auth(true).await?;
    Profile::configure_ice(&wire)?;
    let (mut reader, mut writer) = split(wire);
    let (sender, mut commands) = mpsc::channel(32);
    let mut sessions = HashMap::<SessionId, mpsc::Sender<Reply>>::new();
    let mut workers = tokio::task::JoinSet::<SessionId>::new();
    tokio::select! {
        result = async {
            let mut interval = time::interval(Duration::from_secs(HEARTBEAT_SECS));
            loop {
                let request = tokio::select! {
                    _ = interval.tick() => {
                        if !config_host_enabled() || profile::current()?.as_ref() != Some(&profile) {
                            bail!("Personal host configuration changed");
                        }
                        Request::Ping
                    }
                    request = commands.recv() => request.context("personal host command queue closed")?
                };
                time::timeout(network::CONNECT_TIMEOUT, protocol::write(&mut writer, &request)).await??;
            }
        } => result,
        result = async {
            loop {
                let message = {
                    let read = time::timeout(Duration::from_secs(LEASE_SECS), protocol::read::<Reply>(&mut reader));
                    tokio::pin!(read);
                    loop {
                        tokio::select! {
                            message = &mut read => break message??,
                            completed = workers.join_next(), if !workers.is_empty() => {
                                if let Some(result) = completed {
                                    sessions.remove(&result?);
                                }
                            }
                        }
                    }
                };
                match message {
                    Reply::Pong => {}
                    reply @ Reply::Session { .. } => {
                        let grant = Grant::read(reply)?;
                        if grant.side != RelaySide::Host || sessions.len() >= 12 {
                            sender.send(Request::from(&grant)).await?;
                            continue;
                        }
                        let (events, receiver) = mpsc::channel(8);
                        sessions.insert(grant.session, events);
                        let context = (profile.clone(), server.clone(), sender.clone());
                        workers.spawn(async move {
                            let (profile, server, requests) = context;
                            let id = grant.session;
                            if let Err(err) = host_session(profile, server, &grant, requests.clone(), receiver).await {
                                log::info!("Personal session ended: {err:#}");
                            }
                            if let Err(err) = requests.send(Request::from(&grant)).await {
                                log::debug!("Personal host control connection is closing: {err}");
                            }
                            id
                        });
                    }
                    Reply::Closed { session } => { sessions.remove(&session); }
                    Reply::Direct { session } | Reply::Signal { session, .. } | Reply::Relay { session, .. } => {
                        if let Some(events) = sessions.get(&session) {
                            if events.try_send(message).is_err() {
                                sessions.remove(&session);
                                sender.send(Request::Close { session }).await?;
                            }
                        }
                    }
                    Reply::SendWake { request, mac } => {
                        let sent = match wake(mac).await {
                            Ok(()) => true,
                            Err(err) => { log::warn!("Personal LAN wake failed: {err:#}"); false }
                        };
                        sender.send(Request::WakeResult { request, sent }).await?;
                    }
                    Reply::Error { reason } => log::debug!("Personal host request returned: {reason}"),
                    _ => bail!("Unexpected personal host message"),
                }
            }
        } => result,
    }
}

async fn host_session(
    profile: Profile,
    server: crate::server::ServerPtr,
    grant: &Grant,
    sender: mpsc::Sender<Request>,
    mut events: mpsc::Receiver<Reply>,
) -> ResultType<()> {
    let first = time::timeout(Duration::from_secs(24), events.recv())
        .await?
        .context("personal session canceled")?;
    let (next, direct) = if let Reply::Signal {
        ice: Ice::Offer(offer),
        ..
    } = first
    {
        responder_ice(&offer, grant, &sender, &mut events).await?
    } else {
        (first, None)
    };
    let mut grant = grant.clone();
    let (stream, _direct_pc) = match next {
        Reply::Direct { session } if session == grant.session => {
            let (stream, pc) =
                direct.context("Personal P2P session did not complete identity verification")?;
            (stream, Some(pc))
        }
        Reply::Relay {
            session,
            ticket,
            side: RelaySide::Host,
            bitrate_mbps,
        } if session == grant.session => {
            drop(direct);
            let mut stream = open_relay(&profile, &grant, ticket).await?;
            identity::verify(&mut stream, &grant, RelaySide::Host).await?;
            grant.relay_bitrate_kbps = Some(bitrate_mbps.min(500) * 800);
            (stream, None)
        }
        _ => bail!("Unexpected personal session transport"),
    };
    let addr = SocketAddr::new(grant.peer_ip, 0);
    let session = grant.session;
    let (keep, closed) = watch::channel(false);
    let mut task = tokio::spawn(crate::server::accept_personal_connection(
        server, stream, addr, grant, closed,
    ));
    tokio::select! {
        outcome = &mut task => outcome?,
        _ = next_host_transport(&mut events, session) => {
            keep.send_replace(true);
            task.await?
        }
    }
}

async fn responder_ice(
    offer: &str,
    grant: &Grant,
    sender: &mpsc::Sender<Request>,
    events: &mut mpsc::Receiver<Reply>,
) -> ResultType<(Reply, Option<(Stream, Pc)>)> {
    let mut pc = match Pc::new(offer).await {
        Ok(pc) => pc,
        Err(err) => {
            log::info!("Personal P2P answer failed: {err:#}");
            return Ok((next_host_transport(events, grant.session).await?, None));
        }
    };
    let connection = pc.get()?.clone();
    let answer = match time::timeout(DIRECT_BUDGET, personal_ice_endpoint(&connection, grant.trickle_ice)).await {
        Ok(Ok(answer)) => answer,
        result => {
            log::info!("Personal ICE answer gathering failed: {result:?}");
            return Ok((next_host_transport(events, grant.session).await?, None));
        }
    };
    sender
        .send(Request::Signal {
            session: grant.session,
            ice: Ice::Answer(answer),
        })
        .await?;
    let mut candidates = connection.take_local_ice_rx().context("Missing local ICE candidates")?;
    let mut pending = connection.clone();
    // The controller may still be awaiting our answer over signaling. Its relay selection
    // interrupts this wait as soon as it gives up.
    let check_budget = if grant.trickle_ice { DIRECT_BUDGET * 2 } else { DIRECT_BUDGET };
    let connected = pending.wait_connected(check_budget.as_millis() as u64);
    tokio::pin!(connected);
    let mut gathering = grant.trickle_ice;
    loop {
        tokio::select! {
            outcome = &mut connected => {
                let direct = match outcome {
                    Ok(()) => {
                        let mut stream = Stream::WebRTC(connection.clone());
                        identity::verify(&mut stream, grant, RelaySide::Host).await?;
                        Some((stream, pc))
                    }
                    Err(err) => {
                        log::info!("Personal P2P answer failed: {err:#}");
                        None
                    }
                };
                return Ok((next_host_transport(events, grant.session).await?, direct));
            }
            local = candidates.recv(), if gathering => match local {
                Some(candidate) => sender.send(candidate_signal(grant, candidate)).await?,
                None => gathering = false,
            },
            reply = events.recv() => match reply.context("personal session canceled")? {
                Reply::Signal { session, ice: Ice::Candidate(candidate) }
                    if session == grant.session => connection.add_remote_ice_candidate(&candidate).await?,
                transport => return Ok((transport, None)),
            },
        }
    }
}

async fn next_host_transport(
    events: &mut mpsc::Receiver<Reply>,
    current: SessionId,
) -> ResultType<Reply> {
    loop {
        match events.recv().await.context("personal session canceled")? {
            Reply::Signal { session, ice: Ice::Candidate(_) } if session == current => {}
            reply => return Ok(reply),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "flutter")]
    #[test]
    fn expired_ui_request_cannot_deliver_its_command() {
        let (worker, mut queue) = mpsc::channel(1);
        assert!(submit_ui_command(&worker, "request".into(), Duration::ZERO).is_err());
        let (start, command) = oneshot::channel();
        assert!(queue.try_recv().unwrap().send(start).is_err());
        assert!(command.blocking_recv().is_err());
    }

    #[tokio::test]
    async fn new_controller_connects_to_one_shot_host() -> ResultType<()> {
        let grant = Grant::read(serde_json::from_value(serde_json::json!({
            "op": "session", "session": ([1u8; 16]), "peer": "host",
            "peer_ip": "127.0.0.1", "peer_key": ([2u8; 32]),
            "kind": "desktop", "side": "controller",
        }))?)?;
        let (mut controller, mut host) = tokio::io::duplex(protocol::MAX_FRAME);
        let connect = async {
            let mut reader = protocol::Reader::default();
            let pc = initiator_ice(&mut controller, &mut reader, &grant).await?
                .context("Legacy direct connection fell back to relay")?;
            let lease = Pc(Some(pc));
            send(&mut controller, &Request::SelectDirect { session: grant.session }).await?;
            Ok::<_, hbb_common::anyhow::Error>(lease)
        };
        let accept = async {
            let Request::Signal { session, ice: Ice::Offer(offer) } = protocol::read(&mut host).await? else {
                bail!("Expected a one-shot offer");
            };
            let mut pc = Pc::new(&offer).await?;
            let answer = pc.get()?.get_local_endpoint().await?;
            protocol::write(&mut host, &Reply::Signal { session, ice: Ice::Answer(answer) }).await?;
            pc.get()?.wait_connected(DIRECT_BUDGET.as_millis() as u64).await?;
            // The legacy host accepts only the transport selection after its answer.
            assert!(matches!(protocol::read(&mut host).await?, Request::SelectDirect { session: id } if id == session));
            Ok(())
        };
        time::timeout(Duration::from_secs(25), async { tokio::try_join!(connect, accept) }).await??;
        Ok(())
    }

    #[tokio::test]
    async fn trickle_connects_when_candidates_precede_a_delayed_answer() -> ResultType<()> {
        let grant = Grant {
            session: [3; 16], peer: "host".into(), peer_ip: "127.0.0.1".parse()?,
            peer_key: [0; 32], kind: SessionKind::Desktop, relay_bitrate_kbps: None,
            side: RelaySide::Controller, trickle_ice: true,
        };
        let (mut controller, mut host) = tokio::io::duplex(protocol::MAX_FRAME);
        let connect = async {
            let mut reader = protocol::Reader::default();
            let mut pc = Pc(initiator_ice(&mut controller, &mut reader, &grant).await?);
            pc.get()?.send_raw(b"direct".to_vec()).await?;
            Ok::<_, hbb_common::anyhow::Error>(pc)
        };
        let accept = async {
            let Request::Signal { session, ice: Ice::Offer(offer) } = protocol::read(&mut host).await? else {
                bail!("Expected offer");
            };
            let start = Instant::now();
            let mut pc = Pc::new(&offer).await?;
            let answer = pc.get()?.local_endpoint().to_owned();
            let mut local = pc.get()?.take_local_ice_rx().context("Missing local candidates")?;
            let candidate = local.recv().await.context("Missing host candidate")?;
            // A signaled pair whose mapped UDP port no longer responds must not block a later pair.
            let quiet = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
            let mut stale: serde_json::Value = serde_json::from_str(&candidate)?;
            let mut fields: Vec<_> = stale["candidate"].as_str().context("Missing candidate")?
                .split_whitespace().map(str::to_owned).collect();
            fields[4] = "127.0.0.1".to_owned();
            fields[5] = quiet.local_addr()?.port().to_string();
            stale["candidate"] = fields.join(" ").into();
            protocol::write(&mut host, &Reply::Signal { session, ice: Ice::Candidate(stale.to_string()) }).await?;
            let Request::Signal { ice: Ice::Candidate(remote), .. } = protocol::read(&mut host).await? else {
                bail!("Controller did not trickle before receiving the answer");
            };
            time::sleep_until(start + DIRECT_BUDGET / 2).await;
            protocol::write(&mut host, &Reply::Signal { session, ice: Ice::Answer(answer) }).await?;
            time::sleep_until(start + DIRECT_BUDGET + Duration::from_millis(200)).await;
            pc.get()?.add_remote_ice_candidate(&remote).await?;
            protocol::write(&mut host, &Reply::Signal { session, ice: Ice::Candidate(candidate) }).await?;
            pc.get()?.wait_connected(DIRECT_BUDGET.as_millis() as u64).await?;
            let received = pc.get()?.next().await.context("Direct channel closed")??;
            assert_eq!(&received[..], b"direct");
            Ok(())
        };
        time::timeout(DIRECT_BUDGET * 3, async { tokio::try_join!(connect, accept) }).await??;
        Ok(())
    }

    #[tokio::test]
    async fn personal_host_advertises_lan_candidate_during_setup() -> ResultType<()> {
        let mut offerer = Pc::new("").await?;
        let grant = Grant {
            session: [1; 16],
            peer: "controller".into(),
            peer_ip: "127.0.0.1".parse()?,
            peer_key: [0; 32],
            kind: SessionKind::Desktop,
            relay_bitrate_kbps: None,
            side: RelaySide::Host,
            trickle_ice: true,
        };
        let profile = Profile {
            host: "127.0.0.1".into(),
            control_port: protocol::CONTROL_PORT,
            relay_port: protocol::RELAY_PORT,
            ca_der: Vec::new(),
            id: "host".into(),
            token: [0; 32],
        };
        let (requests, mut outbound) = mpsc::channel(8);
        let (controller, events) = mpsc::channel(8);
        controller
            .send(Reply::Signal {
                session: grant.session,
                ice: Ice::Offer(offerer.get()?.local_endpoint().to_owned()),
            })
            .await?;
        let host = host_session(profile, crate::server::new_for_test(), &grant, requests, events);
        let advertised = async {
            while let Some(Request::Signal { session, ice }) = outbound.recv().await {
                assert_eq!(session, grant.session);
                if let Ice::Candidate(candidate) = ice {
                    let candidate: serde_json::Value = serde_json::from_str(&candidate)?;
                    if candidate["candidate"]
                        .as_str()
                        .is_some_and(|addr| addr.contains(" typ host"))
                    {
                        return Ok(());
                    }
                }
            }
            bail!("No LAN candidate was advertised")
        };
        tokio::select! {
            result = time::timeout(DIRECT_BUDGET, advertised) => result?,
            result = host => bail!("Host negotiation ended before advertising a LAN candidate: {result:?}"),
        }
    }
}

async fn wake(mac: [u8; 6]) -> ResultType<()> {
    let socket = tokio::net::UdpSocket::bind("0.0.0.0:0").await?;
    socket.set_broadcast(true)?;
    let mut packet = [0xff; 102];
    for destination in packet[6..].chunks_exact_mut(6) {
        destination.copy_from_slice(&mac);
    }
    socket.send_to(&packet, "255.255.255.255:9").await?;
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Command {
    Status,
    InvitationFingerprint { ca_der: String },
    Enroll { input: profile::Enrollment },
    Forget,
    ForgetLocal,
    Request { request: Request },
}

pub async fn command(value: &str) -> ResultType<serde_json::Value> {
    let command = serde_json::from_str::<Command>(value)?;
    match command {
        Command::Status => {
            let current = match profile::current() {
                Ok(current) => current,
                Err(error) => {
                    hbb_common::throttled_log!(Duration::from_secs(60), warn,
                        "Cannot read personal pairing credentials: {error:#}");
                    return Ok(serde_json::json!({
                        "error": error.to_string(),
                        "unreadable_profile": true,
                    }));
                }
            };
            Ok(serde_json::json!({
                "paired": current.is_some(),
                "host": current.as_ref().map(|profile| profile.host.as_str()),
                "ca_public_der": current.as_ref().map(|profile| crate::encode64(&profile.ca_der)),
                "control_port": current.as_ref().map_or(protocol::CONTROL_PORT, |p| p.control_port),
                "relay_port": current.as_ref().map_or(protocol::RELAY_PORT, |p| p.relay_port),
            }))
        }
        Command::InvitationFingerprint { ca_der } => {
            use sha2::{Digest, Sha256};
            let certificate = crate::decode64(ca_der.trim())?;
            hbb_common::anyhow::ensure!(!certificate.is_empty(), "缺少服务器证书");
            Ok(serde_json::json!({ "fingerprint": hex::encode(Sha256::digest(certificate)) }))
        }
        Command::Enroll { input } => {
            profile::enroll(input).await?;
            Ok(serde_json::json!({ "paired": true }))
        }
        Command::Forget => {
            if let Some(reason) = profile::forget().await? {
                return Ok(serde_json::json!({ "paired": true, "unconfirmed": reason }));
            }
            Ok(serde_json::json!({ "paired": false }))
        }
        Command::ForgetLocal => {
            profile::forget_local().await?;
            Ok(serde_json::json!({ "paired": false }))
        }
        Command::Request { request } => {
            if !matches!(
                &request,
                Request::Devices
                    | Request::CreateCode { .. }
                    | Request::SetFixedCode { .. }
                    | Request::ClearFixedCode
                    | Request::Edit { .. }
                    | Request::Revoke { .. }
                    | Request::GetWake { .. }
                    | Request::SetWake { .. }
                    | Request::Wake { .. }
            ) {
                bail!("Invalid personal management request");
            }
            let profile =
                profile::current()?.context("Pair this device with your personal server first")?;
            let (mut wire, roles) = profile.auth(false).await?;
            let reply = network::call(&mut wire, request).await?;
            Ok(serde_json::json!({ "roles": roles, "reply": reply, "id": profile.id }))
        }
    }
}

#[cfg(feature = "flutter")]
type UiCommand = (String, std::sync::mpsc::SyncSender<String>);

#[cfg(feature = "flutter")]
type CommandSlot = std::sync::mpsc::SyncSender<oneshot::Sender<UiCommand>>;

#[cfg(feature = "flutter")]
static UI_COMMANDS: std::sync::Mutex<Option<mpsc::Sender<CommandSlot>>> =
    std::sync::Mutex::new(None);

#[cfg(feature = "flutter")]
pub fn ui_request(request: String) -> ResultType<String> {
    let tx = UI_COMMANDS.lock().unwrap().clone().context("Personal command worker is unavailable")?;
    submit_ui_command(&tx, request, Duration::from_secs(25))
}

#[cfg(feature = "flutter")]
fn submit_ui_command(
    tx: &mpsc::Sender<CommandSlot>,
    request: String,
    queue_timeout: Duration,
) -> ResultType<String> {
    let (ready, slot) = std::sync::mpsc::sync_channel(1);
    tx.try_send(ready).map_err(|_| anyhow!("Personal command worker is busy or unavailable"))?;
    // The caller owns the command until the worker is ready to execute it.
    let start = slot.recv_timeout(queue_timeout).context("管理命令未开始执行")?;
    let (reply, answer) = std::sync::mpsc::sync_channel(1);
    start.send((request, reply)).map_err(|_| anyhow!("管理命令未开始执行"))?;
    Ok(answer.recv().context("管理命令执行结果未知，请核对设备状态")?)
}

#[cfg(feature = "flutter")]
pub async fn run_commands() {
    let (requests, mut receiver) = mpsc::channel(2);
    UI_COMMANDS.lock().unwrap().replace(requests);
    while let Some(ready) = receiver.recv().await {
        let (start, command_rx) = oneshot::channel();
        if ready.send(start).is_err() {
            continue;
        }
        let Ok((request, response)) = command_rx.await else {
            continue;
        };
        let value = match command(&request).await {
            Ok(value) => value,
            Err(err) => serde_json::json!({ "error": err.to_string() }),
        };
        if response.send(value.to_string()).is_err() {
            log::debug!("Personal command response was discarded");
        }
    }
}

#[cfg(feature = "flutter")]
pub fn stop_commands() {
    UI_COMMANDS.lock().unwrap().take();
}
