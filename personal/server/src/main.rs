mod hub;
mod store;
mod stun;
#[cfg(test)]
mod tests;

use anyhow::{bail, ensure, Context, Result};
use hub::{ChannelId, Hub, Work};
use rustdesk_personal_protocol::{
    self as protocol, Access, Hello, Rejection, RelayHello, RelayReply, Reply, Request,
    Secret, CONTROL_PORT, LEASE_SECS, RELAY_PORT, VERSION,
};
use serde::Deserialize;
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    fs::File,
    io::{self, BufReader},
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::{mpsc, Mutex as AsyncMutex, Semaphore},
    time::{self, Instant},
};
use tokio_rustls::{rustls, TlsAcceptor};

const HANDSHAKE: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(8);
const BUFFER: usize = 8192;
type Shared = Arc<AsyncMutex<Hub>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    listen: Vec<IpAddr>,
    #[serde(default = "control_port")]
    control_port: u16,
    #[serde(default = "relay_port")]
    relay_port: u16,
    #[serde(default = "bitrate")]
    relay_mbps: u32,
    lan_broadcast: Option<SocketAddrV4>,
}

fn control_port() -> u16 {
    CONTROL_PORT
}
fn relay_port() -> u16 {
    RELAY_PORT
}
fn bitrate() -> u32 {
    8
}

fn main() {
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    if let Err(err) = run() {
        eprintln!("{err:#}");
        log::error!("{err:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let command = args
        .next()
        .context("usage: rustdesk-personal-server <init|recover|serve> <state-dir> [--replace <device-id> (recover only)]")?;
    if command == "--version" {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let dir = PathBuf::from(args.next().context("missing state directory")?);
    let replace_id = match args.next() {
        Some(flag) if command == "recover" && flag == "--replace" => {
            let id = args.next().context("--replace 需要设备 ID")?;
            Some(id.into_string().map_err(|_| anyhow::anyhow!("无效的设备 ID"))?)
        }
        Some(_) => bail!("unexpected extra argument"),
        None => None,
    };
    ensure!(args.next().is_none(), "unexpected extra argument");
    if command == "init" || command == "recover" {
        let mut store = store::Store::open(&dir, command == "init")?;
        if command == "init" {
            ensure!(
                store.data.devices.is_empty() && store.data.codes.is_empty(),
                "state is already initialized"
            );
        }
        let code = store.recovery_code(replace_id.as_deref())?;
        println!("{}", hex::encode(code));
        return Ok(());
    }
    if command != "serve" {
        bail!("unknown command");
    }
    let store = store::Store::open(&dir, false)?;
    let config: Config =
        serde_json::from_reader(BufReader::new(File::open(dir.join("server.json"))?))?;
    ensure!(
        !config.listen.is_empty() && config.listen.len() <= 4,
        "invalid listen address list"
    );
    ensure!(
        config.control_port > 1023
            && config.relay_port > 1023
            && config.control_port != config.relay_port,
        "control and relay must use distinct non-privileged ports"
    );
    ensure!(
        (1..=500).contains(&config.relay_mbps),
        "relay_mbps must be between 1 and 500"
    );
    let acceptor = tls(&dir)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(serve(config, store, acceptor))
}

fn tls(dir: &Path) -> Result<TlsAcceptor> {
    let mut cert = BufReader::new(File::open(dir.join("tls.crt")).context("open TLS certificate")?);
    let mut key = BufReader::new(File::open(dir.join("tls.key")).context("open TLS private key")?);
    let certs = rustls_pemfile::certs(&mut cert).collect::<io::Result<Vec<_>>>()?;
    let key = rustls_pemfile::private_key(&mut key)?.context("TLS private key is missing")?;
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_no_client_auth()
    .with_single_cert(certs, key)?;
    config.alpn_protocols = vec![b"rd-personal/1".to_vec()];
    // The personal client creates a new TLS config for every control connection.
    config.send_tls13_tickets = 0;
    config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    Ok(TlsAcceptor::from(Arc::new(config)))
}

async fn serve(config: Config, store: store::Store, acceptor: TlsAcceptor) -> Result<()> {
    let mut sockets = Vec::new();
    for ip in config.listen {
        let control = SocketAddr::new(ip, config.control_port);
        let relay = SocketAddr::new(ip, config.relay_port);
        sockets.push((
            tcp_listener(control)?,
            udp_socket(control)?,
            tcp_listener(relay)?,
        ));
        log::info!("listening for control and STUN on {control}, relay on {relay}");
    }
    let hub = Arc::new(AsyncMutex::new(Hub::new(
        store,
        config.lan_broadcast,
        config.relay_mbps,
    )));
    let budget = Arc::new(Budget::new(config.relay_mbps));
    let handshakes = Arc::new(Semaphore::new(20));
    let relay_handshakes = Arc::new(Semaphore::new(12));
    let mut tasks = tokio::task::JoinSet::new();
    for (control, stun, relay) in sockets {
        tasks.spawn(control_listener(
            control,
            hub.clone(),
            acceptor.clone(),
            handshakes.clone(),
        ));
        tasks.spawn(stun_listener(stun, hub.clone()));
        tasks.spawn(relay_listener(
            relay,
            hub.clone(),
            budget.clone(),
            relay_handshakes.clone(),
        ));
    }
    tasks.spawn(maintain(hub));
    tasks
        .join_next()
        .await
        .context("network listeners stopped")??
        .context("network listener stopped")?;
    bail!("network listener ended unexpectedly")
}

async fn maintain(hub: Shared) -> Result<()> {
    let changed = hub.lock().await.deadlines_changed.clone();
    loop {
        let deadline = hub.lock().await.next_deadline();
        if let Some(deadline) = deadline {
            if deadline > std::time::Instant::now() {
                tokio::select! {
                    _ = time::sleep_until(deadline.into()) => {}
                    _ = changed.notified() => continue,
                }
            }
            hub.lock().await.sweep();
        } else {
            changed.notified().await;
        }
    }
}

fn bound_socket(addr: SocketAddr, kind: Type, proto: Protocol) -> io::Result<Socket> {
    let socket = Socket::new(Domain::for_address(addr), kind, Some(proto))?;
    if addr.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    #[cfg(unix)]
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    Ok(socket)
}

fn tcp_listener(addr: SocketAddr) -> io::Result<TcpListener> {
    let socket = bound_socket(addr, Type::STREAM, Protocol::TCP)?;
    socket.listen(24)?;
    TcpListener::from_std(socket.into())
}

fn udp_socket(addr: SocketAddr) -> io::Result<stun::Socket> {
    stun::Socket::new(
        bound_socket(addr, Type::DGRAM, Protocol::UDP)?,
        addr.is_ipv6(),
    )
}

async fn control_listener(
    listener: TcpListener,
    hub: Shared,
    tls: TlsAcceptor,
    handshakes: Arc<Semaphore>,
) -> Result<()> {
    loop {
        let (socket, addr) = listener.accept().await?;
        let Ok(permit) = handshakes.clone().try_acquire_owned() else {
            continue;
        };
        let tls = tls.clone();
        let hub = hub.clone();
        tokio::spawn(async move {
            if let Err(err) = control(socket, addr, tls, hub, permit).await {
                log::debug!("closed control connection: {err:#}");
            }
        });
    }
}

async fn control(
    socket: TcpStream,
    addr: SocketAddr,
    tls: TlsAcceptor,
    hub: Shared,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> Result<()> {
    socket.set_nodelay(true)?;
    let (mut socket, hello) = time::timeout(HANDSHAKE, async {
        let mut socket = tls.accept(socket).await?;
        if socket.get_ref().1.alpn_protocol() != Some(b"rd-personal/1") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid TLS application protocol",
            ));
        }
        let hello: Hello = protocol::read(&mut socket).await?;
        Ok::<_, io::Error>((socket, hello))
    })
    .await??;
    if hello.version != VERSION {
        send(
            &mut socket,
            &Reply::Error {
                reason: Rejection::Version,
            },
        )
        .await?;
        return Ok(());
    }
    if matches!(
        &hello.request,
        Access::Enroll { .. } | Access::EnrollRecoverable { .. }
    ) {
        let outcome =
            tokio::task::spawn_blocking(move || hub.blocking_lock().enroll(hello.request)).await?;
        send(
            &mut socket,
            &outcome.unwrap_or_else(|reason| Reply::Error { reason }),
        )
        .await?;
        return Ok(());
    }
    if let Access::Unpair { id, token } = hello.request {
        let outcome =
            tokio::task::spawn_blocking(move || hub.blocking_lock().unpair(&id, &token)).await?;
        send(
            &mut socket,
            &outcome.unwrap_or_else(|reason| Reply::Error { reason }),
        )
        .await?;
        return Ok(());
    }
    let (inbox_tx, inbox) = mpsc::channel(24);
    let (close_tx, close_rx) = mpsc::channel(1);
    let auth = hub
        .lock()
        .await
        .authenticate(hello.request, inbox_tx.clone(), close_tx, addr.ip());
    let (channel, roles) = match auth {
        Ok(entry) => entry,
        Err(reason) => {
            send(&mut socket, &Reply::Error { reason }).await?;
            return Ok(());
        }
    };
    drop(permit);
    let outcome = async {
        send(&mut socket, &Reply::Authenticated { roles }).await?;
        let (read, write) = tokio::io::split(socket);
        tokio::select! {
            result = control_read(read, hub.clone(), channel, inbox_tx) => result,
            result = control_write(write, inbox, close_rx) => result,
        }
    }
    .await;
    hub.lock().await.disconnect(channel);
    outcome
}

async fn control_read(
    mut read: impl AsyncRead + Unpin,
    hub: Shared,
    channel: ChannelId,
    inbox: mpsc::Sender<Box<Reply>>,
) -> Result<()> {
    let mut tokens = 192usize;
    let mut window = Instant::now();
    loop {
        let request = time::timeout(
            Duration::from_secs(LEASE_SECS),
            protocol::read::<Request>(&mut read),
        )
        .await??;
        if window.elapsed() >= Duration::from_secs(1) {
            tokens = 192;
            window = Instant::now();
        }
        ensure!(tokens != 0, "control request rate exceeded");
        tokens -= 1;
        let result = match request {
            Request::CreateCode { .. }
            | Request::SetFixedCode { .. }
            | Request::ClearFixedCode
            | Request::Edit { .. }
            | Request::Revoke { .. }
            | Request::SetWake { .. } => {
                let hub = hub.clone();
                tokio::task::spawn_blocking(move || hub.blocking_lock().request(channel, request))
                    .await?
            }
            _ => hub.lock().await.request(channel, request),
        };
        let reply = match result {
            Ok(Work::Deferred) => continue,
            Ok(Work::Reply(reply)) => reply,
            Ok(Work::WakeLan(mac, addr)) => match wake_lan(mac, addr).await {
                Ok(()) => Reply::WakeSent,
                Err(err) => {
                    log::warn!("LAN wake request failed: {err}");
                    Reply::Error {
                        reason: Rejection::WakeUnavailable,
                    }
                }
            },
            Err(reason) => Reply::Error { reason },
        };
        inbox.send(Box::new(reply)).await.context("control writer exited")?;
    }
}

async fn control_write(
    mut write: impl AsyncWrite + Unpin,
    mut inbox: mpsc::Receiver<Box<Reply>>,
    mut closing: mpsc::Receiver<Box<Reply>>,
) -> Result<()> {
    loop {
        let reply = tokio::select! {
            biased;
            final_reply = closing.recv() => {
                if let Some(reply) = final_reply {
                    send(&mut write, &reply).await?;
                }
                return Ok(());
            }
            next = inbox.recv() => next,
        };
        let Some(reply) = reply else { return Ok(()) };
        send(&mut write, &reply).await?;
    }
}

async fn send<T: serde::Serialize>(
    socket: &mut (impl AsyncWrite + Unpin),
    reply: &T,
) -> Result<()> {
    time::timeout(WRITE_TIMEOUT, protocol::write(socket, reply)).await??;
    Ok(())
}

async fn wake_lan(mac: [u8; 6], broadcast: SocketAddrV4) -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    socket.set_broadcast(true)?;
    let mut packet = [0xff; 102];
    for target in packet[6..].chunks_exact_mut(6) {
        target.copy_from_slice(&mac);
    }
    socket.send_to(&packet, broadcast).await?;
    Ok(())
}

async fn stun_listener(mut socket: stun::Socket, hub: Shared) -> Result<()> {
    let mut packet = [0; 513];
    let mut response = [0; 44];
    loop {
        let (len, route) = socket.recv(&mut packet).await?;
        let addr = route.peer();
        if let Some(len) = stun::binding_response(&packet[..len], addr, &mut response) {
            if hub.lock().await.allow_stun(addr.ip()) {
                if let Err(err) = socket.respond(&response[..len], route).await {
                    log::trace!("STUN response failed: {err}");
                }
            }
        }
    }
}

async fn relay_listener(
    listener: TcpListener,
    hub: Shared,
    budget: Arc<Budget>,
    handshakes: Arc<Semaphore>,
) -> Result<()> {
    loop {
        let (socket, _) = listener.accept().await?;
        let Ok(permit) = handshakes.clone().try_acquire_owned() else {
            continue;
        };
        let hub = hub.clone();
        let budget = budget.clone();
        tokio::spawn(async move {
            if let Err(err) = relay(socket, hub, budget, permit).await {
                log::debug!("closed relay connection: {err:#}");
            }
        });
    }
}

async fn relay(
    mut socket: TcpStream,
    hub: Shared,
    budget: Arc<Budget>,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> Result<()> {
    socket.set_nodelay(true)?;
    let (hello, nonce, proof) = time::timeout(HANDSHAKE, async {
        let hello: RelayHello = protocol::read(&mut socket).await?;
        let nonce = store::random()?;
        protocol::write(&mut socket, &RelayReply::Challenge { nonce }).await?;
        let proof: Secret = protocol::read(&mut socket).await?;
        Ok::<_, anyhow::Error>((hello, nonce, proof))
    })
    .await??;
    let id = hello.session;
    let pair = hub
        .lock()
        .await
        .open_relay(hello, nonce, proof, socket)?;
    drop(permit);
    let Some((mut a, mut b, mut canceled)) = pair else {
        return Ok(());
    };
    let outcome = tokio::select! {
        _ = canceled.wait_for(|closed| *closed) => Ok(()),
        result = async {
            send(&mut a, &RelayReply::Ready).await?;
            send(&mut b, &RelayReply::Ready).await?;
            let (read_a, write_a) = a.split();
            let (read_b, write_b) = b.split();
            tokio::try_join!(
                copy(read_a, write_b, &budget),
                copy(read_b, write_a, &budget),
            )?;
            Ok::<_, anyhow::Error>(())
        } => result,
    };
    hub.lock().await.close_session(id);
    outcome
}

struct Budget {
    ready: Mutex<Instant>,
    bytes_per_sec: u64,
    burst: Duration,
}

impl Budget {
    fn new(mbps: u32) -> Self {
        let bytes_per_sec = u64::from(mbps) * 125_000;
        // Always allow one read. At high rates, keep up to two timer ticks of
        // credit so a late wake doesn't throttle every subsequent 8 KiB.
        let burst = Duration::from_nanos((BUFFER as u64 * 1_000_000_000).div_ceil(bytes_per_sec))
            .max(Duration::from_millis(2));
        Self {
            ready: Mutex::new(Instant::now()),
            bytes_per_sec,
            burst,
        }
    }

    async fn reserve(&self, bytes: usize) {
        let deadline = {
            let mut ready = self.ready.lock().unwrap();
            let now = Instant::now();
            *ready = (*ready).max(now)
                + Duration::from_nanos((bytes as u64 * 1_000_000_000).div_ceil(self.bytes_per_sec));
            if *ready - now <= self.burst {
                return;
            }
            *ready - self.burst
        };
        time::sleep_until(deadline).await;
    }
}

async fn copy(
    mut read: impl AsyncRead + Unpin,
    mut write: impl AsyncWrite + Unpin,
    budget: &Budget,
) -> io::Result<()> {
    let mut data = vec![0; 512];
    loop {
        let len = read.read(&mut data).await?;
        if len == 0 {
            return write.shutdown().await;
        }
        budget.reserve(len).await;
        write.write_all(&data[..len]).await?;
        if len == data.len() && len < BUFFER {
            data.resize(BUFFER, 0);
        }
    }
}

struct Logger;
static LOGGER: Logger = Logger;

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        #[cfg(unix)]
        {
            let priority = match record.level() {
                log::Level::Error => libc::LOG_ERR,
                log::Level::Warn => libc::LOG_WARNING,
                _ => libc::LOG_INFO,
            };
            let message = format!("rustdesk-personal-server: {}", record.args()).replace('\0', "");
            if let Ok(message) = std::ffi::CString::new(message) {
                // Use a fixed format string because the message can contain '%'.
                unsafe { libc::syslog(priority, b"%s\0".as_ptr().cast(), message.as_ptr()) };
            }
        }
        #[cfg(not(unix))]
        eprintln!("{} {}", record.level(), record.args());
    }

    fn flush(&self) {}
}
