use super::{next_while_flushing, queue_video};
use crate::personal::video_receipts::{window::Window, RelayFeedback};
use base::message_proto::{EncodedVideoFrame, EncodedVideoFrames, Message, MouseEvent};
use hbb_common::{
    anyhow::{anyhow, bail, ensure, Context},
    protobuf::Message as _,
    sodiumoxide::crypto::secretbox::Key,
    tcp::{FramedStream, KxTranscript},
    tokio::{
        self,
        net::TcpStream,
        sync::{mpsc, oneshot},
        time::{self, Instant},
    },
    ResultType,
};
use rustdesk_personal_protocol::{
    self as protocol, network, Access, EnrollmentCode, RelaySide, Reply, Request, Roles,
    SessionKind,
};
use std::{net::SocketAddr, ops::ControlFlow, time::Duration};

struct Fixture {
    control: SocketAddr,
    relay: SocketAddr,
    owner: network::Control,
    host: network::Control,
}

impl Fixture {
    async fn start() -> ResultType<Self> {
        let control: SocketAddr = std::env::var("RUSTDESK_C8_PROBE_CONTROL")?.parse()?;
        let relay = std::env::var("RUSTDESK_C8_PROBE_RELAY")?.parse()?;
        let root = std::fs::read(std::env::var("RUSTDESK_C8_PROBE_CA")?)?;
        let mut code = [0; 32];
        hex::decode_to_slice(std::env::var("RUSTDESK_C8_PROBE_CODE")?, &mut code)?;
        let open =
            |access| network::open_control("127.0.0.1", control.port(), root.clone(), access);
        let (_, Reply::Enrolled { token, .. }) = open(Access::Enroll {
            id: "owner".into(),
            code: EnrollmentCode::Generated(code),
            public_key: [1; 32],
            alias: "probe-owner".into(),
            platform: "Windows".into(),
        })
        .await?
        else {
            bail!("Owner enrollment failed")
        };
        let (mut owner, _) = open(Access::Authenticate {
            id: "owner".into(),
            token,
            listen: false,
            trickle_ice: true,
        })
        .await?;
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
            bail!("Host invitation failed")
        };
        let (_, Reply::Enrolled { token, .. }) = open(Access::Enroll {
            id: "host".into(),
            code: EnrollmentCode::Generated(code),
            public_key: [2; 32],
            alias: "probe-host".into(),
            platform: "Windows".into(),
        })
        .await?
        else {
            bail!("Host enrollment failed")
        };
        let (host, _) = open(Access::Authenticate {
            id: "host".into(),
            token,
            listen: true,
            trickle_ice: true,
        })
        .await?;
        Ok(Self {
            control,
            relay,
            owner,
            host,
        })
    }

    async fn pair(&mut self) -> ResultType<(FramedStream, FramedStream)> {
        let Reply::Session { session, .. } = network::call(
            &mut self.owner,
            Request::Connect {
                target: "host".into(),
                kind: SessionKind::Desktop,
            },
        )
        .await?
        else {
            bail!("C8 session grant missing")
        };
        ensure!(
            matches!(protocol::read::<Reply>(&mut self.host).await?, Reply::Session { session: grant, .. } if grant == session)
        );
        let Reply::Relay {
            ticket: control_ticket,
            ..
        } = network::call(&mut self.owner, Request::UseRelay { session }).await?
        else {
            bail!("Control relay ticket missing")
        };
        let Reply::Relay {
            ticket: host_ticket,
            ..
        } = protocol::read(&mut self.host).await?
        else {
            bail!("Host relay ticket missing")
        };
        let (host, control) = tokio::try_join!(
            network::open_relay(
                "127.0.0.1",
                self.relay.port(),
                session,
                RelaySide::Host,
                host_ticket
            ),
            network::open_relay(
                "127.0.0.1",
                self.relay.port(),
                session,
                RelaySide::Controller,
                control_ticket
            ),
        )?;
        let secured = |tcp: TcpStream, controller| -> ResultType<_> {
            let address = tcp.local_addr()?;
            let mut stream = FramedStream::from(tcp, address);
            stream.set_send_timeout(12_000);
            stream.set_key_split(
                Key([11; 32]),
                controller,
                &KxTranscript {
                    initiator_pk: &[1; 32],
                    responder_pk: &[2; 32],
                    advertised: 1,
                    picked: 1,
                },
            )?;
            Ok(stream)
        };
        Ok((secured(host, false)?, secured(control, true)?))
    }

    async fn drain_closed(&mut self) -> ResultType<()> {
        let (owner, host) = time::timeout(Duration::from_secs(3), async {
            tokio::try_join!(
                protocol::read::<Reply>(&mut self.owner),
                protocol::read::<Reply>(&mut self.host)
            )
        })
        .await??;
        ensure!(matches!(owner, Reply::Closed { .. }) && matches!(host, Reply::Closed { .. }));
        Ok(())
    }
}

fn receive_input(
    packet: Option<std::io::Result<hbb_common::bytes::BytesMut>>,
    window: &mut Window,
    ages: &mut Vec<u64>,
    start: Instant,
) -> ResultType<()> {
    let message =
        Message::parse_from_bytes(&packet.context("Relay closed before input delivery")??)?;
    window.confirm(message.personal_relay_video_receipt);
    if message.has_mouse_event() {
        let sent = u64::from(message.mouse_event().x as u32);
        ages.push((start.elapsed().as_micros() as u64).saturating_sub(sent));
    }
    Ok(())
}

async fn measure(
    mut host: FramedStream,
    mut control: FramedStream,
    sizes: &[usize],
    optimized: bool,
) -> ResultType<(usize, u64, u64)> {
    let start = Instant::now();
    let reader = tokio::spawn(async move {
        let mut ages = Vec::new();
        let mut feedback = RelayFeedback::default();
        let mut index = 0;
        let mut video_ended = false;
        while !video_ended || index < 375 {
            let due = feedback.deadline();
            tokio::select! {
                _ = time::sleep_until(start + Duration::from_millis(index * 8)), if index < 375 => {
                    let mut input = Message::new();
                    input.set_mouse_event(MouseEvent { x: start.elapsed().as_micros() as i32, ..Default::default() });
                    feedback.attach(&mut input);
                    control.send(&input).await?;
                    index += 1;
                }
                _ = async { if let Some(due) = due { time::sleep_until(due).await; } }, if due.is_some() => {
                    let mut message = Message::new();
                    feedback.attach(&mut message);
                    control.send(&message).await?;
                }
                packet = control.next(), if !video_ended => {
                    let message = Message::parse_from_bytes(&packet.context("Missing video")??)?;
                    if !message.has_video_frame() {
                        video_ended = true;
                        continue;
                    }
                    let video = message.video_frame();
                    let packet = &video.h265s().frames[0];
                    ages.push((start.elapsed().as_micros() as u64).saturating_sub(packet.pts as u64));
                    feedback.observe(video.personal_video_receipt);
                }
            }
        }
        Ok::<_, hbb_common::anyhow::Error>((control, ages))
    });
    let (producer, mut frames) = mpsc::channel::<(u64, usize, oneshot::Sender<()>)>(1);
    let writer = tokio::spawn(async move {
        let mut window = Window::relay(1600);
        let mut input_ages = Vec::new();
        loop {
            tokio::select! {
                packet = host.next() => receive_input(packet, &mut window, &mut input_ages, start)?,
                item = frames.recv() => {
                    let Some((pts, size, done)) = item else { break };
                    let mut msg = Message::new();
                    msg.mut_video_frame().set_h265s(EncodedVideoFrames {
                        frames: vec![EncodedVideoFrame { data: vec![0; size].into(), pts: pts as i64, ..Default::default() }],
                        ..Default::default()
                    });
                    let bytes = msg.compute_size() as u32;
                    if optimized {
                        while !window.can_send(bytes) {
                            receive_input(host.next().await, &mut window, &mut input_ages, start)?;
                        }
                        msg.mut_video_frame().personal_video_receipt = window.reserve(bytes);
                        queue_video(&mut host, &msg)?;
                        loop {
                            match next_while_flushing(&mut host).await {
                                ControlFlow::Break(result) => {result?;break;}
                                ControlFlow::Continue(packet) => receive_input(packet, &mut window, &mut input_ages, start)?,
                            }
                        }
                    } else {
                        host.send(&msg).await?;
                    }
                    let _ = done.send(());
                }
            }
        }
        host.send(&Message::new()).await?;
        while input_ages.len() < 375 {
            receive_input(host.next().await, &mut window, &mut input_ages, start)?;
        }
        Ok::<_, hbb_common::anyhow::Error>((host, input_ages))
    });

    let mut frame = 0;
    while frame < sizes.len() {
        let scheduled = frame as u64 * 1_000_000 / 120;
        time::sleep_until(start + Duration::from_micros(scheduled)).await;
        let (done, written) = oneshot::channel();
        producer
            .send((scheduled, sizes[frame], done))
            .await
            .map_err(|_| anyhow!("Relay sender stopped"))?;
        if written.await.is_err() {
            writer.await??;
            bail!("Relay writer exited without confirming the message");
        }
        frame = (frame + 1).max((start.elapsed().as_micros() * 120 / 1_000_000) as usize);
    }
    drop(producer);
    let ((host, mut inputs), (control, mut frames)) =
        tokio::try_join!(async { writer.await? }, async { reader.await? },)?;
    drop((host, control));
    ensure!(
        inputs.len() == 375 && !frames.is_empty(),
        "Missing probe samples"
    );
    Ok((
        frames.len(),
        percentile(&mut frames, 95),
        percentile(&mut inputs, 99),
    ))
}

fn percentile(data: &mut [u64], value: usize) -> u64 {
    data.sort_unstable();
    data[(data.len() * value).div_ceil(100) - 1]
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires an isolated local C8 server and an HEVC packet-size trace"]
async fn personal_c8_relay_measurement() -> ResultType<()> {
    let sizes = std::fs::read_to_string(std::env::var("RUSTDESK_WEAK_VIDEO_SIZES")?)?
        .lines()
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(sizes.len() == 360);
    let mut f = Fixture::start().await?;
    println!("C8 loopback control={}", f.control);
    let mut forward = [Vec::new(), Vec::new()];
    let mut reverse = [Vec::new(), Vec::new()];
    for optimized in [false, true, true, false, false, true] {
        ensure!(matches!(
            network::call(&mut f.owner, Request::Ping).await?,
            Reply::Pong
        ));
        ensure!(matches!(
            network::call(&mut f.host, Request::Ping).await?,
            Reply::Pong
        ));
        let (host, control) = f.pair().await?;
        let (count, p95, p99) = time::timeout(
            Duration::from_secs(30),
            measure(host, control, &sizes, optimized),
        )
        .await??;
        println!("optimized={optimized} frames={count} forward_p95_us={p95} reverse_p99_us={p99}");
        forward[optimized as usize].push(p95);
        reverse[optimized as usize].push(p99);
        f.drain_closed().await?;
    }
    let (before, after) = (
        percentile(&mut forward[0], 50),
        percentile(&mut forward[1], 50),
    );
    let (input_before, input_after) = (
        percentile(&mut reverse[0], 50),
        percentile(&mut reverse[1], 50),
    );
    println!("summary forward_us={before}->{after} input_us={input_before}->{input_after}");
    ensure!(after <= before / 2, "Forward P95 did not improve by 50%");
    ensure!(
        input_after <= input_before + 500,
        "Reverse input P99 regressed"
    );
    Ok(())
}
