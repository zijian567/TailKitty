//! Audio checkpoints for the native smoke run. Times are observed on the
//! normal frame cadence and include the worker's callback polling delay.
use paw_audio::{AudioTelemetry, MacAudio, MacAudioStatus};
use std::time::{Duration, Instant};

/// A real route change must come from macOS. Only send ordinary quiet sounds,
/// often enough to keep the 3 s silence timeout out of the measurement.
#[derive(Debug, Default, serde::Serialize)]
pub(super) struct LiveAudioProbe {
    trigger_times_ms: Vec<f64>,
    acknowledgements: Vec<CallbackAck>,
    watcher_registered: bool,
    open_failures: u64,
    dropped_commands: u64,
    device_change_drops: u64,
    stream_error_drops: u64,
    auto_reroutes: u64,
    xrun_notifications: u64,
}

#[derive(Debug, serde::Serialize)]
struct CallbackAck {
    observed_ms: f64,
    stream: u64,
    sequence: u64,
}

impl LiveAudioProbe {
    pub fn observe(&mut self, status: MacAudioStatus, elapsed_ms: f64) -> bool {
        let stats = status.telemetry;
        self.watcher_registered = status.watcher_registered;
        self.open_failures = stats.open_failures;
        self.dropped_commands = stats.dropped_commands;
        self.device_change_drops = stats.device_change_drops;
        self.stream_error_drops = stats.stream_error_drops;
        self.auto_reroutes = stats.auto_reroutes;
        self.xrun_notifications = stats.xrun_notifications;
        if let Some(sequence) = status.acknowledged_sequence {
            let stream = stats.open_successes;
            if !self
                .acknowledgements
                .last()
                .is_some_and(|ack| (ack.stream, ack.sequence) == (stream, sequence))
            {
                self.acknowledgements.push(CallbackAck {
                    observed_ms: elapsed_ms,
                    stream,
                    sequence,
                });
            }
        }
        if self
            .trigger_times_ms
            .last()
            .is_some_and(|&t| elapsed_ms < t + 1250.)
        {
            return false;
        }
        self.trigger_times_ms.push(elapsed_ms);
        true
    }
}

#[derive(Debug, serde::Serialize)]
pub(super) struct AudioProbe {
    switches: usize,
    min_interval_ms: f64,
    #[serde(skip)]
    pending: Option<AudioTelemetry>,
    pub cold_ack_ms: Option<f64>,
    pub request_times_ms: Vec<f64>,
    pub ack_times_ms: Vec<f64>,
    pub drops: u64,
}

impl AudioProbe {
    pub fn new(active_ms: u64) -> Self {
        // Leave time for a slower Bluetooth device on the shortest run.
        Self::with_interval(if active_ms >= 900 { 2 } else { 1 }, 150.)
    }

    pub fn sustained(seconds: u64) -> Self {
        // Keep the stream alive across requests, leaving time for each
        // replacement callback before asking for another invalidation.
        Self::with_interval((seconds / 2).max(1) as usize, 1800.)
    }

    fn with_interval(switches: usize, min_interval_ms: f64) -> Self {
        Self {
            switches,
            min_interval_ms,
            pending: None,
            cold_ack_ms: None,
            request_times_ms: Vec::with_capacity(switches),
            ack_times_ms: Vec::with_capacity(switches),
            drops: 0,
        }
    }

    /// Return true only to request a new invalidation. A stream that is
    /// merely open, or an old callback, cannot satisfy a pending request.
    pub fn observe(&mut self, status: MacAudioStatus, elapsed_ms: f64) -> bool {
        if !status.stream_open || !status.trigger_acknowledged {
            return false;
        }
        let now = status.telemetry;
        self.cold_ack_ms.get_or_insert(elapsed_ms);
        if let Some(before) = self.pending {
            if now.device_change_drops <= before.device_change_drops
                || now.open_successes <= before.open_successes
            {
                return false;
            }
            self.drops += now.device_change_drops - before.device_change_drops;
            self.ack_times_ms.push(elapsed_ms);
            self.pending = None;
        }
        if self.request_times_ms.len() == self.switches
            || self
                .ack_times_ms
                .last()
                .is_some_and(|&last| elapsed_ms < last + self.min_interval_ms)
        {
            return false;
        }
        self.pending = Some(now);
        self.request_times_ms.push(elapsed_ms);
        true
    }

    pub fn complete(&self) -> bool {
        self.ack_times_ms.len() == self.switches
    }
}

/// Outside frame measurements only. No extra ticks while checking that
/// Pause actually has a live stream to stop and Resume plays its first tap.
pub(super) fn wait_for_live_audio(audio: &MacAudio, phase: &str) -> Result<MacAudioStatus, String> {
    let start = Instant::now();
    loop {
        let status = audio.status();
        if status.stream_open && status.trigger_acknowledged {
            return Ok(status);
        }
        if start.elapsed() >= Duration::from_secs(1) {
            return Err(format!(
                "No audio callback acknowledgement {phase}: {status:?}"
            ));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_audio_counts_new_callbacks_even_if_the_sequence_restarts() {
        let mut live = LiveAudioProbe::default();
        let mut status = MacAudioStatus::default();
        assert!(live.observe(status, 0.));
        status.telemetry.open_successes = 1;
        status.acknowledged_sequence = Some(1);
        assert!(!live.observe(status, 34.));
        assert!(!live.observe(status, 510.));
        status.acknowledged_sequence = None;
        assert!(live.observe(status, 1250.));
        status.telemetry.open_successes = 2;
        status.acknowledged_sequence = Some(1);
        assert!(!live.observe(status, 1310.));
        assert_eq!(live.acknowledgements.len(), 2);
        assert_eq!(live.acknowledgements[1].stream, 2);
        assert_eq!(live.trigger_times_ms, [0., 1250.]);
    }

    #[test]
    fn switches_require_distinct_drops_opens_and_callback_acks() {
        let mut probe = AudioProbe::new(900);
        let mut status = MacAudioStatus::default();
        assert!(!probe.observe(status, 0.));
        status.stream_open = true;
        status.telemetry.open_successes = 1;
        assert!(!probe.observe(status, 10.));
        status.trigger_acknowledged = true;
        assert!(probe.observe(status, 20.));
        assert!(!probe.observe(status, 30.));
        status.telemetry.device_change_drops = 1;
        assert!(!probe.observe(status, 40.));
        status.telemetry.open_successes = 2;
        status.trigger_acknowledged = false;
        assert!(!probe.observe(status, 50.));
        status.trigger_acknowledged = true;
        assert!(!probe.observe(status, 60.));
        assert!(!probe.complete());
        assert!(probe.observe(status, 250.));
        status.telemetry.open_successes = 3;
        assert!(!probe.observe(status, 270.));
        assert!(!probe.complete());
        status.telemetry.device_change_drops = 2;
        assert!(!probe.observe(status, 280.));
        assert!(probe.complete());
        assert_eq!(probe.request_times_ms, [20., 250.]);
        assert_eq!(probe.ack_times_ms, [60., 280.]);
    }
}
