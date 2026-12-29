//! Lock-free `cpal 0.18` + `rtrb` real-time audio engine (M4 Round 2 hardened):
//! - **P0-02**: CoreAudio default-output watcher uses `AudioObjectAddPropertyListenerBlock` on a
//!   dedicated serial GCD queue, fenced by `dispatch_sync_f` before teardown, and retains context
//!   if detachment fails — mathematically eliminating callback use-after-free. If listener
//!   registration fails, falls back cleanly to throttled CoreAudio `AudioDeviceID` polling!
//! - **P1-01**: Bounded command drain per real-time callback (`MAX_CMDS_PER_CALLBACK = 32`) via
//!   shared `process_audio_callback_{f32,i16,u16}` helpers tested end-to-end with `CountingAlloc`.
//! - **P1-02**: Coherent packed `(active_voices, silent_samples)` atomic + monotonic callback-acked
//!   trigger sequence (`acked_seq < enqueued_seq` blocks silence auto-drop, eliminating queued-sound race).
//! - **P1-03 & P1-04**: `cpal 0.18` fixes both macOS CFString leaks and WASAPI handle leaks; compares
//!   unique endpoint `cpal::DeviceId`s (never friendly names), applies 500ms backoff on BOTH open
//!   failures and stream errors, and separates telemetry counters cleanly.
//! - **P2-03**: Equilibrium-accurate `U16` (`32768`) conversion + supported-config format negotiation.

use crate::dsp::{AudioCommand, SoundSwitches, SynthEngine, DEFAULT_SILENCE_RELEASE_SEC};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
#[cfg(not(target_os = "macos"))]
use cpal::DeviceId;
use cpal::{Device, ErrorKind, SampleFormat, Stream, StreamConfig, SupportedStreamConfig};
use paw_core::controller::SoundEvent;
use paw_core::types::PetSettings;
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Hard per-callback command drain bound so concurrent producer refills can never starve RT audio (P1-01).
pub const MAX_CMDS_PER_CALLBACK: usize = 32;

/// Single-atomic 64-bit real-time snapshot (`P1-R2-02`):
/// - bits `32..64`: `acked_seq` (lower 32 bits, wrapping-safe)
/// - bits `26..32`: `active_voices` (`0..=63`, capped at 63, 24 normal voices plus 1 preview)
/// - bits `0..26`:  `silent_samples` (`0..=67_108_863` = `>1,398 s` at 48 kHz, saturated)
///
/// Packing all three into ONE `AtomicU64` makes cross-atomic tearing (reading stale 3s silence
/// alongside a newer `acked_seq`) mathematically impossible under any CPU memory ordering!
const SILENT_MASK_26: u64 = (1u64 << 26) - 1;
const VOICES_MASK_6: u64 = (1u64 << 6) - 1;

#[inline]
pub fn pack_rt_state(acked_seq: u64, active_voices: usize, silent_samples: u64) -> u64 {
    let seq32 = (acked_seq as u32) as u64;
    let voices6 = (active_voices.min(VOICES_MASK_6 as usize)) as u64;
    let silent26 = silent_samples.min(SILENT_MASK_26);
    (seq32 << 32) | (voices6 << 26) | silent26
}

#[inline]
pub fn unpack_rt_state(packed: u64) -> (u32, usize, u64) {
    let acked_seq32 = (packed >> 32) as u32;
    let voices = ((packed >> 26) & VOICES_MASK_6) as usize;
    let silent = packed & SILENT_MASK_26;
    (acked_seq32, voices, silent)
}

/// Wrapping-safe sequence comparison (`acked` has reached or passed `enqueued`).
#[inline]
pub fn seq32_has_acked(acked32: u32, enqueued: u64) -> bool {
    let enq32 = enqueued as u32;
    (acked32.wrapping_sub(enq32) as i32) >= 0
}

/// Classification of `cpal::ErrorKind` stream callback notifications (`P1-R2-04`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamErrorAction {
    /// Recoverable overload/realtime hint (`Xrun`, `RealtimeDenied`): count only, NEVER drop stream.
    IgnoreRecoverable,
    /// Backend automatically rerouted default output (`DeviceChanged`): count only, stream stays live.
    AutoRerouted,
    /// Active endpoint disappeared or invalidated (`DeviceNotAvailable`, `StreamInvalidated`):
    /// drop stream immediately with zero error backoff so next sound reopens on new default device.
    DropForDeviceChange,
    /// Fatal stream error: drop stream and apply 500 ms reopen backoff.
    DropFatalWithBackoff,
}

pub fn classify_stream_error(kind: ErrorKind) -> StreamErrorAction {
    match kind {
        ErrorKind::Xrun | ErrorKind::RealtimeDenied => StreamErrorAction::IgnoreRecoverable,
        ErrorKind::DeviceChanged => StreamErrorAction::AutoRerouted,
        ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated => {
            StreamErrorAction::DropForDeviceChange
        }
        _ => StreamErrorAction::DropFatalWithBackoff,
    }
}

#[inline]
fn drain_bounded_commands(consumer: &mut Consumer<AudioCommand>, synth: &mut SynthEngine) {
    let budget = consumer.slots().min(MAX_CMDS_PER_CALLBACK);
    // Snapshot switches after the producer's command publication.
    synth.sync_sound_groups();
    for _ in 0..budget {
        match consumer.pop() {
            Ok(cmd) => synth.handle_command(cmd),
            Err(_) => break,
        }
    }
}

/// Real-time F32 callback body (zero heap allocation, bounded command drain, single-atomic snapshot).
pub fn process_audio_callback_f32(
    consumer: &mut Consumer<AudioCommand>,
    synth: &mut SynthEngine,
    data: &mut [f32],
    channels: usize,
    packed_rt_state: &AtomicU64,
) {
    drain_bounded_commands(consumer, synth);
    synth.render_interleaved_f32(data, channels);
    packed_rt_state.store(
        pack_rt_state(
            synth.last_acked_seq(),
            synth.active_voice_count(),
            synth.silent_samples(),
        ),
        Ordering::Release,
    );
}

/// Real-time I16 callback body (zero heap allocation, preallocated scratch buffer, single-atomic snapshot).
pub fn process_audio_callback_i16(
    consumer: &mut Consumer<AudioCommand>,
    synth: &mut SynthEngine,
    data: &mut [i16],
    channels: usize,
    scratch: &mut [f32],
    packed_rt_state: &AtomicU64,
) {
    drain_bounded_commands(consumer, synth);
    let ch = channels.max(1);
    let mut offset = 0usize;
    while offset < data.len() {
        let chunk = (data.len() - offset).min(scratch.len());
        let aligned = (chunk / ch) * ch;
        if aligned == 0 {
            break;
        }
        synth.render_interleaved_f32(&mut scratch[..aligned], ch);
        for i in 0..aligned {
            data[offset + i] = (scratch[i].clamp(-1.0, 1.0) * 32767.0).round() as i16;
        }
        offset += aligned;
    }
    packed_rt_state.store(
        pack_rt_state(
            synth.last_acked_seq(),
            synth.active_voice_count(),
            synth.silent_samples(),
        ),
        Ordering::Release,
    );
}

/// Real-time U16 callback body with exact `32768` zero equilibrium (P2-03, zero heap allocation).
pub fn process_audio_callback_u16(
    consumer: &mut Consumer<AudioCommand>,
    synth: &mut SynthEngine,
    data: &mut [u16],
    channels: usize,
    scratch: &mut [f32],
    packed_rt_state: &AtomicU64,
) {
    drain_bounded_commands(consumer, synth);
    let ch = channels.max(1);
    let mut offset = 0usize;
    while offset < data.len() {
        let chunk = (data.len() - offset).min(scratch.len());
        let aligned = (chunk / ch) * ch;
        if aligned == 0 {
            break;
        }
        synth.render_interleaved_f32(&mut scratch[..aligned], ch);
        for i in 0..aligned {
            let v = (scratch[i].clamp(-1.0, 1.0) * 32767.0 + 32768.0)
                .clamp(0.0, 65535.0)
                .round() as u16;
            data[offset + i] = v;
        }
        offset += aligned;
    }
    packed_rt_state.store(
        pack_rt_state(
            synth.last_acked_seq(),
            synth.active_voice_count(),
            synth.silent_samples(),
        ),
        Ordering::Release,
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioEngineState {
    IdleClosed,
    Running,
}

/// Granular audio lifecycle telemetry separating open attempts, successes, failures, recoverable
/// notifications (`xrun_notifications`, `auto_reroutes`), and drop causes (`P1-03`, `P1-R2-04`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AudioTelemetry {
    pub open_attempts: u64,
    pub open_successes: u64,
    pub open_failures: u64,
    pub silence_drops: u64,
    pub mute_drops: u64,
    pub suspend_drops: u64,
    pub device_change_drops: u64,
    pub stream_error_drops: u64,
    pub xrun_notifications: u64,
    pub auto_reroutes: u64,
    pub dropped_commands: u64,
}

/// Pure testable lifecycle state machine governing lazy open, sequence-guarded 3s silence auto-drop,
/// mute/suspend drops, and device/stream error recovery.
#[derive(Debug, Clone)]
pub struct AudioStreamLifecycle {
    state: AudioEngineState,
    enabled: bool,
    volume: f64,
    silence_timeout_sec: f64,
    telemetry: AudioTelemetry,
}

impl AudioStreamLifecycle {
    pub fn new(silence_timeout_sec: f64) -> Self {
        Self {
            state: AudioEngineState::IdleClosed,
            enabled: true,
            volume: 0.72,
            silence_timeout_sec: silence_timeout_sec.max(0.1),
            telemetry: AudioTelemetry::default(),
        }
    }

    pub fn state(&self) -> AudioEngineState {
        self.state
    }

    pub fn telemetry(&self) -> AudioTelemetry {
        self.telemetry
    }

    pub fn set_config(&mut self, enabled: bool, volume: f64) -> bool {
        let just_muted = self.enabled && !enabled;
        self.enabled = enabled;
        self.volume = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            0.72
        };
        // A preview may have opened a stream while muted. Live gain changes
        // must not tear that stream down until a mute edge or zero volume.
        if (just_muted || self.volume <= 0.0) && self.state == AudioEngineState::Running {
            self.state = AudioEngineState::IdleClosed;
            self.telemetry.mute_drops += 1;
            return true;
        }
        false
    }

    /// Returns `true` if the engine is currently closed and eligible to attempt opening a stream.
    pub fn should_attempt_open(&self) -> bool {
        self.can_open(Playback::Normal)
    }

    fn can_open(&self, playback: Playback) -> bool {
        (self.enabled || playback == Playback::Preview)
            && self.volume > 0.0
            && self.state == AudioEngineState::IdleClosed
    }

    pub fn record_open_attempt(&mut self, succeeded: bool) {
        self.telemetry.open_attempts += 1;
        if succeeded {
            self.telemetry.open_successes += 1;
            self.state = AudioEngineState::Running;
        } else {
            self.telemetry.open_failures += 1;
            self.state = AudioEngineState::IdleClosed;
        }
    }

    pub fn record_dropped_command(&mut self) {
        self.telemetry.dropped_commands += 1;
    }

    pub fn record_recoverable_notifications(&mut self, xruns: u64, auto_reroutes: u64) {
        self.telemetry.xrun_notifications += xruns;
        self.telemetry.auto_reroutes += auto_reroutes;
    }

    pub fn on_device_changed(&mut self) -> bool {
        if self.state == AudioEngineState::Running {
            self.state = AudioEngineState::IdleClosed;
            self.telemetry.device_change_drops += 1;
            return true;
        }
        false
    }

    pub fn on_stream_error(&mut self) -> bool {
        if self.state == AudioEngineState::Running {
            self.state = AudioEngineState::IdleClosed;
            self.telemetry.stream_error_drops += 1;
            return true;
        }
        false
    }

    pub fn on_suspend(&mut self) -> bool {
        if self.state == AudioEngineState::Running {
            self.state = AudioEngineState::IdleClosed;
            self.telemetry.suspend_drops += 1;
            return true;
        }
        false
    }

    /// Polls silence timer using an atomically coherent `(acked_seq32, active_voices, silent_seconds)` snapshot (`P1-R2-02`).
    pub fn poll_silence(
        &mut self,
        silent_seconds: f64,
        active_voices: usize,
        enqueued_seq: u64,
        acked_seq32: u32,
    ) -> bool {
        if self.state == AudioEngineState::Running
            && seq32_has_acked(acked_seq32, enqueued_seq)
            && active_voices == 0
            && silent_seconds >= self.silence_timeout_sec
        {
            self.state = AudioEngineState::IdleClosed;
            self.telemetry.silence_drops += 1;
            return true;
        }
        false
    }
}

#[cfg(target_os = "macos")]
mod macos_device_watch {
    use block2::RcBlock;
    use std::ffi::{c_char, c_void};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct AudioObjectPropertyAddress {
        selector: u32,
        scope: u32,
        element: u32,
    }

    const K_AUDIO_OBJECT_SYSTEM_OBJECT: u32 = 1;
    // 'dOut' = kAudioHardwarePropertyDefaultOutputDevice
    const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE: u32 = 0x644f_7574;
    // 'glob' = kAudioObjectPropertyScopeGlobal
    const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: u32 = 0x676c_6f62;
    const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: u32 = 0;

    extern "C" {
        fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
        fn dispatch_sync_f(
            queue: *mut c_void,
            context: *mut c_void,
            work: extern "C" fn(*mut c_void),
        );
        fn dispatch_release(object: *mut c_void);
    }

    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectAddPropertyListenerBlock(
            object_id: u32,
            address: *const AudioObjectPropertyAddress,
            dispatch_queue: *mut c_void,
            listener: *const c_void,
        ) -> i32;
        fn AudioObjectRemovePropertyListenerBlock(
            object_id: u32,
            address: *const AudioObjectPropertyAddress,
            dispatch_queue: *mut c_void,
            listener: *const c_void,
        ) -> i32;
        fn AudioObjectGetPropertyData(
            object_id: u32,
            address: *const AudioObjectPropertyAddress,
            qualifier_data_size: u32,
            qualifier_data: *const c_void,
            io_data_size: *mut u32,
            out_data: *mut c_void,
        ) -> i32;
    }

    extern "C" fn noop_fence(_ctx: *mut c_void) {}

    /// Queries the current CoreAudio default output `AudioDeviceID` (pure `u32`, zero CFString allocs!).
    pub fn current_default_output_device_id() -> Option<u32> {
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut dev_id: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                K_AUDIO_OBJECT_SYSTEM_OBJECT,
                &addr,
                0,
                std::ptr::null(),
                &mut size,
                &mut dev_id as *mut u32 as *mut c_void,
            )
        };
        if status == 0 && dev_id != 0 {
            Some(dev_id)
        } else {
            None
        }
    }

    /// P0-02 safe CoreAudio listener: uses `AudioObjectAddPropertyListenerBlock` on a dedicated serial
    /// GCD queue, drains all pending callbacks via `dispatch_sync_f` after successful removal, and
    /// retains the block + queue if detachment ever returns an error (zero possible UAF!).
    pub struct MacDefaultOutputWatcher {
        queue: *mut c_void,
        block: Option<RcBlock<dyn Fn(u32, *const c_void)>>,
        registered: bool,
    }

    impl MacDefaultOutputWatcher {
        pub fn new(flag: Arc<AtomicBool>) -> Self {
            let label = c"space.aimouse.pawcursor.audio-watch";
            let queue = unsafe { dispatch_queue_create(label.as_ptr(), std::ptr::null()) };
            if queue.is_null() {
                return Self {
                    queue: std::ptr::null_mut(),
                    block: None,
                    registered: false,
                };
            }
            let block = RcBlock::new(move |_num: u32, _addrs: *const c_void| {
                flag.store(true, Ordering::Release);
            });
            let addr = AudioObjectPropertyAddress {
                selector: K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE,
                scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            let status = unsafe {
                AudioObjectAddPropertyListenerBlock(
                    K_AUDIO_OBJECT_SYSTEM_OBJECT,
                    &addr,
                    queue,
                    (&*block as *const _) as *const c_void,
                )
            };
            if status == 0 {
                Self {
                    queue,
                    block: Some(block),
                    registered: true,
                }
            } else {
                unsafe {
                    dispatch_release(queue);
                }
                Self {
                    queue: std::ptr::null_mut(),
                    block: None,
                    registered: false,
                }
            }
        }

        pub fn is_registered(&self) -> bool {
            self.registered
        }
    }

    impl Drop for MacDefaultOutputWatcher {
        fn drop(&mut self) {
            if !self.registered || self.queue.is_null() {
                return;
            }
            let Some(block) = self.block.take() else {
                return;
            };
            let addr = AudioObjectPropertyAddress {
                selector: K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE,
                scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            let status = unsafe {
                AudioObjectRemovePropertyListenerBlock(
                    K_AUDIO_OBJECT_SYSTEM_OBJECT,
                    &addr,
                    self.queue,
                    (&*block as *const _) as *const c_void,
                )
            };
            if status == 0 {
                // Fence ALL queued/in-flight callbacks on our serial queue before releasing block & queue!
                unsafe {
                    dispatch_sync_f(self.queue, std::ptr::null_mut(), noop_fence);
                    dispatch_release(self.queue);
                }
                drop(block);
            } else {
                // Removal failed: intentionally leak the block + queue so CoreAudio can NEVER UAF!
                std::mem::forget(block);
            }
            self.queue = std::ptr::null_mut();
            self.registered = false;
        }
    }
}

fn negotiate_output_config(device: &Device) -> Result<SupportedStreamConfig, String> {
    if let Ok(def) = device.default_output_config() {
        if matches!(
            def.sample_format(),
            SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16
        ) {
            return Ok(def);
        }
    }
    // P2-03 fallback: negotiate any supported F32/I16/U16 config if default format is unsupported
    let ranges = device
        .supported_output_configs()
        .map_err(|e| format!("supported_output_configs failed: {e}"))?;
    let mut best: Option<SupportedStreamConfig> = None;
    for r in ranges {
        let fmt = r.sample_format();
        if !matches!(fmt, SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16) {
            continue;
        }
        let target_sr = 48_000u32.clamp(r.min_sample_rate(), r.max_sample_rate());
        let candidate = r.with_sample_rate(target_sr);
        let prefer = match &best {
            None => true,
            Some(prev) => fmt == SampleFormat::F32 && prev.sample_format() != SampleFormat::F32,
        };
        if prefer {
            best = Some(candidate);
        }
    }
    best.ok_or_else(|| "No supported F32/I16/U16 audio output format available".to_string())
}

struct ActiveStream {
    _stream: Stream,
    producer: Producer<AudioCommand>,
    sample_rate: u32,
    #[cfg(not(target_os = "macos"))]
    device_id: Option<DeviceId>,
    #[cfg(target_os = "macos")]
    mac_device_id: Option<u32>,
    packed_rt_state: Arc<AtomicU64>,
    enqueued_seq: u64,
    /// Per-stream generation invalidation flag (`P1-R5-06`): set ONLY by this stream's own CPAL error
    /// callback (`DeviceNotAvailable`/`StreamInvalidated`). Because each `ActiveStream` owns its own
    /// `Arc<AtomicBool>`, a late callback from dropped generation A can NEVER invalidate replacement B!
    stream_device_invalidated_flag: Arc<AtomicBool>,
    stream_error_flag: Arc<AtomicBool>,
    xrun_count: Arc<AtomicU64>,
    auto_reroute_count: Arc<AtomicU64>,
}

/// Pure, hardware-independent production routing decision (`P1-R5-06`, `P2-R5-03`) evaluated by
/// `AudioEngine::poll_lifecycle()` for macOS passive default-output notifications, forced app-level
/// invalidations, and per-stream generation invalidations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RouteInvalidationOutcome {
    KeepRunning { updated_mac_device_id: Option<u32> },
    DropForDeviceChange,
}

pub(crate) fn evaluate_route_invalidation(
    passive_mac_flag_fired: bool,
    active_has_stream: bool,
    current_mac_default_id: Option<u32>,
    prev_tracked_mac_id: Option<u32>,
    forced_app_flag_fired: bool,
    active_stream_invalidated: bool,
) -> RouteInvalidationOutcome {
    if forced_app_flag_fired || active_stream_invalidated {
        return RouteInvalidationOutcome::DropForDeviceChange;
    }
    if passive_mac_flag_fired && active_has_stream {
        if current_mac_default_id.is_none() {
            return RouteInvalidationOutcome::DropForDeviceChange;
        }
        return RouteInvalidationOutcome::KeepRunning {
            updated_mac_device_id: current_mac_default_id,
        };
    }
    RouteInvalidationOutcome::KeepRunning {
        updated_mac_device_id: prev_tracked_mac_id,
    }
}

/// Previews bypass the preference switches for one command only. A normal
/// trigger never gains permission from an already-open preview stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Playback {
    Normal,
    Preview,
}

/// Production desktop audio engine with lazy hardware open, sequence-guarded 3s silence auto-drop,
/// bounded lock-free `rtrb` command queue, and non-destructive macOS auto-reroute coordination (`P1-R2-04`).
pub struct AudioEngine {
    pub(crate) switches: SoundSwitches,
    // Shared only with the macOS owner thread and its client. Each stream
    // captures its own generation so an old callback cannot outlive a mute.
    #[cfg(target_os = "macos")]
    pub(crate) output_gate: crate::macos::OutputGate,
    lifecycle: AudioStreamLifecycle,
    enabled: bool,
    volume: f64,
    active: Option<ActiveStream>,
    /// Forced stream invalidation flag: set ONLY by fatal/invalidated endpoint errors
    /// (`DeviceNotAvailable`, `StreamInvalidated`), explicit `notify_device_change()` (power wake
    /// or tests), or non-macOS endpoint polling where WASAPI does not auto-reroute.
    device_changed_flag: Arc<AtomicBool>,
    /// Passive macOS default-output route-change flag (`P1-R2-04`): set by `MacDefaultOutputWatcher`
    /// when `kAudioHardwarePropertyDefaultOutputDevice` fires. Because CPAL 0.18 opens macOS's
    /// auto-rerouting `DefaultOutput` AudioUnit, a passive route change updates endpoint tracking
    /// WITHOUT tearing down a healthy playing stream!
    #[cfg(target_os = "macos")]
    passive_mac_route_change_flag: Arc<AtomicBool>,
    reopen_backoff_until: Option<Instant>,
    last_device_poll: Instant,
    #[cfg(target_os = "macos")]
    mac_watcher: macos_device_watch::MacDefaultOutputWatcher,
}

impl AudioEngine {
    pub fn new(enabled: bool, volume: f64) -> Self {
        let mut lifecycle = AudioStreamLifecycle::new(DEFAULT_SILENCE_RELEASE_SEC);
        let _ = lifecycle.set_config(enabled, volume);
        let device_changed_flag = Arc::new(AtomicBool::new(false));
        #[cfg(target_os = "macos")]
        let passive_mac_route_change_flag = Arc::new(AtomicBool::new(false));
        #[cfg(target_os = "macos")]
        let mac_watcher = macos_device_watch::MacDefaultOutputWatcher::new(
            passive_mac_route_change_flag.clone(),
        );
        Self {
            #[cfg(target_os = "macos")]
            output_gate: Default::default(),
            switches: SoundSwitches::default(),
            lifecycle,
            enabled,
            volume: if volume.is_finite() {
                volume.clamp(0.0, 1.0)
            } else {
                0.72
            },
            active: None,
            device_changed_flag,
            #[cfg(target_os = "macos")]
            passive_mac_route_change_flag,
            reopen_backoff_until: None,
            last_device_poll: Instant::now(),
            #[cfg(target_os = "macos")]
            mac_watcher,
        }
    }

    pub fn is_stream_open(&self) -> bool {
        self.active.is_some()
    }

    pub fn lifecycle(&self) -> &AudioStreamLifecycle {
        &self.lifecycle
    }

    pub fn telemetry(&self) -> AudioTelemetry {
        self.lifecycle.telemetry()
    }

    #[cfg(target_os = "macos")]
    pub fn is_device_watcher_registered(&self) -> bool {
        self.mac_watcher.is_registered()
    }

    /// Only the actual output callback can acknowledge a queued trigger.
    #[cfg(target_os = "macos")]
    pub(crate) fn acknowledged_trigger(&self) -> Option<u64> {
        self.active.as_ref().and_then(|stream| {
            let (acked, _, _) = unpack_rt_state(stream.packed_rt_state.load(Ordering::Acquire));
            (stream.enqueued_seq != 0 && seq32_has_acked(acked, stream.enqueued_seq))
                .then_some(stream.enqueued_seq)
        })
    }

    pub fn apply_settings(&mut self, settings: &PetSettings) {
        self.switches.update(settings);
        self.set_config(settings.sound_enabled, settings.volume);
    }

    pub fn set_config(&mut self, enabled: bool, volume: f64) {
        // Group sliders are read independently by the callback. Avoid filling
        // the bounded event queue with unchanged master settings during a drag.
        if self.enabled == enabled && self.volume == volume {
            return;
        }
        self.enabled = enabled;
        self.volume = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            0.72
        };
        if self.lifecycle.set_config(self.enabled, self.volume) {
            self.drop_stream_now();
        } else if let Some(act) = &mut self.active {
            if act
                .producer
                .push(AudioCommand::SetConfig {
                    enabled: self.enabled,
                    volume: self.volume,
                })
                .is_err()
            {
                self.lifecycle.record_dropped_command();
            }
        }
    }

    /// Force-drops the output stream immediately (called on Pause, Screen Lock, Power Suspend, or Quit).
    pub fn release_for_suspend(&mut self) {
        if self.active.is_some() {
            self.drop_stream_now();
            let _ = self.lifecycle.on_suspend();
        }
    }

    /// Marks the default output device changed (triggered automatically by CoreAudio listener on macOS
    /// or power-wake recovery, and usable by integration tests).
    pub fn notify_device_change(&mut self) {
        self.device_changed_flag.store(true, Ordering::Release);
    }

    fn drop_stream_now(&mut self) {
        if let Some(mut act) = self.active.take() {
            let next_seq = act.enqueued_seq.wrapping_add(1);
            let _ = act.producer.push(AudioCommand::ClearAll { seq: next_seq });
            drop(act);
        }
    }

    fn open_stream(&mut self) -> Result<(), String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| "No default audio output device available".to_string())?;
        // P1-03 & P1-04: Never call deprecated `device.name()` (avoids CoreAudio CFString leak &
        // duplicate-name collisions); use unique stable `DeviceId` on Windows/Linux and CoreAudio `u32` ID on macOS.
        #[cfg(not(target_os = "macos"))]
        let device_id = device.id().ok();
        #[cfg(target_os = "macos")]
        let mac_device_id = macos_device_watch::current_default_output_device_id();

        let supported = negotiate_output_config(&device)?;
        let sample_format = supported.sample_format();
        let sample_rate = supported.sample_rate();
        let channels = supported.channels() as usize;
        let config: StreamConfig = supported.into();

        let (mut producer, mut consumer) = RingBuffer::<AudioCommand>::new(128);
        let _ = producer.push(AudioCommand::SetConfig {
            enabled: self.enabled,
            volume: self.volume,
        });

        let packed_rt_state = Arc::new(AtomicU64::new(0));
        // P1-R5-06: Generation-scoped invalidation flag owned exclusively by this `ActiveStream`!
        let stream_device_invalidated_flag = Arc::new(AtomicBool::new(false));
        let stream_error_flag = Arc::new(AtomicBool::new(false));
        let xrun_count = Arc::new(AtomicU64::new(0));
        let auto_reroute_count = Arc::new(AtomicU64::new(0));

        let state_cb = packed_rt_state.clone();
        let err_cb_flag = stream_error_flag.clone();
        let dev_cb_flag = stream_device_invalidated_flag.clone();
        let xrun_cb = xrun_count.clone();
        let reroute_cb = auto_reroute_count.clone();
        // P1-R2-04: Classify CPAL 0.18 ErrorKind accurately — never destroy healthy streams on
        // recoverable Xrun/RealtimeDenied or successful automatic DeviceChanged reroutes!
        let err_fn = move |err: cpal::Error| match classify_stream_error(err.kind()) {
            StreamErrorAction::IgnoreRecoverable => {
                xrun_cb.fetch_add(1, Ordering::Relaxed);
            }
            StreamErrorAction::AutoRerouted => {
                reroute_cb.fetch_add(1, Ordering::Relaxed);
            }
            StreamErrorAction::DropForDeviceChange => {
                dev_cb_flag.store(true, Ordering::Release);
            }
            StreamErrorAction::DropFatalWithBackoff => {
                err_cb_flag.store(true, Ordering::Release);
            }
        };

        let mut synth = SynthEngine::with_switches(sample_rate, 0x5041_5732, self.switches.clone());
        synth.set_config(self.enabled, self.volume);
        let mut f32_scratch = vec![0.0f32; 4096 * channels.max(1)];
        #[cfg(target_os = "macos")]
        let gate = self.output_gate.clone();

        let stream = match sample_format {
            SampleFormat::F32 => device.build_output_stream(
                config,
                move |data: &mut [f32], _| {
                    process_audio_callback_f32(&mut consumer, &mut synth, data, channels, &state_cb);
                    #[cfg(target_os = "macos")]
                    gate.silence_if_cancelled(data, 0.0);
                },
                err_fn,
                None,
            ),
            SampleFormat::I16 => device.build_output_stream(
                config,
                move |data: &mut [i16], _| {
                    process_audio_callback_i16(
                        &mut consumer,
                        &mut synth,
                        data,
                        channels,
                        &mut f32_scratch,
                        &state_cb,
                    );
                    #[cfg(target_os = "macos")]
                    gate.silence_if_cancelled(data, 0);
                },
                err_fn,
                None,
            ),
            SampleFormat::U16 => device.build_output_stream(
                config,
                move |data: &mut [u16], _| {
                    process_audio_callback_u16(
                        &mut consumer,
                        &mut synth,
                        data,
                        channels,
                        &mut f32_scratch,
                        &state_cb,
                    );
                    #[cfg(target_os = "macos")]
                    gate.silence_if_cancelled(data, 32768);
                },
                err_fn,
                None,
            ),
            other => return Err(format!("Unsupported audio sample format: {other:?}")),
        }
        .map_err(|e| format!("build_output_stream failed: {e}"))?;

        stream
            .play()
            .map_err(|e| format!("stream.play() failed: {e}"))?;

        self.active = Some(ActiveStream {
            _stream: stream,
            producer,
            sample_rate,
            #[cfg(not(target_os = "macos"))]
            device_id,
            #[cfg(target_os = "macos")]
            mac_device_id,
            packed_rt_state,
            enqueued_seq: 0,
            stream_device_invalidated_flag,
            stream_error_flag,
            xrun_count,
            auto_reroute_count,
        });
        Ok(())
    }

    /// Triggers a `SoundEvent`, lazily opening (or reopening after hot-switch) the output stream.
    pub fn trigger(&mut self, event: SoundEvent) {
        self.trigger_at_revision(event, self.switches.revision(event.kind()), Playback::Normal);
    }

    /// Play one explicitly requested sample at the current gains without
    /// writing to the normal sound switches or changing the settings.
    pub fn preview(&mut self, event: SoundEvent) {
        self.trigger_at_revision(event, self.switches.revision(event.kind()), Playback::Preview);
    }

    pub(crate) fn trigger_at_revision(&mut self, event: SoundEvent, revision: u64, playback: Playback) {
        self.poll_lifecycle();
        if self.volume <= 0.0
            || self.switches.volume(event.kind()) <= 0.0
            || revision != self.switches.revision(event.kind())
            || (playback == Playback::Normal && (!self.enabled || revision & 1 != 0))
        {
            return;
        }
        if self.active.is_none() && self.lifecycle.can_open(playback) {
            if let Some(until) = self.reopen_backoff_until {
                if Instant::now() < until {
                    return;
                }
            }
            match self.open_stream() {
                Ok(()) => {
                    self.lifecycle.record_open_attempt(true);
                    self.reopen_backoff_until = None;
                }
                Err(_) => {
                    self.lifecycle.record_open_attempt(false);
                    self.reopen_backoff_until = Some(Instant::now() + Duration::from_millis(500));
                    return;
                }
            }
        }
        if let Some(act) = &mut self.active {
            let next_seq = act.enqueued_seq.wrapping_add(1);
            let command = match playback {
                Playback::Normal => AudioCommand::Trigger { seq: next_seq, event, revision },
                Playback::Preview => AudioCommand::Preview { seq: next_seq, event, revision },
            };
            match act.producer.push(command) {
                Ok(()) => {
                    act.enqueued_seq = next_seq;
                }
                Err(_) => {
                    self.lifecycle.record_dropped_command();
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn poll_passive_mac_route_change(
        &mut self,
        forced_app_flag_fired: bool,
        active_stream_invalidated: bool,
    ) -> bool {
        let passive_fired = self
            .passive_mac_route_change_flag
            .swap(false, Ordering::AcqRel);
        let current_mac_id = if passive_fired {
            macos_device_watch::current_default_output_device_id()
        } else {
            None
        };
        let prev_tracked_id = self.active.as_ref().and_then(|a| a.mac_device_id);
        match evaluate_route_invalidation(
            passive_fired,
            self.active.is_some(),
            current_mac_id,
            prev_tracked_id,
            forced_app_flag_fired,
            active_stream_invalidated,
        ) {
            RouteInvalidationOutcome::KeepRunning {
                updated_mac_device_id,
            } => {
                if let Some(act) = &mut self.active {
                    act.mac_device_id = updated_mac_device_id;
                }
                false
            }
            RouteInvalidationOutcome::DropForDeviceChange => true,
        }
    }

    fn poll_endpoint_changed(&mut self) -> bool {
        if self.active.is_none() || self.last_device_poll.elapsed() < Duration::from_millis(500) {
            return false;
        }
        self.last_device_poll = Instant::now();

        #[cfg(target_os = "macos")]
        {
            let Some(act) = &mut self.active else {
                return false;
            };
            // Only poll CoreAudio ID if the listener block failed to register:
            // if a new device exists, DefaultOutput AudioUnit auto-reroutes; only drop if device disappeared (`None`)!
            if !self.mac_watcher.is_registered() {
                let cur_id = macos_device_watch::current_default_output_device_id();
                if cur_id.is_none() && act.mac_device_id.is_some() {
                    return true;
                }
                act.mac_device_id = cur_id;
            }
            false
        }

        #[cfg(not(target_os = "macos"))]
        {
            let Some(act) = &mut self.active else {
                return false;
            };
            // P1-03 & P1-R2-04: Compare unique endpoint `DeviceId` (COM PWSTR freed via patched
            // `ComString` guard); recover baseline when initial query returned `None`.
            let cur_id = cpal::default_host()
                .default_output_device()
                .and_then(|d| d.id().ok());
            match (&act.device_id, cur_id) {
                (Some(prev), Some(cur)) => prev != &cur,
                (Some(_), None) => true,
                (None, Some(cur)) => {
                    act.device_id = Some(cur);
                    false
                }
                (None, None) => false,
            }
        }
    }

    /// Polls recoverable notifications, passive macOS route updates, forced device invalidations,
    /// fatal stream errors, and the single-atomic zero-race 3.0s silence auto-drop timer (`P1-R2-02`, `P1-R2-04`).
    pub fn poll_lifecycle(&mut self) {
        if let Some(act) = &self.active {
            let xruns = act.xrun_count.swap(0, Ordering::Relaxed);
            let reroutes = act.auto_reroute_count.swap(0, Ordering::Relaxed);
            if xruns > 0 || reroutes > 0 {
                self.lifecycle.record_recoverable_notifications(xruns, reroutes);
            }
        }

        let forced_app_flag = self.device_changed_flag.swap(false, Ordering::AcqRel);
        let active_stream_invalidated = self
            .active
            .as_ref()
            .map(|a| a.stream_device_invalidated_flag.load(Ordering::Acquire))
            .unwrap_or(false);

        #[cfg(target_os = "macos")]
        let route_drop = self.poll_passive_mac_route_change(forced_app_flag, active_stream_invalidated);
        #[cfg(not(target_os = "macos"))]
        let route_drop = matches!(
            evaluate_route_invalidation(
                false,
                self.active.is_some(),
                None,
                None,
                forced_app_flag,
                active_stream_invalidated,
            ),
            RouteInvalidationOutcome::DropForDeviceChange
        );

        let forced_dev_invalidation = route_drop || self.poll_endpoint_changed();
        if forced_dev_invalidation {
            self.drop_stream_now();
            self.reopen_backoff_until = None;
            let _ = self.lifecycle.on_device_changed();
            return;
        }

        let stream_err = self
            .active
            .as_ref()
            .map(|a| a.stream_error_flag.load(Ordering::Acquire))
            .unwrap_or(false);
        if stream_err {
            self.drop_stream_now();
            // P1-03: Apply 500ms backoff on fatal stream errors so persistent failures never thrash CPU!
            self.reopen_backoff_until = Some(Instant::now() + Duration::from_millis(500));
            let _ = self.lifecycle.on_stream_error();
            return;
        }

        if let Some(act) = &self.active {
            // P1-R2-02: Single atomic load guarantees `(acked_seq32, voices, silent_samples)`
            // are ALWAYS from the exact same callback snapshot (zero cross-atomic race!).
            let (acked32, voices, silent_samples) =
                unpack_rt_state(act.packed_rt_state.load(Ordering::Acquire));
            let silent_s = (silent_samples as f64) / (act.sample_rate.max(1) as f64);
            if self
                .lifecycle
                .poll_silence(silent_s, voices, act.enqueued_seq, acked32)
            {
                self.drop_stream_now();
            }
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.drop_stream_now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_off_one_group_keeps_the_other_playing_and_cancels_delayed_taps() {
        use paw_core::rig3d::PawSide;

        let switches = SoundSwitches::default();
        let mut synth = SynthEngine::with_switches(48_000, 42, switches.clone());
        let (mut tx, mut rx) = RingBuffer::<AudioCommand>::new(32);
        let state = AtomicU64::new(0);
        let mut out = [0.0; 256];
        for interaction in [false, true] {
            switches.update(&PetSettings::default());
            for (idx, event) in [
                SoundEvent::PawTap { side: PawSide::Both },
                SoundEvent::Roll,
                SoundEvent::YarnRub,
                SoundEvent::YarnDrop,
                SoundEvent::Vocal { pitch_factor: 1.0, quiet: false },
                SoundEvent::Purr { duration_sec: 1.2 },
                SoundEvent::Dizzy,
            ].into_iter().enumerate() {
                tx.push(AudioCommand::Trigger {
                    seq: idx as u64 + 1, event, revision: switches.revision(event.kind()),
                }).unwrap();
            }
            process_audio_callback_f32(&mut rx, &mut synth, &mut out, 1, &state);
            assert_eq!(synth.active_voice_count(), 8);
            switches.update(&PetSettings {
                interaction_sound_enabled: interaction,
                character_sound_enabled: !interaction,
                ..PetSettings::default()
            });
            process_audio_callback_f32(&mut rx, &mut synth, &mut out, 1, &state);
            assert_eq!(synth.active_voice_count(), if interaction { 5 } else { 3 });
            assert!(out.iter().any(|v| v.abs() > 0.00001));

            switches.update(&PetSettings {
                interaction_sound_enabled: false,
                character_sound_enabled: false,
                ..PetSettings::default()
            });
            process_audio_callback_f32(&mut rx, &mut synth, &mut out, 1, &state);
            assert_eq!(synth.active_voice_count(), 0);
            assert_eq!(out, [0.; 256]);
        }
    }

    #[test]
    fn rapid_reenable_does_not_replay_a_full_backlog_or_block_acknowledgement() {
        let switches = SoundSwitches::default();
        let mut synth = SynthEngine::with_switches(48_000, 42, switches.clone());
        let (mut tx, mut rx) = RingBuffer::<AudioCommand>::new(128);
        let state = AtomicU64::new(0);
        let mut out = [0.0; 128];
        for seq in 1..=128 {
            tx.push(AudioCommand::Trigger {
                seq, event: SoundEvent::YarnDrop, revision: 0,
            }).unwrap();
        }
        switches.update(&PetSettings {
            interaction_sound_enabled: false,
            ..PetSettings::default()
        });
        switches.update(&PetSettings::default());
        for _ in 0..(128 / MAX_CMDS_PER_CALLBACK) {
            process_audio_callback_f32(&mut rx, &mut synth, &mut out, 1, &state);
            assert_eq!(out, [0.; 128]);
        }
        assert_eq!(synth.last_acked_seq(), 128);
        let event = SoundEvent::YarnDrop;
        tx.push(AudioCommand::Trigger {
            seq: 129, event, revision: switches.revision(event.kind()),
        }).unwrap();
        process_audio_callback_f32(&mut rx, &mut synth, &mut out, 1, &state);
        assert_eq!(synth.last_acked_seq(), 129);
        assert!(out.iter().any(|v| v.abs() > 0.00001));
    }

    #[test]
    fn muted_preview_keeps_live_gain_without_allowing_normal_reopens() {
        let mut lc = AudioStreamLifecycle::new(3.);
        lc.set_config(false, 0.39);
        assert!(!lc.should_attempt_open());
        assert!(lc.can_open(Playback::Preview));
        lc.record_open_attempt(true);
        assert!(!lc.set_config(false, 0.01));
        assert_eq!(lc.state(), AudioEngineState::Running);
        assert!(lc.set_config(false, 0.));
        assert!(!lc.can_open(Playback::Preview));
        lc.set_config(false, 0.01);
        assert!(lc.can_open(Playback::Preview));
        assert!(!lc.should_attempt_open());
        lc.record_open_attempt(true);
        assert!(lc.poll_silence(3.1, 0, 1, 1));
        assert!(!lc.should_attempt_open());
    }

    #[test]
    fn lifecycle_separates_counters_blocks_unacked_silence_race_and_recovers_on_device_switch() {
        let mut lc = AudioStreamLifecycle::new(DEFAULT_SILENCE_RELEASE_SEC);
        assert_eq!(lc.state(), AudioEngineState::IdleClosed);
        assert!(lc.should_attempt_open());

        // Failed open attempt increments open_attempts & open_failures without entering Running
        lc.record_open_attempt(false);
        assert_eq!(lc.state(), AudioEngineState::IdleClosed);
        assert_eq!(lc.telemetry().open_attempts, 1);
        assert_eq!(lc.telemetry().open_failures, 1);
        assert_eq!(lc.telemetry().open_successes, 0);

        // Successful open
        lc.record_open_attempt(true);
        assert_eq!(lc.state(), AudioEngineState::Running);
        assert_eq!(lc.telemetry().open_successes, 1);

        // P1-02 race guard: even if callback published 4.0s silence & 0 voices from an earlier tick,
        // an unacknowledged trigger (`enqueued_seq = 2 > acked_seq = 1`) MUST block auto-drop!
        assert!(!lc.poll_silence(4.0, 0, 2, 1));
        assert_eq!(lc.state(), AudioEngineState::Running);

        // Once callback acknowledges seq=2 and reaches >= 3.0s silence with 0 voices -> silence_drop!
        assert!(lc.poll_silence(3.0, 0, 2, 2));
        assert_eq!(lc.state(), AudioEngineState::IdleClosed);
        assert_eq!(lc.telemetry().silence_drops, 1);

        // Reopen -> device change drop -> reopen -> stream error drop -> reopen -> suspend drop
        lc.record_open_attempt(true);
        assert!(lc.on_device_changed());
        assert_eq!(lc.telemetry().device_change_drops, 1);

        lc.record_open_attempt(true);
        assert!(lc.on_stream_error());
        assert_eq!(lc.telemetry().stream_error_drops, 1);

        lc.record_open_attempt(true);
        assert!(lc.on_suspend());
        assert_eq!(lc.telemetry().suspend_drops, 1);

        lc.record_open_attempt(true);
        assert!(lc.set_config(false, 0.72));
        assert_eq!(lc.telemetry().mute_drops, 1);
        assert!(!lc.should_attempt_open());
    }

    #[test]
    fn u16_callback_maps_zero_to_exact_32768_equilibrium_and_bounds_command_drain() {
        let (mut prod, mut cons) = RingBuffer::<AudioCommand>::new(128);
        let mut synth = SynthEngine::new(48_000, 7);
        let rt_state = AtomicU64::new(0);

        // Fill ring with 64 commands > MAX_CMDS_PER_CALLBACK (32) -> single callback must drain at most 32!
        for seq in 1..=64u64 {
            prod.push(AudioCommand::ClearAll { seq }).unwrap();
        }
        let mut u16_out = vec![0u16; 64];
        let mut scratch = vec![0.0f32; 128];
        process_audio_callback_u16(&mut cons, &mut synth, &mut u16_out, 2, &mut scratch, &rt_state);
        let (acked32, _, _) = unpack_rt_state(rt_state.load(Ordering::Acquire));
        assert_eq!(
            acked32, MAX_CMDS_PER_CALLBACK as u32,
            "Callback must drain at most MAX_CMDS_PER_CALLBACK commands per invocation"
        );
        // P2-03: Silence in U16 MUST map to exact equilibrium 32768 (not 32767)!
        assert!(u16_out.iter().all(|&s| s == 32768));
    }

    #[test]
    fn single_atomic_snapshot_eliminates_cross_atomic_silence_race_under_concurrency() {
        // P1-R2-02 & P2-R6-02: Strictly deterministic barrier-synchronized handshake verifying
        // EXACTLY 25 distinct odd AND 25 distinct even transitions BEFORE starting a 50,000-cycle
        // unthrottled contention burst! Zero timeout bypass, zero scheduling dependence!
        let shared = Arc::new(AtomicU64::new(pack_rt_state(0, 0, 48_000 * 4)));
        let step_published = Arc::new(std::sync::Barrier::new(2));
        let step_verified = Arc::new(std::sync::Barrier::new(2));
        let burst_done = Arc::new(AtomicBool::new(false));

        let w_shared = shared.clone();
        let w_pub = step_published.clone();
        let w_ver = step_verified.clone();
        let w_done = burst_done.clone();

        const HANDSHAKE_PAIRS: u64 = 25;
        let writer = std::thread::spawn(move || {
            // Phase 1: Strictly barrier-synchronized handshake (25 odd + 25 even distinct transitions)
            let mut seq = 1u64;
            while seq <= HANDSHAKE_PAIRS {
                let odd_seq = seq * 2 - 1;
                w_shared.store(pack_rt_state(odd_seq, 0, 48_000 * 4), Ordering::Release);
                w_pub.wait();
                w_ver.wait();

                let even_seq = seq * 2;
                w_shared.store(pack_rt_state(even_seq, 1, 0), Ordering::Release);
                w_pub.wait();
                w_ver.wait();

                seq += 1;
            }
            // Phase 2: 50,000 unthrottled concurrent bursts hammering torn-read freedom under contention!
            for _ in 0..50_000 {
                w_shared.store(pack_rt_state(seq * 2 - 1, 0, 48_000 * 4), Ordering::Release);
                w_shared.store(pack_rt_state(seq * 2, 1, 0), Ordering::Release);
                seq += 1;
            }
            w_done.store(true, Ordering::Release);
            seq - 1
        });

        // Reader Phase 1: Verify every single handshaked odd & even transition explicitly
        let mut prev_acked = 0u32;
        let mut handshake_odd = 0u64;
        let mut handshake_even = 0u64;
        for pair in 1..=HANDSHAKE_PAIRS {
            step_published.wait();
            let (acked, voices, silent) = unpack_rt_state(shared.load(Ordering::Acquire));
            assert_eq!(acked, (pair * 2 - 1) as u32);
            assert!(acked > prev_acked);
            assert_eq!(voices, 0, "Torn read on handshaked odd seq {acked}");
            assert_eq!(silent, 48_000 * 4, "Torn read on handshaked odd seq {acked}");
            prev_acked = acked;
            handshake_odd += 1;
            step_verified.wait();

            step_published.wait();
            let (acked2, voices2, silent2) = unpack_rt_state(shared.load(Ordering::Acquire));
            assert_eq!(acked2, (pair * 2) as u32);
            assert!(acked2 > prev_acked);
            assert_eq!(voices2, 1, "Torn read on handshaked even seq {acked2}");
            assert_eq!(silent2, 0, "Torn read on handshaked even seq {acked2}");
            prev_acked = acked2;
            handshake_even += 1;
            step_verified.wait();
        }
        assert_eq!(handshake_odd, HANDSHAKE_PAIRS);
        assert_eq!(handshake_even, HANDSHAKE_PAIRS);

        // Reader Phase 2: Hammer unthrottled burst asserting monotonicity and zero torn reads
        while !burst_done.load(Ordering::Acquire) {
            let (acked, voices, silent) = unpack_rt_state(shared.load(Ordering::Acquire));
            assert!(
                acked >= prev_acked,
                "Atomic acked_seq regressed during burst: {acked} < {prev_acked}"
            );
            prev_acked = acked;
            if acked % 2 == 0 {
                assert_eq!(voices, 1, "Torn read during burst: acked={acked}, voices={voices}");
                assert_eq!(silent, 0, "Torn read during burst: acked={acked}, silent={silent}");
            } else {
                assert_eq!(voices, 0, "Torn read during burst: acked={acked}, voices={voices}");
                assert_eq!(silent, 48_000 * 4, "Torn read during burst: acked={acked}, silent={silent}");
            }
        }
        let final_seq = writer.join().unwrap();
        let (final_ack, final_voices, final_silent) = unpack_rt_state(shared.load(Ordering::Acquire));
        assert_eq!(final_ack, (final_seq * 2) as u32);
        assert_eq!(final_voices, 1);
        assert_eq!(final_silent, 0);
    }

    #[test]
    fn passive_route_change_decision_preserves_running_stream_unless_endpoint_vanishes() {
        // P2-R5-03 & P1-R5-06: Exercises the EXACT production `evaluate_route_invalidation(...)`
        // function across all 4 routing & generation-isolation cases without requiring audio hardware!

        // 1. Ordering A & B: Passive macOS route change to valid replacement device (42 -> 99)
        // keeps stream running AND updates tracked mac_device_id (paired with CPAL DeviceChanged auto-reroute).
        assert_eq!(
            evaluate_route_invalidation(true, true, Some(99), Some(42), false, false),
            RouteInvalidationOutcome::KeepRunning {
                updated_mac_device_id: Some(99)
            }
        );
        assert_eq!(
            classify_stream_error(cpal::ErrorKind::DeviceChanged),
            StreamErrorAction::AutoRerouted
        );

        // 2. Passive macOS route change where endpoint vanishes to None -> MUST drop!
        assert_eq!(
            evaluate_route_invalidation(true, true, None, Some(42), false, false),
            RouteInvalidationOutcome::DropForDeviceChange
        );

        // 3. Explicit app-wide forced invalidation (notify_device_change / wake) -> MUST drop!
        assert_eq!(
            evaluate_route_invalidation(false, true, Some(99), Some(42), true, false),
            RouteInvalidationOutcome::DropForDeviceChange
        );

        // 4. P1-R5-06 generation isolation: stale generation A's callback sets A's flag; active
        // generation B has its own `stream_device_invalidated_flag = false` -> B stays running!
        let gen_a_flag = Arc::new(AtomicBool::new(false));
        let gen_b_flag = Arc::new(AtomicBool::new(false));
        gen_a_flag.store(true, Ordering::Release); // late callback from dropped stream A!
        assert_eq!(
            evaluate_route_invalidation(
                false,
                true,
                Some(99),
                Some(99),
                false,
                gen_b_flag.load(Ordering::Acquire),
            ),
            RouteInvalidationOutcome::KeepRunning {
                updated_mac_device_id: Some(99)
            }
        );
        // Active generation B's own StreamInvalidated callback -> drops B cleanly!
        gen_b_flag.store(true, Ordering::Release);
        assert_eq!(
            evaluate_route_invalidation(
                false,
                true,
                Some(99),
                Some(99),
                false,
                gen_b_flag.load(Ordering::Acquire),
            ),
            RouteInvalidationOutcome::DropForDeviceChange
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn passive_macos_route_change_preserves_healthy_stream_in_both_notification_orderings() {
        // Live macOS hardware test verifying BOTH notification orderings keep the active stream intact!
        let mut engine = AudioEngine::new(true, 0.05);
        engine.trigger(SoundEvent::YarnDrop);
        assert!(
            engine.is_stream_open() || macos_device_watch::current_default_output_device_id().is_none(),
            "Expected live audio stream on macOS host with a default output device"
        );
        if !engine.is_stream_open() {
            return;
        }
        // Ordering 1: passive CoreAudio watcher fires BEFORE CPAL `DeviceChanged`
        engine
            .passive_mac_route_change_flag
            .store(true, Ordering::Release);
        engine.poll_lifecycle();
        assert!(engine.is_stream_open());
        if let Some(act) = &engine.active {
            act.auto_reroute_count.fetch_add(1, Ordering::Relaxed);
        }
        engine.poll_lifecycle();
        assert!(engine.is_stream_open());
        assert_eq!(engine.telemetry().device_change_drops, 0);
        assert_eq!(engine.telemetry().auto_reroutes, 1);

        // Ordering 2: CPAL `DeviceChanged` fires BEFORE passive CoreAudio watcher
        if let Some(act) = &engine.active {
            act.auto_reroute_count.fetch_add(1, Ordering::Relaxed);
        }
        engine.poll_lifecycle();
        engine
            .passive_mac_route_change_flag
            .store(true, Ordering::Release);
        engine.poll_lifecycle();
        assert!(engine.is_stream_open());
        assert_eq!(engine.telemetry().device_change_drops, 0);
        assert_eq!(engine.telemetry().auto_reroutes, 2);

        // Forced invalidation MUST drop cleanly:
        engine.notify_device_change();
        engine.poll_lifecycle();
        assert!(!engine.is_stream_open());
        assert_eq!(engine.telemetry().device_change_drops, 1);
    }

    #[test]
    fn cpal_error_classification_preserves_healthy_streams_on_xrun_and_auto_reroute() {
        assert_eq!(
            classify_stream_error(ErrorKind::Xrun),
            StreamErrorAction::IgnoreRecoverable
        );
        assert_eq!(
            classify_stream_error(ErrorKind::RealtimeDenied),
            StreamErrorAction::IgnoreRecoverable
        );
        assert_eq!(
            classify_stream_error(ErrorKind::DeviceChanged),
            StreamErrorAction::AutoRerouted
        );
        assert_eq!(
            classify_stream_error(ErrorKind::DeviceNotAvailable),
            StreamErrorAction::DropForDeviceChange
        );
        assert_eq!(
            classify_stream_error(ErrorKind::StreamInvalidated),
            StreamErrorAction::DropForDeviceChange
        );
        assert_eq!(
            classify_stream_error(ErrorKind::BackendError),
            StreamErrorAction::DropFatalWithBackoff
        );
    }

    #[test]
    fn audio_engine_stays_lazy_on_startup_and_detaches_watcher_safely() {
        let mut engine = AudioEngine::new(true, 0.05);
        assert!(!engine.is_stream_open());
        engine.trigger(SoundEvent::YarnDrop);
        engine.notify_device_change();
        engine.poll_lifecycle();
        assert!(!engine.is_stream_open());
        // Drop tests P0-02 CoreAudio serial-queue removal + dispatch_sync_f fence!
        drop(engine);
    }
}
