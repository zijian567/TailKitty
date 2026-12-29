//! CPU renderer for the cats, their 16 animations, and desktop effects.
//!
//! Zero-allocation engine contract (RFC Clause F1):
//! - Reuses persistent `ContourPool`, `RimSpanPool`, `RibbonScratch`, `shadow_dots`, `fur_mask`,
//!   `sub_mask`, and `yarn_mask` with dirty-bbox partial clearing.
//! - Uses a fixed stack buffer for speech labels.
//! - Enforces RFC Clause F3 coordinate conversion (`surface_origin`) and `render_world_hit_ticks`
//!   so remote `WorldHitForeground` impacts are never drawn at un-rebased desktop coordinates.

mod coat;
mod contact;

use crate::glyphs::{
    build_circle_path, build_ellipse_path, build_elliptical_arc_path, build_heart_path,
    build_vector_label_path, measure_vector_label, parse_hex_color, parse_hex_color_checked,
};
use crate::sdf::{
    append_tapered_ribbon_to_builder, build_closed_bezier_pool_path, contour_area,
    populate_character_sdf, ContourPool, MultiPartSdfCompositor, OcclusionQueryRecord,
    RibbonScratch, RimSpanPool, PART_EAR_L, PART_EAR_R, PART_LEG_BL, PART_LEG_BR, PART_LEG_FL,
    PART_LEG_FR, PART_SKULL, PART_TAIL,
};
use crate::CpuFrameBuffer;
use paw_core::controller::{ClickRipple, TargetRipple};
use paw_core::rig3d::{PawSide, ProjectedPoint, ProjectedRig, RigPose3D, Vec3};
use paw_core::species::{CoatPattern, SpeciesProfile};
use paw_core::types::{js_round, TAU};
use paw_core::yarn::YarnBallPhysics;
use paw_core::LogicalRect;
use std::f32::consts::PI as PI32;
use std::f64::consts::PI;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Mask, Paint, Path, PathBuilder, Pixmap, Point, Stroke,
    Transform,
};

const STICKER_PAPER_HEX: &str = "#F6F6F3";
/// Exact `sin(22 deg)` used by `stickerRenderer.ts` ground shadows.
const SHADOW_SIN_22: f64 = 0.37460659;
/// Exact `0.3746` constant used by `controller.ts` `drawClickRipples` (P2-21).
const RIPPLE_SIN_22: f64 = 0.3746;

// Layout and rasterization share the same effect anchors in model units.
fn sleep_mark(x: f64, y: f64, t: f64) -> (f64, f64, f64) {
    // Drift out of the ear, then lift. The lower, smaller Z leaves room for its neighbour.
    let drift = 9.45 + 8.0 * t + 1.28 * (TAU * t).sin();
    (x + drift, y - (9.9 + t * 15.4), 2.14 + t * 4.1)
}

fn speech_layout(x: f64, y: f64, progress: f64) -> (f64, f64, f64) {
    // Keep the baseline stable across head bobs. A small upward drift eases the exit.
    let pop = 0.32 + 0.68 * progress.clamp(0., 1.);
    (
        x + 11.7 * (x / 6.0).clamp(-1., 1.) + 0.3,
        (y - 26.0).clamp(-49.0, -48.75) - 2.25 * (1.0 - pop),
        pop * 0.865,
    )
}

#[derive(Debug, Clone)]
pub struct RenderPetOptions<'a> {
    pub pose: &'a RigPose3D,
    pub facing_angle_rad: f64,
    pub species: &'a SpeciesProfile,
    /// Character horizontal anchor in destination surface logical coordinates.
    pub center_x: f64,
    /// Character ground anchor (`ctrl.y - surface_origin.1`) in surface logical coordinates.
    pub ground_y: f64,
    pub scale: f64,
    /// Desktop logical origin `(x, y)` of the destination surface (used to rebase `world_hit`, RFC F3 / P1-06).
    pub surface_origin: (f64, f64),
    /// Whether to draw `pose.vfx.paw_impact.world_hit` inside this surface (`false` when owned by a remote `WorldHitForeground` slot!).
    pub render_world_hit_ticks: bool,
    pub custom_primary_color: Option<&'a str>,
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
            custom_eye_color: None,
            show_ground_shadow: true,
            show_bones: false,
            head_only: false,
            outline_width: 1.55,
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
    crease_path: PathBuilder,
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
            crease_path: PathBuilder::new(),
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

    pub fn render(
        &mut self,
        buf: &mut CpuFrameBuffer,
        opts: &RenderPetOptions<'_>,
    ) -> RenderPetResult {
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
        let valid_eye = resolve_valid_hex(opts.custom_eye_color);

        let primary_hex = valid_primary.unwrap_or(species.primary_color);
        let eye_ring_hex = valid_eye.unwrap_or(species.eye_ring_color);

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
        self.sdf.restore_ear_tip(&rig, &mut self.fur_contours);
        let pad_curl = if !head_only {
            self.sdf.shape_recovering_tail(&rig, &mut self.fur_contours);
            self.sdf.shape_tail_paper(&rig, &mut self.sticker_contours);
            crate::sdf::round_kicking_pad(
                pose,
                &rig,
                &mut self.fur_contours,
                &mut self.sticker_contours,
            )
        } else {
            0.
        };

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
                let base_angle = star_angle(phase);
                for i in 0..STAR_COUNT {
                    let a = base_angle + (i as f64) * (TAU / STAR_COUNT as f64);
                    let (sx, sy) = star_point(&rig, phase, a);
                    let pad = 3.4 + 0.8 + 0.5;
                    include_local(&mut surf_bounds, sx - pad, sy - pad, sx + pad, sy + pad);
                }
            }
            if let Some(impact) = pose.vfx.paw_impact {
                if let Some((wx, wy)) = impact.world_hit {
                    if opts.render_world_hit_ticks {
                        let b = world_hit_max_bounds(wx, wy, scale);
                        let x = b.x - opts.surface_origin.0;
                        let y = b.y - opts.surface_origin.1;
                        surf_bounds.include_rect(x, y, x + b.width, y + b.height);
                    }
                } else {
                    let (x, y, size) = cat_strike_origin(&rig, impact.side);
                    let pad = 13.5 * size;
                    include_local(
                        &mut surf_bounds,
                        x - pad,
                        y - pad * 0.52,
                        x + pad,
                        y + pad * 0.52,
                    );
                }
            }
            if let Some(t) = pose.vfx.purr_hearts {
                cat_purr_bounds(&rig, t, |x0, y0, x1, y1| {
                    include_local(&mut surf_bounds, x0, y0, x1, y1)
                });
            }
            if let Some(t) = pose.vfx.sleep_zzz {
                for i in 0..3 {
                    let lt = (t + (i as f64) * 0.33) % 1.0;
                    let (zx, zy, cap_h) = sleep_mark(rig.head.sx, rig.head.sy, lt);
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
                    let (bx, by, pop) = speech_layout(rig.head.sx, rig.head.sy, sb.progress);
                    let tw = measure_vector_label(label, 6.2) as f64;
                    let rx = tw * 0.5 + 8.0;
                    let ry = 8.2;
                    let max_rx = (rx * 1.08 + 1.0).max(13.5) * pop;
                    let max_ry = (ry * 1.08 + 1.0) * pop;
                    let dots_bottom = 17.6;
                    include_local(
                        &mut surf_bounds,
                        bx - max_rx,
                        by - max_ry,
                        bx + max_rx.max((9.2 + 2.2) * pop),
                        by + max_ry.max(dots_bottom * pop),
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

        // Ground-plane impact marks precede the sticker.
        if !head_only {
            // Ground-plane marks disappear behind the paws on a rear-facing strike.
            if let Some(hit) = pose.vfx.paw_impact.filter(|h| h.world_hit.is_none()) {
                let (x, y, size) = cat_strike_origin(&rig, hit.side);
                draw_cat_impact(
                    pix,
                    local_tf,
                    (x, y),
                    hit.progress,
                    size,
                    opts.facing_angle_rad,
                );
            }
        }

        let contact =
            contact::Contact::new(&rig, pose.vfx.dizzy_stars, pad_curl, opts.outline_width);
        // 3c. Pure Smooth #F6F6F3 Vinyl Die-Cut Sticker Border
        if let Some(sticker_path) = build_closed_bezier_pool_path(&self.sticker_contours, 0.0) {
            let paint = solid_paint(parse_hex_color(STICKER_PAPER_HEX, None));
            if let Some(star) = &contact {
                self.ensure_masks(pix.width(), pix.height());
                star.paper(
                    &mut self.sdf,
                    local_tf,
                    pix,
                    self.sub_mask.as_mut().unwrap(),
                    &sticker_path,
                    &paint,
                );
            } else {
                pix.fill_path(&sticker_path, &paint, FillRule::Winding, local_tf, None);
            }
        }

        // 3d. Crisp Solid / Sunlit Sculpted Fur Fill + Strict Interior Clip Mask!
        // M5 F5 optimization: rasterize `fur_path` ONCE into `fur_mask` and composite the fur fill
        // directly across `fur_bb` (saves a full duplicate 200-quad tiny-skia raster pass & gradient Vec!).
        if let Some(fur_path) = build_closed_bezier_pool_path(&self.fur_contours, 12.0) {
            self.ensure_masks(pix.width(), pix.height());
            let mut fur_mask = self.fur_mask.take().unwrap();
            let mut sub_mask = self.sub_mask.take().unwrap();
            // Rear stars share the white sticker edge. Draw them after the paper
            // but before the fur so a raised paw still hides the star behind it.
            if !head_only {
                if let Some(phase) = pose.vfx.dizzy_stars {
                    draw_orbiting_stars(
                        pix,
                        local_tf,
                        &rig,
                        phase,
                        false,
                        Some(RearStarClip {
                            sdf: &self.sdf,
                            mask: &mut sub_mask,
                            width: opts.outline_width,
                            pad_curl,
                            drawn: contact.as_ref().map(|star| star.index),
                        }),
                    );
                }
            }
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
            let tail_window = if !head_only {
                self.sdf.refine_fur_coverage(
                    &rig,
                    pad_curl,
                    &fur_path,
                    local_tf,
                    &mut fur_mask,
                    fur_bb,
                )
            } else {
                (0, 0, 0, 0)
            };
            let paw_window = if let Some(star) = &contact {
                star.ink(&mut self.sdf, local_tf, &mut fur_mask, fur_bb)
            } else {
                (0, 0, 0, 0)
            };
            let c = parse_hex_color(primary_hex, None);
            let windows = [tail_window, paw_window];
            if species.coat != CoatPattern::Solid {
                let coat = coat::Coat::new(&rig, &self.sdf, opts, local_tf, c);
                if species.coat == CoatPattern::Piebald {
                    composite_fur_from_mask(pix, &fur_mask, fur_bb, c, windows, |x, y, base| {
                        coat.sample_piebald(x, y, base)
                    });
                } else {
                    composite_fur_from_mask(pix, &fur_mask, fur_bb, c, windows, |x, y, base| {
                        coat.sample_tabby(x, y, base)
                    });
                }
            } else {
                composite_fur_from_mask(pix, &fur_mask, fur_bb, c, windows, |_, _, base| base);
            }

            // 3f. Automatic 3D Depth-Edge Rim Ribbons
            if !head_only {
                self.draw_automatic_depth_rim_lines(
                    pix,
                    local_tf,
                    &fur_mask,
                    species,
                    pose,
                    &rig,
                    &mut sub_mask,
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
            );

            self.fur_mask = Some(fur_mask);
            self.sub_mask = Some(sub_mask);
        }

        // 3h. Front dizzy stars, crisp stage VFX & optional Sprite-Sheet-only 3D bones
        if !head_only {
            if let Some(phase) = pose.vfx.dizzy_stars {
                draw_orbiting_stars(pix, local_tf, &rig, phase, true, None);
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
                    draw_cat_impact(
                        pix,
                        screen_tf,
                        (sx, sy),
                        impact.progress,
                        scale,
                        opts.facing_angle_rad,
                    );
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
        let dirty =
            render_yarn_ball_with_mask(pix, dpr, yarn, origin_x, origin_y, scale, &mut mask);
        self.yarn_mask_dirty = dirty;
        self.yarn_mask = Some(mask);
    }

    /// The coil can pass behind a foreleg. Only touch the small stroke
    /// bounds and reuse the eye mask, even on a Retina display.
    #[allow(clippy::too_many_arguments)]
    fn mask_spiral(
        &self,
        mask: &mut Mask,
        fur: &Mask,
        path: &Path,
        eye_tf: Transform,
        local_tf: Transform,
        stroke_width: f32,
        depth: f64,
    ) -> (usize, usize, usize, usize) {
        let w = mask.width() as usize;
        let h = mask.height() as usize;
        let bounds = transformed_path_bbox(path, eye_tf, w, h);
        let pad = (local_tf.sx.abs() * stroke_width).ceil() as usize;
        let x0 = bounds.0.saturating_sub(pad);
        let y0 = bounds.1.saturating_sub(pad);
        let x1 = bounds.2.saturating_add(pad).min(w);
        let y1 = bounds.3.saturating_add(pad).min(h);
        // local_tf contains only the device scale, pet scale and translation.
        let pixels = mask.data_mut();
        for y in y0..y1 {
            let ly = (y as f32 + 0.5 - local_tf.ty) / local_tf.sy;
            for x in x0..x1 {
                let lx = (x as f32 + 0.5 - local_tf.tx) / local_tf.sx;
                let cover = self.sdf.limb_coverage(lx as f64, ly as f64, depth + 1.2);
                let idx = y * w + x;
                pixels[idx] = (fur.data()[idx] as f64 * (1. - cover)) as u8;
            }
        }
        (x0, y0, x1, y1)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_automatic_depth_rim_lines(
        &mut self,
        pix: &mut Pixmap,
        tf: Transform,
        mask: &Mask,
        species: &SpeciesProfile,
        pose: &RigPose3D,
        rig: &ProjectedRig,
        scratch: &mut Mask,
    ) {
        let brace = pose.tumble_brace;
        // Only the front ear outlines the other one. Ignore the skull
        // and legs in this depth comparison, then taper at the forehead.
        let ears = (1u32 << PART_EAR_L) | (1u32 << PART_EAR_R);
        let ear_width = 0.78 * pose.tumble_recovery;
        let rules: [(usize, u32, f64, f64, f64); 8] = [
            (PART_LEG_FL, 0, 2.6, 6.5, 1.0),
            (PART_LEG_FR, 0, 2.6, 6.5, 1.0),
            (PART_LEG_BL, 0, 2.6, 6.5, 1.0),
            (PART_LEG_BR, 0, 2.6, 6.5, 1.0),
            (PART_TAIL, 0, 2.2, 5.8, 0.95),
            (PART_SKULL, ears, 5.5, 12.5, 0.95),
            (PART_EAR_L, !ears, 4., 11., ear_width),
            (PART_EAR_R, !ears, 4., 11., ear_width),
        ];
        // Batch the exposed leg creases separately for fine edge coverage.
        let shade = parse_hex_color(species.rim_shade_color, None);
        let rim_paint = solid_paint(shade);
        let mut pb = PathBuilder::new();
        let mut exposure = [0.; 4];
        for (part, exclude, lo, hi, width) in rules {
            if width <= 0. {
                continue;
            }
            let crease =
                self.sdf
                    .extract_rims_with_creases(part, exclude, lo, hi, &mut self.rim_spans);
            if self.rim_spans.ranges.is_empty() {
                continue;
            }
            let target = if crease > 0. {
                exposure[part - PART_LEG_FL] = crease;
                &mut self.crease_path
            } else {
                &mut pb
            };
            for si in 0..self.rim_spans.ranges.len() {
                let range = self.rim_spans.ranges[si].clone();
                self.ribbon_scratch.half_widths.clear();
                for i in range.clone() {
                    let mut weight = self.rim_spans.weights[i] as f64;
                    if part == PART_EAR_L || part == PART_EAR_R {
                        let pt = self.rim_spans.pts[i];
                        weight *= self.sdf.ear_rim_visibility(pt.x, pt.y);
                    } else if part == PART_SKULL && brace > 0. {
                        let pt = self.rim_spans.pts[i];
                        weight *= 1. - brace * self.sdf.ear_coverage(pt.x, pt.y);
                    }
                    self.ribbon_scratch.half_widths.push(weight * width * 0.36);
                }
                let pts = &self.rim_spans.pts[range.clone()];
                let normals = &self.rim_spans.normals[range];
                let mut hw_tmp = std::mem::take(&mut self.ribbon_scratch.half_widths);
                append_tapered_ribbon_to_builder(
                    target,
                    pts,
                    &hw_tmp,
                    Some(normals),
                    0.72,
                    &mut self.ribbon_scratch,
                );
                hw_tmp.clear();
                self.ribbon_scratch.half_widths = hw_tmp;
            }
        }
        if let Some(path) = pb.finish() {
            pix.fill_path(&path, &rim_paint, FillRule::Winding, tf, Some(mask));
        }
        if self.crease_path.is_empty() {
            return;
        }
        if let Some(path) = std::mem::take(&mut self.crease_path).finish() {
            self.sdf
                .draw_creases(pix, &path, tf, mask, shade, rig, exposure, scratch);
            self.crease_path = path.clear();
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
    ) {
        let p = species.proportions;
        let dizzy = pose.eye_dizzy > 0.35;
        let az_base = if dizzy { 0.40 } else { 0.405 };
        let el_base = if dizzy { 0.21 } else { 0.20 };

        let face_exclude = (1u32 << PART_SKULL) | (1u32 << PART_EAR_L) | (1u32 << PART_EAR_R);

        // 2. Live 3D Depth-Occluded CONTINUOUS 5-Channel Expressive Eyes
        let eye_open = pose.eye_open;
        let eye_happy = pose.eye_happy;
        let eye_dizzy = pose.eye_dizzy;
        let eye_squint = pose.eye_squint;

        for side in [-1.0f64, 1.0] {
            let az = side * az_base + pose.gaze_x * 1.15;
            let el = el_base + pose.gaze_y * 1.1;
            let ex_local = az.sin() * el.cos() * p.head_radius_x;
            let ey_local = el.sin() * p.head_radius_y - p.head_radius_y * 0.08;
            let ez_local = az.cos() * el.cos() * p.head_radius_z;

            // The spiral is centred slightly outwards on the cheek.
            let eye_proj = if dizzy {
                rig.project_head_local(ex_local + side * 0.17, ey_local - 0.06, ez_local - 0.14)
            } else if pose.tumble_brace > 0. {
                // Slide the ring inwards as the lids reopen. Keeping the
                // old cheek offset would clip the outer arc in profile.
                let rise = pose.tumble_recovery;
                rig.project_head_local(
                    ex_local + side * (0.13 * pose.tumble_brace - 0.03 * rise),
                    ey_local + 0.07 * rise,
                    ez_local - 0.21 * rise,
                )
            } else {
                rig.project_head_local(ex_local, ey_local, ez_local)
            };
            // At grazing angles the centre-to-eye ray can still point at
            // the camera after the cheek has turned away. Test the ellipsoid
            // surface normal (gradient of the squared radii equation).
            let visible_depth = if dizzy {
                rig.project_head_local(
                    ex_local / p.head_radius_x.powi(2),
                    ey_local / p.head_radius_y.powi(2),
                    ez_local / p.head_radius_z.powi(2),
                )
                .normal_depth
            } else {
                eye_proj.normal_depth
            };
            let visibility = if dizzy {
                0.20
            } else if pose.ball_curl > 0.5 {
                0.28
            } else if pose.vfx.purr_hearts.is_some() {
                0.14
            } else {
                0.04
            };
            if visible_depth <= visibility {
                continue;
            }
            let mask_paws = dizzy && !head_only && pose.belly_up < -0.25;
            let exclude = if mask_paws {
                face_exclude
                    | (1 << PART_LEG_FL)
                    | (1 << PART_LEG_FR)
                    | (1 << PART_LEG_BL)
                    | (1 << PART_LEG_BR)
            } else {
                face_exclude
            };
            if !head_only
                && self.sdf.is_occluded(
                    eye_proj.pt.sx,
                    eye_proj.pt.sy,
                    eye_proj.pt.depth,
                    exclude,
                    1.2,
                )
            {
                continue;
            }

            let foreshorten = (eye_proj.normal_depth * 1.25).clamp(0.28, 1.0) as f32;

            let ex = eye_proj.pt.sx as f32;
            let ey = eye_proj.pt.sy as f32;
            let er = p.eye_radius as f32;

            if eye_dizzy > 0.35 {
                let alpha = ((eye_dizzy - 0.2) * 1.4).min(1.0) as f32;
                let paint = solid_paint(parse_hex_color(species.lid_color, Some(alpha)));
                // Counter the loss of stroke weight on the receding side of the face.
                let stroke = round_stroke(0.69 + 0.15 * (1.0 - eye_proj.normal_depth as f32));

                let (eye_tf, spiral) = {
                    // The projected surface normal gives the ellipse's short axis.
                    // Recover the local brow direction in that ellipse before
                    // spinning the two coils so they roll with the head.
                    let normal =
                        (eye_proj.pt.sy - rig.head.sy).atan2(eye_proj.pt.sx - rig.head.sx) as f32;
                    let depth = (0.16 + 0.84 * eye_proj.normal_depth as f32).clamp(0.34, 1.);
                    let tangent = rig.project_head_local(az.cos(), 0., -az.sin());
                    let dx = (tangent.pt.sx - rig.head.sx) as f32;
                    let dy = (tangent.pt.sy - rig.head.sy) as f32;
                    let (sn, cs) = normal.sin_cos();
                    let brow = ((dy * cs - dx * sn) * depth).atan2(dx * cs + dy * sn);
                    let spin = (pose.dizzy_phase * (2.0 / 3.0)) as f32;
                    let eye_tf = tf
                        .pre_translate(ex, ey)
                        .pre_rotate(normal.to_degrees())
                        .pre_scale(depth, 1.);
                    (eye_tf, cat_spiral(er * 1.08, side as f32, brow - spin))
                };
                if let Some(sp) = spiral {
                    if mask_paws {
                        let bbox = self.mask_spiral(
                            sub_mask,
                            fur_mask,
                            &sp,
                            eye_tf,
                            tf,
                            stroke.width,
                            eye_proj.pt.depth,
                        );
                        pix.stroke_path(&sp, &paint, &stroke, eye_tf, Some(sub_mask));
                        clear_mask_bbox(sub_mask, bbox);
                    } else {
                        pix.stroke_path(&sp, &paint, &stroke, eye_tf, Some(fur_mask));
                    }
                }
            } else if eye_happy > 0.42 {
                let h_amt = ((eye_happy - 0.35) / 0.65).min(1.0) as f32;
                let paint = solid_paint(parse_hex_color(species.lid_color, None));
                let stroke = round_stroke(0.84);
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
                let stroke = round_stroke(0.78);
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
                let rise = pose.tumble_recovery as f32;
                let profile = rise * ((1. - foreshorten) / 0.4).clamp(0., 1.);
                let projected = (foreshorten * (1. - 0.39 * profile)).max(0.385 * profile);
                let rx = er * projected * (1.0 + (open_scale - 1.0) * 0.18);
                let ry = er * (1.0 - 0.013 * rise) * open_scale;
                let droop_y = (1.0 - open_scale.min(1.0)) * er * 0.28;
                let cy = ey + droop_y * (1. - pose.tumble_brace as f32);

                // Keep the recovering eye on the projected cheek as the head rolls upright.
                let tilt = if pose.tumble_brace > 0. {
                    let tangent = rig.project_head_local(az.cos(), 0., -az.sin());
                    let brow = (tangent.pt.sy - rig.head.sy).atan2(tangent.pt.sx - rig.head.sx);
                    let cheek = (eye_proj.pt.sy - rig.head.sy).atan2(eye_proj.pt.sx - rig.head.sx);
                    // Blend ellipse axes modulo half a turn as the lids close.
                    let delta = (cheek - brow + PI * 0.5).rem_euclid(PI) - PI * 0.5;
                    let open = ((eye_open - 0.4) / 0.45).clamp(0., 1.);
                    (brow + delta * open) as f32
                } else {
                    0.
                };
                if let Some(eye_p) = build_ellipse_path(ex, cy, rx, ry, tilt) {
                    let rim_w = 0.76 - 0.22 * profile;

                    if species.coat != CoatPattern::Solid {
                        coat::pupil(pix, tf, fur_mask, (ex, cy), (rx, ry), tilt);
                    }

                    let rp = solid_paint(parse_hex_color(eye_ring_hex, None));
                    let rs = round_stroke(rim_w);
                    pix.stroke_path(&eye_p, &rp, &rs, tf, Some(fur_mask));
                }

                if open_scale < 0.78 && eye_squint > 0.15 {
                    let lid_cut = (0.78 - open_scale) * 1.4;
                    // A flat lid fill would paint a dark patch over the white cheek.
                    if species.coat != CoatPattern::Piebald {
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

        let mouth_proj =
            rig.project_head_local(0.0, -p.head_radius_y * 0.38, p.head_radius_z * 0.95);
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
            let my = mouth_proj.pt.sy as f32 + 0.68;
            let mut mw = (2.3 + pose.mouth_open * 1.4) as f32;
            let mut mh = (1.3 + pose.mouth_open * 2.6) as f32;
            let lateral =
                ((mouth_proj.pt.sx - rig.head.sx) / p.head_radius_z).clamp(-1., 1.) as f32;

            mw *= 0.9 - lateral.abs() * 0.42;
            mh *= 0.72;
            let mouth_tf = tf.pre_rotate_at(-lateral * 19.0, mx, my);

            if let Some(mp) = build_ellipse_path(mx, my, mw, mh, 0.0) {
                let interior = solid_paint(parse_hex_color(species.mouth_interior, None));
                pix.fill_path(&mp, &interior, FillRule::Winding, mouth_tf, Some(fur_mask));

                let sub_bbox = build_intersected_sub_mask(sub_mask, fur_mask, &mp, mouth_tf);

                if let Some(tongue) =
                    build_ellipse_path(mx, my + mh * 0.52, mw * 0.68, mh * 0.58, 0.0)
                {
                    let tp = solid_paint(parse_hex_color("#F2878C", None));
                    pix.fill_path(&tongue, &tp, FillRule::Winding, mouth_tf, Some(sub_mask));
                }

                if pose.mouth_open > 0.35 {
                    let wp = solid_paint(Color::WHITE);
                    for side in [-1.0f32, 1.0] {
                        let fx = mx + side * mw * 0.45;
                        let fy = my - mh * 0.85;
                        let mut pb = PathBuilder::new();
                        let tooth = mw * 0.18;
                        pb.move_to(fx - tooth, fy);
                        pb.line_to(fx + tooth, fy);
                        pb.line_to(fx, fy + 1.6);
                        pb.close();
                        if let Some(fp) = pb.finish() {
                            pix.fill_path(&fp, &wp, FillRule::Winding, mouth_tf, Some(sub_mask));
                        }
                    }
                }
                clear_mask_bbox(sub_mask, sub_bbox);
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
    if !min_x.is_finite()
        || max_x < 0.0
        || max_y < 0.0
        || min_x >= (w as f64)
        || min_y >= (h as f64)
    {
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

fn shadow_shift(elevation: f64) -> f64 {
    let distance = 14.0;

    distance * (1.0 - (-elevation / 20.0).exp())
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
        let shift = shadow_shift(elev);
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

fn composite_fur_from_mask(
    pix: &mut Pixmap,
    mask: &Mask,
    bbox: (usize, usize, usize, usize),
    color: Color,
    ink_windows: [(usize, usize, usize, usize); 2],
    mut shade: impl FnMut(usize, usize, [u8; 3]) -> [u8; 3],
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
            let [pr, pg, pb] = shade(x, y, [pr, pg, pb]);
            let off = row_p + x * 4;
            if cov == 255 && pa == 255 {
                p_data[off] = pr;
                p_data[off + 1] = pg;
                p_data[off + 2] = pb;
                p_data[off + 3] = 255;
            } else {
                let c = cov as u16;
                // Canvas uses two separate fixed-point products on opaque
                // paper. Rounding both to nearest loses intermediate tones.
                if pa == 255
                    && p_data[off + 3] == 255
                    && ink_windows
                        .iter()
                        .any(|&(l, t, r, b)| x >= l && x < r && y >= t && y < b)
                {
                    for (dst, src) in p_data[off..off + 3].iter_mut().zip([pr, pg, pb]) {
                        *dst = crate::sdf::blend_coverage(src, *dst, cov);
                    }
                    continue;
                }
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
    // Keep the spinner inside the smaller forehead and above the eye rings.
    let (y, z, in_r, out_r, width) = (0.72, 0.65, 1.55, 2.55, 1.0);

    let center = rig.project_head_local(0.0, p.head_radius_y * y, p.head_radius_z * z);
    if center.normal_depth <= 0.05 {
        return;
    }
    let [br, bg, bb] = species.spinner_base_rgb;
    let active_spoke = ((pose.spinner_phase / TAU) * 8.0) % 8.0;
    let stroke = round_stroke(width);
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

// The two eyes have opposite winding, but their openings travel in the same
// direction. Cubic tangents keep the small inner turn smooth at high DPI.
fn cat_spiral(radius: f32, side: f32, phase: f32) -> Option<Path> {
    const SEGMENTS: usize = 16;
    let sweep = side * 2.315 * 2.0 * PI32;
    let start = phase - PI32 * 0.5 + side * 0.56;
    let mut path = PathBuilder::new();
    path.move_to(0., 0.);
    let mut control = (0., 0.);
    let step = radius / (3.0 * SEGMENTS as f32);
    for i in 0..=SEGMENTS {
        let t = i as f32 / SEGMENTS as f32;
        let angle = sweep * t;
        let (s, c) = (start + angle).sin_cos();
        let x = radius * t * c;
        let y = radius * t * s;
        let dx = step * (c - angle * s);
        let dy = step * (s + angle * c);
        if i != 0 {
            path.cubic_to(control.0, control.1, x - dx, y - dy, x, y);
        }
        control = (x + dx, y + dy);
    }
    path.finish()
}

const STAR_COUNT: usize = 5;

fn star_angle(phase: f64) -> f64 {
    // The orbit continues at the spin cadence during the 38% of the clip
    // for which stars are visible. Keep individual stars upright.
    phase * 0.38 * TAU * 3.0 - 0.25
}

fn cat_star_growth(phase: f64) -> f64 {
    // Ease in and out over 8% and 5% of the whole clip, respectively.
    // Both ends still have a small, translucent star.
    let t = (phase / 0.08).min((1.0 - phase) / 0.05) * 0.38;
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn star_point(rig: &ProjectedRig, phase: f64, a: f64) -> (f64, f64) {
    let radius = 12.0 * (0.7 + 0.3 * cat_star_growth(phase));
    let (depth, lateral) = a.sin_cos();
    // A little vertical bob twice per orbit breaks the rigid ellipse.
    (
        rig.head.sx + lateral * (radius + 0.02),
        rig.head.sy - 20.0 * paw_core::rig3d::cos_pitch()
            + depth * (radius * paw_core::rig3d::sin_pitch() - 1.36 * lateral),
    )
}

// Mask just the gold inside the star. The paper stroke blends with the cat's
// outline. Sample in local coordinates so the same edge works at any DPR.
fn mask_rear_star(
    mask: &mut Mask,
    sdf: &MultiPartSdfCompositor,
    star: &Path,
    tf: Transform,
    margin: f64,
    center_y: f64,
    slope: f64,
) -> (usize, usize, usize, usize) {
    let w = mask.width() as usize;
    let bounds = transformed_path_bbox(star, tf, w, mask.height() as usize);
    let (x0, y0, x1, y1) = bounds;
    let pixels = mask.data_mut();
    for y in y0..y1 {
        let ly = (y as f32 + 0.5 - tf.ty) / tf.sy;
        let edge = margin + slope * (ly as f64 - center_y);
        for x in x0..x1 {
            let lx = (x as f32 + 0.5 - tf.tx) / tf.sx;
            let distance = sdf.union_distance(lx as f64, ly as f64) - edge;
            let coverage = (distance * tf.sx as f64 + 0.5).clamp(0., 1.);
            pixels[y * w + x] = (coverage * 255.).round() as u8;
        }
    }
    bounds
}

struct RearStarClip<'a> {
    sdf: &'a MultiPartSdfCompositor,
    mask: &'a mut Mask,
    width: f64,
    pad_curl: f64,
    drawn: Option<usize>,
}

fn draw_orbiting_stars(
    pix: &mut Pixmap,
    tf: Transform,
    rig: &ProjectedRig,
    phase: f64,
    front_half: bool,
    mut rear_clip: Option<RearStarClip<'_>>,
) {
    let base_angle = star_angle(phase);
    let grow = cat_star_growth(phase);
    // The white rim expands slightly during the fade. Keep the gold
    // path and its depth mask fixed as it passes behind the paws.
    let flare = grow * (1. - grow);
    let paper_scale = 1. + (1.4 * flare * flare) as f32;
    let opacity = (grow * 1.5).min(1.) as f32;
    let paper_paint = solid_paint(parse_hex_color(STICKER_PAPER_HEX, Some(opacity)));
    let gold_paint = solid_paint(parse_hex_color("#EAB73C", Some(opacity)));
    let outline_stroke = round_stroke(0.7 + 0.6 * grow as f32);

    for i in 0..STAR_COUNT {
        let a = base_angle + (i as f64) * (TAU / STAR_COUNT as f64);
        let orbit_depth = a.sin();
        let is_front = orbit_depth >= 0.0;
        if is_front != front_half || rear_clip.as_ref().is_some_and(|clip| clip.drawn == Some(i)) {
            continue;
        }
        let (sx, sy) = star_point(rig, phase, a);
        // Let the paper wrap around the rear points where the lifted pad
        // overlaps the orbit. The gold and the paper have separate edges.
        let curl = rear_clip.as_ref().map_or(0., |clip| {
            clip.pad_curl * crate::sdf::pad_influence(rig, sx, sy)
        });
        let contact = (-orbit_depth * curl) as f32;
        // A grazing star keeps its round stroke. As the pad covers it,
        // the exposed paper flattens and the contact edge tilts with it.
        let t = ((contact * curl as f32 - 0.2) / 0.2).clamp(0., 1.);
        let wrap = t * t * (3. - 2. * t);
        let pressed = contact * wrap;
        let grazing = contact - pressed;
        let r = ((1.73 + orbit_depth * 0.30) * (0.4 + 0.6 * grow)) as f32;

        // Broader inner corners keep a continuous sliver visible beside the paw.
        let star = crate::glyphs::star_with_inner_radius(
            sx as f32 + 0.01 * pressed,
            sy as f32 - 0.0125 * grazing,
            r,
            0.53 * r - 0.015 * pressed,
        );
        if let Some(star) = star {
            let paper_tf = if paper_scale > 1. {
                tf.pre_translate(sx as f32, sy as f32)
                    .pre_scale(paper_scale, paper_scale)
                    .pre_translate(-sx as f32, -sy as f32)
            } else {
                tf
            };
            if contact > 0. {
                let (x, y) = (sx as f32, sy as f32);
                let paper = crate::glyphs::star_with_inner_radius(
                    x,
                    y,
                    r + 0.05 * grazing + 0.014 * pressed,
                    0.53 * r - 0.14 * grazing - 0.13 * pressed,
                );
                let rim = round_stroke(outline_stroke.width + 0.027 * pressed);
                let shear = Transform::from_row(1., -0.002 * pressed, -0.03 * grazing, 1., 0., 0.);
                let tilt = paper_tf
                    .pre_translate(x, y)
                    .pre_concat(shear)
                    .pre_translate(-x, -y);
                pix.stroke_path(
                    paper.as_ref().unwrap_or(&star),
                    &paper_paint,
                    &rim,
                    tilt,
                    None,
                );
            } else {
                pix.stroke_path(&star, &paper_paint, &outline_stroke, paper_tf, None);
            }
            if let Some(RearStarClip {
                sdf, mask, width, ..
            }) = &mut rear_clip
            {
                // The paper rims overlap more along a paw's side than at
                // its tip. Estimate the vertical normal once per star.
                let ny = sdf.union_distance(sx, sy + 0.5) - sdf.union_distance(sx, sy - 0.5);
                // The curled pad presents a flatter edge to the passing star.
                let depth_weight = 0.12 - 0.10 * curl;
                let margin = *width
                    * (0.68 + 0.01 * curl + depth_weight * orbit_depth.powi(2) + 0.22 * ny * ny)
                        .min(1.);
                // The masking edge tilts with the curled paw, exposing more
                // gold above the star centre and less below it.
                let tilt = curl * orbit_depth.powi(2) * wrap as f64;
                let bounds = mask_rear_star(
                    mask,
                    sdf,
                    &star,
                    tf,
                    margin - 0.024 * tilt,
                    sy,
                    0.337 * tilt,
                );
                pix.fill_path(&star, &gold_paint, FillRule::Winding, tf, Some(mask));
                clear_mask_bbox(mask, bounds);
            } else {
                pix.fill_path(&star, &gold_paint, FillRule::Winding, tf, None);
            }
        }
    }
}

// Two paws land as one wide slap. Anchor it between the tips, never at the wrist.
fn cat_strike_origin(rig: &ProjectedRig, side: PawSide) -> (f64, f64, f64) {
    let l = rig.leg_fl.paw;
    let r = rig.leg_fr.paw;
    match side {
        PawSide::Left => (l.sx, l.sy, 1.0),
        PawSide::Right => (r.sx, r.sy, 1.0),
        PawSide::Both => ((l.sx + r.sx) * 0.5, (l.sy + r.sy) * 0.5, 1.35),
    }
}

fn draw_cat_impact(
    pix: &mut Pixmap,
    tf: Transform,
    (x, y): (f64, f64),
    progress: f64,
    scale: f64,
    angle: f64,
) {
    if ![x, y, progress, scale, angle].iter().all(|v| v.is_finite()) || scale <= 0.0 {
        return;
    }
    let t = progress.clamp(0.0, 1.0);
    // Let the ink recede from the centre while the tips move a little farther out.
    let fade = ((t - 0.25) / 0.64).clamp(0.0, 1.0);
    let alpha = (1.0 - 0.98 * fade * fade * (3.0 - 2.0 * fade)) as f32;
    let mut rays = PathBuilder::new();
    for i in -2i32..=2 {
        let (sin, cos) = (angle + i as f64 * 0.63).sin_cos();
        let radius = (7.5 + 3.35 * t) * scale;
        let half = if i % 2 == 0 { 2.0 } else { 1.18 } * (1.0 - t) * scale;
        let point = |r: f64| ((x + cos * r) as f32, (y + sin * r * SHADOW_SIN_22) as f32);
        let (ax, ay) = point(radius - half);
        let (bx, by) = point(radius + half);
        rays.move_to(ax, ay);
        rays.line_to(bx, by);
    }
    if let Some(path) = rays.finish() {
        for (ink, width) in [(STICKER_PAPER_HEX, 2.2), ("#2B2B2B", 0.96)] {
            let paint = solid_paint(parse_hex_color(ink, Some(alpha)));
            pix.stroke_path(
                &path,
                &paint,
                &round_stroke((width * scale) as f32),
                tf,
                None,
            );
        }
    }
}

/// Use the same projected fan for a remote hit as for one inside the pet surface.
pub fn render_paw_impact_ticks_in_window(
    buf: &mut CpuFrameBuffer,
    world_hit: (f64, f64),
    progress: f64,
    unit_scale: f64,
    surface_origin: (f64, f64),
    facing_angle_rad: f64,
) {
    let dpr = buf.scale_factor() as f32;
    let point = (
        world_hit.0 - surface_origin.0,
        world_hit.1 - surface_origin.1,
    );
    draw_cat_impact(
        buf.pixmap_mut(),
        Transform::from_scale(dpr, dpr),
        point,
        progress,
        unit_scale,
        facing_angle_rad,
    );
}

// Each heart rises independently. The sequence alternates sides to keep the eyes clear.
fn cat_heart(rig: &ProjectedRig, t: f64, index: usize) -> (f64, f64, f32, f32) {
    let age = ((t - 0.165) * 2.0 + index as f64 / 3.0).rem_euclid(1.0);
    let sign = if index == 2 { -1.0 } else { 1.0 };
    let drift = (age * PI + index as f64).sin() * 1.35;
    let x = rig.head.sx + sign * (11.8 + 3.5 * age) + drift;
    let y = rig.head.sy - 6.15 - 16.2 * age;
    let radius = 1.85 + (age * 4.85).min(2.0) as f32;
    let alpha = (age * 16.0).min((1.0 - age) * 4.5).clamp(0.0, 1.0) as f32;
    (x, y, radius, alpha)
}

fn cat_purr_bounds(rig: &ProjectedRig, t: f64, mut include: impl FnMut(f64, f64, f64, f64)) {
    let x = rig.spine.sx;
    let y = rig.spine.sy - 4.8;
    include(x - 27., y - 7., x + 27., y + 7.);
    if t >= 0.17 {
        for i in 0..3 {
            let (hx, hy, _, _) = cat_heart(rig, t, i);
            include(hx - 4.2, hy - 4.2, hx + 4.2, hy + 4.2);
        }
    }
}

fn draw_cat_purr(pix: &mut Pixmap, tf: Transform, rig: &ProjectedRig, t: f64) {
    let x = rig.spine.sx as f32;
    let y = (rig.spine.sy - 4.8) as f32;
    let stroke = round_stroke(0.75);
    for i in 0..3 {
        let pulse = (t * 4.0 + i as f64 / 3.0).fract() as f32;
        let r = 20.9 + pulse * 5.5;
        let opacity = 0.12 + 0.8 * (PI32 * pulse).sin();
        let paint = solid_paint(parse_hex_color("#868686", Some(opacity)));
        for angle in [0.0, PI32] {
            if let Some(arc) = build_elliptical_arc_path(x, y, r, r, angle - 0.22, angle + 0.22) {
                pix.stroke_path(&arc, &paint, &stroke, tf, None);
            }
        }
    }
    if t >= 0.17 {
        for i in 0..3 {
            let (hx, hy, radius, alpha) = cat_heart(rig, t, i);
            if let Some(heart) = build_heart_path(hx as f32, hy as f32, radius) {
                let paper = solid_paint(parse_hex_color(STICKER_PAPER_HEX, Some(alpha)));
                let gold = solid_paint(parse_hex_color("#EAB73C", Some(alpha)));
                pix.stroke_path(&heart, &paper, &round_stroke(1.25), tf, None);
                pix.fill_path(&heart, &gold, FillRule::Winding, tf, None);
            }
        }
    }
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

    if let Some(t) = vfx.purr_hearts {
        draw_cat_purr(pix, tf, rig, t);
    }

    if let Some(t) = vfx.sleep_zzz {
        for i in 0..3 {
            let lt = (t + (i as f64) * 0.33) % 1.0;
            let (zx, zy, cap_h) = sleep_mark(head_x, head_y, lt);
            let (zx, zy, cap_h) = (zx as f32, zy as f32, cap_h as f32);
            let alpha = (lt.min(1.0 - lt) * 6.0).clamp(0.0, 1.0) as f32;

            if alpha <= 0.01 {
                continue;
            }
            let rot_deg = (3.0 - 22.0 * lt) as f32;

            let z_tf = tf.pre_translate(zx, zy).pre_rotate(rot_deg);
            let ch = "Z";
            if let Some(zp) = build_vector_label_path(ch, 0.0, 0.0, cap_h) {
                let outer_paint = solid_paint(parse_hex_color(STICKER_PAPER_HEX, Some(alpha)));
                let inner_paint = solid_paint(parse_hex_color("#3A3A3A", Some(alpha)));
                let weight = 0.62;
                pix.stroke_path(&zp, &outer_paint, &round_stroke(3.6 * weight), z_tf, None);
                pix.stroke_path(&zp, &inner_paint, &round_stroke(1.45 * weight), z_tf, None);
            }
        }
    }

    if let Some(ref sb) = vfx.speech_bubble {
        if sb.progress > 0.05 {
            let (bx, by, pop) = speech_layout(head_x, head_y, sb.progress);
            let (bx, by, pop) = (bx as f32, by as f32, pop as f32);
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
            let dot_stroke = round_stroke(0.74);
            let side = ((head_x as f32 - bx) / 10.0).clamp(-1.0, 1.0);
            let dots = [
                (7.6 * side, 11.0, 2.3, 1.72),
                (10.55 * side, 14.95, 1.28, 1.0),
            ];

            for (cx, cy, dx, dy) in dots {
                let path = build_ellipse_path(cx, cy, dx, dy, 0.14 * side);

                if let Some(cp) = path {
                    pix.stroke_path(&cp, &white, &round_stroke(2.7), b_tf, None);
                    pix.fill_path(&cp, &white, FillRule::Winding, b_tf, None);
                    pix.stroke_path(&cp, &ink, &dot_stroke, b_tf, None);
                }
            }

            let boil_frame = ((sb.progress * 11.0).floor() as i64).rem_euclid(3) as f64;
            let boil_seed = boil_frame * 1.73;
            let mut pb = PathBuilder::new();
            let segs = 48usize;
            for i in 0..=segs {
                let a = ((i as f64) / (segs as f64)) * TAU;
                let wobble = 1. + (a * 3. + boil_seed).sin() * 0.012;

                let round = |v: f64| v * (1.13 - 0.13 * v * v);
                let px = (round(a.cos()) * (rx as f64) * wobble) as f32;
                let py = (round(a.sin()) * (ry as f64) * wobble) as f32;
                if i == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            pb.close();
            if let Some(bubble) = pb.finish() {
                pix.fill_path(&bubble, &white, FillRule::Winding, b_tf, None);
                pix.stroke_path(&bubble, &ink, &round_stroke(1.18), b_tf, None);
            }

            if matches!(label, "MEOW" | "MEOW!") {
                // Vary the baseline and slant of the hand-lettered call, retaining the
                // vector font for arbitrary custom captions and quiet calls.
                let center = if label.ends_with('!') { 0.0 } else { 1.6 };
                for (letter, x, y, tilt, width) in [
                    ("M", -12.85, 0.57, -7.0, 0.96),
                    ("E", -5.85, 0.02, 5.0, 0.96),
                    ("O", 0.7, 0.36, -8.0, 1.25),
                    ("W", 8.9, -0.22, 6.0, 1.21),
                    ("!", 14.1, -0.5, 13.0, 1.0),
                ] {
                    if letter == "!" && !label.ends_with('!') {
                        break;
                    }
                    let letter_tf = b_tf.pre_translate(x + center, y).pre_rotate(tilt);
                    if let Some(path) = build_vector_label_path(letter, 0., 0., cap_h) {
                        pix.stroke_path(
                            &path,
                            &ink,
                            &round_stroke(1.28),
                            letter_tf.pre_scale(width, 0.94),
                            None,
                        );
                    }
                }
            } else if let Some(text_p) = build_vector_label_path(label, 0.0, 0.3, cap_h) {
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
            pix.stroke_path(
                &p,
                &solid_paint(parse_hex_color(col, None)),
                &round_stroke(w),
                tf,
                None,
            );
        }
    };
    let draw_joint = |pix: &mut Pixmap, pt: ProjectedPoint, col: &str, r: f32| {
        if let Some(cp) = build_circle_path(pt.sx as f32, pt.sy as f32, r) {
            pix.fill_path(&cp, &solid_paint(Color::WHITE), FillRule::Winding, tf, None);
            pix.stroke_path(
                &cp,
                &solid_paint(parse_hex_color(col, None)),
                &round_stroke(1.3),
                tf,
                None,
            );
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
    ball_mask: &mut Mask,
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
        pix.stroke_path(
            &tp,
            &solid_paint(parse_hex_color("#E9B53A", None)),
            &round_stroke(2.4),
            tf,
            None,
        );
    }

    // 3. White Sticker Ring + Golden Fill
    if let Some(ring) = build_circle_path(yx, draw_y, r + 3.2) {
        pix.fill_path(&ring, &solid_paint(paper), FillRule::Winding, tf, None);
    }
    let mut dirty = None;
    if let Some(ball) = build_circle_path(yx, draw_y, r) {
        pix.fill_path(
            &ball,
            &solid_paint(parse_hex_color("#E9B53A", None)),
            FillRule::Winding,
            tf,
            None,
        );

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
    dirty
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
    if neg {
        -rounded
    } else {
        rounded
    }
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
    let sc = if scale.is_finite() {
        scale.max(0.05)
    } else {
        1.0
    };
    let ow = if outline_width.is_finite() {
        outline_width.max(0.0)
    } else {
        3.0
    };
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
    let r_head_y = p.head_radius_x + pad_sdf;

    let r_limb = p.limb_radius * 1.15 + pad_sdf;
    let r_ear = p.ear_base_width * 0.95 + pad_sdf;
    let r_tail = p.tail_base_radius + pad_sdf;

    inc(
        rig.hip.sx - r_hip,
        rig.hip.sy - r_hip,
        rig.hip.sx + r_hip,
        rig.hip.sy + r_hip,
    );
    inc(
        rig.spine.sx - r_chest,
        rig.spine.sy - r_chest,
        rig.spine.sx + r_chest,
        rig.spine.sy + r_chest,
    );
    inc(
        rig.chest.sx - r_chest,
        rig.chest.sy - r_chest,
        rig.chest.sx + r_chest,
        rig.chest.sy + r_chest,
    );
    inc(
        rig.head.sx - r_head_x,
        rig.head.sy - r_head_y,
        rig.head.sx + r_head_x,
        rig.head.sy + r_head_y,
    );
    for pt in [rig.ear_l_base, rig.ear_l_tip, rig.ear_r_base, rig.ear_r_tip] {
        inc(pt.sx - r_ear, pt.sy - r_ear, pt.sx + r_ear, pt.sy + r_ear);
    }
    for limb in [rig.leg_fl, rig.leg_fr, rig.leg_bl, rig.leg_br] {
        for pt in [limb.hip, limb.knee, limb.paw] {
            inc(
                pt.sx - r_limb,
                pt.sy - r_limb,
                pt.sx + r_limb,
                pt.sy + r_limb,
            );
        }
    }
    for pt in &rig.tail {
        inc(
            pt.sx - r_tail,
            pt.sy - r_tail,
            pt.sx + r_tail,
            pt.sy + r_tail,
        );
    }

    if show_ground_shadow {
        let mut include_shadow_part = |v: Vec3, radius: f64| {
            let ground_pt = rig.project_ground(v);
            let elev = (v.y + pose.jump_elevation).max(0.0);
            let shift = shadow_shift(elev);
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
        for paw in [
            pose.leg_fl.paw,
            pose.leg_fr.paw,
            pose.leg_bl.paw,
            pose.leg_br.paw,
        ] {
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
        let base_angle = star_angle(phase);
        for i in 0..STAR_COUNT {
            let a = base_angle + (i as f64) * (TAU / STAR_COUNT as f64);
            let (sx, sy) = star_point(&rig, phase, a);
            let pad = 4.8;
            inc(sx - pad, sy - pad, sx + pad, sy + pad);
        }
    }
    if let Some(impact) = pose.vfx.paw_impact {
        if impact.world_hit.is_none() {
            let (x, y, size) = cat_strike_origin(&rig, impact.side);
            let pad = 13.5 * size;
            inc(x - pad, y - pad * 0.52, x + pad, y + pad * 0.52);
        }
    }
    if let Some(t) = pose.vfx.purr_hearts {
        cat_purr_bounds(&rig, t, &mut inc);
    }
    if let Some(t) = pose.vfx.sleep_zzz {
        for i in 0..3 {
            let lt = (t + (i as f64) * 0.33) % 1.0;
            let (zx, zy, cap_h) = sleep_mark(rig.head.sx, rig.head.sy, lt);
            let half = cap_h * 0.72 + 2.4;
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
            let (bx, by, pop) = speech_layout(rig.head.sx, rig.head.sy, sb.progress);
            let tw = measure_vector_label(label, 6.2) as f64;
            let rx = tw * 0.5 + 8.0;
            let ry = 8.2;
            let max_rx = (rx * 1.08 + 1.2).max(13.5) * pop;
            let max_ry = (ry * 1.08 + 1.2) * pop;
            let dots_bottom = 17.6;
            inc(
                bx - max_rx,
                by - max_ry,
                bx + max_rx.max((9.2 + 2.4) * pop),
                by + max_ry.max(dots_bottom * pop),
            );
        }
    }
    if show_bones {
        inc(
            rig.head.sx - 6.0,
            rig.head.sy - 6.0,
            rig.head.sx + 6.0,
            rig.head.sy + 6.0,
        );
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
    let sc = if render_scale.is_finite() {
        render_scale.max(0.1)
    } else {
        1.0
    };
    let sm = if rip.scale_mult.is_finite() {
        rip.scale_mult.max(0.1)
    } else {
        1.0
    };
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
    let sc = if render_scale.is_finite() {
        render_scale.max(0.1)
    } else {
        1.0
    };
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
        if !rip.x.is_finite()
            || !rip.y.is_finite()
            || !rip.started_at.is_finite()
            || !rip.duration.is_finite()
            || rip.duration <= 0.0
        {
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
            if let Some(sc) =
                Color::from_rgba(246.0 / 255.0, 246.0 / 255.0, 243.0 / 255.0, stroke_a)
            {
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
            if let Some(col) = Color::from_rgba(
                60.0 / 255.0,
                60.0 / 255.0,
                58.0 / 255.0,
                (base_a * a).clamp(0.0, 1.0),
            ) {
                pix.fill_path(&cp, &solid_paint(col), FillRule::Winding, tf, None);
            }
        }
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
    use paw_core::species::BLACK_CAT;
    use paw_core::types::{ClipId, Direction8};

    #[test]
    fn analytical_shadow_preserves_per_pass_minimum_radii_for_small_dots() {
        // P2-R2-01: sample the edge of the leading paw in the new gallop.
        // Run, phase=0.32, right, stride=1.65, overdrive=1.0, scale=3.25, DPR=2.
        let sp = &BLACK_CAT;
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

        // Anchor the probe to the leading paw, independent of stride tuning.
        // 0.84 is outside the first un-clamped vertical radius (~0.6)
        // but inside the 1.0 minimum even after half-pixel rounding.
        let &(sample_lx, paw_y, _) = dots[4..8]
            .iter()
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .expect("all four paw shadows are present during this stride");
        let sample_ly = paw_y + (paw_y - 0.8).signum() * 0.84;
        let px = ((sample_lx * (tf.sx as f64) + (tf.tx as f64)).floor() as usize)
            .min(buf.physical_width() as usize - 1);
        let py = ((sample_ly * (tf.sy as f64) + (tf.ty as f64)).floor() as usize)
            .min(buf.physical_height() as usize - 1);

        // Compute exact reference 8-pass alpha at pixel center using exact TS per-pass clamps
        let lx_c = ((px as f64) + 0.5 - (tf.tx as f64)) / (tf.sx as f64);
        let ly_c = ((py as f64) + 0.5 - (tf.ty as f64)) / (tf.sy as f64);
        let jump_fade = (1.0 - 0.018 * pose.jump_elevation).max(0.3);
        let per_pass_alpha = (0.155 * jump_fade) / 8.0;
        // Without the radius clamp, the first pass would miss this pixel.
        assert!(!dots.iter().any(|&(dx, dy, dr)| {
            let rx = dr - 2.0;
            ((lx_c - dx) / rx).hypot((ly_c - dy) / (rx * SHADOW_SIN_22)) <= 1.0
        }));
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
        assert_eq!(
            ref_passes_covered, 8,
            "Reproduction sample must lie inside all 8 clamped passes"
        );
        let expected_alpha = (ref_a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        let stride = buf.physical_width() as usize;
        let actual_alpha = buf.pixmap_mut().data()[(py * stride + px) * 4 + 3];
        assert!(
            (actual_alpha as i32 - expected_alpha as i32).abs() <= 1,
            "Analytical shadow alpha mismatch at clamped small-dot sample: actual={actual_alpha}, expected={expected_alpha}"
        );
    }
}
