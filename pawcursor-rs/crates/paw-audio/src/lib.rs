//! Offline deterministic acoustic pet sound synthesizer (`paw-audio`, RFC v2.1 Section 1.1 & M4).
//!
//! - 100% procedural DSP matching `src/engine/soundEngine.ts` with exact integer-sample cooldowns
//! - Lock-free `rtrb` SPSC command ring buffer with bounded per-callback drain (`MAX_CMDS_PER_CALLBACK`)
//!   and ZERO heap allocations across F32/I16/U16 real-time callbacks (`tests/rt_alloc_zero.rs`)
//! - Sequence-acknowledged zero-race 3.0s silence auto-drop (`drop(stream)`)
//! - Safe CoreAudio block listener on a private serial dispatch queue (with `dispatch_sync_f` fence
//!   on detach, leak-on-detach-failure safety, and `AudioDeviceID` fallback if registration fails)
//! - Unique endpoint `cpal::DeviceId` tracking on Windows & macOS via `cpal 0.18` (zero CFString /
//!   WASAPI handle leaks)

pub mod dsp;
pub mod engine;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{MacAudio, MacAudioStatus};

pub use dsp::{AudioCommand, SynthEngine, DEFAULT_SILENCE_RELEASE_SEC, MAX_VOICES};
pub use engine::{
    classify_stream_error, pack_rt_state, process_audio_callback_f32, process_audio_callback_i16,
    process_audio_callback_u16, seq32_has_acked, unpack_rt_state, AudioEngine, AudioEngineState,
    AudioStreamLifecycle, AudioTelemetry, StreamErrorAction, MAX_CMDS_PER_CALLBACK,
};
