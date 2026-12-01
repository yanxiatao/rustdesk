use super::{open, send_receipts, window::Window};
use hbb_common::{
    anyhow::{anyhow, bail, ensure, Context},
    bytes::Bytes,
    serde_json::{self, Value},
    sodiumoxide::crypto::secretbox::Key,
    tokio::{
        self,
        net::UdpSocket,
        sync::{mpsc, oneshot},
        task::JoinHandle,
        time::{self, Instant},
    },
    webrtc::WebRTCStream,
    ResultType,
};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

async fn candidate(rx: &mut mpsc::UnboundedReceiver<String>) -> ResultType<(Value, SocketAddr)> {
    while let Some(candidate) = rx.recv().await {
        let value: Value = serde_json::from_str(&candidate)?;
        let fields: Vec<_> = value["candidate"]
            .as_str()
            .unwrap_or_default()
            .split_whitespace()
            .collect();
        if fields.len() >= 8 && fields[2].eq_ignore_ascii_case("udp") && fields[7] == "host" {
            if let (Ok(ip), Ok(port)) = (fields[4].parse::<Ipv4Addr>(), fields[5].parse::<u16>()) {
                return Ok((value, SocketAddr::from((ip, port))));
            }
        }
    }
    bail!("No IPv4 UDP host candidate")
}

fn rewrite(mut candidate: Value, address: SocketAddr) -> ResultType<String> {
    let mut fields: Vec<_> = candidate["candidate"]
        .as_str()
        .context("Missing ICE candidate")?
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    fields[4] = address.ip().to_string();
    fields[5] = address.port().to_string();
    candidate["candidate"] = fields.join(" ").into();
    Ok(serde_json::to_string(&candidate)?)
}

fn proxy(
    source: Arc<UdpSocket>,
    target: Arc<UdpSocket>,
    address: SocketAddr,
    active: Arc<AtomicBool>,
    delay: Duration,
    limited: bool,
) -> [JoinHandle<ResultType<()>>; 2] {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let receive = tokio::spawn(async move {
        let mut buffer = [0; 2048];
        loop {
            let (size, _) = source.recv_from(&mut buffer).await?;
            if tx.send((Instant::now(), buffer[..size].to_vec())).is_err() {
                return Ok(());
            }
        }
    });
    let forward = tokio::spawn(async move {
        let mut ready = Instant::now();
        while let Some((received, packet)) = rx.recv().await {
            if active.load(Ordering::Relaxed) && (limited || !delay.is_zero()) {
                if limited {
                    // 2 Mbps, including IPv4 and UDP headers.
                    ready =
                        ready.max(received) + Duration::from_micros(4 * (packet.len() + 28) as u64);
                } else {
                    ready = received;
                }
                time::sleep_until(ready + delay).await;
            }
            target.send_to(&packet, address).await?;
        }
        Ok(())
    });
    [receive, forward]
}

async fn measure(
    sizes: &[usize],
    candidate_mode: bool,
    delay: Duration,
) -> ResultType<(usize, u64, u64)> {
    let mut control = WebRTCStream::new("", false, 10_000).await?;
    let mut host = WebRTCStream::new(control.local_endpoint(), false, 10_000).await?;
    control.set_remote_endpoint(host.local_endpoint()).await?;
    let mut host_ice = host.take_local_ice_rx().context("Host ICE channel")?;
    let mut control_ice = control.take_local_ice_rx().context("Control ICE channel")?;
    let ((host_candidate, host_addr), (control_candidate, control_addr)) =
        time::timeout(Duration::from_secs(5), async {
            tokio::try_join!(candidate(&mut host_ice), candidate(&mut control_ice))
        })
        .await??;
    let host_proxy = Arc::new(UdpSocket::bind((host_addr.ip(), 0)).await?);
    let control_proxy = Arc::new(UdpSocket::bind((control_addr.ip(), 0)).await?);
    let active = Arc::new(AtomicBool::new(false));
    let forward = proxy(
        host_proxy.clone(),
        control_proxy.clone(),
        control_addr,
        active.clone(),
        delay,
        true,
    );
    let reverse = proxy(
        control_proxy.clone(),
        host_proxy.clone(),
        host_addr,
        active.clone(),
        delay,
        false,
    );
    host.add_remote_ice_candidate(&rewrite(control_candidate, host_proxy.local_addr()?)?)
        .await?;
    control
        .add_remote_ice_candidate(&rewrite(host_candidate, control_proxy.local_addr()?)?)
        .await?;
    tokio::try_join!(host.wait_connected(10_000), control.wait_connected(10_000))?;
    // Match the authenticated transport prerequisite in production.
    host.set_key(Key([0; 32]));
    control.set_key(Key([0; 32]));
    let (receipt_rx, receipt_tx) = if candidate_mode {
        let (host, control) = tokio::try_join!(open(&mut host), open(&mut control))?;
        (Some(host), Some(send_receipts(control)))
    } else {
        (None, None)
    };
    active.store(true, Ordering::Relaxed);

    let start = Instant::now();
    let mut writer = host.clone();
    let mut input_writer = control.clone();
    let mut input_reader = host.clone();
    let inputs = tokio::spawn(async move {
        for i in 0..375 {
            time::sleep_until(start + Duration::from_millis(i * 8)).await;
            input_writer
                .send_bytes(Bytes::copy_from_slice(
                    &(start.elapsed().as_micros() as u64).to_le_bytes(),
                ))
                .await?;
        }
        input_writer.send_bytes(Bytes::new()).await
    });
    let input_ages = tokio::spawn(async move {
        let mut samples = Vec::new();
        loop {
            let packet = input_reader
                .next_timeout(15_000)
                .await
                .context("Input stream stalled")??;
            if packet.is_empty() {
                break;
            }
            let sent = u64::from_le_bytes(packet[..8].try_into()?);
            samples.push((start.elapsed().as_micros() as u64).saturating_sub(sent));
        }
        Ok::<_, hbb_common::anyhow::Error>(samples)
    });
    let video_ages = tokio::spawn(async move {
        let mut samples = Vec::new();
        loop {
            let packet = control
                .next_timeout(15_000)
                .await
                .context("Video stream stalled")??;
            if packet.is_empty() {
                break;
            }
            let scheduled = u64::from_le_bytes(packet[..8].try_into()?);
            samples.push((start.elapsed().as_micros() as u64).saturating_sub(scheduled));
            if let Some(receipts) = &receipt_tx {
                receipts.send_replace(u64::from_le_bytes(packet[8..16].try_into()?));
            }
        }
        Ok::<_, hbb_common::anyhow::Error>((control, samples))
    });
    let (queue, mut frames) = mpsc::channel::<(u64, usize, oneshot::Sender<()>)>(1);
    let output = tokio::spawn(async move {
        let mut window = Window::default();
        while let Some((scheduled, size, accepted)) = frames.recv().await {
            let mut packet = vec![0; size.max(16)];
            packet[..8].copy_from_slice(&scheduled.to_le_bytes());
            if let Some(channel) = &receipt_rx {
                while !window.can_send(size as u32) {
                    let receipt = window.receive(channel).await?;
                    window.confirm(receipt);
                }
                packet[8..16].copy_from_slice(&window.reserve(size as u32).to_le_bytes());
            }
            writer.send_bytes(Bytes::from(packet)).await?;
            let _ = accepted.send(());
        }
        writer.send_bytes(Bytes::new()).await
    });

    let mut frame = 0;
    while frame < sizes.len() {
        let scheduled = frame as u64 * 1_000_000 / 120;
        time::sleep_until(start + Duration::from_micros(scheduled)).await;
        let (sent, written) = oneshot::channel();
        queue
            .send((scheduled, sizes[frame], sent))
            .await
            .map_err(|_| anyhow!("Video writer stopped"))?;
        written.await?;
        frame = (frame + 1).max((start.elapsed().as_micros() * 120 / 1_000_000) as usize);
    }
    drop(queue);
    time::timeout(Duration::from_secs(30), output).await???;
    inputs.await??;
    let mut input_ages = input_ages.await??;
    let (control, mut video_ages) = video_ages.await??;
    control.close().await;
    host.close().await;
    for task in forward.into_iter().chain(reverse) {
        task.abort();
    }
    ensure!(
        input_ages.len() == 375 && !video_ages.is_empty(),
        "Missing samples"
    );
    Ok((
        video_ages.len(),
        percentile(&mut video_ages, 95),
        percentile(&mut input_ages, 99),
    ))
}

fn percentile(samples: &mut [u64], percent: usize) -> u64 {
    samples.sort_unstable();
    samples[(samples.len() * percent).div_ceil(100) - 1]
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires the HEVC packet-size trace and a local UDP proxy"]
async fn personal_video_receipts_proxy_measurement() -> ResultType<()> {
    let sizes = std::fs::read_to_string(std::env::var("RUSTDESK_WEAK_VIDEO_SIZES")?)?
        .lines()
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(
        sizes.len() == 360,
        "Expected 3 seconds of 120 fps packet sizes"
    );
    for delay in [0, 40] {
        let mut ages = [Vec::new(), Vec::new()];
        let mut inputs = [Vec::new(), Vec::new()];
        for candidate in [false, true, true, false, false, true] {
            let (count, forward, reverse) =
                measure(&sizes, candidate, Duration::from_millis(delay)).await?;
            println!("delay_ms={delay} candidate={candidate} frames={count} forward_p95_us={forward} reverse_p99_us={reverse}");
            ages[candidate as usize].push(forward);
            inputs[candidate as usize].push(reverse);
        }
        let before = percentile(&mut ages[0], 50);
        let after = percentile(&mut ages[1], 50);
        let input_before = percentile(&mut inputs[0], 50);
        let input_after = percentile(&mut inputs[1], 50);
        println!("summary delay_ms={delay} forward_us={before}->{after} input_us={input_before}->{input_after}");
        ensure!(after <= before / 2, "Forward P95 did not improve by 50%");
        ensure!(
            input_after <= input_before + 500,
            "Reverse input P99 regressed"
        );
    }
    Ok(())
}
