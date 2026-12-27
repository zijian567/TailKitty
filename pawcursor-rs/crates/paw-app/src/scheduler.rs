//! Tiered native frame-rate scheduler (RFC v2.1 Section 1.1 & Clause F5).
//!
//! - Active chase / clicks / gestures / VFX -> Display native refresh (`30–360 Hz`, `P2-R9-03`)
//! - Stationary Sit / Idle / LieDown -> `20 Hz` (within RFC `15–30 Hz`)
//! - Deep Sleep (`ClipId::Sleep`, no active transients) -> `12 Hz` (within RFC `10–15 Hz`, preserves breathing & ear twitches)
//! - Paused / Screen Locked / Display Asleep -> `0 Hz` (immediately hides overlays & releases buffers!)

use paw_core::types::ClipId;
use std::time::Duration;

pub const IDLE_SIT_HZ: u32 = 20;
pub const DEEP_SLEEP_HZ: u32 = 12;
pub const MAX_ACTIVE_REFRESH_HZ: u32 = 360;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameTier {
    /// 0 Hz — paused, screen locked, or display/system asleep. Overlays hidden, buffers released.
    Stopped,
    /// 12 Hz — deep sleep breathing & gentle dream ear twitching.
    DeepSleep,
    /// 20 Hz — stationary sitting / standing idle without transient VFX.
    IdleSit,
    /// Active display refresh (60–120 Hz) — chasing, paw strikes, vocals, ripples, scroll, gestures.
    Active,
}

#[derive(Debug, Clone, Copy)]
pub struct SchedulerInput {
    pub paused: bool,
    pub screen_locked: bool,
    pub display_asleep: bool,
    pub active_clip: ClipId,
    pub has_active_ripples: bool,
    pub has_speech_bubble: bool,
    pub has_target_dot: bool,
    pub is_grabbing: bool,
    pub pet_speed_px_s: f64,
    pub recent_input_age_sec: f64,
    pub display_refresh_hz: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct FrameScheduler {
    current_tier: FrameTier,
    display_hz: u32,
}

impl FrameScheduler {
    pub fn new(display_refresh_hz: u32) -> Self {
        Self {
            current_tier: FrameTier::Active,
            display_hz: display_refresh_hz.clamp(30, MAX_ACTIVE_REFRESH_HZ),
        }
    }

    #[cfg(test)]
    pub fn current_tier(&self) -> FrameTier {
        self.current_tier
    }

    /// Evaluates the next frame tier and returns `(tier, target_hz, entered_stopped)`.
    /// When `entered_stopped == true`, callers MUST hide overlay windows, release idle backing
    /// buffers, and release any active audio stream immediately!
    pub fn evaluate(&mut self, input: SchedulerInput) -> (FrameTier, u32, bool) {
        self.display_hz = input.display_refresh_hz.clamp(30, MAX_ACTIVE_REFRESH_HZ);
        let prev = self.current_tier;

        let next = if input.paused || input.screen_locked || input.display_asleep {
            FrameTier::Stopped
        } else if input.has_active_ripples
            || input.has_speech_bubble
            || input.has_target_dot
            || input.is_grabbing
            || input.pet_speed_px_s > 4.0
            || input.recent_input_age_sec < 0.35
        {
            FrameTier::Active
        } else {
            match input.active_clip {
                ClipId::Sleep => FrameTier::DeepSleep,
                ClipId::Idle | ClipId::Sit | ClipId::LieDown | ClipId::Loading => {
                    FrameTier::IdleSit
                }
                _ => FrameTier::Active,
            }
        };

        self.current_tier = next;
        let hz = match next {
            FrameTier::Stopped => 0,
            FrameTier::DeepSleep => DEEP_SLEEP_HZ,
            FrameTier::IdleSit => IDLE_SIT_HZ,
            FrameTier::Active => self.display_hz,
        };
        let entered_stopped = next == FrameTier::Stopped && prev != FrameTier::Stopped;
        (next, hz, entered_stopped)
    }

    pub fn frame_interval(&self) -> Option<Duration> {
        match self.current_tier {
            FrameTier::Stopped => None,
            FrameTier::DeepSleep => Some(Duration::from_secs_f64(1.0 / (DEEP_SLEEP_HZ as f64))),
            FrameTier::IdleSit => Some(Duration::from_secs_f64(1.0 / (IDLE_SIT_HZ as f64))),
            FrameTier::Active => Some(Duration::from_secs_f64(1.0 / (self.display_hz as f64))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_input() -> SchedulerInput {
        SchedulerInput {
            paused: false,
            screen_locked: false,
            display_asleep: false,
            active_clip: ClipId::Run,
            has_active_ripples: false,
            has_speech_bubble: false,
            has_target_dot: false,
            is_grabbing: false,
            pet_speed_px_s: 240.0,
            recent_input_age_sec: 0.01,
            display_refresh_hz: 120,
        }
    }

    #[test]
    fn scheduler_transitions_across_active_idle_sleep_and_zero_hz_stopped() {
        let mut sched = FrameScheduler::new(120);

        // Active chase -> 120Hz (and P2-R9-03: 144Hz / 240Hz displays receive native refresh!)
        let (tier, hz, stopped) = sched.evaluate(base_input());
        assert_eq!(tier, FrameTier::Active);
        assert_eq!(hz, 120);
        assert!(!stopped);

        for high_hz in [144u32, 165, 240] {
            let mut hi = base_input();
            hi.display_refresh_hz = high_hz;
            let (htier, hhz, _) = sched.evaluate(hi);
            assert_eq!(htier, FrameTier::Active);
            assert_eq!(hhz, high_hz, "P2-R9-03: {high_hz}Hz display must not be capped at 120Hz!");
        }

        // Stationary Sit after input settles -> 20Hz
        let mut sit = base_input();
        sit.active_clip = ClipId::Sit;
        sit.pet_speed_px_s = 0.0;
        sit.recent_input_age_sec = 1.0;
        let (tier, hz, stopped) = sched.evaluate(sit);
        assert_eq!(tier, FrameTier::IdleSit);
        assert_eq!(hz, 20);
        assert!(!stopped);

        // Deep sleep -> 12Hz
        let mut sleep = sit;
        sleep.active_clip = ClipId::Sleep;
        let (tier, hz, _) = sched.evaluate(sleep);
        assert_eq!(tier, FrameTier::DeepSleep);
        assert_eq!(hz, 12);

        // Transient ripple during sleep wakes frame cadence immediately to 120Hz
        let mut ripple = sleep;
        ripple.has_active_ripples = true;
        let (tier, hz, _) = sched.evaluate(ripple);
        assert_eq!(tier, FrameTier::Active);
        assert_eq!(hz, 120);

        // Pause -> 0Hz + entered_stopped=true ONCE
        let mut paused = base_input();
        paused.paused = true;
        let (tier, hz, entered) = sched.evaluate(paused);
        assert_eq!(tier, FrameTier::Stopped);
        assert_eq!(hz, 0);
        assert!(entered);
        assert!(sched.frame_interval().is_none());

        // Subsequent poll while still paused -> entered_stopped=false
        let (_, hz2, entered2) = sched.evaluate(paused);
        assert_eq!(hz2, 0);
        assert!(!entered2);

        // Screen lock also forces 0Hz
        let _ = sched.evaluate(base_input());
        let mut locked = base_input();
        locked.screen_locked = true;
        let (tier, hz, entered) = sched.evaluate(locked);
        assert_eq!(tier, FrameTier::Stopped);
        assert_eq!(sched.current_tier(), FrameTier::Stopped);
        assert_eq!(hz, 0);
        assert!(entered);
    }
}
