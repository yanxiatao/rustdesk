use super::*;
use protocol::{network, EnrollmentCode, RelaySide, Roles, SessionKind};
use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
use std::net::Ipv6Addr;

struct Fixture {
    _dir: tempfile::TempDir,
    _tasks: tokio::task::JoinSet<Result<()>>,
    hub: Shared,
    control: SocketAddr,
    relay: SocketAddr,
    root: Vec<u8>,
    owner: Secret,
}

impl Fixture {
    async fn start(ip: IpAddr) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let ca_key = KeyPair::generate()?;
        let mut params = CertificateParams::new(Vec::new())?;
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca = params.self_signed(&ca_key)?;
        let server_key = KeyPair::generate()?;
        let server =
            CertificateParams::new(vec![ip.to_string()])?.signed_by(&server_key, &ca, &ca_key)?;
        std::fs::write(dir.path().join("tls.crt"), server.pem())?;
        std::fs::write(dir.path().join("tls.key"), server_key.serialize_pem())?;
        let control = tcp_listener(SocketAddr::new(ip, 0))?;
        let stun = udp_socket(control.local_addr()?)?;
        let relay = tcp_listener(SocketAddr::new(ip, 0))?;
        let control_addr = control.local_addr()?;
        let relay_addr = relay.local_addr()?;
        let mut store = store::Store::open(dir.path(), true)?;
        let owner = store.create_code(Roles {
            admin: true,
            control: true,
            host: false,
        })?;
        let hub = Arc::new(AsyncMutex::new(Hub::new(store, None, 8)));
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(control_listener(
            control,
            hub.clone(),
            tls(dir.path())?,
            Arc::new(Semaphore::new(10)),
        ));
        tasks.spawn(stun_listener(stun, hub.clone()));
        tasks.spawn(relay_listener(
            relay,
            hub.clone(),
            Arc::new(Budget::new(8)),
            Arc::new(Semaphore::new(10)),
        ));
        Ok(Self {
            _dir: dir,
            _tasks: tasks,
            hub,
            control: control_addr,
            relay: relay_addr,
            root: ca.der().to_vec(),
            owner,
        })
    }

    async fn access(&self, request: Access) -> io::Result<(network::Control, Reply)> {
        network::open_control(
            &self.control.ip().to_string(),
            self.control.port(),
            self.root.clone(),
            request,
        )
        .await
    }

    async fn enroll(&self, id: &str, code: Secret, key: Secret) -> Result<Secret> {
        let (_, Reply::Enrolled { token, .. }) = self
            .access(Access::Enroll {
                id: id.into(),
                code: EnrollmentCode::Generated(code),
                public_key: key,
                alias: id.into(),
                platform: "Windows".into(),
            })
            .await?
        else {
            bail!("enrollment response missing")
        };
        Ok(token)
    }

    async fn connect(&self, id: &str, token: Secret, listen: bool) -> io::Result<network::Control> {
        self.access(Access::Authenticate {
            id: id.into(),
            token,
            listen,
            trickle_ice: true,
        })
        .await
        .map(|(socket, _)| socket)
    }

    async fn open_relay(
        &self,
        session: protocol::SessionId,
        side: RelaySide,
        ticket: Secret,
    ) -> io::Result<TcpStream> {
        network::open_relay(
            &self.relay.ip().to_string(),
            self.relay.port(),
            session,
            side,
            ticket,
        )
        .await
    }
}

#[tokio::test]
async fn only_admins_can_read_wake_settings() -> Result<()> {
    let f = Fixture::start(Ipv4Addr::LOCALHOST.into()).await?;
    let owner_token = f.enroll("owner", f.owner, [1; 32]).await?;
    let mut owner = f.connect("owner", owner_token, false).await?;
    let roles = Roles {
        admin: false,
        host: true,
        control: true,
    };
    let mut target_token = None;
    for (id, key) in [("target", [2; 32]), ("helper", [3; 32])] {
        let Reply::PairCode { code, .. } =
            network::call(&mut owner, Request::CreateCode { roles }).await?
        else {
            bail!("pair code response missing");
        };
        let token = f.enroll(id, code, key).await?;
        if id == "target" {
            target_token = Some(token);
        }
    }
    let mut target = f.connect("target", target_token.unwrap(), false).await?;
    let get = || Request::GetWake {
        id: "target".into(),
    };
    let mac = [2, 1, 2, 3, 4, 5];
    let set = |via: &str| Request::SetWake {
        id: "target".into(),
        mac: Some(mac),
        via: Some(via.into()),
    };
    assert!(network::call(&mut owner, set("target")).await.is_err());
    assert!(matches!(
        network::call(&mut owner, set("helper")).await?,
        Reply::Saved
    ));
    assert!(matches!(
        network::call(&mut owner, get()).await?,
        Reply::WakeConfiguration { mac: Some(saved), via: Some(via), router_available: false }
            if saved == mac && via == "helper"
    ));
    assert!(network::call(&mut target, get()).await.is_err());
    assert!(matches!(
        network::call(
            &mut owner,
            Request::SetWake {
                id: "target".into(),
                mac: None,
                via: None,
            },
        )
        .await?,
        Reply::Saved
    ));
    assert!(matches!(
        network::call(&mut owner, get()).await?,
        Reply::WakeConfiguration { mac: None, via: None, router_available: false }
    ));
    Ok(())
}

async fn exercise(ip: IpAddr) -> Result<()> {
    let f = Fixture::start(ip).await?;
    assert!(f.connect("owner", [0; 32], false).await.is_err());
    let owner_token = f.enroll("owner", f.owner, [1; 32]).await?;
    assert!(f.enroll("reuse", f.owner, [2; 32]).await.is_err());
    let mut owner = f.connect("owner", owner_token, false).await?;
    let Reply::PairCode { code, .. } = network::call(
        &mut owner,
        Request::CreateCode {
            roles: Roles {
                admin: false,
                control: false,
                host: true,
            },
        },
    )
    .await?
    else {
        bail!("pair code response missing")
    };
    let host_token = f.enroll("host", code, [2; 32]).await?;
    let legacy_host = ip.is_ipv4();
    let mut host = if legacy_host {
        let legacy = serde_json::from_value(serde_json::json!({
            "op": "authenticate", "id": "host", "token": host_token, "listen": true
        }))?;
        f.access(legacy).await?.0
    } else {
        f.connect("host", host_token, true).await?
    };
    let Reply::Devices { devices } = network::call(&mut host, Request::Devices).await? else {
        bail!("device list missing");
    };
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, "host");
    assert!(network::call(
        &mut host,
        Request::Connect {
            target: "owner".into(),
            kind: SessionKind::Desktop
        }
    )
    .await
    .is_err());

    let udp = UdpSocket::bind(SocketAddr::new(ip, 0)).await?;
    let mut probe = [0; 20];
    probe[1] = 1;
    probe[4..8].copy_from_slice(&0x2112_A442u32.to_be_bytes());
    udp.send_to(&probe, f.control).await?;
    let mut response = [0; 44];
    assert!(
        time::timeout(Duration::from_millis(50), udp.recv(&mut response))
            .await
            .is_err()
    );

    let Reply::Session {
        session, peer_key, trickle_ice, ..
    } = network::call(
        &mut owner,
        Request::Connect {
            target: "host".into(),
            kind: SessionKind::Desktop,
        },
    )
    .await?
    else {
        bail!("session response missing")
    };
    assert_eq!(peer_key, [2; 32]);
    assert_eq!(trickle_ice, !legacy_host);
    let Reply::Session {
        session: invite,
        peer_key,
        trickle_ice,
        ..
    } = protocol::read(&mut host).await?
    else {
        bail!("host invite missing");
    };
    assert_eq!((invite, peer_key), (session, [1; 32]));
    assert_eq!(trickle_ice, !legacy_host);
    let peer_udp = UdpSocket::bind(SocketAddr::new(ip, 0)).await?;
    for transaction in 0..24 {
        for endpoint in [&udp, &peer_udp] {
            probe[19] = transaction;
            endpoint.send_to(&probe, f.control).await?;
            let size = time::timeout(Duration::from_secs(1), endpoint.recv(&mut response)).await??;
            assert_eq!(size, if ip.is_ipv4() { 32 } else { 44 });
            assert_eq!(response[8..20], probe[8..20]);
            let mapped_port = u16::from_be_bytes([response[26], response[27]]) ^ 0x2112;
            assert_eq!(mapped_port, endpoint.local_addr()?.port());
        }
    }
    udp.send_to(&probe, f.control).await?;
    assert!(
        time::timeout(Duration::from_millis(50), udp.recv(&mut response))
            .await
            .is_err()
    );

    protocol::write(
        &mut owner,
        &Request::Signal {
            session,
            ice: protocol::Ice::Offer("test-offer".into()),
        },
    )
    .await?;
    assert!(
        matches!(protocol::read::<Reply>(&mut host).await?, Reply::Signal { session: id, .. } if id == session)
    );

    let Reply::Relay {
        ticket: controller_ticket,
        bitrate_mbps: 8,
        ..
    } = network::call(&mut owner, Request::UseRelay { session }).await?
    else {
        bail!("relay grant missing")
    };
    let Reply::Relay {
        ticket: host_ticket,
        ..
    } = protocol::read(&mut host).await?
    else {
        bail!("host grant missing")
    };
    assert!(f
        .open_relay(session, RelaySide::Host, controller_ticket)
        .await
        .is_err());
    let (mut a, mut b) = tokio::try_join!(
        f.open_relay(session, RelaySide::Controller, controller_ticket),
        f.open_relay(session, RelaySide::Host, host_ticket),
    )?;
    assert!(f
        .open_relay(session, RelaySide::Host, host_ticket)
        .await
        .is_err());
    // A slow state write keeps the hub locked while an established relay transfers data.
    let hub = f.hub.clone();
    let (locked, started) = tokio::sync::oneshot::channel();
    let (transferred, progress) = std::sync::mpsc::channel();
    let writer = tokio::task::spawn_blocking(move || {
        let _writing = hub.blocking_lock();
        locked.send(()).unwrap();
        progress.recv_timeout(Duration::from_secs(3))
    });
    started.await?;
    protocol::write(&mut owner, &Request::Ping).await?;
    tokio::task::yield_now().await;
    a.write_all(&[9, 40, 200, 0]).await?;
    let mut data = [0; 4];
    b.read_exact(&mut data).await?;
    transferred.send(()).context("relay stalled until the hub lock was released")?;
    writer.await??;
    assert_eq!(data, [9, 40, 200, 0]);
    assert!(matches!(protocol::read(&mut owner).await?, Reply::Pong));

    let Reply::Session { session: files, .. } = network::call(
        &mut owner,
        Request::Connect {
            target: "host".into(),
            kind: SessionKind::Files,
        },
    )
    .await?
    else {
        bail!("file session response missing")
    };
    assert!(
        matches!(protocol::read::<Reply>(&mut host).await?, Reply::Session { session, .. } if session == files)
    );
    let Reply::Relay { ticket: send, .. } =
        network::call(&mut owner, Request::UseRelay { session: files }).await?
    else {
        bail!("file relay grant missing")
    };
    let Reply::Relay {
        ticket: receive, ..
    } = protocol::read(&mut host).await?
    else {
        bail!("host file relay grant missing")
    };
    let (mut file_sender, mut file_receiver) = tokio::try_join!(
        f.open_relay(files, RelaySide::Controller, send),
        f.open_relay(files, RelaySide::Host, receive),
    )?;
    let video = vec![45; 256 * 1024];
    let file = vec![59; 256 * 1024];
    let mut received_video = vec![0; video.len()];
    let mut received_file = vec![0; file.len()];
    let start = Instant::now();
    tokio::try_join!(
        a.write_all(&video),
        b.read_exact(&mut received_video),
        file_sender.write_all(&file),
        file_receiver.read_exact(&mut received_file),
    )?;
    assert_eq!(video, received_video);
    assert_eq!(file, received_file);
    assert!(start.elapsed() >= Duration::from_millis(430));

    let mut admin = f.connect("owner", owner_token, false).await?;
    assert!(matches!(
        network::call(&mut admin, Request::Revoke { id: "host".into() }).await?,
        Reply::Saved
    ));
    let mut closed = Vec::new();
    for _ in 0..2 {
        let Reply::Closed { session } = protocol::read(&mut owner).await? else {
            bail!("revocation did not close session")
        };
        closed.push(session);
    }
    assert!(closed.contains(&session) && closed.contains(&files));
    assert_eq!(
        time::timeout(Duration::from_secs(1), a.read(&mut data)).await??,
        0
    );
    assert!(f.connect("host", host_token, true).await.is_err());
    Ok(())
}

#[tokio::test]
async fn authenticated_rendezvous_and_relay_ipv4() -> Result<()> {
    time::timeout(
        Duration::from_secs(15),
        exercise(Ipv4Addr::LOCALHOST.into()),
    )
    .await?
}

#[tokio::test]
async fn authenticated_rendezvous_and_relay_ipv6() -> Result<()> {
    time::timeout(
        Duration::from_secs(15),
        exercise(Ipv6Addr::LOCALHOST.into()),
    )
    .await?
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn wildcard_stun_replies_from_the_requested_address() -> Result<()> {
    let socket = bound_socket(
        (Ipv4Addr::UNSPECIFIED, 0).into(),
        Type::DGRAM,
        Protocol::UDP,
    )?;
    let port = socket
        .local_addr()?
        .as_socket()
        .context("missing UDP address")?
        .port();
    let mut server = stun::Socket::new(socket, false)?;
    let client = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let target: SocketAddr = (Ipv4Addr::new(127, 0, 0, 2), port).into();
    client.send_to(b"request", target).await?;
    time::timeout(Duration::from_secs(1), async {
        let mut buf = [0; 8];
        let (n, route) = server.recv(&mut buf).await?;
        assert_eq!(&buf[..n], b"request");
        server.respond(b"response", route).await?;
        let (n, addr) = client.recv_from(&mut buf).await?;
        assert_eq!(addr, target);
        assert_eq!(&buf[..n], b"response");
        Ok::<_, io::Error>(())
    })
    .await??;
    Ok(())
}

#[tokio::test]
async fn fixed_code_is_reusable_and_admin_managed() -> Result<()> {
    let f = Fixture::start(Ipv4Addr::LOCALHOST.into()).await?;
    let token = f.enroll("owner", f.owner, [1; 32]).await?;
    let mut owner = f.connect("owner", token, false).await?;
    let roles = Roles {
        admin: false,
        control: false,
        host: true,
    };
    let code = "办公手机-41-WiFi-东";
    let issue = |code: &str| Request::SetFixedCode {
        roles,
        code: code.into(),
    };
    assert!(matches!(
        network::call(&mut owner, issue(code)).await?,
        Reply::Saved
    ));
    let enroll = |id: &str, key, code: &str| Access::Enroll {
        id: id.into(),
        code: EnrollmentCode::Fixed(code.into()),
        public_key: key,
        alias: "Phone".into(),
        platform: "Android".into(),
    };
    let (
        _,
        Reply::Enrolled {
            token,
            roles: granted,
        },
    ) = f.access(enroll("phone", [2; 32], code)).await?
    else {
        bail!("fixed code did not enroll a device")
    };
    assert_eq!(roles, granted);
    let mut phone = f.connect("phone", token, false).await?;
    assert!(network::call(&mut phone, Request::ClearFixedCode)
        .await
        .is_err());
    assert!(
        matches!(f.access(enroll("tablet", [3; 32], code)).await?.1, Reply::Enrolled { roles: granted, .. } if granted == roles)
    );

    for _ in 0..4 {
        let error = f
            .access(enroll("untrusted", [4; 32], "incorrect-fixed-code"))
            .await
            .err()
            .context("incorrect code was accepted")?;
        assert_eq!(error.to_string(), Rejection::Unauthorized.to_string());
    }
    let error = f
        .access(enroll("untrusted", [4; 32], "incorrect-fixed-code"))
        .await
        .err()
        .context("fixed code limit was not enforced")?;
    assert_eq!(error.to_string(), Rejection::FixedPairingRate.to_string());

    let Reply::PairCode {
        code: temporary, ..
    } = network::call(&mut owner, Request::CreateCode { roles }).await?
    else {
        bail!("temporary code issuer was blocked by the fixed code limit")
    };
    f.enroll("laptop", temporary, [5; 32]).await?;
    let replacement = "移动端-长期保存-5021";
    network::call(&mut owner, issue(replacement)).await?;
    assert!(f.access(enroll("another", [6; 32], code)).await.is_err());
    assert!(matches!(
        f.access(enroll("another", [6; 32], replacement)).await?.1,
        Reply::Enrolled { .. }
    ));
    network::call(&mut owner, Request::ClearFixedCode).await?;
    assert!(f
        .access(enroll("third", [7; 32], replacement))
        .await
        .is_err());
    f.connect("phone", token, false).await?;
    Ok(())
}

#[tokio::test]
async fn device_can_unpair_itself_and_pair_again() -> Result<()> {
    let f = Fixture::start(Ipv4Addr::LOCALHOST.into()).await?;
    let owner_token = f.enroll("owner", f.owner, [1; 32]).await?;
    let mut owner = f.connect("owner", owner_token, false).await?;
    let invitation = || Request::CreateCode {
        roles: Roles {
            admin: false,
            control: true,
            host: true,
        },
    };
    let Reply::PairCode { code, .. } = network::call(&mut owner, invitation()).await? else {
        bail!("pair code response missing");
    };
    let token = f.enroll("phone", code, [2; 32]).await?;
    let mut listener = f.connect("phone", token, true).await?;
    let unpair = |token| Access::Unpair {
        id: "phone".into(),
        token,
    };
    let error = f
        .access(unpair(owner_token))
        .await
        .err()
        .context("unpair accepted another device's credential")?;
    assert_eq!(error.to_string(), Rejection::Unauthorized.to_string());
    assert!(matches!(f.access(unpair(token)).await?.1, Reply::Saved));
    assert!(time::timeout(
        Duration::from_secs(2),
        protocol::read::<Reply>(&mut listener)
    )
    .await?
    .is_err());
    assert!(f.connect("phone", token, false).await.is_err());
    let Reply::Devices { devices } = network::call(&mut owner, Request::Devices).await? else {
        bail!("device list missing");
    };
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, "owner");
    let Reply::PairCode { code, .. } = network::call(&mut owner, invitation()).await? else {
        bail!("pair code response missing");
    };
    let new_token = f.enroll("phone", code, [2; 32]).await?;
    assert!(f.access(unpair(token)).await.is_err());
    f.connect("phone", new_token, false).await?;
    Ok(())
}

#[tokio::test]
async fn self_role_changes_acknowledge_the_save_and_close_the_revoked_listener() -> Result<()> {
    let f = Fixture::start(Ipv4Addr::LOCALHOST.into()).await?;
    let token = f.enroll("owner", f.owner, [1; 32]).await?;
    let mut admin = f.connect("owner", token, false).await?;
    let edit = |host| Request::Edit {
        id: "owner".into(),
        alias: "Owner".into(),
        tags: Vec::new(),
        note: String::new(),
        roles: Roles {
            admin: true,
            control: true,
            host,
        },
    };
    assert!(matches!(
        network::call(&mut admin, edit(true)).await?,
        Reply::Saved
    ));
    let mut listener = f.connect("owner", token, true).await?;
    let mut admin = f.connect("owner", token, false).await?;
    assert!(matches!(
        network::call(&mut admin, edit(false)).await?,
        Reply::Saved
    ));
    assert!(time::timeout(Duration::from_secs(1), protocol::read::<Reply>(&mut listener))
        .await?
        .is_err());
    assert!(f.connect("owner", token, true).await.is_err());
    f.connect("owner", token, false).await?;
    Ok(())
}

#[tokio::test]
async fn last_administrator_keeps_pairing() -> Result<()> {
    let f = Fixture::start(Ipv4Addr::LOCALHOST.into()).await?;
    let token = f.enroll("owner", f.owner, [1; 32]).await?;
    let error = f
        .access(Access::Unpair {
            id: "owner".into(),
            token,
        })
        .await
        .err()
        .context("last administrator was allowed to unpair")?;
    assert_eq!(error.to_string(), Rejection::Conflict.to_string());
    f.connect("owner", token, false).await?;
    Ok(())
}

#[test]
fn recovery_replaces_only_the_selected_device_in_a_full_registry() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = store::Store::open(dir.path(), true)?;
    let owner = store.recovery_code(None)?;
    let guest = Roles {
        admin: false,
        control: false,
        host: true,
    };
    let mut invitations = Vec::new();
    for key in 2..=store::MAX_DEVICES as u8 {
        invitations.push((key, store.create_code(guest)?));
    }
    let mut hub = Hub::new(store, None, 8);
    let enroll = |key: u8, code| Access::Enroll {
        code,
        id: key.to_string(),
        public_key: [key; 32],
        alias: String::new(),
        platform: "Windows".into(),
    };
    hub.enroll(enroll(1, EnrollmentCode::Generated(owner)))?;
    for (key, code) in invitations {
        hub.enroll(enroll(key, EnrollmentCode::Generated(code)))?;
    }
    drop(hub);

    let mut store = store::Store::open(dir.path(), false)?;
    assert!(store.recovery_code(None).is_err());
    assert!(store.recovery_code(Some("missing")).is_err());
    let code = store.recovery_code(Some("1"))?;
    drop(store);
    let mut hub = Hub::new(store::Store::open(dir.path(), false)?, None, 8);
    assert!(matches!(
        hub.enroll(enroll(2, EnrollmentCode::Generated(code))),
        Err(Rejection::Conflict)
    ));
    assert!(matches!(
        hub.enroll(enroll(99, EnrollmentCode::Generated(code)))?,
        Reply::Enrolled { roles, .. } if roles.admin
    ));
    drop(hub);
    let stored = store::Store::open(dir.path(), false)?;
    assert_eq!(stored.data.devices.len(), store::MAX_DEVICES);
    assert!(!stored.data.devices.contains_key("1"));
    assert!(stored.data.devices["99"].roles.admin);
    Ok(())
}

#[test]
fn one_time_invitation_expires_and_cannot_be_reused() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = store::Store::open(dir.path(), true)?;
    let roles = Roles {
        admin: false,
        control: true,
        host: false,
    };
    let valid = store.create_code(roles)?;
    let expired = store.create_code(roles)?;
    store.data.codes.last_mut().context("missing test invitation")?.expires = 0;
    let mut hub = Hub::new(store, None, 8);
    let enrollment = |code, id: &str, key| Access::Enroll {
        code: EnrollmentCode::Generated(code),
        id: id.into(),
        public_key: [key; 32],
        alias: "Phone".into(),
        platform: "Android".into(),
    };
    assert!(matches!(
        hub.enroll(enrollment(expired, "old", 1)),
        Err(Rejection::Unauthorized)
    ));
    assert!(matches!(
        hub.enroll(enrollment(valid, "phone", 2))?,
        Reply::Enrolled { roles: granted, .. } if granted == roles
    ));
    assert!(matches!(
        hub.enroll(enrollment(valid, "another", 3)),
        Err(Rejection::Unauthorized)
    ));
    Ok(())
}

#[tokio::test]
async fn untrusted_invitation_does_not_consume_the_code() -> Result<()> {
    let server = Fixture::start(Ipv4Addr::LOCALHOST.into()).await?;
    let unrelated = Fixture::start(Ipv4Addr::LOCALHOST.into()).await?;
    let ip = server.control.ip().to_string();
    let rejected = network::open_control(
        &ip,
        server.control.port(),
        unrelated.root.clone(),
        Access::Enroll {
            id: "phone".into(),
            code: EnrollmentCode::Generated(server.owner),
            public_key: [1; 32],
            alias: "phone".into(),
            platform: "Android".into(),
        },
    )
    .await;
    assert!(rejected.is_err());
    server.enroll("phone", server.owner, [1; 32]).await?;
    Ok(())
}

#[test]
fn paired_device_survives_server_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = store::Store::open(dir.path(), true)?;
    let roles = Roles {
        admin: true,
        control: true,
        host: true,
    };
    let code = store.create_code(roles)?;
    let fixed = "restart-persistent-code";
    store.set_fixed_code(roles, fixed)?;
    let mut hub = Hub::new(store, None, 8);
    let access = || Access::Enroll {
        code: EnrollmentCode::Generated(code),
        id: "owner".into(),
        public_key: [1; 32],
        alias: "Test device".into(),
        platform: "Windows".into(),
    };
    let Reply::Enrolled { token, .. } = hub.enroll(access())? else {
        bail!("enrollment reply missing")
    };
    drop(hub);

    let store = store::Store::open(dir.path(), false)?;
    let mut hub = Hub::new(store, None, 8);
    assert!(matches!(hub.enroll(access()), Err(Rejection::Unauthorized)));
    let (id, actual_roles) = hub.authenticate(
        Access::Authenticate {
            id: "owner".into(),
            token,
            listen: true,
            trickle_ice: false,
        },
        mpsc::channel(2).0,
        mpsc::channel(1).0,
        Ipv4Addr::LOCALHOST.into(),
    )?;
    assert_eq!(roles, actual_roles);
    let Work::Reply(Reply::Devices { devices }) = hub.request(id, Request::Devices)? else {
        bail!("saved device list missing");
    };
    assert_eq!(devices[0].alias, "Test device");
    assert!(devices[0].online);
    assert!(matches!(hub.enroll(Access::Enroll {
        code: EnrollmentCode::Fixed(fixed.into()),
        id: "phone".into(),
        public_key: [2; 32],
        alias: "Phone".into(),
        platform: "Android".into(),
    })?, Reply::Enrolled { roles: restored, .. } if restored == roles));
    Ok(())
}

#[test]
fn lost_first_admin_enrollment_reply_can_be_retried_after_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let roles = Roles { admin: true, control: true, host: false };
    let mut store = store::Store::open(dir.path(), true)?;
    let code = store.create_code(roles)?;
    let attempt = |public_key, retry_key| Access::EnrollRecoverable {
        code: EnrollmentCode::Generated(code),
        id: "owner".into(),
        public_key,
        alias: "First administrator".into(),
        platform: "Windows".into(),
        retry_key,
    };
    let mut hub = Hub::new(store, None, 8);
    hub.enroll(attempt([1; 32], [2; 32]))?;
    drop(hub);

    let mut hub = Hub::new(store::Store::open(dir.path(), false)?, None, 8);
    assert!(matches!(hub.enroll(attempt([1; 32], [3; 32])), Err(Rejection::Unauthorized)));
    assert!(matches!(hub.enroll(attempt([3; 32], [2; 32])), Err(Rejection::Unauthorized)));
    let Reply::Enrolled { token, .. } = hub.enroll(attempt([1; 32], [2; 32]))? else {
        bail!("retry did not return the saved credential");
    };
    let (_, authenticated_roles) = hub.authenticate(
        Access::Authenticate { id: "owner".into(), token, listen: false, trickle_ice: false },
        mpsc::channel(2).0,
        mpsc::channel(1).0,
        Ipv4Addr::LOCALHOST.into(),
    )?;
    assert_eq!(authenticated_roles, roles);
    Ok(())
}
