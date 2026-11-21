use super::*;
use protocol::{network, EnrollmentCode, RelaySide, SessionKind};
use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
use std::net::Ipv6Addr;

struct Fixture {
    _dir: tempfile::TempDir,
    _tasks: tokio::task::JoinSet<Result<()>>,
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
        let hub = Arc::new(Mutex::new(Hub::new(store, None, 8)));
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
            hub,
            Arc::new(Budget::new(8)),
            Arc::new(Semaphore::new(10)),
        ));
        Ok(Self {
            _dir: dir,
            _tasks: tasks,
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
    let mut host = f.connect("host", host_token, true).await?;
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
        session, peer_key, ..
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
    let Reply::Session {
        session: invite,
        peer_key,
        ..
    } = protocol::read(&mut host).await?
    else {
        bail!("host invite missing");
    };
    assert_eq!((invite, peer_key), (session, [1; 32]));
    udp.send_to(&probe, f.control).await?;
    let size = time::timeout(Duration::from_secs(1), udp.recv(&mut response)).await??;
    assert_eq!(size, if ip.is_ipv4() { 32 } else { 44 });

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
    a.write_all(&[9, 40, 200, 0]).await?;
    let mut data = [0; 4];
    b.read_exact(&mut data).await?;
    assert_eq!(data, [9, 40, 200, 0]);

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
        },
        mpsc::channel(2).0,
        watch::channel(true).0,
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
