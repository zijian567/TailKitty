//! Flagship Pure-Rust `tiny-skia` Sticker Renderer matching `src/engine/stickerRenderer.ts`
//! across all 7 species, 16 clips, 8 directions, 3D surface-locked tabby stripes, depth-edge
//! rim ribbons, orange kitten mittens & toe beans, 5-channel expressive eyes, speech bubbles,
//! analytical ground shadows, click ripples, and 3D spherical rotating yarn ball.
//!
//! Zero-allocation engine contract (RFC Clause F1):
//! - Reuses persistent `ContourPool`, `RimSpanPool`, `RibbonScratch`, `shadow_dots`, `fur_mask`,
//!   `sub_mask`, and `yarn_mask` with dirty-bbox partial clearing.
//! - Uses fixed stack buffers for stripe samples, stripe runs, and vocal speech labels.
//! - Enforces RFC Clause F3 coordinate conversion (`surface_origin`) and `render_world_hit_ticks`
//!   so remote `WorldHitForeground` impacts are never drawn at un-rebased desktop coordinates.

use crate::glyphs::{
    add_ellipse_rot, build_capsule_path, build_circle_path, build_ellipse_path,
    build_elliptical_arc_path, build_five_point_star_path, build_heart_path,
    build_spiral_eye_path, build_vector_label_path, measure_vector_label, parse_hex_color,
    parse_hex_color_checked,
};
use crate::sdf::{
    append_tapered_ribbon_to_builder, build_closed_bezier_pool_path, contour_area,
    populate_character_sdf, ContourPool, MultiPartSdfCompositor, OcclusionQueryRecord, Point2D,
    RibbonScratch, RimSpanPool, PART_BODY, PART_EAR_L, PART_EAR_R, PART_LEG_BL, PART_LEG_BR,
    PART_LEG_FL, PART_LEG_FR, PART_SKULL, PART_TAIL,
};
use crate::CpuFrameBuffer;
use paw_core::controller::{ClickRipple, TargetRipple};
use paw_core::rig3d::{
    eval_quad_bezier_3d, eval_quad_bezier_tangent_3d, EyeExpression, PawSide, ProjectedLimb,
    ProjectedPoint, ProjectedRig, RigPose3D, Vec3,
};
use paw_core::species::{EarStyle, PatternStyle, SpeciesProfile, TailStyle};
use paw_core::types::{js_round, SpeciesId, TAU};
use paw_core::yarn::YarnBallPhysics;
use paw_core::LogicalRect;
use std::f32::consts::PI as PI32;
use std::f64::consts::PI;
use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, Mask, Paint, Path,
    PathBuilder, Pixmap, Point, RadialGradient, SpreadMode, Stroke, Transform,
};

const STICKER_PAPER_HEX: &str = "#F6F6F3";
/// Exact `sin(22 deg)` used by `stickerRenderer.ts` ground shadows.
const SHADOW_SIN_22: f64 = 0.37460659;
/// Exact `0.3746` constant used by `controller.ts` `drawClickRipples` (P2-21).
const RIPPLE_SIN_22: f64 = 0.3746;

#[derive(Debug, Clone)]
pub struct RenderPetOptions<'a> {
    pub pose: &'a RigPose3D,
    pub facing_angle_rad: f64,
    pub species: &'a SpeciesProfile,
    /// Character horizontal anchor in destination surface logical coordinates.
    pub center_x: f64,
    /// Character ground anchor (`ctrl.y + 8 * render_scale - surface_origin.1`) in surface logical coordinates.
    pub ground_y: f64,
    pub scale: f64,
    /// Desktop logical origin `(x, y)` of the destination surface (used to rebase `world_hit`, RFC F3 / P1-06).
    pub surface_origin: (f64, f64),
    /// Whether to draw `pose.vfx.paw_impact.world_hit` inside this surface (`false` when owned by a remote `WorldHitForeground` slot!).
    pub render_world_hit_ticks: bool,
    pub custom_primary_color: Option<&'a str>,
    pub custom_secondary_color: Option<&'a str>,
    pub custom_eye_color: Option<&'a str>,
    pub show_ground_shadow: bool,
    pub show_bones: bool,
    pub head_only: bool,
    pub outline_width: f64,
}

impl<'a> RenderPetOptions<'a> {
    pub fn new(
        pose: &'a RigPose3D,
        facing_angle_rad: f64,
        species: &'a SpeciesProfile,
        center_x: f64,
        ground_y: f64,
        scale: f64,
    ) -> Self {
        Self {
            pose,
            facing_angle_rad,
            species,
            center_x,
            ground_y,
            scale,
            surface_origin: (0.0, 0.0),
            render_world_hit_ticks: true,
            custom_primary_color: None,
            custom_secondary_color: None,
            custom_eye_color: None,
            show_ground_shadow: true,
            show_bones: false,
            head_only: false,
            outline_width: 3.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RenderPetResult {
    /// Tight logical-point bounding box enclosing EVERY drawn pixel (sticker, shadow, VFX, bones).
    pub tight_bounds: LogicalRect,
    /// Legacy fixed-span bounding box matching TS `render()` return contract (`js_round` exact!).
    pub legacy_bounds: LogicalRect,
}

#[derive(Debug, Clone)]
pub struct ProductionOcclusionReport {
    pub origin_x: f64,
    pub origin_y: f64,
    pub cell_size: f64,
    pub fur_loop_count: usize,
    pub fur_area: f64,
    pub sticker_loop_count: usize,
    pub sticker_area: f64,
    pub queries: Vec<OcclusionQueryRecord>,
}

#[inline]
fn cross3(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(
        a.y * b.z - a.z * b.y,
        a.z * b.x - a.x * b.z,
        a.x * b.y - a.y * b.x,
    )
}

#[inline]
fn norm3(v: Vec3) -> Vec3 {
    let l_raw = (v.x * v.x + v.y * v.y + v.z * v.z).sqrt();
    let l = if l_raw == 0.0 { 1.0 } else { l_raw };
    Vec3::new(v.x / l, v.y / l, v.z / l)
}

#[inline]
fn solid_paint(color: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color);
    p.anti_alias = true;
    p
}

#[inline]
fn round_stroke(width: f32) -> Stroke {
    Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    }
}

#[inline]
fn resolve_valid_hex(opt: Option<&str>) -> Option<&str> {
    let s = opt?.trim();
    if !s.is_empty() && parse_hex_color_checked(s, None).is_some() {
        Some(s)
    } else {
        None
    }
}

/// Formats a speech bubble label into a fixed stack buffer (zero heap allocation, P2-06/P2-20).
fn format_speech_label<'a>(
    custom_text: Option<&str>,
    vocal_text: &str,
    loud: bool,
    buf: &'a mut [u8; 64],
) -> &'a str {
    let (base, append_bang) = match custom_text {
        Some(ct) if !ct.is_empty() => (ct, false),
        _ => (vocal_text, loud),
    };
    let mut len = 0usize;
    for ch in base.chars() {
        let mut tmp = [0u8; 4];
        let enc = ch.encode_utf8(&mut tmp).as_bytes();
        let reserve = if append_bang { 1 } else { 0 };
        if len + enc.len() + reserve > buf.len() {
            break;
        }
        buf[len..len + enc.len()].copy_from_slice(enc);
        len += enc.len();
    }
    if append_bang && len < buf.len() {
        buf[len] = b'!';
        len += 1;
    }
    std::str::from_utf8(&buf[..len]).unwrap_or("")
}

#[derive(Clone, Copy, Default)]
struct StripeSample {
    x: f64,
    y: f64,
    depth: f64,
    visible: bool,
}

#[derive(Clone, Copy)]
struct BoundsAccum {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl BoundsAccum {
    fn new() -> Self {
        Self {
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }

    #[inline]
    fn include_pt(&mut self, x: f64, y: f64) {
        if x.is_finite() && y.is_finite() {
            if x < self.min_x {
                self.min_x = x;
            }
            if y < self.min_y {
                self.min_y = y;
            }
            if x > self.max_x {
                self.max_x = x;
            }
            if y > self.max_y {
                self.max_y = y;
            }
        }
    }

    #[inline]
    fn include_rect(&mut self, x0: f64, y0: f64, x1: f64, y1: f64) {
        self.include_pt(x0, y0);
        self.include_pt(x1, y1);
    }

    #[inline]
    fn is_valid(&self) -> bool {
        self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
            && self.max_x >= self.min_x
            && self.max_y >= self.min_y
    }
}

pub struct StickerRenderer {
    pub sdf: MultiPartSdfCompositor,
    sticker_contours: ContourPool,
    fur_contours: ContourPool,
    rim_spans: RimSpanPool,
    ribbon_scratch: RibbonScratch,
    shadow_dots: Vec<(f64, f64, f64)>,
    fur_mask: Option<Mask>,
    fur_mask_dirty: Option<(usize, usize, usize, usize)>,
    sub_mask: Option<Mask>,
    yarn_mask: Option<Mask>,
    yarn_mask_dirty: Option<(usize, usize, usize, usize)>,
}

impl Default for StickerRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl StickerRenderer {
    pub fn new() -> Self {
        Self {
            sdf: MultiPartSdfCompositor::new(96, 96),
            sticker_contours: ContourPool::with_capacity(4096, 32),
            fur_contours: ContourPool::with_capacity(4096, 32),
            rim_spans: RimSpanPool::with_capacity(2048, 64),
            ribbon_scratch: RibbonScratch::with_capacity(2048),
            shadow_dots: Vec::with_capacity(16),
            fur_mask: None,
            fur_mask_dirty: None,
            sub_mask: None,
            yarn_mask: None,
            yarn_mask_dirty: None,
        }
    }

    /// Pre-allocates internal `fur_mask` and `sub_mask` for a target physical framebuffer size
    /// (called alongside `CpuFrameBuffer::resize_if_needed` during window tier changes so steady-state
    /// per-frame `render()` calls never trigger large mask allocations).
    pub fn preallocate_masks(&mut self, pw: u32, ph: u32) {
        self.ensure_masks(pw, ph);
    }

    fn ensure_masks(&mut self, pw: u32, ph: u32) {
        let need_fur = self
            .fur_mask
            .as_ref()
            .map(|m| m.width() != pw || m.height() != ph)
            .unwrap_or(true);
        if need_fur {
            self.fur_mask = Mask::new(pw, ph);
            self.fur_mask_dirty = None;
        }
        let need_sub = self
            .sub_mask
            .as_ref()
            .map(|m| m.width() != pw || m.height() != ph)
            .unwrap_or(true);
        if need_sub {
            self.sub_mask = Mask::new(pw, ph);
        }
    }

    fn ensure_yarn_mask(&mut self, pw: u32, ph: u32) {
        let need = self
            .yarn_mask
            .as_ref()
            .map(|m| m.width() != pw || m.height() != ph)
            .unwrap_or(true);
        if need {
            self.yarn_mask = Mask::new(pw, ph);
            self.yarn_mask_dirty = None;
        }
    }

    /// Runs the EXACT production `render_to_pixmap()` code path to record every genuine `is_occluded()`
    /// query plus SDF origin/cell metadata and fur/sticker contour areas — zero coordinate drift!
    pub fn collect_production_occlusion(
        &mut self,
        pose: &RigPose3D,
        facing_angle_rad: f64,
        species: &SpeciesProfile,
        head_only: bool,
        outline_width: f64,
    ) -> ProductionOcclusionReport {
        let mut dummy_pix = Pixmap::new(4, 4).expect("4x4 dummy pixmap");
        let mut opts = RenderPetOptions::new(pose, facing_angle_rad, species, 0.0, 0.0, 1.0);
        opts.show_ground_shadow = false;
        opts.show_bones = false;
        opts.head_only = head_only;
        opts.outline_width = outline_width;

        self.sdf.recorded_queries = Some(Vec::with_capacity(256));
        self.render_to_pixmap(&mut dummy_pix, 1.0, &opts);
        let queries = self.sdf.recorded_queries.take().unwrap_or_default();

        let mut fur_area = 0.0;
        let mut fur_count = 0usize;
        for i in 0..self.fur_contours.loop_count() {
            let a = contour_area(self.fur_contours.loop_slice(i));
            if a >= 12.0 {
                fur_area += a;
                fur_count += 1;
            }
        }
        let mut sticker_area = 0.0;
        let sticker_count = self.sticker_contours.loop_count();
        for i in 0..sticker_count {
            sticker_area += contour_area(self.sticker_contours.loop_slice(i));
        }

        ProductionOcclusionReport {
            origin_x: self.sdf.origin_x,
            origin_y: self.sdf.origin_y,
            cell_size: self.sdf.cell_size,
            fur_loop_count: fur_count,
            fur_area,
            sticker_loop_count: sticker_count,
            sticker_area,
            queries,
        }
    }

    pub fn render(&mut self, buf: &mut CpuFrameBuffer, opts: &RenderPetOptions<'_>) -> RenderPetResult {
        let dpr = buf.scale_factor() as f32;
        self.render_to_pixmap(buf.pixmap_mut(), dpr, opts)
    }

    pub fn render_to_pixmap(
        &mut self,
        pix: &mut Pixmap,
        dpr: f32,
        opts: &RenderPetOptions<'_>,
    ) -> RenderPetResult {
        let pose = opts.pose;
        let species = opts.species;
        let scale = if opts.scale.is_finite() {
            opts.scale.max(0.05)
        } else {
            1.0
        };
        let head_only = opts.head_only;

        // Strictly validate custom colors; empty or invalid overrides preserve species defaults (P1-14!)
        let valid_primary = resolve_valid_hex(opts.custom_primary_color);
        let valid_secondary = resolve_valid_hex(opts.custom_secondary_color);
        let valid_eye = resolve_valid_hex(opts.custom_eye_color);

        let primary_hex = valid_primary.unwrap_or(species.primary_color);
        let secondary_hex = valid_secondary.unwrap_or(species.secondary_color);
        let stripe_hex = if valid_primary.is_some() {
            None
        } else {
            species.stripe_color
        };
        let eye_ring_hex = valid_eye.unwrap_or(species.eye_ring_color);
        let is_flagship_orange =
            species.id == SpeciesId::OrangeTabby && valid_primary.is_none();

        let rig = populate_character_sdf(
            &mut self.sdf,
            pose,
            opts.facing_angle_rad,
            species,
            head_only,
        );

        // Zero-allocation contour extraction into persistent pools (RFC Clause F1 / P1-01!)
        self.sdf
            .extract_union_contours_into(opts.outline_width, 2, 3, &mut self.sticker_contours);
        self.sdf
            .extract_union_contours_into(0.0, 1, 2, &mut self.fur_contours);

        // Compute ground shadow dots once up-front so bounds and drawing share the exact same geometry!
        self.shadow_dots.clear();
        if opts.show_ground_shadow && !head_only {
            collect_analytical_ground_shadow_dots(&mut self.shadow_dots, pose, &rig, species);
        }

        // Exact pixel-covering tight bounds derived from the SAME drawn geometry (P1-08!)
        let mut surf_bounds = BoundsAccum::new();
        let include_local = |b: &mut BoundsAccum, lx0: f64, ly0: f64, lx1: f64, ly1: f64| {
            b.include_rect(
                opts.center_x + lx0 * scale,
                opts.ground_y + ly0 * scale,
                opts.center_x + lx1 * scale,
                opts.ground_y + ly1 * scale,
            );
        };

        // 1. Sticker contour hull (includes fur interior)
        for range in &self.sticker_contours.ranges {
            for pt in &self.sticker_contours.points[range.clone()] {
                include_local(
                    &mut surf_bounds,
                    pt.x - 1.0,
                    pt.y - 1.0,
                    pt.x + 1.0,
                    pt.y + 1.0,
                );
            }
        }
        // 2. Analytical ground shadow ellipses (max expand = -2.0 + 5.4 = +3.4)
        for &(dx, dy, dr) in &self.shadow_dots {
            let max_rx = (dr + 3.4).max(1.5);
            let max_ry = (max_rx * SHADOW_SIN_22).max(1.0);
            include_local(
                &mut surf_bounds,
                dx - max_rx,
                dy - max_ry,
                dx + max_rx,
                dy + max_ry,
            );
        }
        // 3. Active VFX & optional bones
        if !head_only {
            if let Some(phase) = pose.vfx.dizzy_stars {
                let base_angle = phase * PI * 3.5;
                for i in 0..3 {
                    let a = base_angle + (i as f64) * (TAU / 3.0);
                    let sx = rig.head.sx + a.cos() * 17.5;
                    let sy = rig.head.sy - 18.5 + a.sin() * 3.8;
                    let pad = 3.4 + 0.8 + 0.5;
                    include_local(&mut surf_bounds, sx - pad, sy - pad, sx + pad, sy + pad);
                }
            }
            if let Some(impact) = pose.vfx.paw_impact {
                let alpha = (1.0 - impact.progress * 0.92).max(0.0);
                if alpha > 0.005 {
                    if let Some((wx, wy)) = impact.world_hit {
                        if opts.render_world_hit_ticks {
                            let sx = wx - opts.surface_origin.0;
                            let sy = wy - opts.surface_origin.1;
                            let r2 = (8.2 + impact.progress * 6.4) * scale;
                            let hw = 0.725 * scale + 0.75;
                            for i in 0..3 {
                                let a = 0.25 + (i as f64) * (PI * 0.72) / 2.0;
                                let r1 = (4.2 + impact.progress * 4.0) * scale;
                                let p1x = sx + a.cos() * r1;
                                let p1y = sy + a.sin() * r1 * 0.55;
                                let p2x = sx + a.cos() * r2;
                                let p2y = sy + a.sin() * r2 * 0.55;
                                surf_bounds.include_rect(
                                    p1x.min(p2x) - hw,
                                    p1y.min(p2y) - hw,
                                    p1x.max(p2x) + hw,
                                    p1y.max(p2y) + hw,
                                );
                            }
                        }
                    } else {
                        let r1 = 4.2 + impact.progress * 4.0;
                        let r2 = 8.2 + impact.progress * 6.4;
                        let hw = 0.725 + 0.6;
                        let pts_buf = [
                            (rig.leg_fl.paw.sx, rig.leg_fl.paw.sy),
                            (rig.leg_fr.paw.sx, rig.leg_fr.paw.sy),
                        ];
                        let pts = match impact.side {
                            PawSide::Left => &pts_buf[0..1],
                            PawSide::Right => &pts_buf[1..2],
                            PawSide::Both => &pts_buf[0..2],
                        };
                        for &(px, py) in pts {
                            for i in 0..3 {
                                let a = 0.25 + (i as f64) * (PI * 0.72) / 2.0;
                                let p1x = px + a.cos() * r1;
                                let p1y = py + a.sin() * r1 * 0.55;
                                let p2x = px + a.cos() * r2;
                                let p2y = py + a.sin() * r2 * 0.55;
                                include_local(
                                    &mut surf_bounds,
                                    p1x.min(p2x) - hw,
                                    p1y.min(p2y) - hw,
                                    p1x.max(p2x) + hw,
                                    p1y.max(p2y) + hw,
                                );
                            }
                        }
                    }
                }
            }
            if let Some(t) = pose.vfx.purr_hearts {
                let body_x = rig.spine.sx;
                let body_y = rig.spine.sy - 2.0;
                for k in 0..2 {
                    let pulse = (t * 2.4 + (k as f64) * 0.45) % 1.0;
                    let r = 13.5 + (k as f64) * 4.4 + pulse * 3.8 + 0.8;
                    include_local(
                        &mut surf_bounds,
                        body_x - r,
                        body_y - r * 0.65,
                        body_x + r,
                        body_y + r * 0.65,
                    );
                }
                if (0.17..=0.96).contains(&t) {
                    let ht = (t - 0.17) / 0.79;
                    for i in 0..3 {
                        let local_t = (ht * 1.55 + (i as f64) * 0.33) % 1.0;
                        let hx = rig.head.sx
                            + ((i as f64) - 1.0) * 10.5
                            + (local_t * 6.0 + i as f64).sin() * 2.2;
                        let hy = rig.head.sy - (14.0 + local_t * 18.0);
                        let pad = 3.2 * 1.2 + 1.2;
                        include_local(&mut surf_bounds, hx - pad, hy - pad, hx + pad, hy + pad);
                    }
                }
            }
            if let Some(t) = pose.vfx.sleep_zzz {
                for i in 0..3 {
                    let lt = (t + (i as f64) * 0.33) % 1.0;
                    let zx = rig.head.sx + (9.0 + lt * 14.0);
                    let zy = rig.head.sy - (15.0 + lt * 22.0);
                    let cap_h = 7.2 + lt * 3.4;
                    let half = cap_h * 0.7 + 2.2;
                    include_local(&mut surf_bounds, zx - half, zy - half, zx + half, zy + half);
                }
            }
            if let Some(ref sb) = pose.vfx.speech_bubble {
                if sb.progress > 0.05 {
                    let mut label_buf = [0u8; 64];
                    let label = format_speech_label(
                        sb.custom_text.as_deref(),
                        species.vocal_text,
                        sb.loud,
                        &mut label_buf,
                    );
                    let pop = (sb.progress * 1.55).min(1.0);
                    let bx = rig.head.sx - 11.0;
                    let by = rig.head.sy - 35.0;
                    let tw = measure_vector_label(label, 6.2) as f64;
                    let rx = tw * 0.5 + 8.0;
                    let ry = 8.2;
                    let max_rx = (rx * 1.08 + 1.0) * pop;
                    let max_ry = (ry * 1.08 + 1.0) * pop;
                    include_local(
                        &mut surf_bounds,
                        bx - max_rx,
                        by - max_ry,
                        bx + max_rx.max((9.2 + 2.2) * pop),
                        by + max_ry.max((ry + 5.6 + 2.2) * pop),
                    );
                }
            }
            if opts.show_bones {
                let bone_pad = 4.2;
                let core_pts = [
                    rig.hip,
                    rig.spine,
                    rig.chest,
                    rig.neck,
                    rig.head,
                    rig.ear_l_base,
                    rig.ear_l_tip,
                    rig.ear_r_base,
                    rig.ear_r_tip,
                    rig.leg_fl.hip,
                    rig.leg_fl.knee,
                    rig.leg_fl.paw,
                    rig.leg_fr.hip,
                    rig.leg_fr.knee,
                    rig.leg_fr.paw,
                    rig.leg_bl.hip,
                    rig.leg_bl.knee,
                    rig.leg_bl.paw,
                    rig.leg_br.hip,
                    rig.leg_br.knee,
                    rig.leg_br.paw,
                ];
                for pt in core_pts {
                    include_local(
                        &mut surf_bounds,
                        pt.sx - bone_pad,
                        pt.sy - bone_pad,
                        pt.sx + bone_pad,
                        pt.sy + bone_pad,
                    );
                }
                for pt in &rig.tail {
                    include_local(
                        &mut surf_bounds,
                        pt.sx - bone_pad,
                        pt.sy - bone_pad,
                        pt.sx + bone_pad,
                        pt.sy + bone_pad,
                    );
                }
            }
        }

        let aa_pad = 2.0;
        let tight_bounds = if surf_bounds.is_valid() {
            LogicalRect {
                x: surf_bounds.min_x - aa_pad,
                y: surf_bounds.min_y - aa_pad,
                width: (surf_bounds.max_x - surf_bounds.min_x + aa_pad * 2.0).max(1.0),
                height: (surf_bounds.max_y - surf_bounds.min_y + aa_pad * 2.0).max(1.0),
            }
        } else {
            LogicalRect {
                x: opts.center_x - 32.0 * scale,
                y: opts.ground_y - 48.0 * scale,
                width: (64.0 * scale).max(16.0),
                height: (60.0 * scale).max(16.0),
            }
        };

        // Combined character-local -> physical pixel transform!
        let local_tf = Transform::from_scale(dpr, dpr)
            .pre_translate(opts.center_x as f32, opts.ground_y as f32)
            .pre_scale(scale as f32, scale as f32);

        // 3a. Multi-Ellipsoid Analytical Ground Shadow
        if !self.shadow_dots.is_empty() {
            draw_analytical_ground_shadow_from_dots(pix, local_tf, pose, &self.shadow_dots, scale);
        }

        // 3b. Rear orbiting dizzy stars behind head
        if !head_only {
            if let Some(phase) = pose.vfx.dizzy_stars {
                draw_orbiting_stars(pix, local_tf, &rig, phase, false);
            }
        }

        // 3c. Pure Smooth #F6F6F3 Vinyl Die-Cut Sticker Border
        if let Some(sticker_path) = build_closed_bezier_pool_path(&self.sticker_contours, 0.0) {
            let paint = solid_paint(parse_hex_color(STICKER_PAPER_HEX, None));
            pix.fill_path(&sticker_path, &paint, FillRule::Winding, local_tf, None);
        }

        // 3d. Crisp Solid / Sunlit Sculpted Fur Fill + Strict Interior Clip Mask!
        // M5 F5 optimization: rasterize `fur_path` ONCE into `fur_mask` and composite the fur fill
        // directly across `fur_bb` (saves a full duplicate 200-quad tiny-skia raster pass & gradient Vec!).
        if let Some(fur_path) = build_closed_bezier_pool_path(&self.fur_contours, 12.0) {
            self.ensure_masks(pix.width(), pix.height());
            let mut fur_mask = self.fur_mask.take().unwrap();
            let mut sub_mask = self.sub_mask.take().unwrap();
            if let Some(prev_bb) = self.fur_mask_dirty.take() {
                clear_mask_bbox(&mut fur_mask, prev_bb);
            }
            fur_mask.fill_path(&fur_path, FillRule::Winding, true, local_tf);
            let fur_bb = transformed_path_bbox(
                &fur_path,
                local_tf,
                fur_mask.width() as usize,
                fur_mask.height() as usize,
            );
            self.fur_mask_dirty = Some(fur_bb);

            if is_flagship_orange {
                let top_y = if head_only { -22.0f32 } else { (rig.head.sy - 20.0) as f32 };
                let bot_y = if head_only { 16.0f32 } else { 6.0f32 };
                composite_vertical_orange_fur_from_mask(pix, &fur_mask, fur_bb, local_tf, top_y, bot_y);
            } else {
                let c = parse_hex_color(primary_hex, None);
                composite_solid_fur_from_mask(pix, &fur_mask, fur_bb, c);
            }

            // Secondary belly/chest patches
            if !head_only {
                self.draw_secondary_body_patches(
                    pix,
                    local_tf,
                    &fur_mask,
                    &rig,
                    pose,
                    species,
                    secondary_hex,
                    is_flagship_orange,
                );
            }
            self.draw_non_cat_ear_fills(pix, local_tf, &fur_mask, &rig, species, head_only);

            // 3e. 3D Surface-Locked Tabby Stripes / Species Markings
            if let Some(sc) = stripe_hex {
                self.draw_surface_locked_markings(
                    pix,
                    local_tf,
                    &fur_mask,
                    &rig,
                    pose,
                    species,
                    sc,
                    secondary_hex,
                    head_only,
                );
            }

            // 3f. Automatic 3D Depth-Edge Rim Ribbons
            if !head_only {
                self.draw_automatic_depth_rim_lines(pix, local_tf, &fur_mask, species);
            }

            // 3f2. Live 3D White Kitten Mittens + Rosy Pink Toe Beans
            if !head_only && is_flagship_orange {
                self.draw_orange_kitten_mittens_and_beans(
                    pix, local_tf, &fur_mask, &rig, pose, species,
                );
            }

            // 3g. Forehead 8-Spoke Loading Spinner + Depth-Aware Expressive Face
            if pose.spinner_alpha > 0.02 {
                draw_forehead_spinner(pix, local_tf, &fur_mask, &rig, pose, species);
            }
            self.draw_face(
                pix,
                local_tf,
                &fur_mask,
                &mut sub_mask,
                &rig,
                pose,
                species,
                primary_hex,
                eye_ring_hex,
                head_only,
                is_flagship_orange,
            );

            self.fur_mask = Some(fur_mask);
            self.sub_mask = Some(sub_mask);
        }

        // 3h. Front dizzy stars, crisp stage VFX & optional Sprite-Sheet-only 3D bones
        if !head_only {
            if let Some(phase) = pose.vfx.dizzy_stars {
                draw_orbiting_stars(pix, local_tf, &rig, phase, true);
            }
            draw_vfx(pix, local_tf, &rig, pose, species);
            if opts.show_bones {
                draw_skeleton_bones(pix, local_tf, &rig);
            }
        }

        // 3i. Local-owner world-hit impact ticks (rebased by `-surface_origin`, RFC F3 / P1-06!)
        if !head_only && opts.render_world_hit_ticks {
            if let Some(impact) = pose.vfx.paw_impact {
                if let Some((wx, wy)) = impact.world_hit {
                    let sx = wx - opts.surface_origin.0;
                    let sy = wy - opts.surface_origin.1;
                    let screen_tf = Transform::from_scale(dpr, dpr);
                    render_paw_impact_ticks(pix, screen_tf, &[(sx, sy)], impact.progress, scale);
                }
            }
        }

        // Legacy fixed-span bounding box using exact ES262 `js_round` (P2-17!)
        let box_size = (180.0 * scale + 54.0).ceil();
        let legacy_bounds = LogicalRect {
            x: js_round(opts.center_x - box_size * 0.5),
            y: js_round(opts.ground_y - box_size * 0.82),
            width: box_size,
            height: box_size,
        };
        RenderPetResult {
            tight_bounds,
            legacy_bounds,
        }
    }

    /// Renders the 3D spherical rotating yarn ball reusing the renderer's persistent `yarn_mask`
    /// with dirty-bbox clearing (zero per-call mask allocation, P2-05!).
    pub fn render_yarn_ball_reused(
        &mut self,
        pix: &mut Pixmap,
        dpr: f32,
        yarn: &YarnBallPhysics,
        origin_x: f64,
        origin_y: f64,
        scale: f64,
    ) {
        self.ensure_yarn_mask(pix.width(), pix.height());
        let mut mask = self.yarn_mask.take().unwrap();
        if let Some(prev_bb) = self.yarn_mask_dirty.take() {
            clear_mask_bbox(&mut mask, prev_bb);
        }
        let dirty = render_yarn_ball_with_mask(pix, dpr, yarn, origin_x, origin_y, scale, Some(&mut mask));
        self.yarn_mask_dirty = dirty;
        self.yarn_mask = Some(mask);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_secondary_body_patches(
        &mut self,
        pix: &mut Pixmap,
        tf: Transform,
        mask: &Mask,
        rig: &ProjectedRig,
        pose: &RigPose3D,
        species: &SpeciesProfile,
        secondary_hex: &str,
        is_flagship_orange: bool,
    ) {
        let p = species.proportions;
        let sec_col = parse_hex_color(secondary_hex, None);

        if is_flagship_orange {
            let chest_n = rig.project_normal(Vec3::new(0.0, -0.1, 1.0));
            if chest_n.depth > 0.02 {
                let chest_front = rig.project_local(Vec3::new(
                    0.0,
                    pose.chest.y - 1.4,
                    pose.chest.z + p.chest_radius * 0.68,
                ));
                let body_mask = 1u32 << PART_BODY;
                if !self
                    .sdf
                    .is_occluded(chest_front.sx, chest_front.sy, chest_front.depth + 0.8, body_mask, 2.2)
                {
                    let fw = (chest_n.depth * 0.95 + 0.32).clamp(0.45, 1.0);
                    let rx = (p.chest_radius * 0.68 * fw) as f32;
                    let ry = (p.chest_radius * 0.56) as f32;
                    let cx = chest_front.sx as f32;
                    let raw_sy = chest_front.sy as f32;
                    let paint = solid_paint(sec_col);
                    // P2-R2-02: Batch chest patch + tufts into 1 fill_path ONLY when opaque (`alpha >= 1.0`),
                    // preserving exact 2-pass Porter-Duff SrcOver overlap when `customSecondaryColor` is translucent!
                    if sec_col.alpha() >= 1.0 - 1e-6 {
                        let mut pb = PathBuilder::new();
                        add_ellipse_rot(&mut pb, cx, raw_sy + 0.3, rx, ry, 0.0);
                        add_ellipse_rot(
                            &mut pb,
                            cx - rx * 0.3,
                            raw_sy + ry * 0.42,
                            rx * 0.38,
                            ry * 0.32,
                            0.0,
                        );
                        add_ellipse_rot(
                            &mut pb,
                            cx + rx * 0.3,
                            raw_sy + ry * 0.42,
                            rx * 0.38,
                            ry * 0.32,
                            0.0,
                        );
                        if let Some(tp) = pb.finish() {
                            pix.fill_path(&tp, &paint, FillRule::Winding, tf, Some(mask));
                        }
                    } else {
                        if let Some(cp) = build_ellipse_path(cx, raw_sy + 0.3, rx, ry, 0.0) {
                            pix.fill_path(&cp, &paint, FillRule::Winding, tf, Some(mask));
                        }
                        let mut pb = PathBuilder::new();
                        add_ellipse_rot(
                            &mut pb,
                            cx - rx * 0.3,
                            raw_sy + ry * 0.42,
                            rx * 0.38,
                            ry * 0.32,
                            0.0,
                        );
                        add_ellipse_rot(
                            &mut pb,
                            cx + rx * 0.3,
                            raw_sy + ry * 0.42,
                            rx * 0.38,
                            ry * 0.32,
                            0.0,
                        );
                        if let Some(tp) = pb.finish() {
                            pix.fill_path(&tp, &paint, FillRule::Winding, tf, Some(mask));
                        }
                    }
                }
            }

            if pose.belly_up > 0.25 {
                let belly_pt = rig.project_local(Vec3::new(
                    0.0,
                    (pose.hip.y + pose.chest.y) * 0.5 - p.hip_radius * 0.55,
                    (pose.hip.z + pose.chest.z) * 0.5,
                ));
                let alpha = ((pose.belly_up - 0.25) * 1.4).min(0.92) as f32;
                let paint = solid_paint(parse_hex_color(secondary_hex, Some(alpha)));
                if let Some(ep) = build_ellipse_path(
                    belly_pt.sx as f32,
                    belly_pt.sy as f32,
                    (p.hip_radius * 0.85) as f32,
                    (p.hip_radius * 0.64) as f32,
                    0.0,
                ) {
                    pix.fill_path(&ep, &paint, FillRule::Winding, tf, Some(mask));
                }
            }
            return;
        }

        let paint = solid_paint(sec_col);
        if matches!(
            species.pattern,
            PatternStyle::DogTan
                | PatternStyle::DachshundTan
                | PatternStyle::Hamster
                | PatternStyle::Rabbit
        ) {
            let chest_front = rig.project_local(Vec3::new(0.0, pose.chest.y - 2.6, pose.chest.z + 2.2));
            if let Some(ep) = build_ellipse_path(
                chest_front.sx as f32,
                chest_front.sy as f32,
                (p.chest_radius * 0.65) as f32,
                (p.chest_radius * 0.56) as f32,
                0.0,
            ) {
                pix.fill_path(&ep, &paint, FillRule::Winding, tf, Some(mask));
            }
        }
        if species.pattern == PatternStyle::DachshundTan {
            for limb in [rig.leg_fl, rig.leg_fr, rig.leg_bl, rig.leg_br] {
                if let Some(cp) =
                    build_circle_path(limb.paw.sx as f32, limb.paw.sy as f32, (p.limb_radius * 0.82) as f32)
                {
                    pix.fill_path(&cp, &paint, FillRule::Winding, tf, Some(mask));
                }
            }
        }
        if species.tail_style == TailStyle::Puff {
            let tip = rig.tail[4.min(rig.tail.len() - 1)];
            if let Some(cp) =
                build_circle_path(tip.sx as f32, tip.sy as f32, (p.tail_base_radius * 0.96) as f32)
            {
                pix.fill_path(&cp, &paint, FillRule::Winding, tf, Some(mask));
            }
        }
    }

    fn draw_orange_kitten_mittens_and_beans(
        &mut self,
        pix: &mut Pixmap,
        tf: Transform,
        mask: &Mask,
        rig: &ProjectedRig,
        pose: &RigPose3D,
        species: &SpeciesProfile,
    ) {
        let p = species.proportions;
        let mut limbs: [(usize, ProjectedLimb, Vec3, bool); 4] = [
            (PART_LEG_FL, rig.leg_fl, pose.leg_fl.paw, true),
            (PART_LEG_FR, rig.leg_fr, pose.leg_fr.paw, true),
            (PART_LEG_BL, rig.leg_bl, pose.leg_bl.paw, false),
            (PART_LEG_BR, rig.leg_br, pose.leg_br.paw, false),
        ];
        limbs.sort_by(|a, b| {
            a.1.paw
                .depth
                .partial_cmp(&b.1.paw.depth)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let rear_view = rig.project_normal(Vec3::new(0.0, 0.0, -1.0)).depth > 0.35;
        let sock_paint = solid_paint(parse_hex_color("#FFF7EA", None));
        let cuff_paint = solid_paint(Color::from_rgba(165.0 / 255.0, 72.0 / 255.0, 12.0 / 255.0, 0.28).unwrap());
        let cuff_stroke = round_stroke(0.68);
        let bean_paint = solid_paint(parse_hex_color("#F38FA0", None));
        let toe_paint = solid_paint(Color::from_rgba(173.0 / 255.0, 77.0 / 255.0, 13.0 / 255.0, 0.44).unwrap());
        let toe_stroke = round_stroke(0.62);

        for (part_id, proj, raw_paw, is_front) in limbs {
            let paw = proj.paw;
            let knee = proj.knee;
            let part_mask = 1u32 << part_id;
            if self
                .sdf
                .is_occluded(paw.sx, paw.sy, paw.depth + 0.7, part_mask, 1.35)
            {
                continue;
            }

            let dx = paw.sx - knee.sx;
            let dy = paw.sy - knee.sy;
            let len_raw = dx.hypot(dy);
            let len = if len_raw == 0.0 { 1.0 } else { len_raw };
            let ux = dx / len;
            let uy = dy / len;
            let r = (p.limb_radius * 0.89) as f32;

            let sock_x = (paw.sx - ux * 0.35) as f32;
            let sock_y = (paw.sy - uy * 0.35) as f32;
            if let Some(cp) = build_circle_path(sock_x, sock_y, r) {
                pix.fill_path(&cp, &sock_paint, FillRule::Winding, tf, Some(mask));
            }

            let cuff_ang = (-uy).atan2(-ux) as f32;
            if let Some(arc) = build_elliptical_arc_path(
                sock_x,
                sock_y,
                r * 0.98,
                r * 0.98,
                cuff_ang - 1.15,
                cuff_ang + 1.15,
            ) {
                pix.stroke_path(&arc, &cuff_paint, &cuff_stroke, tf, Some(mask));
            }

            let show_beans = pose.belly_up > 0.32
                || (is_front && raw_paw.y > 3.6 && pose.jump_elevation < 4.5)
                || (!is_front && rear_view && raw_paw.y > 1.5);

            if show_beans {
                let ang = (uy.atan2(ux) - PI * 0.5) as f32;
                let bean_tf = tf
                    .pre_translate(paw.sx as f32, paw.sy as f32)
                    .pre_rotate(ang.to_degrees());
                let mut pb = PathBuilder::new();
                add_ellipse_rot(&mut pb, 0.0, 0.55, r * 0.44, r * 0.34, 0.0);
                for (bx, by) in [(-r * 0.44, -r * 0.25), (0.0, -r * 0.44), (r * 0.44, -r * 0.25)] {
                    add_ellipse_rot(&mut pb, bx, by, r * 0.19, r * 0.23, 0.0);
                }
                if let Some(bp) = pb.finish() {
                    pix.fill_path(&bp, &bean_paint, FillRule::Winding, bean_tf, Some(mask));
                }
            } else {
                let ang = uy.atan2(ux);
                let px = -uy;
                let py = ux;
                let mut pb = PathBuilder::new();
                for side in [-0.32f64, 0.32] {
                    let tx = paw.sx + px * (r as f64) * side + ang.cos() * (r as f64) * 0.24;
                    let ty = paw.sy + py * (r as f64) * side + ang.sin() * (r as f64) * 0.24;
                    pb.move_to(tx as f32, ty as f32);
                    pb.line_to(
                        (tx + ang.cos() * (r as f64) * 0.36) as f32,
                        (ty + ang.sin() * (r as f64) * 0.36) as f32,
                    );
                }
                if let Some(tp) = pb.finish() {
                    pix.stroke_path(&tp, &toe_paint, &toe_stroke, tf, Some(mask));
                }
            }
        }
    }

    fn draw_non_cat_ear_fills(
        &mut self,
        pix: &mut Pixmap,
        tf: Transform,
        mask: &Mask,
        rig: &ProjectedRig,
        species: &SpeciesProfile,
        head_only: bool,
    ) {
        let Some(inner_hex) = species.inner_ear_color else {
            return;
        };
        let p = species.proportions;

        if species.ear_style == EarStyle::Cat {
            let head_fwd = rig.project_head_local(0.0, 0.0, p.head_radius_z);
            if head_fwd.normal_depth <= 0.2 {
                return;
            }
            let t_vis = ((head_fwd.normal_depth - 0.2) / 0.52).clamp(0.0, 1.0);
            let front_vis = t_vis * t_vis * (3.0 - 2.0 * t_vis);
            let ear_alpha = (0.22 + 0.78 * front_vis) as f32;
            let ear_exclude = (1u32 << PART_SKULL) | (1u32 << PART_EAR_L) | (1u32 << PART_EAR_R);
            let inner_paint = solid_paint(parse_hex_color(inner_hex, Some(ear_alpha)));
            let mut inner_pb = PathBuilder::new();
            let mut tuft_pb = PathBuilder::new();
            let mut any_inner = false;
            let mut any_tuft = false;

            for (base, tip) in [
                (rig.ear_l_base, rig.ear_l_tip),
                (rig.ear_r_base, rig.ear_r_tip),
            ] {
                let mid_x = base.sx * 0.58 + tip.sx * 0.42;
                let mid_y = base.sy * 0.58 + tip.sy * 0.42;
                let mid_d = (base.depth + tip.depth) * 0.5 + 1.0;
                if !head_only && self.sdf.is_occluded(mid_x, mid_y, mid_d, ear_exclude, 1.4) {
                    continue;
                }
                let dx = tip.sx - base.sx;
                let dy = tip.sy - base.sy;
                let len_raw = dx.hypot(dy);
                let len = if len_raw == 0.0 { 1.0 } else { len_raw };
                let ux = dx / len;
                let uy = dy / len;
                let px = -uy;
                let py = ux;

                let b_x = base.sx + ux * 1.1;
                let b_y = base.sy + uy * 1.1;
                let t_x = tip.sx - ux * 2.6;
                let t_y = tip.sy - uy * 2.6;
                let half_w = p.ear_base_width * (0.22 + 0.23 * front_vis);

                inner_pb.move_to((b_x - px * half_w) as f32, (b_y - py * half_w) as f32);
                inner_pb.quad_to(
                    ((b_x + t_x) * 0.5 - px * half_w * 0.52) as f32,
                    ((b_y + t_y) * 0.5 - py * half_w * 0.52) as f32,
                    t_x as f32,
                    t_y as f32,
                );
                inner_pb.quad_to(
                    ((b_x + t_x) * 0.5 + px * half_w * 0.52) as f32,
                    ((b_y + t_y) * 0.5 + py * half_w * 0.52) as f32,
                    (b_x + px * half_w) as f32,
                    (b_y + py * half_w) as f32,
                );
                inner_pb.quad_to(
                    (b_x - ux * 0.6) as f32,
                    (b_y - uy * 0.6) as f32,
                    (b_x - px * half_w) as f32,
                    (b_y - py * half_w) as f32,
                );
                inner_pb.close();
                any_inner = true;

                if front_vis > 0.35 {
                    add_ellipse_rot(
                        &mut tuft_pb,
                        (b_x + ux * 1.1) as f32,
                        (b_y + uy * 1.1) as f32,
                        (half_w * 0.54).max(0.65) as f32,
                        1.25,
                        (uy.atan2(ux) + PI * 0.5) as f32,
                    );
                    any_tuft = true;
                }
            }
            if any_inner {
                if let Some(ep) = inner_pb.finish() {
                    pix.fill_path(&ep, &inner_paint, FillRule::Winding, tf, Some(mask));
                }
            }
            if any_tuft {
                let tuft_alpha = (0.72 * front_vis * (ear_alpha as f64)) as f32;
                let tuft_paint = solid_paint(
                    Color::from_rgba(1.0, 244.0 / 255.0, 226.0 / 255.0, tuft_alpha).unwrap(),
                );
                if let Some(tp) = tuft_pb.finish() {
                    pix.fill_path(&tp, &tuft_paint, FillRule::Winding, tf, Some(mask));
                }
            }
            return;
        }

        let paint = solid_paint(parse_hex_color(inner_hex, None));
        for (base, tip) in [
            (rig.ear_l_base, rig.ear_l_tip),
            (rig.ear_r_base, rig.ear_r_tip),
        ] {
            match species.ear_style {
                EarStyle::FloppyDrop | EarStyle::PugFold => {
                    let w = (p.ear_base_width * 0.64) as f32;
                    if let Some(cp) = build_capsule_path(
                        base.sx as f32,
                        base.sy as f32,
                        tip.sx as f32,
                        tip.sy as f32,
                        w,
                        w * 0.72,
                    ) {
                        pix.fill_path(&cp, &paint, FillRule::Winding, tf, Some(mask));
                    }
                }
                EarStyle::Bunny => {
                    let w = (p.ear_base_width * 0.32) as f32;
                    if let Some(cp) = build_capsule_path(
                        (base.sx * 0.74 + tip.sx * 0.26) as f32,
                        (base.sy * 0.74 + tip.sy * 0.26) as f32,
                        (base.sx * 0.2 + tip.sx * 0.8) as f32,
                        (base.sy * 0.2 + tip.sy * 0.8) as f32,
                        w,
                        w * 0.75,
                    ) {
                        pix.fill_path(&cp, &paint, FillRule::Winding, tf, Some(mask));
                    }
                }
                EarStyle::Round => {
                    if let Some(cp) = build_circle_path(
                        ((base.sx + tip.sx) * 0.5) as f32,
                        ((base.sy + tip.sy) * 0.5) as f32,
                        (p.ear_base_width * 0.45) as f32,
                    ) {
                        pix.fill_path(&cp, &paint, FillRule::Winding, tf, Some(mask));
                    }
                }
                EarStyle::Cat => {}
            }
        }
    }

    /// Zero-allocation depth-culled stripe segmentation appending directly into a batched `PathBuilder` (P1-02!).
    #[allow(clippy::too_many_arguments)]
    fn append_depth_culled_stripe(
        &mut self,
        pb: &mut PathBuilder,
        samples: &[StripeSample],
        half_width: f64,
        exclude_mask: u32,
        occlude_bias: f64,
        taper_ends: bool,
    ) {
        debug_assert!(samples.len() <= 16);
        let mut run = [Point2D::default(); 16];
        let mut hw = [0.0f64; 16];
        let mut run_len = 0usize;

        let flush = |run: &[Point2D; 16],
                     hw: &mut [f64; 16],
                     run_len: &mut usize,
                     scratch: &mut RibbonScratch,
                     pb: &mut PathBuilder| {
            let n = *run_len;
            *run_len = 0;
            if n < 2 {
                return;
            }
            for i in 0..n {
                hw[i] = if !taper_ends {
                    half_width
                } else {
                    let t = (i as f64) / ((n - 1) as f64);
                    let end_taper = (t * PI).sin();
                    half_width * (0.28 + 0.72 * end_taper.powf(0.55))
                };
            }
            append_tapered_ribbon_to_builder(pb, &run[..n], &hw[..n], None, 0.0, scratch);
        };

        for s in samples {
            let ok = s.visible
                && !self
                    .sdf
                    .is_occluded(s.x, s.y, s.depth, exclude_mask, occlude_bias);
            if ok && run_len < 16 {
                run[run_len] = Point2D { x: s.x, y: s.y };
                run_len += 1;
            } else {
                flush(&run, &mut hw, &mut run_len, &mut self.ribbon_scratch, pb);
            }
        }
        flush(&run, &mut hw, &mut run_len, &mut self.ribbon_scratch, pb);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_surface_locked_markings(
        &mut self,
        pix: &mut Pixmap,
        tf: Transform,
        mask: &Mask,
        rig: &ProjectedRig,
        pose: &RigPose3D,
        species: &SpeciesProfile,
        stripe_hex: &str,
        secondary_hex: &str,
        head_only: bool,
    ) {
        let p = species.proportions;

        if species.pattern == PatternStyle::PugMask {
            let m = rig.project_head_local(0.0, -p.head_radius_y * 0.24, p.head_radius_z * 0.88);
            if m.normal_depth > 0.04 {
                let paint = solid_paint(parse_hex_color(stripe_hex, None));
                if let Some(ep) = build_ellipse_path(
                    m.pt.sx as f32,
                    (m.pt.sy + 1.0) as f32,
                    (p.head_radius_x * 0.46) as f32,
                    (p.head_radius_y * 0.42) as f32,
                    0.0,
                ) {
                    pix.fill_path(&ep, &paint, FillRule::Winding, tf, Some(mask));
                }
            }
            return;
        }

        if matches!(species.pattern, PatternStyle::Hamster | PatternStyle::DachshundTan) {
            let cheeks = rig.project_head_local(0.0, -p.head_radius_y * 0.34, p.head_radius_z * 0.82);
            if cheeks.normal_depth > -0.05 {
                let paint = solid_paint(parse_hex_color(secondary_hex, None));
                if let Some(ep) = build_ellipse_path(
                    cheeks.pt.sx as f32,
                    (cheeks.pt.sy + 1.5) as f32,
                    (p.head_radius_x * 0.76) as f32,
                    (p.head_radius_y * 0.5) as f32,
                    0.0,
                ) {
                    pix.fill_path(&ep, &paint, FillRule::Winding, tf, Some(mask));
                }
            }
            return;
        }

        if species.pattern != PatternStyle::Tabby {
            return;
        }

        let stripe_paint = solid_paint(parse_hex_color(stripe_hex, None));
        let mut solid_pb = PathBuilder::new();

        if !head_only {
            // 1. 5 Back/Flank Stripes anchored to 3D curved spine Bezier tangent frame (stack array, 0 alloc!)
            let body_mask = 1u32 << PART_BODY;
            let spine_bands: [(f64, f64, f64); 5] = [
                (0.12, 0.88, 1.75),
                (0.31, 1.08, 1.98),
                (0.51, 0.95, 2.0),
                (0.72, 1.08, 1.95),
                (0.92, 0.84, 1.72),
            ];

            let mut samples15 = [StripeSample::default(); 15];
            for (u, half_w, wrap) in spine_bands {
                let center3 = eval_quad_bezier_3d(pose.hip, pose.spine, pose.chest, u);
                let tangent3 = eval_quad_bezier_tangent_3d(pose.hip, pose.spine, pose.chest, u);
                let mut side3 = cross3(Vec3::new(0.0, 1.0, 0.0), tangent3);
                if (side3.x * side3.x + side3.y * side3.y + side3.z * side3.z).sqrt() < 0.1 {
                    side3 = Vec3::new(1.0, 0.0, 0.0);
                } else {
                    side3 = norm3(side3);
                }
                let mut back_normal3 = norm3(cross3(tangent3, side3));
                if back_normal3.y < 0.0 {
                    back_normal3 = Vec3::new(-back_normal3.x, -back_normal3.y, -back_normal3.z);
                    side3 = Vec3::new(-side3.x, -side3.y, -side3.z);
                }

                let rad = p.hip_radius + (p.chest_radius - p.hip_radius) * u + pose.ball_curl * 1.4;
                let steps = 14usize;
                for (k, slot) in samples15.iter_mut().enumerate() {
                    let ang = -wrap + ((k as f64) / (steps as f64)) * (wrap * 2.0);
                    let ca = ang.cos();
                    let sa = ang.sin();
                    let surf_n = Vec3::new(
                        back_normal3.x * ca + side3.x * sa,
                        back_normal3.y * ca + side3.y * sa,
                        back_normal3.z * ca + side3.z * sa,
                    );
                    let pt3 = Vec3::new(
                        center3.x + surf_n.x * rad,
                        center3.y + surf_n.y * rad,
                        center3.z + surf_n.z * rad,
                    );
                    let proj = rig.project_local(pt3);
                    let n_proj = rig.project_normal(surf_n);
                    *slot = StripeSample {
                        x: proj.sx,
                        y: proj.sy,
                        depth: proj.depth,
                        visible: n_proj.depth > -0.1,
                    };
                }
                self.append_depth_culled_stripe(&mut solid_pb, &samples15, half_w, body_mask, 1.2, true);
            }

            // 2. 2 Curved Leg/Forearm Stripes on all 4 limbs (stack array, 0 alloc!)
            let leg_list = [
                (PART_LEG_FL, pose.leg_fl),
                (PART_LEG_FR, pose.leg_fr),
                (PART_LEG_BL, pose.leg_bl),
                (PART_LEG_BR, pose.leg_br),
            ];
            let mut samples11 = [StripeSample::default(); 11];
            for (part_id, leg3) in leg_list {
                let pmask = 1u32 << part_id;
                for oa in [0.56f64, 0.84] {
                    let center3 = eval_quad_bezier_3d(leg3.hip, leg3.knee, leg3.paw, oa);
                    let tan3 = eval_quad_bezier_tangent_3d(leg3.hip, leg3.knee, leg3.paw, oa);
                    let ref3 = if tan3.z.abs() > 0.88 {
                        Vec3::new(0.0, 1.0, 0.0)
                    } else {
                        Vec3::new(0.0, 0.0, 1.0)
                    };
                    let u_vec = norm3(cross3(ref3, tan3));
                    let v_vec = norm3(cross3(tan3, u_vec));
                    let rad = p.limb_radius * 0.92;

                    let steps = 10usize;
                    for (k, slot) in samples11.iter_mut().enumerate() {
                        let ang = -1.45 + ((k as f64) / (steps as f64)) * 2.9;
                        let ca = ang.cos();
                        let sa = ang.sin();
                        let surf_n = Vec3::new(
                            v_vec.x * ca + u_vec.x * sa,
                            v_vec.y * ca + u_vec.y * sa,
                            v_vec.z * ca + u_vec.z * sa,
                        );
                        let pt3 = Vec3::new(
                            center3.x + surf_n.x * rad,
                            center3.y + surf_n.y * rad,
                            center3.z + surf_n.z * rad,
                        );
                        let proj = rig.project_local(pt3);
                        let n_proj = rig.project_normal(surf_n);
                        *slot = StripeSample {
                            x: proj.sx,
                            y: proj.sy,
                            depth: proj.depth,
                            visible: n_proj.depth > -0.05,
                        };
                    }
                    self.append_depth_culled_stripe(&mut solid_pb, &samples11, 0.7, pmask, 2.2, true);
                }
            }

            // 3. Seamless Tubular Curved Tail Bands + Rounded Tip (stack array, 0 alloc!)
            if species.tail_style == TailStyle::Feline && rig.tail.len() >= 12 {
                let tail_mask = 1u32 << PART_TAIL;
                let n_seg = rig.tail.len() - 1;
                let mut samples9 = [StripeSample::default(); 9];
                for seg_idx in [2usize, 5, 7, 9] {
                    let a = rig.tail[seg_idx];
                    let b = rig.tail[(seg_idx + 1).min(n_seg)];
                    let r = p.tail_base_radius * (1.0 - (seg_idx as f64 / n_seg as f64) * 0.25);
                    let mx = (a.sx + b.sx) * 0.5;
                    let my = (a.sy + b.sy) * 0.5;
                    let md = (a.depth + b.depth) * 0.5 + r * 0.6;
                    let dx = b.sx - a.sx;
                    let dy = b.sy - a.sy;
                    let len_raw = dx.hypot(dy);
                    let len = if len_raw == 0.0 { 1.0 } else { len_raw };
                    let tx = dx / len;
                    let ty = dy / len;
                    let nx = -ty;
                    let ny = tx;
                    for (idx, k) in (-4..=4).enumerate() {
                        let frac = (k as f64) / 4.0;
                        let arch = (1.0 - frac * frac) * r * 0.32;
                        samples9[idx] = StripeSample {
                            x: mx + nx * frac * (r * 1.08) + tx * arch,
                            y: my + ny * frac * (r * 1.08) + ty * arch,
                            depth: md,
                            visible: true,
                        };
                    }
                    self.append_depth_culled_stripe(&mut solid_pb, &samples9, 0.84, tail_mask, 1.2, true);
                }
                for tip_idx in [n_seg - 1, n_seg] {
                    let tip = rig.tail[tip_idx];
                    let r = p.tail_base_radius * (1.0 - (tip_idx as f64 / n_seg as f64) * 0.25);
                    if !self
                        .sdf
                        .is_occluded(tip.sx, tip.sy, tip.depth + r * 0.6, tail_mask, 1.2)
                    {
                        let tr = (r * 1.05) as f32;
                        add_ellipse_rot(&mut solid_pb, tip.sx as f32, tip.sy as f32, tr, tr, 0.0);
                    }
                }
            }
        }

        // 4. Clean 3D Skull-Dome Head Stripes (stack arrays, batched into solid_pb or forehead_pb!)
        let skull_mask = (1u32 << PART_SKULL) | (1u32 << PART_EAR_L) | (1u32 << PART_EAR_R);
        let eval_parallel_skull_stripe =
            |this: &mut Self,
             pb: &mut PathBuilder,
             x_frac: f64,
             el_start: f64,
             el_end: f64,
             z_sign: f64,
             half_w: f64| {
                let steps = 8usize;
                let mut samples9 = [StripeSample::default(); 9];
                for (k, slot) in samples9.iter_mut().enumerate() {
                    let t = (k as f64) / (steps as f64);
                    let el = el_start + (el_end - el_start) * t;
                    let ny = el.sin();
                    let nx = x_frac * (1.0 - ny * ny * 0.22);
                    let nz_mag = (1.0 - nx * nx - ny * ny).max(0.02).sqrt();
                    let hx = nx * p.head_radius_x;
                    let hy = ny * p.head_radius_y;
                    let hz = z_sign * nz_mag * p.head_radius_z;
                    let proj = rig.project_head_local(hx, hy, hz);
                    *slot = StripeSample {
                        x: proj.pt.sx,
                        y: proj.pt.sy,
                        depth: proj.pt.depth,
                        visible: proj.normal_depth > 0.02,
                    };
                }
                this.append_depth_culled_stripe(pb, &samples9, half_w, skull_mask, 1.0, true);
            };

        let forehead_alpha = (1.0 - pose.spinner_alpha).max(0.0);
        if forehead_alpha > 0.02 {
            if forehead_alpha >= 0.999 {
                eval_parallel_skull_stripe(self, &mut solid_pb, 0.0, 0.34, 0.94, 1.0, 0.88);
                eval_parallel_skull_stripe(self, &mut solid_pb, -0.22, 0.4, 0.9, 1.0, 0.78);
                eval_parallel_skull_stripe(self, &mut solid_pb, 0.22, 0.4, 0.9, 1.0, 0.78);
            } else {
                let mut fh_pb = PathBuilder::new();
                eval_parallel_skull_stripe(self, &mut fh_pb, 0.0, 0.34, 0.94, 1.0, 0.88);
                eval_parallel_skull_stripe(self, &mut fh_pb, -0.22, 0.4, 0.9, 1.0, 0.78);
                eval_parallel_skull_stripe(self, &mut fh_pb, 0.22, 0.4, 0.9, 1.0, 0.78);
                if let Some(fh_path) = fh_pb.finish() {
                    let sp = solid_paint(parse_hex_color(stripe_hex, Some(forehead_alpha as f32)));
                    pix.fill_path(&fh_path, &sp, FillRule::Winding, tf, Some(mask));
                }
            }
        }

        eval_parallel_skull_stripe(self, &mut solid_pb, 0.0, 0.62, 0.08, -1.0, 0.86);
        eval_parallel_skull_stripe(self, &mut solid_pb, -0.24, 0.56, 0.12, -1.0, 0.74);
        eval_parallel_skull_stripe(self, &mut solid_pb, 0.24, 0.56, 0.12, -1.0, 0.74);

        let mut samples7 = [StripeSample::default(); 7];
        for side in [-1.0f64, 1.0] {
            for (el0, el1, hw) in [(-0.08f64, -0.18f64, 0.68f64), (-0.32, -0.44, 0.64)] {
                let steps = 6usize;
                for (k, slot) in samples7.iter_mut().enumerate() {
                    let t = (k as f64) / (steps as f64);
                    let az = side * (0.86 + t * 0.4);
                    let el = el0 + (el1 - el0) * t;
                    let hx = az.sin() * el.cos() * p.head_radius_x;
                    let hy = el.sin() * p.head_radius_y;
                    let hz = az.cos() * el.cos() * p.head_radius_z;
                    let proj = rig.project_head_local(hx, hy, hz);
                    *slot = StripeSample {
                        x: proj.pt.sx,
                        y: proj.pt.sy,
                        depth: proj.pt.depth,
                        visible: proj.normal_depth > 0.04,
                    };
                }
                self.append_depth_culled_stripe(&mut solid_pb, &samples7, hw, skull_mask, 1.0, true);
            }
        }

        if let Some(stripes_path) = solid_pb.finish() {
            pix.fill_path(&stripes_path, &stripe_paint, FillRule::Winding, tf, Some(mask));
        }
    }

    fn draw_automatic_depth_rim_lines(
        &mut self,
        pix: &mut Pixmap,
        tf: Transform,
        mask: &Mask,
        species: &SpeciesProfile,
    ) {
        let rules: [(usize, u32, f64, f64, f64); 6] = [
            (PART_LEG_FL, 0, 2.6, 6.5, 1.0),
            (PART_LEG_FR, 0, 2.6, 6.5, 1.0),
            (PART_LEG_BL, 0, 2.6, 6.5, 1.0),
            (PART_LEG_BR, 0, 2.6, 6.5, 1.0),
            (PART_TAIL, 0, 2.2, 5.8, 0.95),
            (
                PART_SKULL,
                (1u32 << PART_EAR_L) | (1u32 << PART_EAR_R),
                5.5,
                12.5,
                0.95,
            ),
        ];
        // M5 F5 optimization: batch all 6 part rim ribbons into ONE PathBuilder + ONE fill_path call
        // (same uniform solid rim_paint; saves 5 masked raster setups & ~120 tiny-skia allocs/frame!).
        let rim_paint = solid_paint(parse_hex_color(species.rim_shade_color, None));
        let mut pb = PathBuilder::new();
        let mut any = false;
        for (part, exclude, lo, hi, width) in rules {
            self.sdf
                .extract_part_rim_spans_into(part, exclude, lo, hi, &mut self.rim_spans);
            if self.rim_spans.ranges.is_empty() {
                continue;
            }
            for si in 0..self.rim_spans.ranges.len() {
                let range = self.rim_spans.ranges[si].clone();
                self.ribbon_scratch.half_widths.clear();
                for &w in &self.rim_spans.weights[range.clone()] {
                    self.ribbon_scratch
                        .half_widths
                        .push((w as f64) * width * 0.55);
                }
                let pts = &self.rim_spans.pts[range.clone()];
                let normals = &self.rim_spans.normals[range];
                let mut hw_tmp = std::mem::take(&mut self.ribbon_scratch.half_widths);
                if append_tapered_ribbon_to_builder(
                    &mut pb,
                    pts,
                    &hw_tmp,
                    Some(normals),
                    0.72,
                    &mut self.ribbon_scratch,
                ) {
                    any = true;
                }
                hw_tmp.clear();
                self.ribbon_scratch.half_widths = hw_tmp;
            }
        }
        if any {
            if let Some(path) = pb.finish() {
                pix.fill_path(&path, &rim_paint, FillRule::Winding, tf, Some(mask));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_face(
        &mut self,
        pix: &mut Pixmap,
        tf: Transform,
        fur_mask: &Mask,
        sub_mask: &mut Mask,
        rig: &ProjectedRig,
        pose: &RigPose3D,
        species: &SpeciesProfile,
        primary_hex: &str,
        eye_ring_hex: &str,
        head_only: bool,
        is_flagship_orange: bool,
    ) {
        let p = species.proportions;
        let az_base = if is_flagship_orange { 0.42 } else { 0.465 };
        let el_base = if is_flagship_orange { 0.055 } else { 0.04 };
        let face_exclude = (1u32 << PART_SKULL) | (1u32 << PART_EAR_L) | (1u32 << PART_EAR_R);

        // 1. Flagship Orange Cat Two-Lobe Peanut Cream Muzzle & Soft Rosy Cheek Blush
        if is_flagship_orange {
            let muzzle_center =
                rig.project_head_local(0.0, -p.head_radius_y * 0.34, p.head_radius_z * 0.91);
            if muzzle_center.normal_depth > 0.06
                && (head_only
                    || !self.sdf.is_occluded(
                        muzzle_center.pt.sx,
                        muzzle_center.pt.sy,
                        muzzle_center.pt.depth,
                        face_exclude,
                        1.3,
                    ))
            {
                let m_vis = (muzzle_center.normal_depth * 1.15).clamp(0.42, 1.0) as f32;
                let mx = muzzle_center.pt.sx as f32;
                let my = (muzzle_center.pt.sy + 0.35) as f32;
                let mut pb = PathBuilder::new();
                add_ellipse_rot(&mut pb, mx - 2.25 * m_vis, my, 3.15 * m_vis, 2.55, 0.0);
                add_ellipse_rot(&mut pb, mx + 2.25 * m_vis, my, 3.15 * m_vis, 2.55, 0.0);
                add_ellipse_rot(&mut pb, mx, my + 0.95, 2.9 * m_vis, 2.15, 0.0);
                if let Some(mp) = pb.finish() {
                    let paint = solid_paint(parse_hex_color("#FFF4E2", None));
                    pix.fill_path(&mp, &paint, FillRule::Winding, tf, Some(fur_mask));
                }
            }

            let blush_alpha = if matches!(pose.eye_state, EyeExpression::Happy | EyeExpression::Sleep)
                || pose.mouth_open > 0.25
            {
                0.46
            } else {
                0.26
            };
            for side in [-1.0f64, 1.0] {
                let az = side * 0.68;
                let el = -0.22f64;
                let bx_l = az.sin() * el.cos() * p.head_radius_x;
                let by_l = el.sin() * p.head_radius_y - p.head_radius_y * 0.05;
                let bz_l = az.cos() * el.cos() * p.head_radius_z;
                let bp = rig.project_head_local(bx_l, by_l, bz_l);
                if bp.normal_depth <= 0.24 {
                    continue;
                }
                if !head_only
                    && self
                        .sdf
                        .is_occluded(bp.pt.sx, bp.pt.sy, bp.pt.depth, face_exclude, 1.3)
                {
                    continue;
                }
                let side_fade = ((bp.normal_depth - 0.24) / 0.36).min(1.0);
                let b_vis = (bp.normal_depth * 1.2).clamp(0.45, 1.0) as f32;
                let a_val = (blush_alpha * side_fade) as f32;
                let bx = bp.pt.sx as f32;
                let by = bp.pt.sy as f32;
                if let Some(ep) = build_ellipse_path(bx, by, 2.7 * b_vis, 1.6, 0.0) {
                    let mut paint = Paint::default();
                    paint.anti_alias = true;
                    let stops = vec![
                        GradientStop::new(
                            0.111,
                            Color::from_rgba(244.0 / 255.0, 122.0 / 255.0, 120.0 / 255.0, a_val)
                                .unwrap(),
                        ),
                        GradientStop::new(
                            1.0,
                            Color::from_rgba(244.0 / 255.0, 122.0 / 255.0, 120.0 / 255.0, 0.0)
                                .unwrap(),
                        ),
                    ];
                    if let Some(grad) = RadialGradient::new(
                        Point::from_xy(bx, by),
                        Point::from_xy(bx, by),
                        2.7,
                        stops,
                        SpreadMode::Pad,
                        Transform::identity(),
                    ) {
                        paint.shader = grad;
                        pix.fill_path(&ep, &paint, FillRule::Winding, tf, Some(fur_mask));
                    }
                }
            }
        }

        // 2. Live 3D Depth-Occluded CONTINUOUS 5-Channel Expressive Eyes
        let eye_open = pose.eye_open;
        let eye_happy = pose.eye_happy;
        let eye_dizzy = pose.eye_dizzy;
        let eye_squint = pose.eye_squint;
        let pupil_scale = pose.pupil_scale;

        for side in [-1.0f64, 1.0] {
            let az = side * az_base + pose.gaze_x * 1.15;
            let el = el_base + pose.gaze_y * 1.1;
            let ex_local = az.sin() * el.cos() * p.head_radius_x;
            let ey_local = el.sin() * p.head_radius_y - p.head_radius_y * 0.08;
            let ez_local = az.cos() * el.cos() * p.head_radius_z;

            let eye_proj = rig.project_head_local(ex_local, ey_local, ez_local);
            if eye_proj.normal_depth <= 0.04 {
                continue;
            }
            if !head_only
                && self
                    .sdf
                    .is_occluded(eye_proj.pt.sx, eye_proj.pt.sy, eye_proj.pt.depth, face_exclude, 1.2)
            {
                continue;
            }

            let foreshorten = (eye_proj.normal_depth * 1.24).clamp(0.54, 1.0) as f32;
            let ex = eye_proj.pt.sx as f32;
            let ey = eye_proj.pt.sy as f32;
            let er = p.eye_radius as f32;

            if eye_dizzy > 0.35 {
                let alpha = ((eye_dizzy - 0.2) * 1.4).min(1.0) as f32;
                let paint = solid_paint(parse_hex_color(species.lid_color, Some(alpha)));
                let stroke = round_stroke(1.3);
                if let Some(sp) = build_spiral_eye_path(
                    ex,
                    ey,
                    er * 0.96,
                    (pose.dizzy_phase * side) as f32,
                    foreshorten,
                ) {
                    pix.stroke_path(&sp, &paint, &stroke, tf, Some(fur_mask));
                }
            } else if eye_happy > 0.42 {
                let h_amt = ((eye_happy - 0.35) / 0.65).min(1.0) as f32;
                let paint = solid_paint(parse_hex_color(species.lid_color, None));
                let stroke = round_stroke(1.62);
                let hw = er * 0.84 * foreshorten;
                let arch_lift = er * (0.28 + 0.56 * h_amt);
                let mut pb = PathBuilder::new();
                pb.move_to(ex - hw, ey + er * 0.22);
                pb.quad_to(ex, ey + er * 0.22 - arch_lift, ex + hw, ey + er * 0.22);
                if let Some(ap) = pb.finish() {
                    pix.stroke_path(&ap, &paint, &stroke, tf, Some(fur_mask));
                }
            } else if eye_open <= 0.16 {
                let paint = solid_paint(parse_hex_color(species.lid_color, None));
                let stroke = round_stroke(1.5);
                let hw = er * 0.82 * foreshorten;
                let droop = er * (0.22 + 0.44 * (eye_squint as f32));
                let cy = ey + er * 0.16;
                let mut pb = PathBuilder::new();
                pb.move_to(ex - hw, cy - droop * 0.25);
                pb.quad_to(ex, cy + droop, ex + hw, cy - droop * 0.25);
                if let Some(ap) = pb.finish() {
                    pix.stroke_path(&ap, &paint, &stroke, tf, Some(fur_mask));
                }
            } else {
                let open_scale = (eye_open * (1.0 - eye_happy * 0.55)).clamp(0.18, 1.18) as f32;
                let rx = er * foreshorten * (1.0 + (open_scale - 1.0) * 0.18);
                let ry = er * 1.12 * open_scale;
                let droop_y = (1.0 - open_scale.min(1.0)) * er * 0.28;
                let cy = ey + droop_y;

                if is_flagship_orange {
                    // Cream outer sclera halo (filled slightly larger under opaque espresso eye — avoids expensive PathStroker!)
                    if let Some(ring_p) =
                        build_ellipse_path(ex, cy, rx * 1.04 + 0.625, ry * 1.04 + 0.625, 0.0)
                    {
                        let ring_paint = solid_paint(parse_hex_color(eye_ring_hex, None));
                        pix.fill_path(&ring_p, &ring_paint, FillRule::Winding, tf, Some(fur_mask));
                    }
                    // Dark espresso eye fill + strict interior iris/pupil/catchlight sub-clip!
                    if let Some(eye_p) = build_ellipse_path(ex, cy, rx, ry, 0.0) {
                        let bg_paint = solid_paint(parse_hex_color("#210E05", None));
                        pix.fill_path(&eye_p, &bg_paint, FillRule::Winding, tf, Some(fur_mask));

                        let sub_bbox = build_intersected_sub_mask(sub_mask, fur_mask, &eye_p, tf);

                        // Luminous amber radial iris gradient matching Canvas2D `createRadialGradient(ex, cy+0.72*ry, 0.25, ex, cy+0.45*ry, grad_r)`:
                        // project focal origin along cone axis so `r=0.25` lies exactly at `(ex, cy+0.72*ry)` (P2 visual precision!).
                        let mut iris_paint = Paint::default();
                        iris_paint.anti_alias = true;
                        let grad_r = (ry * 0.92).max(0.5);
                        let r0 = 0.25_f32.min(grad_r * 0.9);
                        let inner_frac = (r0 / grad_r).clamp(0.0, 0.95);
                        let map_t = |t: f32| inner_frac + t * (1.0 - inner_frac);
                        let y0_c = cy + ry * 0.72;
                        let y1_c = cy + ry * 0.45;
                        let focal_y = if (grad_r - r0) > 1e-4 {
                            y0_c - (y1_c - y0_c) * (r0 / (grad_r - r0))
                        } else {
                            y0_c
                        };
                        let gold = parse_hex_color("#FDE07D", None);
                        let stops = vec![
                            GradientStop::new(0.0, gold),
                            GradientStop::new(map_t(0.0), gold),
                            GradientStop::new(map_t(0.45), parse_hex_color("#E49729", None)),
                            GradientStop::new(map_t(0.8), parse_hex_color("#6B340E", None)),
                            GradientStop::new(
                                1.0,
                                Color::from_rgba(33.0 / 255.0, 14.0 / 255.0, 5.0 / 255.0, 0.0).unwrap(),
                            ),
                        ];
                        if let Some(grad) = RadialGradient::new(
                            Point::from_xy(ex, focal_y),
                            Point::from_xy(ex, y1_c),
                            grad_r,
                            stops,
                            SpreadMode::Pad,
                            Transform::identity(),
                        ) {
                            iris_paint.shader = grad;
                            if let Some(ip) =
                                build_ellipse_path(ex, cy + ry * 0.36, rx * 0.88, ry * 0.76, 0.0)
                            {
                                pix.fill_path(&ip, &iris_paint, FillRule::Winding, tf, Some(sub_mask));
                            }
                        }

                        // Dilating dark pupil
                        let gx = (pose.gaze_x * 1.5).clamp(-0.55, 0.55) as f32;
                        let gy = (-pose.gaze_y * 1.3).clamp(-0.45, 0.45) as f32;
                        let p_scale = pupil_scale.clamp(0.8, 1.26) as f32;
                        if let Some(pp) = build_ellipse_path(
                            ex + gx,
                            cy - ry * 0.08 + gy,
                            rx * 0.54 * p_scale,
                            ry * 0.56 * p_scale,
                            0.0,
                        ) {
                            let pup_paint = solid_paint(parse_hex_color("#120602", None));
                            pix.fill_path(&pp, &pup_paint, FillRule::Winding, tf, Some(sub_mask));
                        }

                        // Crisp twin specular catchlights
                        if open_scale > 0.38 {
                            if let Some(hl1) = build_ellipse_path(
                                ex - rx * 0.3,
                                cy - ry * 0.32,
                                (rx * 0.33).max(0.5),
                                (ry * 0.28).max(0.35),
                                -0.35,
                            ) {
                                let wp = solid_paint(Color::WHITE);
                                pix.fill_path(&hl1, &wp, FillRule::Winding, tf, Some(sub_mask));
                            }
                            if let Some(hl2) = build_circle_path(
                                ex + rx * 0.3,
                                cy + ry * 0.3,
                                (rx * 0.14).max(0.32),
                            ) {
                                let wp2 = solid_paint(
                                    Color::from_rgba(1.0, 252.0 / 255.0, 240.0 / 255.0, 0.88)
                                        .unwrap(),
                                );
                                pix.fill_path(&hl2, &wp2, FillRule::Winding, tf, Some(sub_mask));
                            }
                        }
                        clear_mask_bbox(sub_mask, sub_bbox);
                    }
                    // Delicate upper lash rim
                    if let Some(lash) = build_elliptical_arc_path(
                        ex,
                        cy - 0.1,
                        rx * 1.03,
                        ry * 1.02,
                        PI32 * 1.1,
                        PI32 * 1.9,
                    ) {
                        let lash_paint = solid_paint(parse_hex_color("#3E1906", None));
                        let lash_stroke = round_stroke(0.95);
                        pix.stroke_path(&lash, &lash_paint, &lash_stroke, tf, Some(fur_mask));
                    }
                } else {
                    // Iconic Black Cat / solid species golden-ring eyes
                    if let Some(eye_p) = build_ellipse_path(ex, cy, rx, ry, 0.0) {
                        if let Some(pup_hex) = species.pupil_color {
                            let pp = solid_paint(parse_hex_color(pup_hex, None));
                            pix.fill_path(&eye_p, &pp, FillRule::Winding, tf, Some(fur_mask));
                        }
                        let rim_w = if species.pupil_color.is_some() {
                            1.45
                        } else {
                            (1.82 - (pupil_scale - 1.0) * 0.85).clamp(1.42, 1.9) as f32
                        };
                        let rp = solid_paint(parse_hex_color(eye_ring_hex, None));
                        let rs = round_stroke(rim_w);
                        pix.stroke_path(&eye_p, &rp, &rs, tf, Some(fur_mask));
                    }

                    if species.pupil_color.is_none() && open_scale < 0.78 && eye_squint > 0.15 {
                        let lid_cut = (0.78 - open_scale) * 1.4;
                        if let Some(drape) = build_ellipse_path(
                            ex,
                            cy - ry * (1.05 - lid_cut * 0.35),
                            rx * 1.18,
                            ry * 0.65,
                            0.0,
                        ) {
                            let dp = solid_paint(parse_hex_color(primary_hex, None));
                            pix.fill_path(&drape, &dp, FillRule::Winding, tf, Some(fur_mask));
                        }
                        let mut pb = PathBuilder::new();
                        pb.move_to(ex - rx * 0.92, cy - ry * 0.2);
                        pb.quad_to(
                            ex,
                            cy - ry * (0.45 - lid_cut * 0.25),
                            ex + rx * 0.92,
                            cy - ry * 0.2,
                        );
                        if let Some(lp) = pb.finish() {
                            let rp = solid_paint(parse_hex_color(eye_ring_hex, None));
                            let rs = round_stroke(1.35);
                            pix.stroke_path(&lp, &rp, &rs, tf, Some(fur_mask));
                        }
                    }
                }
            }
        }

        // 3. Cute 3D Nose
        if let Some(nose_hex) = species.nose_color {
            let nose_proj = rig.project_head_local(
                0.0,
                -p.head_radius_y * if is_flagship_orange { 0.21 } else { 0.26 },
                p.head_radius_z * (0.95 + p.snout_protrusion * 0.36),
            );
            if nose_proj.normal_depth > 0.08
                && (head_only
                    || !self.sdf.is_occluded(
                        nose_proj.pt.sx,
                        nose_proj.pt.sy,
                        nose_proj.pt.depth,
                        face_exclude,
                        1.2,
                    ))
            {
                if is_flagship_orange {
                    let n_vis = (nose_proj.normal_depth * 1.2).clamp(0.55, 1.0) as f32;
                    let nx = nose_proj.pt.sx as f32;
                    let ny = nose_proj.pt.sy as f32;
                    let mut pb = PathBuilder::new();
                    pb.move_to(nx - 1.5 * n_vis, ny - 0.62);
                    pb.quad_to(nx, ny - 1.1, nx + 1.5 * n_vis, ny - 0.62);
                    pb.quad_to(nx + 0.52 * n_vis, ny + 0.85, nx, ny + 0.9);
                    pb.quad_to(nx - 0.52 * n_vis, ny + 0.85, nx - 1.5 * n_vis, ny - 0.62);
                    pb.close();
                    if let Some(np) = pb.finish() {
                        let fill = solid_paint(parse_hex_color(nose_hex, None));
                        let stroke_p = solid_paint(parse_hex_color("#6E281F", None));
                        let st = round_stroke(0.58);
                        pix.fill_path(&np, &fill, FillRule::Winding, tf, Some(fur_mask));
                        pix.stroke_path(&np, &stroke_p, &st, tf, Some(fur_mask));
                    }
                } else if let Some(ep) =
                    build_ellipse_path(nose_proj.pt.sx as f32, nose_proj.pt.sy as f32, 1.5, 1.1, 0.0)
                {
                    let fill = solid_paint(parse_hex_color(nose_hex, None));
                    pix.fill_path(&ep, &fill, FillRule::Winding, tf, Some(fur_mask));
                }
            }
        }

        // 4. Dainty `:3` Kitten Smile OR Open Pink-Tongued Fang Mouth
        let mouth_proj = rig.project_head_local(
            0.0,
            -p.head_radius_y * if is_flagship_orange { 0.35 } else { 0.38 },
            p.head_radius_z * 0.95,
        );
        let mouth_visible = mouth_proj.normal_depth > 0.08
            && (head_only
                || !self.sdf.is_occluded(
                    mouth_proj.pt.sx,
                    mouth_proj.pt.sy,
                    mouth_proj.pt.depth,
                    face_exclude,
                    1.2,
                ));

        if pose.mouth_open > 0.03 && mouth_visible {
            let mx = mouth_proj.pt.sx as f32;
            let my = mouth_proj.pt.sy as f32;
            let mw = (2.3 + pose.mouth_open * 1.4) as f32;
            let mh = (1.3 + pose.mouth_open * 2.6) as f32;

            if let Some(mp) = build_ellipse_path(mx, my, mw, mh, 0.0) {
                let interior = solid_paint(parse_hex_color(species.mouth_interior, None));
                pix.fill_path(&mp, &interior, FillRule::Winding, tf, Some(fur_mask));

                let sub_bbox = build_intersected_sub_mask(sub_mask, fur_mask, &mp, tf);

                if let Some(tongue) =
                    build_ellipse_path(mx, my + mh * 0.52, mw * 0.68, mh * 0.58, 0.0)
                {
                    let tp = solid_paint(parse_hex_color("#F2878C", None));
                    pix.fill_path(&tongue, &tp, FillRule::Winding, tf, Some(sub_mask));
                }

                if pose.mouth_open > 0.35 {
                    let wp = solid_paint(Color::WHITE);
                    for side in [-1.0f32, 1.0] {
                        let fx = mx + side * mw * 0.45;
                        let fy = my - mh * 0.85;
                        let mut pb = PathBuilder::new();
                        pb.move_to(fx - 0.85, fy);
                        pb.line_to(fx + 0.85, fy);
                        pb.line_to(fx, fy + 1.6);
                        pb.close();
                        if let Some(fp) = pb.finish() {
                            pix.fill_path(&fp, &wp, FillRule::Winding, tf, Some(sub_mask));
                        }
                    }
                }
                clear_mask_bbox(sub_mask, sub_bbox);
            }
        } else if is_flagship_orange && mouth_visible {
            let m_vis = (mouth_proj.normal_depth * 1.16).clamp(0.48, 1.0) as f32;
            let mx = mouth_proj.pt.sx as f32;
            let my = mouth_proj.pt.sy as f32;
            let paint = solid_paint(parse_hex_color("#552309", None));
            let stroke = round_stroke(0.85);
            let mut pb = PathBuilder::new();
            pb.move_to(mx, my - 1.05);
            pb.line_to(mx, my - 0.15);
            pb.move_to(mx - 2.4 * m_vis, my - 0.25);
            pb.quad_to(mx - 1.2 * m_vis, my + 1.35, mx, my - 0.15);
            pb.quad_to(mx + 1.2 * m_vis, my + 1.35, mx + 2.4 * m_vis, my - 0.25);
            if let Some(sp) = pb.finish() {
                pix.stroke_path(&sp, &paint, &stroke, tf, Some(fur_mask));
            }
        }
    }
}

/// Computes a safe, overflow-free clamped physical pixel bounding box `(x0, y0, x1, y1)` for a path
/// under `tf` with ±3 physical pixel padding (P2-04: safe even for extreme/non-finite coords!).
fn transformed_path_bbox(
    path: &Path,
    tf: Transform,
    w: usize,
    h: usize,
) -> (usize, usize, usize, usize) {
    let b = path.bounds();
    let corners = [
        Point::from_xy(b.left(), b.top()),
        Point::from_xy(b.right(), b.top()),
        Point::from_xy(b.left(), b.bottom()),
        Point::from_xy(b.right(), b.bottom()),
    ];
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for mut pt in corners {
        tf.map_point(&mut pt);
        if !pt.x.is_finite() || !pt.y.is_finite() {
            return (0, 0, w, h);
        }
        min_x = min_x.min(pt.x as f64);
        min_y = min_y.min(pt.y as f64);
        max_x = max_x.max(pt.x as f64);
        max_y = max_y.max(pt.y as f64);
    }
    if !min_x.is_finite() || max_x < 0.0 || max_y < 0.0 || min_x >= (w as f64) || min_y >= (h as f64) {
        return (0, 0, 0, 0);
    }
    let x0 = ((min_x.floor() - 3.0).clamp(0.0, w as f64)) as usize;
    let y0 = ((min_y.floor() - 3.0).clamp(0.0, h as f64)) as usize;
    let x1 = ((max_x.ceil() + 3.0).clamp(0.0, w as f64)) as usize;
    let y1 = ((max_y.ceil() + 3.0).clamp(0.0, h as f64)) as usize;
    (x0.min(x1), y0.min(y1), x1, y1)
}

/// Fills an already-zeroed `sub_mask` with `path` under `tf`, intersects it pixelwise with
/// `parent_mask` within the tight path bounding box, and returns `(x0, y0, x1, y1)` so caller can
/// clear ONLY that tiny bbox afterwards (overflow-safe, P2-04!).
fn build_intersected_sub_mask(
    sub_mask: &mut Mask,
    parent_mask: &Mask,
    path: &Path,
    tf: Transform,
) -> (usize, usize, usize, usize) {
    sub_mask.fill_path(path, FillRule::Winding, true, tf);
    let w = sub_mask.width() as usize;
    let h = sub_mask.height() as usize;
    let (x0, y0, x1, y1) = transformed_path_bbox(path, tf, w, h);
    let p_data = parent_mask.data();
    let s_data = sub_mask.data_mut();
    for y in y0..y1 {
        let row = y * w;
        for x in x0..x1 {
            let idx = row + x;
            let sa = s_data[idx] as u16;
            if sa > 0 {
                s_data[idx] = ((sa * (p_data[idx] as u16)) / 255) as u8;
            }
        }
    }
    (x0, y0, x1, y1)
}

fn clear_mask_bbox(mask: &mut Mask, bbox: (usize, usize, usize, usize)) {
    let (x0, y0, x1, y1) = bbox;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let w = mask.width() as usize;
    let h = mask.height() as usize;
    let x1 = x1.min(w);
    let y1 = y1.min(h);
    let x0 = x0.min(x1);
    let y0 = y0.min(y1);
    let data = mask.data_mut();
    for y in y0..y1 {
        let row = y * w;
        data[row + x0..row + x1].fill(0);
    }
}

fn collect_analytical_ground_shadow_dots(
    dots: &mut Vec<(f64, f64, f64)>,
    pose: &RigPose3D,
    rig: &ProjectedRig,
    species: &SpeciesProfile,
) {
    let p = species.proportions;
    let mut add_part = |v: Vec3, radius: f64| {
        let ground_pt = rig.project_ground(v);
        let elev = (v.y + pose.jump_elevation).max(0.0);
        let shift = 5.2 * (1.0 - (-elev / 20.0).exp());
        let shrink = (1.0 - elev * 0.01).max(0.62);
        dots.push((
            ground_pt.sx + shift * 0.34,
            ground_pt.sy + shift * 0.14 + 0.8,
            radius * shrink,
        ));
    };

    add_part(pose.hip, p.hip_radius * 1.06);
    add_part(pose.spine, (p.hip_radius + p.chest_radius) * 0.56);
    add_part(pose.chest, p.chest_radius * 1.06);
    add_part(pose.head, p.head_radius_x * 0.72);
    for paw in [
        pose.leg_fl.paw,
        pose.leg_fr.paw,
        pose.leg_bl.paw,
        pose.leg_br.paw,
    ] {
        if paw.y <= 7.5 {
            add_part(paw, p.limb_radius * 1.12);
        }
    }
    if pose.tail.len() >= 10 {
        for idx in [2usize, 4, 6, 8, 10] {
            let seg = pose.tail[idx];
            if seg.y <= 5.5 {
                add_part(
                    seg,
                    p.tail_base_radius * (1.15 - (idx as f64 / pose.tail.len() as f64) * 0.35),
                );
            }
        }
    }
}

fn composite_solid_fur_from_mask(
    pix: &mut Pixmap,
    mask: &Mask,
    bbox: (usize, usize, usize, usize),
    color: Color,
) {
    let (x0, y0, x1, y1) = bbox;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let w = pix.width() as usize;
    let sr_f = color.red();
    let sg_f = color.green();
    let sb_f = color.blue();
    let sa_f = color.alpha();
    let pr = (sr_f * sa_f * 255.0 + 0.5) as u8;
    let pg = (sg_f * sa_f * 255.0 + 0.5) as u8;
    let pb = (sb_f * sa_f * 255.0 + 0.5) as u8;
    let pa = (sa_f * 255.0 + 0.5) as u8;
    let m_data = mask.data();
    let p_data = pix.data_mut();

    for y in y0..y1 {
        let row_m = y * w;
        let row_p = row_m * 4;
        for x in x0..x1 {
            let cov = m_data[row_m + x];
            if cov == 0 {
                continue;
            }
            let off = row_p + x * 4;
            if cov == 255 && pa == 255 {
                p_data[off] = pr;
                p_data[off + 1] = pg;
                p_data[off + 2] = pb;
                p_data[off + 3] = 255;
            } else {
                let c = cov as u16;
                let sa = ((pa as u16 * c + 127) / 255) as u16;
                let sr = ((pr as u16 * c + 127) / 255) as u16;
                let sg = ((pg as u16 * c + 127) / 255) as u16;
                let sb = ((pb as u16 * c + 127) / 255) as u16;
                let inv = 255 - sa;
                p_data[off] = (sr + (p_data[off] as u16 * inv + 127) / 255).min(255) as u8;
                p_data[off + 1] = (sg + (p_data[off + 1] as u16 * inv + 127) / 255).min(255) as u8;
                p_data[off + 2] = (sb + (p_data[off + 2] as u16 * inv + 127) / 255).min(255) as u8;
                p_data[off + 3] = (sa + (p_data[off + 3] as u16 * inv + 127) / 255).min(255) as u8;
            }
        }
    }
}

fn composite_vertical_orange_fur_from_mask(
    pix: &mut Pixmap,
    mask: &Mask,
    bbox: (usize, usize, usize, usize),
    tf: Transform,
    top_y: f32,
    bot_y: f32,
) {
    let (x0, y0, x1, y1) = bbox;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let w = pix.width() as usize;
    let inv_sy = if tf.sy.abs() > 1e-6 { 1.0 / tf.sy } else { 1.0 };
    let span = (bot_y - top_y).max(1e-4);
    let m_data = mask.data();
    let p_data = pix.data_mut();

    // Stops: 0.0 -> #F8A84D (248,168,77), 0.54 -> #F08E34 (240,142,52), 1.0 -> #D9721E (217,114,30)
    for y in y0..y1 {
        let ly = ((y as f32 + 0.5) - tf.ty) * inv_sy;
        let t = ((ly - top_y) / span).clamp(0.0, 1.0);
        let (pr, pg, pb) = if t <= 0.54 {
            let u = t / 0.54;
            (
                (248.0 + (240.0 - 248.0) * u + 0.5) as u8,
                (168.0 + (142.0 - 168.0) * u + 0.5) as u8,
                (77.0 + (52.0 - 77.0) * u + 0.5) as u8,
            )
        } else {
            let u = (t - 0.54) / 0.46;
            (
                (240.0 + (217.0 - 240.0) * u + 0.5) as u8,
                (142.0 + (114.0 - 142.0) * u + 0.5) as u8,
                (52.0 + (30.0 - 52.0) * u + 0.5) as u8,
            )
        };
        let row_m = y * w;
        let row_p = row_m * 4;
        for x in x0..x1 {
            let cov = m_data[row_m + x];
            if cov == 0 {
                continue;
            }
            let off = row_p + x * 4;
            if cov == 255 {
                p_data[off] = pr;
                p_data[off + 1] = pg;
                p_data[off + 2] = pb;
                p_data[off + 3] = 255;
            } else {
                let c = cov as u16;
                let sr = ((pr as u16 * c + 127) / 255) as u16;
                let sg = ((pg as u16 * c + 127) / 255) as u16;
                let sb = ((pb as u16 * c + 127) / 255) as u16;
                let inv = 255 - c;
                p_data[off] = (sr + (p_data[off] as u16 * inv + 127) / 255).min(255) as u8;
                p_data[off + 1] = (sg + (p_data[off + 1] as u16 * inv + 127) / 255).min(255) as u8;
                p_data[off + 2] = (sb + (p_data[off + 2] as u16 * inv + 127) / 255).min(255) as u8;
                p_data[off + 3] = (c + (p_data[off + 3] as u16 * inv + 127) / 255).min(255) as u8;
            }
        }
    }
}

fn draw_analytical_ground_shadow_from_dots(
    pix: &mut Pixmap,
    tf: Transform,
    pose: &RigPose3D,
    dots: &[(f64, f64, f64)],
    scale: f64,
) {
    if dots.is_empty() || tf.sx.abs() <= 1e-6 || tf.sy.abs() <= 1e-6 {
        return;
    }
    let jump_fade = (1.0 - 0.018 * pose.jump_elevation).max(0.3);
    let passes = if scale < 0.85 { 6usize } else { 8usize };
    let per_pass_alpha = (0.155 * jump_fade) / (passes as f64);

    // Closed-form multi-pass analytical ellipse-union shadow (0 heap allocations, ~10x faster than
    // 8× tiny-skia cubic-Bezier fill_path passes, strictly enclosed inside `tight_bounds`!).
    let mut pass_expands = [0.0f64; 8];
    let denom = (passes - 1).max(1) as f64;
    for i in 0..passes {
        pass_expands[i] = -2.0 + ((i as f64) / denom) * 5.4;
    }
    let max_expand = pass_expands[passes - 1]; // +3.4

    let mut min_lx = f64::INFINITY;
    let mut min_ly = f64::INFINITY;
    let mut max_lx = f64::NEG_INFINITY;
    let mut max_ly = f64::NEG_INFINITY;
    for &(dx, dy, dr) in dots {
        let rx = (dr + max_expand).max(1.5);
        let ry = (rx * SHADOW_SIN_22).max(1.0);
        min_lx = min_lx.min(dx - rx);
        max_lx = max_lx.max(dx + rx);
        min_ly = min_ly.min(dy - ry);
        max_ly = max_ly.max(dy + ry);
    }
    if !min_lx.is_finite() {
        return;
    }

    let pw = pix.width() as usize;
    let ph = pix.height() as usize;
    let sx = tf.sx as f64;
    let sy = tf.sy as f64;
    let tx = tf.tx as f64;
    let ty = tf.ty as f64;
    let x0 = ((min_lx * sx + tx).floor() - 1.0).clamp(0.0, pw as f64) as usize;
    let x1 = ((max_lx * sx + tx).ceil() + 1.0).clamp(0.0, pw as f64) as usize;
    let y0 = ((min_ly * sy + ty).floor() - 1.0).clamp(0.0, ph as f64) as usize;
    let y1 = ((max_ly * sy + ty).ceil() + 1.0).clamp(0.0, ph as f64) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let inv_sx = 1.0 / sx;
    let inv_sy = 1.0 / sy;
    let inv_sin22 = 1.0 / SHADOW_SIN_22;
    let aa_local = inv_sx.abs().max(inv_sy.abs()).max(1e-4);
    let inv_aa = 1.0 / aa_local;
    let half_aa = aa_local * 0.5;
    // Any dot with `dr >= 1.0 / SHADOW_SIN_22 + 2.0` (~4.6695) never hits the `rx >= 1.5` or
    // `ry >= 1.0` per-pass radius clamps on any pass `p in 0..passes`. Smaller dots use precomputed
    // stack-resident per-pass inverse-radii tables with zero-sqrt interior/exterior fast-paths (`P2-R2-01`)!
    const CLAMP_FREE_MIN_RADIUS: f64 = 4.68;

    #[derive(Clone, Copy)]
    struct DotCache {
        dx: f64,
        dy: f64,
        dr: f64,
        max_rx_aa: f64,
        max_ry_aa: f64,
        clamp_free: bool,
        inv_rx2: [f64; 8],
        inv_ry2: [f64; 8],
        inner_full_r2: [f64; 8],
        outer_cull_r2: [f64; 8],
    }

    let n_dots = dots.len().min(32);
    let mut cache = [DotCache {
        dx: 0.0,
        dy: 0.0,
        dr: 0.0,
        max_rx_aa: 0.0,
        max_ry_aa: 0.0,
        clamp_free: true,
        inv_rx2: [0.0; 8],
        inv_ry2: [0.0; 8],
        inner_full_r2: [0.0; 8],
        outer_cull_r2: [0.0; 8],
    }; 32];

    for (idx, &(dx, dy, dr)) in dots.iter().take(n_dots).enumerate() {
        let max_rx = (dr + max_expand).max(1.5);
        let max_ry = (max_rx * SHADOW_SIN_22).max(1.0);
        let clamp_free = dr >= CLAMP_FREE_MIN_RADIUS;
        let mut dc = DotCache {
            dx,
            dy,
            dr,
            max_rx_aa: max_rx + aa_local,
            max_ry_aa: max_ry + aa_local,
            clamp_free,
            inv_rx2: [0.0; 8],
            inv_ry2: [0.0; 8],
            inner_full_r2: [0.0; 8],
            outer_cull_r2: [0.0; 8],
        };
        if !clamp_free {
            for p in 0..passes {
                let rx_p = (dr + pass_expands[p]).max(1.5);
                let ry_p = (rx_p * SHADOW_SIN_22).max(1.0);
                let irx = 1.0 / rx_p;
                let iry = 1.0 / ry_p;
                dc.inv_rx2[p] = irx * irx;
                dc.inv_ry2[p] = iry * iry;
                // Safe conservative bounds on normalized radius `norm = sqrt(x^2/rx^2 + y^2/ry^2)`
                // since `min_radius = ry_p <= rx_p`:
                // - If `norm <= 1 - half_aa / ry_p`, pixel is strictly inside with full coverage (0 sqrts!).
                // - If `norm >= 1 + half_aa / ry_p`, pixel is strictly outside with 0 coverage (0 sqrts!).
                let margin = half_aa * iry;
                let inner = (1.0 - margin).max(0.0);
                let outer = 1.0 + margin;
                dc.inner_full_r2[p] = inner * inner;
                dc.outer_cull_r2[p] = outer * outer;
            }
        }
        cache[idx] = dc;
    }

    // Precompute exact fully-covered 8-pass alpha byte for instant interior fast-path
    let mut full_a = 0.0f64;
    for _ in 0..passes {
        full_a += (1.0 - full_a) * per_pass_alpha;
    }
    let full_sa = (full_a * 255.0 + 0.5).clamp(0.0, 255.0) as u16;
    let data = pix.data_mut();

    for py in y0..y1 {
        let ly = ((py as f64) + 0.5 - ty) * inv_sy;
        let row_off = py * pw * 4;
        for px in x0..x1 {
            let lx = ((px as f64) + 0.5 - tx) * inv_sx;
            let mut min_pass_sd = [f64::INFINITY; 8];
            let mut any_hit = false;
            let mut all_full = false;
            for dc in &cache[..n_dots] {
                let ddx = lx - dc.dx;
                if ddx.abs() > dc.max_rx_aa {
                    continue;
                }
                let ddy = ly - dc.dy;
                if ddy.abs() > dc.max_ry_aa {
                    continue;
                }
                if dc.clamp_free {
                    let sy_scaled = ddy * inv_sin22;
                    let base_sd = (ddx * ddx + sy_scaled * sy_scaled).sqrt() - dc.dr;
                    if base_sd >= max_expand + half_aa {
                        continue;
                    }
                    any_hit = true;
                    if base_sd <= pass_expands[0] - half_aa {
                        all_full = true;
                        break;
                    }
                    for p in 0..passes {
                        let sd_p = base_sd - pass_expands[p];
                        if sd_p < min_pass_sd[p] {
                            min_pass_sd[p] = sd_p;
                        }
                    }
                } else {
                    let ddx2 = ddx * ddx;
                    let ddy2 = ddy * ddy;
                    let last = passes - 1;
                    let r2_outer = ddx2 * dc.inv_rx2[last] + ddy2 * dc.inv_ry2[last];
                    if r2_outer >= dc.outer_cull_r2[last] {
                        continue;
                    }
                    let r2_inner = ddx2 * dc.inv_rx2[0] + ddy2 * dc.inv_ry2[0];
                    if r2_inner <= dc.inner_full_r2[0] {
                        any_hit = true;
                        all_full = true;
                        break;
                    }
                    any_hit = true;
                    for p in 0..passes {
                        if min_pass_sd[p] <= -half_aa {
                            continue;
                        }
                        let r2 = if p == 0 {
                            r2_inner
                        } else if p == last {
                            r2_outer
                        } else {
                            ddx2 * dc.inv_rx2[p] + ddy2 * dc.inv_ry2[p]
                        };
                        if r2 >= dc.outer_cull_r2[p] {
                            continue;
                        }
                        if r2 <= dc.inner_full_r2[p] {
                            min_pass_sd[p] = -1e6;
                            continue;
                        }
                        // Thin 1-pixel AA rim only: exact clamped-ellipse gradient distance
                        let norm = r2.sqrt();
                        let gx = ddx * dc.inv_rx2[p];
                        let gy = ddy * dc.inv_ry2[p];
                        let grad_len = (gx * gx + gy * gy).sqrt().max(1e-9);
                        let sd_p = (norm - 1.0) * (norm / grad_len);
                        if sd_p < min_pass_sd[p] {
                            min_pass_sd[p] = sd_p;
                        }
                    }
                }
            }
            if !any_hit {
                continue;
            }
            let sa = if all_full {
                full_sa
            } else {
                let mut a = 0.0f64;
                for p in 0..passes {
                    let sd_p = min_pass_sd[p];
                    if sd_p < half_aa {
                        let cov = (-sd_p * inv_aa + 0.5).clamp(0.0, 1.0);
                        let pa = per_pass_alpha * cov;
                        a += (1.0 - a) * pa;
                    }
                }
                (a * 255.0 + 0.5).clamp(0.0, 255.0) as u16
            };
            if sa == 0 {
                continue;
            }
            let off = row_off + px * 4;
            if data[off + 3] == 0 {
                data[off + 3] = sa as u8;
            } else {
                let inv = 255 - sa;
                data[off] = ((data[off] as u16 * inv + 127) / 255) as u8;
                data[off + 1] = ((data[off + 1] as u16 * inv + 127) / 255) as u8;
                data[off + 2] = ((data[off + 2] as u16 * inv + 127) / 255) as u8;
                data[off + 3] = (sa + (data[off + 3] as u16 * inv + 127) / 255).min(255) as u8;
            }
        }
    }
}

fn draw_forehead_spinner(
    pix: &mut Pixmap,
    tf: Transform,
    mask: &Mask,
    rig: &ProjectedRig,
    pose: &RigPose3D,
    species: &SpeciesProfile,
) {
    let p = species.proportions;
    let center = rig.project_head_local(0.0, p.head_radius_y * 0.56, p.head_radius_z * 0.86);
    if center.normal_depth <= 0.05 {
        return;
    }
    let [br, bg, bb] = species.spinner_base_rgb;
    let in_r = 2.3f64;
    let out_r = 5.4f64;
    let active_spoke = ((pose.spinner_phase / TAU) * 8.0) % 8.0;
    let stroke = round_stroke(1.75);
    let alpha = pose.spinner_alpha.clamp(0.0, 1.0) as f32;

    for i in 0..8 {
        let a = (i as f64) * (PI / 4.0) - PI * 0.5;
        let dist = (((active_spoke - (i as f64)) % 8.0) + 8.0) % 8.0;
        let bright = (1.0 - dist / 7.5).max(0.18).powf(0.75);
        let r = ((br as f64) + (255.0 - br as f64) * bright).round() as u8;
        let g = ((bg as f64) + (255.0 - bg as f64) * bright).round() as u8;
        let b = ((bb as f64) + (255.0 - bb as f64) * bright).round() as u8;
        let paint = solid_paint(
            Color::from_rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, alpha).unwrap(),
        );
        let mut pb = PathBuilder::new();
        pb.move_to(
            (center.pt.sx + a.cos() * in_r) as f32,
            (center.pt.sy + a.sin() * in_r) as f32,
        );
        pb.line_to(
            (center.pt.sx + a.cos() * out_r) as f32,
            (center.pt.sy + a.sin() * out_r) as f32,
        );
        if let Some(lp) = pb.finish() {
            pix.stroke_path(&lp, &paint, &stroke, tf, Some(mask));
        }
    }
}

fn draw_orbiting_stars(
    pix: &mut Pixmap,
    tf: Transform,
    rig: &ProjectedRig,
    phase: f64,
    front_half: bool,
) {
    let head_x = rig.head.sx;
    let head_y = rig.head.sy;
    let base_angle = phase * PI * 3.5;
    let paper_paint = solid_paint(parse_hex_color(STICKER_PAPER_HEX, None));
    let gold_paint = solid_paint(parse_hex_color("#EAB73C", None));
    let outline_stroke = round_stroke(1.6);

    for i in 0..3 {
        let a = base_angle + (i as f64) * (TAU / 3.0);
        let is_front = a.sin() >= 0.0;
        if is_front != front_half {
            continue;
        }
        let sx = (head_x + a.cos() * 17.5) as f32;
        let sy = (head_y - 18.5 + a.sin() * 3.8) as f32;
        if let Some(star) = build_five_point_star_path(sx, sy, 3.4) {
            pix.stroke_path(&star, &paper_paint, &outline_stroke, tf, None);
            pix.fill_path(&star, &gold_paint, FillRule::Winding, tf, None);
        }
    }
}

pub fn render_paw_impact_ticks(
    pix: &mut Pixmap,
    tf: Transform,
    points: &[(f64, f64)],
    progress: f64,
    unit_scale: f64,
) {
    if !progress.is_finite() || !unit_scale.is_finite() {
        return;
    }
    let alpha = (1.0 - progress * 0.92).max(0.0) as f32;
    if alpha <= 0.005 {
        return;
    }
    let paint = solid_paint(parse_hex_color("#181818", Some(alpha)));
    let stroke = round_stroke((1.45 * unit_scale) as f32);
    let r1 = (4.2 + progress * 4.0) * unit_scale;
    let r2 = (8.2 + progress * 6.4) * unit_scale;

    let mut pb = PathBuilder::new();
    for &(px, py) in points {
        if !px.is_finite() || !py.is_finite() {
            continue;
        }
        for i in 0..3 {
            let a = 0.25 + (i as f64) * (PI * 0.72) / 2.0;
            pb.move_to((px + a.cos() * r1) as f32, (py + a.sin() * r1 * 0.55) as f32);
            pb.line_to((px + a.cos() * r2) as f32, (py + a.sin() * r2 * 0.55) as f32);
        }
    }
    if let Some(tp) = pb.finish() {
        pix.stroke_path(&tp, &paint, &stroke, tf, None);
    }
}

/// Renders a world-space paw impact into a remote `WorldHitForeground` window buffer (RFC F3 / P1-06).
pub fn render_paw_impact_ticks_in_window(
    buf: &mut CpuFrameBuffer,
    world_hit: (f64, f64),
    progress: f64,
    unit_scale: f64,
    surface_origin: (f64, f64),
) {
    let dpr = buf.scale_factor() as f32;
    let tf = Transform::from_scale(dpr, dpr);
    let sx = world_hit.0 - surface_origin.0;
    let sy = world_hit.1 - surface_origin.1;
    render_paw_impact_ticks(buf.pixmap_mut(), tf, &[(sx, sy)], progress, unit_scale);
}

fn draw_vfx(
    pix: &mut Pixmap,
    tf: Transform,
    rig: &ProjectedRig,
    pose: &RigPose3D,
    species: &SpeciesProfile,
) {
    let head_x = rig.head.sx;
    let head_y = rig.head.sy;
    let vfx = &pose.vfx;

    if let Some(impact) = vfx.paw_impact {
        if impact.world_hit.is_none() {
            match impact.side {
                PawSide::Left => render_paw_impact_ticks(
                    pix,
                    tf,
                    &[(rig.leg_fl.paw.sx, rig.leg_fl.paw.sy)],
                    impact.progress,
                    1.0,
                ),
                PawSide::Right => render_paw_impact_ticks(
                    pix,
                    tf,
                    &[(rig.leg_fr.paw.sx, rig.leg_fr.paw.sy)],
                    impact.progress,
                    1.0,
                ),
                PawSide::Both => render_paw_impact_ticks(
                    pix,
                    tf,
                    &[
                        (rig.leg_fl.paw.sx, rig.leg_fl.paw.sy),
                        (rig.leg_fr.paw.sx, rig.leg_fr.paw.sy),
                    ],
                    impact.progress,
                    1.0,
                ),
            }
        }
    }

    if let Some(t) = vfx.purr_hearts {
        let body_x = rig.spine.sx as f32;
        let body_y = (rig.spine.sy - 2.0) as f32;
        let arc_stroke = round_stroke(1.35);
        for side in [-1, 1] {
            for k in 0..2 {
                let pulse = (t * 2.4 + (k as f64) * 0.45) % 1.0;
                let r = (13.5 + (k as f64) * 4.4 + pulse * 3.8) as f32;
                let alpha = (0.28 + (pulse * PI).sin() * 0.56) as f32;
                let paint = solid_paint(parse_hex_color("#868686", Some(alpha)));
                let (s_a, e_a) = if side < 0 {
                    (PI32 * 0.8, PI32 * 1.2)
                } else {
                    (-PI32 * 0.2, PI32 * 0.2)
                };
                if let Some(arc) = build_elliptical_arc_path(body_x, body_y, r, r, s_a, e_a) {
                    pix.stroke_path(&arc, &paint, &arc_stroke, tf, None);
                }
            }
        }

        if (0.17..=0.96).contains(&t) {
            let ht = (t - 0.17) / 0.79;
            let heart_stroke = round_stroke(1.8);
            for i in 0..3 {
                let local_t = (ht * 1.55 + (i as f64) * 0.33) % 1.0;
                let hx = (head_x + ((i as f64) - 1.0) * 10.5 + (local_t * 6.0 + i as f64).sin() * 2.2)
                    as f32;
                let hy = (head_y - (14.0 + local_t * 18.0)) as f32;
                let alpha = ((local_t * PI).sin() * 0.9) as f32;
                if alpha <= 0.01 {
                    continue;
                }
                if let Some(hp) = build_heart_path(hx, hy, 3.2) {
                    let paper = solid_paint(parse_hex_color(STICKER_PAPER_HEX, Some(alpha)));
                    let gold = solid_paint(parse_hex_color("#EAB73C", Some(alpha)));
                    pix.stroke_path(&hp, &paper, &heart_stroke, tf, None);
                    pix.fill_path(&hp, &gold, FillRule::Winding, tf, None);
                }
            }
        }
    }

    if let Some(t) = vfx.sleep_zzz {
        for i in 0..3 {
            let lt = (t + (i as f64) * 0.33) % 1.0;
            let zx = (head_x + (9.0 + lt * 14.0)) as f32;
            let zy = (head_y - (15.0 + lt * 22.0)) as f32;
            let cap_h = (7.2 + lt * 3.4) as f32;
            let alpha = (lt * PI).sin() as f32;
            if alpha <= 0.01 {
                continue;
            }
            let rot_deg = ((-0.16 + (i as f64) * 0.08) as f32).to_degrees();
            let z_tf = tf.pre_translate(zx, zy).pre_rotate(rot_deg);
            let ch = if i == 0 { "z" } else { "Z" };
            if let Some(zp) = build_vector_label_path(ch, 0.0, 0.0, cap_h) {
                let outer_paint = solid_paint(parse_hex_color(STICKER_PAPER_HEX, Some(alpha)));
                let inner_paint = solid_paint(parse_hex_color("#3A3A3A", Some(alpha)));
                pix.stroke_path(&zp, &outer_paint, &round_stroke(3.6), z_tf, None);
                pix.stroke_path(&zp, &inner_paint, &round_stroke(1.45), z_tf, None);
            }
        }
    }

    if let Some(ref sb) = vfx.speech_bubble {
        if sb.progress > 0.05 {
            let pop = (sb.progress * 1.55).min(1.0) as f32;
            let bx = (head_x - 11.0) as f32;
            let by = (head_y - 35.0) as f32;
            let mut label_buf = [0u8; 64];
            let label = format_speech_label(
                sb.custom_text.as_deref(),
                species.vocal_text,
                sb.loud,
                &mut label_buf,
            );

            let b_tf = tf.pre_translate(bx, by).pre_scale(pop, pop);
            let cap_h = 6.2f32;
            let tw = measure_vector_label(label, cap_h);
            let rx = tw * 0.5 + 8.0;
            let ry = 8.2f32;

            let white = solid_paint(Color::WHITE);
            let ink = solid_paint(parse_hex_color("#050505", None));
            let dot_stroke = round_stroke(1.5);
            for (cx, cy, cr) in [(6.5f32, ry + 2.4, 2.0f32), (9.2, ry + 5.6, 1.3)] {
                if let Some(cp) = build_circle_path(cx, cy, cr) {
                    pix.fill_path(&cp, &white, FillRule::Winding, b_tf, None);
                    pix.stroke_path(&cp, &ink, &dot_stroke, b_tf, None);
                }
            }

            let boil_frame = ((sb.progress * 11.0).floor() as i64).rem_euclid(3) as f64;
            let boil_seed = boil_frame * 1.73;
            let mut pb = PathBuilder::new();
            let segs = 24usize;
            for i in 0..=segs {
                let a = ((i as f64) / (segs as f64)) * TAU;
                let wobble = 1.0
                    + (a * 5.0 + 0.6 + boil_seed).sin() * 0.048
                    + (a * 3.0 - boil_seed).cos() * 0.032;
                let px = (a.cos() * (rx as f64) * wobble) as f32;
                let py = (a.sin() * (ry as f64) * wobble) as f32;
                if i == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            pb.close();
            if let Some(bubble) = pb.finish() {
                pix.fill_path(&bubble, &white, FillRule::Winding, b_tf, None);
                pix.stroke_path(&bubble, &ink, &round_stroke(1.6), b_tf, None);
            }

            if let Some(text_p) = build_vector_label_path(label, 0.0, 0.3, cap_h) {
                pix.stroke_path(&text_p, &ink, &round_stroke(1.35), b_tf, None);
            }
        }
    }
}

fn draw_skeleton_bones(pix: &mut Pixmap, tf: Transform, rig: &ProjectedRig) {
    let draw_seg = |pix: &mut Pixmap, a: ProjectedPoint, b: ProjectedPoint, col: &str, w: f32| {
        let mut pb = PathBuilder::new();
        pb.move_to(a.sx as f32, a.sy as f32);
        pb.line_to(b.sx as f32, b.sy as f32);
        if let Some(p) = pb.finish() {
            pix.stroke_path(&p, &solid_paint(parse_hex_color(col, None)), &round_stroke(w), tf, None);
        }
    };
    let draw_joint = |pix: &mut Pixmap, pt: ProjectedPoint, col: &str, r: f32| {
        if let Some(cp) = build_circle_path(pt.sx as f32, pt.sy as f32, r) {
            pix.fill_path(&cp, &solid_paint(Color::WHITE), FillRule::Winding, tf, None);
            pix.stroke_path(&cp, &solid_paint(parse_hex_color(col, None)), &round_stroke(1.3), tf, None);
        }
    };

    for i in 0..rig.tail.len() - 1 {
        draw_seg(pix, rig.tail[i], rig.tail[i + 1], "#B07CFF", 1.8);
    }
    for i in (1..rig.tail.len()).step_by(2) {
        draw_joint(pix, rig.tail[i], "#B07CFF", 1.8);
    }
    for (limb, col) in [
        (rig.leg_fl, "#33B5E5"),
        (rig.leg_bl, "#33B5E5"),
        (rig.leg_fr, "#FF5D73"),
        (rig.leg_br, "#FF5D73"),
    ] {
        draw_seg(pix, limb.hip, limb.knee, col, 2.0);
        draw_seg(pix, limb.knee, limb.paw, col, 2.0);
        draw_joint(pix, limb.hip, col, 2.0);
        draw_joint(pix, limb.knee, col, 2.0);
        draw_joint(pix, limb.paw, col, 2.3);
    }
    draw_seg(pix, rig.hip, rig.spine, "#EAB73C", 2.4);
    draw_seg(pix, rig.spine, rig.chest, "#EAB73C", 2.4);
    draw_seg(pix, rig.chest, rig.neck, "#EAB73C", 2.2);
    draw_seg(pix, rig.neck, rig.head, "#EAB73C", 2.2);
    draw_joint(pix, rig.hip, "#EAB73C", 2.4);
    draw_joint(pix, rig.spine, "#EAB73C", 2.4);
    draw_joint(pix, rig.chest, "#EAB73C", 2.4);
    draw_joint(pix, rig.head, "#EAB73C", 2.8);
    draw_seg(pix, rig.head, rig.ear_l_base, "#5FD38D", 1.6);
    draw_seg(pix, rig.ear_l_base, rig.ear_l_tip, "#5FD38D", 1.9);
    draw_seg(pix, rig.head, rig.ear_r_base, "#5FD38D", 1.6);
    draw_seg(pix, rig.ear_r_base, rig.ear_r_tip, "#5FD38D", 1.9);
    draw_joint(pix, rig.ear_l_tip, "#5FD38D", 2.0);
    draw_joint(pix, rig.ear_r_tip, "#5FD38D", 2.0);
}

fn render_yarn_ball_with_mask(
    pix: &mut Pixmap,
    dpr: f32,
    yarn: &YarnBallPhysics,
    origin_x: f64,
    origin_y: f64,
    scale: f64,
    reused_mask: Option<&mut Mask>,
) -> Option<(usize, usize, usize, usize)> {
    let tf = Transform::from_scale(dpr, dpr).pre_translate(-origin_x as f32, -origin_y as f32);
    let r = (yarn.radius * scale.clamp(0.82, 1.25)) as f32;
    let draw_y = (yarn.y - yarn.z) as f32;
    let yx = yarn.x as f32;
    let yy = yarn.y as f32;
    let paper = parse_hex_color(STICKER_PAPER_HEX, None);

    // 1. 6-Layer Soft Ground Shadow
    let hop_scale = (1.0 - yarn.z * 0.008).max(0.5);
    let hop_fade = (1.0 - yarn.z * 0.012).max(0.25);
    let passes = 6usize;
    let per_a = ((0.15 * hop_fade) / (passes as f64)) as f32;
    let sh_paint = solid_paint(Color::from_rgba(0.0, 0.0, 0.0, per_a).unwrap());
    for i in 0..passes {
        let t = (i as f64) / ((passes - 1) as f64);
        let ex = (-2.0 + t * 4.5) * scale;
        if let Some(ep) = build_ellipse_path(
            yx + (yarn.z * 0.25) as f32,
            yy + r * 0.78,
            ((r as f64) * 1.02 * hop_scale + ex).max(2.0) as f32,
            ((r as f64) * 0.38 * hop_scale + ex * 0.38).max(1.0) as f32,
            0.0,
        ) {
            pix.fill_path(&ep, &sh_paint, FillRule::Winding, tf, None);
        }
    }

    // 2. 15-Segment Loose Trailing Yarn String
    let mut tpb = PathBuilder::new();
    tpb.move_to(yx + r * 0.42, draw_y + r * 0.52);
    for i in 0..yarn.tail.len() - 1 {
        let cur = yarn.tail[i];
        let nxt = yarn.tail[i + 1];
        tpb.quad_to(
            cur.x as f32,
            cur.y as f32,
            ((cur.x + nxt.x) * 0.5) as f32,
            ((cur.y + nxt.y) * 0.5) as f32,
        );
    }
    let last = yarn.tail[yarn.tail.len() - 1];
    tpb.line_to(last.x as f32, last.y as f32);
    if let Some(tp) = tpb.finish() {
        pix.stroke_path(&tp, &solid_paint(paper), &round_stroke(5.4), tf, None);
        pix.stroke_path(&tp, &solid_paint(parse_hex_color("#E9B53A", None)), &round_stroke(2.4), tf, None);
    }

    // 3. White Sticker Ring + Golden Fill
    if let Some(ring) = build_circle_path(yx, draw_y, r + 3.2) {
        pix.fill_path(&ring, &solid_paint(paper), FillRule::Winding, tf, None);
    }
    let mut dirty = None;
    if let Some(ball) = build_circle_path(yx, draw_y, r) {
        pix.fill_path(&ball, &solid_paint(parse_hex_color("#E9B53A", None)), FillRule::Winding, tf, None);

        let mut owned_mask: Option<Mask>;
        let ball_mask_opt: Option<&mut Mask> = match reused_mask {
            Some(m) => Some(m),
            None => {
                owned_mask = Mask::new(pix.width(), pix.height());
                owned_mask.as_mut()
            }
        };

        if let Some(ball_mask) = ball_mask_opt {
            ball_mask.fill_path(&ball, FillRule::Winding, true, tf);
            dirty = Some(transformed_path_bbox(
                &ball,
                tf,
                ball_mask.width() as usize,
                ball_mask.height() as usize,
            ));

            let m = yarn.rot;
            let bands: [(f64, f64, f64); 6] = [
                (0.35, 0.1, -0.22),
                (0.35, 0.1, 0.12),
                (-0.55, 0.8, -0.18),
                (-0.55, 0.8, 0.18),
                (1.15, -0.4, 0.0),
                (1.15, -0.4, 0.34),
            ];
            let strand_paint = solid_paint(parse_hex_color("#B98717", None));
            let strand_stroke = round_stroke(1.65);
            let mut pb = PathBuilder::new();

            for (tilt_x, tilt_y, offset) in bands {
                let (cx, sx) = (tilt_x.cos(), tilt_x.sin());
                let (cy, sy) = (tilt_y.cos(), tilt_y.sin());
                let ring_r = (1.0 - offset * offset).max(0.05).sqrt();
                let mut drawing = false;
                let steps = 26usize;
                for i in 0..=steps {
                    let a = ((i as f64) / (steps as f64)) * TAU;
                    let ux = a.cos() * ring_r;
                    let uy = a.sin() * ring_r;
                    let uz = offset;

                    let y1 = uy * cx - uz * sx;
                    let z1 = uy * sx + uz * cx;
                    let x2 = ux * cy + z1 * sy;
                    let z2 = -ux * sy + z1 * cy;
                    let y2 = y1;

                    let wx = m[0] * x2 + m[1] * y2 + m[2] * z2;
                    let wy = m[3] * x2 + m[4] * y2 + m[5] * z2;
                    let wz = m[6] * x2 + m[7] * y2 + m[8] * z2;

                    if wz >= -0.05 {
                        let px = yx + (wx as f32) * r * 1.03;
                        let py = draw_y + (wy as f32) * r * 1.03;
                        if !drawing {
                            pb.move_to(px, py);
                            drawing = true;
                        } else {
                            pb.line_to(px, py);
                        }
                    } else {
                        drawing = false;
                    }
                }
            }
            if let Some(sp) = pb.finish() {
                pix.stroke_path(&sp, &strand_paint, &strand_stroke, tf, Some(ball_mask));
            }

            if let Some(shade_arc) =
                build_elliptical_arc_path(yx, draw_y, r - 1.2, r - 1.2, 0.05 * PI32, 0.65 * PI32)
            {
                let sh = solid_paint(
                    Color::from_rgba(155.0 / 255.0, 102.0 / 255.0, 12.0 / 255.0, 0.24).unwrap(),
                );
                pix.stroke_path(&shade_arc, &sh, &round_stroke(3.0), tf, Some(ball_mask));
            }
        }
    }
    dirty
}

/// Standalone convenience helper (prefer `StickerRenderer::render_yarn_ball_reused` in hot loops to avoid mask allocs!).
pub fn render_yarn_ball(
    pix: &mut Pixmap,
    dpr: f32,
    yarn: &YarnBallPhysics,
    origin_x: f64,
    origin_y: f64,
    scale: f64,
) {
    let _ = render_yarn_ball_with_mask(pix, dpr, yarn, origin_x, origin_y, scale, None);
}

/// Zero-allocation exact ES262 `Number.prototype.toFixed(digits)` quantization for `[0, 1]` alphas
/// (exact IEEE-754 mantissa scaling with half-away-from-zero ties: `0.5625 -> 0.563` AND
/// `0.9*(1 - 0.4425/0.5) -> 0.103`, P2-R3-02!).
#[inline]
pub fn round_to_fixed_js(val: f64, digits: usize) -> f64 {
    if !val.is_finite() || val == 0.0 || digits > 9 {
        return val;
    }
    let neg = val.is_sign_negative();
    let abs = val.abs();
    let pow10_u128 = 10u128.pow(digits as u32);
    let pow10_f64 = pow10_u128 as f64;
    // Decompose IEEE-754 f64 into exact `mantissa * 2^exp2` (zero intermediate rounding!)
    let bits = abs.to_bits();
    let exp_bits = ((bits >> 52) & 0x7ff) as i32;
    let frac_bits = bits & ((1u64 << 52) - 1);
    let (mantissa, exp2): (u64, i32) = if exp_bits == 0 {
        (frac_bits, 1 - 1023 - 52)
    } else {
        ((1u64 << 52) | frac_bits, exp_bits - 1023 - 52)
    };
    let rounded = if exp2 >= 0 {
        // Large integer value; already exact at any decimal digit count
        abs
    } else {
        let shift = (-exp2) as u32;
        if shift >= 128 {
            0.0
        } else {
            let num = (mantissa as u128) * pow10_u128;
            let mut q = num >> shift;
            let mask = (1u128 << shift) - 1;
            let rem = num & mask;
            let half = 1u128 << (shift - 1);
            // ES262 Number.prototype.toFixed rounds exact half-way ties away from zero!
            if rem >= half {
                q += 1;
            }
            (q as f64) / pow10_f64
        }
    };
    if neg { -rounded } else { rounded }
}

/// Computes exact conservative desktop-logical world bounds enclosing the projected pet silhouette,
/// die-cut outline, analytical ground shadow, speech bubble, dizzy stars, purr arcs/hearts, sleep zzz,
/// local paw impacts, and optional bones BEFORE selecting `PetWindow` placement & tier (RFC F3 / P1-R2-06!).
#[allow(clippy::too_many_arguments)]
pub fn estimate_pet_world_bounds(
    pose: &RigPose3D,
    facing_angle_rad: f64,
    species: &SpeciesProfile,
    center_x: f64,
    ground_y: f64,
    scale: f64,
    outline_width: f64,
    show_ground_shadow: bool,
    show_bones: bool,
) -> LogicalRect {
    let rig = paw_core::rig3d::project_rig_pose(pose, facing_angle_rad, 0.0, 0.0, 1.0);
    let p = species.proportions;
    let sc = if scale.is_finite() { scale.max(0.05) } else { 1.0 };
    let ow = if outline_width.is_finite() { outline_width.max(0.0) } else { 3.0 };
    let pad_sdf = ow + 4.5;

    let mut acc = BoundsAccum::new();
    let mut inc = |lx0: f64, ly0: f64, lx1: f64, ly1: f64| {
        acc.include_rect(
            center_x + lx0 * sc,
            ground_y + ly0 * sc,
            center_x + lx1 * sc,
            ground_y + ly1 * sc,
        );
    };

    // Body + skull + ears + limbs + tail envelopes
    let r_hip = p.hip_radius + pose.ball_curl * 1.8 + pad_sdf;
    let r_chest = p.chest_radius + pose.ball_curl * 1.8 + pad_sdf;
    let r_head_x = p.head_radius_x + p.snout_protrusion * 5.0 + pad_sdf;
    let r_head_y = p.head_radius_y + pad_sdf;
    let r_limb = p.limb_radius * 1.15 + pad_sdf;
    let r_ear = p.ear_base_width * 0.95 + pad_sdf;
    let r_tail = p.tail_base_radius + pad_sdf;

    inc(rig.hip.sx - r_hip, rig.hip.sy - r_hip, rig.hip.sx + r_hip, rig.hip.sy + r_hip);
    inc(rig.spine.sx - r_chest, rig.spine.sy - r_chest, rig.spine.sx + r_chest, rig.spine.sy + r_chest);
    inc(rig.chest.sx - r_chest, rig.chest.sy - r_chest, rig.chest.sx + r_chest, rig.chest.sy + r_chest);
    inc(rig.head.sx - r_head_x, rig.head.sy - r_head_y, rig.head.sx + r_head_x, rig.head.sy + r_head_y);
    for pt in [rig.ear_l_base, rig.ear_l_tip, rig.ear_r_base, rig.ear_r_tip] {
        inc(pt.sx - r_ear, pt.sy - r_ear, pt.sx + r_ear, pt.sy + r_ear);
    }
    for limb in [rig.leg_fl, rig.leg_fr, rig.leg_bl, rig.leg_br] {
        for pt in [limb.hip, limb.knee, limb.paw] {
            inc(pt.sx - r_limb, pt.sy - r_limb, pt.sx + r_limb, pt.sy + r_limb);
        }
    }
    for pt in &rig.tail {
        inc(pt.sx - r_tail, pt.sy - r_tail, pt.sx + r_tail, pt.sy + r_tail);
    }

    if show_ground_shadow {
        let mut include_shadow_part = |v: Vec3, radius: f64| {
            let ground_pt = rig.project_ground(v);
            let elev = (v.y + pose.jump_elevation).max(0.0);
            let shift = 5.2 * (1.0 - (-elev / 20.0).exp());
            let shrink = (1.0 - elev * 0.01).max(0.62);
            let dx = ground_pt.sx + shift * 0.34;
            let dy = ground_pt.sy + shift * 0.14 + 0.8;
            let max_rx = (radius * shrink + 3.4).max(1.5);
            let max_ry = (max_rx * SHADOW_SIN_22).max(1.0);
            inc(dx - max_rx, dy - max_ry, dx + max_rx, dy + max_ry);
        };
        include_shadow_part(pose.hip, p.hip_radius * 1.06);
        include_shadow_part(pose.spine, (p.hip_radius + p.chest_radius) * 0.56);
        include_shadow_part(pose.chest, p.chest_radius * 1.06);
        include_shadow_part(pose.head, p.head_radius_x * 0.72);
        for paw in [pose.leg_fl.paw, pose.leg_fr.paw, pose.leg_bl.paw, pose.leg_br.paw] {
            if paw.y <= 7.5 {
                include_shadow_part(paw, p.limb_radius * 1.12);
            }
        }
        if pose.tail.len() >= 10 {
            for idx in [2usize, 4, 6, 8, 10] {
                let seg = pose.tail[idx];
                if seg.y <= 5.5 {
                    include_shadow_part(
                        seg,
                        p.tail_base_radius * (1.15 - (idx as f64 / pose.tail.len() as f64) * 0.35),
                    );
                }
            }
        }
    }
    if let Some(phase) = pose.vfx.dizzy_stars {
        let base_angle = phase * PI * 3.5;
        for i in 0..3 {
            let a = base_angle + (i as f64) * (TAU / 3.0);
            let sx = rig.head.sx + a.cos() * 17.5;
            let sy = rig.head.sy - 18.5 + a.sin() * 3.8;
            let pad = 4.8;
            inc(sx - pad, sy - pad, sx + pad, sy + pad);
        }
    }
    if let Some(impact) = pose.vfx.paw_impact {
        if impact.world_hit.is_none() {
            let r2 = 8.2 + impact.progress * 6.4 + 1.5;
            let pts_buf = [
                (rig.leg_fl.paw.sx, rig.leg_fl.paw.sy),
                (rig.leg_fr.paw.sx, rig.leg_fr.paw.sy),
            ];
            let pts = match impact.side {
                PawSide::Left => &pts_buf[0..1],
                PawSide::Right => &pts_buf[1..2],
                PawSide::Both => &pts_buf[0..2],
            };
            for &(px, py) in pts {
                inc(px - r2, py - r2 * 0.6, px + r2, py + r2 * 0.6);
            }
        }
    }
    if let Some(t) = pose.vfx.purr_hearts {
        let body_x = rig.spine.sx;
        let body_y = rig.spine.sy - 2.0;
        let r = 13.5 + 4.4 + 3.8 + 1.0;
        inc(body_x - r, body_y - r * 0.65, body_x + r, body_y + r * 0.65);
        if (0.17..=0.96).contains(&t) {
            let ht = (t - 0.17) / 0.79;
            for i in 0..3 {
                let local_t = (ht * 1.55 + (i as f64) * 0.33) % 1.0;
                let hx = rig.head.sx + ((i as f64) - 1.0) * 10.5 + (local_t * 6.0 + i as f64).sin() * 2.2;
                let hy = rig.head.sy - (14.0 + local_t * 18.0);
                inc(hx - 5.2, hy - 5.2, hx + 5.2, hy + 5.2);
            }
        }
    }
    if let Some(t) = pose.vfx.sleep_zzz {
        for i in 0..3 {
            let lt = (t + (i as f64) * 0.33) % 1.0;
            let zx = rig.head.sx + (9.0 + lt * 14.0);
            let zy = rig.head.sy - (15.0 + lt * 22.0);
            let half = (7.2 + lt * 3.4) * 0.72 + 2.4;
            inc(zx - half, zy - half, zx + half, zy + half);
        }
    }
    if let Some(ref sb) = pose.vfx.speech_bubble {
        if sb.progress > 0.05 {
            let mut label_buf = [0u8; 64];
            let label = format_speech_label(
                sb.custom_text.as_deref(),
                species.vocal_text,
                sb.loud,
                &mut label_buf,
            );
            let pop = (sb.progress * 1.55).min(1.0);
            let bx = rig.head.sx - 11.0;
            let by = rig.head.sy - 35.0;
            let tw = measure_vector_label(label, 6.2) as f64;
            let rx = tw * 0.5 + 8.0;
            let ry = 8.2;
            let max_rx = (rx * 1.08 + 1.2) * pop;
            let max_ry = (ry * 1.08 + 1.2) * pop;
            inc(
                bx - max_rx,
                by - max_ry,
                bx + max_rx.max((9.2 + 2.4) * pop),
                by + max_ry.max((ry + 5.6 + 2.4) * pop),
            );
        }
    }
    if show_bones {
        inc(rig.head.sx - 6.0, rig.head.sy - 6.0, rig.head.sx + 6.0, rig.head.sy + 6.0);
    }

    let aa = 3.0;
    LogicalRect {
        x: acc.min_x - aa,
        y: acc.min_y - aa,
        width: (acc.max_x - acc.min_x + aa * 2.0).max(16.0),
        height: (acc.max_y - acc.min_y + aa * 2.0).max(16.0),
    }
}

/// Computes maximum lifetime bounds for a single click ripple (RFC F3 / P1-R2-06).
pub fn click_ripple_max_bounds(rip: &ClickRipple, render_scale: f64) -> LogicalRect {
    let sc = if render_scale.is_finite() { render_scale.max(0.1) } else { 1.0 };
    let sm = if rip.scale_mult.is_finite() { rip.scale_mult.max(0.1) } else { 1.0 };
    let max_rx = (8.0 + 34.0) * sc * sm + 3.0;
    let max_ry = max_rx * RIPPLE_SIN_22 + 3.0;
    LogicalRect {
        x: (rip.x - max_rx).floor(),
        y: (rip.y - max_ry).floor(),
        width: (max_rx * 2.0).ceil().max(16.0),
        height: (max_ry * 2.0).ceil().max(16.0),
    }
}

/// Computes maximum lifetime bounds for a world-space paw impact (RFC F3 / P1-R2-06).
pub fn world_hit_max_bounds(wx: f64, wy: f64, render_scale: f64) -> LogicalRect {
    let sc = if render_scale.is_finite() { render_scale.max(0.1) } else { 1.0 };
    let r_max = (8.2 + 6.4) * sc + 1.45 * sc + 4.0;
    LogicalRect {
        x: (wx - r_max).floor(),
        y: (wy - r_max * 0.65).floor(),
        width: (r_max * 2.0).ceil().max(16.0),
        height: (r_max * 1.3).ceil().max(16.0),
    }
}

/// Renders active world-space click ripples into a transparent frame buffer (offset by window origin).
/// Matches `src/engine/controller.ts:drawClickRipples` (P2-21 exact `0.3746` aspect & IEEE-754 `toFixed` parity!).
pub fn render_click_ripples(
    buf: &mut CpuFrameBuffer,
    ripples: &[ClickRipple],
    now_ms: f64,
    scale: f64,
    origin_x: f64,
    origin_y: f64,
) {
    if !now_ms.is_finite() || !scale.is_finite() || !origin_x.is_finite() || !origin_y.is_finite() {
        return;
    }
    let dpr = buf.scale_factor() as f32;
    let tf = Transform::from_scale(dpr, dpr).pre_translate(-origin_x as f32, -origin_y as f32);
    let pix = buf.pixmap_mut();
    for rip in ripples {
        if !rip.x.is_finite() || !rip.y.is_finite() || !rip.started_at.is_finite() || !rip.duration.is_finite() || rip.duration <= 0.0 {
            continue;
        }
        let t = (((now_ms - rip.started_at) / 1000.0) / rip.duration).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - t).powi(3);
        let rx = ((8.0 + ease * 34.0) * scale * rip.scale_mult) as f32;
        let ry = rx * (RIPPLE_SIN_22 as f32);
        let alpha = (1.0 - t).max(0.0);
        if alpha <= 0.0 {
            continue;
        }
        let fill_a = round_to_fixed_js(0.07 * alpha, 4).clamp(0.0, 1.0) as f32;
        let stroke_a = round_to_fixed_js(0.9 * alpha, 3).clamp(0.0, 1.0) as f32;
        if let Some(ep) = build_ellipse_path(rip.x as f32, rip.y as f32, rx, ry, 0.0) {
            if let Some(fc) = Color::from_rgba(0.0, 0.0, 0.0, fill_a) {
                pix.fill_path(&ep, &solid_paint(fc), FillRule::Winding, tf, None);
            }
            if let Some(sc) = Color::from_rgba(246.0 / 255.0, 246.0 / 255.0, 243.0 / 255.0, stroke_a) {
                pix.stroke_path(&ep, &solid_paint(sc), &round_stroke(2.0), tf, None);
            }
        }
    }
}

/// Renders the soft concentric cursor target dot into a transparent buffer (NaN-safe, P2-16!).
pub fn render_target_ripple(
    buf: &mut CpuFrameBuffer,
    dot: TargetRipple,
    origin_x: f64,
    origin_y: f64,
) {
    if !dot.x.is_finite()
        || !dot.y.is_finite()
        || !dot.alpha.is_finite()
        || !origin_x.is_finite()
        || !origin_y.is_finite()
        || dot.alpha <= 0.0
    {
        return;
    }
    let dpr = buf.scale_factor() as f32;
    let tf = Transform::from_scale(dpr, dpr).pre_translate(-origin_x as f32, -origin_y as f32);
    let pix = buf.pixmap_mut();
    let cx = dot.x as f32;
    let cy = dot.y as f32;
    let a = dot.alpha.clamp(0.0, 1.0) as f32;
    for (r, base_a) in [(7.5f32, 0.10f32), (6.0, 0.18), (4.5, 0.32)] {
        if let Some(cp) = build_circle_path(cx, cy, r) {
            if let Some(col) = Color::from_rgba(60.0 / 255.0, 60.0 / 255.0, 58.0 / 255.0, (base_a * a).clamp(0.0, 1.0)) {
                pix.fill_path(&cp, &solid_paint(col), FillRule::Winding, tf, None);
            }
        }
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
    use paw_core::species::resolve_species;
    use paw_core::types::{ClipId, Direction8, SpeciesId};

    #[test]
    fn analytical_shadow_preserves_per_pass_minimum_radii_for_small_dots() {
        // P2-R2-01 exact reproduction: black-cat Run, phase=0.32, facing=right,
        // stride=1.65, overdrive=1.0, scale=3.25, DPR=2, local sample (18.076923, -1.615385).
        let sp = resolve_species(SpeciesId::BlackCat);
        let dyn_cfg = ClipEvalDynamics {
            stride_scale: Some(1.65),
            run_overdrive: Some(1.0),
            ..Default::default()
        };
        let pose = evaluate_clip_pose(ClipId::Run, 0.32, sp, &dyn_cfg);
        let scale = 3.25f64;
        let dpr = 2.0f64;
        let mut buf = CpuFrameBuffer::new(384, 384, dpr);
        let cx = 192.0f64;
        let cy = 220.0f64;
        let tf = Transform::from_scale(dpr as f32, dpr as f32)
            .pre_translate(cx as f32, cy as f32)
            .pre_scale(scale as f32, scale as f32);

        let mut sdf = MultiPartSdfCompositor::new(96, 96);
        let rig = populate_character_sdf(&mut sdf, &pose, Direction8::Right.angle_rad(), sp, false);
        let mut dots = Vec::with_capacity(16);
        collect_analytical_ground_shadow_dots(&mut dots, &pose, &rig, sp);
        buf.clear_transparent();
        draw_analytical_ground_shadow_from_dots(buf.pixmap_mut(), tf, &pose, &dots, scale);

        let sample_lx = 18.076923f64;
        let sample_ly = -1.615385f64;
        let px = ((sample_lx * (tf.sx as f64) + (tf.tx as f64)).floor() as usize)
            .min(buf.physical_width() as usize - 1);
        let py = ((sample_ly * (tf.sy as f64) + (tf.ty as f64)).floor() as usize)
            .min(buf.physical_height() as usize - 1);

        // Compute exact reference 8-pass alpha at pixel center using exact TS per-pass clamps
        let lx_c = ((px as f64) + 0.5 - (tf.tx as f64)) / (tf.sx as f64);
        let ly_c = ((py as f64) + 0.5 - (tf.ty as f64)) / (tf.sy as f64);
        let jump_fade = (1.0 - 0.018 * pose.jump_elevation).max(0.3);
        let per_pass_alpha = (0.155 * jump_fade) / 8.0;
        let mut ref_passes_covered = 0usize;
        let mut ref_a = 0.0f64;
        for i in 0..8usize {
            let exp = -2.0 + ((i as f64) / 7.0) * 5.4;
            let hit = dots.iter().any(|&(dx, dy, dr)| {
                let rx = (dr + exp).max(1.5);
                let ry = (rx * SHADOW_SIN_22).max(1.0);
                let nx = (lx_c - dx) / rx;
                let ny = (ly_c - dy) / ry;
                nx * nx + ny * ny <= 1.0
            });
            if hit {
                ref_passes_covered += 1;
                ref_a += (1.0 - ref_a) * per_pass_alpha;
            }
        }
        assert_eq!(ref_passes_covered, 8, "Reproduction sample must lie inside all 8 clamped passes");
        let expected_alpha = (ref_a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        let stride = buf.physical_width() as usize;
        let actual_alpha = buf.pixmap_mut().data()[(py * stride + px) * 4 + 3];
        assert!(
            (actual_alpha as i32 - expected_alpha as i32).abs() <= 1,
            "Analytical shadow alpha mismatch at clamped small-dot sample: actual={actual_alpha}, expected={expected_alpha}"
        );
    }

    #[test]
    fn translucent_custom_secondary_chest_preserves_two_pass_compositing() {
        // P2-R2-02 exact reproduction: orange-tabby Walk, phase=0.28, facing=down,
        // customSecondaryColor="#00000080" (no primary override).
        let sp = resolve_species(SpeciesId::OrangeTabby);
        let pose = evaluate_clip_pose(ClipId::Walk, 0.28, sp, &ClipEvalDynamics::default());
        let mut renderer = StickerRenderer::new();
        let mut buf = CpuFrameBuffer::new(192, 192, 2.0);
        let scale = 1.3f64;
        let cx = 96.0f64;
        let cy = 119.0f64;

        let mut opts_ref = RenderPetOptions::new(
            &pose,
            Direction8::Down.angle_rad(),
            sp,
            cx,
            cy,
            scale,
        );
        opts_ref.custom_secondary_color = Some("#00000080");
        buf.clear_transparent();
        renderer.render(&mut buf, &opts_ref);

        // Compute the exact overlap pixel between main chest patch and left chest tuft
        let mut sdf = MultiPartSdfCompositor::new(96, 96);
        let rig = populate_character_sdf(&mut sdf, &pose, Direction8::Down.angle_rad(), sp, false);
        let p = sp.proportions;
        let chest_n = rig.project_normal(Vec3::new(0.0, -0.1, 1.0));
        let chest_front = rig.project_local(Vec3::new(
            0.0,
            pose.chest.y - 1.4,
            pose.chest.z + p.chest_radius * 0.68,
        ));
        let fw = (chest_n.depth * 0.95 + 0.32).clamp(0.45, 1.0);
        let rx = p.chest_radius * 0.68 * fw;
        let ry = p.chest_radius * 0.56;
        let overlap_lx = chest_front.sx - rx * 0.3;
        let overlap_ly = chest_front.sy + ry * 0.42;

        // Render baseline WITHOUT secondary override (transparent) to sample pure base fur color under the chest patch!
        let mut buf_base = CpuFrameBuffer::new(192, 192, 2.0);
        let mut opts_clear = RenderPetOptions::new(
            &pose,
            Direction8::Down.angle_rad(),
            sp,
            cx,
            cy,
            scale,
        );
        opts_clear.custom_secondary_color = Some("#00000000");
        buf_base.clear_transparent();
        renderer.render(&mut buf_base, &opts_clear);

        let dpr = 2.0f64;
        let px = ((cx + overlap_lx * scale) * dpr).floor() as usize;
        let py = ((cy + overlap_ly * scale) * dpr).floor() as usize;
        let stride = buf.physical_width() as usize;
        let off = (py * stride + px) * 4;
        let base_r = buf_base.pixmap_mut().data()[off] as f64;
        let over_r = buf.pixmap_mut().data()[off] as f64;
        assert!(base_r > 150.0, "Expected bright orange fur underneath chest overlap, got R={base_r}");
        let effective_darkening = 1.0 - (over_r / base_r);
        // Two-pass SrcOver with alpha=128/255 (~0.502): 1 - (1 - 0.502)^2 ≈ 0.752 (single pass would be ~0.502!)
        assert!(
            effective_darkening > 0.68 && effective_darkening < 0.82,
            "Expected two-pass translucent SrcOver darkening (~0.752), got {effective_darkening:.3} (base_r={base_r}, over_r={over_r})"
        );
    }
}
