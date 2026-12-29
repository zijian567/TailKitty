//! AppKit posts control changes and sounds. One owner thread creates and
//! destroys both the CoreAudio stream and the serial-queue device watcher.
//! Only the owner talks to AudioEngine's SPSC producer.
use crate::dsp::SoundSwitches;
use crate::engine::Playback;
use crate::{AudioEngine, AudioTelemetry};
use paw_core::types::PetSettings;
use paw_core::controller::{SoundEvent, SoundGroup};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const CAPACITY: usize = 128;

/// A mute or pause may arrive inside a slow build_output_stream or play.
/// Silence that generation at the last possible point in the audio callback.
/// Resuming always uses a fresh gate, even before the old stream is dropped.
#[derive(Default, Clone)]
pub(crate) struct OutputGate(Arc<AtomicBool>);

impl OutputGate {
    pub(crate) fn silence_if_cancelled<T: Copy>(&self, data: &mut [T], silence: T) {
        if self.0.load(Ordering::Acquire) {
            data.fill(silence);
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MacAudioStatus {
    /// Set by the owner after the engine exists, before consuming any work.
    pub lazy_at_start: bool,
    pub watcher_registered: bool,
    pub stream_open: bool,
    pub trigger_acknowledged: bool,
    /// Trigger sequence within this stream. Restarts on a successful open.
    pub acknowledged_sequence: Option<u64>,
    pub telemetry: AudioTelemetry,
}

#[derive(Clone, Copy)]
enum Stop {
    Mute,
    Suspend,
}

/// Only sound events consume bounded queue space. Control edges always
/// get through, including mute followed by unmute during the same open.
struct Inbox {
    events: VecDeque<SoundEvent>,
    // While a device is opening, keep at most one fresh slider sample.
    preview: Option<(Instant, SoundEvent, u64)>,
    switches: SoundSwitches,
    enabled: bool,
    zero_volume: bool,
    suspended: bool,
    config: Option<(bool, f64)>,
    stop: Option<Stop>,
    device_changed: bool,
    shutdown: bool,
    gate: OutputGate,
    overflows: u64,
    status: MacAudioStatus,
}

impl Inbox {
    fn new(enabled: bool, volume: f64) -> Self {
        Self {
            events: VecDeque::with_capacity(CAPACITY),
            preview: None,
            switches: SoundSwitches::default(),
            enabled,
            zero_volume: volume <= 0.0,
            suspended: false,
            config: None,
            stop: None,
            device_changed: false,
            shutdown: false,
            gate: OutputGate::default(),
            overflows: 0,
            status: MacAudioStatus::default(),
        }
    }

    fn idle(&self) -> bool {
        self.events.is_empty()
            && self.preview.is_none()
            && self.config.is_none()
            && self.stop.is_none()
            && !self.device_changed
            && !self.shutdown
    }

    fn stop(&mut self, reason: Stop) {
        self.gate.0.store(true, Ordering::Release);
        self.gate = OutputGate::default();
        self.events.clear();
        self.preview = None;
        self.stop = Some(reason);
    }

    fn configure(&mut self, enabled: bool, volume: f64) {
        let zero_volume = volume <= 0.0;
        if (!enabled && self.enabled) || (zero_volume && !self.zero_volume) {
            self.stop(Stop::Mute);
        }
        self.enabled = enabled;
        self.zero_volume = zero_volume;
        self.config = Some((enabled, volume));
    }

    fn push(&mut self, event: SoundEvent) {
        if !self.enabled || self.zero_volume || self.suspended
            || self.switches.revision(event.kind()) & 1 != 0
        {
            return;
        }
        if self.events.len() < CAPACITY {
            self.events.push_back(event);
        } else {
            self.overflows += 1;
        }
    }
}

struct Shared {
    inbox: Mutex<Inbox>,
    wake: Condvar,
}

pub struct MacAudio {
    shared: Arc<Shared>,
    owner: Option<JoinHandle<()>>,
}

impl MacAudio {
    pub fn new(enabled: bool, volume: f64) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            inbox: Mutex::new(Inbox::new(enabled, volume)),
            wake: Condvar::new(),
        });
        let worker = shared.clone();
        let owner = thread::Builder::new()
            .name("paw-audio".into())
            .spawn(move || run(&worker, enabled, volume))?;
        Ok(Self {
            shared,
            owner: Some(owner),
        })
    }

    fn post(&self, change: impl FnOnce(&mut Inbox)) {
        change(&mut self.shared.inbox.lock().unwrap());
        self.shared.wake.notify_one();
    }

    pub fn trigger(&self, event: SoundEvent) {
        self.post(|inbox| inbox.push(event));
    }

    pub fn set_config(&self, enabled: bool, volume: f64) {
        self.post(|inbox| inbox.configure(enabled, volume));
    }

    pub fn apply_settings(&self, settings: &PetSettings) {
        self.preview(settings, None);
    }

    /// Publish the gain and optional sample together during AppKit slider tracking.
    pub fn preview(&self, settings: &PetSettings, event: Option<SoundEvent>) {
        self.post(|inbox| {
            let switched = inbox.switches.update(settings);
            inbox.events.retain(|event| {
                (!switched || event.kind().group() == SoundGroup::Interaction)
                    && settings.sound_is_enabled(event.kind())
            });
            inbox.configure(settings.sound_enabled, settings.volume);
            if settings.paused || inbox.suspended || inbox.zero_volume {
                inbox.preview = None;
                return;
            }
            if let Some(ev) = event {
                inbox.preview = Some((Instant::now(), ev, inbox.switches.revision(ev.kind())));
            }
            // A new mute or zero-gain edge cancels pending samples, even when
            // another switch was already off when the preview was requested.
            if inbox.preview.is_some_and(|(_, ev, revision)| {
                settings.sound_volume(ev.kind()) == 0.0
                    || revision != inbox.switches.revision(ev.kind())
            }) {
                inbox.preview = None;
            }
        });
    }

    pub fn notify_device_change(&self) {
        self.post(|inbox| inbox.device_changed = true);
    }

    pub fn release_for_suspend(&self) {
        self.post(|inbox| {
            inbox.suspended = true;
            inbox.stop(Stop::Suspend);
        });
    }

    pub fn resume(&self) {
        self.shared.inbox.lock().unwrap().suspended = false;
    }

    pub fn status(&self) -> MacAudioStatus {
        let inbox = self.shared.inbox.lock().unwrap();
        let mut status = inbox.status;
        status.telemetry.dropped_commands += inbox.overflows;
        status
    }
}

impl Drop for MacAudio {
    fn drop(&mut self) {
        self.post(|inbox| {
            inbox.stop(Stop::Suspend);
            inbox.shutdown = true;
        });
        // Join only at final shutdown, never on a frame, pause or hot swap.
        if let Some(owner) = self.owner.take() {
            let _ = owner.join();
        }
    }
}

fn run(shared: &Shared, enabled: bool, volume: f64) {
    let mut engine = AudioEngine::new(enabled, volume);
    engine.switches = shared.inbox.lock().unwrap().switches.clone();
    let lazy_at_start = !engine.is_stream_open() && engine.telemetry().open_attempts == 0;
    loop {
        // No mailbox lock during CoreAudio calls, callback processing or teardown.
        let acknowledged_sequence = engine.acknowledged_trigger();
        let status = MacAudioStatus {
            lazy_at_start,
            watcher_registered: engine.is_device_watcher_registered(),
            stream_open: engine.is_stream_open(),
            trigger_acknowledged: acknowledged_sequence.is_some(),
            acknowledged_sequence,
            telemetry: engine.telemetry(),
        };
        let mut inbox = shared.inbox.lock().unwrap();
        inbox.status = status;
        while inbox.idle() {
            if status.stream_open {
                // Process endpoint flags and the guarded silence timeout even
                // during an AppKit tracking loop. Closed streams need no timer.
                let wait = if status.trigger_acknowledged { 50 } else { 10 };
                let (guard, timeout) = shared
                    .wake
                    .wait_timeout(inbox, Duration::from_millis(wait))
                    .unwrap();
                inbox = guard;
                if timeout.timed_out() {
                    break;
                }
            } else {
                inbox = shared.wake.wait(inbox).unwrap();
            }
        }
        if inbox.shutdown {
            return;
        }
        let stop = inbox.stop.take();
        let device_changed = std::mem::take(&mut inbox.device_changed);
        let config = inbox.config.take();
        // Capture under the same lock as settings changes, before any blocking CoreAudio calls.
        let event = inbox.preview.take()
            .filter(|(posted, ..)| posted.elapsed() < Duration::from_millis(180))
            .map(|(_, ev, revision)| (ev, revision, Playback::Preview))
            .or_else(|| {
                inbox.events.pop_front().map(|ev| {
                    (ev, inbox.switches.revision(ev.kind()), Playback::Normal)
                })
            });
        engine.output_gate = inbox.gate.clone();
        drop(inbox);

        match stop {
            Some(Stop::Mute) => engine.set_config(false, 0.0),
            Some(Stop::Suspend) => engine.release_for_suspend(),
            None => {}
        }
        if let Some((enabled, volume)) = config {
            engine.set_config(enabled, volume);
        }
        if device_changed {
            engine.notify_device_change();
        }
        if let Some((event, revision, playback)) = event {
            // trigger polls invalidation before opening and queuing the sound.
            engine.trigger_at_revision(event, revision, playback);
        } else {
            engine.poll_lifecycle();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hold the consumer still, as if CoreAudio were blocked opening or
    // destroying a stream. Exercise the real posting API without hardware.
    fn pending_audio() -> MacAudio {
        MacAudio {
            shared: Arc::new(Shared {
                inbox: Mutex::new(Inbox::new(true, 0.5)),
                wake: Condvar::new(),
            }),
            owner: None,
        }
    }

    #[test]
    fn switching_pets_cancels_queued_voice_and_preview_but_keeps_interactions() {
        let audio = pending_audio();
        let mut settings = PetSettings::default();
        audio.apply_settings(&settings);
        audio.trigger(SoundEvent::Roll);
        audio.trigger(SoundEvent::Dizzy);
        audio.preview(&settings, Some(SoundEvent::Purr { duration_sec: 1.0 }));
        settings.switch_species(paw_core::species::ORANGE_CAT_ID);
        audio.apply_settings(&settings);
        let inbox = audio.shared.inbox.lock().unwrap();
        assert_eq!(inbox.events, [SoundEvent::Roll]);
        assert!(inbox.preview.is_none());
    }

    #[test]
    fn muting_a_group_during_device_reopen_keeps_only_the_other_groups_queue() {
        let audio = pending_audio();
        audio.notify_device_change();
        audio.trigger(SoundEvent::Roll);
        audio.trigger(SoundEvent::Dizzy);
        audio.trigger(SoundEvent::YarnDrop);
        audio.apply_settings(&PetSettings {
            character_sound_enabled: false,
            ..PetSettings::default()
        });
        audio.trigger(SoundEvent::Purr { duration_sec: 2.0 });
        audio.apply_settings(&PetSettings::default());
        audio.trigger(SoundEvent::Dizzy);
        {
            let inbox = audio.shared.inbox.lock().unwrap();
            assert!(inbox.stop.is_none());
            assert_eq!(inbox.events, [SoundEvent::Roll, SoundEvent::YarnDrop, SoundEvent::Dizzy]);
        }
        audio.apply_settings(&PetSettings {
            interaction_sound_enabled: false,
            ..PetSettings::default()
        });
        audio.trigger(SoundEvent::YarnRub);
        let inbox = audio.shared.inbox.lock().unwrap();
        assert!(inbox.device_changed);
        assert!(inbox.stop.is_none());
        assert_eq!(inbox.events, [SoundEvent::Dizzy]);
    }

    #[test]
    fn previews_coalesce_without_displacing_interactions_and_cannot_replay_after_mute() {
        let audio = pending_audio();
        let mut settings = PetSettings::default();
        audio.trigger(SoundEvent::Roll);
        for _ in 0..=CAPACITY {
            audio.preview(&settings, Some(SoundEvent::YarnDrop));
        }
        audio.preview(&settings, Some(SoundEvent::Dizzy));
        audio.apply_settings(&settings);
        {
            let inbox = audio.shared.inbox.lock().unwrap();
            assert_eq!(inbox.preview.map(|v| v.1), Some(SoundEvent::Dizzy));
            assert_eq!(inbox.events, [SoundEvent::Roll]);
            assert_eq!(inbox.overflows, 0);
        }
        settings.character_volume = 0.;
        audio.apply_settings(&settings);
        settings.character_volume = 1.;
        audio.apply_settings(&settings);
        assert!(audio.shared.inbox.lock().unwrap().preview.is_none());
        audio.preview(&settings, Some(SoundEvent::Dizzy));
        audio.release_for_suspend();
        audio.preview(&settings, Some(SoundEvent::Dizzy));
        audio.resume();
        assert!(audio.shared.inbox.lock().unwrap().preview.is_none());
    }

    #[test]
    fn muted_preview_does_not_reopen_the_normal_queue_and_honors_new_mute_edges() {
        let audio = pending_audio();
        let mut settings = PetSettings { sound_enabled: false, ..PetSettings::default() };
        audio.apply_settings(&settings);
        audio.preview(&settings, Some(SoundEvent::Roll));
        audio.trigger(SoundEvent::Roll);
        audio.trigger(SoundEvent::Dizzy);
        settings.volume = 0.27;
        audio.apply_settings(&settings);
        {
            let inbox = audio.shared.inbox.lock().unwrap();
            assert!(inbox.events.is_empty());
            assert!(!inbox.enabled);
            assert_eq!(inbox.preview.map(|v| v.1), Some(SoundEvent::Roll));
        }
        settings.interaction_sound_enabled = false;
        audio.apply_settings(&settings);
        assert!(audio.shared.inbox.lock().unwrap().preview.is_none());
        audio.preview(&settings, Some(SoundEvent::Roll));
        let gate = audio.shared.inbox.lock().unwrap().gate.clone();
        settings.volume = 0.;
        audio.apply_settings(&settings);
        assert!(gate.0.load(Ordering::Acquire));
        assert!(audio.shared.inbox.lock().unwrap().preview.is_none());
    }

    #[test]
    fn item_mute_removes_only_its_pending_events_and_never_cancels_a_sibling_preview() {
        use paw_core::controller::SoundKind;
        let audio = pending_audio();
        let mut s = PetSettings::default();
        for event in [SoundEvent::YarnRub, SoundEvent::Roll, SoundEvent::YarnDrop, SoundEvent::Dizzy] {
            audio.trigger(event);
        }
        audio.preview(&s, Some(SoundKind::Click.event()));
        s.sound_mut(SoundKind::Drag).enabled = false;
        s.sound_mut(SoundKind::Dizzy).volume = 0.;
        audio.apply_settings(&s);
        audio.trigger(SoundEvent::YarnDrop);
        audio.trigger(SoundEvent::Dizzy);
        audio.apply_settings(&PetSettings::default());
        let inbox = audio.shared.inbox.lock().unwrap();
        assert_eq!(inbox.events, [SoundEvent::Roll]);
        assert_eq!(inbox.preview.map(|v| v.1), Some(SoundKind::Click.event()));
    }

    #[test]
    fn manual_sounds_stay_in_order_during_reopen() {
        let audio = pending_audio();
        let meow = SoundEvent::Vocal {
            pitch_factor: 1.,
            quiet: false,
        };
        audio.notify_device_change();
        audio.trigger(meow);
        audio.trigger(SoundEvent::YarnDrop);
        audio.trigger(meow);
        let inbox = audio.shared.inbox.lock().unwrap();
        assert!(inbox.device_changed);
        assert_eq!(inbox.events, [meow, SoundEvent::YarnDrop, meow]);
    }

    #[test]
    fn pause_bypasses_a_full_queue_and_resume_cannot_replay_stale_sounds() {
        let audio = pending_audio();
        let opening = audio.shared.inbox.lock().unwrap().gate.clone();
        for _ in 0..=CAPACITY {
            audio.trigger(SoundEvent::Dizzy);
        }
        assert_eq!(audio.status().telemetry.dropped_commands, 1);
        audio.release_for_suspend();
        audio.trigger(SoundEvent::Roll);
        audio.resume();
        audio.trigger(SoundEvent::YarnRub);
        let inbox = audio.shared.inbox.lock().unwrap();
        assert!(matches!(inbox.stop, Some(Stop::Suspend)));
        assert_eq!(inbox.events, [SoundEvent::YarnRub]);
        assert!(opening.0.load(Ordering::Acquire));
        assert!(!inbox.gate.0.load(Ordering::Acquire));
    }

    #[test]
    fn rapid_unmute_cannot_revive_the_previous_callback() {
        for (enabled, volume) in [(true, 0.), (false, 0.75)] {
            let audio = pending_audio();
            let playing = audio.shared.inbox.lock().unwrap().gate.clone();
            audio.set_config(enabled, volume);
            audio.trigger(SoundEvent::Dizzy);
            audio.set_config(true, 0.5);
            let inbox = audio.shared.inbox.lock().unwrap();
            assert!(matches!(inbox.stop, Some(Stop::Mute)));
            assert_eq!(inbox.config, Some((true, 0.5)));
            assert!(inbox.events.is_empty());
            let mut floats = [0.6_f32; 32];
            let mut signed = [-123_i16; 32];
            let mut unsigned = [456_u16; 32];
            playing.silence_if_cancelled(&mut floats, 0.);
            playing.silence_if_cancelled(&mut signed, 0);
            playing.silence_if_cancelled(&mut unsigned, 32768);
            assert_eq!(floats, [0.; 32]);
            assert_eq!(signed, [0; 32]);
            assert_eq!(unsigned, [32768; 32]);
            let mut resumed = [0.6_f32; 32];
            inbox.gate.silence_if_cancelled(&mut resumed, 0.);
            assert_eq!(resumed, [0.6; 32]);
        }
    }
}
