#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NetworkRoute {
    Lan,
    UnmeteredWan,
    #[default]
    MeteredOrUnknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum LinkHealth {
    #[default]
    Unproven,
    Healthy,
    Congested,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StreamSettings {
    pub save_data: bool,
    pub limit_kbps: u32,
    pub high_bitrate: bool,
}

#[derive(Default)]
pub(crate) struct StreamPolicy {
    route: NetworkRoute,
    health: LinkHealth,
    good_samples: u8,
    slow_samples: u8,
}

impl StreamPolicy {
    pub fn set_route(&mut self, route: NetworkRoute) {
        if route != self.route {
            *self = Self {
                route,
                ..Default::default()
            };
        }
    }

    pub fn observe_delay(&mut self, delay_ms: u32, received_fps: u32, video_kbps: u32) {
        if delay_ms == 0 {
            return;
        }
        if delay_ms >= 150 {
            self.good_samples = 0;
            self.slow_samples = (self.slow_samples + 1).min(3);
            if self.slow_samples == 3 {
                self.health = LinkHealth::Congested;
            }
            return;
        }
        self.slow_samples = 0;
        // A static desktop produces small, timely probes even on a very slow link.
        if delay_ms <= 80 && received_fps >= 12 && video_kbps >= 1_200 {
            self.good_samples = (self.good_samples + 1).min(8);
            if self.good_samples == 8 {
                self.health = LinkHealth::Healthy;
            }
        } else {
            self.good_samples = 0;
        }
    }

    pub fn settings(&self, preference: &str, user_limit_kbps: Option<u32>) -> StreamSettings {
        const SAVER_KBPS: u32 = 8_000;
        if preference == "Y" || preference == "N" {
            let save_data = preference == "Y";
            return StreamSettings {
                save_data,
                limit_kbps: user_limit_kbps.unwrap_or(if save_data { SAVER_KBPS } else { 0 }),
                high_bitrate: false,
            };
        }
        let save_data = user_limit_kbps.is_some_and(|limit| limit <= SAVER_KBPS)
            || match self.route {
                NetworkRoute::Lan => self.health == LinkHealth::Congested,
                NetworkRoute::UnmeteredWan => self.health != LinkHealth::Healthy,
                NetworkRoute::MeteredOrUnknown => true,
            };
        let limit_kbps = if save_data {
            let cap = if self.health == LinkHealth::Congested {
                4_000
            } else {
                SAVER_KBPS
            };
            user_limit_kbps.unwrap_or(cap).min(cap)
        } else {
            user_limit_kbps.unwrap_or(0)
        };
        StreamSettings {
            save_data,
            limit_kbps,
            high_bitrate: self.route == NetworkRoute::Lan && !save_data,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_saves_after_sustained_delay_and_recovers_under_video_load() {
        let mut policy = StreamPolicy::default();
        policy.set_route(NetworkRoute::Lan);
        assert!(policy.settings("", None).high_bitrate);
        for ms in [180, 190, 15, 175, 160] {
            policy.observe_delay(ms, 60, 8_000);
            assert!(policy.settings("", None).high_bitrate);
        }
        policy.observe_delay(160, 24, 2_000);
        assert_eq!(policy.settings("", None).limit_kbps, 4_000);
        for _ in 0..10 {
            policy.observe_delay(10, 1, 80);
        }
        assert!(policy.settings("", None).save_data);
        for _ in 0..8 {
            policy.observe_delay(15, 28, 2_000);
        }
        assert!(policy.settings("", None).high_bitrate);
    }

    #[test]
    fn changing_routes_forgets_capacity_and_never_boosts_a_wan() {
        let mut policy = StreamPolicy::default();
        policy.set_route(NetworkRoute::UnmeteredWan);
        assert_eq!(policy.settings("", None).limit_kbps, 8_000);
        for _ in 0..8 {
            policy.set_route(NetworkRoute::UnmeteredWan);
            policy.observe_delay(40, 30, 3_000);
        }
        assert_eq!(
            policy.settings("", None),
            StreamSettings {
                save_data: false,
                limit_kbps: 0,
                high_bitrate: false
            }
        );
        policy.set_route(NetworkRoute::MeteredOrUnknown);
        for _ in 0..8 {
            policy.observe_delay(20, 60, 5_000);
        }
        assert!(policy.settings("", None).save_data);
        policy.set_route(NetworkRoute::UnmeteredWan);
        assert_eq!(policy.settings("", Some(2_000)).limit_kbps, 2_000);
    }

    #[test]
    fn manual_settings_take_effect_across_network_changes_and_preserve_limits() {
        let mut policy = StreamPolicy::default();
        for route in [NetworkRoute::Lan, NetworkRoute::MeteredOrUnknown] {
            policy.set_route(route);
            assert_eq!(
                policy.settings("Y", None),
                StreamSettings {
                    save_data: true,
                    limit_kbps: 8_000,
                    high_bitrate: false
                }
            );
            assert_eq!(
                policy.settings("N", Some(3_000)),
                StreamSettings {
                    save_data: false,
                    limit_kbps: 3_000,
                    high_bitrate: false
                }
            );
        }
        policy.set_route(NetworkRoute::Lan);
        assert_eq!(policy.settings("", Some(12_000)).limit_kbps, 12_000);
        let capped = policy.settings("", Some(3_000));
        assert!(capped.save_data && !capped.high_bitrate);
        assert_eq!(capped.limit_kbps, 3_000);
    }
}
