//! WebAssembly bridge exposing TailKitty's real Rust engine (`paw-core`),
//! real 96x96 9-part SDF + `tiny-skia` renderer (`paw-render`),
//! and real offline DSP synthesizer (`paw-audio/src/dsp.rs`) to the Next.js showcase site.
//!
//! Plain `extern "C"` ABI (zero external wasm-bindgen runtime required).

#![allow(dead_code)]

#[path = "../../../pawcursor-rs/crates/paw-audio/src/dsp.rs"]
mod dsp;

use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
use paw_core::controller::{GrabOptions, GrabSource, PetController, SoundEvent, SoundKind};
use paw_core::rig3d::{project_rig_pose, PawSide, ProjectedPoint, RigPose3D};
use paw_core::species::{SpeciesProfile, ORANGE_CAT_ID, RENDER_SCALE, SPECIES};
use paw_core::types::{ActionTriggerId, ClipId, Direction8, PetSettings};
use paw_core::yarn::YarnBallPhysics;
use paw_render::sticker::{
    estimate_pet_world_bounds, render_click_ripples, render_target_ripple, RenderPetOptions,
    StickerRenderer,
};
use paw_render::CpuFrameBuffer;
use std::cell::RefCell;
use std::collections::VecDeque;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};

const USE_DEFAULT_COLOR: u32 = 0xFFFF_FFFF;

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

fn dir_from_idx(idx: u32) -> Direction8 {
    Direction8::ALL
        .get(idx as usize)
        .copied()
        .unwrap_or(Direction8::DownRight)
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

/// Converts `tiny-skia` premultiplied RGBA8 into straight (unpremultiplied) RGBA8
/// expected by browser `ImageData` / `CanvasRenderingContext2D.putImageData`.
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
            let a_u32 = a as u32;
            let half = a_u32 >> 1;
            d[0] = (((s[0] as u32) * 255 + half) / a_u32).min(255) as u8;
            d[1] = (((s[1] as u32) * 255 + half) / a_u32).min(255) as u8;
            d[2] = (((s[2] as u32) * 255 + half) / a_u32).min(255) as u8;
            d[3] = a;
        }
    }
}

struct ClipRendererState {
    renderer: StickerRenderer,
    fb: CpuFrameBuffer,
    rgba_out: Vec<u8>,
}

impl ClipRendererState {
    fn new() -> Self {
        Self {
            renderer: StickerRenderer::new(),
            fb: CpuFrameBuffer::new(160, 140, 2.0),
            rgba_out: Vec::new(),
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

    /// Monotonic simulation clock preventing `rAF(ts)` vs `performance.now()` sub-frame skew
    /// from ever triggering `PetController::handle_clock_regression`.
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

    /// Cleanly exits `Loading` (`loading_end_ms`) whenever an explicit stage interaction preempts it,
    /// so `get_live_action_id` immediately reflects the new interaction.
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
// Delicate Screen-Proportional 3D Skeleton Overlay (matches play.catcursor.space/#sheet)
// ---------------------------------------------------------------------------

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

    // Screen-proportional delicate stroke & joint sizes:
    // - On #sheet main stage (scale ~ 5.2): line ~ 1.75px, joint radius ~ 2.25px
    // - On 16-frame strip cells (scale ~ 1.15): line ~ 0.95px, joint radius ~ 1.18px
    let line_w = ((scale as f32) * 0.33).clamp(0.92, 1.82);
    let joint_r = ((scale as f32) * 0.42).clamp(1.12, 2.28);
    let ring_w = ((scale as f32) * 0.22).clamp(0.70, 1.18);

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

    // Tail chain (soft lavender #B07CFF)
    let c_tail = (176, 124, 255);
    for i in 0..rig.tail.len().saturating_sub(1) {
        draw_seg(pix, rig.tail[i], rig.tail[i + 1], c_tail);
    }
    for i in (1..rig.tail.len()).step_by(2) {
        draw_joint(pix, rig.tail[i], c_tail, 0.86);
    }

    // Limbs (left sky #33B5E5, right coral #FF5D73)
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

    // Spine & head (warm amber #EAB73C)
    let c_spine = (234, 183, 60);
    draw_seg(pix, rig.hip, rig.spine, c_spine);
    draw_seg(pix, rig.spine, rig.chest, c_spine);
    draw_seg(pix, rig.chest, rig.neck, c_spine);
    draw_seg(pix, rig.neck, rig.head, c_spine);
    draw_joint(pix, rig.hip, c_spine, 0.96);
    draw_joint(pix, rig.spine, c_spine, 0.96);
    draw_joint(pix, rig.chest, c_spine, 0.96);
    draw_joint(pix, rig.head, c_spine, 1.06);

    // Ears (mint #5FD38D) — inset ear tips slightly (0.80) so joints stay neatly inside ear silhouette!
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

// ---------------------------------------------------------------------------
// 1. Direct Clip & Multi-Frame Strip Renderer (Landing, Dock, #sheet)
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn clip_render(
    species_idx: u32,
    primary_rgb: u32,
    eye_rgb: u32,
    clip_idx: u32,
    dir_idx: u32,
    phase: f64,
    show_bones: u32,
    head_only: u32,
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
        let dir = dir_from_idx(dir_idx);
        let pose = evaluate_clip_pose(clip, phase, species, &ClipEvalDynamics::default());
        let primary_hex = rgb_to_hex(primary_rgb);
        let eye_hex = rgb_to_hex(eye_rgb);
        let is_head_only = head_only != 0;
        let bones = show_bones != 0 && !is_head_only;

        let (cx, gy, scale) = if is_head_only {
            // `populate_character_sdf(..., head_only = true)` centers the 96x96 grid around
            // `(0.0, -4.0)` with head+ears+white outline spanning roughly `x: [-16, 16], y: [-20.5, 11.5]`.
            let pad = 4.2;
            let avail_w = ((lw as f64) - pad * 2.0).max(12.0);
            let avail_h = ((lh as f64) - pad * 2.0).max(12.0);
            let fit_scale = (avail_w / 32.0).min(avail_h / 32.0);
            let sc = (RENDER_SCALE * scale_mult.clamp(0.2, 3.0)).min(fit_scale);
            ((lw as f64) * 0.5, (lh as f64) * 0.5 + 4.5 * sc, sc)
        } else {
            // Sample full clip cycle so scale & ground line stay 100% constant across frames
            // while mathematically guaranteeing zero clipping of ears, raised tail, Zzz, or MEOW bubble.
            let mut min_lx = f64::INFINITY;
            let mut max_lx = f64::NEG_INFINITY;
            let mut min_ly = f64::INFINITY;
            let mut max_ly = f64::NEG_INFINITY;
            let dyn_default = ClipEvalDynamics::default();
            for step in 0..12 {
                let s = (step as f64) / 12.0;
                let p_sample = evaluate_clip_pose(clip, s, species, &dyn_default);
                let b = estimate_pet_world_bounds(
                    &p_sample,
                    dir.angle_rad(),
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

            let pad = 2.5;
            let avail_w = ((lw as f64) - pad * 2.0).max(16.0);
            let avail_h = ((lh as f64) - pad * 2.0).max(16.0);
            let span_w = (max_lx - min_lx).max(38.0);
            let span_h = (max_ly - min_ly).max(41.0);
            let fit_scale = (avail_w / span_w).min(avail_h / span_h);
            let sc = (RENDER_SCALE * scale_mult.clamp(0.2, 3.2)).min(fit_scale);

            let min_gy = (-min_ly) * sc + pad;
            let max_gy = ((lh as f64) - pad - max_ly * sc).max(min_gy);
            let gy = ((lh as f64) * 0.80).clamp(min_gy, max_gy);

            let min_cx = (-min_lx) * sc + pad;
            let max_cx = ((lw as f64) - pad - max_lx * sc).max(min_cx);
            let cx = ((lw as f64) * 0.5).clamp(min_cx, max_cx);
            (cx, gy, sc)
        };

        let mut opts = RenderPetOptions::new(&pose, dir.angle_rad(), species, cx, gy, scale);
        opts.custom_primary_color = primary_hex.as_deref();
        opts.custom_eye_color = eye_hex.as_deref();
        opts.head_only = is_head_only;
        opts.show_bones = false;
        opts.show_ground_shadow = !is_head_only;

        let ClipRendererState {
            renderer,
            fb,
            rgba_out,
        } = &mut *st;
        renderer.render(fb, &opts);
        if bones {
            draw_delicate_web_bones(
                fb.pixmap_mut(),
                &pose,
                dir.angle_rad(),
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

/// Renders an entire N-frame sprite strip (up to 16 frames, single row or 8x2 grid)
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
        let dir = dir_from_idx(dir_idx);
        let primary_hex = rgb_to_hex(primary_rgb);
        let eye_hex = rgb_to_hex(eye_rgb);
        let bones = show_bones != 0;
        let dyn_default = ClipEvalDynamics::default();

        // Compute cycle-wide cell envelope so no frame in the strip ever clips its cell
        let mut min_lx = f64::INFINITY;
        let mut max_lx = f64::NEG_INFINITY;
        let mut min_ly = f64::INFINITY;
        let mut max_ly = f64::NEG_INFINITY;
        for i in 0..count {
            let phase = (i as f64) / (count as f64);
            let p_sample = evaluate_clip_pose(clip, phase, species, &dyn_default);
            let b = estimate_pet_world_bounds(
                &p_sample,
                dir.angle_rad(),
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

        let pad = 2.0;
        let avail_w = ((cw as f64) - pad * 2.0).max(16.0);
        let avail_h = ((ch as f64) - pad * 2.0).max(16.0);
        let fit_scale = (avail_w / (max_lx - min_lx).max(38.0))
            .min(avail_h / (max_ly - min_ly).max(41.0));
        let scale = (RENDER_SCALE * scale_mult.clamp(0.25, 1.5)).min(fit_scale);

        let min_gy_off = (-min_ly) * scale + pad;
        let max_gy_off = ((ch as f64) - pad - max_ly * scale).max(min_gy_off);
        let gy_off = ((ch as f64) * 0.80).clamp(min_gy_off, max_gy_off);

        let min_cx_off = (-min_lx) * scale + pad;
        let max_cx_off = ((cw as f64) - pad - max_lx * scale).max(min_cx_off);
        let cx_off = ((cw as f64) * 0.5).clamp(min_cx_off, max_cx_off);

        let ClipRendererState {
            renderer,
            fb,
            rgba_out,
        } = &mut *st;

        for i in 0..count {
            let col = i % ncols;
            let row = i / ncols;
            let phase = (i as f64) / (count as f64);
            let pose = evaluate_clip_pose(clip, phase, species, &dyn_default);
            let cx = (col * cw) as f64 + cx_off;
            let gy = (row * ch) as f64 + gy_off;
            let mut opts = RenderPetOptions::new(&pose, dir.angle_rad(), species, cx, gy, scale);
            opts.custom_primary_color = primary_hex.as_deref();
            opts.custom_eye_color = eye_hex.as_deref();
            opts.show_bones = false;
            opts.show_ground_shadow = true;
            renderer.render(fb, &opts);
            if bones {
                draw_delicate_web_bones(
                    fb.pixmap_mut(),
                    &pose,
                    dir.angle_rad(),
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
// 2. Full-Viewport Playground Engine (`#cat` + `YarnBallPhysics` + `meow.txt`)
// ---------------------------------------------------------------------------

/// Freshly initializes `/playground` stage positions and starts the welcome `Load` (`专注等待`)
/// state with its forehead loading spinner active, matching `play.catcursor.space`.
#[no_mangle]
pub extern "C" fn pg_init(width: f64, height: f64, dpr: f64, now_ms: f64) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let w = width.clamp(280.0, 3840.0);
        let h = height.clamp(240.0, 2400.0);
        let max_dpr = if w * h > 1_600_000.0 { 1.5 } else { 2.0 };
        let dpr_c = dpr.clamp(1.0, max_dpr);

        let preserved_settings = st.ctrl.settings.clone();
        let start_x = w * 0.50;
        let start_y = h * 0.53;
        let mut ctrl = PetController::new(start_x, start_y, 0x7A11_C471);
        ctrl.update_settings(preserved_settings);
        ctrl.stage_viewport = (w, h);
        ctrl.facing_angle = std::f64::consts::FRAC_PI_2;
        ctrl.direction = Direction8::Down;

        let base_ms = if now_ms.is_finite() {
            now_ms.max(200.0)
        } else {
            200.0
        };
        ctrl.toggle_loading(5200.0, base_ms - 120.0);
        let _ = ctrl.step(0.04, base_ms - 80.0, None);
        let _ = ctrl.step(0.04, base_ms - 40.0, None);
        let _ = ctrl.step(0.04, base_ms, None);

        st.width = w;
        st.height = h;
        st.dpr = dpr_c;
        st.clock_ms = base_ms;
        st.ctrl = ctrl;
        st.yarn.reset_position(
            (w * 0.72).clamp(220.0, (w - 140.0).max(220.0)),
            (h * 0.58).clamp(140.0, (h - 175.0).max(140.0)),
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

/// Initializes an ambient cursor-following companion cat for the Landing Page (`/`),
/// starting ready-to-chase without the 5-second Playground `Load` intro spinner.
#[no_mangle]
pub extern "C" fn pg_init_ambient(width: f64, height: f64, dpr: f64, now_ms: f64) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let w = width.clamp(280.0, 3840.0);
        let h = height.clamp(240.0, 2400.0);
        let max_dpr = if w * h > 1_600_000.0 { 1.35 } else { 1.75 };
        let dpr_c = dpr.clamp(1.0, max_dpr);

        let preserved_settings = st.ctrl.settings.clone();
        let start_x = (w * 0.56).clamp(120.0, (w - 120.0).max(120.0));
        let start_y = (h * 0.22).clamp(108.0, (h - 96.0).max(108.0));
        let mut ctrl = PetController::new(start_x, start_y, 0x7A11_C472);
        ctrl.update_settings(preserved_settings);
        ctrl.stage_viewport = (w, h);
        ctrl.facing_angle = std::f64::consts::FRAC_PI_4 * 3.0;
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
        // Support up to 4K viewports so 1440x900+ is NEVER clamped or stretched!
        let w = width.clamp(280.0, 3840.0);
        let h = height.clamp(240.0, 2400.0);
        // Cap physical pixel area gracefully on ultra-wide Retina to keep CPU frame < 2ms
        let max_dpr = if w * h > 1_600_000.0 { 1.5 } else { 2.0 };
        let dpr_c = dpr.clamp(1.0, max_dpr);
        let t = st.advance_clock(now_ms);
        st.width = w;
        st.height = h;
        st.dpr = dpr_c;
        st.ctrl.stage_viewport = (w, h);
        st.fb.resize_if_needed(w.round() as u32, h.round() as u32, dpr_c);

        if !st.initialized_positions {
            st.initialized_positions = true;
            st.ctrl.x = w * 0.50;
            st.ctrl.y = h * 0.53;
            st.ctrl.target_x = st.ctrl.x;
            st.ctrl.target_y = st.ctrl.y;
            st.ctrl.facing_angle = std::f64::consts::FRAC_PI_2;
            st.ctrl.direction = Direction8::Down;
            st.yarn.reset_position(
                (w * 0.72).clamp(220.0, (w - 140.0).max(220.0)),
                (h * 0.58).clamp(140.0, (h - 175.0).max(140.0)),
            );
            st.ctrl.toggle_loading(5000.0, t);
            st.initial_intro_load = true;
            st.intro_pointer_origin = None;
        } else {
            st.ctrl.x = st.ctrl.x.clamp(56.0, (w - 56.0).max(56.0));
            st.ctrl.y = st.ctrl.y.clamp(84.0, (h - 48.0).max(84.0));
            st.yarn.x = st.yarn.x.clamp(28.0, (w - 28.0).max(28.0));
            st.yarn.y = st.yarn.y.clamp(84.0, (h - 156.0).max(84.0));
        }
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
        next.size = size_scale.clamp(0.65, 2.2);
        next.show_bones = show_bones != 0;
        st.show_bones = show_bones != 0;
        st.ctrl.update_settings(next);
    });
}

#[no_mangle]
pub extern "C" fn pg_set_hover_shrink(shrink: u32) {
    PG_STATE.with(|cell| {
        cell.borrow_mut().ctrl.set_hover_shrink(shrink != 0);
    });
}

/// Tests whether `(x, y)` hits the yarn ball or yarn tail without mutating state.
#[no_mangle]
pub extern "C" fn pg_hit_test_yarn(x: f64, y: f64) -> u32 {
    PG_STATE.with(|cell| u32::from(yarn_hit_generous(&cell.borrow().yarn, x, y).hit))
}

/// Tests whether `(x, y)` hits the cat body directly.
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

/// Returns:
/// - `1` if interacted with the 3D yarn ball/tail (drag or click-bat)
/// - `2` if armed direct cat body drag
/// - `0` if normal empty-stage click (and arms 12px `DesktopPointer` drag)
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
                // Right-click or Middle-click on yarn ball -> immediate paw swat + bat flying!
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

        let dist_to_yarn = (x - st.yarn.x).hypot(y - (st.yarn.y - st.yarn.z));
        if button == 0 {
            // Only arm direct cat-body pickup when clearly away from the yarn ball, and only on >=10px drag!
            let r = 28.0 * st.ctrl.get_effective_scale();
            let cy = st.ctrl.y - 24.0 * st.ctrl.get_effective_scale();
            if dist_to_yarn > 76.0 && (x - st.ctrl.x).hypot(y - cy) <= r {
                st.arm_cat_body_drag = true;
                st.pointer_down_pt = Some((x, y));
                return 2;
            }
            st.arm_cat_body_drag = false;
            st.pointer_down_pt = Some((x, y));
        }

        st.ctrl.set_cursor_target(x, y, t);
        st.ctrl.on_mouse_down(button, x, y, t);

        // If user swatted right next to the yarn ball (<= 64px), bat the yarn ball away!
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

        if st.yarn.dragging {
            if let Some((sx, sy)) = st.yarn_down_pt {
                if (x - sx).hypot(y - sy) >= 5.0 {
                    st.yarn_drag_moved = true;
                }
            }
            st.yarn.drag_to(
                x,
                y,
                28.0,
                (w - 28.0).max(28.0),
                82.0,
                (h - 154.0).max(82.0),
            );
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

        if st.file_grab_active {
            st.ctrl.update_grab_target((x, y));
            st.ctrl.set_cursor_target(x, y, t);
            return;
        }

        if st.arm_cat_body_drag && !st.dragging_cat_body {
            if let Some((dx0, dy0)) = st.pointer_down_pt {
                if (x - dx0).hypot(y - dy0) >= 10.0 {
                    st.dragging_cat_body = true;
                    if matches!(st.ctrl.current_clip, ClipId::Sleep | ClipId::LieDown) {
                        st.ctrl.current_clip = ClipId::Idle;
                    }
                    st.ctrl.start_grab(
                        (x, y),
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
            st.ctrl.x = x.clamp(48.0, (w - 48.0).max(48.0));
            st.ctrl.y = (y + 22.0).clamp(84.0, (h - 48.0).max(84.0));
            st.ctrl.update_grab_target((x, y));
            st.ctrl.set_cursor_target(x, y, t);
            return;
        }

        // Absorb synthetic stationary pointermove on initial load so welcome `Load` stays intact
        // until real pointer motion (>= 14px) wakes the cat into cursor-chase mode!
        if st.initial_intro_load {
            if !st.ctrl.is_loading_active(t) {
                st.initial_intro_load = false;
                st.intro_pointer_origin = None;
            } else {
                match st.intro_pointer_origin {
                    None => {
                        st.intro_pointer_origin = Some((x, y));
                        return;
                    }
                    Some((ox, oy)) if (x - ox).hypot(y - oy) < 14.0 => {
                        return;
                    }
                    _ => {
                        st.cancel_loading_if_active(t);
                    }
                }
            }
        }

        st.ctrl.set_cursor_target(x, y, t);

        // 12px empty-stage left-button drag -> lunge & hold pointer (`DesktopPointer`)
        if !st.arm_cat_body_drag {
            if let Some((dx0, dy0)) = st.pointer_down_pt {
                if !st.ctrl.is_grabbing() && (x - dx0).hypot(y - dy0) >= 12.0 {
                    if matches!(st.ctrl.current_clip, ClipId::Sleep | ClipId::LieDown) {
                        st.ctrl.current_clip = ClipId::Idle;
                    }
                    st.ctrl.start_grab(
                        (x, y),
                        GrabOptions {
                            height: 2.0,
                            dy: 0.0,
                            source: GrabSource::DesktopPointer,
                        },
                    );
                }
                if st.ctrl.is_grabbing() {
                    st.ctrl.update_grab_target((x, y));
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
                // Quick tap/click directly on yarn ball -> cat swats it flying & bouncing!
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
                    // User held pointer stationary (>95ms) before releasing -> set ball down gently in place!
                    st.yarn.vx = 0.0;
                    st.yarn.vy = 0.0;
                    st.yarn.vz = 0.0;
                } else {
                    // Released while moving -> smooth sliding-window fling momentum!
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
            // Simple click on cat without dragging -> normal left-click swat instead of dizzy spin!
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

/// Starts `GrabSource::DesktopFile` when the user drags `meow.txt` across the desktop!
#[no_mangle]
pub extern "C" fn pg_file_drag_start(x: f64, y: f64, now_ms: f64) {
    PG_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let t = st.advance_clock(now_ms);
        st.cancel_loading_if_active(t);
        st.file_grab_active = true;
        if matches!(st.ctrl.current_clip, ClipId::Sleep | ClipId::LieDown) {
            st.ctrl.current_clip = ClipId::Idle;
        }
        st.ctrl.set_cursor_target(x, y, t);
        st.ctrl.start_grab(
            (x, y),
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
        st.ctrl.set_cursor_target(x, y, t);
        st.ctrl.update_grab_target((x, y));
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

/// Triggers any of the 11 dock actions (`ActionTriggerId`), optionally walking/jumping
/// toward the clicked dock button `(anchor_x, anchor_y)` (just like `play.catcursor.space`!).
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

        let PlaygroundState {
            ctrl,
            yarn,
            width,
            height,
            ..
        } = &mut *st;

        // Wake sleeping cat before non-Rest dock demos so `advance_cat_follow` runs immediately!
        if action != ActionTriggerId::Rest
            && matches!(ctrl.current_clip, ClipId::Sleep | ClipId::LieDown)
        {
            ctrl.current_clip = ClipId::Idle;
        }

        // For dock buttons like Volume / Click / Shake / Rest / Load, orient or hop near the dock button
        if anchor_x.is_finite() && anchor_y.is_finite() && anchor_x > 0.0 && anchor_y > 0.0 {
            match action {
                ActionTriggerId::Volume => {
                    // Hop onto the Volume dock button and MEOW! (exact play.catcursor.space touch)
                    ctrl.x = anchor_x.clamp(64.0, (*width - 64.0).max(64.0));
                    ctrl.y = (anchor_y + 18.0).clamp(96.0, (*height - 32.0).max(96.0));
                    ctrl.target_x = ctrl.x;
                    ctrl.target_y = ctrl.y + 24.0;
                }
                ActionTriggerId::LeftClick
                | ActionTriggerId::RightClick
                | ActionTriggerId::MiddleClick => {
                    ctrl.target_x = anchor_x;
                    ctrl.target_y = (anchor_y - 24.0).max(120.0);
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
        let PlaygroundState {
            ctrl,
            yarn,
            renderer,
            fb,
            rgba_out,
            width,
            height,
            dpr,
            show_bones,
            last_yarn_dribble_ms,
            last_user_pointer_ms,
            auto_chase_kicks,
            sound_queue,
            ..
        } = &mut *st;

        let min_x = 28.0;
        let max_x = (*width - 28.0).max(min_x);
        let min_y = 82.0;
        let max_y = (*height - 156.0).max(min_y);

        if draw_yarn != 0 {
            yarn.step(dt_c, min_x, max_x, min_y, max_y);

            // Playful chase when yarn ball is rolling fast across stage and user pointer is idle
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

        let pose = ctrl.step(
            dt_c,
            t,
            if draw_yarn != 0 { Some(yarn) } else { None },
        );
        ctrl.x = ctrl.x.clamp(48.0, (*width - 48.0).max(48.0));
        ctrl.y = ctrl.y.clamp(82.0, (*height - 28.0).max(82.0));

        // Physical cat-paws-to-yarn dribble / kick so running or rolling into the yarn ball bats it!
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

        // Pass `eff_scale` (~1.0 logical scale), NOT `render_scale` (2.32x), so click ripples stay crisp!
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
