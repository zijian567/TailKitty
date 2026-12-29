//! Deterministic Pure-Rust `PetController` matching `src/engine/controller.ts` in full `f64`.
//! Includes 24ms FOH EMA cursor velocity, gesture-relative 8ms shake resampler, continuous linear
//! signed scroll momentum, critically damped springs, world-pinned anti-skate foot locking,
//! hybrid grab-and-drag IK, click-strike IK, additive meow, guided demos, and an audio-agnostic
//! `SoundEvent` queue consumed by `paw-audio`.

use crate::clips::{evaluate_clip_pose, ClipEvalDynamics};
use crate::rig3d::{
    blend_poses, lerp_vec3, quintic_blend_factor, rotate_head_point, sin_pitch, solve_two_bone_ik,
    unproject_screen_to_local, PawSide, RigPose3D, SpeechBubbleVfx, Vec3,
};
use crate::species::{SpeciesProfile, BLACK_CAT, RENDER_SCALE};
use crate::types::{
    angle_to_direction8, ActionTriggerId, ClipId, Direction8, Mulberry32, PetSettings, TAU,
};
use crate::yarn::YarnBallPhysics;
use std::collections::VecDeque;
use std::f64::consts::PI;

#[inline]
fn normalize_angle(rad: f64) -> f64 {
    let mut a = ((rad % TAU) + TAU) % TAU;
    if a > PI {
        a -= TAU;
    }
    a
}

#[inline]
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if !v.is_finite() {
        return lo;
    }
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

#[inline]
fn wrap01(v: f64) -> f64 {
    ((v % 1.0) + 1.0) % 1.0
}

fn step_critical_spring(pos: f64, vel: f64, target: f64, omega: f64, dt: f64) -> (f64, f64) {
    if !pos.is_finite() || !vel.is_finite() {
        return (target, 0.0);
    }
    let offset = pos - target;
    let temp = (vel + omega * offset) * dt;
    let decay = (-omega * dt).exp();
    let next_pos = target + (offset + temp) * decay;
    let next_vel = (vel - omega * temp) * decay;
    if !next_pos.is_finite() || !next_vel.is_finite() {
        return (target, 0.0);
    }
    (next_pos, next_vel)
}

/// Restore the authored link lengths after mixing two chains with different tangents.
/// Read each original tangent before overwriting its endpoint, so an adjusted link
/// cannot pull its successor back toward the old, shorter chain.
fn restore_cat_tail(pose: &mut RigPose3D, length: f64) {
    let stride = length / (pose.tail.len() - 1) as f64;
    let mut previous = pose.tail[0];
    let mut root = previous;
    let mut tangent = Vec3::new(0.0, 0.0, -stride);
    for point in &mut pose.tail[1..] {
        let dx = point.x - previous.x;
        let dy = point.y - previous.y;
        let dz = point.z - previous.z;
        previous = *point;
        let norm = (dx * dx + dy * dy + dz * dz).sqrt();
        if norm > 1e-8 {
            let k = stride / norm;
            tangent = Vec3::new(dx * k, dy * k, dz * k);
        }
        *point = Vec3::new(root.x + tangent.x, root.y + tangent.y, root.z + tangent.z);
        root = *point;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundGroup {
    Interaction,
    Character,
}

/// User-facing sounds. A drag starts with a rub and ends with a drop, both
/// of which must obey the same switch, level and cancellation boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundKind {
    Click,
    Scroll,
    Drag,
    Meow,
    Purr,
    Dizzy,
}

impl SoundKind {
    pub const ALL: [Self; 6] = [
        Self::Click, Self::Scroll, Self::Drag, Self::Meow, Self::Purr, Self::Dizzy,
    ];

    pub const fn group(self) -> SoundGroup {
        match self {
            Self::Click | Self::Scroll | Self::Drag => SoundGroup::Interaction,
            Self::Meow | Self::Purr | Self::Dizzy => SoundGroup::Character,
        }
    }

    /// A representative live event for the preview buttons and sliders.
    pub const fn event(self) -> SoundEvent {
        self.event_for(&BLACK_CAT)
    }

    pub const fn event_for(self, species: &SpeciesProfile) -> SoundEvent {
        match self {
            Self::Click => SoundEvent::PawTap { side: PawSide::Left },
            Self::Scroll => SoundEvent::Roll,
            Self::Drag => SoundEvent::YarnRub,
            Self::Meow => SoundEvent::Vocal {
                pitch_factor: species.vocal_pitch_factor,
                quiet: false,
            },
            Self::Purr => SoundEvent::Purr { duration_sec: 1.3 },
            Self::Dizzy => SoundEvent::Dizzy,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SoundEvent {
    Vocal { pitch_factor: f64, quiet: bool },
    PawTap { side: PawSide },
    Purr { duration_sec: f64 },
    Dizzy,
    Roll,
    YarnRub,
    YarnDrop,
}

impl SoundEvent {
    pub const fn kind(self) -> SoundKind {
        match self {
            Self::PawTap { .. } => SoundKind::Click,
            Self::Roll => SoundKind::Scroll,
            Self::YarnRub | Self::YarnDrop => SoundKind::Drag,
            Self::Vocal { .. } => SoundKind::Meow,
            Self::Purr { .. } => SoundKind::Purr,
            Self::Dizzy => SoundKind::Dizzy,
        }
    }

    pub const fn group(self) -> SoundGroup {
        self.kind().group()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrabSource {
    ManualYarn,
    DesktopFile,
    DesktopPointer,
    GuidedYarn,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrabOptions {
    pub height: f64,
    pub dy: f64,
    pub source: GrabSource,
}

impl Default for GrabOptions {
    fn default() -> Self {
        Self {
            height: 2.0,
            dy: 0.0,
            source: GrabSource::DesktopFile,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClickRipple {
    pub x: f64,
    pub y: f64,
    pub started_at: f64,
    pub duration: f64,
    pub scale_mult: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetRipple {
    pub x: f64,
    pub y: f64,
    pub alpha: f64,
}

#[derive(Debug, Clone, Copy)]
struct QueuedClick {
    button: i32,
    x: f64,
    y: f64,
    expires_at: f64,
}

#[derive(Debug, Clone, Copy)]
struct StrokeSegment {
    dx: f64,
    dy: f64,
    len: f64,
    start_time: f64,
    end_time: f64,
}

#[derive(Debug, Clone, Copy)]
struct SamplePt {
    x: f64,
    y: f64,
    t: f64,
}

#[derive(Debug, Clone, Copy)]
struct FootPinState {
    initialized: bool,
    sx: f64,
    sy: f64,
    stepping: bool,
    start_sx: f64,
    start_sy: f64,
    target_sx: f64,
    target_sy: f64,
    step_elapsed: f64,
    step_duration: f64,
    was_grounded: bool,
    release_blend: f64,
}

impl Default for FootPinState {
    fn default() -> Self {
        Self {
            initialized: false,
            sx: 0.0,
            sy: 0.0,
            stepping: false,
            start_sx: 0.0,
            start_sy: 0.0,
            target_sx: 0.0,
            target_sy: 0.0,
            step_elapsed: 0.0,
            step_duration: 0.13,
            was_grounded: false,
            release_blend: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum GuidedDemo {
    WalkTour {
        started_at: f64,
        duration: f64,
        cx: f64,
        cy: f64,
        rx: f64,
        ry: f64,
    },
    ScrollRoll {
        started_at: f64,
        duration: f64,
        dir_x: f64,
    },
    DragYarn {
        started_at: f64,
        duration: f64,
        start_x: f64,
        start_y: f64,
        grabbed: bool,
    },
}

impl GuidedDemo {
    fn started_at(&self) -> f64 {
        match *self {
            GuidedDemo::WalkTour { started_at, .. } => started_at,
            GuidedDemo::ScrollRoll { started_at, .. } => started_at,
            GuidedDemo::DragYarn { started_at, .. } => started_at,
        }
    }
}

const MAX_CLICK_RIPPLES: usize = 16;
const MAX_SOUND_EVENTS: usize = 16;
const MAX_STROKES: usize = 64;
// Ground-plane reach in rig units. The same distance seen end-on is shortened by the camera pitch.
const CAT_PAW_REACH: f64 = 20.9;
const CAT_REST_ANGLE: f64 = PI * 0.75;
const CONTACT_PHASE: f64 = 0.4;

/// Zero-allocation typed animation transition identity replacing formatted `String` keys (RFC F1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StateKey {
    Idle,
    LoadingOff,
    LoadingDone,
    FastWake,
    DrowsyWake,
    ClickWake,
    PurrEscape,
    RollStart,
    RollLand,
    ActionRoll,
    ActionLieDown,
    Override(ClipId, u64),
    Recover(ClipId),
    WakeToMove,
    BreakLoopOverride,
    Gait(ClipId),
    GrabIdle,
    IdleLieDown,
    IdleSleep,
    IdleSit,
    IdleStand,
}

pub struct PetController {
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,

    pub target_x: f64,
    pub target_y: f64,
    cursor_vx: f64,
    cursor_vy: f64,
    prev_inst_vx: f64,
    prev_inst_vy: f64,
    last_cursor_move_ms: f64,
    last_sample_ms: f64,
    last_known_now_ms: f64,
    cursor_samples: VecDeque<SamplePt>,
    gesture_prev_raw: Option<SamplePt>,
    gesture_next_grid_t: f64,
    pub display_epoch: u64,
    pending_scroll_delta: f64,
    pending_scroll_ms: f64,

    pub yarn_target: Option<(f64, f64)>,
    pub dragging_yarn_pose: bool,

    grab_active: bool,
    grab_source: Option<GrabSource>,
    grab_height: f64,
    grab_dy: f64,
    grab_blend: f64,
    grab_phase: f64,
    grab_screen_target: Option<(f64, f64)>,

    pub facing_angle: f64,
    yaw_vel: f64,
    pub direction: Direction8,

    prev_smooth_speed: f64,
    accel_norm: f64,
    accel_norm_vel: f64,
    landing_squash: f64,
    landing_squash_vel: f64,
    last_facing_sign: i8,
    turn_squeeze: f64,
    turn_squeeze_vel: f64,
    turn_hop: f64,

    head_look_yaw: f64,
    head_look_yaw_vel: f64,
    head_look_pitch: f64,
    head_look_pitch_vel: f64,
    gaze_x_spring: f64,
    gaze_y_spring: f64,
    idle_saccade_x: f64,
    idle_saccade_y: f64,
    next_saccade_in: f64,
    auto_blink_elapsed: f64,
    next_auto_blink_in: f64,
    click_aim_timer: f64,

    tail_side: f64,
    tail_side_vel: f64,
    ear_lag: f64,
    ear_lag_vel: f64,
    spine_bend: f64,
    hover_shrink: bool,
    pub scale_multiplier: f64,

    pub current_clip: ClipId,
    pub clip_phase: f64,
    pub idle_elapsed: f64,
    smooth_speed: f64,
    smooth_fwd_speed: f64,
    walk_off_dwell: f64,
    run_accel_dwell: f64,
    run_overdrive: f64,
    current_stride_scale: f64,

    override_clip: Option<ClipId>,
    override_elapsed: f64,
    override_locked_until: f64,
    override_max_duration: Option<f64>,
    override_speed: f64,
    vocal_loud: bool,
    meow_overlay_elapsed: f64,

    rapid_click_queue: VecDeque<QueuedClick>,
    fast_wake_hop_elapsed: f64,
    purr_origin: Option<(f64, f64)>,
    purr_escape_elapsed: f64,
    last_sleep_sound_at: f64,
    sleep_entered_at: f64,

    loading_end_ms: f64,
    loading_spinner_alpha: f64,
    loading_spinner_phase: f64,

    strike_screen_pt: Option<(f64, f64)>,
    pub click_ripples: Vec<ClickRipple>,

    rolling_active: bool,
    roll_sign: i8,
    roll_phase: f64,
    roll_vel: f64,
    last_scroll_ms: f64,

    guided_demo: Option<GuidedDemo>,

    last_evaluated_pose: Option<RigPose3D>,
    blend_from_pose: Option<RigPose3D>,
    blend_elapsed: f64,
    blend_duration: f64,
    active_state_key: StateKey,

    foot_pin_weight: f64,
    foot_pins: [FootPinState; 4], // [FL, FR, BL, BR]

    last_sample_pt: Option<SamplePt>,
    cur_stroke: Option<StrokeSegment>,
    strokes: VecDeque<StrokeSegment>,
    last_shake_at: f64,
    override_seq: u64,

    pub settings: PetSettings,
    /// Viewport size used by `drag-yarn` guided demo (defaults to 900x600 matching headless TS).
    pub stage_viewport: (f64, f64),
    rng: Mulberry32,
    sound_events: Vec<SoundEvent>,
}

impl PetController {
    pub fn new(initial_x: f64, initial_y: f64, rng_seed: u32) -> Self {
        Self {
            x: initial_x,
            y: initial_y,
            vx: 0.0,
            vy: 0.0,
            target_x: initial_x,
            target_y: initial_y,
            cursor_vx: 0.0,
            cursor_vy: 0.0,
            prev_inst_vx: 0.0,
            prev_inst_vy: 0.0,
            last_cursor_move_ms: 0.0,
            last_sample_ms: 0.0,
            last_known_now_ms: f64::NEG_INFINITY,
            cursor_samples: VecDeque::with_capacity(68),
            gesture_prev_raw: None,
            gesture_next_grid_t: -1.0,
            display_epoch: 0,
            pending_scroll_delta: 0.0,
            pending_scroll_ms: 0.0,
            yarn_target: None,
            dragging_yarn_pose: false,
            grab_active: false,
            grab_source: None,
            grab_height: 2.0,
            grab_dy: 0.0,
            grab_blend: 0.0,
            grab_phase: 0.0,
            grab_screen_target: None,
            facing_angle: 1.18,
            yaw_vel: 0.0,
            direction: Direction8::DownRight,
            prev_smooth_speed: 0.0,
            accel_norm: 0.0,
            accel_norm_vel: 0.0,
            landing_squash: 0.0,
            landing_squash_vel: 0.0,
            last_facing_sign: 1,
            turn_squeeze: 0.0,
            turn_squeeze_vel: 0.0,
            turn_hop: 0.0,
            head_look_yaw: 0.0,
            head_look_yaw_vel: 0.0,
            head_look_pitch: 0.0,
            head_look_pitch_vel: 0.0,
            gaze_x_spring: 0.0,
            gaze_y_spring: 0.0,
            idle_saccade_x: 0.0,
            idle_saccade_y: 0.0,
            next_saccade_in: 2.0,
            auto_blink_elapsed: -1.0,
            next_auto_blink_in: 2.6,
            click_aim_timer: 0.0,
            tail_side: 0.0,
            tail_side_vel: 0.0,
            ear_lag: 0.0,
            ear_lag_vel: 0.0,
            spine_bend: 0.0,
            hover_shrink: false,
            scale_multiplier: 1.0,
            current_clip: ClipId::Idle,
            clip_phase: 0.0,
            idle_elapsed: 0.0,
            smooth_speed: 0.0,
            smooth_fwd_speed: 0.0,
            walk_off_dwell: 0.0,
            run_accel_dwell: 0.0,
            run_overdrive: 0.0,
            current_stride_scale: 1.0,
            override_clip: None,
            override_elapsed: 0.0,
            override_locked_until: 0.0,
            override_max_duration: None,
            override_speed: 1.0,
            vocal_loud: true,
            meow_overlay_elapsed: -1.0,
            rapid_click_queue: VecDeque::with_capacity(4),
            fast_wake_hop_elapsed: -1.0,
            purr_origin: None,
            purr_escape_elapsed: 0.0,
            last_sleep_sound_at: 0.0,
            sleep_entered_at: 0.0,
            loading_end_ms: 0.0,
            loading_spinner_alpha: 0.0,
            loading_spinner_phase: 0.0,
            strike_screen_pt: None,
            click_ripples: Vec::with_capacity(MAX_CLICK_RIPPLES),
            rolling_active: false,
            roll_sign: 1,
            roll_phase: 0.0,
            roll_vel: 0.0,
            last_scroll_ms: 0.0,
            guided_demo: None,
            last_evaluated_pose: None,
            blend_from_pose: None,
            blend_elapsed: 0.0,
            blend_duration: 0.18,
            active_state_key: StateKey::Idle,
            foot_pin_weight: 0.0,
            foot_pins: [FootPinState::default(); 4],
            last_sample_pt: None,
            cur_stroke: None,
            strokes: VecDeque::with_capacity(MAX_STROKES),
            last_shake_at: f64::NEG_INFINITY,
            override_seq: 0,
            settings: PetSettings::default(),
            stage_viewport: (900.0, 600.0),
            rng: Mulberry32::new(rng_seed),
            sound_events: Vec::with_capacity(MAX_SOUND_EVENTS),
        }
    }

    fn emit_sound(&mut self, ev: SoundEvent) {
        if !self.settings.paused && self.settings.sound_is_enabled(ev.kind()) {
            if self.sound_events.len() >= MAX_SOUND_EVENTS {
                self.sound_events.remove(0);
            }
            self.sound_events.push(ev);
        }
    }

    /// Zero-allocation sound event drain retaining internal vector capacity (RFC F1 / P2-08).
    pub fn drain_sound_events(&mut self) -> std::vec::Drain<'_, SoundEvent> {
        self.sound_events.drain(..)
    }

    pub fn update_settings(&mut self, mut next: PetSettings) {
        next.sanitize();
        let was_paused = self.settings.paused;
        if self.settings.species_id != next.species_id {
            // Preserve pointer gestures and phase, but never replay the previous cat's voice.
            self.sound_events.retain(|event| event.kind().group() == SoundGroup::Interaction);
            self.meow_overlay_elapsed = -1.0;
        }
        self.settings = next;
        if !was_paused && self.settings.paused {
            self.cancel_all_transient_interactions_internal(true);
            self.sound_events.clear();
        } else {
            // A settings edit can arrive between a gesture and the next timeline drain.
            self.sound_events
                .retain(|event| self.settings.sound_is_enabled(event.kind()));
        }
    }

    pub fn cancel_all_transient_interactions(&mut self) {
        self.cancel_all_transient_interactions_internal(false);
    }

    /// Silent lifecycle cancellation (`P1-R7-03`): clears active grabs, strikes, ripples, and
    /// overrides WITHOUT emitting a spurious `SoundEvent::YarnDrop` during pause/suspend/coalesced
    /// lifecycle transitions.
    pub fn cancel_all_transient_interactions_silent(&mut self) {
        self.cancel_all_transient_interactions_internal(true);
        self.sound_events.clear();
    }

    fn cancel_all_transient_interactions_internal(&mut self, silent: bool) {
        self.cancel_guided_demo_internal(silent);
        if self.grab_active {
            self.end_grab_internal(None, silent);
        }
        self.grab_screen_target = None;
        self.grab_blend = 0.0;
        self.grab_phase = 0.0;
        self.yarn_target = None;
        self.dragging_yarn_pose = false;
        self.rapid_click_queue.clear();
        self.strike_screen_pt = None;
        self.click_aim_timer = 0.0;
        self.click_ripples.clear();
        self.override_clip = None;
        self.override_max_duration = None;
        self.override_elapsed = 0.0;
        self.override_locked_until = 0.0;
        self.rolling_active = false;
        self.roll_vel = 0.0;
        self.pending_scroll_delta = 0.0;
        self.pending_scroll_ms = 0.0;
        self.meow_overlay_elapsed = -1.0;
        self.fast_wake_hop_elapsed = -1.0;
        self.loading_end_ms = 0.0;
        self.loading_spinner_alpha = 0.0;
        self.purr_origin = None;
        self.purr_escape_elapsed = 0.0;
        self.strokes.clear();
        self.cur_stroke = None;
        self.last_sample_pt = None;
        self.gesture_prev_raw = None;
        self.gesture_next_grid_t = -1.0;
        self.last_evaluated_pose = None;
        self.blend_from_pose = None;
        self.blend_elapsed = 0.0;
        self.active_state_key = StateKey::Idle;
    }

    pub fn reset_for_monitor_change(&mut self, x: f64, y: f64, display_epoch: Option<u64>) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let next_epoch = display_epoch
            .unwrap_or_else(|| self.display_epoch.saturating_add(1))
            .max(self.display_epoch);
        self.display_epoch = next_epoch;
        self.cancel_all_transient_interactions_internal(true);
        self.sound_events.clear();
        self.current_clip = ClipId::Idle;
        self.idle_elapsed = 0.0;
        self.x = x;
        self.y = y;
        self.target_x = x;
        self.target_y = y;
        self.vx = 0.0;
        self.vy = 0.0;
        self.cursor_vx = 0.0;
        self.cursor_vy = 0.0;
        self.prev_inst_vx = 0.0;
        self.prev_inst_vy = 0.0;
        self.last_cursor_move_ms = 0.0;
        self.last_sample_ms = 0.0;
        self.cursor_samples.clear();
        self.smooth_speed = 0.0;
        self.smooth_fwd_speed = 0.0;
        for pin in &mut self.foot_pins {
            pin.initialized = false;
            pin.stepping = false;
            pin.release_blend = 0.0;
        }
    }

    pub fn get_cursor_velocity(&self) -> (f64, f64, f64) {
        (
            self.cursor_vx,
            self.cursor_vy,
            self.cursor_vx.hypot(self.cursor_vy),
        )
    }

    pub fn get_roll_velocity(&mut self, fallback_now_ms: f64) -> f64 {
        self.flush_pending_scroll(fallback_now_ms);
        if self.rolling_active {
            self.roll_vel
        } else {
            0.0
        }
    }

    pub fn get_active_clip(&self) -> ClipId {
        if let Some(clip) = self.override_clip {
            return clip;
        }
        if self.rolling_active {
            return ClipId::Roll;
        }
        self.current_clip
    }

    pub fn set_hover_shrink(&mut self, shrink: bool) {
        self.hover_shrink = shrink;
    }

    pub fn get_effective_scale(&self) -> f64 {
        self.settings.size * self.scale_multiplier
    }

    pub fn is_loading_active(&self, now_ms: f64) -> bool {
        now_ms < self.loading_end_ms
    }

    /// Centralized cleanup for queued clicks, strike anchor, and any active paw-strike override/cached VFX
    /// so interrupted impacts NEVER drop `world_hit` and switch to local paw ticks (RFC F3 / P1-R2-03 / P1-R2-05).
    fn cancel_click_and_impact_state(&mut self) {
        self.rapid_click_queue.clear();
        self.strike_screen_pt = None;
        self.click_aim_timer = 0.0;
        if matches!(
            self.override_clip,
            Some(ClipId::LeftPaw | ClipId::RightPaw | ClipId::BothPaws)
        ) {
            self.override_clip = None;
            self.override_max_duration = None;
        }
        if let Some(ref mut p) = self.last_evaluated_pose {
            p.vfx.paw_impact = None;
        }
        if let Some(ref mut p) = self.blend_from_pose {
            p.vfx.paw_impact = None;
        }
    }

    /// Clears all scroll momentum and pending scroll delta on terminating preemptions (P1-R2-04 / P1-R3-01).
    fn clear_scroll_state(&mut self) {
        self.rolling_active = false;
        self.roll_vel = 0.0;
        self.pending_scroll_delta = 0.0;
        self.pending_scroll_ms = 0.0;
        if matches!(self.guided_demo, Some(GuidedDemo::ScrollRoll { .. })) {
            self.guided_demo = None;
        }
    }

    fn handle_clock_regression(&mut self, now_ms: f64) -> bool {
        if !now_ms.is_finite() {
            return false;
        }
        // Require >1ms backwards jump to treat as true clock discontinuity (ignores sub-ms / float ULP jitter).
        if self.last_known_now_ms.is_finite() && now_ms + 1.0 < self.last_known_now_ms {
            self.cancel_guided_demo_internal(true);
            self.cursor_vx = 0.0;
            self.cursor_vy = 0.0;
            self.prev_inst_vx = 0.0;
            self.prev_inst_vy = 0.0;
            self.cursor_samples.clear();
            self.cursor_samples.push_back(SamplePt {
                x: self.target_x,
                y: self.target_y,
                t: now_ms,
            });
            self.strokes.clear();
            self.cur_stroke = None;
            self.last_sample_pt = Some(SamplePt {
                x: self.target_x,
                y: self.target_y,
                t: now_ms,
            });
            self.gesture_prev_raw = Some(SamplePt {
                x: self.target_x,
                y: self.target_y,
                t: now_ms,
            });
            self.gesture_next_grid_t = now_ms + 8.0;
            self.last_sample_ms = now_ms;
            self.last_cursor_move_ms = now_ms;
            self.last_shake_at = f64::NEG_INFINITY;
            self.clear_scroll_state();
            self.last_scroll_ms = now_ms;
            self.click_ripples.clear();
            self.cancel_click_and_impact_state();
            self.loading_end_ms = 0.0;
            self.loading_spinner_alpha = 0.0;
            if self.override_clip == Some(ClipId::Loading) {
                self.override_clip = None;
                self.override_max_duration = None;
            }
            self.last_sleep_sound_at = now_ms;
            self.sleep_entered_at = now_ms;
            self.last_known_now_ms = now_ms;
            return true;
        }
        if !self.last_known_now_ms.is_finite() || now_ms > self.last_known_now_ms {
            self.last_known_now_ms = now_ms;
        }
        false
    }

    pub fn toggle_loading(&mut self, duration_ms: f64, now_ms: f64) -> bool {
        if self.settings.paused || !duration_ms.is_finite() || !now_ms.is_finite() {
            return false;
        }
        self.handle_clock_regression(now_ms);
        if now_ms < self.loading_end_ms {
            self.loading_end_ms = 0.0;
            if self.override_clip == Some(ClipId::Loading) {
                self.override_clip = None;
                self.override_max_duration = None;
                self.start_crossfade(StateKey::LoadingOff, 0.2);
            }
            return false;
        }
        self.cancel_guided_demo();
        if !self.play_override(ClipId::Loading, 0.2, 0.22, 1.0, None) {
            return false;
        }
        self.loading_end_ms = now_ms + duration_ms;
        self.idle_elapsed = 0.0;
        true
    }

    pub fn cancel_guided_demo(&mut self) {
        self.cancel_guided_demo_internal(false);
    }

    fn cancel_guided_demo_internal(&mut self, silent: bool) {
        if self.grab_source == Some(GrabSource::GuidedYarn) {
            self.end_grab_internal(None, silent);
        }
        if matches!(self.guided_demo, Some(GuidedDemo::ScrollRoll { .. })) {
            self.clear_scroll_state();
        }
        self.guided_demo = None;
        self.dragging_yarn_pose = self.grab_active;
    }

    pub fn get_target_ripple(&self) -> Option<TargetRipple> {
        if self.settings.paused || self.guided_demo.is_some() {
            return None;
        }
        let dist = (self.target_x - self.x).hypot(self.target_y - self.y);
        let spinning = matches!(
            self.override_clip,
            Some(ClipId::SpinAndFall | ClipId::PurrAndTurn)
        );
        let threshold = if spinning { 16.0 } else { 70.0 };
        if dist <= threshold && !self.settings.show_pointer_dot {
            return None;
        }
        let alpha = if self.settings.show_pointer_dot {
            0.9
        } else {
            clamp((dist - threshold) / 52.0, 0.15, 0.95)
        };
        Some(TargetRipple {
            x: self.target_x,
            y: self.target_y,
            alpha,
        })
    }

    fn sample_cursor_at(&self, target_t: f64) -> SamplePt {
        if self.cursor_samples.is_empty() {
            return SamplePt {
                x: self.target_x,
                y: self.target_y,
                t: target_t,
            };
        }
        if target_t <= self.cursor_samples[0].t {
            return self.cursor_samples[0];
        }
        for i in 1..self.cursor_samples.len() {
            let a = self.cursor_samples[i - 1];
            let b = self.cursor_samples[i];
            if target_t <= b.t {
                let span = b.t - a.t;
                let frac = if span > 1e-6 {
                    clamp((target_t - a.t) / span, 0.0, 1.0)
                } else {
                    1.0
                };
                return SamplePt {
                    x: a.x + (b.x - a.x) * frac,
                    y: a.y + (b.y - a.y) * frac,
                    t: target_t,
                };
            }
        }
        *self.cursor_samples.back().unwrap()
    }

    pub fn set_cursor_target(&mut self, x: f64, y: f64, now_ms: f64) {
        if !x.is_finite() || !y.is_finite() || !now_ms.is_finite() {
            return;
        }
        if self.settings.paused {
            return;
        }
        if self.handle_clock_regression(now_ms) {
            self.target_x = x;
            self.target_y = y;
            self.cursor_samples.clear();
            self.cursor_samples.push_back(SamplePt { x, y, t: now_ms });
            self.last_sample_pt = Some(SamplePt { x, y, t: now_ms });
            self.gesture_prev_raw = Some(SamplePt { x, y, t: now_ms });
            self.gesture_next_grid_t = now_ms + 8.0;
            return;
        }

        let raw_dt_ms = if self.last_sample_ms > 0.0 {
            (now_ms - self.last_sample_ms).max(0.5)
        } else {
            16.0
        };
        let dx = x - self.target_x;
        let dy = y - self.target_y;
        let moved = dx.hypot(dy);

        // App startup / monitor reset: place the feet around a known pointer only once.
        if self.cursor_samples.is_empty()
            && self.last_evaluated_pose.is_none()
            && self.override_clip.is_none()
            && (x - self.x).hypot(y - self.y) < 0.01
        {
            let reach = self.cat_follow_reach();
            self.facing_angle = CAT_REST_ANGLE;
            self.direction = angle_to_direction8(self.facing_angle);
            self.x = x - reach * self.facing_angle.cos();
            self.y = y - reach * self.facing_angle.sin() * sin_pitch();
        }

        self.target_x = x;
        self.target_y = y;
        self.last_sample_ms = now_ms;

        if self.cursor_samples.is_empty() {
            self.cursor_samples.push_back(SamplePt {
                x: x - dx,
                y: y - dy,
                t: now_ms - raw_dt_ms.min(24.0),
            });
        }
        if let Some(last) = self.cursor_samples.back_mut() {
            if now_ms == last.t {
                last.x = x;
                last.y = y;
            } else {
                self.cursor_samples.push_back(SamplePt { x, y, t: now_ms });
            }
        }
        while self.cursor_samples.len() > 2 && now_ms - self.cursor_samples[1].t > 32.0 {
            self.cursor_samples.pop_front();
        }
        while self.cursor_samples.len() > 64 {
            self.cursor_samples.pop_front();
        }

        const WINDOW_MS: f64 = 32.0;
        let anchor = self.sample_cursor_at(now_ms - WINDOW_MS);
        let win_dt_ms = (now_ms - anchor.t).max(1.0);
        let win_dx = x - anchor.x;
        let win_dy = y - anchor.y;
        let win_moved = win_dx.hypot(win_dy);

        let inst_vx = (win_dx / win_dt_ms) * 1000.0;
        let inst_vy = (win_dy / win_dt_ms) * 1000.0;
        let dt_sec = (raw_dt_ms / 1000.0).min(0.05);
        let tau = 0.014;
        let e = (-dt_sec / tau).exp();
        let c = (1.0 - e) * (tau / dt_sec.max(1e-5));
        self.cursor_vx = e * self.cursor_vx + (1.0 - c) * inst_vx + (c - e) * self.prev_inst_vx;
        self.cursor_vy = e * self.cursor_vy + (1.0 - c) * inst_vy + (c - e) * self.prev_inst_vy;
        self.prev_inst_vx = inst_vx;
        self.prev_inst_vy = inst_vy;
        if self.cursor_vx.hypot(self.cursor_vy) < 0.25 && win_moved <= 0.51 {
            self.cursor_vx = 0.0;
            self.cursor_vy = 0.0;
        }

        if let Some(demo) = self.guided_demo {
            if win_moved > 28.0 || (win_moved > 2.0 && now_ms - demo.started_at() > 260.0) {
                self.cancel_guided_demo();
            }
        }

        let first_after_idle = moved > 0.8 && raw_dt_ms > WINDOW_MS;
        if win_moved > 0.8 || first_after_idle {
            self.last_cursor_move_ms = now_ms;

            let mut suppress_sleep_wake = false;
            if matches!(self.current_clip, ClipId::Sleep | ClipId::LieDown) {
                let speed = self.cursor_vx.hypot(self.cursor_vy);
                let wake_distance = if first_after_idle { moved } else { win_moved };
                if wake_distance < 4.0 && speed < 40.0 {
                    // Preserve 8ms gesture resampler alignment while keeping sleeping pet asleep (P1-R3-02)!
                    suppress_sleep_wake = true;
                } else if wake_distance > 24.0 || speed > 260.0 {
                    self.idle_elapsed = 0.0;
                    self.current_clip = ClipId::Idle;
                    self.fast_wake_hop_elapsed = 0.0;
                    self.landing_squash = 0.08;
                    let dist_from_cat = (x - self.x).hypot(y - self.y);
                    if dist_from_cat < 120.0 && self.override_clip.is_none() {
                        self.play_override(ClipId::WakeUp, 0.25, 0.22, 1.0, None);
                    } else {
                        self.start_crossfade(StateKey::FastWake, 0.22);
                    }
                } else if first_after_idle {
                    self.idle_elapsed = 0.0;
                    self.current_clip = ClipId::Idle;
                    self.play_override(ClipId::WakeUp, 0.25, 0.22, 1.0, None);
                } else {
                    self.idle_elapsed = 0.0;
                    self.current_clip = ClipId::Idle;
                    self.start_crossfade(StateKey::DrowsyWake, 0.26);
                }
            }

            if !suppress_sleep_wake {
                if self.override_clip == Some(ClipId::PurrAndTurn) {
                    if let Some((ox, oy)) = self.purr_origin {
                        if (x - ox).hypot(y - oy) > 80.0 {
                            self.purr_escape_elapsed += (raw_dt_ms / 1000.0).min(0.05);
                            if self.purr_escape_elapsed > 0.14 {
                                self.bake_spin_offset_into_facing();
                                self.override_clip = None;
                                self.purr_origin = None;
                                self.purr_escape_elapsed = 0.0;
                                self.start_crossfade(StateKey::PurrEscape, 0.18);
                            }
                        } else {
                            self.purr_escape_elapsed = 0.0;
                        }
                    }
                }

                self.idle_elapsed = 0.0;
            }
        }

        if !self.grab_active {
            self.feed_gesture_resampler(x, y, now_ms);
        } else {
            self.strokes.clear();
            self.cur_stroke = None;
            self.gesture_prev_raw = None;
            self.gesture_next_grid_t = -1.0;
        }
    }

    pub fn start_grab(&mut self, target: (f64, f64), opts: GrabOptions) -> bool {
        if self.settings.paused
            || self.override_clip == Some(ClipId::SpinAndFall)
            || !target.0.is_finite()
            || !target.1.is_finite()
        {
            return false;
        }
        if self.override_clip == Some(ClipId::PurrAndTurn) {
            self.bake_spin_offset_into_facing();
            self.override_clip = None;
            self.override_max_duration = None;
            self.purr_origin = None;
        }
        if opts.source != GrabSource::GuidedYarn {
            self.cancel_guided_demo();
        }
        self.clear_scroll_state();
        self.cancel_click_and_impact_state();
        self.strokes.clear();
        self.cur_stroke = None;
        self.idle_elapsed = 0.0;

        let was_active = self.grab_active;
        self.grab_active = true;
        self.grab_source = Some(opts.source);
        self.grab_height = if opts.height.is_finite() { opts.height } else { 2.0 };
        self.grab_dy = if opts.dy.is_finite() { opts.dy } else { 0.0 };
        self.grab_screen_target = Some(target);
        self.yarn_target = Some((target.0, target.1 + self.grab_dy));
        self.dragging_yarn_pose = true;

        if !was_active {
            self.grab_phase = 0.0;
            self.emit_sound(SoundEvent::YarnRub);
        }
        true
    }

    pub fn update_grab_target(&mut self, target: (f64, f64)) {
        if self.settings.paused
            || !self.grab_active
            || !target.0.is_finite()
            || !target.1.is_finite()
        {
            return;
        }
        self.idle_elapsed = 0.0;
        self.grab_screen_target = Some(target);
        self.yarn_target = Some((target.0, target.1 + self.grab_dy));
    }

    pub fn end_grab(&mut self, source: Option<GrabSource>) {
        self.end_grab_internal(source, false);
    }

    fn end_grab_internal(&mut self, source: Option<GrabSource>, silent: bool) {
        if !self.grab_active {
            return;
        }
        if let (Some(req), Some(cur)) = (source, self.grab_source) {
            if req != cur {
                return;
            }
        }
        self.grab_active = false;
        self.grab_source = None;
        self.dragging_yarn_pose = false;
        self.yarn_target = None;
        self.strokes.clear();
        self.cur_stroke = None;
        if !silent && self.override_clip != Some(ClipId::SpinAndFall) {
            self.emit_sound(SoundEvent::YarnDrop);
        }
    }

    fn bake_spin_offset_into_facing(&mut self) {
        if let Some(ref mut pose) = self.last_evaluated_pose {
            let off = pose.spin_yaw_offset;
            if off.abs() > 0.001 {
                self.facing_angle = normalize_angle(self.facing_angle + off);
                self.direction = angle_to_direction8(self.facing_angle);
                pose.spin_yaw_offset = 0.0;
            }
        }
    }

    pub fn is_grabbing(&self) -> bool {
        self.grab_active
    }

    pub fn trigger_direct_drag_spin(&mut self, now_ms: f64) {
        if self.settings.paused || self.override_clip == Some(ClipId::SpinAndFall) || !now_ms.is_finite() {
            return;
        }
        self.handle_clock_regression(now_ms);
        self.cancel_guided_demo();
        if self.grab_active {
            self.end_grab(None);
        }
        self.clear_scroll_state();
        self.idle_elapsed = 0.0;
        self.strokes.clear();
        self.cur_stroke = None;
        self.last_shake_at = now_ms;
        if self.play_override(ClipId::SpinAndFall, 1.4, 0.14, 1.0, None) {
            self.emit_sound(SoundEvent::Dizzy);
        }
    }

    pub fn get_live_action_id(&self, now_ms: f64) -> ActionTriggerId {
        if self.override_clip == Some(ClipId::SpinAndFall) {
            return ActionTriggerId::ShakeHard;
        }
        if self.is_loading_active(now_ms) || self.override_clip == Some(ClipId::Loading) {
            return ActionTriggerId::Load;
        }
        if self.grab_active
            || self.dragging_yarn_pose
            || self.override_clip == Some(ClipId::Stretch)
        {
            return ActionTriggerId::DragYarn;
        }
        if self.rolling_active || self.override_clip == Some(ClipId::Roll) {
            return ActionTriggerId::Scroll;
        }
        if self.override_clip == Some(ClipId::LeftPaw) {
            return ActionTriggerId::LeftClick;
        }
        if self.override_clip == Some(ClipId::RightPaw) {
            return ActionTriggerId::RightClick;
        }
        if self.override_clip == Some(ClipId::BothPaws) {
            return ActionTriggerId::MiddleClick;
        }
        if self.meow_overlay_elapsed >= 0.0 || self.override_clip == Some(ClipId::Meow) {
            return ActionTriggerId::Volume;
        }
        if self.override_clip == Some(ClipId::PurrAndTurn) {
            return ActionTriggerId::ShakeGently;
        }
        if matches!(
            self.current_clip,
            ClipId::Sit | ClipId::LieDown | ClipId::Sleep
        ) {
            return ActionTriggerId::Rest;
        }
        ActionTriggerId::Move
    }

    pub fn on_mouse_down(&mut self, button: i32, click_x: f64, click_y: f64, now_ms: f64) {
        if self.settings.paused
            || self.grab_active
            || !click_x.is_finite()
            || !click_y.is_finite()
            || !now_ms.is_finite()
        {
            return;
        }
        self.handle_clock_regression(now_ms);
        self.cancel_guided_demo();
        self.target_x = click_x;
        self.target_y = click_y;
        self.idle_elapsed = 0.0;

        if self.override_clip == Some(ClipId::WakeUp) {
            // A motion packet and a press may arrive together when waking from sleep.
            self.override_locked_until = 0.0;
        }
        if let Some(ov) = self.override_clip {
            let is_paw = matches!(ov, ClipId::LeftPaw | ClipId::RightPaw | ClipId::BothPaws);
            if !is_paw && self.override_elapsed < self.override_locked_until {
                return;
            }
        }

        if matches!(self.current_clip, ClipId::Sleep | ClipId::LieDown) {
            self.current_clip = ClipId::Idle;
            self.fast_wake_hop_elapsed = 0.0;
            self.start_crossfade(StateKey::ClickWake, 0.2);
        }

        if let Some(ov) = self.override_clip {
            let is_already_swatting =
                matches!(ov, ClipId::LeftPaw | ClipId::RightPaw | ClipId::BothPaws);
            if is_already_swatting && self.override_elapsed < ov.meta().duration * 0.72 {
                if self.rapid_click_queue.len() < 3 {
                    self.rapid_click_queue.push_back(QueuedClick {
                        button,
                        x: click_x,
                        y: click_y,
                        expires_at: now_ms + 650.0,
                    });
                    self.override_speed = 1.7;
                }
                return;
            }
        }

        self.execute_click_strike(button, click_x, click_y, 1.0);
    }

    fn execute_click_strike(
        &mut self,
        button: i32,
        click_x: f64,
        click_y: f64,
        speed: f64,
    ) {
        let clip = match button {
            2 => ClipId::RightPaw,
            1 => ClipId::BothPaws,
            _ => ClipId::LeftPaw,
        };
        let min_lock = if button == 1 { 0.1 } else { 0.08 };
        let blend = if button == 1 { 0.11 } else { 0.1 };
        // Both paws have a longer airborne clip. Match the contact beat to a single swat.
        let playback = speed * clip.meta().duration / ClipId::LeftPaw.meta().duration;
        if !self.play_override(clip, min_lock, blend, playback, None) {
            return;
        }

        self.strike_screen_pt = Some((click_x, click_y));

        let dx = click_x - self.x;
        let dy = click_y - self.y;
        if dx.hypot(dy) > 3.0 {
            let aim = (dy / sin_pitch()).atan2(dx);
            self.click_aim_timer = 0.22;
            if normalize_angle(aim - self.facing_angle).abs() > 1.25
                && self.auto_blink_elapsed < 0.0
            {
                self.auto_blink_elapsed = 0.0;
            }
        }
    }

    fn emit_paw_contact(&mut self, clip: ClipId, now_ms: f64) {
        let Some((x, y)) = self.strike_screen_pt else {
            return;
        };
        let side = match clip {
            ClipId::RightPaw => PawSide::Right,
            ClipId::BothPaws => PawSide::Both,
            _ => PawSide::Left,
        };
        if self.click_ripples.len() >= MAX_CLICK_RIPPLES {
            self.click_ripples.remove(0);
        }
        self.click_ripples.push(ClickRipple {
            x,
            y,
            started_at: now_ms,
            duration: 0.5,
            scale_mult: if side == PawSide::Both { 1.4 } else { 1.0 },
        });
        self.emit_sound(SoundEvent::PawTap { side });
    }

    pub fn on_scroll(&mut self, delta_y: f64, now_ms: f64) {
        if self.settings.paused
            || self.grab_active
            || !delta_y.is_finite()
            || !now_ms.is_finite()
            || delta_y == 0.0
        {
            return;
        }
        self.handle_clock_regression(now_ms);
        if self.override_clip == Some(ClipId::SpinAndFall) {
            return;
        }
        // Terminate scripted guided-scroll ownership & momentum immediately on the first valid
        // manual wheel packet (even sub-threshold micro-deltas < 0.004!), preserving manual deltas (P1-R3-01)!
        if matches!(self.guided_demo, Some(GuidedDemo::ScrollRoll { .. })) {
            self.guided_demo = None;
            self.rolling_active = false;
            self.roll_vel = 0.0;
        }
        self.pending_scroll_delta += delta_y;
        self.pending_scroll_ms = now_ms;
    }

    fn flush_pending_scroll(&mut self, fallback_now_ms: f64) {
        let delta_y = self.pending_scroll_delta;
        if delta_y == 0.0 {
            return;
        }
        if self.settings.paused
            || self.grab_active
            || self.override_clip == Some(ClipId::SpinAndFall)
        {
            self.pending_scroll_delta = 0.0;
            self.pending_scroll_ms = 0.0;
            return;
        }
        let now_ms = if self.pending_scroll_ms != 0.0 {
            self.pending_scroll_ms
        } else {
            fallback_now_ms
        };

        let interrupting_guided_scroll =
            matches!(self.guided_demo, Some(GuidedDemo::ScrollRoll { .. }));
        let base_roll_vel = if interrupting_guided_scroll {
            0.0
        } else {
            self.roll_vel
        };
        let was_rolling = if interrupting_guided_scroll {
            false
        } else {
            self.rolling_active
        };

        let next_vel = clamp(base_roll_vel + (delta_y / 120.0) * 2.2, -3.25, 3.25);
        if !was_rolling && next_vel.abs() < 0.004 {
            return;
        }
        self.pending_scroll_delta = 0.0;
        self.pending_scroll_ms = 0.0;

        self.cancel_guided_demo();
        self.cancel_click_and_impact_state();
        self.idle_elapsed = 0.0;
        self.last_scroll_ms = now_ms;

        if !self.rolling_active {
            self.bake_spin_offset_into_facing();
            self.rolling_active = true;
            self.roll_phase = 0.06;
            self.roll_vel = next_vel;
            self.roll_sign = if next_vel >= 0.0 { 1 } else { -1 };
            self.override_clip = None;
            self.override_max_duration = None;
            self.start_crossfade(StateKey::RollStart, 0.12);
            self.emit_sound(SoundEvent::Roll);
        } else {
            self.roll_vel = next_vel;
            if next_vel.abs() >= 0.004 {
                self.roll_sign = if next_vel >= 0.0 { 1 } else { -1 };
            }
        }
    }

    pub fn trigger_meow(&mut self, loud: bool) {
        if self.settings.paused || self.override_clip == Some(ClipId::SpinAndFall) {
            return;
        }
        self.idle_elapsed = 0.0;
        self.vocal_loud = loud;
        self.meow_overlay_elapsed = 0.0;
        self.emit_sound(SoundEvent::Vocal {
            pitch_factor: self.settings.species().vocal_pitch_factor,
            quiet: !loud,
        });
    }

    pub fn trigger_action(
        &mut self,
        action: ActionTriggerId,
        stage_size: Option<(f64, f64)>,
        yarn: Option<&YarnBallPhysics>,
        now_ms: f64,
    ) {
        if self.settings.paused || !now_ms.is_finite() {
            return;
        }
        self.handle_clock_regression(now_ms);
        self.idle_elapsed = 0.0;
        self.clear_scroll_state();
        let (w, h) = stage_size.unwrap_or(self.stage_viewport);

        match action {
            ActionTriggerId::Move => {
                self.cancel_guided_demo();
                self.cancel_click_and_impact_state();
                self.override_clip = None;
                self.override_max_duration = None;
                let to_cx = w * 0.5 - self.x;
                let to_cy = h * 0.46 - self.y;
                let dist_raw = to_cx.hypot(to_cy);
                let dist_c = if dist_raw == 0.0 { 1.0 } else { dist_raw };
                let arc_r: f64 = 54.0;
                let cx = clamp(
                    self.x + (to_cx / dist_c) * arc_r.min(dist_c * 0.65),
                    110.0,
                    w - 110.0,
                );
                let cy = clamp(
                    self.y + (to_cy / dist_c) * arc_r.min(dist_c * 0.65),
                    120.0,
                    h - 180.0,
                );
                self.guided_demo = Some(GuidedDemo::WalkTour {
                    started_at: now_ms,
                    duration: 2.4,
                    cx,
                    cy,
                    rx: arc_r,
                    ry: arc_r * 0.72,
                });
            }
            ActionTriggerId::LeftClick => {
                self.cancel_guided_demo();
                let x = self.x + self.facing_angle.cos() * 16.0;
                let y = self.y + self.facing_angle.sin() * 16.0;
                self.execute_click_strike(0, x, y, 1.0);
            }
            ActionTriggerId::RightClick => {
                self.cancel_guided_demo();
                let x = self.x + self.facing_angle.cos() * 16.0;
                let y = self.y + self.facing_angle.sin() * 16.0;
                self.execute_click_strike(2, x, y, 1.0);
            }
            ActionTriggerId::MiddleClick => {
                self.cancel_guided_demo();
                let x = self.x + self.facing_angle.cos() * 18.0;
                let y = self.y + self.facing_angle.sin() * 18.0;
                self.execute_click_strike(1, x, y, 1.0);
            }
            ActionTriggerId::DragYarn => {
                self.cancel_guided_demo();
                self.cancel_click_and_impact_state();
                if let Some(y_ball) = yarn {
                    self.override_clip = None;
                    self.override_max_duration = None;
                    self.guided_demo = Some(GuidedDemo::DragYarn {
                        started_at: now_ms,
                        duration: 3.6,
                        start_x: y_ball.x,
                        start_y: y_ball.y,
                        grabbed: false,
                    });
                } else {
                    self.play_override(ClipId::Stretch, 0.35, 0.2, 1.0, Some(2.4));
                }
            }
            ActionTriggerId::Load => {
                self.cancel_click_and_impact_state();
                self.toggle_loading(4000.0, now_ms);
            }
            ActionTriggerId::Scroll => {
                self.cancel_guided_demo();
                self.cancel_click_and_impact_state();
                self.override_clip = None;
                self.override_max_duration = None;
                self.rolling_active = true;
                self.roll_sign = 1;
                self.roll_phase = 0.04;
                self.roll_vel = 1.95;
                self.last_scroll_ms = now_ms + 1350.0;
                self.guided_demo = Some(GuidedDemo::ScrollRoll {
                    started_at: now_ms,
                    duration: 1.55,
                    dir_x: if self.x > w * 0.55 { -1.0 } else { 1.0 },
                });
                self.start_crossfade(StateKey::ActionRoll, 0.12);
                self.emit_sound(SoundEvent::Roll);
            }
            ActionTriggerId::Volume => {
                self.cancel_guided_demo();
                let loud = self.settings.volume > 0.45;
                self.trigger_meow(loud);
            }
            ActionTriggerId::ShakeGently => {
                self.cancel_guided_demo();
                if self.play_override(ClipId::PurrAndTurn, 0.75, 0.2, 1.0, None) {
                    self.emit_sound(SoundEvent::Purr { duration_sec: 2.0 });
                }
            }
            ActionTriggerId::ShakeHard => {
                self.cancel_guided_demo();
                if self.play_override(ClipId::SpinAndFall, 1.5, 0.14, 1.0, None) {
                    self.emit_sound(SoundEvent::Dizzy);
                }
            }
            ActionTriggerId::Rest => {
                self.cancel_guided_demo();
                self.cancel_click_and_impact_state();
                self.bake_spin_offset_into_facing();
                self.override_clip = None;
                self.override_max_duration = None;
                self.idle_elapsed = 0.8 + self.settings.idle_sleep_seconds.max(1.2);
                if self.current_clip != ClipId::Sleep {
                    let was_sitting = self.current_clip == ClipId::Sit;
                    self.current_clip = ClipId::LieDown;
                    self.clip_phase = if was_sitting { 0.28 } else { 0.0 };
                    self.start_crossfade(StateKey::ActionLieDown, 0.24);
                }
                self.emit_sound(SoundEvent::Purr { duration_sec: 1.4 });
            }
        }
    }

    fn start_crossfade(&mut self, next_key: StateKey, duration_sec: f64) {
        if self.active_state_key == next_key {
            return;
        }
        self.active_state_key = next_key;
        if let Some(ref pose) = self.last_evaluated_pose {
            self.blend_from_pose = Some(pose.clone());
            self.blend_elapsed = 0.0;
            self.blend_duration = duration_sec;
        }
    }

    fn play_override(
        &mut self,
        clip: ClipId,
        min_lock_sec: f64,
        blend_sec: f64,
        speed: f64,
        max_duration_sec: Option<f64>,
    ) -> bool {
        if let Some(cur) = self.override_clip {
            if self.override_elapsed < self.override_locked_until
                && (clip != ClipId::SpinAndFall || cur == ClipId::SpinAndFall)
            {
                return false;
            }
        }
        let is_paw_clip = matches!(clip, ClipId::LeftPaw | ClipId::RightPaw | ClipId::BothPaws);
        if !is_paw_clip {
            self.cancel_click_and_impact_state();
        }
        self.bake_spin_offset_into_facing();
        self.clear_scroll_state();
        self.override_clip = Some(clip);
        self.override_elapsed = 0.0;
        self.override_locked_until = min_lock_sec;
        self.override_max_duration = max_duration_sec;
        self.override_speed = speed;
        if clip == ClipId::PurrAndTurn {
            self.purr_origin = Some((self.target_x, self.target_y));
            self.purr_escape_elapsed = 0.0;
        } else {
            self.purr_origin = None;
        }
        self.override_seq = self.override_seq.wrapping_add(1);
        self.start_crossfade(StateKey::Override(clip, self.override_seq), blend_sec);
        true
    }

    fn find_best_gait_phase(&self, clip: ClipId, species: &SpeciesProfile) -> f64 {
        let Some(ref reference) = self.last_evaluated_pose else {
            return 0.0;
        };
        let mut best_phase = 0.0;
        let mut best_cost = f64::INFINITY;
        let dyn_default = ClipEvalDynamics::default();

        for i in 0..24 {
            let candidate_phase = (i as f64) / 24.0;
            let cand = evaluate_clip_pose(clip, candidate_phase, species, &dyn_default);
            let cost = (cand.leg_fl.paw.z - reference.leg_fl.paw.z)
                .hypot(cand.leg_fl.paw.y - reference.leg_fl.paw.y)
                + (cand.leg_fr.paw.z - reference.leg_fr.paw.z)
                    .hypot(cand.leg_fr.paw.y - reference.leg_fr.paw.y)
                + (cand.leg_bl.paw.z - reference.leg_bl.paw.z)
                    .hypot(cand.leg_bl.paw.y - reference.leg_bl.paw.y)
                + (cand.leg_br.paw.z - reference.leg_br.paw.z)
                    .hypot(cand.leg_br.paw.y - reference.leg_br.paw.y);
            if cost < best_cost {
                best_cost = cost;
                best_phase = candidate_phase;
            }
        }
        best_phase
    }

    fn feed_gesture_resampler(&mut self, x: f64, y: f64, t: f64) {
        const GRID_MS: f64 = 8.0;
        let need_reset = match self.gesture_prev_raw {
            None => true,
            Some(prev) => t - prev.t > 260.0 || t < prev.t,
        };
        if need_reset {
            self.gesture_prev_raw = Some(SamplePt { x, y, t });
            self.gesture_next_grid_t = t + GRID_MS;
            self.record_stroke_sample(x, y, t);
            return;
        }

        let prev = self.gesture_prev_raw.unwrap();
        let span = t - prev.t;
        if span <= 0.0 {
            self.gesture_prev_raw = Some(SamplePt { x, y, t });
            return;
        }

        let mut steps = 0;
        while self.gesture_next_grid_t <= t && steps < 40 {
            let frac = clamp((self.gesture_next_grid_t - prev.t) / span, 0.0, 1.0);
            let gx = prev.x + (x - prev.x) * frac;
            let gy = prev.y + (y - prev.y) * frac;
            let gt = self.gesture_next_grid_t;
            self.record_stroke_sample(gx, gy, gt);
            self.gesture_next_grid_t += GRID_MS;
            steps += 1;
        }
        self.gesture_prev_raw = Some(SamplePt { x, y, t });
    }

    fn record_stroke_sample(&mut self, x: f64, y: f64, t: f64) {
        let Some(prev_pt) = self.last_sample_pt else {
            self.last_sample_pt = Some(SamplePt { x, y, t });
            return;
        };
        let dx = x - prev_pt.x;
        let dy = y - prev_pt.y;
        let step_len = dx.hypot(dy);
        if step_len < 2.0 {
            return;
        }
        self.last_sample_pt = Some(SamplePt { x, y, t });

        let mut completed_stroke = false;
        let reset_stroke = match self.cur_stroke {
            None => true,
            Some(cs) => t - cs.end_time > 260.0,
        };
        if reset_stroke {
            self.cur_stroke = Some(StrokeSegment {
                dx,
                dy,
                len: step_len,
                start_time: prev_pt.t,
                end_time: t,
            });
        } else if let Some(mut cur) = self.cur_stroke {
            let cur_len_raw = cur.dx.hypot(cur.dy);
            let cur_len = if cur_len_raw == 0.0 { 1.0 } else { cur_len_raw };
            let dot = (dx * cur.dx + dy * cur.dy) / (step_len * cur_len);
            if dot < -0.5 {
                let over_cat = (x - self.x).hypot(y - self.y) < 62.0 * self.get_effective_scale();
                let min_len = if over_cat { 8.0 } else { 20.0 };
                // On a continuous curve the tangent eventually points back toward
                // the start. Require a real stroke rather than counting the arc
                // of an orbit as repeated petting or shaking.
                if cur.len >= min_len && cur_len_raw >= 0.82 * cur.len {
                    if self.strokes.len() >= MAX_STROKES {
                        self.strokes.pop_front();
                    }
                    self.strokes.push_back(cur);
                    completed_stroke = true;
                }
                self.cur_stroke = Some(StrokeSegment {
                    dx,
                    dy,
                    len: step_len,
                    start_time: prev_pt.t,
                    end_time: t,
                });
            } else {
                cur.dx += dx;
                cur.dy += dy;
                cur.len += step_len;
                cur.end_time = t;
                self.cur_stroke = Some(cur);
            }
        }

        while let Some(front) = self.strokes.front() {
            if t - front.end_time > 2600.0 {
                self.strokes.pop_front();
            } else {
                break;
            }
        }

        if !completed_stroke || t - self.last_shake_at < 1100.0 {
            return;
        }

        // Zero-allocation single-pass aggregation over recent 1s strokes (RFC F1)
        let mut recent_count = 0usize;
        let mut recent_len = 0.0f64;
        let mut recent_first_start = 0.0f64;
        let mut recent_last_end = 0.0f64;
        // A shake uses the last four long strokes. A pause before the first one
        // counts against its speed until that stroke leaves the window.
        for s in self.strokes.iter().rev() {
            if t - s.start_time <= 1050.0 && s.len >= 46.0 {
                if recent_count == 0 {
                    recent_last_end = s.end_time;
                }
                recent_first_start = s.start_time;
                recent_len += s.len;
                recent_count += 1;
                if recent_count == 4 {
                    break;
                }
            }
        }
        if recent_count >= 4 {
            let span_sec = ((recent_last_end - recent_first_start) / 1000.0).max(0.15);
            let avg_speed = recent_len / span_sec;
            if avg_speed >= 1100.0 {
                self.last_shake_at = t;
                self.strokes.clear();
                self.cur_stroke = None;
                if self.play_override(ClipId::SpinAndFall, 1.6, 0.14, 1.0, None) {
                    self.emit_sound(SoundEvent::Dizzy);
                }
                return;
            }
        }

        if self.strokes.len() >= 3 {
            let first = self.strokes.front().unwrap();
            let last = self.strokes.back().unwrap();
            // For petting, time the motion between turns. The very first
            // sample can be separated from the previous one by seconds of rest.
            let span_sec = (last.end_time - first.end_time) / 1000.0;
            let total_len: f64 = self.strokes.iter().skip(1).map(|s| s.len).sum();
            let avg_speed = total_len / span_sec.max(0.2);
            // Keep a gap between a deliberate stroke and a fast shake. In particular,
            // never consume the first three fast reversals as a purr before the spin threshold.
            let stroke_sec = span_sec / (self.strokes.len() - 1) as f64;
            if stroke_sec >= 0.105 && (45.0..950.0).contains(&avg_speed) {
                self.last_shake_at = t;
                self.strokes.clear();
                self.cur_stroke = None;
                if self.play_override(ClipId::PurrAndTurn, 0.85, 0.2, 1.0, None) {
                    self.emit_sound(SoundEvent::Purr { duration_sec: 2.0 });
                }
            }
        }
    }

    /// Desired black-cat paw reach in logical screen points before vertical projection.
    pub fn cat_follow_reach(&self) -> f64 {
        let scale = self.get_effective_scale() * RENDER_SCALE;
        CAT_PAW_REACH * scale * (self.settings.follow_distance / 18.0)
    }

    /// Follow in the projected ground plane. The gap is measured from the paw's contact
    /// point, so a vertical approach and a horizontal one have the same physical reach.
    fn advance_cat_follow(&mut self, dt: f64, now_ms: f64) {
        let pitch = sin_pitch();
        let scale = self.get_effective_scale();
        let strike = self.strike_screen_pt.filter(|_| {
            self.override_clip
                .is_some_and(|c| self.override_elapsed < c.meta().duration * 0.54)
        });
        let (x, y) = strike.unwrap_or((self.target_x, self.target_y));
        let dx = x - self.x;
        let dz = (y - self.y) / pitch;
        let dist = dx.hypot(dz);
        let reach = if strike.is_some() {
            CAT_PAW_REACH * scale * RENDER_SCALE
        } else {
            self.cat_follow_reach()
        };
        // An inactive pointer has no bearing yet. Wait for the first real sample.
        if dist < 0.01 && strike.is_none() && self.cursor_samples.is_empty() {
            self.vx = 0.0;
            self.vy = 0.0;
            return;
        }
        let quiet_ms = now_ms - self.last_cursor_move_ms;
        let returning = quiet_ms > 500.0
            && self.override_clip.is_none()
            && self.guided_demo.is_none()
            && self.meow_overlay_elapsed < 0.0;
        let heading = if returning {
            CAT_REST_ANGLE
        } else if dist > 1.0 {
            dz.atan2(dx)
        } else {
            self.facing_angle
        };
        let yaw_error = normalize_angle(heading - self.facing_angle);
        let (turn_rate, response) = if returning {
            // Leave time to sit even at the minimum sleep setting. Otherwise a long
            // turn can skip Sit, forcing the longer stand-to-lie animation.
            let turn_window = (self.settings.idle_sleep_seconds - 0.14).max(0.36);
            let pace = (1.45 / turn_window).max(1.0);
            (2.15 * pace, 9.0 * pace)
        } else if strike.is_some() {
            (30.0 * self.override_speed, 52.0 * self.override_speed)
        } else {
            (30.0, 25.0)
        };
        self.yaw_vel = clamp(
            yaw_error * (1.0 - (-response * dt).exp()) / dt,
            -turn_rate,
            turn_rate,
        );
        self.facing_angle = normalize_angle(self.facing_angle + self.yaw_vel * dt);

        // Orbit a stopped pointer without losing contact. During pursuit smooth the
        // remaining displacement, with a bounded lag even on long, fast sweeps.
        let bearing = if returning { self.facing_angle } else { heading };
        // Let a reversing pointer cross the body instead of backing away forever.
        let reach = if strike.is_none() && quiet_ms <= 36.0 {
            reach.min(dist)
        } else {
            reach
        };
        let rx = dx - reach * bearing.cos();
        let ry = (dz - reach * bearing.sin()) * pitch;
        let speed = self.settings.follow_speed;
        let lag_limit = 39.5 * scale / speed;
        let lag = if quiet_ms <= dt * 1000.0 + 0.001 {
            1.0 / (1.0 + dt * speed / 0.0225)
        } else {
            (-dt * 48.0 * speed).exp()
        };
        let lag = if strike.is_some() && self.override_elapsed > 0.0 {
            lag.min((-dt * 48.0 * self.override_speed).exp())
        } else {
            lag
        };
        let fraction = 1.0 - lag.min(lag_limit / rx.hypot(ry).max(0.01));
        self.x += rx * fraction;
        self.y += ry * fraction;
        self.vx = rx * fraction / dt;
        self.vy = ry * fraction / dt;
    }

    pub fn step(
        &mut self,
        dt_sec: f64,
        now_ms: f64,
        mut yarn: Option<&mut YarnBallPhysics>,
    ) -> RigPose3D {
        let species = self.settings.species();
        if !dt_sec.is_finite() || dt_sec <= 0.0 || !now_ms.is_finite() {
            return self.last_evaluated_pose.clone().unwrap_or_else(|| {
                evaluate_clip_pose(
                    self.current_clip,
                    self.clip_phase,
                    species,
                    &ClipEvalDynamics::default(),
                )
            });
        }
        self.handle_clock_regression(now_ms);
        let dt = clamp(dt_sec, 0.001, 0.05);

        if !self.click_ripples.is_empty() {
            self.click_ripples
                .retain(|r| (now_ms - r.started_at) / 1000.0 < r.duration);
        }

        if self.settings.paused {
            return evaluate_clip_pose(ClipId::Sleep, 0.5, species, &ClipEvalDynamics::default());
        }

        self.flush_pending_scroll(now_ms);

        let loading_now = now_ms < self.loading_end_ms;
        let target_spin_alpha = if loading_now { 1.0 } else { 0.0 };
        self.loading_spinner_alpha +=
            (target_spin_alpha - self.loading_spinner_alpha) * (1.0 - (-dt * 12.0).exp());
        if self.loading_spinner_alpha > 0.01 {
            self.loading_spinner_phase = (self.loading_spinner_phase + dt * PI * 2.2) % TAU;
        }
        if !loading_now && self.override_clip == Some(ClipId::Loading) {
            self.override_clip = None;
            self.start_crossfade(StateKey::LoadingDone, 0.22);
        }

        if let Some(demo) = self.guided_demo {
            let elapsed = (now_ms - demo.started_at()) / 1000.0;
            match demo {
                GuidedDemo::WalkTour {
                    duration,
                    cx,
                    cy,
                    rx,
                    ry,
                    ..
                } => {
                    if elapsed >= duration {
                        self.guided_demo = None;
                    } else {
                        let u = elapsed / duration;
                        let a = u * TAU;
                        self.target_x = cx + a.cos() * rx;
                        self.target_y = cy + a.sin() * ry;
                    }
                }
                GuidedDemo::ScrollRoll {
                    duration, dir_x, ..
                } => {
                    if elapsed >= duration {
                        self.guided_demo = None;
                    } else {
                        self.x += dir_x * 145.0 * dt;
                        self.target_x = self.x;
                        self.target_y = self.y;
                        self.facing_angle = if dir_x > 0.0 { 0.1 } else { PI - 0.1 };
                    }
                }
                GuidedDemo::DragYarn {
                    started_at,
                    duration,
                    start_x,
                    start_y,
                    grabbed,
                } => {
                    if elapsed >= duration {
                        self.end_grab(Some(GrabSource::GuidedYarn));
                        if let Some(y_ball) = yarn.as_deref_mut() {
                            y_ball.bat(
                                self.facing_angle.cos(),
                                self.facing_angle.sin(),
                                240.0,
                                120.0,
                            );
                        }
                        self.guided_demo = None;
                    } else if let Some(y_ball) = yarn.as_deref_mut() {
                        let u = elapsed / duration;
                        if !grabbed {
                            self.target_x = y_ball.x;
                            self.target_y = y_ball.y;
                            if (y_ball.x - self.x).hypot(y_ball.y - self.y) < 38.0 {
                                self.guided_demo = Some(GuidedDemo::DragYarn {
                                    started_at,
                                    duration,
                                    start_x,
                                    start_y,
                                    grabbed: true,
                                });
                                self.start_grab(
                                    (y_ball.x, y_ball.y),
                                    GrabOptions {
                                        height: 11.0,
                                        dy: 15.0,
                                        source: GrabSource::GuidedYarn,
                                    },
                                );
                            }
                        } else {
                            let push_u = clamp((u - 0.22) / 0.78, 0.0, 1.0);
                            let arc_angle = push_u * PI;
                            let prev_yx = y_ball.x;
                            let prev_yy = y_ball.y;
                            let (vw, vh) = self.stage_viewport;
                            let span_x = 280.0_f64.min(vw * 0.3);
                            let dir_x = if start_x > vw * 0.5 { -1.0 } else { 1.0 };
                            let next_yx = clamp(start_x + dir_x * push_u * span_x, 90.0, vw - 90.0);
                            let next_yy =
                                clamp(start_y - arc_angle.sin() * 105.0, 130.0, vh - 170.0);
                            let k = 1.0 - (-dt * 8.0).exp();
                            y_ball.x += (next_yx - y_ball.x) * k;
                            y_ball.y += (next_yy - y_ball.y) * k;
                            y_ball.apply_roll_delta(y_ball.x - prev_yx, y_ball.y - prev_yy);
                            self.update_grab_target((y_ball.x, y_ball.y));
                            self.target_x = y_ball.x;
                            self.target_y = y_ball.y;
                        }
                    }
                }
            }
        }

        let target_mult = if self.hover_shrink { 0.58 } else { 1.0 };
        self.scale_multiplier +=
            (target_mult - self.scale_multiplier) * (1.0 - (-dt / 0.07).exp());
        let eff_scale = self.get_effective_scale();

        if now_ms - self.last_cursor_move_ms > 36.0 {
            let decay = (-dt * 18.0).exp();
            self.cursor_vx *= decay;
            self.cursor_vy *= decay;
        }

        let grab_reach = 40.0 * eff_scale;
        let (goal_tip_x, goal_tip_y) = self.yarn_target.unwrap_or((self.target_x, self.target_y));

        // The black cat's recovery includes a second weight transfer and
        // a head shake. Accumulate the pointer target, but let the clip
        // finish before steering the body, gaze or planted paws again.
        let dizzy_pinned = self.override_clip == Some(ClipId::SpinAndFall);

        let sub_steps = (dt / 0.006).ceil().max(1.0) as usize;
        let sub_dt = dt / (sub_steps as f64);
        let mut frame_dx = 0.0;
        let mut frame_dy = 0.0;

        let projected_follow = !self.grab_active && !self.rolling_active && !dizzy_pinned;
        if projected_follow && !matches!(self.current_clip, ClipId::Sleep | ClipId::LieDown) {
            let (old_x, old_y) = (self.x, self.y);
            self.advance_cat_follow(dt, now_ms);
            frame_dx = self.x - old_x;
            frame_dy = self.y - old_y;
        }
        for _ in 0..sub_steps {
            if self.grab_active && !dizzy_pinned && !self.rolling_active {
                let cursor_speed = self.cursor_vx.hypot(self.cursor_vy);
                let look_frac = clamp((cursor_speed - 150.0) / 270.0, 0.0, 1.0);
                let look_ahead = (0.045 + look_frac * 0.07) * 0.55;
                let lead_cap = grab_reach * 1.6;
                let mut lead_off_x = self.cursor_vx * look_ahead;
                let mut lead_off_y = self.cursor_vy * look_ahead;
                let lead_mag = lead_off_x.hypot(lead_off_y);
                if lead_mag > lead_cap && lead_mag > 0.1 {
                    lead_off_x = (lead_off_x / lead_mag) * lead_cap;
                    lead_off_y = (lead_off_y / lead_mag) * lead_cap;
                }

                let mut target_yaw =
                    (goal_tip_y + lead_off_y - self.y).atan2(goal_tip_x + lead_off_x - self.x);
                if cursor_speed > 12.0 {
                    let push_angle = self.cursor_vy.atan2(self.cursor_vx);
                    let to_file_angle = (goal_tip_y - self.y).atan2(goal_tip_x - self.x);
                    let blend_push = clamp((cursor_speed - 12.0) / 70.0, 0.0, 0.92);
                    target_yaw = normalize_angle(
                        to_file_angle + normalize_angle(push_angle - to_file_angle) * blend_push,
                    );
                }

                let yaw_err = normalize_angle(target_yaw - self.facing_angle);
                let omega = 34.0;
                let yaw_acc = omega * omega * yaw_err - 2.0 * omega * self.yaw_vel;
                self.yaw_vel = clamp(self.yaw_vel + yaw_acc * sub_dt, -26.0, 26.0);
                self.facing_angle = normalize_angle(self.facing_angle + self.yaw_vel * sub_dt);

                let desired_root_x = goal_tip_x - self.facing_angle.cos() * grab_reach;
                let desired_root_y = goal_tip_y - self.facing_angle.sin() * grab_reach;
                let rx = desired_root_x - self.x;
                let ry = desired_root_y - self.y;
                let r_dist = rx.hypot(ry);

                if r_dist > 0.3 {
                    let raw_step = (r_dist - r_dist * (-sub_dt / 0.02).exp()).max(0.0);
                    let max_approach_step = 1650.0 * eff_scale * sub_dt;
                    let step_len = r_dist.min(raw_step.min(max_approach_step));

                    let nx = (rx / r_dist) * step_len;
                    let ny = (ry / r_dist) * step_len;
                    self.x += nx;
                    self.y += ny;
                    self.vx = nx / sub_dt;
                    self.vy = ny / sub_dt;
                    frame_dx += nx;
                    frame_dy += ny;
                }
            } else if !projected_follow {
                // Rolling and the pinned spin coast without chasing the cursor.
                self.vx *= (-sub_dt * 20.0).exp();
                self.vy *= (-sub_dt * 20.0).exp();

                let mut target_yaw = self.facing_angle;
                let want_face_viewer = self.is_loading_active(now_ms)
                    || self.current_clip == ClipId::LieDown
                    || (self.meow_overlay_elapsed >= 0.0 && self.facing_angle.sin() < 0.25)
                    || (!dizzy_pinned
                        && self.idle_elapsed > 0.45
                        && self.current_clip != ClipId::Sleep);

                if self.rolling_active {
                    let side_right = 0.35;
                    let side_left = PI - 0.35;
                    let err_r = normalize_angle(side_right - self.facing_angle).abs();
                    let err_l = normalize_angle(side_left - self.facing_angle).abs();
                    target_yaw = if err_r <= err_l {
                        side_right
                    } else {
                        side_left
                    };
                }

                let yaw_err = normalize_angle(target_yaw - self.facing_angle);
                let omega = if self.click_aim_timer > 0.0 {
                    34.0
                } else if want_face_viewer {
                    13.0
                } else {
                    11.0
                };
                let yaw_acc = omega * omega * yaw_err - 2.0 * omega * self.yaw_vel;
                self.yaw_vel = clamp(self.yaw_vel + yaw_acc * sub_dt, -22.0, 22.0);
                self.facing_angle = normalize_angle(self.facing_angle + self.yaw_vel * sub_dt);
            }

            let target_tail_side = clamp(-self.yaw_vel * 0.11, -1.15, 1.15);
            let tail_acc = 140.0 * (target_tail_side - self.tail_side) - 16.0 * self.tail_side_vel;
            self.tail_side_vel += tail_acc * sub_dt;
            self.tail_side += self.tail_side_vel * sub_dt;

            let target_ear_lag = clamp(-self.yaw_vel * 0.08, -0.8, 0.8);
            let ear_acc = 180.0 * (target_ear_lag - self.ear_lag) - 20.0 * self.ear_lag_vel;
            self.ear_lag_vel += ear_acc * sub_dt;
            self.ear_lag += self.ear_lag_vel * sub_dt;

            let target_bend = clamp(self.yaw_vel * 0.055, -0.42, 0.42);
            self.spine_bend += (target_bend - self.spine_bend) * (1.0 - (-sub_dt * 18.0).exp());
        }

        self.direction = angle_to_direction8(self.facing_angle);
        let raw_vx = frame_dx / dt;
        let raw_vy = if projected_follow {
            frame_dy / (dt * sin_pitch())
        } else {
            frame_dy / dt
        };
        let cos_f = self.facing_angle.cos();
        let sin_f = self.facing_angle.sin();
        let fwd_speed = raw_vx * cos_f + raw_vy * sin_f;
        let side_speed = -raw_vx * sin_f + raw_vy * cos_f;
        let inst_gait_speed = fwd_speed.hypot(side_speed * 0.45);
        // The paws finish the stride after the body reaches its stopping distance.
        // This changes gait timing only, leaving the ground anchor under the pointer.
        let braking = projected_follow
            && self.smooth_speed > inst_gait_speed
            && now_ms - self.last_cursor_move_ms < 500.0
            && self.override_clip.is_none();
        let speed_tau = if braking { 0.062 } else { 0.022 };
        let speed_alpha = 1.0 - (-dt / speed_tau).exp();
        self.prev_smooth_speed = self.smooth_speed;
        self.smooth_speed += (inst_gait_speed - self.smooth_speed) * speed_alpha;
        self.smooth_fwd_speed += (fwd_speed - self.smooth_fwd_speed) * speed_alpha;
        let ground_speed = if projected_follow && now_ms - self.last_cursor_move_ms <= 500.0 {
            // A cursor crossing the resting reach can turn the cat in place.
            self.smooth_speed
                .max(self.yaw_vel.abs() * 4.0 * eff_scale * RENDER_SCALE)
        } else {
            self.smooth_speed
        };

        let inst_accel = (self.smooth_speed - self.prev_smooth_speed) / dt;
        let target_accel_norm = clamp(inst_accel / 2200.0, -1.0, 1.0);
        let (an, anv) =
            step_critical_spring(self.accel_norm, self.accel_norm_vel, target_accel_norm, 16.0, dt);
        self.accel_norm = clamp(an, -1.1, 1.1);
        self.accel_norm_vel = anv;

        if self.prev_smooth_speed > 230.0 && ground_speed < 95.0 && self.landing_squash < 0.03 {
            self.landing_squash = 0.065;
        }
        let (ls, lsv) = step_critical_spring(
            self.landing_squash,
            self.landing_squash_vel,
            0.0,
            15.5,
            dt,
        );
        self.landing_squash = clamp(ls, -0.04, 0.12);
        self.landing_squash_vel = lsv;

        let cos_heading = self.facing_angle.cos();
        if cos_heading.abs() > 0.16 {
            let sign: i8 = if cos_heading > 0.0 { 1 } else { -1 };
            if sign != self.last_facing_sign {
                self.last_facing_sign = sign;
                self.turn_squeeze = 0.44;
                self.turn_squeeze_vel = -2.2;
                self.turn_hop = if ground_speed > 25.0 { 1.0 } else { 0.45 };
            }
        }
        let (ts, tsv) =
            step_critical_spring(self.turn_squeeze, self.turn_squeeze_vel, 0.0, 18.0, dt);
        self.turn_squeeze = clamp(ts, -0.1, 0.52);
        self.turn_squeeze_vel = tsv;
        self.turn_hop *= (-dt * 16.0).exp();

        if self.click_aim_timer > 0.0 {
            self.click_aim_timer = (self.click_aim_timer - dt).max(0.0);
        }

        if self.rolling_active {
            let quiet_sec = (now_ms - self.last_scroll_ms) / 1000.0;
            if quiet_sec > 0.08 {
                self.roll_vel *= (-dt * 4.2).exp();
                let m = wrap01(self.roll_phase);
                let near_upright = m > 0.88 || m < 0.12;
                if self.roll_vel.abs() < 0.28 && (near_upright || quiet_sec > 0.68) {
                    self.rolling_active = false;
                    self.roll_vel = 0.0;
                    self.landing_squash = 0.085;
                    self.start_crossfade(StateKey::RollLand, 0.16);
                }
            }
            if self.rolling_active {
                let mag = self.roll_vel.abs();
                let visual_speed = if mag > 0.004 {
                    let sgn = if self.roll_vel > 0.0 { 1.0 } else { -1.0 };
                    sgn * (0.95 + mag * 0.72)
                } else if quiet_sec > 0.08 {
                    (if self.roll_sign >= 0 { 1.0 } else { -1.0 }) * 0.72
                } else {
                    0.0
                };
                self.roll_phase += dt * visual_speed;
            }
        }

        if let Some(finished_clip) = self.override_clip {
            let previous_elapsed = self.override_elapsed;
            self.override_elapsed += dt * self.override_speed;
            let meta = finished_clip.meta();
            if matches!(finished_clip, ClipId::LeftPaw | ClipId::RightPaw | ClipId::BothPaws) {
                let contact_at = meta.duration * CONTACT_PHASE;
                if previous_elapsed < contact_at && self.override_elapsed >= contact_at {
                    self.emit_paw_contact(finished_clip, now_ms);
                }
                self.last_cursor_move_ms = now_ms;
            }
            let timed_out = self
                .override_max_duration
                .map(|max_d| self.override_elapsed >= max_d)
                .unwrap_or(false);
            if (!meta.is_loop && self.override_elapsed >= meta.duration) || timed_out {
                self.bake_spin_offset_into_facing();
                self.override_clip = None;
                self.override_max_duration = None;
                self.override_speed = 1.0;
                self.strike_screen_pt = None;
                let was_paw_clip = matches!(
                    finished_clip,
                    ClipId::LeftPaw | ClipId::RightPaw | ClipId::BothPaws
                );
                if was_paw_clip {
                    let mut next_click = self.rapid_click_queue.pop_front();
                    while let Some(nc) = next_click {
                        if now_ms > nc.expires_at {
                            next_click = self.rapid_click_queue.pop_front();
                        } else {
                            break;
                        }
                    }
                    if let Some(nc) = next_click {
                        self.execute_click_strike(nc.button, nc.x, nc.y, 1.7);
                    } else {
                        self.start_crossfade(StateKey::Recover(self.current_clip), 0.2);
                    }
                } else {
                    self.rapid_click_queue.clear();
                    self.start_crossfade(StateKey::Recover(self.current_clip), 0.2);
                }
            } else if finished_clip == ClipId::WakeUp
                && ground_speed > 65.0
                && self.override_elapsed >= self.override_locked_until
            {
                self.override_clip = None;
                self.override_max_duration = None;
                self.override_speed = 1.0;
                self.start_crossfade(StateKey::WakeToMove, 0.18);
            } else if meta.is_loop
                && finished_clip != ClipId::Loading
                && ground_speed > 35.0
                && self.override_elapsed >= self.override_locked_until
            {
                self.bake_spin_offset_into_facing();
                self.override_clip = None;
                self.override_max_duration = None;
                self.override_speed = 1.0;
                self.start_crossfade(StateKey::BreakLoopOverride, 0.18);
            }
        }

        let render_scale = eff_scale * RENDER_SCALE;
        let model_speed = ground_speed / render_scale.max(0.4);

        // A settling cat is still circling a stationary pointer. Count that time
        // toward rest instead of restarting the timer with each animated step.
        if !self.grab_active && !self.rolling_active && self.override_clip.is_none() {
            self.idle_elapsed += dt;
        }
        if !dizzy_pinned && ground_speed > 9.0 {
            self.walk_off_dwell = 0.0;

            let run_dwell_need = 0.065 * (1.0 - clamp((model_speed - 172.0) / 80.0, 0.0, 1.0));
            if model_speed >= 172.0 {
                self.run_accel_dwell += dt;
            } else if model_speed < 116.0 {
                self.run_accel_dwell = 0.0;
            }

            let want_run = !self.grab_active
                && if self.current_clip == ClipId::Run {
                    model_speed >= 116.0
                } else {
                    model_speed >= 172.0 && self.run_accel_dwell >= run_dwell_need
                };
            let want_walk = if matches!(self.current_clip, ClipId::Walk | ClipId::Run) {
                model_speed >= 8.0
            } else {
                model_speed >= 16.0
            };

            let next_gait = if want_run {
                ClipId::Run
            } else if want_walk {
                ClipId::Walk
            } else {
                ClipId::Idle
            };
            if self.current_clip != next_gait {
                if matches!(next_gait, ClipId::Walk | ClipId::Run) {
                    self.clip_phase = self.find_best_gait_phase(next_gait, species);
                } else {
                    self.clip_phase = 0.0;
                }
                let blend_sec = if next_gait == ClipId::Idle {
                    0.18
                } else if matches!(self.current_clip, ClipId::Walk | ClipId::Run) {
                    0.14
                } else {
                    0.12
                };
                self.current_clip = next_gait;
                if self.override_clip.is_none() {
                    self.start_crossfade(StateKey::Gait(next_gait), blend_sec);
                }
            }

            let is_run = self.current_clip == ClipId::Run;
            let base_stride = if is_run {
                crate::clips::GALLOP_STRIDE
            } else {
                36.0
            };
            let ease_rate = if is_run { 2.9 } else { 2.35 };
            let max_rate = if is_run { 4.6 } else { 3.6 };

            let stride_stretch = if is_run {
                clamp(model_speed / (base_stride * ease_rate), 1.0, crate::clips::MAX_GALLOP_SCALE)
            } else {
                clamp(model_speed / (base_stride * ease_rate), 0.72, 1.48)
            };
            self.current_stride_scale = stride_stretch;

            let eff_stride = base_stride * stride_stretch;
            let raw_cycles_per_sec = model_speed / eff_stride;

            if is_run {
                let overdrive_ratio = raw_cycles_per_sec / max_rate;
                let target_overdrive = clamp((overdrive_ratio - 0.92) / 0.55, 0.0, 1.0);
                self.run_overdrive +=
                    (target_overdrive - self.run_overdrive) * (1.0 - (-dt * 12.0).exp());
                let clamped_rate = clamp(
                    raw_cycles_per_sec,
                    1.6,
                    max_rate * (1.0 + self.run_overdrive * 0.42),
                );
                self.clip_phase = (self.clip_phase + dt * clamped_rate) % 1.0;
            } else {
                self.run_overdrive *= (-dt * 14.0).exp();
                let dir_sign = if self.smooth_fwd_speed < -15.0 {
                    -1.0
                } else {
                    1.0
                };
                let clamped_rate = clamp(raw_cycles_per_sec, 0.75, max_rate);
                self.clip_phase = wrap01(self.clip_phase + dt * clamped_rate * dir_sign);
            }
        } else if self.grab_active {
            self.idle_elapsed = 0.0;
            self.run_accel_dwell = 0.0;
            self.run_overdrive *= (-dt * 14.0).exp();
            self.current_stride_scale = 1.0;
            if self.current_clip != ClipId::Idle {
                self.current_clip = ClipId::Idle;
                self.clip_phase = 0.0;
                self.start_crossfade(StateKey::GrabIdle, 0.16);
            } else {
                self.clip_phase = (self.clip_phase + dt / ClipId::Idle.meta().duration) % 1.0;
            }
        } else if self.override_clip.is_none() && !self.rolling_active {
            self.run_accel_dwell = 0.0;
            self.run_overdrive *= (-dt * 14.0).exp();
            self.current_stride_scale = 1.0;
            self.walk_off_dwell += dt;
            if matches!(self.current_clip, ClipId::Walk | ClipId::Run) && self.walk_off_dwell < 0.05
            {
                self.clip_phase = (self.clip_phase + dt * (ground_speed / 40.0).max(0.25)) % 1.0;
            } else {
                let sit_after = 1.0;
                let sleep_after = 0.6 + self.settings.idle_sleep_seconds;

                if self.idle_elapsed >= sleep_after {
                    if !matches!(self.current_clip, ClipId::LieDown | ClipId::Sleep) {
                        let was_sitting = self.current_clip == ClipId::Sit;
                        self.current_clip = ClipId::LieDown;
                        self.clip_phase = if was_sitting { 0.28 } else { 0.0 };
                        self.start_crossfade(
                            StateKey::IdleLieDown,
                            if was_sitting { 0.22 } else { 0.28 },
                        );
                    } else if self.current_clip == ClipId::LieDown {
                        self.clip_phase += dt / ClipId::LieDown.meta().duration;
                        if self.clip_phase >= 1.0 {
                            self.current_clip = ClipId::Sleep;
                            self.clip_phase = 0.0;
                            self.sleep_entered_at = now_ms;
                            self.start_crossfade(StateKey::IdleSleep, 0.24);
                        }
                    } else {
                        self.clip_phase =
                            (self.clip_phase + dt / ClipId::Sleep.meta().duration) % 1.0;
                        if now_ms - self.sleep_entered_at < 14000.0
                            && now_ms - self.last_sleep_sound_at > 3600.0
                        {
                            self.last_sleep_sound_at = now_ms;
                            self.emit_sound(SoundEvent::Purr { duration_sec: 1.3 });
                        }
                    }
                } else if self.idle_elapsed >= sit_after && self.current_clip != ClipId::Sleep {
                    if self.current_clip != ClipId::Sit {
                        self.current_clip = ClipId::Sit;
                        self.clip_phase = 0.0;
                        self.start_crossfade(StateKey::IdleSit, 0.3);
                    } else {
                        self.clip_phase =
                            (self.clip_phase + dt / ClipId::Sit.meta().duration) % 1.0;
                    }
                } else if self.current_clip != ClipId::Sleep {
                    if self.current_clip != ClipId::Idle {
                        self.current_clip = ClipId::Idle;
                        self.clip_phase = 0.0;
                        self.start_crossfade(StateKey::IdleStand, 0.22);
                    } else {
                        self.clip_phase =
                            (self.clip_phase + dt / ClipId::Idle.meta().duration) % 1.0;
                    }
                } else {
                    self.clip_phase =
                        (self.clip_phase + dt / ClipId::Sleep.meta().duration) % 1.0;
                }
            }
        }

        let yarn_rolling = yarn
            .as_deref()
            .map(|y| !y.dragging && y.vx.hypot(y.vy) > 22.0)
            .unwrap_or(false);
        let cursor_still_sec = (now_ms - self.last_cursor_move_ms) / 1000.0;
        let watch_yarn = yarn_rolling && cursor_still_sec > 0.22 && !self.grab_active;
        let (look_target_x, look_target_y) = if watch_yarn {
            if let Some(y) = yarn.as_deref() {
                (y.x, y.y - y.z)
            } else {
                (goal_tip_x, goal_tip_y)
            }
        } else {
            (goal_tip_x, goal_tip_y)
        };

        let look_dy = look_target_y - self.y;
        let pointer_angle = (if projected_follow {
            look_dy / sin_pitch()
        } else {
            look_dy
        })
        .atan2(look_target_x - self.x);
        let gaze_diff = normalize_angle(pointer_angle - self.facing_angle);
        let awake_look = !matches!(self.current_clip, ClipId::Sleep | ClipId::LieDown)
            && !dizzy_pinned
            && !self.rolling_active;

        self.next_saccade_in -= dt;
        if self.next_saccade_in <= 0.0 {
            self.next_saccade_in = 1.6 + self.rng.next_f64() * 2.2;
            if awake_look && cursor_still_sec > 0.6 && !watch_yarn {
                self.idle_saccade_x = (self.rng.next_f64() - 0.5) * 0.14;
                self.idle_saccade_y = (self.rng.next_f64() - 0.45) * 0.08;
            } else {
                self.idle_saccade_x = 0.0;
                self.idle_saccade_y = 0.0;
            }
        }

        let target_head_yaw = if awake_look {
            clamp(
                gaze_diff * if watch_yarn { 0.58 } else { 0.44 },
                -0.58,
                0.58,
            )
        } else {
            0.0
        };
        let target_head_pitch = if awake_look {
            clamp(((self.y - look_target_y) / 310.0) * 0.24, -0.18, 0.24)
        } else {
            0.0
        };
        let h_omega = 22.0;
        let (hy, hyv) = step_critical_spring(
            self.head_look_yaw,
            self.head_look_yaw_vel,
            target_head_yaw,
            h_omega,
            dt,
        );
        self.head_look_yaw = clamp(hy, -0.64, 0.64);
        self.head_look_yaw_vel = hyv;
        let (hp, hpv) = step_critical_spring(
            self.head_look_pitch,
            self.head_look_pitch_vel,
            target_head_pitch,
            h_omega,
            dt,
        );
        self.head_look_pitch = clamp(hp, -0.25, 0.25);
        self.head_look_pitch_vel = hpv;

        let target_gaze_x = if !awake_look {
            0.0
        } else {
            clamp(
                gaze_diff * 0.12
                    + if cursor_still_sec > 0.6 && !watch_yarn {
                        self.idle_saccade_x
                    } else {
                        0.0
                    },
                -0.16,
                0.16,
            )
        };
        let target_gaze_y = if !awake_look {
            0.0
        } else {
            clamp(
                ((self.y - look_target_y) / 300.0) * 0.12
                    + if cursor_still_sec > 0.6 && !watch_yarn {
                        self.idle_saccade_y
                    } else {
                        0.0
                    },
                -0.1,
                0.1,
            )
        };
        let gaze_ease = 1.0 - (-dt * 20.0).exp();
        self.gaze_x_spring += (target_gaze_x - self.gaze_x_spring) * gaze_ease;
        self.gaze_y_spring += (target_gaze_y - self.gaze_y_spring) * gaze_ease;

        let head_look_yaw = self.head_look_yaw;
        let head_look_pitch = self.head_look_pitch;
        let gaze_x = self.gaze_x_spring;
        let gaze_y = self.gaze_y_spring;
        let ear_swivel_l = if awake_look {
            clamp(-gaze_diff * 0.22, -0.22, 0.3)
        } else {
            0.0
        };
        let ear_swivel_r = if awake_look {
            clamp(gaze_diff * 0.22, -0.22, 0.3)
        } else {
            0.0
        };
        let dynamic_squash_y = clamp(1.0 + self.accel_norm * 0.045 - self.landing_squash, 0.88, 1.1);

        let raw_pose = if self.rolling_active {
            let u_roll = wrap01(self.roll_phase);
            evaluate_clip_pose(
                ClipId::Roll,
                u_roll,
                species,
                &ClipEvalDynamics {
                    tail_inertia_side: Some(self.tail_side),
                    squash_y: Some(dynamic_squash_y),
                    loading_spinner_alpha: Some(self.loading_spinner_alpha),
                    loading_spinner_phase: Some(self.loading_spinner_phase),
                    ..Default::default()
                },
            )
        } else {
            let active_clip = self.override_clip.unwrap_or(self.current_clip);
            let meta = active_clip.meta();
            let u = if self.override_clip.is_some() {
                if meta.is_loop {
                    (self.override_elapsed % meta.duration) / meta.duration
                } else {
                    clamp(self.override_elapsed / meta.duration, 0.0, 1.0)
                }
            } else {
                clamp(self.clip_phase, 0.0, 1.0)
            };

            let stride_scale = if matches!(active_clip, ClipId::Run | ClipId::Walk) {
                self.current_stride_scale
            } else {
                1.0
            };

            let mut pose = evaluate_clip_pose(
                active_clip,
                u,
                species,
                &ClipEvalDynamics {
                    stride_scale: Some(stride_scale),
                    run_overdrive: Some(if active_clip == ClipId::Run {
                        self.run_overdrive
                    } else {
                        0.0
                    }),
                    spine_bend: Some(self.spine_bend),
                    tail_inertia_side: Some(self.tail_side),
                    head_look_yaw: Some(head_look_yaw),
                    head_look_pitch: Some(head_look_pitch),
                    gaze_x: Some(gaze_x),
                    gaze_y: Some(gaze_y),
                    ear_lag: Some(self.ear_lag),
                    ear_swivel_l: Some(ear_swivel_l),
                    ear_swivel_r: Some(ear_swivel_r),
                    squash_y: Some(dynamic_squash_y),
                    loud_vocal: Some(self.vocal_loud),
                    loading_spinner_alpha: Some(self.loading_spinner_alpha),
                    loading_spinner_phase: Some(self.loading_spinner_phase),
                    ..Default::default()
                },
            );

            if matches!(active_clip, ClipId::LeftPaw | ClipId::RightPaw)
                && ground_speed > 32.0
                && matches!(self.current_clip, ClipId::Walk | ClipId::Run)
            {
                let move_pose = evaluate_clip_pose(
                    self.current_clip,
                    clamp(self.clip_phase, 0.0, 1.0),
                    species,
                    &ClipEvalDynamics {
                        stride_scale: Some(self.current_stride_scale),
                        run_overdrive: Some(if self.current_clip == ClipId::Run {
                            self.run_overdrive
                        } else {
                            0.0
                        }),
                        spine_bend: Some(self.spine_bend),
                        tail_inertia_side: Some(self.tail_side),
                        head_look_yaw: Some(head_look_yaw),
                        head_look_pitch: Some(head_look_pitch),
                        gaze_x: Some(gaze_x),
                        gaze_y: Some(gaze_y),
                        ear_lag: Some(self.ear_lag),
                        squash_y: Some(dynamic_squash_y),
                        ..Default::default()
                    },
                );
                pose.hip = lerp_vec3(pose.hip, move_pose.hip, 0.8);
                pose.leg_bl = move_pose.leg_bl;
                pose.leg_br = move_pose.leg_br;
                if active_clip == ClipId::LeftPaw {
                    pose.leg_fr.hip = lerp_vec3(pose.leg_fr.hip, move_pose.leg_fr.hip, 0.7);
                    pose.leg_fr.knee = lerp_vec3(pose.leg_fr.knee, move_pose.leg_fr.knee, 0.7);
                    pose.leg_fr.paw = lerp_vec3(pose.leg_fr.paw, move_pose.leg_fr.paw, 0.7);
                } else {
                    pose.leg_fl.hip = lerp_vec3(pose.leg_fl.hip, move_pose.leg_fl.hip, 0.7);
                    pose.leg_fl.knee = lerp_vec3(pose.leg_fl.knee, move_pose.leg_fl.knee, 0.7);
                    pose.leg_fl.paw = lerp_vec3(pose.leg_fl.paw, move_pose.leg_fl.paw, 0.7);
                }
            }
            pose
        };

        let contact = raw_pose.vfx.paw_impact;
        let mut final_pose = if let Some(ref from_pose) = self.blend_from_pose {
            self.blend_elapsed += dt;
            if self.blend_elapsed >= self.blend_duration {
                self.blend_from_pose = None;
                raw_pose
            } else {
                let u_blend = self.blend_elapsed / self.blend_duration;
                blend_poses(from_pose, &raw_pose, u_blend)
            }
        } else {
            raw_pose
        };

        if self.fast_wake_hop_elapsed >= 0.0 {
            self.fast_wake_hop_elapsed += dt;
            if self.fast_wake_hop_elapsed >= 0.28 {
                self.fast_wake_hop_elapsed = -1.0;
            } else {
                let hq = self.fast_wake_hop_elapsed / 0.28;
                final_pose.jump_elevation += (hq * PI).sin() * 11.0;
            }
        }

        if self.turn_hop > 0.04 && !self.grab_active && !self.rolling_active && !dizzy_pinned {
            final_pose.jump_elevation += self.turn_hop * 2.4;
        }

        let dist_to_grab = (goal_tip_x - self.x).hypot(goal_tip_y - self.y);
        let grab_close_enough = self.grab_active
            && self.override_clip.is_none()
            && dist_to_grab < grab_reach + 120.0 * eff_scale;
        let target_grab_blend = if grab_close_enough { 1.0 } else { 0.0 };
        self.grab_blend +=
            (target_grab_blend - self.grab_blend) * (1.0 - (-dt / 0.075).exp());
        if self.grab_blend > 0.005 {
            self.grab_phase = (self.grab_phase + dt / ClipId::Stretch.meta().duration) % 1.0;
            let stretch_pose = evaluate_clip_pose(
                ClipId::Stretch,
                self.grab_phase,
                species,
                &ClipEvalDynamics {
                    spine_bend: Some(self.spine_bend),
                    tail_inertia_side: Some(self.tail_side),
                    head_look_yaw: Some(head_look_yaw),
                    gaze_x: Some(gaze_x),
                    gaze_y: Some(gaze_y),
                    ear_lag: Some(self.ear_lag),
                    grab_height: Some(self.grab_height),
                    loading_spinner_alpha: Some(self.loading_spinner_alpha),
                    loading_spinner_phase: Some(self.loading_spinner_phase),
                    ..Default::default()
                },
            );
            self.apply_hybrid_grab_overlay(
                &mut final_pose,
                &stretch_pose,
                self.grab_blend,
                species,
                render_scale,
            );
        } else if !self.grab_active && self.grab_screen_target.is_some() {
            self.grab_screen_target = None;
        }

        if awake_look
            && final_pose.eye_dizzy < 0.2
            && final_pose.eye_happy < 0.3
            && final_pose.eye_open > 0.35
        {
            if self.auto_blink_elapsed >= 0.0 {
                self.auto_blink_elapsed += dt;
                let close_t = 0.065;
                let hold_t = 0.03;
                let open_t = 0.11;
                let total_t = close_t + hold_t + open_t;
                if self.auto_blink_elapsed >= total_t {
                    self.auto_blink_elapsed = -1.0;
                } else {
                    let lid_open = if self.auto_blink_elapsed < close_t {
                        1.0 - quintic_blend_factor(self.auto_blink_elapsed / close_t)
                    } else if self.auto_blink_elapsed < close_t + hold_t {
                        0.0
                    } else {
                        quintic_blend_factor((self.auto_blink_elapsed - close_t - hold_t) / open_t)
                    };
                    final_pose.eye_open = final_pose.eye_open.min(lid_open);
                }
            } else {
                self.next_auto_blink_in -= dt;
                if self.next_auto_blink_in <= 0.0 {
                    self.auto_blink_elapsed = 0.0;
                    self.next_auto_blink_in = if self.rng.next_f64() < 0.18 {
                        0.38
                    } else {
                        2.4 + self.rng.next_f64() * 2.8
                    };
                }
            }

            let play_excite = (if watch_yarn { 0.18 } else { 0.0 })
                + clamp((ground_speed - 120.0) / 500.0, 0.0, 0.2)
                + if self.fast_wake_hop_elapsed >= 0.0 {
                    0.22
                } else {
                    0.0
                };
            final_pose.pupil_scale = clamp(final_pose.pupil_scale + play_excite, 0.85, 1.32);
        }

        if self.meow_overlay_elapsed >= 0.0 {
            self.meow_overlay_elapsed += dt;
            let meow_dur = ClipId::Meow.meta().duration;
            if self.meow_overlay_elapsed >= meow_dur {
                self.meow_overlay_elapsed = -1.0;
            } else {
                let u_m = clamp(self.meow_overlay_elapsed / meow_dur, 0.0, 1.0);
                let env = (u_m * PI).sin();
                let tremble = env * (u_m * 41.0).sin() * 0.28;
                let d_head_y = env * 1.8 + tremble;
                let d_head_pitch = env * 0.28 + tremble * 0.14;
                let old_head = final_pose.head;
                final_pose.head.y += d_head_y;
                final_pose.head_pitch += d_head_pitch;
                let sync_ear = |pt: Vec3| -> Vec3 {
                    let rel = Vec3::new(pt.x - old_head.x, pt.y - old_head.y, pt.z - old_head.z);
                    let pitched = rotate_head_point(rel, d_head_pitch, 0.0, 0.0);
                    Vec3::new(
                        final_pose.head.x + pitched.x,
                        final_pose.head.y + pitched.y,
                        final_pose.head.z + pitched.z,
                    )
                };
                final_pose.ear_l_base = sync_ear(final_pose.ear_l_base);
                final_pose.ear_l_tip = sync_ear(final_pose.ear_l_tip);
                final_pose.ear_r_base = sync_ear(final_pose.ear_r_base);
                final_pose.ear_r_tip = sync_ear(final_pose.ear_r_tip);

                final_pose.mouth_open = final_pose.mouth_open.max(clamp(
                    env * 0.94 + env * (u_m * 67.0).sin() * 0.1,
                    0.0,
                    1.0,
                ));
                let happy_bloom = quintic_blend_factor(clamp((u_m - 0.16) / 0.14, 0.0, 1.0))
                    * (1.0 - quintic_blend_factor(clamp((u_m - 0.66) / 0.16, 0.0, 1.0)));
                final_pose.eye_happy = final_pose.eye_happy.max(happy_bloom);
                if let Some(progress) = crate::clips::vocal_bubble_progress(u_m) {
                    final_pose.vfx.speech_bubble = Some(SpeechBubbleVfx {
                        progress,
                        loud: self.vocal_loud,
                        custom_text: None,
                    });
                }
            }
        }

        let active_clip = self.override_clip.unwrap_or(self.current_clip);
        let is_locomoting = matches!(active_clip, ClipId::Walk | ClipId::Run);
        let allow_foot_lock = !self.rolling_active
            && (matches!(
                active_clip,
                ClipId::Idle | ClipId::Sit | ClipId::Loading | ClipId::Meow
            ) || is_locomoting);
        self.apply_anti_skate_foot_pins(
            &mut final_pose,
            dt,
            species,
            render_scale,
            allow_foot_lock,
            is_locomoting,
            ground_speed,
            self.grab_blend > 0.15,
        );
        // Solve the contacting paw after pose blends, squash and foot locking. Otherwise
        // a turn or the last grounded walk frame can pull it off the click point.
        if matches!(active_clip, ClipId::LeftPaw | ClipId::RightPaw | ClipId::BothPaws) {
            let u = self.override_elapsed / active_clip.meta().duration;
            final_pose.vfx.paw_impact = contact;
            self.apply_click_strike_ik(&mut final_pose, active_clip, u, species, render_scale);
        }

        if self.blend_from_pose.is_some() || self.grab_blend > 0.005 {
            restore_cat_tail(&mut final_pose, species.proportions.tail_length);
        }
        self.last_evaluated_pose = Some(final_pose.clone());
        final_pose
    }

    fn apply_hybrid_grab_overlay(
        &self,
        pose: &mut RigPose3D,
        stretch: &RigPose3D,
        g: f64,
        species: &SpeciesProfile,
        render_scale: f64,
    ) {
        let leg_h = species.proportions.leg_length;
        let upper_l = leg_h * 0.52;
        let lower_l = leg_h * 0.54;

        pose.hip = lerp_vec3(pose.hip, stretch.hip, 0.85 * g);
        pose.spine = lerp_vec3(pose.spine, stretch.spine, 0.88 * g);
        pose.chest = lerp_vec3(pose.chest, stretch.chest, 0.9 * g);
        pose.neck = lerp_vec3(pose.neck, stretch.neck, 0.9 * g);
        pose.head = lerp_vec3(pose.head, stretch.head, 0.9 * g);
        pose.head_pitch += (stretch.head_pitch - pose.head_pitch) * 0.9 * g;
        pose.head_yaw += (stretch.head_yaw - pose.head_yaw) * 0.9 * g;
        pose.head_roll += (stretch.head_roll - pose.head_roll) * 0.9 * g;
        pose.ear_l_base = lerp_vec3(pose.ear_l_base, stretch.ear_l_base, g);
        pose.ear_l_tip = lerp_vec3(pose.ear_l_tip, stretch.ear_l_tip, g);
        pose.ear_r_base = lerp_vec3(pose.ear_r_base, stretch.ear_r_base, g);
        pose.ear_r_tip = lerp_vec3(pose.ear_r_tip, stretch.ear_r_tip, g);
        for i in 0..pose.tail.len() {
            pose.tail[i] = lerp_vec3(pose.tail[i], stretch.tail[i], 0.9 * g);
        }
        pose.eye_open = pose.eye_open.min(1.0 - (1.0 - stretch.eye_open) * g);
        pose.pupil_scale += (stretch.pupil_scale - pose.pupil_scale) * g;

        let stance_x = species.proportions.chest_radius * 0.7;
        let bl_paw = Vec3::new(pose.leg_bl.paw.x, pose.leg_bl.paw.y, pose.leg_bl.paw.z - 4.2 * g);
        let br_paw = Vec3::new(pose.leg_br.paw.x, pose.leg_br.paw.y, pose.leg_br.paw.z - 4.2 * g);
        pose.leg_bl = solve_two_bone_ik(
            Vec3::new(pose.hip.x - stance_x, pose.hip.y - 1.0, pose.hip.z + 0.3),
            bl_paw,
            upper_l,
            lower_l,
            1.0,
        );
        pose.leg_br = solve_two_bone_ik(
            Vec3::new(pose.hip.x + stance_x, pose.hip.y - 1.0, pose.hip.z + 0.3),
            br_paw,
            upper_l,
            lower_l,
            1.0,
        );

        let mut target_fl = stretch.leg_fl.paw;
        let mut target_fr = stretch.leg_fr.paw;

        if let Some((gx, gy)) = self.grab_screen_target {
            let ground_y = self.y;
            let (raw_lx, raw_lz) = unproject_screen_to_local(
                gx,
                gy,
                self.x,
                ground_y,
                self.facing_angle,
                render_scale,
                self.grab_height,
            );
            let max_reach: f64 = 30.0;
            let mag_raw = raw_lx.hypot(raw_lz);
            let mag = if mag_raw == 0.0 { 1.0 } else { mag_raw };
            let clamped_mag = max_reach.min(mag);
            let lx = (raw_lx / mag) * clamped_mag;
            let lz = (species.proportions.torso_length * 0.9).max((raw_lz / mag) * clamped_mag);

            pose.chest.x += clamp(lx * 0.15, -2.8, 2.8) * g;
            pose.chest.z += clamp((lz - pose.chest.z) * 0.15, -1.0, 3.2) * g;

            let paw_half_gap = 3.4_f64.max(stance_x * 0.62);
            target_fl = Vec3::new(lx - paw_half_gap, self.grab_height, lz);
            target_fr = Vec3::new(lx + paw_half_gap, self.grab_height, lz);
        }

        let front_upper_l = leg_h * (0.52 + 0.28 * g);
        let front_lower_l = leg_h * (0.54 + 0.28 * g);
        let blended_fl = lerp_vec3(pose.leg_fl.paw, target_fl, g);
        let blended_fr = lerp_vec3(pose.leg_fr.paw, target_fr, g);
        pose.leg_fl = solve_two_bone_ik(
            Vec3::new(
                pose.chest.x - stance_x * 0.85,
                pose.chest.y - 1.2,
                pose.chest.z + 0.6 * g,
            ),
            blended_fl,
            front_upper_l,
            front_lower_l,
            -1.0,
        );
        pose.leg_fr = solve_two_bone_ik(
            Vec3::new(
                pose.chest.x + stance_x * 0.85,
                pose.chest.y - 1.2,
                pose.chest.z + 0.6 * g,
            ),
            blended_fr,
            front_upper_l,
            front_lower_l,
            -1.0,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_anti_skate_foot_pins(
        &mut self,
        pose: &mut RigPose3D,
        dt: f64,
        species: &SpeciesProfile,
        render_scale: f64,
        allow_lock: bool,
        is_locomoting: bool,
        ground_speed: f64,
        hind_legs_only: bool,
    ) {
        let airborne_release = if pose.jump_elevation > 1.4 {
            0.0
        } else {
            1.0 - self.run_overdrive * 0.88
        };
        let target_weight = if allow_lock { airborne_release } else { 0.0 };
        let rate = if target_weight > self.foot_pin_weight {
            14.0
        } else {
            22.0
        };
        self.foot_pin_weight +=
            (target_weight - self.foot_pin_weight) * (1.0 - (-dt * rate).exp());

        let sin_pitch = 0.37460659;
        let ground_y = self.y;
        let alpha = self.facing_angle + pose.spin_yaw_offset;
        let cos_a = alpha.cos();
        let sin_a = alpha.sin();

        let local_to_screen = |lx: f64, lz: f64| -> (f64, f64) {
            let wx = lz * cos_a - lx * sin_a;
            let wz = lz * sin_a + lx * cos_a;
            (
                self.x + wx * render_scale,
                ground_y + wz * sin_pitch * render_scale,
            )
        };

        let screen_to_local = |sx: f64, sy: f64| -> (f64, f64) {
            unproject_screen_to_local(sx, sy, self.x, ground_y, alpha, render_scale, 0.0)
        };

        let limbs = [pose.leg_fl, pose.leg_fr, pose.leg_bl, pose.leg_br];
        let grounded_flags = [
            pose.grounded.fl,
            pose.grounded.fr,
            pose.grounded.bl,
            pose.grounded.br,
        ];

        if self.foot_pin_weight < 0.02 {
            for k in 0..4 {
                let (sx, sy) = local_to_screen(limbs[k].paw.x, limbs[k].paw.z);
                let pin = &mut self.foot_pins[k];
                pin.initialized = true;
                pin.sx = sx;
                pin.sy = sy;
                pin.stepping = false;
                pin.was_grounded = grounded_flags[k];
            }
            return;
        }

        let mut stepping_count = self.foot_pins.iter().filter(|p| p.stepping).count();
        let leg_h = species.proportions.leg_length;
        let upper_l = leg_h * if is_locomoting { 0.64 } else { 0.56 };
        let lower_l = leg_h * if is_locomoting { 0.66 } else { 0.58 };
        let gallop = self.override_clip.unwrap_or(self.current_clip) == ClipId::Run;
        let solve_pinned = |hip, paw, bend| {
            if gallop {
                crate::clips::gallop_leg(hip, paw, bend)
            } else {
                solve_two_bone_ik(hip, paw, upper_l, lower_l, bend)
            }
        };
        let settled = !is_locomoting && self.yaw_vel.abs() < 0.35 && ground_speed < 3.5;

        for k in 0..4 {
            let limb = limbs[k];
            let (ideal_sx, ideal_sy) = local_to_screen(limb.paw.x, limb.paw.z);
            let is_paw_grounded = grounded_flags[k];

            if !self.foot_pins[k].initialized {
                let pin = &mut self.foot_pins[k];
                pin.initialized = true;
                pin.sx = ideal_sx;
                pin.sy = ideal_sy;
                pin.stepping = false;
                pin.was_grounded = is_paw_grounded;
            }

            if hind_legs_only && (k == 0 || k == 1) {
                let pin = &mut self.foot_pins[k];
                pin.sx = ideal_sx;
                pin.sy = ideal_sy;
                pin.stepping = false;
                pin.was_grounded = is_paw_grounded;
                continue;
            }

            let bend_sign = if k == 0 || k == 1 { -1.0 } else { 1.0 };

            if is_locomoting {
                if !is_paw_grounded {
                    let pin = &mut self.foot_pins[k];
                    pin.stepping = false;
                    pin.was_grounded = false;
                    // The gallop curve already matches ground velocity at toe-off.
                    let release_time = if gallop { 0.024 } else { 0.068 };
                    pin.release_blend = (pin.release_blend - dt / release_time).max(0.0);
                    if pin.release_blend <= 0.01 {
                        pin.sx = ideal_sx;
                        pin.sy = ideal_sy;
                        continue;
                    }
                    let (slx, slz) = screen_to_local(pin.sx, pin.sy);
                    let released_paw = Vec3::new(slx, limb.paw.y, slz);
                    let blended_paw =
                        lerp_vec3(limb.paw, released_paw, self.foot_pin_weight * pin.release_blend);
                    let solved = solve_pinned(limb.hip, blended_paw, bend_sign);
                    match k {
                        0 => pose.leg_fl = solved,
                        1 => pose.leg_fr = solved,
                        2 => pose.leg_bl = solved,
                        _ => pose.leg_br = solved,
                    }
                    continue;
                }
                let pin = &mut self.foot_pins[k];
                if !pin.was_grounded {
                    pin.sx = ideal_sx;
                    pin.sy = ideal_sy;
                    pin.was_grounded = true;
                }
                pin.release_blend = 1.0;

                let (plx, plz) = screen_to_local(pin.sx, pin.sy);
                let drift = (plx - limb.paw.x).hypot(plz - limb.paw.z);
                // When a fast turn exceeds the reach, slide the anchor a
                // little instead of stretching the leg across the torso.
                let max_drift = if gallop {
                    2.5
                } else if self.current_clip == ClipId::Run {
                    14.5
                } else {
                    10.5
                };
                if drift > max_drift {
                    let pull = (drift - max_drift) / drift;
                    pin.sx += (ideal_sx - pin.sx) * pull;
                    pin.sy += (ideal_sy - pin.sy) * pull;
                }

                let (slx, slz) = screen_to_local(pin.sx, pin.sy);
                let pinned_paw = Vec3::new(slx, 0.0, slz);
                let blended_paw = lerp_vec3(limb.paw, pinned_paw, self.foot_pin_weight);
                let solved = solve_pinned(limb.hip, blended_paw, bend_sign);
                match k {
                    0 => pose.leg_fl = solved,
                    1 => pose.leg_fr = solved,
                    2 => pose.leg_bl = solved,
                    _ => pose.leg_br = solved,
                }
                continue;
            }

            let pair_idx = match k {
                0 => 1,
                1 => 0,
                2 => 3,
                _ => 2,
            };
            let pair_stepping = self.foot_pins[pair_idx].stepping;
            let pin = &mut self.foot_pins[k];
            pin.was_grounded = true;
            let mut lift_y = 0.0;
            if pin.stepping {
                pin.step_elapsed += dt;
                let u = clamp(pin.step_elapsed / pin.step_duration, 0.0, 1.0);
                let ease = quintic_blend_factor(u);
                pin.target_sx = ideal_sx;
                pin.target_sy = ideal_sy;
                pin.sx = pin.start_sx + (pin.target_sx - pin.start_sx) * ease;
                pin.sy = pin.start_sy + (pin.target_sy - pin.start_sy) * ease;
                lift_y = (u * PI).sin() * 3.1;
                if u >= 1.0 {
                    pin.stepping = false;
                    stepping_count = stepping_count.saturating_sub(1);
                }
            } else if allow_lock {
                let (plx, plz) = screen_to_local(pin.sx, pin.sy);
                let drift = (plx - limb.paw.x).hypot(plz - limb.paw.z);
                let step_threshold = if settled { 2.1 } else { 5.4 };
                if drift > step_threshold && stepping_count < 2 && !pair_stepping {
                    pin.stepping = true;
                    pin.start_sx = pin.sx;
                    pin.start_sy = pin.sy;
                    pin.target_sx = ideal_sx;
                    pin.target_sy = ideal_sy;
                    pin.step_elapsed = 0.0;
                    pin.step_duration = 0.13;
                    stepping_count += 1;
                } else if drift > 13.0 {
                    pin.sx = ideal_sx;
                    pin.sy = ideal_sy;
                }
            }

            let (slx, slz) = screen_to_local(pin.sx, pin.sy);
            let pinned_paw = Vec3::new(slx, limb.paw.y.max(lift_y), slz);
            let blended_paw = lerp_vec3(limb.paw, pinned_paw, self.foot_pin_weight);
            let solved = solve_two_bone_ik(limb.hip, blended_paw, upper_l, lower_l, bend_sign);
            match k {
                0 => pose.leg_fl = solved,
                1 => pose.leg_fr = solved,
                2 => pose.leg_bl = solved,
                _ => pose.leg_br = solved,
            }
        }
    }

    fn apply_click_strike_ik(
        &self,
        pose: &mut RigPose3D,
        clip: ClipId,
        u: f64,
        species: &SpeciesProfile,
        render_scale: f64,
    ) {
        let Some((sx, sy)) = self.strike_screen_pt else {
            return;
        };

        // Anchor world_hit immutably across the impact's entire visible lifetime (RFC F3 / P1-07),
        // independent of IK hit_weight tapering to 0 on the final frames!
        if let Some(ref mut impact) = pose.vfx.paw_impact {
            impact.world_hit = Some((sx, sy));
        }

        let hit_weight = quintic_blend_factor((u - 0.14) / (CONTACT_PHASE - 0.14))
            * (1.0 - quintic_blend_factor((u - 0.53) / 0.33));
        if hit_weight <= 0.01 {
            return;
        }

        let ground_y = self.y;
        let (mut raw_lx, mut raw_lz) = unproject_screen_to_local(
            sx,
            sy,
            self.x,
            ground_y,
            self.facing_angle + pose.spin_yaw_offset,
            render_scale,
            pose.jump_elevation,
        );

        // Invert the same ground-plane stretch as ProjectedRig::transform_body_vec.
        let squash = pose.squash_y.max(0.75).sqrt();
        raw_lx *= squash;
        raw_lz *= squash;
        let max_reach = CAT_PAW_REACH * 1.15;
        let hit_mag_raw = raw_lx.hypot(raw_lz);
        let hit_mag = if hit_mag_raw == 0.0 { 1.0 } else { hit_mag_raw };
        let clamped_mag = max_reach.min(hit_mag);
        let hit_local = Vec3::new(
            (raw_lx / hit_mag) * clamped_mag,
            0.0,
            3.0_f64.max((raw_lz / hit_mag) * clamped_mag),
        );

        pose.chest.x += clamp(hit_local.x * 0.16, -2.5, 2.5) * hit_weight;
        pose.chest.z += clamp((hit_local.z - pose.chest.z) * 0.18, -1.5, 3.2) * hit_weight;

        let leg_h = species.proportions.leg_length;
        let upper_l = leg_h * 0.84;
        let lower_l = leg_h * 0.86;
        let shoulder = |joint: Vec3| {
            // The supporting shoulder stays planted. Bring the striking shoulder
            // forward with the chest instead of stretching only the forearm.
            let extended = Vec3::new(pose.chest.x + joint.x * 0.72, pose.chest.y - 1.4, pose.chest.z);
            lerp_vec3(joint, extended, hit_weight)
        };

        if matches!(clip, ClipId::LeftPaw | ClipId::BothPaws) {
            let target_fl = lerp_vec3(
                pose.leg_fl.paw,
                Vec3::new(
                    if clip == ClipId::BothPaws {
                        hit_local.x - 2.2
                    } else {
                        hit_local.x
                    },
                    hit_local.y,
                    hit_local.z,
                ),
                hit_weight,
            );
            pose.leg_fl = solve_two_bone_ik(shoulder(pose.leg_fl.hip), target_fl, upper_l, lower_l, -1.0);
        }
        if matches!(clip, ClipId::RightPaw | ClipId::BothPaws) {
            let target_fr = lerp_vec3(
                pose.leg_fr.paw,
                Vec3::new(
                    if clip == ClipId::BothPaws {
                        hit_local.x + 2.2
                    } else {
                        hit_local.x
                    },
                    hit_local.y,
                    hit_local.z,
                ),
                hit_weight,
            );
            pose.leg_fr = solve_two_bone_ik(shoulder(pose.leg_fr.hip), target_fr, upper_l, lower_l, -1.0);
        }

        if let Some(ref mut impact) = pose.vfx.paw_impact {
            impact.world_hit = Some((sx, sy));
        }
    }

    /// Exhaustively encodes 100% of all `PetController` fields (compiler-verified via non-wildcard
    /// `let Self { ... } = self;` destructuring!) into bit-exact `u64` words so NO internal field
    /// can ever be silently omitted from determinism verification (P2-R3-01).
    pub fn determinism_state_bits(&self) -> Vec<u64> {
        let Self {
            x,
            y,
            vx,
            vy,
            target_x,
            target_y,
            cursor_vx,
            cursor_vy,
            prev_inst_vx,
            prev_inst_vy,
            last_cursor_move_ms,
            last_sample_ms,
            last_known_now_ms,
            cursor_samples,
            gesture_prev_raw,
            gesture_next_grid_t,
            display_epoch,
            pending_scroll_delta,
            pending_scroll_ms,
            yarn_target,
            dragging_yarn_pose,
            grab_active,
            grab_source,
            grab_height,
            grab_dy,
            grab_blend,
            grab_phase,
            grab_screen_target,
            facing_angle,
            yaw_vel,
            direction,
            prev_smooth_speed,
            accel_norm,
            accel_norm_vel,
            landing_squash,
            landing_squash_vel,
            last_facing_sign,
            turn_squeeze,
            turn_squeeze_vel,
            turn_hop,
            head_look_yaw,
            head_look_yaw_vel,
            head_look_pitch,
            head_look_pitch_vel,
            gaze_x_spring,
            gaze_y_spring,
            idle_saccade_x,
            idle_saccade_y,
            next_saccade_in,
            auto_blink_elapsed,
            next_auto_blink_in,
            click_aim_timer,
            tail_side,
            tail_side_vel,
            ear_lag,
            ear_lag_vel,
            spine_bend,
            hover_shrink,
            scale_multiplier,
            current_clip,
            clip_phase,
            idle_elapsed,
            smooth_speed,
            smooth_fwd_speed,
            walk_off_dwell,
            run_accel_dwell,
            run_overdrive,
            current_stride_scale,
            override_clip,
            override_elapsed,
            override_locked_until,
            override_max_duration,
            override_speed,
            vocal_loud,
            meow_overlay_elapsed,
            rapid_click_queue,
            fast_wake_hop_elapsed,
            purr_origin,
            purr_escape_elapsed,
            last_sleep_sound_at,
            sleep_entered_at,
            loading_end_ms,
            loading_spinner_alpha,
            loading_spinner_phase,
            strike_screen_pt,
            click_ripples,
            rolling_active,
            roll_sign,
            roll_phase,
            roll_vel,
            last_scroll_ms,
            guided_demo,
            last_evaluated_pose,
            blend_from_pose,
            blend_elapsed,
            blend_duration,
            active_state_key,
            foot_pin_weight,
            foot_pins,
            last_sample_pt,
            cur_stroke,
            strokes,
            last_shake_at,
            override_seq,
            settings,
            stage_viewport,
            rng,
            sound_events,
        } = self;

        let mut b = Vec::with_capacity(640);
        let push_str = |out: &mut Vec<u64>, s: &str| {
            out.push(s.len() as u64);
            for byte in s.as_bytes() {
                out.push(*byte as u64);
            }
        };
        let push_opt_str = |out: &mut Vec<u64>, opt: Option<&str>| match opt {
            None => out.push(0),
            Some(s) => {
                out.push(1);
                push_str(out, s);
            }
        };
        let push_opt_f64 = |out: &mut Vec<u64>, v: Option<f64>| match v {
            Some(v) => {
                out.push(1);
                out.push(v.to_bits());
            }
            None => out.push(0),
        };
        let push_opt_pt = |out: &mut Vec<u64>, v: Option<(f64, f64)>| match v {
            Some((px, py)) => {
                out.push(1);
                out.push(px.to_bits());
                out.push(py.to_bits());
            }
            None => out.push(0),
        };
        let push_opt_sample = |out: &mut Vec<u64>, v: Option<SamplePt>| match v {
            None => out.push(0),
            Some(p) => out.extend([1, p.x.to_bits(), p.y.to_bits(), p.t.to_bits()]),
        };
        let push_pose = |out: &mut Vec<u64>, opt: &Option<RigPose3D>| match opt {
            None => out.push(0),
            Some(p) => {
                out.push(1);
                for v in [
                    p.hip, p.spine, p.chest, p.neck, p.head, p.ear_l_base, p.ear_l_tip,
                    p.ear_r_base, p.ear_r_tip, p.leg_fl.hip, p.leg_fl.knee, p.leg_fl.paw,
                    p.leg_fr.hip, p.leg_fr.knee, p.leg_fr.paw, p.leg_bl.hip, p.leg_bl.knee,
                    p.leg_bl.paw, p.leg_br.hip, p.leg_br.knee, p.leg_br.paw,
                ] {
                    out.push(v.x.to_bits());
                    out.push(v.y.to_bits());
                    out.push(v.z.to_bits());
                }
                for t in &p.tail {
                    out.push(t.x.to_bits());
                    out.push(t.y.to_bits());
                    out.push(t.z.to_bits());
                }
                for s in [
                    p.head_pitch, p.head_yaw, p.head_roll, p.gaze_x, p.gaze_y, p.eye_open,
                    p.eye_happy, p.eye_dizzy, p.eye_squint, p.pupil_scale, p.dizzy_phase,
                    p.mouth_open, p.ball_curl, p.roll_pitch, p.belly_up, p.spin_yaw_offset,
                    p.jump_elevation, p.squash_y, p.spinner_alpha, p.spinner_phase,
                ] {
                    out.push(s.to_bits());
                }
                out.push(p.eye_state as u64);
                out.push(
                    (p.grounded.fl as u64)
                        | ((p.grounded.fr as u64) << 1)
                        | ((p.grounded.bl as u64) << 2)
                        | ((p.grounded.br as u64) << 3),
                );
                push_opt_f64(out, p.vfx.dizzy_stars);
                push_opt_f64(out, p.vfx.purr_hearts);
                push_opt_f64(out, p.vfx.sleep_zzz);
                match p.vfx.paw_impact {
                    None => out.push(0),
                    Some(imp) => {
                        out.push(1);
                        out.push(imp.side as u64);
                        out.push(imp.progress.to_bits());
                        push_opt_pt(out, imp.world_hit);
                    }
                }
                match &p.vfx.speech_bubble {
                    None => out.push(0),
                    Some(sb) => {
                        out.push(1);
                        out.push(sb.progress.to_bits());
                        out.push(sb.loud as u64);
                        push_opt_str(out, sb.custom_text.as_deref());
                    }
                }
            }
        };

        for &s in [
            x, y, vx, vy, target_x, target_y, cursor_vx, cursor_vy, prev_inst_vx, prev_inst_vy,
            last_cursor_move_ms, last_sample_ms, last_known_now_ms, gesture_next_grid_t,
            pending_scroll_delta, pending_scroll_ms, grab_height, grab_dy, grab_blend, grab_phase,
            facing_angle, yaw_vel, prev_smooth_speed, accel_norm, accel_norm_vel, landing_squash,
            landing_squash_vel, turn_squeeze, turn_squeeze_vel, turn_hop, head_look_yaw,
            head_look_yaw_vel, head_look_pitch, head_look_pitch_vel, gaze_x_spring, gaze_y_spring,
            idle_saccade_x, idle_saccade_y, next_saccade_in, auto_blink_elapsed,
            next_auto_blink_in, click_aim_timer, tail_side, tail_side_vel, ear_lag, ear_lag_vel,
            spine_bend, scale_multiplier, clip_phase, idle_elapsed, smooth_speed, smooth_fwd_speed,
            walk_off_dwell, run_accel_dwell, run_overdrive, current_stride_scale,
            override_elapsed, override_locked_until,
            override_speed, meow_overlay_elapsed, fast_wake_hop_elapsed, purr_escape_elapsed,
            last_sleep_sound_at, sleep_entered_at, loading_end_ms,
            loading_spinner_alpha, loading_spinner_phase, roll_phase, roll_vel, last_scroll_ms,
            blend_elapsed, blend_duration, foot_pin_weight, last_shake_at, &stage_viewport.0,
            &stage_viewport.1,
        ] {
            b.push(s.to_bits());
        }

        b.push(*display_epoch);
        b.push(rng.state_bits() as u64);
        b.push(*direction as u64);
        b.push(*last_facing_sign as i64 as u64);
        b.push(*hover_shrink as u64);
        b.push(*current_clip as u64);
        b.push(override_clip.map_or(u64::MAX, |c| c as u64));
        push_opt_f64(&mut b, *override_max_duration);
        b.push(*override_seq);
        b.push(*vocal_loud as u64);
        b.push(*grab_active as u64);
        b.push(grab_source.map_or(u64::MAX, |g| g as u64));
        push_opt_pt(&mut b, *grab_screen_target);
        push_opt_pt(&mut b, *yarn_target);
        push_opt_pt(&mut b, *purr_origin);
        b.push(*dragging_yarn_pose as u64);
        b.push(*rolling_active as u64);
        b.push(*roll_sign as i64 as u64);
        push_opt_pt(&mut b, *strike_screen_pt);
        push_opt_sample(&mut b, *gesture_prev_raw);
        push_opt_sample(&mut b, *last_sample_pt);

        b.push(cursor_samples.len() as u64);
        for p in cursor_samples {
            b.extend([p.x.to_bits(), p.y.to_bits(), p.t.to_bits()]);
        }

        b.push(rapid_click_queue.len() as u64);
        for q in rapid_click_queue {
            b.extend([q.button as i64 as u64, q.x.to_bits(), q.y.to_bits(), q.expires_at.to_bits()]);
        }
        b.push(click_ripples.len() as u64);
        for r in click_ripples {
            b.extend([
                r.x.to_bits(), r.y.to_bits(), r.started_at.to_bits(), r.duration.to_bits(),
                r.scale_mult.to_bits(),
            ]);
        }
        match guided_demo {
            None => b.push(0),
            Some(GuidedDemo::WalkTour { started_at, duration, cx, cy, rx, ry }) => {
                b.extend([
                    1, started_at.to_bits(), duration.to_bits(), cx.to_bits(), cy.to_bits(),
                    rx.to_bits(), ry.to_bits(),
                ]);
            }
            Some(GuidedDemo::ScrollRoll { started_at, duration, dir_x }) => {
                b.extend([2, started_at.to_bits(), duration.to_bits(), dir_x.to_bits()]);
            }
            Some(GuidedDemo::DragYarn { started_at, duration, start_x, start_y, grabbed }) => {
                b.extend([
                    3, started_at.to_bits(), duration.to_bits(), start_x.to_bits(),
                    start_y.to_bits(), *grabbed as u64,
                ]);
            }
        }
        match active_state_key {
            StateKey::Idle => b.push(1),
            StateKey::LoadingOff => b.push(2),
            StateKey::LoadingDone => b.push(3),
            StateKey::FastWake => b.push(4),
            StateKey::DrowsyWake => b.push(5),
            StateKey::ClickWake => b.push(6),
            StateKey::PurrEscape => b.push(7),
            StateKey::RollStart => b.push(8),
            StateKey::RollLand => b.push(9),
            StateKey::ActionRoll => b.push(10),
            StateKey::ActionLieDown => b.push(11),
            StateKey::Override(c, seq) => b.extend([12, *c as u64, *seq]),
            StateKey::Recover(c) => b.extend([13, *c as u64]),
            StateKey::WakeToMove => b.push(14),
            StateKey::BreakLoopOverride => b.push(15),
            StateKey::Gait(c) => b.extend([16, *c as u64]),
            StateKey::GrabIdle => b.push(17),
            StateKey::IdleLieDown => b.push(18),
            StateKey::IdleSleep => b.push(19),
            StateKey::IdleSit => b.push(20),
            StateKey::IdleStand => b.push(21),
        }
        for fp in foot_pins {
            b.extend([
                fp.initialized as u64,
                fp.sx.to_bits(),
                fp.sy.to_bits(),
                fp.stepping as u64,
                fp.start_sx.to_bits(),
                fp.start_sy.to_bits(),
                fp.target_sx.to_bits(),
                fp.target_sy.to_bits(),
                fp.step_elapsed.to_bits(),
                fp.step_duration.to_bits(),
                fp.was_grounded as u64,
                fp.release_blend.to_bits(),
            ]);
        }
        b.push(strokes.len() as u64);
        for s in strokes {
            b.extend([s.dx.to_bits(), s.dy.to_bits(), s.len.to_bits(), s.start_time.to_bits(), s.end_time.to_bits()]);
        }
        match cur_stroke {
            None => b.push(0),
            Some(s) => b.extend([1, s.dx.to_bits(), s.dy.to_bits(), s.len.to_bits(), s.start_time.to_bits(), s.end_time.to_bits()]),
        }
        push_str(&mut b, &settings.species_id);
        push_opt_str(&mut b, settings.custom_primary_color.as_deref());
        push_opt_str(&mut b, settings.custom_secondary_color.as_deref());
        push_opt_str(&mut b, settings.custom_eye_color.as_deref());
        for &sv in [
            &settings.size, &settings.follow_speed, &settings.follow_distance,
            &settings.volume, &settings.interaction_volume, &settings.character_volume,
            &settings.idle_sleep_seconds,
        ] {
            b.push(sv.to_bits());
        }
        b.extend([
            settings.sound_enabled as u64,
            settings.interaction_sound_enabled as u64,
            settings.character_sound_enabled as u64,
            settings.paused as u64,
            settings.show_pointer_dot as u64,
            settings.show_bones as u64,
        ]);
        for kind in SoundKind::ALL {
            let item = settings.sound(kind);
            b.extend([item.enabled as u64, item.volume.to_bits()]);
        }
        if !settings.species_settings.is_empty() {
            // Expose dormant profiles in the diagnostic fingerprint while keeping
            // single-cat replay fixtures byte-identical.
            push_str(&mut b, &serde_json::to_string(&settings.species_settings).expect("finite settings"));
        }
        push_str(&mut b, &settings.language);
        b.push(sound_events.len() as u64);
        for ev in sound_events {
            match ev {
                SoundEvent::Vocal { pitch_factor, quiet } => b.extend([1, pitch_factor.to_bits(), *quiet as u64]),
                SoundEvent::PawTap { side } => b.extend([2, *side as u64]),
                SoundEvent::YarnRub => b.push(3),
                SoundEvent::YarnDrop => b.push(4),
                SoundEvent::Roll => b.push(5),
                SoundEvent::Purr { duration_sec } => b.extend([6, duration_sec.to_bits()]),
                SoundEvent::Dizzy => b.push(7),
            }
        }
        push_pose(&mut b, last_evaluated_pose);
        push_pose(&mut b, blend_from_pose);
        b
    }
}
