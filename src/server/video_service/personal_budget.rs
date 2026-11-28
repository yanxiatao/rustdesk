use std::{
    num::NonZeroU32,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct FrameByteBudget {
    bytes: u64,
}

impl FrameByteBudget {
    pub(super) fn charge(&mut self, bytes: u64) {
        self.bytes += bytes;
    }

    pub(super) fn remaining(
        &self,
        limit_kbps: Option<NonZeroU32>,
        started: Instant,
        now: Instant,
    ) -> Duration {
        let Some(limit) = limit_kbps else {
            return Duration::ZERO;
        };
        let nanos = (u128::from(self.bytes) * 8_000_000).div_ceil(u128::from(limit.get()));
        Duration::from_nanos(nanos.min(u128::from(u64::MAX)) as u64)
            .saturating_sub(now.saturating_duration_since(started))
    }
}

#[cfg(windows)]
#[derive(Default)]
pub(super) struct HighFpsPacer {
    scheduled: Option<(Instant, Duration)>,
}

#[cfg(windows)]
impl HighFpsPacer {
    pub(super) fn remaining(
        &mut self,
        started: Instant,
        finished: Instant,
        period: Duration,
    ) -> Duration {
        let deadline = self
            .scheduled
            .filter(|(last, previous)| *previous == period && started < *last + period)
            .map_or(started + period, |(last, _)| last + period);
        self.scheduled = Some((deadline.max(finished), period));
        deadline.saturating_duration_since(finished)
    }

    #[cfg(feature = "vram")]
    pub(super) fn remaining_on_phase(
        &mut self,
        started: Instant,
        finished: Instant,
        period: Duration,
    ) -> Duration {
        let mut deadline = self
            .scheduled
            .filter(|(_, previous)| *previous == period)
            .map_or(started + period, |(last, _)| last + period);
        if finished > deadline {
            // WGC returns the newest frame. Skip elapsed slots but retain the
            // phase so a slow encode does not delay every later frame.
            let late = finished - deadline;
            let remainder = Duration::from_nanos((late.as_nanos() % period.as_nanos()) as u64);
            deadline = finished - remainder;
        }
        self.scheduled = Some((deadline, period));
        deadline.saturating_duration_since(finished)
    }
}

#[cfg(all(windows, feature = "vram"))]
pub(super) fn wait_with_short_tail(deadline: Instant) -> Duration {
    const TAIL: Duration = Duration::from_micros(350);
    let sleep = deadline
        .saturating_duration_since(Instant::now())
        .saturating_sub(TAIL);
    if !sleep.is_zero() {
        std::thread::sleep(sleep);
    }
    let tail_started = Instant::now();
    let mut now = tail_started;
    while now < deadline {
        std::hint::spin_loop();
        now = Instant::now();
    }
    now.saturating_duration_since(tail_started)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charges_all_messages_and_waits_after_the_first_keyframe() {
        let mut budget = FrameByteBudget::default();
        let now = Instant::now();
        let kbps = NonZeroU32::new(1_000);
        budget.charge(60_000);
        budget.charge(2_500);
        assert_eq!(
            budget.remaining(kbps, now, now + Duration::from_millis(40)),
            Duration::from_millis(460)
        );
        assert_eq!(
            budget.remaining(kbps, now, now + Duration::from_secs(1)),
            Duration::ZERO
        );
    }

    #[test]
    fn immediately_uses_the_new_budget_and_stops_pacing_when_disabled() {
        let mut budget = FrameByteBudget::default();
        let now = Instant::now();
        budget.charge(1_000);
        assert_eq!(
            budget.remaining(NonZeroU32::new(2_000), now, now),
            Duration::from_millis(4)
        );
        assert_eq!(
            budget.remaining(NonZeroU32::new(4_000), now, now),
            Duration::from_millis(2)
        );
        assert_eq!(budget.remaining(None, now, now), Duration::ZERO);
    }

    #[cfg(windows)]
    #[test]
    fn high_fps_pacing_preserves_phase_and_skips_missed_deadlines() {
        let mut pacer = HighFpsPacer::default();
        let start = Instant::now();
        let period = Duration::from_nanos(2_083_333);
        let work = Duration::from_micros(500);
        let scheduler_delay = Duration::from_micros(100);
        assert_eq!(pacer.remaining(start, start + work, period), period - work);
        let late_start = start + period + scheduler_delay;
        assert_eq!(
            pacer.remaining(late_start, late_start + work, period),
            period - work - scheduler_delay
        );
        let missed = start + period * 4;
        assert_eq!(
            pacer.remaining(start + period * 2, missed, period),
            Duration::ZERO
        );
        assert_eq!(
            pacer.remaining(missed, missed + work, period),
            period - work
        );
    }

    #[cfg(all(windows, feature = "vram"))]
    #[test]
    fn wgc_pacing_retains_phase_after_overrun_and_skips_elapsed_periods() {
        let mut pacer = HighFpsPacer::default();
        let start = Instant::now();
        let period = Duration::from_micros(2_000);
        let work = Duration::from_micros(1_500);
        let late = Duration::from_micros(100);
        assert_eq!(
            pacer.remaining_on_phase(start, start + period + late, period),
            Duration::ZERO
        );
        let next = start + period + late;
        assert_eq!(
            pacer.remaining_on_phase(next, next + work, period),
            period - late - work
        );
        let blocked = start + period * 2;
        let recovered = start + period * 7 + late;
        assert_eq!(
            pacer.remaining_on_phase(blocked, recovered, period),
            Duration::ZERO
        );
        assert_eq!(
            pacer.remaining_on_phase(recovered, recovered + work, period),
            period - late - work
        );
        let changed = period * 2;
        let now = recovered + period;
        assert_eq!(
            pacer.remaining_on_phase(now, now + work, changed),
            changed - work
        );
    }
}
