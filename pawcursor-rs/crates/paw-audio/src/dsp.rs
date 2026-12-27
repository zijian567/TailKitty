//! Zero-allocation deterministic DSP synthesizer for PawCursor v2 (matching `src/engine/soundEngine.ts`).
//!
//! - Exact integer-sample cooldown clock (`sample_index: u64`, closes P2-01 float boundary drift)
//! - Unthrottled `YarnRub` / `YarnDrop` matching `soundEngine.ts` (closes P2-02)
//! - Reference-aligned 3-formant vocal synth & 27Hz respiratory-AM feline purr (closes P2-04)
//! - Inline `[Voice; MAX_VOICES]` storage: ZERO heap allocations on the audio callback hot path

use paw_core::controller::SoundEvent;
use paw_core::rig3d::PawSide;
use std::f64::consts::PI;

const TAU: f64 = PI * 2.0;
pub const MAX_VOICES: usize = 24;
pub const DEFAULT_SILENCE_RELEASE_SEC: f64 = 3.0;
const CHANNEL_COUNT: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
enum CooldownChannel {
    Vocal = 0,
    Paw = 1,
    Purr = 2,
    Dizzy = 3,
    Roll = 4,
}

/// Lock-free commands sent from the main thread to the real-time audio callback via `rtrb`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AudioCommand {
    SetConfig { enabled: bool, volume: f64 },
    Trigger { seq: u64, event: SoundEvent },
    ClearAll { seq: u64 },
}

#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    /// Standard RBJ Audio EQ Cookbook constant-skirt bandpass matching WebAudio `BiquadFilterNode('bandpass')`.
    #[inline]
    fn set_bandpass(&mut self, freq_hz: f64, q: f64, sample_rate: f64) {
        let sr = sample_rate.max(8_000.0);
        let fc = freq_hz.clamp(20.0, sr * 0.45);
        let qv = q.max(0.1);
        let w0 = TAU * fc / sr;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * qv);
        let a0 = 1.0 + alpha;
        let inv_a0 = 1.0 / a0;
        self.b0 = alpha * inv_a0;
        self.b1 = 0.0;
        self.b2 = -alpha * inv_a0;
        self.a1 = (-2.0 * cos_w0) * inv_a0;
        self.a2 = (1.0 - alpha) * inv_a0;
    }

    /// Standard RBJ Audio EQ Cookbook 2nd-order lowpass matching WebAudio `BiquadFilterNode('lowpass')`.
    #[inline]
    fn set_lowpass(&mut self, freq_hz: f64, q: f64, sample_rate: f64) {
        let sr = sample_rate.max(8_000.0);
        let fc = freq_hz.clamp(20.0, sr * 0.45);
        let qv = q.max(0.1);
        let w0 = TAU * fc / sr;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * qv);
        let a0 = 1.0 + alpha;
        let inv_a0 = 1.0 / a0;
        let omc = 1.0 - cos_w0;
        self.b0 = (omc * 0.5) * inv_a0;
        self.b1 = omc * inv_a0;
        self.b2 = (omc * 0.5) * inv_a0;
        self.a1 = (-2.0 * cos_w0) * inv_a0;
        self.a2 = (1.0 - alpha) * inv_a0;
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        if self.z1.abs() < 1e-24 {
            self.z1 = 0.0;
        }
        if self.z2.abs() < 1e-24 {
            self.z2 = 0.0;
        }
        y
    }
}

#[inline]
fn exp_ramp(start: f64, end: f64, frac: f64) -> f64 {
    let f = frac.clamp(0.0, 1.0);
    let s = start.max(1e-6);
    let e = end.max(1e-6);
    s * (e / s).powf(f)
}

#[inline]
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

/// Deterministic fast inline pink-noise generator matching `soundEngine.ts` 3-pole pink filter.
#[derive(Debug, Clone, Copy)]
struct PinkNoiseGen {
    rng: u32,
    b0: f64,
    b1: f64,
    b2: f64,
}

impl PinkNoiseGen {
    fn new(seed: u32) -> Self {
        Self {
            rng: seed.max(1),
            b0: 0.0,
            b1: 0.0,
            b2: 0.0,
        }
    }

    #[inline]
    fn next_u01(&mut self) -> f64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x as f64) / (u32::MAX as f64)
    }

    #[inline]
    fn next_pink(&mut self) -> f64 {
        let w = self.next_u01() * 2.0 - 1.0;
        self.b0 = 0.997 * self.b0 + w * 0.029;
        self.b1 = 0.985 * self.b1 + w * 0.032;
        self.b2 = 0.950 * self.b2 + w * 0.048;
        (self.b0 + self.b1 + self.b2 + w * 0.08) * 1.4
    }
}

#[derive(Debug, Clone, Copy)]
struct VocalVoice {
    t: f64,
    dur: f64,
    f0_base: f64,
    pitch_clamped: f64,
    peak_gain: f64,
    glottis_phase: f64,
    vib_phase: f64,
    f1: Biquad,
    f2: Biquad,
    f3: Biquad,
    coeff_stride: u32,
}

#[derive(Debug, Clone, Copy)]
struct PawTapVoice {
    delay: f64,
    t: f64,
    jitter: f64,
    gain_scale: f64,
    osc_phase: f64,
    brush_bp: Biquad,
}

#[derive(Debug, Clone, Copy)]
struct PurrVoice {
    t: f64,
    dur: f64,
    volume_snap: f64,
    carrier_phase: f64,
    breath_phase: f64,
    lp: Biquad,
}

#[derive(Debug, Clone, Copy)]
struct DizzyVoice {
    t: f64,
    volume_snap: f64,
    osc_phase: f64,
    lfo_phase: f64,
    thud_phase: f64,
}

#[derive(Debug, Clone, Copy)]
struct RollVoice {
    t: f64,
    volume_snap: f64,
    bp: Biquad,
    coeff_stride: u32,
}

#[derive(Debug, Clone, Copy)]
struct YarnRubVoice {
    t: f64,
    volume_snap: f64,
    bp: Biquad,
    coeff_stride: u32,
}

#[derive(Debug, Clone, Copy)]
struct YarnDropVoice {
    t: f64,
    volume_snap: f64,
    phase: f64,
}

#[derive(Debug, Clone, Copy)]
enum Voice {
    Empty,
    Vocal(VocalVoice),
    PawTap(PawTapVoice),
    Purr(PurrVoice),
    Dizzy(DizzyVoice),
    Roll(RollVoice),
    YarnRub(YarnRubVoice),
    YarnDrop(YarnDropVoice),
}

impl Voice {
    #[inline]
    fn is_empty(&self) -> bool {
        matches!(self, Voice::Empty)
    }
}

/// Pure-Rust real-time-safe multi-voice DSP engine (zero heap alloc on render/command hot path).
pub struct SynthEngine {
    sample_rate: f64,
    inv_sr: f64,
    enabled: bool,
    volume: f64,
    /// Exact integer sample clock (eliminates float accumulation drift at cooldown boundaries, P2-01!).
    sample_index: u64,
    last_channel_sample: [Option<u64>; CHANNEL_COUNT],
    noise: PinkNoiseGen,
    voices: [Voice; MAX_VOICES],
    next_steal: usize,
    silent_samples: u64,
    last_acked_seq: u64,
}

impl SynthEngine {
    pub fn new(sample_rate: u32, seed: u32) -> Self {
        let sr = (sample_rate.max(8_000)) as f64;
        Self {
            sample_rate: sr,
            inv_sr: 1.0 / sr,
            enabled: true,
            volume: 0.72,
            sample_index: 0,
            last_channel_sample: [None; CHANNEL_COUNT],
            noise: PinkNoiseGen::new(seed),
            voices: [Voice::Empty; MAX_VOICES],
            next_steal: 0,
            silent_samples: 0,
            last_acked_seq: 0,
        }
    }

    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    pub fn sample_index(&self) -> u64 {
        self.sample_index
    }

    pub fn clock_sec(&self) -> f64 {
        (self.sample_index as f64) * self.inv_sr
    }

    pub fn last_acked_seq(&self) -> u64 {
        self.last_acked_seq
    }

    pub fn silent_samples(&self) -> u64 {
        self.silent_samples
    }

    pub fn silent_seconds(&self) -> f64 {
        (self.silent_samples as f64) * self.inv_sr
    }

    pub fn active_voice_count(&self) -> usize {
        self.voices.iter().filter(|v| !v.is_empty()).count()
    }

    pub fn is_idle_for_release(&self, timeout_sec: f64) -> bool {
        self.active_voice_count() == 0 && self.silent_seconds() >= timeout_sec.max(0.0)
    }

    pub fn set_config(&mut self, enabled: bool, volume: f64) {
        self.enabled = enabled;
        self.volume = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            0.72
        };
        if !self.enabled || self.volume <= 0.01 {
            self.clear_voices();
        }
    }

    pub fn clear_voices(&mut self) {
        for v in &mut self.voices {
            *v = Voice::Empty;
        }
    }

    pub fn handle_command(&mut self, cmd: AudioCommand) {
        match cmd {
            AudioCommand::SetConfig { enabled, volume } => self.set_config(enabled, volume),
            AudioCommand::Trigger { seq, event } => {
                self.last_acked_seq = self.last_acked_seq.max(seq);
                self.trigger(event);
            }
            AudioCommand::ClearAll { seq } => {
                self.last_acked_seq = self.last_acked_seq.max(seq);
                self.clear_voices();
            }
        }
    }

    fn allow_channel(&mut self, ch: CooldownChannel, cooldown_ms: u64) -> bool {
        let idx = ch as usize;
        let cooldown_samples = ((cooldown_ms as f64) * 0.001 * self.sample_rate).round() as u64;
        if let Some(prev) = self.last_channel_sample[idx] {
            if self.sample_index.saturating_sub(prev) < cooldown_samples {
                return false;
            }
        }
        self.last_channel_sample[idx] = Some(self.sample_index);
        true
    }

    fn alloc_voice(&mut self, voice: Voice) {
        self.silent_samples = 0;
        for slot in &mut self.voices {
            if slot.is_empty() {
                *slot = voice;
                return;
            }
        }
        let idx = self.next_steal % MAX_VOICES;
        self.next_steal = self.next_steal.wrapping_add(1);
        self.voices[idx] = voice;
    }

    /// Triggers a `SoundEvent` matching `src/engine/soundEngine.ts` per-channel cooldowns
    /// (`Vocal` 100ms, `Paw` 40ms, `Purr` 350ms, `Dizzy` 400ms, `Roll` 140ms; `YarnRub`/`YarnDrop` unthrottled).
    pub fn trigger(&mut self, event: SoundEvent) {
        if !self.enabled || self.volume <= 0.01 {
            return;
        }
        match event {
            SoundEvent::Vocal {
                pitch_factor,
                quiet,
            } => {
                if !self.allow_channel(CooldownChannel::Vocal, 100) {
                    return;
                }
                let pf = if pitch_factor.is_finite() {
                    pitch_factor.clamp(0.4, 2.5)
                } else {
                    0.92
                };
                let jitter = 0.95 + self.noise.next_u01() * 0.10;
                let f0_base = (if quiet { 610.0 } else { 540.0 }) * pf * jitter;
                let dur = if quiet { 0.24 } else { 0.44 };
                let pitch_clamped = pf.clamp(0.75, 1.25);
                let peak_gain = (if quiet { 0.20 } else { 0.30 }) * self.volume;
                let mut f1 = Biquad::default();
                let mut f2 = Biquad::default();
                let mut f3 = Biquad::default();
                f1.set_bandpass(640.0 * pitch_clamped, 4.2, self.sample_rate);
                f2.set_bandpass(1350.0 * pitch_clamped, 5.5, self.sample_rate);
                f3.set_bandpass(2700.0 * pitch_clamped, 6.0, self.sample_rate);
                self.alloc_voice(Voice::Vocal(VocalVoice {
                    t: 0.0,
                    dur,
                    f0_base,
                    pitch_clamped,
                    peak_gain,
                    glottis_phase: 0.0,
                    vib_phase: 0.0,
                    f1,
                    f2,
                    f3,
                    coeff_stride: 0,
                }));
            }
            SoundEvent::PawTap { side } => {
                if !self.allow_channel(CooldownChannel::Paw, 40) {
                    return;
                }
                let spawn_pat = |this: &mut Self, delay: f64, gain_scale: f64| {
                    let jitter = 0.92 + this.noise.next_u01() * 0.16;
                    let mut brush_bp = Biquad::default();
                    brush_bp.set_bandpass(950.0 * jitter, 1.4, this.sample_rate);
                    this.alloc_voice(Voice::PawTap(PawTapVoice {
                        delay,
                        t: 0.0,
                        jitter,
                        gain_scale: gain_scale * this.volume,
                        osc_phase: 0.0,
                        brush_bp,
                    }));
                };
                match side {
                    PawSide::Both => {
                        spawn_pat(self, 0.0, 1.0);
                        spawn_pat(self, 0.045, 0.85);
                    }
                    PawSide::Left => spawn_pat(self, 0.0, 0.95),
                    PawSide::Right => spawn_pat(self, 0.0, 1.0),
                }
            }
            SoundEvent::Purr { duration_sec } => {
                if !self.allow_channel(CooldownChannel::Purr, 350) {
                    return;
                }
                let dur = if duration_sec.is_finite() {
                    duration_sec.clamp(0.25, 4.0)
                } else {
                    1.2
                };
                let mut lp = Biquad::default();
                lp.set_lowpass(190.0, 2.6, self.sample_rate);
                self.alloc_voice(Voice::Purr(PurrVoice {
                    t: 0.0,
                    dur,
                    volume_snap: self.volume,
                    carrier_phase: 0.0,
                    breath_phase: 0.0,
                    lp,
                }));
            }
            SoundEvent::Dizzy => {
                if !self.allow_channel(CooldownChannel::Dizzy, 400) {
                    return;
                }
                self.alloc_voice(Voice::Dizzy(DizzyVoice {
                    t: 0.0,
                    volume_snap: self.volume,
                    osc_phase: 0.0,
                    lfo_phase: 0.0,
                    thud_phase: 0.0,
                }));
            }
            SoundEvent::Roll => {
                if !self.allow_channel(CooldownChannel::Roll, 140) {
                    return;
                }
                let mut bp = Biquad::default();
                bp.set_bandpass(360.0, 1.8, self.sample_rate);
                self.alloc_voice(Voice::Roll(RollVoice {
                    t: 0.0,
                    volume_snap: self.volume,
                    bp,
                    coeff_stride: 0,
                }));
            }
            // P2-02: YarnRub and YarnDrop have no cooldown gate in reference `soundEngine.ts`!
            SoundEvent::YarnRub => {
                let mut bp = Biquad::default();
                bp.set_bandpass(680.0, 2.2, self.sample_rate);
                self.alloc_voice(Voice::YarnRub(YarnRubVoice {
                    t: 0.0,
                    volume_snap: self.volume,
                    bp,
                    coeff_stride: 0,
                }));
            }
            SoundEvent::YarnDrop => {
                self.alloc_voice(Voice::YarnDrop(YarnDropVoice {
                    t: 0.0,
                    volume_snap: self.volume,
                    phase: 0.0,
                }));
            }
        }
    }

    #[inline]
    fn step_sample(&mut self) -> f32 {
        let dt = self.inv_sr;
        let sr = self.sample_rate;
        self.sample_index = self.sample_index.wrapping_add(1);

        let mut any_active = false;
        let mut mix = 0.0f64;

        for idx in 0..MAX_VOICES {
            match &mut self.voices[idx] {
                Voice::Empty => {}
                Voice::Vocal(v) => {
                    if v.t > v.dur + 0.04 {
                        self.voices[idx] = Voice::Empty;
                        continue;
                    }
                    any_active = true;
                    let t = v.t;
                    let dur = v.dur;

                    if v.coeff_stride == 0 {
                        let p = v.pitch_clamped;
                        let (f1_hz, f2_hz, f3_hz) = if t <= dur * 0.32 {
                            let frac = t / (dur * 0.32).max(1e-5);
                            (
                                exp_ramp(640.0 * p, 1080.0 * p, frac),
                                exp_ramp(1350.0 * p, 2350.0 * p, frac),
                                exp_ramp(2700.0 * p, 3100.0 * p, frac),
                            )
                        } else {
                            let frac = (t - dur * 0.32) / (dur * 0.68).max(1e-5);
                            (
                                exp_ramp(1080.0 * p, 460.0 * p, frac),
                                exp_ramp(2350.0 * p, 980.0 * p, frac),
                                exp_ramp(3100.0 * p, 2300.0 * p, frac),
                            )
                        };
                        v.f1.set_bandpass(f1_hz, 4.2, sr);
                        v.f2.set_bandpass(f2_hz, 5.5, sr);
                        v.f3.set_bandpass(f3_hz, 6.0, sr);
                    }
                    v.coeff_stride = (v.coeff_stride + 1) & 15;

                    let f0 = if t <= dur * 0.28 {
                        exp_ramp(v.f0_base * 0.86, v.f0_base * 1.28, t / (dur * 0.28).max(1e-5))
                    } else if t <= dur * 0.62 {
                        exp_ramp(
                            v.f0_base * 1.28,
                            v.f0_base * 1.06,
                            (t - dur * 0.28) / (dur * 0.34).max(1e-5),
                        )
                    } else {
                        exp_ramp(
                            v.f0_base * 1.06,
                            v.f0_base * 0.72,
                            (t - dur * 0.62) / (dur * 0.38).max(1e-5),
                        )
                    };
                    v.vib_phase = (v.vib_phase + 6.2 * dt) % 1.0;
                    let vib = (v.vib_phase * TAU).sin() * (v.f0_base * 0.018);
                    v.glottis_phase = (v.glottis_phase + (f0 + vib).max(30.0) * dt) % 1.0;
                    let saw = 2.0 * v.glottis_phase - 1.0;
                    let breath = self.noise.next_pink() * 0.14;
                    let src = saw + breath;

                    let formants = v.f1.process(src) * 0.75
                        + v.f2.process(src) * 0.48
                        + v.f3.process(src) * 0.18;

                    // Matches soundEngine.ts exact envelope (`setValueAtTime` hold until 0.45*dur then exp decay, P2-04)
                    let env = if t < 0.045 {
                        exp_ramp(0.0001, v.peak_gain, t / 0.045)
                    } else if t < dur * 0.45 {
                        v.peak_gain
                    } else if t < dur {
                        exp_ramp(
                            v.peak_gain * 0.9,
                            0.0001,
                            (t - dur * 0.45) / (dur * 0.55).max(1e-5),
                        )
                    } else {
                        0.0
                    };
                    mix += formants * env;
                    v.t += dt;
                }
                Voice::PawTap(v) => {
                    if v.delay > 0.0 {
                        any_active = true;
                        v.delay -= dt;
                        continue;
                    }
                    if v.t > 0.070 {
                        self.voices[idx] = Voice::Empty;
                        continue;
                    }
                    any_active = true;
                    let t = v.t;
                    let freq = exp_ramp(190.0 * v.jitter, 68.0 * v.jitter, t / 0.055);
                    v.osc_phase = (v.osc_phase + freq * dt) % 1.0;
                    let pad_env = if t < 0.062 {
                        exp_ramp(0.16 * v.gain_scale, 0.0001, t / 0.062)
                    } else {
                        0.0
                    };
                    let pad = (v.osc_phase * TAU).sin() * pad_env;

                    let brush = if t < 0.055 {
                        let b_env = exp_ramp(0.12 * v.gain_scale, 0.0001, t / 0.045);
                        v.brush_bp.process(self.noise.next_pink()) * b_env
                    } else {
                        0.0
                    };
                    mix += pad + brush;
                    v.t += dt;
                }
                Voice::Purr(v) => {
                    if v.t > v.dur + 0.04 {
                        self.voices[idx] = Voice::Empty;
                        continue;
                    }
                    any_active = true;
                    let t = v.t;
                    let dur = v.dur;
                    // 27Hz warm feline purr carrier + 1.6Hz additive respiratory AM (matching soundEngine.ts, P2-04)
                    v.carrier_phase = (v.carrier_phase + 27.0 * dt) % 1.0;
                    v.breath_phase = (v.breath_phase + 1.6 * dt) % 1.0;
                    let saw = 2.0 * v.carrier_phase - 1.0;
                    let filtered = v.lp.process(saw);

                    let base_env = if t < 0.18 {
                        exp_ramp(0.0001, 0.14 * v.volume_snap, t / 0.18)
                    } else if t < dur * 0.72 {
                        0.14 * v.volume_snap
                    } else if t < dur {
                        exp_ramp(
                            0.12 * v.volume_snap,
                            0.0001,
                            (t - dur * 0.72) / (dur * 0.28).max(1e-5),
                        )
                    } else {
                        // P2-R2-04: Web Audio `exponentialRampToValueAtTime(0.0001, dur)` holds
                        // `0.0001` through oscillator stop at `dur + 0.04`!
                        0.0001
                    };
                    // P2-R2-04: Exact soundEngine.ts:282-297 parity — signed additive AM continuing
                    // through the full `dur + 0.04` tail (no artificial clamp at 0).
                    let breath_am = (v.breath_phase * TAU).sin() * (0.06 * v.volume_snap);
                    let env = base_env + breath_am;
                    mix += filtered * env;
                    v.t += dt;
                }
                Voice::Dizzy(v) => {
                    if v.t > 0.60 {
                        self.voices[idx] = Voice::Empty;
                        continue;
                    }
                    any_active = true;
                    let t = v.t;
                    let mut s = 0.0;
                    if t < 0.58 {
                        let base_f = exp_ramp(480.0, 220.0, t / 0.56);
                        v.lfo_phase = (v.lfo_phase + 13.0 * dt) % 1.0;
                        let f = (base_f + (v.lfo_phase * TAU).sin() * 42.0).max(40.0);
                        v.osc_phase = (v.osc_phase + f * dt) % 1.0;
                        let tri = 4.0 * (v.osc_phase - 0.5).abs() - 1.0;
                        let env = if t < 0.06 {
                            exp_ramp(0.0001, 0.13 * v.volume_snap, t / 0.06)
                        } else {
                            exp_ramp(0.13 * v.volume_snap, 0.0001, (t - 0.06) / 0.52)
                        };
                        s += tri * env;
                    }
                    if t >= 0.44 && t < 0.58 {
                        let lt = t - 0.44;
                        let tf = exp_ramp(130.0, 48.0, lt / 0.12);
                        v.thud_phase = (v.thud_phase + tf * dt) % 1.0;
                        let tenv = exp_ramp(0.16 * v.volume_snap, 0.0001, lt / 0.14);
                        s += (v.thud_phase * TAU).sin() * tenv;
                    }
                    mix += s;
                    v.t += dt;
                }
                Voice::Roll(v) => {
                    if v.t > 0.32 {
                        self.voices[idx] = Voice::Empty;
                        continue;
                    }
                    any_active = true;
                    let t = v.t;
                    if v.coeff_stride == 0 {
                        let f = if t <= 0.14 {
                            exp_ramp(360.0, 680.0, t / 0.14)
                        } else {
                            exp_ramp(680.0, 290.0, (t - 0.14) / 0.14)
                        };
                        v.bp.set_bandpass(f, 1.8, sr);
                    }
                    v.coeff_stride = (v.coeff_stride + 1) & 15;
                    let env = if t < 0.05 {
                        exp_ramp(0.0001, 0.16 * v.volume_snap, t / 0.05)
                    } else if t < 0.30 {
                        exp_ramp(0.16 * v.volume_snap, 0.0001, (t - 0.05) / 0.25)
                    } else {
                        0.0
                    };
                    mix += v.bp.process(self.noise.next_pink()) * env;
                    v.t += dt;
                }
                Voice::YarnRub(v) => {
                    if v.t > 0.18 {
                        self.voices[idx] = Voice::Empty;
                        continue;
                    }
                    any_active = true;
                    let t = v.t;
                    if v.coeff_stride == 0 {
                        let f = lerp(680.0, 1120.0, t / 0.14);
                        v.bp.set_bandpass(f, 2.2, sr);
                    }
                    v.coeff_stride = (v.coeff_stride + 1) & 15;
                    let env = if t < 0.04 {
                        exp_ramp(0.0001, 0.14 * v.volume_snap, t / 0.04)
                    } else if t < 0.16 {
                        exp_ramp(0.14 * v.volume_snap, 0.0001, (t - 0.04) / 0.12)
                    } else {
                        0.0
                    };
                    mix += v.bp.process(self.noise.next_pink()) * env;
                    v.t += dt;
                }
                Voice::YarnDrop(v) => {
                    if v.t > 0.11 {
                        self.voices[idx] = Voice::Empty;
                        continue;
                    }
                    any_active = true;
                    let t = v.t;
                    let f = exp_ramp(175.0, 92.0, t / 0.09);
                    v.phase = (v.phase + f * dt) % 1.0;
                    let env = if t < 0.10 {
                        exp_ramp(0.12 * v.volume_snap, 0.0001, t / 0.10)
                    } else {
                        0.0
                    };
                    mix += (v.phase * TAU).sin() * env;
                    v.t += dt;
                }
            }
        }

        if any_active && self.enabled && self.volume > 0.01 {
            self.silent_samples = 0;
            let limited = if mix.is_finite() {
                mix.tanh().clamp(-1.0, 1.0)
            } else {
                0.0
            };
            limited as f32
        } else {
            self.silent_samples = self.silent_samples.saturating_add(1);
            0.0
        }
    }

    /// Renders `out.len() / channels` interleaved stereo/multi-channel frames with ZERO heap allocations.
    pub fn render_interleaved_f32(&mut self, out: &mut [f32], channels: usize) {
        let ch = channels.max(1);
        for frame in out.chunks_exact_mut(ch) {
            let s = self.step_sample();
            for sample in frame.iter_mut() {
                *sample = s;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render_event_mono(ev: SoundEvent, dur_sec: f64, sr: u32) -> Vec<f32> {
        let mut s = SynthEngine::new(sr, 0x5041_5732);
        s.set_config(true, 0.85);
        s.trigger(ev);
        let n = ((sr as f64) * dur_sec).ceil() as usize;
        let mut out = vec![0.0f32; n];
        s.render_interleaved_f32(&mut out, 1);
        out
    }

    #[test]
    fn all_seven_sound_events_produce_finite_bounded_audible_waveforms() {
        let events = [
            ("vocal_loud", SoundEvent::Vocal { pitch_factor: 0.92, quiet: false }, 0.55),
            ("vocal_quiet", SoundEvent::Vocal { pitch_factor: 1.45, quiet: true }, 0.35),
            ("paw_left", SoundEvent::PawTap { side: PawSide::Left }, 0.12),
            ("paw_both", SoundEvent::PawTap { side: PawSide::Both }, 0.16),
            ("purr", SoundEvent::Purr { duration_sec: 1.2 }, 1.30),
            ("dizzy", SoundEvent::Dizzy, 0.65),
            ("roll", SoundEvent::Roll, 0.36),
            ("yarn_rub", SoundEvent::YarnRub, 0.22),
            ("yarn_drop", SoundEvent::YarnDrop, 0.15),
        ];

        for (label, ev, dur) in events {
            let buf = render_event_mono(ev, dur, 48_000);
            let mut peak = 0.0f32;
            let mut sum_sq = 0.0f64;
            for &x in &buf {
                assert!(x.is_finite(), "{label}: non-finite sample {x}");
                peak = peak.max(x.abs());
                sum_sq += (x as f64) * (x as f64);
            }
            let rms = (sum_sq / (buf.len() as f64)).sqrt();
            assert!(peak <= 1.0, "{label}: peak {peak} exceeded 1.0");
            assert!(peak > 0.005, "{label}: peak {peak} too quiet / silent!");
            assert!(rms > 0.0005, "{label}: rms {rms} too low!");
        }
    }

    #[test]
    fn purr_verifies_27hz_fundamental_and_1_6hz_respiratory_am_modulation() {
        let sr = 48_000u32;
        // Render through `dur + 0.04` (1.24s) to cover the exact Web Audio tail window (`P2-R2-04`)!
        let buf = render_event_mono(SoundEvent::Purr { duration_sec: 1.2 }, 1.25, sr);
        let start = (sr as f64 * 0.20) as usize;
        let end = (sr as f64 * 0.85) as usize;
        let dft_mag = |freq_hz: f64| -> f64 {
            let mut re = 0.0;
            let mut im = 0.0;
            for (k, &x) in buf[start..end].iter().enumerate() {
                let ang = TAU * freq_hz * (k as f64) / (sr as f64);
                re += (x as f64) * ang.cos();
                im -= (x as f64) * ang.sin();
            }
            (re * re + im * im).sqrt() / ((end - start) as f64)
        };
        let mag_27 = dft_mag(27.0);
        let mag_54 = dft_mag(54.0);
        let mag_1k = dft_mag(1000.0);
        assert!(
            mag_27 > mag_1k * 20.0 && mag_54 > mag_1k * 10.0,
            "Purr must concentrate energy at 27Hz/54Hz lowpass harmonics (27Hz={mag_27:.5}, 54Hz={mag_54:.5}, 1kHz={mag_1k:.5})"
        );

        // Explicitly verify 1.6 Hz respiratory AM modulation (period = 0.625s: trough @ 0.469s, peak @ 0.781s)!
        let window_rms = |center_sec: f64| -> f64 {
            let half = (sr as f64 * 0.04) as usize;
            let c = (sr as f64 * center_sec) as usize;
            let s = &buf[c - half..c + half];
            (s.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / (s.len() as f64)).sqrt()
        };
        let rms_trough = window_rms(0.469); // sin(2*pi*1.6*0.469) ≈ -1.0 -> env ≈ 0.08 * vol
        let rms_peak = window_rms(0.781);   // sin(2*pi*1.6*0.781) ≈ +1.0 -> env ≈ 0.20 * vol
        assert!(
            rms_peak > rms_trough * 1.8,
            "Purr must exhibit 1.6Hz respiratory AM modulation (peak RMS={rms_peak:.5}, trough RMS={rms_trough:.5})"
        );

        // P2-R2-04 & P2-R5-04: Verify exact `base_env = 0.0001` Web Audio hold in the `dur..dur+0.04` tail!
        // Because the 1.6 Hz breath oscillator advances its phase before sampling, for `dur = 1.23s`
        // at 48 kHz:
        // - sample 59999 (`phase = 60000/48000 = 1.25s`, `sin(4π) ≈ 0`): `base_env=0.0001` yields ~4.85e-5,
        //   whereas a regressed `base_env=0.0` mutant collapses to ~3.1e-14!
        // - sample 60000 (`phase = 60001/48000`): `base_env=0.0001` yields ~5.38e-5 vs ~5.19e-6 for zero-base!
        let tail_buf = render_event_mono(SoundEvent::Purr { duration_sec: 1.23 }, 1.28, sr);
        let zc_exact_idx = (sr as f64 * 1.25).round() as usize - 1; // index 59999 (exact sin(4π))
        let zc_next_idx = zc_exact_idx + 1; // index 60000
        let sample_59999 = tail_buf[zc_exact_idx].abs();
        let sample_60000 = tail_buf[zc_next_idx].abs();
        assert!(
            sample_59999 > 2e-5 && sample_59999 < 5e-4,
            "At exact breath zero-crossing (sample {zc_exact_idx}), base_env=0.0001 must produce ~4.85e-5 vs ~3e-14 zero-base mutant (got {sample_59999})"
        );
        assert!(
            sample_60000 > 2e-5 && sample_60000 < 5e-4,
            "At sample {zc_next_idx} in tail, base_env=0.0001 must produce ~5.38e-5 vs ~5.19e-6 zero-base mutant (got {sample_60000})"
        );
        let post_stop = (sr as f64 * 1.275) as usize;
        assert_eq!(tail_buf[post_stop], 0.0, "Purr must reach exact silence after dur+0.04");
    }

    #[test]
    fn vocal_exhibits_all_three_formant_bands_shifting_with_pitch_factor() {
        let sr = 48_000u32;
        let low = render_event_mono(SoundEvent::Vocal { pitch_factor: 0.80, quiet: false }, 0.45, sr);
        let high = render_event_mono(SoundEvent::Vocal { pitch_factor: 1.20, quiet: false }, 0.45, sr);
        let band_energy = |sig: &[f32], f_lo: f64, f_hi: f64| -> f64 {
            // Measure in peak vowel window 0.08s..0.22s
            let s0 = (sr as f64 * 0.08) as usize;
            let s1 = (sr as f64 * 0.22) as usize;
            let mut acc = 0.0;
            let steps = 8;
            for k in 0..steps {
                let f = f_lo + (f_hi - f_lo) * ((k as f64) / ((steps - 1) as f64));
                let mut re = 0.0;
                let mut im = 0.0;
                for (i, &x) in sig[s0..s1].iter().enumerate() {
                    let ang = TAU * f * (i as f64) / (sr as f64);
                    re += (x as f64) * ang.cos();
                    im -= (x as f64) * ang.sin();
                }
                acc += (re * re + im * im).sqrt() / ((s1 - s0) as f64);
            }
            acc / (steps as f64)
        };
        // All 3 formant regions (F1 ~700-1300Hz, F2 ~1500-2800Hz, F3 ~2500-3700Hz) carry measurable spectral energy!
        assert!(band_energy(&low, 600.0, 1100.0) > 1e-4, "Missing F1 vocal band");
        assert!(band_energy(&low, 1300.0, 2200.0) > 5e-5, "Missing F2 vocal band");
        assert!(band_energy(&high, 2700.0, 3800.0) > 1e-5, "Missing F3 vocal band");
        // Higher pitch_factor shifts upper-band F3 energy up relative to low pitch_factor
        assert!(
            band_energy(&high, 2900.0, 3900.0) > band_energy(&low, 2900.0, 3900.0),
            "Vocal formant frequencies must scale upward with pitch_factor"
        );
    }

    #[test]
    fn exact_integer_sample_cooldown_boundaries_and_unthrottled_yarn_events() {
        let mut s = SynthEngine::new(48_000, 13);
        s.set_config(true, 0.8);
        assert_eq!(s.sample_index(), 0);

        // P1-35: fires at t=0
        s.trigger(SoundEvent::Vocal { pitch_factor: 0.92, quiet: false });
        assert_eq!(s.active_voice_count(), 1);
        // Immediate duplicate blocked
        s.trigger(SoundEvent::Vocal { pitch_factor: 0.92, quiet: false });
        assert_eq!(s.active_voice_count(), 1);

        // P2-01: Advance EXACTLY 4,800 samples (100ms @ 48kHz) -> integer boundary MUST accept immediately!
        let mut scratch = vec![0.0f32; 4_800];
        s.render_interleaved_f32(&mut scratch, 1);
        assert_eq!(s.sample_index(), 4_800);
        s.trigger(SoundEvent::Vocal { pitch_factor: 1.0, quiet: false });
        assert_eq!(
            s.active_voice_count(),
            2,
            "Exact 4,800-sample (100ms @ 48kHz) vocal cooldown boundary must not fail due to float drift!"
        );

        // P2-02: YarnRub and YarnDrop are NOT throttled by cooldown (matching soundEngine.ts)
        let before = s.active_voice_count();
        s.trigger(SoundEvent::YarnRub);
        s.trigger(SoundEvent::YarnRub);
        s.trigger(SoundEvent::YarnDrop);
        s.trigger(SoundEvent::YarnDrop);
        assert_eq!(s.active_voice_count(), before + 4);
    }

    #[test]
    fn mute_and_zero_volume_produce_exact_silence_and_3s_idle_release_triggers() {
        let mut s = SynthEngine::new(48_000, 42);
        s.set_config(false, 0.8);
        s.trigger(SoundEvent::Vocal { pitch_factor: 0.92, quiet: false });
        assert_eq!(s.active_voice_count(), 0);

        let mut buf = vec![0.0f32; 48_000 * 2];
        s.render_interleaved_f32(&mut buf, 2);
        assert!(buf.iter().all(|&x| x == 0.0));
        assert!(!s.is_idle_for_release(DEFAULT_SILENCE_RELEASE_SEC));

        let mut buf2 = vec![0.0f32; (48_000 * 205 / 100) * 2];
        s.render_interleaved_f32(&mut buf2, 2);
        assert!(s.is_idle_for_release(DEFAULT_SILENCE_RELEASE_SEC));

        s.set_config(true, 0.7);
        s.trigger(SoundEvent::YarnDrop);
        assert!(!s.is_idle_for_release(DEFAULT_SILENCE_RELEASE_SEC));
        assert_eq!(s.silent_samples(), 0);
    }
}
