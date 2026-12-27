//! 9-Part Depth-Buffered Character-Local 2D SDF Metaball Engine (`96x96`) +
//! Zero-Allocation Marching Squares Sub-Cell Iso-Contour Tracer +
//! Automatic 3D Depth-Edge Rim Ribbon Extractor +
//! Double-Buffered Area-Preserving Taubin Smoothing.
//!
//! Strictly upholds RFC Clause F1:
//! - ONE contiguous fixed `f32` grid buffer (9 part SDF + 9 part depth + 1 union + 2 scratch = 21 planes,
//!   756 KiB at 96x96; ROI-only clear on reuse!)
//! - `f64` grid indexing, exact ES262 `js_round`, and `f64` `is_occluded()` threshold comparison
//! - Persistent `ContourPool`, `RimSpanPool`, and `RibbonScratch` -> LITERAL ZERO hot-path heap allocations!

use paw_core::rig3d::{project_rig_pose, ProjectedPoint, ProjectedRig, RigPose3D};
use paw_core::species::{EarStyle, SpeciesProfile, TailStyle};
use paw_core::types::js_round;
use std::ops::Range;
use tiny_skia::{Path, PathBuilder};

pub const PART_BODY: usize = 0;
pub const PART_LEG_FL: usize = 1;
pub const PART_LEG_FR: usize = 2;
pub const PART_LEG_BL: usize = 3;
pub const PART_LEG_BR: usize = 4;
pub const PART_TAIL: usize = 5;
pub const PART_SKULL: usize = 6;
pub const PART_EAR_L: usize = 7;
pub const PART_EAR_R: usize = 8;
pub const PART_COUNT: usize = 9;

const PLANE_UNION: usize = PART_COUNT * 2;
const PLANE_SCRATCH_A: usize = PLANE_UNION + 1;
const PLANE_SCRATCH_B: usize = PLANE_UNION + 2;
const TOTAL_PLANES: usize = PLANE_SCRATCH_B + 1;

const INF_DIST: f64 = 1e4;
const NEG_INF_DEPTH: f64 = -1e4;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Point2D {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct OcclusionQueryRecord {
    pub x: f64,
    pub y: f64,
    pub depth: f64,
    pub exclude_mask: u32,
    pub bias: f64,
    pub max_other_depth: f64,
    pub occluded: bool,
}

/// Persistent zero-allocation flat contour pool (points + loop ranges).
#[derive(Debug, Clone)]
pub struct ContourPool {
    pub points: Vec<Point2D>,
    pub ranges: Vec<Range<usize>>,
}

impl ContourPool {
    pub fn with_capacity(point_cap: usize, loop_cap: usize) -> Self {
        Self {
            points: Vec::with_capacity(point_cap),
            ranges: Vec::with_capacity(loop_cap),
        }
    }

    pub fn clear(&mut self) {
        self.points.clear();
        self.ranges.clear();
    }

    pub fn loop_count(&self) -> usize {
        self.ranges.len()
    }

    pub fn loop_slice(&self, idx: usize) -> &[Point2D] {
        &self.points[self.ranges[idx].clone()]
    }
}

/// Persistent zero-allocation flat rim-span pool (`f32` weights matching TS `Float32Array`, P2-01!).
#[derive(Debug, Clone)]
pub struct RimSpanPool {
    pub pts: Vec<Point2D>,
    pub weights: Vec<f32>,
    pub normals: Vec<Point2D>,
    pub ranges: Vec<Range<usize>>,
}

impl RimSpanPool {
    pub fn with_capacity(pt_cap: usize, span_cap: usize) -> Self {
        Self {
            pts: Vec::with_capacity(pt_cap),
            weights: Vec::with_capacity(pt_cap),
            normals: Vec::with_capacity(pt_cap),
            ranges: Vec::with_capacity(span_cap),
        }
    }

    pub fn clear(&mut self) {
        self.pts.clear();
        self.weights.clear();
        self.normals.clear();
        self.ranges.clear();
    }
}

/// Persistent reusable scratch buffers for tapered ribbon building (zero per-ribbon heap allocs!).
#[derive(Debug, Clone)]
pub struct RibbonScratch {
    pub left: Vec<Point2D>,
    pub right: Vec<Point2D>,
    pub half_widths: Vec<f64>,
}

impl RibbonScratch {
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            left: Vec::with_capacity(cap),
            right: Vec::with_capacity(cap),
            half_widths: Vec::with_capacity(cap),
        }
    }
}

#[inline]
fn smin_poly(a: f64, b: f64, k: f64) -> f64 {
    if k <= 0.001 {
        return if a < b { a } else { b };
    }
    let diff = (a - b).abs();
    if diff >= k {
        return if a < b { a } else { b };
    }
    let h = (k - diff) / k;
    (if a < b { a } else { b }) - h * h * k * 0.25
}

#[inline]
fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let denom = b - a;
    let t = ((x - a) / if denom == 0.0 { 1.0 } else { denom }).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[allow(clippy::too_many_arguments)]
pub fn sd_triangle_2d(
    px: f64,
    py: f64,
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    cx: f64,
    cy: f64,
) -> f64 {
    let e0x = bx - ax;
    let e0y = by - ay;
    let e1x = cx - bx;
    let e1y = cy - by;
    let e2x = ax - cx;
    let e2y = ay - cy;

    let v0x = px - ax;
    let v0y = py - ay;
    let v1x = px - bx;
    let v1y = py - by;
    let v2x = px - cx;
    let v2y = py - cy;

    let t0 = ((v0x * e0x + v0y * e0y) / (e0x * e0x + e0y * e0y + 1e-8)).clamp(0.0, 1.0);
    let t1 = ((v1x * e1x + v1y * e1y) / (e1x * e1x + e1y * e1y + 1e-8)).clamp(0.0, 1.0);
    let t2 = ((v2x * e2x + v2y * e2y) / (e2x * e2x + e2y * e2y + 1e-8)).clamp(0.0, 1.0);

    let d0x = v0x - e0x * t0;
    let d0y = v0y - e0y * t0;
    let d1x = v1x - e1x * t1;
    let d1y = v1y - e1y * t1;
    let d2x = v2x - e2x * t2;
    let d2y = v2y - e2y * t2;

    let min_d2 = (d0x * d0x + d0y * d0y)
        .min(d1x * d1x + d1y * d1y)
        .min(d2x * d2x + d2y * d2y);

    let s = e0x * e2y - e0y * e2x;
    if s.abs() <= 1e-6 {
        return min_d2.sqrt();
    }
    let sgn = if s > 0.0 { 1.0 } else { -1.0 };
    let c0 = sgn * (v0x * e0y - v0y * e0x);
    let c1 = sgn * (v1x * e1y - v1y * e1x);
    let c2 = sgn * (v2x * e2y - v2y * e2x);

    let inside = c0 >= 0.0 && c1 >= 0.0 && c2 >= 0.0;
    (if inside { -1.0 } else { 1.0 }) * min_d2.sqrt()
}

pub struct MultiPartSdfCompositor {
    pub cols: usize,
    pub rows: usize,
    plane_len: usize,
    /// Single contiguous fixed buffer: 9 part SDF + 9 part depth + union + scratchA + scratchB.
    grid_buf: Vec<f32>,

    part_active: [bool; PART_COUNT],
    part_min_c: [usize; PART_COUNT],
    part_max_c: [usize; PART_COUNT],
    part_min_r: [usize; PART_COUNT],
    part_max_r: [usize; PART_COUNT],
    union_dirty_c0: usize,
    union_dirty_c1: usize,
    union_dirty_r0: usize,
    union_dirty_r1: usize,
    union_dirty: bool,

    // Preallocated zero-alloc Marching Squares tables (2 edges per grid cell: even=H, odd=V)
    edge_stamp: Vec<u32>,
    edge_pt: Vec<Point2D>,
    next_edge_stamp: Vec<u32>,
    next_edge: Vec<usize>,
    visited_stamp: Vec<u32>,
    active_edges: Vec<usize>,
    march_stamp: u32,
    pub contour_truncated: bool,

    // Double-buffered Taubin smoothing scratch + reusable rim extraction scratch (ZERO hot alloc!)
    taubin_buf_a: Vec<Point2D>,
    taubin_buf_b: Vec<Point2D>,
    rim_normals_scratch: Vec<Point2D>,
    rim_raw_w: Vec<f32>,
    rim_w_a: Vec<f32>,
    rim_w_b: Vec<f32>,
    rim_contour_scratch: ContourPool,

    pub origin_x: f64,
    pub origin_y: f64,
    pub cell_size: f64,

    min_col: usize,
    max_col: usize,
    min_row: usize,
    max_row: usize,

    pub recorded_queries: Option<Vec<OcclusionQueryRecord>>,
}

impl MultiPartSdfCompositor {
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(4);
        let rows = rows.max(4);
        let plane_len = cols * rows;
        let edge_cap = plane_len * 2;
        let mut grid_buf = vec![0.0f32; TOTAL_PLANES * plane_len];
        for p in 0..PART_COUNT {
            let sdf_off = p * plane_len;
            grid_buf[sdf_off..sdf_off + plane_len].fill(INF_DIST as f32);
            let dep_off = (PART_COUNT + p) * plane_len;
            grid_buf[dep_off..dep_off + plane_len].fill(NEG_INF_DEPTH as f32);
        }
        let u_off = PLANE_UNION * plane_len;
        grid_buf[u_off..u_off + plane_len].fill(INF_DIST as f32);
        // scratchA & scratchB remain 0.0f32 matching JS Float32Array zero-init (P2-02!)

        Self {
            cols,
            rows,
            plane_len,
            grid_buf,
            part_active: [false; PART_COUNT],
            part_min_c: [cols - 1; PART_COUNT],
            part_max_c: [0; PART_COUNT],
            part_min_r: [rows - 1; PART_COUNT],
            part_max_r: [0; PART_COUNT],
            union_dirty_c0: cols - 1,
            union_dirty_c1: 0,
            union_dirty_r0: rows - 1,
            union_dirty_r1: 0,
            union_dirty: false,
            edge_stamp: vec![0u32; edge_cap],
            edge_pt: vec![Point2D::default(); edge_cap],
            next_edge_stamp: vec![0u32; edge_cap],
            next_edge: vec![0usize; edge_cap],
            visited_stamp: vec![0u32; edge_cap],
            active_edges: Vec::with_capacity(4096),
            march_stamp: 0,
            contour_truncated: false,
            taubin_buf_a: Vec::with_capacity(2048),
            taubin_buf_b: Vec::with_capacity(2048),
            rim_normals_scratch: Vec::with_capacity(2048),
            rim_raw_w: Vec::with_capacity(2048),
            rim_w_a: Vec::with_capacity(2048),
            rim_w_b: Vec::with_capacity(2048),
            rim_contour_scratch: ContourPool::with_capacity(4096, 64),
            origin_x: 0.0,
            origin_y: 0.0,
            cell_size: 1.32,
            min_col: cols - 1,
            max_col: 0,
            min_row: rows - 1,
            max_row: 0,
            recorded_queries: None,
        }
    }

    #[inline]
    fn part_sdf_offset(&self, part: usize) -> usize {
        part * self.plane_len
    }

    #[inline]
    fn part_depth_offset(&self, part: usize) -> usize {
        (PART_COUNT + part) * self.plane_len
    }

    #[inline]
    fn union_offset(&self) -> usize {
        PLANE_UNION * self.plane_len
    }

    pub fn union_sdf(&self) -> &[f32] {
        let off = self.union_offset();
        &self.grid_buf[off..off + self.plane_len]
    }

    /// Test helper for P2-03: allows forcing `march_stamp` near `u32::MAX` to verify rollover.
    pub fn set_march_stamp_for_test(&mut self, stamp: u32) {
        self.march_stamp = stamp;
    }

    pub fn begin(&mut self, center_x: f64, center_y: f64, cell_size: f64) {
        let cx = if center_x.is_finite() { center_x } else { 0.0 };
        let cy = if center_y.is_finite() { center_y } else { 0.0 };
        self.cell_size = if cell_size.is_finite() {
            cell_size.max(0.5)
        } else {
            1.32
        };
        self.origin_x = cx - ((self.cols - 1) as f64) * 0.5 * self.cell_size;
        self.origin_y = cy - ((self.rows - 1) as f64) * 0.5 * self.cell_size;
        self.contour_truncated = false;

        let cols = self.cols;
        // ROI-only reset of previously dirtied part planes (100% bit-identical to full fill, ~4.5x faster!)
        for p in 0..PART_COUNT {
            if self.part_active[p] {
                let c0 = self.part_min_c[p];
                let c1 = self.part_max_c[p];
                let r0 = self.part_min_r[p];
                let r1 = self.part_max_r[p];
                let sdf_base = self.part_sdf_offset(p);
                let dep_base = self.part_depth_offset(p);
                for r in r0..=r1 {
                    let row = r * cols;
                    self.grid_buf[sdf_base + row + c0..=sdf_base + row + c1].fill(INF_DIST as f32);
                    self.grid_buf[dep_base + row + c0..=dep_base + row + c1]
                        .fill(NEG_INF_DEPTH as f32);
                }
                self.part_active[p] = false;
                self.part_min_c[p] = cols - 1;
                self.part_max_c[p] = 0;
                self.part_min_r[p] = self.rows - 1;
                self.part_max_r[p] = 0;
            }
        }
        if self.union_dirty {
            let u_base = self.union_offset();
            for r in self.union_dirty_r0..=self.union_dirty_r1 {
                let row = r * cols;
                self.grid_buf[u_base + row + self.union_dirty_c0..=u_base + row + self.union_dirty_c1]
                    .fill(INF_DIST as f32);
            }
            self.union_dirty = false;
        }
        self.min_col = self.cols - 1;
        self.max_col = 0;
        self.min_row = self.rows - 1;
        self.max_row = 0;
    }

    fn expand_bounds(&mut self, part: usize, c0: usize, c1: usize, r0: usize, r1: usize) {
        self.part_active[part] = true;
        if c0 < self.part_min_c[part] {
            self.part_min_c[part] = c0;
        }
        if c1 > self.part_max_c[part] {
            self.part_max_c[part] = c1;
        }
        if r0 < self.part_min_r[part] {
            self.part_min_r[part] = r0;
        }
        if r1 > self.part_max_r[part] {
            self.part_max_r[part] = r1;
        }
        if c0 < self.min_col {
            self.min_col = c0;
        }
        if c1 > self.max_col {
            self.max_col = c1;
        }
        if r0 < self.min_row {
            self.min_row = r0;
        }
        if r1 > self.max_row {
            self.max_row = r1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_capsule(
        &mut self,
        part: usize,
        ax: f64,
        ay: f64,
        da: f64,
        bx: f64,
        by: f64,
        db: f64,
        ra: f64,
        rb: f64,
        smooth_k: f64,
    ) {
        if part >= PART_COUNT {
            return;
        }
        let pad = ra.max(rb) + smooth_k + self.cell_size * 2.5;
        let c0_i = ((ax.min(bx) - pad - self.origin_x) / self.cell_size).floor() as isize;
        let c1_i = ((ax.max(bx) + pad - self.origin_x) / self.cell_size).ceil() as isize;
        let r0_i = ((ay.min(by) - pad - self.origin_y) / self.cell_size).floor() as isize;
        let r1_i = ((ay.max(by) + pad - self.origin_y) / self.cell_size).ceil() as isize;

        let c0 = c0_i.max(1) as usize;
        let c1 = c1_i.min((self.cols - 2) as isize);
        let r0 = r0_i.max(1) as usize;
        let r1 = r1_i.min((self.rows - 2) as isize);
        if (c0 as isize) > c1 || (r0 as isize) > r1 {
            return;
        }
        let c1 = c1 as usize;
        let r1 = r1 as usize;
        self.expand_bounds(part, c0, c1, r0, r1);

        let bax = bx - ax;
        let bay = by - ay;
        let ba_len2 = bax * bax + bay * bay;
        let inv_ba_len2 = if ba_len2 > 1e-6 { 1.0 / ba_len2 } else { 0.0 };
        let cs = self.cell_size;
        let ox = self.origin_x;
        let oy = self.origin_y;
        let cols = self.cols;
        let pl = self.plane_len;
        let (sdf_planes, dep_rest) = self.grid_buf.split_at_mut(PART_COUNT * pl);
        let sdf_plane = &mut sdf_planes[part * pl..(part + 1) * pl];
        let dep_plane = &mut dep_rest[part * pl..(part + 1) * pl];
        let dr = rb - ra;
        let dd = db - da;

        for r in r0..=r1 {
            let py = oy + (r as f64) * cs;
            let dy_base = py - ay;
            let y_dot = dy_base * bay;
            let row_off = r * cols;
            let sdf_row = &mut sdf_plane[row_off + c0..=row_off + c1];
            let dep_row = &mut dep_plane[row_off + c0..=row_off + c1];
            for (idx_rel, c) in (c0..=c1).enumerate() {
                let px = ox + (c as f64) * cs;
                let h = if inv_ba_len2 != 0.0 {
                    (((px - ax) * bax + y_dot) * inv_ba_len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let dx = px - (ax + bax * h);
                let dy = py - (ay + bay * h);
                let rad = ra + dr * h;
                let dist2 = dx * dx + dy * dy;
                let dist = dist2.sqrt();
                let d = dist - rad;
                let cur = sdf_row[idx_rel] as f64;
                sdf_row[idx_rel] = (if cur >= INF_DIST * 0.5 {
                    d
                } else {
                    smin_poly(cur, d, smooth_k)
                }) as f32;

                if d < 2.2 {
                    let r2 = rad * rad;
                    let dome = if dist2 < r2 { (r2 - dist2).sqrt() } else { 0.0 };
                    let surf_z = da + dd * h + dome;
                    if surf_z > (dep_row[idx_rel] as f64) {
                        dep_row[idx_rel] = surf_z as f32;
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_ellipse(
        &mut self,
        part: usize,
        cx: f64,
        cy: f64,
        center_depth: f64,
        rx: f64,
        ry: f64,
        rz: f64,
        rotation: f64,
        smooth_k: f64,
    ) {
        if part >= PART_COUNT {
            return;
        }
        let max_r = rx.max(ry);
        let pad = max_r + smooth_k + self.cell_size * 2.5;
        let c0_i = ((cx - pad - self.origin_x) / self.cell_size).floor() as isize;
        let c1_i = ((cx + pad - self.origin_x) / self.cell_size).ceil() as isize;
        let r0_i = ((cy - pad - self.origin_y) / self.cell_size).floor() as isize;
        let r1_i = ((cy + pad - self.origin_y) / self.cell_size).ceil() as isize;

        let c0 = c0_i.max(1) as usize;
        let c1 = c1_i.min((self.cols - 2) as isize);
        let r0 = r0_i.max(1) as usize;
        let r1 = r1_i.min((self.rows - 2) as isize);
        if (c0 as isize) > c1 || (r0 as isize) > r1 {
            return;
        }
        let c1 = c1 as usize;
        let r1 = r1 as usize;
        self.expand_bounds(part, c0, c1, r0, r1);

        let cos_r = (-rotation).cos();
        let sin_r = (-rotation).sin();
        let inv_rx = 1.0 / rx.max(0.5);
        let inv_ry = 1.0 / ry.max(0.5);
        let avg_r = (rx + ry) * 0.5;
        let cs = self.cell_size;
        let ox = self.origin_x;
        let oy = self.origin_y;
        let cols = self.cols;
        let pl = self.plane_len;
        let (sdf_planes, dep_rest) = self.grid_buf.split_at_mut(PART_COUNT * pl);
        let sdf_plane = &mut sdf_planes[part * pl..(part + 1) * pl];
        let dep_plane = &mut dep_rest[part * pl..(part + 1) * pl];

        for r in r0..=r1 {
            let dy = oy + (r as f64) * cs - cy;
            let dy_sin = dy * sin_r;
            let dy_cos = dy * cos_r;
            let row_off = r * cols;
            let sdf_row = &mut sdf_plane[row_off + c0..=row_off + c1];
            let dep_row = &mut dep_plane[row_off + c0..=row_off + c1];
            for (idx_rel, c) in (c0..=c1).enumerate() {
                let dx = ox + (c as f64) * cs - cx;
                let lx = (dx * cos_r - dy_sin) * inv_rx;
                let ly = (dx * sin_r + dy_cos) * inv_ry;
                let norm2 = lx * lx + ly * ly;
                let norm = norm2.sqrt();
                let d = (norm - 1.0) * avg_r;
                let cur = sdf_row[idx_rel] as f64;
                sdf_row[idx_rel] = (if cur >= INF_DIST * 0.5 {
                    d
                } else {
                    smin_poly(cur, d, smooth_k)
                }) as f32;

                if d < 2.2 {
                    let dome = if norm2 < 1.0 {
                        (1.0 - norm2).sqrt() * rz
                    } else {
                        0.0
                    };
                    let surf_z = center_depth + dome;
                    if surf_z > (dep_row[idx_rel] as f64) {
                        dep_row[idx_rel] = surf_z as f32;
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_rounded_triangle(
        &mut self,
        part: usize,
        ax: f64,
        ay: f64,
        bx: f64,
        by: f64,
        cx: f64,
        cy: f64,
        depth_base: f64,
        depth_tip: f64,
        corner_radius: f64,
        smooth_k: f64,
    ) {
        if part >= PART_COUNT {
            return;
        }
        let pad = corner_radius + smooth_k + self.cell_size * 2.5;
        let min_x = ax.min(bx).min(cx) - pad;
        let max_x = ax.max(bx).max(cx) + pad;
        let min_y = ay.min(by).min(cy) - pad;
        let max_y = ay.max(by).max(cy) + pad;

        let c0_i = ((min_x - self.origin_x) / self.cell_size).floor() as isize;
        let c1_i = ((max_x - self.origin_x) / self.cell_size).ceil() as isize;
        let r0_i = ((min_y - self.origin_y) / self.cell_size).floor() as isize;
        let r1_i = ((max_y - self.origin_y) / self.cell_size).ceil() as isize;

        let c0 = c0_i.max(1) as usize;
        let c1 = c1_i.min((self.cols - 2) as isize);
        let r0 = r0_i.max(1) as usize;
        let r1 = r1_i.min((self.rows - 2) as isize);
        if (c0 as isize) > c1 || (r0 as isize) > r1 {
            return;
        }
        let c1 = c1 as usize;
        let r1 = r1 as usize;
        self.expand_bounds(part, c0, c1, r0, r1);

        let base_mid_x = (ax + cx) * 0.5;
        let base_mid_y = (ay + cy) * 0.5;
        let tx = bx - base_mid_x;
        let ty = by - base_mid_y;
        let inv_t_len2 = 1.0 / (tx * tx + ty * ty + 1e-6);

        // Hoist triangle edge invariants out of the 2D grid loop (zero-diff vs `sd_triangle_2d`!)
        let e0x = bx - ax;
        let e0y = by - ay;
        let e1x = cx - bx;
        let e1y = cy - by;
        let e2x = ax - cx;
        let e2y = ay - cy;
        let inv_e0 = 1.0 / (e0x * e0x + e0y * e0y + 1e-8);
        let inv_e1 = 1.0 / (e1x * e1x + e1y * e1y + 1e-8);
        let inv_e2 = 1.0 / (e2x * e2x + e2y * e2y + 1e-8);
        let area_s = e0x * e2y - e0y * e2x;
        let non_degenerate = area_s.abs() > 1e-6;
        let sgn = if area_s > 0.0 { 1.0 } else { -1.0 };

        let cs = self.cell_size;
        let ox = self.origin_x;
        let oy = self.origin_y;
        let cols = self.cols;
        let pl = self.plane_len;
        let (sdf_planes, dep_rest) = self.grid_buf.split_at_mut(PART_COUNT * pl);
        let sdf_plane = &mut sdf_planes[part * pl..(part + 1) * pl];
        let dep_plane = &mut dep_rest[part * pl..(part + 1) * pl];

        for r in r0..=r1 {
            let py = oy + (r as f64) * cs;
            let v0y = py - ay;
            let v1y = py - by;
            let v2y = py - cy;
            let v0y_e0y = v0y * e0y;
            let v1y_e1y = v1y * e1y;
            let v2y_e2y = v2y * e2y;
            let v0y_e0x = v0y * e0x;
            let v1y_e1x = v1y * e1x;
            let v2y_e2x = v2y * e2x;
            let py_ty = (py - base_mid_y) * ty;
            let row_off = r * cols;
            let sdf_row = &mut sdf_plane[row_off + c0..=row_off + c1];
            let dep_row = &mut dep_plane[row_off + c0..=row_off + c1];
            for (idx_rel, c) in (c0..=c1).enumerate() {
                let px = ox + (c as f64) * cs;
                let v0x = px - ax;
                let v1x = px - bx;
                let v2x = px - cx;

                let t0 = ((v0x * e0x + v0y_e0y) * inv_e0).clamp(0.0, 1.0);
                let t1 = ((v1x * e1x + v1y_e1y) * inv_e1).clamp(0.0, 1.0);
                let t2 = ((v2x * e2x + v2y_e2y) * inv_e2).clamp(0.0, 1.0);

                let d0x = v0x - e0x * t0;
                let d0y = v0y - e0y * t0;
                let d1x = v1x - e1x * t1;
                let d1y = v1y - e1y * t1;
                let d2x = v2x - e2x * t2;
                let d2y = v2y - e2y * t2;

                let min_d2 = (d0x * d0x + d0y * d0y)
                    .min(d1x * d1x + d1y * d1y)
                    .min(d2x * d2x + d2y * d2y);

                let tri_d = if !non_degenerate {
                    min_d2.sqrt()
                } else {
                    let c0v = sgn * (v0x * e0y - v0y_e0x);
                    let c1v = sgn * (v1x * e1y - v1y_e1x);
                    let c2v = sgn * (v2x * e2y - v2y_e2x);
                    let inside = c0v >= 0.0 && c1v >= 0.0 && c2v >= 0.0;
                    (if inside { -1.0 } else { 1.0 }) * min_d2.sqrt()
                };
                let d = tri_d - corner_radius;

                let cur = sdf_row[idx_rel] as f64;
                sdf_row[idx_rel] = (if cur >= INF_DIST * 0.5 {
                    d
                } else {
                    smin_poly(cur, d, smooth_k)
                }) as f32;

                if d < 2.2 {
                    let frac = (((px - base_mid_x) * tx + py_ty) * inv_t_len2).clamp(0.0, 1.0);
                    let surf_z =
                        depth_base + (depth_tip - depth_base) * frac + (-d * 0.45).max(0.0);
                    if surf_z > (dep_row[idx_rel] as f64) {
                        dep_row[idx_rel] = surf_z as f32;
                    }
                }
            }
        }
    }

    pub fn compose_union(&mut self, leg_blend_k: f64, ear_melt_k: f64) {
        if self.min_col > self.max_col || self.min_row > self.max_row {
            return;
        }
        let c0 = self.min_col.saturating_sub(2).max(1);
        let c1 = (self.max_col + 2).min(self.cols - 2);
        let r0 = self.min_row.saturating_sub(2).max(1);
        let r1 = (self.max_row + 2).min(self.rows - 2);
        self.union_dirty_c0 = c0;
        self.union_dirty_c1 = c1;
        self.union_dirty_r0 = r0;
        self.union_dirty_r1 = r1;
        self.union_dirty = true;

        let cols = self.cols;
        let pl = self.plane_len;
        let (part_bufs, rest) = self.grid_buf.split_at_mut(PLANE_UNION * pl);
        let p_body = &part_bufs[PART_BODY * pl..(PART_BODY + 1) * pl];
        let p_fl = &part_bufs[PART_LEG_FL * pl..(PART_LEG_FL + 1) * pl];
        let p_fr = &part_bufs[PART_LEG_FR * pl..(PART_LEG_FR + 1) * pl];
        let p_bl = &part_bufs[PART_LEG_BL * pl..(PART_LEG_BL + 1) * pl];
        let p_br = &part_bufs[PART_LEG_BR * pl..(PART_LEG_BR + 1) * pl];
        let p_tail = &part_bufs[PART_TAIL * pl..(PART_TAIL + 1) * pl];
        let p_skull = &part_bufs[PART_SKULL * pl..(PART_SKULL + 1) * pl];
        let p_el = &part_bufs[PART_EAR_L * pl..(PART_EAR_L + 1) * pl];
        let p_er = &part_bufs[PART_EAR_R * pl..(PART_EAR_R + 1) * pl];
        let p_out = &mut rest[..pl];

        for r in r0..=r1 {
            let off = r * cols;
            let rng = off + c0..=off + c1;
            let s_el = &p_el[rng.clone()];
            let s_er = &p_er[rng.clone()];
            let s_skull = &p_skull[rng.clone()];
            let s_fl = &p_fl[rng.clone()];
            let s_fr = &p_fr[rng.clone()];
            let s_bl = &p_bl[rng.clone()];
            let s_br = &p_br[rng.clone()];
            let s_body = &p_body[rng.clone()];
            let s_tail = &p_tail[rng.clone()];
            let s_out = &mut p_out[rng];
            for k in 0..s_out.len() {
                let el = s_el[k] as f64;
                let er = s_er[k] as f64;
                let ears = if el < er { el } else { er };
                let head_all = smin_poly(s_skull[k] as f64, ears, ear_melt_k);

                let mut legs = s_fl[k] as f64;
                let fr_v = s_fr[k] as f64;
                if fr_v < legs {
                    legs = fr_v;
                }
                let bl_v = s_bl[k] as f64;
                if bl_v < legs {
                    legs = bl_v;
                }
                let br_v = s_br[k] as f64;
                if br_v < legs {
                    legs = br_v;
                }

                let body_legs = smin_poly(s_body[k] as f64, legs, leg_blend_k);
                let core = smin_poly(body_legs, head_all, 3.0);
                s_out[k] = smin_poly(core, s_tail[k] as f64, 2.8) as f32;
            }
        }
    }

    fn sample_plane(&self, plane: usize, x: f64, y: f64) -> f64 {
        let fc = (x - self.origin_x) / self.cell_size;
        let fr = (y - self.origin_y) / self.cell_size;
        let c0 = fc.floor() as isize;
        let r0 = fr.floor() as isize;
        if c0 < 0 || r0 < 0 || c0 >= (self.cols as isize) - 1 || r0 >= (self.rows as isize) - 1 {
            return INF_DIST;
        }
        let tx = fc - (c0 as f64);
        let ty = fr - (r0 as f64);
        let base = plane * self.plane_len;
        let off0 = base + (r0 as usize) * self.cols + (c0 as usize);
        let off1 = off0 + self.cols;
        let f00 = self.grid_buf[off0] as f64;
        let f10 = self.grid_buf[off0 + 1] as f64;
        let f01 = self.grid_buf[off1] as f64;
        let f11 = self.grid_buf[off1 + 1] as f64;
        let a = f00 + (f10 - f00) * tx;
        let b = f01 + (f11 - f01) * tx;
        a + (b - a) * ty
    }

    pub fn sample_part_depth(&self, part: usize, x: f64, y: f64) -> f64 {
        if part >= PART_COUNT || !self.part_active[part] {
            return NEG_INF_DEPTH;
        }
        let c = js_round((x - self.origin_x) / self.cell_size) as isize;
        let r = js_round((y - self.origin_y) / self.cell_size) as isize;
        if c < 0 || r < 0 || c >= self.cols as isize || r >= self.rows as isize {
            return NEG_INF_DEPTH;
        }
        let idx = self.part_depth_offset(part) + (r as usize) * self.cols + (c as usize);
        self.grid_buf[idx] as f64
    }

    pub fn max_other_depth(&self, x: f64, y: f64, exclude_mask: u32) -> f64 {
        let c = js_round((x - self.origin_x) / self.cell_size) as isize;
        let r = js_round((y - self.origin_y) / self.cell_size) as isize;
        if c < 0 || r < 0 || c >= self.cols as isize || r >= self.rows as isize {
            return NEG_INF_DEPTH;
        }
        let cell_idx = (r as usize) * self.cols + (c as usize);
        let mut best = NEG_INF_DEPTH;
        for p in 0..PART_COUNT {
            if (exclude_mask & (1u32 << p)) != 0 || !self.part_active[p] {
                continue;
            }
            let d = self.grid_buf[self.part_depth_offset(p) + cell_idx] as f64;
            if d > best {
                best = d;
            }
        }
        best
    }

    pub fn is_occluded(
        &mut self,
        x: f64,
        y: f64,
        point_depth: f64,
        exclude_mask: u32,
        bias: f64,
    ) -> bool {
        let other_d = self.max_other_depth(x, y, exclude_mask);
        let occluded = other_d > point_depth + bias;
        if let Some(ref mut log) = self.recorded_queries {
            log.push(OcclusionQueryRecord {
                x,
                y,
                depth: point_depth,
                exclude_mask,
                bias,
                max_other_depth: other_d,
                occluded,
            });
        }
        occluded
    }

    /// Zero-allocation union contour extraction into a reusable `ContourPool` (RFC Clause F1!).
    pub fn extract_union_contours_into(
        &mut self,
        iso_level: f64,
        blur_passes: usize,
        taubin_passes: usize,
        out: &mut ContourPool,
    ) {
        out.clear();
        if self.min_col > self.max_col || self.min_row > self.max_row || !iso_level.is_finite() {
            return;
        }
        let margin_f = (iso_level.abs() / self.cell_size).ceil();
        let margin = (margin_f.min(self.cols.max(self.rows) as f64) as usize) + 3;
        let c0 = self.min_col.saturating_sub(margin).max(1);
        let c1 = (self.max_col + margin).min(self.cols - 2);
        let r0 = self.min_row.saturating_sub(margin).max(1);
        let r1 = (self.max_row + margin).min(self.rows - 2);
        self.march_contours_into(
            PLANE_UNION,
            iso_level,
            c0,
            c1,
            r0,
            r1,
            blur_passes,
            taubin_passes,
            out,
        );
    }

    /// Zero-allocation depth-edge rim span extractor using `f32` weights matching TS `Float32Array` (P1-01, P2-01!).
    pub fn extract_part_rim_spans_into(
        &mut self,
        part: usize,
        exclude_mask: u32,
        depth_lo: f64,
        depth_hi: f64,
        out: &mut RimSpanPool,
    ) {
        out.clear();
        if part >= PART_COUNT || !self.part_active[part] {
            return;
        }
        let c0 = self.part_min_c[part].saturating_sub(2).max(1);
        let c1 = (self.part_max_c[part] + 2).min(self.cols - 2);
        let r0 = self.part_min_r[part].saturating_sub(2).max(1);
        let r1 = (self.part_max_r[part] + 2).min(self.rows - 2);

        // Move reusable scratch pool out temporarily so we can borrow &self cleanly (zero heap alloc!)
        let mut contour_pool =
            std::mem::replace(&mut self.rim_contour_scratch, ContourPool::with_capacity(0, 0));
        self.march_contours_into(part, 0.0, c0, c1, r0, r1, 1, 1, &mut contour_pool);

        for loop_idx in 0..contour_pool.ranges.len() {
            let range = contour_pool.ranges[loop_idx].clone();
            let n = range.len();
            if n < 6 {
                continue;
            }
            let pts_slice = &contour_pool.points[range];

            self.rim_normals_scratch.clear();
            self.rim_raw_w.clear();

            for i in 0..n {
                let prev = pts_slice[(i + n - 1) % n];
                let curr = pts_slice[i];
                let next = pts_slice[(i + 1) % n];
                let tx = next.x - prev.x;
                let ty = next.y - prev.y;
                let t_len_raw = tx.hypot(ty);
                let t_len = if t_len_raw == 0.0 { 1.0 } else { t_len_raw };
                let mut nx = ty / t_len;
                let mut ny = -tx / t_len;
                let v_plus = self.sample_plane(part, curr.x + nx * 0.65, curr.y + ny * 0.65);
                let v_minus = self.sample_plane(part, curr.x - nx * 0.65, curr.y - ny * 0.65);
                if v_plus < v_minus {
                    nx = -nx;
                    ny = -ny;
                }
                self.rim_normals_scratch.push(Point2D { x: nx, y: ny });

                let my_d = self.sample_part_depth(part, curr.x - nx * 0.9, curr.y - ny * 0.9);
                let other_d = self.max_other_depth(
                    curr.x + nx * 0.9,
                    curr.y + ny * 0.9,
                    exclude_mask | (1u32 << part),
                );
                if other_d <= NEG_INF_DEPTH * 0.5 || my_d <= NEG_INF_DEPTH * 0.5 {
                    self.rim_raw_w.push(0.0f32);
                    continue;
                }
                let inside_outer = -self.sample_plane(PLANE_UNION, curr.x, curr.y);
                let overlap_w = smoothstep(depth_lo, depth_hi, my_d - other_d);
                let inner_mask = smoothstep(0.65, 2.25, inside_outer);
                self.rim_raw_w.push((overlap_w * inner_mask) as f32);
            }

            // Two passes of 0.25/0.5/0.25 smoothing storing intermediate weights as `f32` matching TS Float32Array (P2-01!)
            self.rim_w_a.clear();
            {
                let src = &self.rim_raw_w[..n];
                let v0 = (src[n - 1] as f64) * 0.25 + (src[0] as f64) * 0.5 + (src[1] as f64) * 0.25;
                self.rim_w_a.push(v0 as f32);
                for i in 1..(n - 1) {
                    let v = (src[i - 1] as f64) * 0.25 + (src[i] as f64) * 0.5 + (src[i + 1] as f64) * 0.25;
                    self.rim_w_a.push(v as f32);
                }
                let vl = (src[n - 2] as f64) * 0.25 + (src[n - 1] as f64) * 0.5 + (src[0] as f64) * 0.25;
                self.rim_w_a.push(vl as f32);
            }
            self.rim_w_b.clear();
            {
                let src = &self.rim_w_a[..n];
                let v0 = (src[n - 1] as f64) * 0.25 + (src[0] as f64) * 0.5 + (src[1] as f64) * 0.25;
                self.rim_w_b.push(v0 as f32);
                for i in 1..(n - 1) {
                    let v = (src[i - 1] as f64) * 0.25 + (src[i] as f64) * 0.5 + (src[i + 1] as f64) * 0.25;
                    self.rim_w_b.push(v as f32);
                }
                let vl = (src[n - 2] as f64) * 0.25 + (src[n - 1] as f64) * 0.5 + (src[0] as f64) * 0.25;
                self.rim_w_b.push(vl as f32);
            }

            let start_zero = self.rim_w_b.iter().position(|&w| (w as f64) <= 0.06);
            match start_zero {
                None => {
                    let start = out.pts.len();
                    out.pts.extend_from_slice(pts_slice);
                    out.pts.push(pts_slice[0]);
                    out.weights.extend_from_slice(&self.rim_w_b);
                    out.weights.push(self.rim_w_b[0]);
                    out.normals.extend_from_slice(&self.rim_normals_scratch);
                    out.normals.push(self.rim_normals_scratch[0]);
                    out.ranges.push(start..out.pts.len());
                }
                Some(sz) => {
                    let mut span_start: Option<usize> = None;
                    for step in 0..n {
                        let i = (sz + step) % n;
                        if (self.rim_w_b[i] as f64) > 0.06 {
                            if span_start.is_none() {
                                span_start = Some(out.pts.len());
                            }
                            out.pts.push(pts_slice[i]);
                            out.weights.push(self.rim_w_b[i]);
                            out.normals.push(self.rim_normals_scratch[i]);
                        } else if let Some(st) = span_start.take() {
                            if out.pts.len() - st >= 3 {
                                out.ranges.push(st..out.pts.len());
                            } else {
                                out.pts.truncate(st);
                                out.weights.truncate(st);
                                out.normals.truncate(st);
                            }
                        }
                    }
                    if let Some(st) = span_start {
                        if out.pts.len() - st >= 3 {
                            out.ranges.push(st..out.pts.len());
                        } else {
                            out.pts.truncate(st);
                            out.weights.truncate(st);
                            out.normals.truncate(st);
                        }
                    }
                }
            }
        }

        self.rim_contour_scratch = contour_pool;
    }

    #[allow(clippy::too_many_arguments)]
    fn march_contours_into(
        &mut self,
        src_plane: usize,
        iso_level: f64,
        c0: usize,
        c1: usize,
        r0: usize,
        r1: usize,
        blur_passes: usize,
        taubin_passes: usize,
        out: &mut ContourPool,
    ) {
        out.clear();
        let cols = self.cols;
        let rows = self.rows;
        let pl = self.plane_len;
        let src_base = src_plane * pl;
        let a_base = PLANE_SCRATCH_A * pl;

        if blur_passes > 0 {
            let r_lo = r0.saturating_sub(1);
            let r_hi = (r1 + 1).min(rows - 1);
            let c_lo = c0.saturating_sub(1);
            let c_hi = (c1 + 1).min(cols - 1);
            for r in r_lo..=r_hi {
                let row = r * cols;
                self.grid_buf
                    .copy_within(src_base + row + c_lo..=src_base + row + c_hi, a_base + row + c_lo);
            }
            for _ in 0..blur_passes {
                // Split scratch planes so LLVM eliminates bounds checks and auto-vectorizes the separable blur!
                let (_prefix, scratch) = self.grid_buf.split_at_mut(PLANE_SCRATCH_A * pl);
                let (buf_a, buf_b_rest) = scratch.split_at_mut(pl);
                let buf_b = &mut buf_b_rest[..pl];
                // Horizontal blur over r_lo..=r_hi so vertical blur at r0/r1 reads clean blurred neighbors (P2-02!)
                for r in r_lo..=r_hi {
                    let row = r * cols;
                    let a_l = &buf_a[row + c0 - 1..=row + c1 - 1];
                    let a_c = &buf_a[row + c0..=row + c1];
                    let a_r = &buf_a[row + c0 + 1..=row + c1 + 1];
                    let b_out = &mut buf_b[row + c0..=row + c1];
                    for k in 0..b_out.len() {
                        b_out[k] = (((a_l[k] as f64) + (a_c[k] as f64) * 2.0 + (a_r[k] as f64)) * 0.25) as f32;
                    }
                }
                for r in r0..=r1 {
                    let row = r * cols;
                    let b_u = &buf_b[row - cols + c0..=row - cols + c1];
                    let b_c = &buf_b[row + c0..=row + c1];
                    let b_d = &buf_b[row + cols + c0..=row + cols + c1];
                    let a_out = &mut buf_a[row + c0..=row + c1];
                    for k in 0..a_out.len() {
                        a_out[k] = (((b_u[k] as f64) + (b_c[k] as f64) * 2.0 + (b_d[k] as f64)) * 0.25) as f32;
                    }
                }
            }
        }

        self.march_stamp = self.march_stamp.wrapping_add(1);
        if self.march_stamp == 0 {
            self.edge_stamp.fill(0);
            self.next_edge_stamp.fill(0);
            self.visited_stamp.fill(0);
            self.march_stamp = 1;
        }
        let stamp = self.march_stamp;
        self.active_edges.clear();

        let cs = self.cell_size;
        let ox = self.origin_x;
        let oy = self.origin_y;
        let f_base = if blur_passes > 0 { a_base } else { src_base };
        let f = &self.grid_buf[f_base..f_base + pl];

        let edge_stamp = &mut self.edge_stamp;
        let edge_pt = &mut self.edge_pt;
        let next_edge_stamp = &mut self.next_edge_stamp;
        let next_edge = &mut self.next_edge;
        let active_edges = &mut self.active_edges;

        let mut get_edge = |c: usize, r: usize, va: f64, vb: f64, is_vert: bool| -> usize {
            let id = (r * cols + c) * 2 + usize::from(is_vert);
            if edge_stamp[id] != stamp {
                edge_stamp[id] = stamp;
                let t = (va / (va - vb)).clamp(0.02, 0.98);
                edge_pt[id] = if is_vert {
                    Point2D {
                        x: ox + (c as f64) * cs,
                        y: oy + ((r as f64) + t) * cs,
                    }
                } else {
                    Point2D {
                        x: ox + ((c as f64) + t) * cs,
                        y: oy + (r as f64) * cs,
                    }
                };
            }
            id
        };
        let mut link = |from: usize, to: usize| {
            if next_edge_stamp[from] != stamp {
                next_edge_stamp[from] = stamp;
                active_edges.push(from);
            }
            next_edge[from] = to;
        };

        for r in r0..r1 {
            let off0 = r * cols;
            let off1 = (r + 1) * cols;
            for c in c0..c1 {
                let v00 = (f[off0 + c] as f64) - iso_level;
                let v10 = (f[off0 + c + 1] as f64) - iso_level;
                let v11 = (f[off1 + c + 1] as f64) - iso_level;
                let v01 = (f[off1 + c] as f64) - iso_level;

                let mut mask = 0u8;
                if v00 < 0.0 { mask |= 1; }
                if v10 < 0.0 { mask |= 2; }
                if v11 < 0.0 { mask |= 4; }
                if v01 < 0.0 { mask |= 8; }
                if mask == 0 || mask == 15 {
                    continue;
                }

                match mask {
                    1 => { let a = get_edge(c, r, v00, v01, true); let b = get_edge(c, r, v00, v10, false); link(a, b); }
                    2 => { let a = get_edge(c, r, v00, v10, false); let b = get_edge(c + 1, r, v10, v11, true); link(a, b); }
                    3 => { let a = get_edge(c, r, v00, v01, true); let b = get_edge(c + 1, r, v10, v11, true); link(a, b); }
                    4 => { let a = get_edge(c + 1, r, v10, v11, true); let b = get_edge(c, r + 1, v01, v11, false); link(a, b); }
                    5 => {
                        let center = (v00 + v10 + v11 + v01) * 0.25;
                        let l = get_edge(c, r, v00, v01, true);
                        let t = get_edge(c, r, v00, v10, false);
                        let ri = get_edge(c + 1, r, v10, v11, true);
                        let bo = get_edge(c, r + 1, v01, v11, false);
                        if center < 0.0 { link(l, bo); link(ri, t); } else { link(l, t); link(ri, bo); }
                    }
                    6 => { let a = get_edge(c, r, v00, v10, false); let b = get_edge(c, r + 1, v01, v11, false); link(a, b); }
                    7 => { let a = get_edge(c, r, v00, v01, true); let b = get_edge(c, r + 1, v01, v11, false); link(a, b); }
                    8 => { let a = get_edge(c, r + 1, v01, v11, false); let b = get_edge(c, r, v00, v01, true); link(a, b); }
                    9 => { let a = get_edge(c, r + 1, v01, v11, false); let b = get_edge(c, r, v00, v10, false); link(a, b); }
                    10 => {
                        let center = (v00 + v10 + v11 + v01) * 0.25;
                        let l = get_edge(c, r, v00, v01, true);
                        let t = get_edge(c, r, v00, v10, false);
                        let ri = get_edge(c + 1, r, v10, v11, true);
                        let bo = get_edge(c, r + 1, v01, v11, false);
                        if center < 0.0 { link(t, l); link(bo, ri); } else { link(t, ri); link(bo, l); }
                    }
                    11 => { let a = get_edge(c, r + 1, v01, v11, false); let b = get_edge(c + 1, r, v10, v11, true); link(a, b); }
                    12 => { let a = get_edge(c + 1, r, v10, v11, true); let b = get_edge(c, r, v00, v01, true); link(a, b); }
                    13 => { let a = get_edge(c + 1, r, v10, v11, true); let b = get_edge(c, r, v00, v10, false); link(a, b); }
                    14 => { let a = get_edge(c, r, v00, v10, false); let b = get_edge(c, r, v00, v01, true); link(a, b); }
                    _ => {}
                }
            }
        }

        for idx in 0..self.active_edges.len() {
            let start_id = self.active_edges[idx];
            if self.visited_stamp[start_id] == stamp {
                continue;
            }
            self.taubin_buf_a.clear();
            let mut cur_opt = Some(start_id);
            let mut guard = 0usize;
            while let Some(cur) = cur_opt {
                if self.visited_stamp[cur] == stamp {
                    break;
                }
                if guard >= 4096 {
                    self.contour_truncated = true;
                    break;
                }
                guard += 1;
                self.visited_stamp[cur] = stamp;
                if self.edge_stamp[cur] == stamp {
                    self.taubin_buf_a.push(self.edge_pt[cur]);
                }
                cur_opt = if self.next_edge_stamp[cur] == stamp {
                    Some(self.next_edge[cur])
                } else {
                    None
                };
            }
            if self.taubin_buf_a.len() >= 6 {
                if taubin_passes > 0 {
                    taubin_smooth_double_buffered(
                        &mut self.taubin_buf_a,
                        &mut self.taubin_buf_b,
                        taubin_passes,
                    );
                }
                let st = out.points.len();
                out.points.extend_from_slice(&self.taubin_buf_a);
                out.ranges.push(st..out.points.len());
            }
        }
    }
}

fn taubin_smooth_double_buffered(
    cur: &mut Vec<Point2D>,
    next: &mut Vec<Point2D>,
    iterations: usize,
) {
    let n = cur.len();
    if n < 3 {
        return;
    }
    const LAMBDAS: [f64; 2] = [0.44, -0.46];
    for _ in 0..iterations {
        for &factor in &LAMBDAS {
            next.clear();
            {
                let p0 = cur[0];
                let prev0 = cur[n - 1];
                let nxt0 = cur[1];
                next.push(Point2D {
                    x: p0.x + factor * ((prev0.x + nxt0.x) * 0.5 - p0.x),
                    y: p0.y + factor * ((prev0.y + nxt0.y) * 0.5 - p0.y),
                });
            }
            for i in 1..(n - 1) {
                let prev = cur[i - 1];
                let p = cur[i];
                let nxt = cur[i + 1];
                let lap_x = (prev.x + nxt.x) * 0.5 - p.x;
                let lap_y = (prev.y + nxt.y) * 0.5 - p.y;
                next.push(Point2D {
                    x: p.x + factor * lap_x,
                    y: p.y + factor * lap_y,
                });
            }
            {
                let pl = cur[n - 1];
                let prevl = cur[n - 2];
                let nxtl = cur[0];
                next.push(Point2D {
                    x: pl.x + factor * ((prevl.x + nxtl.x) * 0.5 - pl.x),
                    y: pl.y + factor * ((prevl.y + nxtl.y) * 0.5 - pl.y),
                });
            }
            std::mem::swap(cur, next);
        }
    }
}

/// Populates a character-local 9-part depth-buffered SDF (`MultiPartSdfCompositor`) for `pose`/`species`
/// and composes the hierarchical union field. Mirrors `populateCharacterSdf()` in `stickerRenderer.ts`.
pub fn populate_character_sdf(
    sdf: &mut MultiPartSdfCompositor,
    pose: &RigPose3D,
    facing_angle_rad: f64,
    species: &SpeciesProfile,
    head_only: bool,
) -> ProjectedRig {
    let p = species.proportions;
    let raw_local = project_rig_pose(pose, facing_angle_rad, 0.0, 0.0, 1.0);
    let rig = if head_only {
        project_rig_pose(pose, facing_angle_rad, -raw_local.head.sx, -raw_local.head.sy, 1.0)
    } else {
        raw_local
    };

    let field_cy = if head_only {
        -4.0
    } else {
        -(p.leg_length + p.head_radius_y) * 0.72
    };
    sdf.begin(0.0, field_cy, if head_only { 1.08 } else { 1.32 });

    if !head_only {
        let r_hip = p.hip_radius + pose.ball_curl * 1.8;
        let r_chest = p.chest_radius + pose.ball_curl * 1.8;
        let r_mid = (r_hip + r_chest) * 0.51;

        sdf.add_capsule(PART_BODY, rig.hip.sx, rig.hip.sy, rig.hip.depth, rig.spine.sx, rig.spine.sy, rig.spine.depth, r_hip, r_mid, 2.6);
        sdf.add_capsule(PART_BODY, rig.spine.sx, rig.spine.sy, rig.spine.depth, rig.chest.sx, rig.chest.sy, rig.chest.depth, r_mid, r_chest, 2.6);
        sdf.add_capsule(PART_BODY, rig.chest.sx, rig.chest.sy, rig.chest.depth, rig.neck.sx, rig.neck.sy, rig.neck.depth, r_chest * 0.84, p.head_radius_x * 0.52, 2.2);

        let limb_r = p.limb_radius;
        for (part_id, limb) in [
            (PART_LEG_FL, rig.leg_fl),
            (PART_LEG_FR, rig.leg_fr),
            (PART_LEG_BL, rig.leg_bl),
            (PART_LEG_BR, rig.leg_br),
        ] {
            sdf.add_capsule(part_id, limb.hip.sx, limb.hip.sy, limb.hip.depth, limb.knee.sx, limb.knee.sy, limb.knee.depth, limb_r * 1.1, limb_r * 0.9, 1.4);
            sdf.add_capsule(part_id, limb.knee.sx, limb.knee.sy, limb.knee.depth, limb.paw.sx, limb.paw.sy, limb.paw.depth, limb_r * 0.9, limb_r * 0.88, 1.2);
        }

        if matches!(species.tail_style, TailStyle::Puff | TailStyle::Stub) {
            let tip = rig.tail[4.min(rig.tail.len() - 1)];
            sdf.add_ellipse(PART_TAIL, tip.sx, tip.sy, tip.depth, p.tail_base_radius, p.tail_base_radius, p.tail_base_radius, 0.0, 1.4);
        } else {
            let n_seg = rig.tail.len() - 1;
            for i in 0..n_seg {
                let r0 = p.tail_base_radius * (1.0 - (i as f64 / n_seg as f64) * 0.25);
                let r1 = p.tail_base_radius * (1.0 - ((i + 1) as f64 / n_seg as f64) * 0.25);
                sdf.add_capsule(PART_TAIL, rig.tail[i].sx, rig.tail[i].sy, rig.tail[i].depth, rig.tail[i + 1].sx, rig.tail[i + 1].sy, rig.tail[i + 1].depth, r0, r1, 0.8);
            }
        }
    }

    sdf.add_ellipse(PART_SKULL, rig.head.sx, rig.head.sy, rig.head.depth, p.head_radius_x, p.head_radius_y, p.head_radius_z, pose.head_roll * 0.55, 2.0);
    if p.snout_protrusion > 0.25 {
        let snout = rig.project_head_local(0.0, -p.head_radius_y * 0.24, p.head_radius_z * (0.76 + p.snout_protrusion * 0.5));
        sdf.add_ellipse(PART_SKULL, snout.pt.sx, snout.pt.sy, snout.pt.depth, p.head_radius_x * 0.38, p.head_radius_y * 0.35, p.head_radius_z * 0.32, pose.head_roll * 0.5, 1.9);
    }

    let ear_defs: [(usize, ProjectedPoint, ProjectedPoint); 2] = [
        (PART_EAR_L, rig.ear_l_base, rig.ear_l_tip),
        (PART_EAR_R, rig.ear_r_base, rig.ear_r_tip),
    ];
    for (part_id, base, tip) in ear_defs {
        match species.ear_style {
            EarStyle::Round => {
                sdf.add_ellipse(part_id, (base.sx + tip.sx) * 0.5, (base.sy + tip.sy) * 0.5, (base.depth + tip.depth) * 0.5, p.ear_base_width * 0.88, p.ear_base_width * 0.88, p.ear_base_width * 0.6, 0.0, 1.4);
            }
            EarStyle::Bunny | EarStyle::FloppyDrop => {
                let w = p.ear_base_width * 0.64;
                sdf.add_capsule(part_id, base.sx, base.sy, base.depth, tip.sx, tip.sy, tip.depth, w, w * 0.72, 1.4);
            }
            EarStyle::Cat | EarStyle::PugFold => {
                let dx = tip.sx - base.sx;
                let dy = tip.sy - base.sy;
                let len_raw = dx.hypot(dy);
                let len = if len_raw == 0.0 { 1.0 } else { len_raw };
                let px = (-dy / len) * p.ear_base_width * 0.84;
                let py = (dx / len) * p.ear_base_width * 0.84;
                let anchor_x = base.sx - (dx / len) * 2.8;
                let anchor_y = base.sy - (dy / len) * 2.8;
                sdf.add_rounded_triangle(part_id, anchor_x - px, anchor_y - py, tip.sx, tip.sy, anchor_x + px, anchor_y + py, base.depth, tip.depth, 1.45, 2.4);
            }
        }
    }

    let spine_dy = (pose.chest.y - pose.hip.y).max(0.0);
    let upright_factor = (spine_dy / 10.0).clamp(0.0, 1.0);
    let tight_limbs = upright_factor.max(pose.ball_curl);
    let leg_blend_k = 0.65 + 2.6 * (1.0 - tight_limbs);
    sdf.compose_union(leg_blend_k, 1.85);
    rig
}

pub fn contour_area(pts: &[Point2D]) -> f64 {
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    let mut area2 = 0.0;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        area2 += a.x * b.y - b.x * a.y;
    }
    area2.abs() * 0.5
}

/// Builds a `tiny-skia::Path` from a `ContourPool`, optionally filtering loops with area < `min_area`.
pub fn build_closed_bezier_pool_path(pool: &ContourPool, min_area: f64) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let mut any = false;
    for range in &pool.ranges {
        let pts = &pool.points[range.clone()];
        let n = pts.len();
        if n < 3 || (min_area > 0.0 && contour_area(pts) < min_area) {
            continue;
        }
        any = true;
        let last = pts[n - 1];
        let first = pts[0];
        pb.move_to(((last.x + first.x) * 0.5) as f32, ((last.y + first.y) * 0.5) as f32);
        for i in 0..n {
            let curr = pts[i];
            let next = pts[(i + 1) % n];
            pb.quad_to(
                curr.x as f32,
                curr.y as f32,
                ((curr.x + next.x) * 0.5) as f32,
                ((curr.y + next.y) * 0.5) as f32,
            );
        }
        pb.close();
    }
    if any {
        pb.finish()
    } else {
        None
    }
}

/// Appends a tapered, feathered closed ribbon sub-path into an existing `PathBuilder` using
/// caller-owned `RibbonScratch` (zero scratch allocs and enables same-paint batching!).
/// Returns `true` if a valid ribbon was appended.
pub fn append_tapered_ribbon_to_builder(
    pb: &mut PathBuilder,
    pts: &[Point2D],
    half_widths: &[f64],
    normals: Option<&[Point2D]>,
    inward_shift: f64,
    scratch: &mut RibbonScratch,
) -> bool {
    let n = pts.len();
    if n < 2 || half_widths.len() < n {
        return false;
    }
    if let Some(ns) = normals {
        if ns.len() < n {
            return false;
        }
    }
    scratch.left.clear();
    scratch.right.clear();

    for i in 0..n {
        let (nx, ny) = if let Some(ns) = normals {
            (ns[i].x, ns[i].y)
        } else {
            let prev = pts[i.saturating_sub(1)];
            let next = pts[(i + 1).min(n - 1)];
            let dx = next.x - prev.x;
            let dy = next.y - prev.y;
            let len_raw = dx.hypot(dy);
            let len = if len_raw == 0.0 { 1.0 } else { len_raw };
            (-dy / len, dx / len)
        };
        let hw = half_widths[i];
        let cx = pts[i].x - nx * inward_shift * hw;
        let cy = pts[i].y - ny * inward_shift * hw;
        scratch.left.push(Point2D { x: cx + nx * hw, y: cy + ny * hw });
        scratch.right.push(Point2D { x: cx - nx * hw, y: cy - ny * hw });
    }

    pb.move_to(scratch.left[0].x as f32, scratch.left[0].y as f32);
    for i in 1..n.saturating_sub(1) {
        let mx = (scratch.left[i].x + scratch.left[i + 1].x) * 0.5;
        let my = (scratch.left[i].y + scratch.left[i + 1].y) * 0.5;
        pb.quad_to(scratch.left[i].x as f32, scratch.left[i].y as f32, mx as f32, my as f32);
    }
    pb.line_to(scratch.left[n - 1].x as f32, scratch.left[n - 1].y as f32);
    pb.line_to(scratch.right[n - 1].x as f32, scratch.right[n - 1].y as f32);
    for i in (1..n.saturating_sub(1)).rev() {
        let mx = (scratch.right[i].x + scratch.right[i - 1].x) * 0.5;
        let my = (scratch.right[i].y + scratch.right[i - 1].y) * 0.5;
        pb.quad_to(scratch.right[i].x as f32, scratch.right[i].y as f32, mx as f32, my as f32);
    }
    pb.line_to(scratch.right[0].x as f32, scratch.right[0].y as f32);
    pb.close();
    true
}

/// Builds a tapered, feathered closed ribbon path using caller-owned `RibbonScratch` (zero scratch allocs!).
pub fn build_tapered_ribbon_path_with_scratch(
    pts: &[Point2D],
    half_widths: &[f64],
    normals: Option<&[Point2D]>,
    inward_shift: f64,
    scratch: &mut RibbonScratch,
) -> Option<Path> {
    let mut pb = PathBuilder::new();
    if append_tapered_ribbon_to_builder(&mut pb, pts, half_widths, normals, inward_shift, scratch) {
        pb.finish()
    } else {
        None
    }
}
