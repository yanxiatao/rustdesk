use super::LoginConfigHandler;
use crate::personal::stream_policy::{NetworkRoute, StreamPolicy, StreamSettings};
use base::message_proto::{Message, Misc, OptionMessage};
use hbb_common::{
    anyhow::Context,
    tokio::{self, sync::watch},
    ResultType, Stream,
};
use std::{
    net::IpAddr,
    sync::RwLock,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct MobileStream {
    route: Option<watch::Receiver<NetworkRoute>>,
    policy: StreamPolicy,
    traffic: Option<(Instant, u32, u32)>,
    applied: Option<StreamSettings>,
}

impl MobileStream {
    fn monitor_route(peer: &Stream) -> watch::Receiver<NetworkRoute> {
        let pc = match peer {
            Stream::WebRTC(pc) => Some(pc.clone()),
            _ => None,
        };
        let (sender, route) = watch::channel(NetworkRoute::MeteredOrUnknown);
        tokio::spawn(async move {
            loop {
                let selected = match &pc {
                    Some(pc) => pc.selected_candidate_addresses().await,
                    None => None,
                };
                let current = if pc.is_some() && selected.is_none() {
                    NetworkRoute::MeteredOrUnknown
                } else {
                    let hosts = selected.and_then(|(local, remote, both_host)| {
                        both_host.then_some((local, remote))
                    });
                    match tokio::task::spawn_blocking(move || android_route(hosts)).await {
                        Ok(Ok(route)) => route,
                        result => {
                            hbb_common::throttled_log!(
                                Duration::from_secs(30),
                                warn,
                                "Android stream route: {result:?}"
                            );
                            NetworkRoute::MeteredOrUnknown
                        }
                    }
                };
                sender.send_if_modified(|old| {
                    let changed = current != *old;
                    *old = current;
                    changed
                });
                tokio::select! {
                    _ = sender.closed() => return,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
            }
        });
        route
    }

    pub(super) fn settings(
        &mut self,
        config: &LoginConfigHandler,
        peer: &Stream,
    ) -> StreamSettings {
        let preference = config.get_option(crate::personal::DATA_SAVER_OPTION);
        if matches!(preference.as_str(), "Y" | "N") {
            if self.route.take().is_some() {
                self.policy = StreamPolicy::default();
                self.traffic = None;
            }
        } else {
            self.route.get_or_insert_with(|| Self::monitor_route(peer));
            self.update_route();
        }
        let limit = config
            .options
            .get("personal-bitrate-mbps")
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|mbps| (1..=500).contains(mbps))
            .map(|mbps| mbps * 1000);
        self.policy.settings(&preference, limit)
    }

    fn update_route(&mut self) {
        if let Some(route) = self.route.as_mut() {
            if route.has_changed().unwrap_or(false) {
                self.policy.set_route(*route.borrow_and_update());
                self.traffic = None;
            }
        }
    }

    pub(super) fn observe_traffic(&mut self, fps: u32, kbps: u32) {
        if self.route.is_some() {
            self.update_route();
            self.traffic = Some((Instant::now(), fps, kbps));
        }
    }

    pub(super) fn observe_delay(&mut self, delay_ms: u32) {
        if self.route.is_none() {
            return;
        }
        self.update_route();
        let (fps, kbps) = self
            .traffic
            .filter(|(at, _, _)| at.elapsed() <= Duration::from_secs(2))
            .map_or((0, 0), |(_, fps, kbps)| (fps, kbps));
        self.policy.observe_delay(delay_ms, fps, kbps);
    }

    pub(super) async fn apply(
        &mut self,
        config: &RwLock<LoginConfigHandler>,
        peer: &mut Stream,
        connected: bool,
    ) -> Option<&'static str> {
        let settings = {
            let mut config = config.write().unwrap();
            let settings = self.settings(&config, peer);
            config.personal_stream_settings = Some(settings);
            settings
        };
        if connected && self.applied != Some(settings) {
            let mut option = OptionMessage::new();
            settings.write_option(&mut option);
            let mut misc = Misc::new();
            misc.set_option(option);
            let mut message = Message::new();
            message.set_misc(misc);
            match peer.send(&message).await {
                Ok(()) => self.applied = Some(settings),
                Err(error) => hbb_common::throttled_log!(
                    Duration::from_secs(5),
                    warn,
                    "Sending mobile stream settings: {error}"
                ),
            }
        }
        self.applied.map(|s| {
            if s.high_bitrate {
                "lan"
            } else if s.save_data {
                "saver"
            } else {
                "normal"
            }
        })
    }
}

impl StreamSettings {
    pub(super) fn write_option(self, option: &mut OptionMessage) {
        option.personal_bitrate_kbps = Some(self.limit_kbps);
        option.personal_data_saver = Some(self.save_data);
        option.personal_lan_high_bitrate = Some(self.high_bitrate);
    }
}

fn android_route(hosts: Option<(IpAddr, IpAddr)>) -> ResultType<NetworkRoute> {
    fn bytes(ip: IpAddr) -> Vec<u8> {
        match ip {
            IpAddr::V4(ip) => ip.octets().to_vec(),
            IpAddr::V6(ip) => ip.octets().to_vec(),
        }
    }
    let (local, remote) = hosts.map(|(a, b)| (bytes(a), bytes(b))).unwrap_or_default();
    let value = scrap::android::ffi::personal_stream_route(&local, &remote)?;
    [
        NetworkRoute::MeteredOrUnknown,
        NetworkRoute::UnmeteredWan,
        NetworkRoute::Lan,
    ]
    .get(value as usize)
    .copied()
    .context("Invalid Android stream route")
}
