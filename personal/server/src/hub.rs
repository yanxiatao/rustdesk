use crate::store::{self, Data, Record, Store, WakeTarget, CODE_TTL, MAX_DEVICES};
use ring::hmac;
use rustdesk_personal_protocol::{
    relay_proof_input, valid_fixed_code, Access, Device, EnrollmentCode, Ice, Rejection,
    RelayHello, RelaySide, Reply, Request, Roles, Secret, SessionId, SessionKind, LEASE_SECS,
    MAX_SIGNAL,
};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddrV4},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::TcpStream,
    sync::{mpsc, watch, Notify},
};

type Result<T> = std::result::Result<T, Rejection>;
pub type ChannelId = u64;
const MAX_CHANNELS: usize = MAX_DEVICES * 3;
const MAX_SESSIONS: usize = 24;
const MAX_RELAY_STREAMS: usize = 4;
const RELAY_WINDOW: Duration = Duration::from_secs(20);
const SETUP_WINDOW: Duration = Duration::from_secs(30);
const STUN_PER_ENDPOINT: u16 = 24;
const WAKE_WINDOW: Duration = Duration::from_secs(5);
const FIXED_PAIRING_WINDOW: Duration = Duration::from_secs(60);
const MAX_FIXED_ATTEMPTS: u8 = 6;

struct Channel {
    device: String,
    address: IpAddr,
    trickle_ice: bool,
    inbox: mpsc::Sender<Box<Reply>>,
    closing: mpsc::Sender<Box<Reply>>,
    expires: Instant,
}

struct Session {
    endpoints: [ChannelId; 2],
    peers: [String; 2],
    until: Instant,
    cancel: watch::Sender<bool>,
    relay: Option<Relay>,
    offered: bool,
    answered: bool,
    direct: bool,
}

struct Relay {
    tickets: [Option<Secret>; 2],
    expires: Instant,
    held: Option<(RelaySide, TcpStream)>,
    active: bool,
}

impl Session {
    fn deadline(&self) -> Option<Instant> {
        match &self.relay {
            Some(relay) => (!relay.active).then_some(relay.expires),
            None => (!self.direct).then_some(self.until),
        }
    }
}

struct PendingWake {
    caller: ChannelId,
    sender: ChannelId,
    until: Instant,
}

pub enum Work {
    Reply(Reply),
    WakeLan([u8; 6], SocketAddrV4),
    Deferred,
}

pub struct Hub {
    pub deadlines_changed: Arc<Notify>,
    store: Store,
    channels: HashMap<ChannelId, Channel>,
    listeners: HashMap<String, ChannelId>,
    last_seen: HashMap<String, u64>,
    sessions: HashMap<SessionId, Session>,
    stun: HashMap<IpAddr, (Instant, u16)>,
    pending_wakes: HashMap<SessionId, PendingWake>,
    lan_broadcast: Option<SocketAddrV4>,
    bitrate_mbps: u32,
    next_channel: ChannelId,
    fixed_pairing_window: (Instant, u8),
}

impl Hub {
    pub fn new(store: Store, lan_broadcast: Option<SocketAddrV4>, bitrate_mbps: u32) -> Self {
        Self {
            deadlines_changed: Arc::default(),
            store,
            lan_broadcast,
            bitrate_mbps,
            channels: HashMap::new(),
            listeners: HashMap::new(),
            last_seen: HashMap::new(),
            sessions: HashMap::new(),
            stun: HashMap::new(),
            pending_wakes: HashMap::new(),
            next_channel: 0,
            fixed_pairing_window: (Instant::now(), 0),
        }
    }

    pub fn enroll(&mut self, request: Access) -> Result<Reply> {
        let (code, id, public_key, alias, platform, retry_key) = match request {
            Access::Enroll {
                code, id, public_key, alias, platform,
            } => (code, id, public_key, alias, platform, None),
            Access::EnrollRecoverable {
                code, id, public_key, alias, platform, retry_key,
            } if retry_key != [0; 32] => {
                (code, id, public_key, alias, platform, Some(retry_key))
            }
            _ => return Err(Rejection::Invalid),
        };
        if !store::valid_id(&id)
            || public_key == [0; 32]
            || !store::valid_text(&alias, 96)
            || !matches!(platform.as_str(), "Windows" | "Android")
        {
            return Err(Rejection::Invalid);
        }
        if let (Some(retry_key), Some(device)) = (&retry_key, self.store.data.devices.get(&id)) {
            if let Some(salt) = device
                .enrollment_salt
                .as_ref()
                .filter(|_| device.public_key == public_key)
            {
                let token = store::enrollment_token(retry_key, salt);
                if store::verify(&token, &device.token_verifier) {
                    return Ok(Reply::Enrolled {
                        token,
                        roles: device.roles,
                    });
                }
            }
        }
        if let EnrollmentCode::Fixed(code) = &code {
            if !valid_fixed_code(code) {
                return Err(Rejection::InvalidFixedCode);
            }
            let (since, attempts) = &mut self.fixed_pairing_window;
            if since.elapsed() >= FIXED_PAIRING_WINDOW {
                *since = Instant::now();
                *attempts = 0;
            }
            if *attempts >= MAX_FIXED_ATTEMPTS {
                return Err(Rejection::FixedPairingRate);
            }
            *attempts += 1;
        }
        let mut next = self.store.data.clone();
        let now = store::unix_time();
        next.codes.retain(|entry| entry.expires > now);
        let mut replaced = None;
        let roles = match code {
            EnrollmentCode::Generated(code) => {
                let entry = next
                    .codes
                    .iter()
                    .position(|entry| store::verify(&code, &entry.verifier))
                    .ok_or(Rejection::Unauthorized)?;
                let invitation = next.codes.remove(entry);
                if let Some(verifier) = invitation.replace_verifier {
                    // Bind recovery to the original credential even if a device ID is reused.
                    let id = next.devices
                        .iter()
                        .find(|(_, device)| device.token_verifier == verifier)
                        .map(|(id, _)| id.clone())
                        .ok_or(Rejection::Conflict)?;
                    next.devices.remove(&id);
                    replaced = Some(id);
                }
                invitation.roles
            }
            EnrollmentCode::Fixed(code) => self
                .store
                .fixed_code_roles(&code)
                .ok_or(Rejection::Unauthorized)?,
        };
        if next.devices.contains_key(&id)
            || next
                .devices
                .values()
                .any(|device| device.public_key == public_key)
        {
            return Err(Rejection::Conflict);
        }
        if next.devices.len() >= MAX_DEVICES {
            return Err(Rejection::Busy);
        }
        let fresh = store::random().map_err(internal)?;
        let (token, enrollment_salt) = match retry_key {
            Some(key) => (store::enrollment_token(&key, &fresh), Some(fresh)),
            None => (fresh, None),
        };
        next.devices.insert(
            id.clone(),
            Record {
                public_key,
                token_verifier: store::verifier(&token),
                enrollment_salt,
                alias,
                platform,
                roles,
                tags: Vec::new(),
                note: String::new(),
                wake: None,
            },
        );
        if let Some(old_id) = replaced {
            self.update_devices(&old_id, next, true)?;
            self.last_seen.remove(&old_id);
        } else {
            self.persist(next)?;
        }
        log::info!("paired device {id}");
        Ok(Reply::Enrolled { token, roles })
    }

    pub fn unpair(&mut self, id: &str, token: &Secret) -> Result<Reply> {
        let device = self
            .store
            .data
            .devices
            .get(id)
            .ok_or(Rejection::Unauthorized)?;
        if !store::verify(token, &device.token_verifier) {
            return Err(Rejection::Unauthorized);
        }
        self.revoke(id)?;
        Ok(Reply::Saved)
    }

    pub fn authenticate(
        &mut self,
        request: Access,
        inbox: mpsc::Sender<Box<Reply>>,
        closing: mpsc::Sender<Box<Reply>>,
        address: IpAddr,
    ) -> Result<(ChannelId, Roles)> {
        let Access::Authenticate { id, token, listen, trickle_ice } = request else {
            return Err(Rejection::Invalid);
        };
        let device = self
            .store
            .data
            .devices
            .get(&id)
            .ok_or(Rejection::Unauthorized)?;
        if !store::verify(&token, &device.token_verifier) || listen && !device.roles.host {
            return Err(Rejection::Unauthorized);
        }
        let roles = device.roles;
        if self.channels.len() >= MAX_CHANNELS
            || self
                .channels
                .values()
                .filter(|channel| channel.device == id)
                .count()
                >= 12
        {
            return Err(Rejection::Busy);
        }
        if listen && self.listeners.contains_key(&id) {
            return Err(Rejection::Conflict);
        }
        self.next_channel += 1;
        let channel_id = self.next_channel;
        if listen {
            self.listeners.insert(id.clone(), channel_id);
            self.last_seen.insert(id.clone(), store::unix_time());
        }
        self.channels.insert(
            channel_id,
            Channel {
                device: id,
                address,
                trickle_ice,
                inbox,
                closing,
                expires: Instant::now() + Duration::from_secs(LEASE_SECS),
            },
        );
        self.deadlines_changed.notify_one();
        Ok((channel_id, roles))
    }

    fn send(&self, channel: ChannelId, message: Reply) -> Result<()> {
        self.channels
            .get(&channel)
            .ok_or(Rejection::Offline)?
            .inbox
            .try_send(Box::new(message))
            .map_err(|_| Rejection::Busy)
    }

    pub fn disconnect(&mut self, id: ChannelId) {
        let Some(channel) = self.channels.remove(&id) else {
            return;
        };
        if self.listeners.get(&channel.device) == Some(&id) {
            self.listeners.remove(&channel.device);
            self.last_seen.insert(channel.device, store::unix_time());
        }
        let sessions: Vec<_> = self
            .sessions
            .iter()
            .filter_map(|(key, session)| session.endpoints.contains(&id).then_some(*key))
            .collect();
        for session in sessions {
            self.close_session(session);
        }
    }

    pub fn close_session(&mut self, id: SessionId) {
        if let Some(session) = self.sessions.remove(&id) {
            session.cancel.send_replace(true);
            for endpoint in session.endpoints {
                if let Err(err) = self.send(endpoint, Reply::Closed { session: id }) {
                    if err == Rejection::Busy {
                        self.disconnect(endpoint);
                    }
                }
            }
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.channels
            .values()
            .map(|channel| channel.expires)
            .chain(self.sessions.values().filter_map(Session::deadline))
            .chain(self.stun.values().map(|(until, _)| *until))
            .chain(self.pending_wakes.values().map(|wake| wake.until))
            .min()
    }

    pub fn sweep(&mut self) {
        let now = Instant::now();
        let expired: Vec<_> = self
            .channels
            .iter()
            .filter_map(|(id, channel)| (channel.expires <= now).then_some(*id))
            .collect();
        for channel in expired {
            self.disconnect(channel);
        }
        let expired: Vec<_> = self
            .sessions
            .iter()
            .filter_map(|(id, session)| {
                session
                    .deadline()
                    .is_some_and(|end| end <= now)
                    .then_some(*id)
            })
            .collect();
        for session in expired {
            self.close_session(session);
        }
        self.stun.retain(|_, (until, _)| *until > now);
        let expired: Vec<_> = self
            .pending_wakes
            .iter()
            .filter_map(|(id, request)| (request.until <= now).then_some((*id, request.caller)))
            .collect();
        for (id, caller) in expired {
            self.pending_wakes.remove(&id);
            if let Err(err) = self.send(
                caller,
                Reply::Error {
                    reason: Rejection::WakeUnavailable,
                },
            ) {
                log::debug!("wake requester disappeared: {err}");
            }
        }
    }

    pub fn allow_stun(&mut self, addr: IpAddr) -> bool {
        if let Some((expiry, remaining)) = self.stun.get_mut(&addr) {
            if *expiry > Instant::now() && *remaining > 0 {
                *remaining -= 1;
                return true;
            }
        }
        false
    }

    pub fn request(&mut self, channel: ChannelId, request: Request) -> Result<Work> {
        let endpoint = self
            .channels
            .get_mut(&channel)
            .ok_or(Rejection::Unauthorized)?;
        let roles = self
            .store
            .data
            .devices
            .get(&endpoint.device)
            .ok_or(Rejection::Unauthorized)?
            .roles;
        // A self-edit can remove the requester's channel before its reply reaches the writer.
        let self_update = match &request {
            Request::Edit { id, .. } | Request::Revoke { id } if id == &endpoint.device => {
                Some(endpoint.closing.clone())
            }
            _ => None,
        };
        let reply = match request {
            Request::Ping => {
                endpoint.expires = Instant::now() + Duration::from_secs(LEASE_SECS);
                Reply::Pong
            }
            Request::Devices => Reply::Devices {
                devices: {
                    let only = (!roles.admin && !roles.control).then(|| endpoint.device.clone());
                    self.devices(only.as_deref())
                },
            },
            Request::CreateCode { roles: grant } if roles.admin && valid_roles(grant) => {
                let code = self.store.create_code(grant).map_err(internal)?;
                Reply::PairCode {
                    code,
                    valid_seconds: CODE_TTL,
                }
            }
            Request::SetFixedCode { roles: grant, code } if roles.admin && valid_roles(grant) => {
                if !valid_fixed_code(&code) {
                    return Err(Rejection::InvalidFixedCode);
                }
                self.store.set_fixed_code(grant, &code).map_err(internal)?;
                self.fixed_pairing_window = (Instant::now(), 0);
                Reply::Saved
            }
            Request::ClearFixedCode if roles.admin => {
                self.store.clear_fixed_code().map_err(internal)?;
                Reply::Saved
            }
            Request::Edit {
                id,
                alias,
                tags,
                note,
                roles: updated,
            } if roles.admin => {
                self.edit(&id, alias, tags, note, updated)?;
                Reply::Saved
            }
            Request::Revoke { id } if roles.admin => {
                self.revoke(&id)?;
                Reply::Saved
            }
            Request::Connect { target, kind } if roles.control => {
                let actor = endpoint.device.clone();
                self.create_session(channel, actor, target, kind)?
            }
            Request::Signal { session, ice } => {
                self.signal(channel, session, ice)?;
                return Ok(Work::Deferred);
            }
            Request::UseRelay { session } => self.allocate_relay(channel, session)?,
            Request::SelectDirect { session } => self.select_direct(channel, session)?,
            Request::Close { session } => {
                self.side(channel, session)?;
                self.close_session(session);
                return Ok(Work::Deferred);
            }
            Request::GetWake { id } if roles.admin => {
                let device = self.store.data.devices.get(&id).ok_or(Rejection::Invalid)?;
                Reply::WakeConfiguration {
                    mac: device.wake.as_ref().map(|wake| wake.mac),
                    via: device.wake.as_ref().and_then(|wake| wake.via.clone()),
                    router_available: self.lan_broadcast.is_some(),
                }
            }
            Request::SetWake { id, mac, via } if roles.admin => {
                self.set_wake(&id, mac, via)?;
                Reply::Saved
            }
            Request::Wake { id } if roles.control => return self.wake(channel, &id),
            Request::WakeResult { request, sent } => {
                let pending = self.pending_wakes.get(&request).ok_or(Rejection::Invalid)?;
                if pending.sender != channel {
                    return Err(Rejection::Unauthorized);
                }
                let caller = pending.caller;
                self.pending_wakes.remove(&request);
                self.send(
                    caller,
                    if sent {
                        Reply::WakeSent
                    } else {
                        Reply::Error {
                            reason: Rejection::WakeUnavailable,
                        }
                    },
                )?;
                return Ok(Work::Deferred);
            }
            _ => return Err(Rejection::Unauthorized),
        };
        if let Some(closing) = self_update.filter(|_| !self.channels.contains_key(&channel)) {
            closing
                .try_send(Box::new(reply))
                .map_err(|_| Rejection::Offline)?;
            return Ok(Work::Deferred);
        }
        Ok(Work::Reply(reply))
    }

    fn devices(&self, only: Option<&str>) -> Vec<Device> {
        self.store
            .data
            .devices
            .iter()
            .filter(|(id, _)| only.map_or(true, |device| id.as_str() == device))
            .map(|(id, device)| Device {
                id: id.clone(),
                alias: device.alias.clone(),
                platform: device.platform.clone(),
                tags: device.tags.clone(),
                note: device.note.clone(),
                roles: device.roles,
                online: self.listeners.contains_key(id),
                last_seen: self.last_seen.get(id).copied(),
                wake_configured: device.wake.is_some(),
            })
            .collect()
    }

    fn create_session(
        &mut self,
        controller: ChannelId,
        actor: String,
        target: String,
        kind: SessionKind,
    ) -> Result<Reply> {
        if self.sessions.len() >= MAX_SESSIONS {
            return Err(Rejection::Busy);
        }
        if actor == target {
            return Err(Rejection::Invalid);
        }
        let host = *self.listeners.get(&target).ok_or(Rejection::Offline)?;
        let controller_key = self
            .store
            .data
            .devices
            .get(&actor)
            .ok_or(Rejection::Unauthorized)?
            .public_key;
        let host_device = self
            .store
            .data
            .devices
            .get(&target)
            .ok_or(Rejection::Unauthorized)?;
        if kind == SessionKind::ExtendedDisplay && host_device.platform != "Windows" {
            return Err(Rejection::Invalid);
        }
        let host_key = host_device.public_key;
        let controller_channel = self.channels.get(&controller).ok_or(Rejection::Offline)?;
        let host_channel = self.channels.get(&host).ok_or(Rejection::Offline)?;
        let controller_ip = controller_channel.address;
        let host_ip = host_channel.address;
        let trickle_ice = controller_channel.trickle_ice && host_channel.trickle_ice;
        let session = store::random().map_err(internal)?;
        self.send(
            host,
            Reply::Session {
                session,
                peer: actor.clone(),
                peer_ip: controller_ip,
                peer_key: controller_key,
                kind,
                side: RelaySide::Host,
                trickle_ice,
            },
        )?;
        let now = Instant::now();
        let until = now + SETUP_WINDOW;
        for address in [controller_ip, host_ip] {
            let grant = self.stun.entry(address).or_insert((until, 0));
            let remaining = if grant.0 > now { grant.1 } else { 0 };
            // Two peers can share one NAT address. Keep their combined allowance bounded.
            *grant = (
                until,
                (remaining + STUN_PER_ENDPOINT).min(2 * STUN_PER_ENDPOINT),
            );
        }
        self.sessions.insert(
            session,
            Session {
                endpoints: [controller, host],
                peers: [actor, target.clone()],
                until,
                cancel: watch::channel(false).0,
                relay: None,
                offered: false,
                answered: false,
                direct: false,
            },
        );
        self.deadlines_changed.notify_one();
        Ok(Reply::Session {
            session,
            peer: target,
            peer_ip: host_ip,
            peer_key: host_key,
            kind,
            side: RelaySide::Controller,
            trickle_ice,
        })
    }

    fn side(&self, channel: ChannelId, session: SessionId) -> Result<RelaySide> {
        let session = self.sessions.get(&session).ok_or(Rejection::Invalid)?;
        if session.endpoints[0] == channel {
            Ok(RelaySide::Controller)
        } else if session.endpoints[1] == channel {
            Ok(RelaySide::Host)
        } else {
            Err(Rejection::Unauthorized)
        }
    }

    fn signal(&mut self, channel: ChannelId, id: SessionId, ice: Ice) -> Result<()> {
        let side = self.side(channel, id)?;
        let session = self.sessions.get_mut(&id).ok_or(Rejection::Invalid)?;
        let payload = match &ice {
            Ice::Offer(sdp) if side == RelaySide::Controller && !session.offered => sdp,
            Ice::Answer(sdp) if side == RelaySide::Host && session.offered && !session.answered => {
                sdp
            }
            Ice::Candidate(candidate) if session.offered => candidate,
            _ => return Err(Rejection::Invalid),
        };
        if payload.is_empty() || payload.len() > MAX_SIGNAL {
            return Err(Rejection::Invalid);
        }
        let peer = session.endpoints[1 - side.index()];
        match ice {
            Ice::Offer(_) => session.offered = true,
            Ice::Answer(_) => session.answered = true,
            Ice::Candidate(_) => {}
        }
        self.send(peer, Reply::Signal { session: id, ice })
    }

    fn allocate_relay(&mut self, channel: ChannelId, id: SessionId) -> Result<Reply> {
        if self.side(channel, id)? != RelaySide::Controller {
            return Err(Rejection::Unauthorized);
        }
        let session = self.sessions.get(&id).ok_or(Rejection::Invalid)?;
        if session.relay.is_some() || session.direct {
            return Err(Rejection::Conflict);
        }
        let mut active = 0;
        for other in self.sessions.values().filter(|entry| entry.relay.is_some()) {
            if other.peers != session.peers
                && (other.peers[0] != session.peers[1] || other.peers[1] != session.peers[0])
            {
                return Err(Rejection::RelayFull);
            }
            active += 1;
        }
        if active >= MAX_RELAY_STREAMS {
            return Err(Rejection::RelayFull);
        }
        let controller = store::random().map_err(internal)?;
        let host = store::random().map_err(internal)?;
        let target = session.endpoints[1];
        self.send(
            target,
            Reply::Relay {
                session: id,
                ticket: host,
                side: RelaySide::Host,
                bitrate_mbps: self.bitrate_mbps,
            },
        )?;
        self.sessions.get_mut(&id).ok_or(Rejection::Invalid)?.relay = Some(Relay {
            tickets: [Some(controller), Some(host)],
            expires: Instant::now() + RELAY_WINDOW,
            active: false,
            held: None,
        });
        self.deadlines_changed.notify_one();
        Ok(Reply::Relay {
            session: id,
            ticket: controller,
            side: RelaySide::Controller,
            bitrate_mbps: self.bitrate_mbps,
        })
    }

    fn select_direct(&mut self, channel: ChannelId, id: SessionId) -> Result<Reply> {
        if self.side(channel, id)? != RelaySide::Controller {
            return Err(Rejection::Unauthorized);
        }
        let session = self.sessions.get(&id).ok_or(Rejection::Invalid)?;
        if !session.answered || session.relay.is_some() || session.direct {
            return Err(Rejection::Conflict);
        }
        self.send(session.endpoints[1], Reply::Direct { session: id })?;
        self.sessions.get_mut(&id).ok_or(Rejection::Invalid)?.direct = true;
        Ok(Reply::Direct { session: id })
    }

    pub fn open_relay(
        &mut self,
        hello: RelayHello,
        nonce: Secret,
        proof: Secret,
        socket: TcpStream,
    ) -> Result<Option<(TcpStream, TcpStream, watch::Receiver<bool>)>> {
        let session = self
            .sessions
            .get_mut(&hello.session)
            .ok_or(Rejection::Unauthorized)?;
        let relay = session.relay.as_mut().ok_or(Rejection::Unauthorized)?;
        if relay.expires <= Instant::now() {
            return Err(Rejection::Unauthorized);
        }
        let ticket = &mut relay.tickets[hello.side.index()];
        let key = ticket.as_ref().ok_or(Rejection::Unauthorized)?;
        hmac::verify(
            &hmac::Key::new(hmac::HMAC_SHA256, key),
            &relay_proof_input(&hello, &nonce),
            &proof,
        )
        .map_err(|_| Rejection::Unauthorized)?;
        *ticket = None;
        if let Some((_, prior)) = relay.held.take() {
            relay.active = true;
            Ok(Some((prior, socket, session.cancel.subscribe())))
        } else {
            relay.held = Some((hello.side, socket));
            Ok(None)
        }
    }

    fn edit(
        &mut self,
        id: &str,
        alias: String,
        tags: Vec<String>,
        note: String,
        roles: Roles,
    ) -> Result<()> {
        if !store::valid_text(&alias, 96)
            || !store::valid_text(&note, 256)
            || tags.len() > 8
            || tags
                .iter()
                .any(|tag| tag.is_empty() || !store::valid_text(tag, 32))
            || !valid_roles(roles)
        {
            return Err(Rejection::Invalid);
        }
        let mut next = self.store.data.clone();
        let entry = next.devices.get_mut(id).ok_or(Rejection::Invalid)?;
        let changed_roles = entry.roles != roles;
        entry.alias = alias;
        entry.tags = tags;
        entry.note = note;
        entry.roles = roles;
        self.update_devices(id, next, changed_roles)
    }

    fn revoke(&mut self, id: &str) -> Result<()> {
        let mut next = self.store.data.clone();
        next.devices.remove(id).ok_or(Rejection::Invalid)?;
        self.update_devices(id, next, true)?;
        self.last_seen.remove(id);
        log::info!("revoked device {id}");
        Ok(())
    }

    fn update_devices(&mut self, id: &str, next: Data, disconnect: bool) -> Result<()> {
        if !next.devices.values().any(|device| device.roles.admin) {
            return Err(Rejection::Conflict);
        }
        self.persist(next)?;
        if disconnect {
            let channels: Vec<_> = self
                .channels
                .iter()
                .filter_map(|(key, channel)| (channel.device == id).then_some(*key))
                .collect();
            for channel in channels {
                self.disconnect(channel);
            }
        }
        Ok(())
    }

    fn set_wake(&mut self, id: &str, mac: Option<[u8; 6]>, via: Option<String>) -> Result<()> {
        if mac.is_some_and(|mac| mac == [0; 6] || mac[0] & 1 != 0)
            || mac.is_none() && via.is_some()
            || via.as_deref() == Some(id)
        {
            return Err(Rejection::Invalid);
        }
        let mut next = self.store.data.clone();
        if let Some(sender) = &via {
            let sender = next.devices.get(sender).ok_or(Rejection::Invalid)?;
            if sender.platform != "Windows" || !sender.roles.host {
                return Err(Rejection::Invalid);
            }
        } else if mac.is_some() && self.lan_broadcast.is_none() {
            return Err(Rejection::WakeUnavailable);
        }
        let device = next.devices.get_mut(id).ok_or(Rejection::Invalid)?;
        device.wake = mac.map(|mac| WakeTarget { mac, via });
        self.persist(next)
    }

    fn wake(&mut self, channel: ChannelId, id: &str) -> Result<Work> {
        let target = self
            .store
            .data
            .devices
            .get(id)
            .and_then(|entry| entry.wake.as_ref())
            .ok_or(Rejection::WakeUnavailable)?;
        if let Some(via) = &target.via {
            if self.pending_wakes.len() >= MAX_DEVICES {
                return Err(Rejection::Busy);
            }
            let sender = *self.listeners.get(via).ok_or(Rejection::WakeUnavailable)?;
            let request = store::random().map_err(internal)?;
            self.send(
                sender,
                Reply::SendWake {
                    request,
                    mac: target.mac,
                },
            )?;
            self.pending_wakes.insert(
                request,
                PendingWake {
                    caller: channel,
                    sender,
                    until: Instant::now() + WAKE_WINDOW,
                },
            );
            self.deadlines_changed.notify_one();
            Ok(Work::Deferred)
        } else {
            let addr = self.lan_broadcast.ok_or(Rejection::WakeUnavailable)?;
            Ok(Work::WakeLan(target.mac, addr))
        }
    }

    fn persist(&mut self, next: Data) -> Result<()> {
        self.store.replace(next).map_err(internal)
    }
}

fn valid_roles(roles: Roles) -> bool {
    (roles.host || roles.control) && (!roles.admin || roles.control)
}

fn internal(error: anyhow::Error) -> Rejection {
    log::error!("{error:#}");
    Rejection::Internal
}
