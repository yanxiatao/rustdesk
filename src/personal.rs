#[cfg(windows)]
pub(crate) mod audio;
mod identity;
mod profile;

use hbb_common::{
    anyhow::{anyhow, Context},
    bail,
    config::Config,
    log, tcp,
    tokio::{
        self,
        io::split,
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
const GATHER_BUDGET: Duration = Duration::from_secs(3);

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
            },
        )
        .await?;
        let Reply::Authenticated { roles } = reply else {
            bail!("Unexpected personal authentication reply")
        };
        Ok((wire, roles))
    }

    fn configure_ice(&self) {
        let address = if self.host.parse::<std::net::Ipv6Addr>().is_ok() {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let value = format!("stun:{address}:{}", self.control_port);
        if Config::get_option("ice-servers") != value {
            Config::set_option("ice-servers".to_owned(), value);
        }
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
) -> ResultType<(Stream, bool, Vec<u8>, Lease)> {
    let profile =
        profile::current()?.context("Pair this device with your personal server first")?;
    let (mut wire, _) = profile.auth(false).await?;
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

    let mut pcs = None;
    let mut direct_endpoint = None;
    let mut reader = protocol::Reader::default();
    if !force_relay {
        profile.configure_ice();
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
        wait_direct(&mut wire, &grant).await?;
        direct_endpoint = Some(pc.take()?);
        stream
    } else {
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
    wire: &mut network::Control,
    reader: &mut protocol::Reader,
    grant: &Grant,
) -> ResultType<Option<WebRTCStream>> {
    let deadline = Instant::now() + DIRECT_BUDGET;
    let mut pc = match time::timeout_at(deadline, Pc::new("")).await {
        Ok(result) => result?,
        Err(err) => {
            log::debug!("P2P setup timed out: {err}");
            return Ok(None);
        }
    };
    let offer = match time::timeout(GATHER_BUDGET, pc.get()?.get_local_endpoint()).await {
        Ok(Ok(offer)) => offer,
        Ok(Err(err)) => return Err(err),
        Err(err) => {
            log::debug!("P2P candidate gathering timed out: {err}");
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
    let reply = match time::timeout_at(deadline, reader.read::<Reply>(wire)).await {
        Ok(reply) => reply?,
        Err(err) => {
            log::debug!("P2P answer timed out: {err}");
            return Ok(None);
        }
    };
    let answer = match reply {
        Reply::Signal {
            session,
            ice: Ice::Answer(answer),
        } if session == grant.session => answer,
        Reply::Error { reason } => return Err(reason.into()),
        Reply::Closed { .. } => bail!("Personal session was revoked"),
        _ => bail!("Unexpected P2P answer"),
    };
    pc.get()?.set_remote_endpoint(&answer).await?;
    let ms = deadline
        .saturating_duration_since(Instant::now())
        .as_millis()
        .max(1) as u64;
    if let Err(err) = pc.get()?.wait_connected(ms).await {
        log::info!("ICE could not connect, requesting relay: {err:#}");
        return Ok(None);
    }
    Ok(Some(pc.take()?))
}

async fn send(wire: &mut network::Control, request: &Request) -> ResultType<()> {
    time::timeout(network::CONNECT_TIMEOUT, protocol::write(wire, request)).await??;
    Ok(())
}

async fn wait_direct(wire: &mut network::Control, grant: &Grant) -> ResultType<()> {
    match time::timeout(network::CONNECT_TIMEOUT, protocol::read::<Reply>(wire)).await?? {
        Reply::Direct { session } if session == grant.session => Ok(()),
        Reply::Error { reason } => Err(reason.into()),
        _ => Err(anyhow!("Personal direct session was not authorized")),
    }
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
    profile.configure_ice();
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
                    reply @ (Reply::Direct { session } | Reply::Signal { session, .. } | Reply::Relay { session, .. }) => {
                        if let Some(events) = sessions.get(&session) {
                            if events.try_send(reply).is_err() {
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
    let mut direct = None;
    let next = if let Reply::Signal {
        ice: Ice::Offer(offer),
        ..
    } = first
    {
        let attempt = responder_ice(&offer, grant, &sender);
        tokio::pin!(attempt);
        let mut proof_started = false;
        let mut limit = Box::pin(time::sleep(DIRECT_BUDGET));
        loop {
            tokio::select! {
                result = &mut attempt, if !proof_started => {
                    proof_started = true;
                    if let Ok(pc) = result {
                        let mut stream = Stream::WebRTC(pc.clone());
                        let pc_lease = Pc(Some(pc));
                        identity::verify(&mut stream, grant, RelaySide::Host).await?;
                        direct = Some((stream, pc_lease));
                    } else if let Err(err) = result {
                        log::info!("Personal P2P answer failed: {err:#}");
                    }
                }
                _ = &mut limit, if !proof_started => { proof_started = true; }
                next = events.recv() => break next.context("personal session canceled")?,
            }
        }
    } else {
        first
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
    let (keep, closed) = watch::channel(false);
    let mut task = tokio::spawn(crate::server::accept_personal_connection(
        server, stream, addr, grant, closed,
    ));
    tokio::select! {
        outcome = &mut task => outcome?,
        _ = events.recv() => {
            keep.send_replace(true);
            task.await?
        }
    }
}

async fn responder_ice(
    offer: &str,
    grant: &Grant,
    sender: &mpsc::Sender<Request>,
) -> ResultType<WebRTCStream> {
    let mut pc = Pc::new(offer).await?;
    let answer = time::timeout(GATHER_BUDGET, pc.get()?.get_local_endpoint()).await??;
    sender
        .send(Request::Signal {
            session: grant.session,
            ice: Ice::Answer(answer),
        })
        .await?;
    pc.get()?
        .wait_connected(DIRECT_BUDGET.as_millis() as u64)
        .await?;
    pc.take()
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
    Enroll { input: profile::Enrollment },
    Forget,
    Request { request: Request },
}

pub async fn command(value: &str) -> ResultType<serde_json::Value> {
    let command = serde_json::from_str::<Command>(value)?;
    match command {
        Command::Status => {
            let current = profile::current()?;
            Ok(serde_json::json!({
                "paired": current.is_some(),
                "host": current.as_ref().map(|profile| profile.host.as_str()),
            }))
        }
        Command::Enroll { input } => {
            profile::enroll(input).await?;
            Ok(serde_json::json!({ "paired": true }))
        }
        Command::Forget => {
            profile::forget().await?;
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
static UI_COMMANDS: std::sync::Mutex<Option<mpsc::Sender<UiCommand>>> =
    std::sync::Mutex::new(None);

#[cfg(feature = "flutter")]
pub fn ui_request(request: String) -> ResultType<String> {
    let tx = UI_COMMANDS.lock().unwrap().clone().context("Personal command worker is unavailable")?;
    let (reply, answer) = std::sync::mpsc::sync_channel(1);
    tx.try_send((request, reply)).map_err(|_| anyhow!("Personal command worker is busy"))?;
    Ok(answer.recv_timeout(Duration::from_secs(25))?)
}

#[cfg(feature = "flutter")]
pub async fn run_commands() {
    let (requests, mut receiver) = mpsc::channel(2);
    UI_COMMANDS.lock().unwrap().replace(requests);
    while let Some((request, response)) = receiver.recv().await {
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
