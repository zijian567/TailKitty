//! One absolute cadence for the desktop, sustained chase and smoke runner.
//! An overrun skips elapsed slots rather than submitting a burst to catch up.
use super::{advance_frame_deadline_ns, count_terminal_missed_deadlines_ns};
use mach2::mach_time::{mach_absolute_time, mach_timebase_info, mach_wait_until};
use std::time::{Duration, Instant};

// AppKit's last display update and the Mach clock share an uptime base.
// Use the phase only on displays with a whole number of refreshes per tick.
#[derive(Clone, Copy, serde::Serialize)]
pub(super) struct DisplayPhase {
    last_update_secs: f64,
    period_secs: f64,
}

impl DisplayPhase {
    // Leave time for cursor polling, rasterization and the Core Animation
    // transaction before the next high-refresh display boundary.
    const LEAD: f64 = 0.005;

    pub(super) fn new(last: f64, period: f64, now: f64) -> Option<Self> {
        if !last.is_finite()
            || last <= 0.
            || !(0.0..=0.1).contains(&(now - last))
            || !(1.0 / 360.0..=1.0 / 110.0).contains(&period)
        {
            return None;
        }
        let multiple = (1. / 60.) / period;
        if (multiple - multiple.round()).abs() > 0.0001 {
            return None;
        }
        Some(Self {
            last_update_secs: last,
            period_secs: period,
        })
    }

    fn adjustment_ns(self, desired: f64) -> i64 {
        let phase = (desired + Self::LEAD - self.last_update_secs).rem_euclid(self.period_secs);
        let shift = if phase <= self.period_secs / 2. {
            -phase
        } else {
            self.period_secs - phase
        };
        (shift * 1e9).round() as i64
    }
}

pub(super) struct FrameClock {
    origin: Instant,
    origin_ticks: u64,
    ratio: mach_timebase_info,
    interval_ns: u64,
    baseline_ns: u64,
}

impl FrameClock {
    pub(super) fn new() -> Self {
        let mut ratio = mach_timebase_info::default();
        // SAFETY: mach_timebase_info writes to the supplied, initialized stack value.
        // Use the portable timer below if the OS cannot supply a timebase.
        if unsafe { mach_timebase_info(&mut ratio) } != 0 {
            ratio = mach_timebase_info::default();
        }
        let origin = Instant::now();
        Self {
            origin,
            // SAFETY: the monotonic clock takes no arguments and owns no resources.
            origin_ticks: unsafe { mach_absolute_time() },
            ratio,
            interval_ns: 0,
            baseline_ns: 0,
        }
    }

    pub(super) fn origin(&self) -> Instant {
        self.origin
    }

    /// Time spent waiting past the scheduled start, measured on the same
    /// absolute grid as wait(). A tier change starts a new grid.
    pub(super) fn wake_delay_us(&self, start: Instant, interval: Duration) -> f64 {
        if self.interval_ns != interval.as_nanos() as u64 {
            return 0.;
        }
        start
            .saturating_duration_since(self.origin)
            .saturating_sub(Duration::from_nanos(self.baseline_ns))
            .as_secs_f64()
            * 1e6
    }

    pub(super) fn terminal_misses(&self, elapsed: Duration) -> u64 {
        if self.interval_ns == 0 {
            return 0;
        }
        count_terminal_missed_deadlines_ns(
            self.baseline_ns,
            elapsed.as_nanos() as u64,
            self.interval_ns,
        )
    }

    pub(super) fn wait(
        &mut self,
        frame_start: Instant,
        interval: Duration,
        alignment: Option<DisplayPhase>,
        service_events: impl FnOnce(Duration),
    ) -> u64 {
        let iv = interval.as_nanos() as u64;
        if self.interval_ns != iv {
            // Do not inherit a previous display or idle/sleep deadline on a tier change.
            self.baseline_ns = frame_start
                .saturating_duration_since(self.origin)
                .as_nanos() as u64;
            self.interval_ns = iv;
        }
        let (mut next, mut delay, missed) = advance_frame_deadline_ns(
            self.baseline_ns,
            self.origin.elapsed().as_nanos() as u64,
            iv,
        );
        // Only the transition into a new active epoch selects a phase.
        // Never rebase an overrun, and do not steer the grid every tick.
        let tracking = interval == Duration::from_secs_f64(1.0 / 60.);
        let valid_clock = self.ratio.numer != 0 && self.ratio.denom != 0;
        if let Some(phase) = alignment.filter(|_| missed == 0 && tracking && valid_clock) {
            let desired = (self.origin_ticks as f64 * f64::from(self.ratio.numer)
                / f64::from(self.ratio.denom)
                + next as f64)
                * 1e-9;
            let shift = phase.adjustment_ns(desired);
            if delay.saturating_add_signed(shift) > 0 {
                next = next.saturating_add_signed(shift);
                delay = delay.saturating_add_signed(shift);
            }
        }
        self.baseline_ns = next;
        if delay != 0 {
            // Keep the original deadline and phase even if the application
            // run loop returns late. Any oversleep reduces the next budget.
            service_events(Duration::from_nanos(delay));
            if valid_clock {
                let at = |ns: u64| {
                    let ticks = (u128::from(ns) * u128::from(self.ratio.denom))
                        .div_ceil(u128::from(self.ratio.numer));
                    self.origin_ticks.saturating_add(ticks as u64)
                };
                // Limit timer coalescing in the last part of an active tick.
                // Both waits sleep on the same absolute clock. No spinning,
                // and no extra wakeup in idle, sleep or stopped tiers.
                if tracking {
                    let first = next.saturating_sub(1_200_000);
                    if self.origin.elapsed().as_nanos() < u128::from(first) {
                        // SAFETY: the computed absolute Mach deadline is valid.
                        unsafe {
                            mach_wait_until(at(first));
                        }
                    }
                }
                // SAFETY: an absolute Mach timestamp on the origin_ticks clock.
                if unsafe { mach_wait_until(at(next)) } == 0 {
                    return missed;
                }
            }
            std::thread::sleep(Duration::from_nanos(next).saturating_sub(self.origin.elapsed()));
        }
        missed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_selects_the_nearest_refresh_once_without_moving_the_tick_rate() {
        let period = 1.0 / 120.;
        let phase = DisplayPhase::new(10., period, 10.006).unwrap();
        for i in -50..=50 {
            let nominal = 10. + f64::from(i) / 1_000.;
            let shift = phase.adjustment_ns(nominal) as f64 * 1e-9;
            assert!(shift.abs() <= period / 2. + 1e-9);
            let refresh = (nominal + shift + DisplayPhase::LEAD - 10.) / period;
            assert!((refresh.round() - refresh).abs() < 1e-6);
        }
    }

    #[test]
    fn unsuitable_or_stale_displays_fall_back_to_the_absolute_clock() {
        for hz in [0., 60., 119.88, 144., 165., f64::NAN] {
            assert!(DisplayPhase::new(100., 1. / hz, 100.01).is_none());
        }
        for last in [0., 99., 101., f64::NAN] {
            assert!(DisplayPhase::new(last, 1. / 120., 100.).is_none());
        }
        assert!(DisplayPhase::new(100., 1. / 240., 100.01).is_some());
    }

    #[test]
    fn late_event_processing_does_not_shift_the_grid_or_forgive_a_missed_tick() {
        let mut clock = FrameClock::new();
        let interval = Duration::from_millis(16);
        let start = clock.origin();
        clock.interval_ns = interval.as_nanos() as u64;
        clock.baseline_ns = clock.interval_ns;

        // A source that takes until 35 ms leaves the next tick 19 ms late.
        let late = start + Duration::from_millis(35);
        assert_eq!(clock.wake_delay_us(late, interval), 19_000.);
        assert_eq!(clock.terminal_misses(late - start), 1);
        let (next, delay, missed) =
            advance_frame_deadline_ns(clock.baseline_ns, 36_000_000, clock.interval_ns);
        assert_eq!((next, delay, missed), (32_000_000, 0, 1));
        assert_eq!(clock.wake_delay_us(late, Duration::from_millis(80)), 0.);
    }
}
