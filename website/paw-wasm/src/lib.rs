//! WebAssembly bridge running TailKitty's 100% authentic desktop Rust engine (`paw-core::PetController`),
//! authentic 96x96 9-part SDF + `tiny-skia` renderer (`paw-render::StickerRenderer`),
//! authentic `prefs_shared.rs` preview angles & baselines, and offline DSP (`paw-audio/src/dsp.rs`).

#![allow(dead_code)]

#[path = "../../../pawcursor-rs/crates/paw-audio/src/dsp.rs"]
mod dsp;

use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
use paw_core::controller::{GrabOptions, GrabSource, PetController, SoundEvent, SoundKind};
use paw_core::rig3d::{blend_poses, project_rig_pose, quintic_blend_factor, PawSide, ProjectedPoint, RigPose3D};
use paw_core::species::{CoatPattern, SpeciesProfile, ORANGE_CAT_ID, RENDER_SCALE, SPECIES};
use paw_core::types::{ActionTriggerId, ClipId, Direction8, Mulberry32, PetSettings};
use paw_core::yarn::YarnBallPhysics;
use paw_render::sticker::{
    estimate_pet_world_bounds, render_click_ripples, render_target_ripple, RenderPetOptions,
    StickerRenderer,
};
use paw_render::CpuFrameBuffer;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::f64::consts::FRAC_PI_8;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};

const USE_DEFAULT_COLOR: u32 = 0xFFFF_FFFF;
/// Sentinel `dir_idx` meaning: use the native desktop app's `prefs_shared.rs` orientation
/// (`Down + PI/8` = `112.5°` for Cow Cat so blaze, pink nose, bib & both eyes are visible;
/// `DownLeft` = `135°` `CAT_REST_ANGLE` for Black Cat & Orange Cat).
const DIR_DESKTOP_DEFAULT: u32 = 255;

fn rgb_to_hex(rgb: u32) -> Option<String> {
    if rgb == USE_DEFAULT_COLOR || rgb > 0x00FF_FFFF {
        None
    } else {
        Some(format!("#{:06X}", rgb & 0x00FF_FFFF))
    }
}

fn species_from_idx(idx: u32) -> &'static SpeciesProfile {
    SPECIES.get(idx as usize).copied().unwrap_or(SPECIES[0])
}

/// Exact orientation formula from `pawcursor-rs/crates/paw-app/src/prefs_shared.rs:330-334`.
fn desktop_preview_angle_rad(species: &SpeciesProfile, dir_idx: u32) -> f64 {
    if dir_idx == DIR_DESKTOP_DEFAULT {
        if species.coat == CoatPattern::Piebald {
            Direction8::Down.angle_rad() + FRAC_PI_8
        } else {
            Direction8::DownLeft.angle_rad()
        }
    } else {
        Direction8::ALL
            .get(dir_idx as usize)
            .copied()
            .unwrap_or(Direction8::DownLeft)
            .angle_rad()
    }
}

fn clip_from_idx(idx: u32) -> ClipId {
    match idx {
        0 => ClipId::Idle,
        1 => ClipId::Walk,
        2 => ClipId::Run,
        3 => ClipId::Sit,
        4 => ClipId::Loading,
        5 => ClipId::LieDown,
        6 => ClipId::Sleep,
        7 => ClipId::WakeUp,
        8 => ClipId::LeftPaw,
        9 => ClipId::RightPaw,
        10 => ClipId::BothPaws,
        11 => ClipId::SpinAndFall,
        12 => ClipId::PurrAndTurn,
        13 => ClipId::Stretch,
        14 => ClipId::Meow,
        15 => ClipId::Roll,
        _ => ClipId::Idle,
    }
}

fn action_from_idx(idx: u32) -> ActionTriggerId {
    match idx {
        0 => ActionTriggerId::Move,
        1 => ActionTriggerId::LeftClick,
        2 => ActionTriggerId::RightClick,
        3 => ActionTriggerId::MiddleClick,
        4 => ActionTriggerId::DragYarn,
        5 => ActionTriggerId::Load,
        6 => ActionTriggerId::Scroll,
        7 => ActionTriggerId::Volume,
        8 => ActionTriggerId::ShakeGently,
        9 => ActionTriggerId::ShakeHard,
        10 => ActionTriggerId::Rest,
        _ => ActionTriggerId::Move,
    }
}

fn action_to_idx(action: ActionTriggerId) -> u32 {
    match action {
        ActionTriggerId::Move => 0,
        ActionTriggerId::LeftClick => 1,
        ActionTriggerId::RightClick => 2,
        ActionTriggerId::MiddleClick => 3,
        ActionTriggerId::DragYarn => 4,
        ActionTriggerId::Load => 5,
        ActionTriggerId::Scroll => 6,
        ActionTriggerId::Volume => 7,
        ActionTriggerId::ShakeGently => 8,
        ActionTriggerId::ShakeHard => 9,
        ActionTriggerId::Rest => 10,
    }
}

fn sound_event_code(ev: SoundEvent) -> u32 {
    match ev {
        SoundEvent::PawTap { side: PawSide::Left } => 0,
        SoundEvent::PawTap { side: PawSide::Right } => 1,
        SoundEvent::PawTap { side: PawSide::Both } => 2,
        SoundEvent::Roll => 3,
        SoundEvent::YarnRub => 4,
        SoundEvent::YarnDrop => 5,
        SoundEvent::Vocal { quiet: false, .. } => 6,
        SoundEvent::Vocal { quiet: true, .. } => 7,
        SoundEvent::Purr { .. } => 8,
        SoundEvent::Dizzy => 9,
    }
}

/// High-precision floating-point unpremultiply from `tiny-skia` premultiplied RGBA8
/// into browser `ImageData` straight RGBA8 (minimizes 8-bit edge quantization on sticker halos & shadows).
fn unpremultiply_rgba_into(src: &[u8], dst: &mut Vec<u8>) {
    dst.resize(src.len(), 0);
    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let a = s[3];
        if a == 0 {
            d[0] = 0;
            d[1] = 0;
            d[2] = 0;
            d[3] = 0;
        } else if a == 255 {
            d[0] = s[0];
            d[1] = s[1];
            d[2] = s[2];
            d[3] = 255;
        } else {
            let inv = 255.0 / (a as f32);
            d[0] = ((s[0] as f32) * inv + 0.5).min(255.0) as u8;
            d[1] = ((s[1] as f32) * inv + 0.5).min(255.0) as u8;
            d[2] = ((s[2] as f32) * inv + 0.5).min(255.0) as u8;
            d[3] = a;
        }
    }
}

fn hex_color(r: u8, g: u8, b: u8, a: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.anti_alias = true;
    p.set_color(
        Color::from_rgba((r as f32) / 255.0, (g as f32) / 255.0, (b as f32) / 255.0, a)
            .unwrap_or(Color::WHITE),
    );
    p
}

fn draw_delicate_web_bones(
    pix: &mut Pixmap,
    pose: &RigPose3D,
    facing_angle_rad: f64,
    cx: f64,
    gy: f64,
    scale: f64,
    dpr: f64,
) {
    let rig = project_rig_pose(pose, facing_angle_rad, cx, gy, scale);
    let tf = Transform::from_scale(dpr as f32, dpr as f32);

    let line_w = ((scale as f32) * 0.36).clamp(0.95, 1.80);
    let joint_r = ((scale as f32) * 0.45).clamp(1.15, 2.25);
    let ring_w = ((scale as f32) * 0.24).clamp(0.72, 1.16);

    let lerp_pt = |a: ProjectedPoint, b: ProjectedPoint, t: f64| -> ProjectedPoint {
        ProjectedPoint {
            sx: a.sx + (b.sx - a.sx) * t,
            sy: a.sy + (b.sy - a.sy) * t,
            depth: a.depth + (b.depth - a.depth) * t,
        }
    };

    let draw_seg = |pix: &mut Pixmap, a: ProjectedPoint, b: ProjectedPoint, rgb: (u8, u8, u8)| {
        let mut pb = PathBuilder::new();
        pb.move_to(a.sx as f32, a.sy as f32);
        pb.line_to(b.sx as f32, b.sy as f32);
        if let Some(path) = pb.finish() {
            let stroke = Stroke {
                width: line_w,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pix.stroke_path(&path, &hex_color(rgb.0, rgb.1, rgb.2, 0.92), &stroke, tf, None);
        }
    };

    let draw_joint = |pix: &mut Pixmap, pt: ProjectedPoint, rgb: (u8, u8, u8), r_mult: f32| {
        if let Some(cp) = PathBuilder::from_circle(pt.sx as f32, pt.sy as f32, joint_r * r_mult) {
            pix.fill_path(&cp, &hex_color(255, 255, 255, 0.96), FillRule::Winding, tf, None);
            let stroke = Stroke {
                width: ring_w,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pix.stroke_path(&cp, &hex_color(rgb.0, rgb.1, rgb.2, 0.95), &stroke, tf, None);
        }
    };

    let c_tail = (176, 124, 255);
    for i in 0..rig.tail.len().saturating_sub(1) {
        draw_seg(pix, rig.tail[i], rig.tail[i + 1], c_tail);
    }
    for i in (1..rig.tail.len()).step_by(2) {
        draw_joint(pix, rig.tail[i], c_tail, 0.86);
    }

    for (limb, col) in [
        (rig.leg_fl, (51, 181, 229)),
        (rig.leg_bl, (51, 181, 229)),
        (rig.leg_fr, (255, 93, 115)),
        (rig.leg_br, (255, 93, 115)),
    ] {
        draw_seg(pix, limb.hip, limb.knee, col);
        draw_seg(pix, limb.knee, limb.paw, col);
        draw_joint(pix, limb.hip, col, 0.92);
        draw_joint(pix, limb.knee, col, 0.92);
        draw_joint(pix, limb.paw, col, 0.98);
    }

    let c_spine = (234, 183, 60);
    draw_seg(pix, rig.hip, rig.spine, c_spine);
    draw_seg(pix, rig.spine, rig.chest, c_spine);
    draw_seg(pix, rig.chest, rig.neck, c_spine);
    draw_seg(pix, rig.neck, rig.head, c_spine);
    draw_joint(pix, rig.hip, c_spine, 0.96);
    draw_joint(pix, rig.spine, c_spine, 0.96);
    draw_joint(pix, rig.chest, c_spine, 0.96);
    draw_joint(pix, rig.head, c_spine, 1.06);

    let c_ear = (95, 211, 141);
    let ear_l_in = lerp_pt(rig.ear_l_base, rig.ear_l_tip, 0.80);
    let ear_r_in = lerp_pt(rig.ear_r_base, rig.ear_r_tip, 0.80);
    draw_seg(pix, rig.head, rig.ear_l_base, c_ear);
    draw_seg(pix, rig.ear_l_base, ear_l_in, c_ear);
    draw_seg(pix, rig.head, rig.ear_r_base, c_ear);
    draw_seg(pix, rig.ear_r_base, ear_r_in, c_ear);
    draw_joint(pix, ear_l_in, c_ear, 0.88);
    draw_joint(pix, ear_r_in, c_ear, 0.88);
}

/// Computes `prefs_shared.rs`-aligned fixed baseline & scale inside `(lw, lh)` so the cat's feet
/// stay planted on a consistent ground line (`lh * 0.5 + 17.0 * scale`, just like the native
/// Preferences window!) while ensuring tall VFX (`Meow` bubble, `Zzz`, raised tail) never clip.
fn compute_desktop_preview_placement(
    species: &SpeciesProfile,
    clip: ClipId,
    angle_rad: f64,
    lw: u32,
    lh: u32,
    scale_mult: f64,
) -> (f64, f64, f64) {
    let fw = lw as f64;
    let fh = lh as f64;
    let dyn_default = ClipEvalDynamics::default();

    let mut min_lx = f64::INFINITY;
    let mut max_lx = f64::NEG_INFINITY;
    let mut min_ly = f64::INFINITY;
    let mut max_ly = f64::NEG_INFINITY;
    for step in 0..12 {
        let s = (step as f64) / 12.0;
        let p_sample = evaluate_clip_pose(clip, s, species, &dyn_default);
        let b = estimate_pet_world_bounds(
            &p_sample,
            angle_rad,
            species,
            0.0,
            0.0,
            1.0,
            1.55,
            true,
            false,
        );
        min_lx = min_lx.min(b.x);
        max_lx = max_lx.max(b.x + b.width);
        min_ly = min_ly.min(b.y);
        max_ly = max_ly.max(b.y + b.height);
    }

    let pad = if lw <= 56 || lh <= 56 { 1.5 } else { 2.5 };
    let avail_w = (fw - pad * 2.0).max(12.0);
    let avail_h = (fh - pad * 2.0).max(12.0);

    // `scale_mult` maps directly to native desktop `PetSettings.size` (`1.0` = 100% desktop
    // overlay size `RENDER_SCALE = 2.32`; `0.68` = native `prefs_shared.rs` preview card size),
    // clamped by `fit_scale` so small tiles/avatars never clip ears, tails, or comic bubbles.
    let desired_scale = RENDER_SCALE * scale_mult.clamp(0.25, 1.85);
    let fit_scale = (avail_w / (max_lx - min_lx).max(36.0))
        .min(avail_h / (max_ly - min_ly).max(39.0));
    let sc = desired_scale.min(fit_scale);

    // Fixed `prefs_shared.rs` ground baseline (`fh * 0.5 + 17.0 * sc`), clamped only if VFX reaches top/bottom
    let min_gy = (-min_ly) * sc + pad;
    let max_gy = (fh - pad - max_ly * sc).max(min_gy);
    let gy = (fh * 0.5 + 17.0 * sc).clamp(min_gy, max_gy);

    let min_cx = (-min_lx) * sc + pad;
    let max_cx = (fw - pad - max_lx * sc).max(min_cx);
    let cx = (fw * 0.5).clamp(min_cx, max_cx);
    (cx, gy, sc)
}

/// Persistent preview slot adding the native desktop `PetController` living micro-dynamics
/// (quintic natural blinking + 18% double-blinks, subtle breathing gaze/ear motion, and C2 quintic
/// crossfade blending between clips!) to `<CatCanvas>` instances.
struct LivePreviewSlot {
    in_use: bool,
    clip: ClipId,
    phase: f64,
    prev_pose: Option<RigPose3D>,
    blend_from: Option<RigPose3D>,
    blend_elapsed: f64,
    blend_duration: f64,
    rng: Mulberry32,
    blink_elapsed: f64,
    next_blink_in: f64,
    breath_clock: f64,
}

impl LivePreviewSlot {
    fn new(seed: u32) -> Self {
        let mut rng = Mulberry32::new(seed);
        let first_blink = 1.4 + rng.next_f64() * 2.6;
        let initial_breath = rng.next_f64() * 10.0;
        Self {
            in_use: true,
            clip: ClipId::Idle,
            phase: 0.0,
            prev_pose: None,
            blend_from: None,
            blend_elapsed: 0.0,
            blend_duration: 0.18,
            rng,
            blink_elapsed: -1.0,
            next_blink_in: first_blink,
            breath_clock: initial_breath,
        }
    }

    fn step_pose(
        &mut self,
        target_clip: ClipId,
        species: &SpeciesProfile,
        dt_sec: f64,
        speed: f64,
    ) -> RigPose3D {
        let dt = dt_sec.clamp(0.0, 0.05);
        if target_clip != self.clip {
            if let Some(prev) = self.prev_pose.clone() {
                self.blend_from = Some(prev);
                self.blend_elapsed = 0.0;
                self.blend_duration = 0.18;
            }
            self.clip = target_clip;
            self.phase = 0.0;
        }

        let dur = self.clip.meta().duration.max(0.15);
        self.phase = (self.phase + (dt * speed.max(0.05)) / dur) % 1.0;
        self.breath_clock += dt;

        // Subtle lifelike gaze & ear micro-motion matching desktop `PetController` resting life
        let gentle = matches!(self.clip, ClipId::Idle | ClipId::Sit | ClipId::Loading);
        let gaze_x = if gentle {
            (self.breath_clock * 0.85).sin() * 0.06
        } else {
            0.0
        };
        let gaze_y = if gentle {
            (self.breath_clock * 0.62).cos() * 0.04
        } else {
            0.0
        };
        let head_yaw = if gentle {
            (self.breath_clock * 0.55).sin() * 0.045
        } else {
            0.0
        };
        let tail_side = (self.breath_clock * 1.35).sin() * 0.08;

        let raw_pose = evaluate_clip_pose(
            self.clip,
            self.phase,
            species,
            &ClipEvalDynamics {
                head_look_yaw: Some(head_yaw),
                gaze_x: Some(gaze_x),
                gaze_y: Some(gaze_y),
                tail_inertia_side: Some(tail_side),
                loading_spinner_alpha: if self.clip == ClipId::Loading {
                    Some(1.0)
                } else {
                    None
                },
                loading_spinner_phase: if self.clip == ClipId::Loading {
                    Some((self.breath_clock * std::f64::consts::PI * 2.2) % (std::f64::consts::PI * 2.0))
                } else {
                    None
                },
                ..Default::default()
            },
        );

        let mut pose = if let Some(ref from) = self.blend_from {
            self.blend_elapsed += dt;
            if self.blend_elapsed >= self.blend_duration {
                self.blend_from = None;
                raw_pose
            } else {
                blend_poses(from, &raw_pose, self.blend_elapsed / self.blend_duration)
            }
        } else {
            raw_pose
        };

        // Authentic `PetController` quintic auto-blink (lines 2777-2805 of `controller.rs`!)
        if pose.eye_dizzy < 0.2 && pose.eye_happy < 0.3 && pose.eye_open > 0.35 {
            if self.blink_elapsed >= 0.0 {
                self.blink_elapsed += dt;
                let close_t = 0.065;
                let hold_t = 0.03;
                let open_t = 0.11;
                let total_t = close_t + hold_t + open_t;
                if self.blink_elapsed >= total_t {
                    self.blink_elapsed = -1.0;
                } else {
                    let lid_open = if self.blink_elapsed < close_t {
                        1.0 - quintic_blend_factor(self.blink_elapsed / close_t)
                    } else if self.blink_elapsed < close_t + hold_t {
                        0.0
                    } else {
                        quintic_blend_factor((self.blink_elapsed - close_t - hold_t) / open_t)
                    };
                    pose.eye_open = pose.eye_open.min(lid_open);
                }
            } else {
                self.next_blink_in -= dt;
                if self.next_blink_in <= 0.0 {
                    self.blink_elapsed = 0.0;
                    self.next_blink_in = if self.rng.next_f64() < 0.18 {
                        0.38
                    } else {
                        2.4 + self.rng.next_f64() * 2.8
                    };
                }
            }
        }

        self.prev_pose = Some(pose.clone());
        pose
    }
}

struct ClipRendererState {
    renderer: StickerRenderer,
    fb: CpuFrameBuffer,
    rgba_out: Vec<u8>,
    slots: Vec<LivePreviewSlot>,
    last_phase: f64,
}

impl ClipRendererState {
    fn new() -> Self {
        Self {
            renderer: StickerRenderer::new(),
            fb: CpuFrameBuffer::new(160, 140, 2.0),
            rgba_out: Vec::new(),
            slots: Vec::with_capacity(24),
            last_phase: 0.0,
        }
    }
}

fn yarn_hit_generous(
    yarn: &YarnBallPhysics,
    px: f64,
    py: f64,
) -> paw_core::yarn::YarnHitResult {
    use paw_core::yarn::{YarnDragMode, YarnHitResult, YARN_TAIL_COUNT};
    let speed = yarn.vx.hypot(yarn.vy);
    let catch_pad = if speed > 25.0 { 48.0 } else { 26.0 };
    if (px - yarn.x).hypot(py - (yarn.y - yarn.z)) <= yarn.radius + catch_pad {
        return YarnHitResult {
            hit: true,
            mode: YarnDragMode::Ball,
            tail_index: 0,
        };
    }
    for i in 0..YARN_TAIL_COUNT {
        if (px - yarn.tail[i].x).hypot(py - yarn.tail[i].y) <= 20.0 {
            return YarnHitResult {
                hit: true,
                mode: YarnDragMode::Tail,
                tail_index: i,
            };
        }
    }
    YarnHitResult {
        hit: false,
        mode: YarnDragMode::Ball,
        tail_index: 0,
    }
}

struct PlaygroundState {
    ctrl: PetController,
    yarn: YarnBallPhysics,
    renderer: StickerRenderer,
    fb: CpuFrameBuffer,
    rgba_out: Vec<u8>,
    width: f64,
    height: f64,
    dpr: f64,
    inset_top: f64,
    inset_right: f64,
    inset_bottom: f64,
    inset_left: f64,
    clock_ms: f64,
    show_bones: bool,
    pointer_down_pt: Option<(f64, f64)>,
    arm_cat_body_drag: bool,
    dragging_cat_body: bool,
    yarn_down_pt: Option<(f64, f64)>,
    yarn_drag_moved: bool,
    yarn_vel_samples: VecDeque<(f64, f64, f64)>,
    last_yarn_dribble_ms: f64,
    last_user_pointer_ms: f64,
    auto_chase_kicks: u8,
    file_grab_active: bool,
    initialized_positions: bool,
    initial_intro_load: bool,
    intro_pointer_origin: Option<(f64, f64)>,
    sound_queue: VecDeque<u32>,
}

impl PlaygroundState {
    fn new() -> Self {
        let mut ctrl = PetController::new(720.0, 468.0, 0x7A11_C471);
        let mut settings = PetSettings::default();
        settings.species_id = ORANGE_CAT_ID.to_string();
        settings.show_pointer_dot = false;
        settings.idle_sleep_seconds = 7.5;
        settings.size = 1.0;
        ctrl.update_settings(settings);
        ctrl.stage_viewport = (1440.0, 900.0);
        let yarn = YarnBallPhysics::new(1040.0, 520.0);
        Self {
            ctrl,
            yarn,
            renderer: StickerRenderer::new(),
            fb: CpuFrameBuffer::new(1440, 900, 1.5),
            rgba_out: Vec::new(),
            width: 1440.0,
            height: 900.0,
            dpr: 1.5,
            inset_top: 124.0,
            inset_right: 64.0,
            inset_bottom: 152.0,
            inset_left: 64.0,
            clock_ms: 200.0,
            show_bones: false,
            pointer_down_pt: None,
            arm_cat_body_drag: false,
            dragging_cat_body: false,
            yarn_down_pt: None,
            yarn_drag_moved: false,
            yarn_vel_samples: VecDeque::with_capacity(16),
            last_yarn_dribble_ms: 0.0,
            last_user_pointer_ms: 0.0,
            auto_chase_kicks: 0,
            file_grab_active: false,
            initialized_positions: false,
            initial_intro_load: false,
            intro_pointer_origin: None,
            sound_queue: VecDeque::new(),
        }
    }

    /// Clamps incoming pointer target inside safe stage insets BEFORE passing to `PetController`,
    /// so `PetController::step()` owns `ctrl.x / ctrl.y` 100% natively without post-step snapping
    /// (completely eliminating the edge treadmill gallop bug!).
    fn clamp_target(&self, x: f64, y: f64) -> (f64, f64) {
        let min_x = self.inset_left.max(24.0);
        let max_x = (self.width - self.inset_right.max(24.0)).max(min_x);
        let min_y = self.inset_top.max(40.0);
        let max_y = (self.height - self.inset_bottom.max(24.0)).max(min_y);
        (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
    }

    fn advance_clock(&mut self, raw_ms: f64) -> f64 {
        if raw_ms.is_finite() && raw_ms > self.clock_ms {
            self.clock_ms = raw_ms;
        }
        self.clock_ms
    }

    fn advance_step_clock(&mut self, raw_ms: f64, dt_sec: f64) -> f64 {
        if raw_ms.is_finite() && raw_ms > self.clock_ms {
            self.clock_ms = raw_ms;
        } else {
            self.clock_ms += dt_sec.clamp(0.001, 0.05) * 1000.0;
        }
        self.clock_ms
    }

    fn cancel_loading_if_active(&mut self, now_ms: f64) {
        self.initial_intro_load = false;
        self.intro_pointer_origin = None;
        if self.ctrl.is_loading_active(now_ms) {
            self.ctrl.toggle_loading(0.0, now_ms);
        }
    }
}

struct AudioScratch {
    pcm: Vec<f32>,
    seed: u32,
}

impl AudioScratch {
    fn new() -> Self {
        Self {
            pcm: Vec::new(),
            seed: 0xC470_1234,
        }
    }
}

thread_local! {
    static CLIP_STATE: RefCell<ClipRendererState> = RefCell::new(ClipRendererState::new());
    static PG_STATE: RefCell<PlaygroundState> = RefCell::new(PlaygroundState::new());
    static AUDIO_STATE: RefCell<AudioScratch> = RefCell::new(AudioScratch::new());
}

// ---------------------------------------------------------------------------
// 1. Live Desktop-Parity Preview Slots & Deterministic Strip Renderer
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn preview_slot_alloc(seed: u32) -> u32 {
    CLIP_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        for (idx, slot) in st.slots.iter_mut().enumerate() {
            if !slot.in_use {
                *slot = LivePreviewSlot::new(seed ^ ((idx as u32).wrapping_mul(0x9E37_79B9)));
                return idx as u32;
            }
        }
        let idx = st.slots.len();
        st.slots.push(LivePreviewSlot::new(
            seed ^ ((idx as u32).wrapping_mul(0x9E37_79B9)),
        ));
        idx as u32
    })
}

#[no_mangle]
pub extern "C" fn preview_slot_free(slot_idx: u32) {
    CLIP_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        if let Some(slot) = st.slots.get_mut(slot_idx as usize) {
            slot.in_use = false;
            slot.prev_pose = None;
            slot.blend_from = None;
        }
    });
}

/// Steps a live preview slot with natural `PetController` auto-blinking, breathing gaze & quintic
/// C2 clip crossfading, and renders at `prefs_shared.rs`-aligned desktop proportions & angle.
#[no_mangle]
pub extern "C" fn preview_slot_render(
    slot_idx: u32,
    species_idx: u32,
    primary_rgb: u32,
    eye_rgb: u32,
    clip_idx: u32,
    dir_idx: u32,
    dt_sec: f64,
    speed: f64,
    show_bones: u32,
    logical_w: u32,
    logical_h: u32,
    dpr: f64,
    scale_mult: f64,
) -> *const u8 {
    CLIP_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let lw = logical_w.clamp(28, 1024);
        let lh = logical_h.clamp(28, 1024);
        let dpr_clamped = dpr.clamp(1.0, 2.25);

        let species = species_from_idx(species_idx);
        let clip = clip_from_idx(clip_idx);
        let angle_rad = desktop_preview_angle_rad(species, dir_idx);
        let primary_hex = rgb_to_hex(primary_rgb);
        let eye_hex = rgb_to_hex(eye_rgb);
        let bones = show_bones != 0;

        let (pose, phase) = if let Some(slot) = st.slots.get_mut(slot_idx as usize) {
            let p = slot.step_pose(clip, species, dt_sec, speed);
            (p, slot.phase)
        } else {
            (
                evaluate_clip_pose(clip, 0.0, species, &ClipEvalDynamics::default()),
                0.0,
            )
        };
        st.last_phase = phase;

        st.fb.resize_if_needed(lw, lh, dpr_clamped);
        st.fb.clear_transparent();

        let (cx, gy, scale) =
            compute_desktop_preview_placement(species, clip, angle_rad, lw, lh, scale_mult);

        let mut opts = RenderPetOptions::new(&pose, angle_rad, species, cx, gy, scale);
        opts.custom_primary_color = primary_hex.as_deref();
        opts.custom_eye_color = eye_hex.as_deref();
        opts.head_only = false;
        opts.show_bones = false;
        opts.show_ground_shadow = lw > 52;

        let ClipRendererState {
            renderer,
            fb,
            rgba_out,
            ..
        } = &mut *st;
        renderer.render(fb, &opts);
        if bones {
            draw_delicate_web_bones(
                fb.pixmap_mut(),
                &pose,
                angle_rad,
                cx,
                gy,
                scale,
                dpr_clamped,
            );
        }
        unpremultiply_rgba_into(fb.rgba_bytes(), rgba_out);
        rgba_out.as_ptr()
    })
}

#[no_mangle]
pub extern "C" fn preview_last_phase() -> f64 {
    CLIP_STATE.with(|c| c.borrow().last_phase)
}

/// Deterministic single-frame renderer (used for static thumbnails & `#sheet` manual frame scrubber).
#[no_mangle]
pub extern "C" fn clip_render(
    species_idx: u32,
    primary_rgb: u32,
    eye_rgb: u32,
    clip_idx: u32,
    dir_idx: u32,
    phase: f64,
    show_bones: u32,
    _head_only_unused: u32,
    logical_w: u32,
    logical_h: u32,
    dpr: f64,
    scale_mult: f64,
) -> *const u8 {
    CLIP_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let lw = logical_w.clamp(28, 1024);
        let lh = logical_h.clamp(28, 1024);
        let dpr_clamped = dpr.clamp(1.0, 2.25);
        st.fb.resize_if_needed(lw, lh, dpr_clamped);
        st.fb.clear_transparent();

        let species = species_from_idx(species_idx);
        let clip = clip_from_idx(clip_idx);
        let angle_rad = desktop_preview_angle_rad(species, dir_idx);
        let dyn_eval = if clip == ClipId::Loading {
            ClipEvalDynamics {
                loading_spinner_alpha: Some(1.0),
                loading_spinner_phase: Some(phase * std::f64::consts::TAU),
                ..Default::default()
            }
        } else {
            ClipEvalDynamics::default()
        };
        let pose = evaluate_clip_pose(clip, phase, species, &dyn_eval);
        let primary_hex = rgb_to_hex(primary_rgb);
        let eye_hex = rgb_to_hex(eye_rgb);
        let bones = show_bones != 0;

        let (cx, gy, scale) =
            compute_desktop_preview_placement(species, clip, angle_rad, lw, lh, scale_mult);

        let mut opts = RenderPetOptions::new(&pose, angle_rad, species, cx, gy, scale);
        opts.custom_primary_color = primary_hex.as_deref();
        opts.custom_eye_color = eye_hex.as_deref();
        opts.head_only = false;
        opts.show_bones = false;
        opts.show_ground_shadow = lw > 52;

        let ClipRendererState {
            renderer,
            fb,
            rgba_out,
            ..
        } = &mut *st;
        renderer.render(fb, &opts);
        if bones {
            draw_delicate_web_bones(
                fb.pixmap_mut(),
                &pose,
                angle_rad,
                cx,
                gy,
                scale,
                dpr_clamped,
            );
        }
        unpremultiply_rgba_into(fb.rgba_bytes(), rgba_out);
        rgba_out.as_ptr()
    })
}

/// Renders an entire N-frame sprite strip (up to 16 frames, single row or 8x2 / 4x4 grid)
/// in ONE single WASM call for `#sheet` `#rows`.
#[no_mangle]
pub extern "C" fn strip_render(
    species_idx: u32,
    primary_rgb: u32,
    eye_rgb: u32,
    clip_idx: u32,
    dir_idx: u32,
    show_bones: u32,
    sample_count: u32,
    cols: u32,
    cell_w: u32,
    cell_h: u32,
    dpr: f64,
    scale_mult: f64,
) -> *const u8 {
    CLIP_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let count = sample_count.clamp(1, 16);
        let ncols = cols.clamp(1, 16);
        let nrows = (count + ncols - 1) / ncols;
        let cw = cell_w.clamp(48, 160);
        let ch = cell_h.clamp(48, 160);
        let total_w = (ncols * cw).clamp(48, 2560);
        let total_h = (nrows * ch).clamp(48, 1024);
        let dpr_c = dpr.clamp(1.0, 2.0);

        st.fb.resize_if_needed(total_w, total_h, dpr_c);
        st.fb.clear_transparent();

        let species = species_from_idx(species_idx);
        let clip = clip_from_idx(clip_idx);
        let angle_rad = desktop_preview_angle_rad(species, dir_idx);
        let primary_hex = rgb_to_hex(primary_rgb);
        let eye_hex = rgb_to_hex(eye_rgb);
        let bones = show_bones != 0;

        let (cx_off, gy_off, scale) =
            compute_desktop_preview_placement(species, clip, angle_rad, cw, ch, scale_mult);

        let ClipRendererState {
            renderer,
            fb,
            rgba_out,
            ..
        } = &mut *st;

        for i in 0..count {
            let col = i % ncols;
            let row = i / ncols;
            let phase = (i as f64) / (count as f64);
            let dyn_eval = if clip == ClipId::Loading {
                ClipEvalDynamics {
                    loading_spinner_alpha: Some(1.0),
                    loading_spinner_phase: Some(phase * std::f64::consts::TAU),
                    ..Default::default()
                }
            } else {
                ClipEvalDynamics::default()
            };
            let pose = evaluate_clip_pose(clip, phase, species, &dyn_eval);
            let cx = (col * cw) as f64 + cx_off;
            let gy = (row * ch) as f64 + gy_off;
            let mut opts = RenderPetOptions::new(&pose, angle_rad, species, cx, gy, scale);
            opts.custom_primary_color = primary_hex.as_deref();
            opts.custom_eye_color = eye_hex.as_deref();
            opts.show_bones = false;
            opts.show_ground_shadow = true;
            renderer.render(fb, &opts);
            if bones {
                draw_delicate_web_bones(
                    fb.pixmap_mut(),
                    &pose,
                    angle_rad,
                    cx,
                    gy,
                    scale,
                    dpr_c,
                );
            }
        }

        unpremultiply_rgba_into(fb.rgba_bytes(), rgba_out);
        rgba_out.as_ptr()
    })
}

#[no_mangle]
pub extern "C" fn clip_buf_width() -> u32 {
    CLIP_STATE.with(|c| c.borrow().fb.physical_width())
}

#[no_mangle]
pub extern "C" fn clip_buf_height() -> u32 {
    CLIP_STATE.with(|c| c.borrow().fb.physical_height())
}

#[no_mangle]
pub extern "C" fn clip_buf_len() -> usize {
    CLIP_STATE.with(|c| c.borrow().rgba_out.len())
}

// ---------------------------------------------------------------------------
// 2. Full-Viewport Desktop-Native `PetController` Engine (`/` & `/playground`)
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn pg_set_stage_insets(top: f64, right: f64, bottom: f64, left: f64) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.inset_top = top.clamp(24.0, 320.0);
        st.inset_right = right.clamp(16.0, 240.0);
        st.inset_bottom = bottom.clamp(16.0, 320.0);
        st.inset_left = left.clamp(16.0, 240.0);
    });
}

#[no_mangle]
pub extern "C" fn pg_init(width: f64, height: f64, dpr: f64, now_ms: f64) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let w = width.clamp(280.0, 3840.0);
        let h = height.clamp(240.0, 2400.0);
        let max_dpr = if w * h > 1_600_000.0 { 1.5 } else { 2.0 };
        let dpr_c = dpr.clamp(1.0, max_dpr);

        let mut preserved_settings = st.ctrl.settings.clone();
        preserved_settings.size = 1.0; // Exact 1.0x native desktop scale (`RENDER_SCALE = 2.32`)!
        let start_x = w * 0.50;
        let start_y = (h * 0.52).clamp(st.inset_top + 40.0, (h - st.inset_bottom - 20.0).max(st.inset_top + 40.0));
        let mut ctrl = PetController::new(start_x, start_y, 0x7A11_C471);
        ctrl.update_settings(preserved_settings);
        ctrl.set_hover_shrink(false);
        ctrl.stage_viewport = (w, h);
        ctrl.facing_angle = Direction8::DownLeft.angle_rad();
        ctrl.direction = Direction8::DownLeft;

        let base_ms = if now_ms.is_finite() {
            now_ms.max(200.0)
        } else {
            200.0
        };
        ctrl.toggle_loading(5200.0, base_ms - 120.0);
        let _ = ctrl.step(0.04, base_ms - 80.0, None);
        let _ = ctrl.step(0.04, base_ms - 40.0, None);
        let _ = ctrl.step(0.04, base_ms, None);

        let (in_top, in_bot) = (st.inset_top, st.inset_bottom);
        st.width = w;
        st.height = h;
        st.dpr = dpr_c;
        st.clock_ms = base_ms;
        st.ctrl = ctrl;
        st.yarn.reset_position(
            (w * 0.70).clamp(120.0, (w - 84.0).max(120.0)),
            (h * 0.58).clamp(in_top + 36.0, (h - in_bot - 24.0).max(in_top + 36.0)),
        );
        st.fb.resize_if_needed(w.round() as u32, h.round() as u32, dpr_c);
        st.pointer_down_pt = None;
        st.arm_cat_body_drag = false;
        st.dragging_cat_body = false;
        st.yarn_down_pt = None;
        st.yarn_drag_moved = false;
        st.yarn_vel_samples.clear();
        st.last_yarn_dribble_ms = 0.0;
        st.last_user_pointer_ms = 0.0;
        st.auto_chase_kicks = 0;
        st.file_grab_active = false;
        st.initialized_positions = true;
        st.initial_intro_load = true;
        st.intro_pointer_origin = None;
        st.sound_queue.clear();
    });
}

#[no_mangle]
pub extern "C" fn pg_init_ambient(width: f64, height: f64, dpr: f64, now_ms: f64) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let w = width.clamp(280.0, 3840.0);
        let h = height.clamp(240.0, 2400.0);
        let max_dpr = if w * h > 1_600_000.0 { 1.5 } else { 2.0 };
        let dpr_c = dpr.clamp(1.0, max_dpr);

        st.inset_top = 112.0;
        st.inset_right = 64.0;
        st.inset_bottom = 36.0;
        st.inset_left = 64.0;

        let mut preserved_settings = st.ctrl.settings.clone();
        preserved_settings.size = 1.0; // Exact 1.0x native desktop scale (`RENDER_SCALE = 2.32`)!
        let start_x = (w * 0.54).clamp(120.0, (w - 120.0).max(120.0));
        let start_y = (h * 0.24).clamp(108.0, (h - 96.0).max(108.0));
        let mut ctrl = PetController::new(start_x, start_y, 0x7A11_C472);
        ctrl.update_settings(preserved_settings);
        ctrl.set_hover_shrink(false);
        ctrl.stage_viewport = (w, h);
        ctrl.facing_angle = Direction8::DownLeft.angle_rad();
        ctrl.direction = Direction8::DownLeft;

        let base_ms = if now_ms.is_finite() {
            now_ms.max(200.0)
        } else {
            200.0
        };
        let _ = ctrl.step(0.016, base_ms, None);

        st.width = w;
        st.height = h;
        st.dpr = dpr_c;
        st.clock_ms = base_ms;
        st.ctrl = ctrl;
        st.fb.resize_if_needed(w.round() as u32, h.round() as u32, dpr_c);
        st.pointer_down_pt = None;
        st.arm_cat_body_drag = false;
        st.dragging_cat_body = false;
        st.yarn_down_pt = None;
        st.yarn_drag_moved = false;
        st.yarn_vel_samples.clear();
        st.last_yarn_dribble_ms = 0.0;
        st.last_user_pointer_ms = base_ms;
        st.auto_chase_kicks = 0;
        st.file_grab_active = false;
        st.initialized_positions = true;
        st.initial_intro_load = false;
        st.intro_pointer_origin = None;
        st.sound_queue.clear();
    });
}

#[no_mangle]
pub extern "C" fn pg_resize(width: f64, height: f64, dpr: f64, now_ms: f64) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let w = width.clamp(280.0, 3840.0);
        let h = height.clamp(240.0, 2400.0);
        let max_dpr = if w * h > 1_600_000.0 { 1.5 } else { 2.0 };
        let dpr_c = dpr.clamp(1.0, max_dpr);
        let _ = st.advance_clock(now_ms);
        st.width = w;
        st.height = h;
        st.dpr = dpr_c;
        st.ctrl.stage_viewport = (w, h);
        st.fb.resize_if_needed(w.round() as u32, h.round() as u32, dpr_c);

        let (cx, cy) = st.clamp_target(st.ctrl.x, st.ctrl.y);
        st.ctrl.x = cx;
        st.ctrl.y = cy;
        let (tx, ty) = st.clamp_target(st.ctrl.target_x, st.ctrl.target_y);
        st.ctrl.target_x = tx;
        st.ctrl.target_y = ty;
        let min_y = st.inset_top;
        let max_y = (h - st.inset_bottom).max(min_y);
        st.yarn.x = st.yarn.x.clamp(28.0, (w - 28.0).max(28.0));
        st.yarn.y = st.yarn.y.clamp(min_y, max_y);
    });
}

#[no_mangle]
pub extern "C" fn pg_set_appearance(
    species_idx: u32,
    primary_rgb: u32,
    eye_rgb: u32,
    size_scale: f64,
    show_bones: u32,
) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let species = species_from_idx(species_idx);
        let mut next = st.ctrl.settings.clone();
        next.species_id = species.id.to_string();
        next.custom_primary_color = rgb_to_hex(primary_rgb);
        next.custom_eye_color = rgb_to_hex(eye_rgb);
        next.size = size_scale.clamp(0.75, 2.0);
        next.show_bones = show_bones != 0;
        st.show_bones = show_bones != 0;
        st.ctrl.update_settings(next);
        st.ctrl.set_hover_shrink(false);
    });
}

#[no_mangle]
pub extern "C" fn pg_set_hover_shrink(_shrink: u32) {
    // Intentionally kept `false` to preserve 100% native desktop `PetController` scale & gait speed!
}

#[no_mangle]
pub extern "C" fn pg_hit_test_yarn(x: f64, y: f64) -> u32 {
    PG_STATE.with(|cell| u32::from(yarn_hit_generous(&cell.borrow().yarn, x, y).hit))
}

#[no_mangle]
pub extern "C" fn pg_hit_test_cat(x: f64, y: f64) -> u32 {
    PG_STATE.with(|cell| {
        let st = cell.borrow();
        let r = 30.0 * st.ctrl.get_effective_scale();
        let cy = st.ctrl.y - 24.0 * st.ctrl.get_effective_scale();
        u32::from((x - st.ctrl.x).hypot(y - cy) <= r)
    })
}

fn bat_yarn_away_from(yarn: &mut YarnBallPhysics, from_x: f64, from_y: f64, speed: f64, hop: f64) {
    let dx = yarn.x - from_x;
    let dy = yarn.y - from_y;
    let d = dx.hypot(dy);
    let (nx, ny) = if d > 1.5 {
        (dx / d, dy / d)
    } else {
        (-0.82, -0.57)
    };
    yarn.bat(nx, ny, speed, hop);
}

#[no_mangle]
pub extern "C" fn pg_pointer_down(button: i32, x: f64, y: f64, now_ms: f64) -> u32 {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let t = st.advance_clock(now_ms);
        st.cancel_loading_if_active(t);
        st.last_user_pointer_ms = t;
        st.auto_chase_kicks = 0;

        let hit = yarn_hit_generous(&st.yarn, x, y);

        if hit.hit {
            if matches!(st.ctrl.current_clip, ClipId::Sleep | ClipId::LieDown) {
                st.ctrl.current_clip = ClipId::Idle;
            }
            if button == 0 {
                st.yarn.dragging = true;
                st.yarn.drag_mode = hit.mode;
                st.yarn.drag_tail_index = hit.tail_index;
                st.yarn.vx = 0.0;
                st.yarn.vy = 0.0;
                st.yarn_down_pt = Some((x, y));
                st.yarn_drag_moved = false;
                st.yarn_vel_samples.clear();
                let (yx, yy) = (st.yarn.x, st.yarn.y);
                st.yarn_vel_samples.push_back((yx, yy, t));
                st.ctrl.start_grab(
                    (yx, yy),
                    GrabOptions {
                        height: 11.0,
                        dy: 15.0,
                        source: GrabSource::ManualYarn,
                    },
                );
                return 1;
            } else {
                let (yx, yy) = (st.yarn.x, st.yarn.y);
                let (cx, cy) = (st.ctrl.x, st.ctrl.y);
                st.ctrl.set_cursor_target(yx, yy, t);
                st.ctrl.on_mouse_down(button, yx, yy, t);
                let power = if button == 1 { 560.0 } else { 440.0 };
                let hop = if button == 1 { 235.0 } else { 165.0 };
                bat_yarn_away_from(&mut st.yarn, cx, cy, power, hop);
                st.sound_queue.push_back(4);
                return 1;
            }
        }

        let (tx, ty) = st.clamp_target(x, y);
        let dist_to_yarn = (tx - st.yarn.x).hypot(ty - (st.yarn.y - st.yarn.z));
        if button == 0 {
            let r = 28.0 * st.ctrl.get_effective_scale();
            let cy = st.ctrl.y - 24.0 * st.ctrl.get_effective_scale();
            if dist_to_yarn > 76.0 && (tx - st.ctrl.x).hypot(ty - cy) <= r {
                st.arm_cat_body_drag = true;
                st.pointer_down_pt = Some((tx, ty));
                return 2;
            }
            st.arm_cat_body_drag = false;
            st.pointer_down_pt = Some((tx, ty));
        }

        st.ctrl.set_cursor_target(tx, ty, t);
        st.ctrl.on_mouse_down(button, tx, ty, t);

        if dist_to_yarn <= 64.0 {
            let (cx, cy) = (st.ctrl.x, st.ctrl.y);
            let power = if button == 1 { 480.0 } else { 370.0 };
            let hop = if button == 1 { 195.0 } else { 140.0 };
            bat_yarn_away_from(&mut st.yarn, cx, cy, power, hop);
            st.sound_queue.push_back(4);
        }
        0
    })
}

#[no_mangle]
pub extern "C" fn pg_pointer_move(x: f64, y: f64, now_ms: f64) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let t = st.advance_clock(now_ms);
        st.last_user_pointer_ms = t;
        st.auto_chase_kicks = 0;
        let w = st.width;
        let h = st.height;
        let min_y = st.inset_top;
        let max_y = (h - st.inset_bottom).max(min_y);

        if st.yarn.dragging {
            if let Some((sx, sy)) = st.yarn_down_pt {
                if (x - sx).hypot(y - sy) >= 5.0 {
                    st.yarn_drag_moved = true;
                }
            }
            st.yarn.drag_to(x, y, 28.0, (w - 28.0).max(28.0), min_y, max_y);
            let (yx, yy) = (st.yarn.x, st.yarn.y);
            st.yarn_vel_samples.push_back((yx, yy, t));
            while st.yarn_vel_samples.len() > 2 {
                if let Some(&(_, _, t0)) = st.yarn_vel_samples.front() {
                    if t - t0 > 95.0 {
                        st.yarn_vel_samples.pop_front();
                    } else {
                        break;
                    }
                }
            }
            st.ctrl.update_grab_target((yx, yy));
            st.ctrl.set_cursor_target(yx, yy, t);
            return;
        }

        let (tx, ty) = st.clamp_target(x, y);

        if st.file_grab_active {
            st.ctrl.update_grab_target((tx, ty));
            st.ctrl.set_cursor_target(tx, ty, t);
            return;
        }

        if st.arm_cat_body_drag && !st.dragging_cat_body {
            if let Some((dx0, dy0)) = st.pointer_down_pt {
                if (tx - dx0).hypot(ty - dy0) >= 10.0 {
                    st.dragging_cat_body = true;
                    if matches!(st.ctrl.current_clip, ClipId::Sleep | ClipId::LieDown) {
                        st.ctrl.current_clip = ClipId::Idle;
                    }
                    st.ctrl.start_grab(
                        (tx, ty),
                        GrabOptions {
                            height: 8.0,
                            dy: 6.0,
                            source: GrabSource::DesktopPointer,
                        },
                    );
                }
            }
        }

        if st.dragging_cat_body {
            let (bx, by) = st.clamp_target(tx, ty + 22.0);
            st.ctrl.x = bx;
            st.ctrl.y = by;
            st.ctrl.update_grab_target((tx, ty));
            st.ctrl.set_cursor_target(tx, ty, t);
            return;
        }

        if st.initial_intro_load {
            if !st.ctrl.is_loading_active(t) {
                st.initial_intro_load = false;
                st.intro_pointer_origin = None;
            } else {
                match st.intro_pointer_origin {
                    None => {
                        st.intro_pointer_origin = Some((tx, ty));
                        return;
                    }
                    Some((ox, oy)) if (tx - ox).hypot(ty - oy) < 14.0 => {
                        return;
                    }
                    _ => {
                        st.cancel_loading_if_active(t);
                    }
                }
            }
        }

        st.ctrl.set_cursor_target(tx, ty, t);

        if !st.arm_cat_body_drag {
            if let Some((dx0, dy0)) = st.pointer_down_pt {
                if !st.ctrl.is_grabbing() && (tx - dx0).hypot(ty - dy0) >= 12.0 {
                    if matches!(st.ctrl.current_clip, ClipId::Sleep | ClipId::LieDown) {
                        st.ctrl.current_clip = ClipId::Idle;
                    }
                    st.ctrl.start_grab(
                        (tx, ty),
                        GrabOptions {
                            height: 2.0,
                            dy: 0.0,
                            source: GrabSource::DesktopPointer,
                        },
                    );
                }
                if st.ctrl.is_grabbing() {
                    st.ctrl.update_grab_target((tx, ty));
                }
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn pg_pointer_up(now_ms: f64) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let t = st.advance_clock(now_ms);

        if st.yarn.dragging {
            st.yarn.dragging = false;
            st.ctrl.end_grab(Some(GrabSource::ManualYarn));

            if !st.yarn_drag_moved {
                let (yx, yy) = (st.yarn.x, st.yarn.y);
                let (cx, cy) = (st.ctrl.x, st.ctrl.y);
                st.ctrl.set_cursor_target(yx, yy, t);
                st.ctrl.on_mouse_down(0, yx, yy, t);
                bat_yarn_away_from(&mut st.yarn, cx, cy, 460.0, 185.0);
                st.sound_queue.push_back(4);
            } else if st.yarn_vel_samples.len() >= 2 {
                let first = *st.yarn_vel_samples.front().unwrap();
                let last = *st.yarn_vel_samples.back().unwrap();
                if t - last.2 > 95.0 {
                    st.yarn.vx = 0.0;
                    st.yarn.vy = 0.0;
                    st.yarn.vz = 0.0;
                } else {
                    let dt_s = ((last.2 - first.2) / 1000.0).max(0.008);
                    let fvx = ((last.0 - first.0) / dt_s).clamp(-1250.0, 1250.0);
                    let fvy = ((last.1 - first.1) / dt_s).clamp(-1250.0, 1250.0);
                    let speed = fvx.hypot(fvy);
                    if speed > 75.0 {
                        st.yarn.vx = fvx;
                        st.yarn.vy = fvy;
                        if st.yarn.z < 2.0 && speed > 180.0 {
                            st.yarn.vz = (speed * 0.19).clamp(60.0, 210.0);
                        }
                    } else {
                        st.yarn.vx = 0.0;
                        st.yarn.vy = 0.0;
                    }
                }
            } else {
                st.yarn.vx = 0.0;
                st.yarn.vy = 0.0;
            }
            st.yarn_down_pt = None;
            st.yarn_drag_moved = false;
            st.yarn_vel_samples.clear();
        }

        if st.dragging_cat_body {
            st.dragging_cat_body = false;
            st.arm_cat_body_drag = false;
            st.ctrl.end_grab(Some(GrabSource::DesktopPointer));
            st.ctrl.trigger_direct_drag_spin(t);
        } else if st.arm_cat_body_drag {
            st.arm_cat_body_drag = false;
            if let Some((px, py)) = st.pointer_down_pt {
                st.ctrl.set_cursor_target(px, py, t);
                st.ctrl.on_mouse_down(0, px, py, t);
            }
        } else if st.ctrl.is_grabbing() && !st.file_grab_active {
            st.ctrl.end_grab(Some(GrabSource::DesktopPointer));
        }

        st.pointer_down_pt = None;
    });
}

#[no_mangle]
pub extern "C" fn pg_file_drag_start(x: f64, y: f64, now_ms: f64) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let t = st.advance_clock(now_ms);
        st.cancel_loading_if_active(t);
        let (tx, ty) = st.clamp_target(x, y);
        st.file_grab_active = true;
        if matches!(st.ctrl.current_clip, ClipId::Sleep | ClipId::LieDown) {
            st.ctrl.current_clip = ClipId::Idle;
        }
        st.ctrl.set_cursor_target(tx, ty, t);
        st.ctrl.start_grab(
            (tx, ty),
            GrabOptions {
                height: 6.0,
                dy: 8.0,
                source: GrabSource::DesktopFile,
            },
        );
    });
}

#[no_mangle]
pub extern "C" fn pg_file_drag_move(x: f64, y: f64, now_ms: f64) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        if !st.file_grab_active {
            return;
        }
        let t = st.advance_clock(now_ms);
        let (tx, ty) = st.clamp_target(x, y);
        st.ctrl.set_cursor_target(tx, ty, t);
        st.ctrl.update_grab_target((tx, ty));
    });
}

#[no_mangle]
pub extern "C" fn pg_file_drag_end() {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        if st.file_grab_active {
            st.file_grab_active = false;
            st.ctrl.end_grab(Some(GrabSource::DesktopFile));
        }
    });
}

#[no_mangle]
pub extern "C" fn pg_scroll(delta_y: f64, now_ms: f64) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let t = st.advance_clock(now_ms);
        st.cancel_loading_if_active(t);
        if matches!(st.ctrl.current_clip, ClipId::Sleep | ClipId::LieDown) {
            st.ctrl.current_clip = ClipId::Idle;
        }
        st.ctrl.on_scroll(delta_y, t);
    });
}

#[no_mangle]
pub extern "C" fn pg_trigger_dock_action(
    action_idx: u32,
    anchor_x: f64,
    anchor_y: f64,
    now_ms: f64,
) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let t = st.advance_clock(now_ms);
        let action = action_from_idx(action_idx);
        if action == ActionTriggerId::Load {
            st.initial_intro_load = false;
            st.intro_pointer_origin = None;
        } else {
            st.cancel_loading_if_active(t);
        }

        let safe_anchor = st.clamp_target(anchor_x, anchor_y);

        let PlaygroundState {
            ctrl,
            yarn,
            width,
            height,
            ..
        } = &mut *st;

        if action != ActionTriggerId::Rest
            && matches!(ctrl.current_clip, ClipId::Sleep | ClipId::LieDown)
        {
            ctrl.current_clip = ClipId::Idle;
        }

        if anchor_x.is_finite() && anchor_y.is_finite() && anchor_x > 0.0 && anchor_y > 0.0 {
            match action {
                ActionTriggerId::Volume => {
                    ctrl.x = safe_anchor.0;
                    ctrl.y = safe_anchor.1;
                    ctrl.target_x = ctrl.x;
                    ctrl.target_y = ctrl.y + 12.0;
                }
                ActionTriggerId::LeftClick
                | ActionTriggerId::RightClick
                | ActionTriggerId::MiddleClick => {
                    ctrl.target_x = safe_anchor.0;
                    ctrl.target_y = safe_anchor.1;
                    let dx = ctrl.target_x - ctrl.x;
                    let dy = ctrl.target_y - ctrl.y;
                    if dx.hypot(dy) > 1.0 {
                        ctrl.facing_angle = dy.atan2(dx);
                    }
                }
                _ => {}
            }
        }

        ctrl.trigger_action(action, Some((*width, *height)), Some(yarn), t);
    });
}

#[no_mangle]
pub extern "C" fn pg_step_and_render(
    dt_sec: f64,
    now_ms: f64,
    draw_yarn: u32,
) -> *const u8 {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let dt_c = dt_sec.clamp(0.001, 0.05);
        let t = st.advance_step_clock(now_ms, dt_c);
        let min_x = st.inset_left.max(24.0);
        let max_x = (st.width - st.inset_right.max(24.0)).max(min_x);
        let min_y = st.inset_top.max(40.0);
        let max_y = (st.height - st.inset_bottom.max(24.0)).max(min_y);

        let PlaygroundState {
            ctrl,
            yarn,
            renderer,
            fb,
            rgba_out,
            dpr,
            show_bones,
            last_yarn_dribble_ms,
            last_user_pointer_ms,
            auto_chase_kicks,
            sound_queue,
            ..
        } = &mut *st;

        if draw_yarn != 0 {
            yarn.step(dt_c, min_x, max_x, min_y, max_y);

            let yarn_speed = yarn.vx.hypot(yarn.vy);
            let user_idle = t - *last_user_pointer_ms > 130.0;
            if !yarn.dragging
                && !ctrl.is_grabbing()
                && yarn_speed > 85.0
                && user_idle
                && ctrl.get_active_clip() != ClipId::SpinAndFall
            {
                if matches!(ctrl.current_clip, ClipId::Sleep | ClipId::LieDown) {
                    ctrl.current_clip = ClipId::Idle;
                }
                ctrl.set_cursor_target(yarn.x, yarn.y, t);
            }
        }

        // Pure, un-tampered desktop `PetController::step()` — NO post-step `ctrl.x/y.clamp`!
        let pose = ctrl.step(
            dt_c,
            t,
            if draw_yarn != 0 { Some(yarn) } else { None },
        );

        if draw_yarn != 0 && !yarn.dragging && !ctrl.is_grabbing() && t - *last_yarn_dribble_ms > 170.0 {
            let eff = ctrl.get_effective_scale();
            let paw_x = ctrl.x + ctrl.facing_angle.cos() * 16.0 * eff;
            let paw_y = ctrl.y + ctrl.facing_angle.sin() * 9.0 * eff;
            let dist = (yarn.x - paw_x).hypot(yarn.y - paw_y);
            let cat_speed = ctrl.vx.hypot(ctrl.vy);
            let active_clip = ctrl.get_active_clip();
            let user_active = t - *last_user_pointer_ms <= 150.0;
            let can_kick = user_active || *auto_chase_kicks < 1;

            if can_kick
                && dist <= yarn.radius + 18.0 * eff
                && (cat_speed > 55.0
                    || matches!(
                        active_clip,
                        ClipId::Roll | ClipId::LeftPaw | ClipId::RightPaw | ClipId::BothPaws
                    ))
            {
                let mut dx = yarn.x - ctrl.x;
                let mut dy = yarn.y - ctrl.y;
                if cat_speed > 40.0 {
                    dx = dx * 0.55 + (ctrl.vx / cat_speed) * 24.0;
                    dy = dy * 0.55 + (ctrl.vy / cat_speed) * 24.0;
                }
                let d = dx.hypot(dy);
                let (nx, ny) = if d > 1.0 {
                    (dx / d, dy / d)
                } else {
                    (ctrl.facing_angle.cos(), ctrl.facing_angle.sin())
                };
                let kick_speed = (cat_speed * 1.22).clamp(220.0, 820.0);
                let hop = if cat_speed > 260.0 { 130.0 } else { 65.0 };
                yarn.bat(nx, ny, kick_speed, hop);
                *last_yarn_dribble_ms = t;
                if !user_active {
                    *auto_chase_kicks = auto_chase_kicks.saturating_add(1);
                }
                sound_queue.push_back(4);
            }
        }

        for ev in ctrl.drain_sound_events() {
            sound_queue.push_back(sound_event_code(ev));
        }

        fb.clear_transparent();

        let eff_scale = ctrl.get_effective_scale();
        let render_scale = RENDER_SCALE * eff_scale;

        render_click_ripples(fb, &ctrl.click_ripples, t, eff_scale, 0.0, 0.0);
        if let Some(dot) = ctrl.get_target_ripple() {
            render_target_ripple(fb, dot, 0.0, 0.0);
        }

        let yarn_behind = draw_yarn != 0 && yarn.y < ctrl.y;
        if yarn_behind {
            renderer.render_yarn_ball_reused(fb.pixmap_mut(), *dpr as f32, yarn, 0.0, 0.0, 1.0);
        }

        let mut opts = RenderPetOptions::new(
            &pose,
            ctrl.facing_angle,
            ctrl.settings.species(),
            ctrl.x,
            ctrl.y,
            render_scale,
        );
        opts.custom_primary_color = ctrl.settings.custom_primary_color.as_deref();
        opts.custom_eye_color = ctrl.settings.custom_eye_color.as_deref();
        opts.show_bones = false;
        opts.show_ground_shadow = true;
        opts.render_world_hit_ticks = true;
        renderer.render(fb, &opts);
        if *show_bones {
            draw_delicate_web_bones(
                fb.pixmap_mut(),
                &pose,
                ctrl.facing_angle,
                ctrl.x,
                ctrl.y,
                render_scale,
                *dpr,
            );
        }

        if draw_yarn != 0 && !yarn_behind {
            renderer.render_yarn_ball_reused(fb.pixmap_mut(), *dpr as f32, yarn, 0.0, 0.0, 1.0);
        }

        unpremultiply_rgba_into(fb.rgba_bytes(), rgba_out);
        rgba_out.as_ptr()
    })
}

#[no_mangle]
pub extern "C" fn pg_pixel_width() -> u32 {
    PG_STATE.with(|c| c.borrow().fb.physical_width())
}

#[no_mangle]
pub extern "C" fn pg_pixel_height() -> u32 {
    PG_STATE.with(|c| c.borrow().fb.physical_height())
}

#[no_mangle]
pub extern "C" fn pg_live_action_id(now_ms: f64) -> u32 {
    PG_STATE.with(|c| {
        let st = c.borrow();
        let t = if now_ms.is_finite() && now_ms > st.clock_ms {
            now_ms
        } else {
            st.clock_ms
        };
        action_to_idx(st.ctrl.get_live_action_id(t))
    })
}

#[no_mangle]
pub extern "C" fn pg_pop_sound_event() -> i32 {
    PG_STATE.with(|c| {
        c.borrow_mut()
            .sound_queue
            .pop_front()
            .map(|v| v as i32)
            .unwrap_or(-1)
    })
}

// ---------------------------------------------------------------------------
// 3. Real Offline Rust DSP Audio Synthesizer (`paw-audio/src/dsp.rs`)
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn synth_render_event(
    event_code: u32,
    species_idx: u32,
    sample_rate: u32,
) -> *const f32 {
    AUDIO_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.seed = st.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let sr = sample_rate.clamp(16_000, 96_000);
        let species = species_from_idx(species_idx);

        let mut engine = dsp::SynthEngine::new(sr, st.seed);
        engine.set_config(true, 1.0);

        let ev = match event_code {
            0 => SoundEvent::PawTap { side: PawSide::Left },
            1 => SoundEvent::PawTap { side: PawSide::Right },
            2 => SoundEvent::PawTap { side: PawSide::Both },
            3 => SoundEvent::Roll,
            4 => SoundEvent::YarnRub,
            5 => SoundEvent::YarnDrop,
            6 => SoundEvent::Vocal {
                pitch_factor: species.vocal_pitch_factor,
                quiet: false,
            },
            7 => SoundEvent::Vocal {
                pitch_factor: species.vocal_pitch_factor,
                quiet: true,
            },
            8 => SoundEvent::Purr { duration_sec: 1.25 },
            9 => SoundEvent::Dizzy,
            _ => SoundKind::Meow.event_for(species),
        };

        engine.trigger(ev);

        st.pcm.clear();
        let max_samples = (sr as usize) * 2;
        let chunk = 512usize;
        let mut tmp = [0.0f32; 512];
        while st.pcm.len() < max_samples {
            engine.render_interleaved_f32(&mut tmp[..chunk], 1);
            st.pcm.extend_from_slice(&tmp[..chunk]);
            if engine.active_voice_count() == 0 {
                break;
            }
        }
        st.pcm.as_ptr()
    })
}

#[no_mangle]
pub extern "C" fn synth_pcm_len() -> usize {
    AUDIO_STATE.with(|c| c.borrow().pcm.len())
}
