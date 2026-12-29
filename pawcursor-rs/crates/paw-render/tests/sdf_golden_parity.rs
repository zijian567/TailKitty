//! M3 SDF Occlusion Golden Parity (RFC Clause F1: 0 flips, 3 independent mutant killers!)
//! + Full 80-pose production query stream & dual-contour topology verification
//! + Tight-bounds 100% pixel enclosure, `sub_mask` reuse invariance, rollover & color hardening

use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
use paw_core::controller::{ClickRipple, PetController, TargetRipple};
use paw_core::rig3d::{PawImpactVfx, PawSide};
use paw_core::species::{BLACK_CAT, BLACK_CAT_ID, RENDER_SCALE};
use paw_core::types::{ClipId, Direction8, PetSettings, CLIP_LIST};
use paw_core::PhysicalDirtyRect;
use paw_render::glyphs::{build_elliptical_arc_path, parse_hex_color_checked};
use paw_render::layout::{BgSlotPlan, OverlayLayoutEngine, MAX_BG_FX_SLOTS, MAX_TOTAL_WORLD_FX_WINDOWS};
use paw_render::sdf::{
    populate_character_sdf, sd_triangle_2d, ContourPool, MultiPartSdfCompositor, RimSpanPool,
    PART_LEG_FR,
};
use paw_render::sticker::{
    click_ripple_max_bounds, render_click_ripples, render_paw_impact_ticks_in_window,
    render_target_ripple, round_to_fixed_js, RenderPetOptions, StickerRenderer,
};
use paw_render::CpuFrameBuffer;
use serde::Deserialize;
use std::path::PathBuf;
use tiny_skia::Pixmap;

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden")
        .join(name)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoldenOcclusionQuery {
    query_index: usize,
    x: f64,
    y: f64,
    depth: f64,
    exclude_mask: u32,
    bias: f64,
    occluded: bool,
    max_other_depth: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoldenOcclusionPose {
    tag: String,
    species_id: String,
    clip_id: String,
    direction: String,
    angle_rad: f64,
    phase: f64,
    origin_x: f64,
    origin_y: f64,
    cell_size: f64,
    fur_loop_count: usize,
    fur_area: f64,
    sticker_loop_count: usize,
    sticker_area: f64,
    total_query_count: usize,
    queries: Vec<GoldenOcclusionQuery>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SdfOcclusionGolden {
    schema_version: u32,
    f32_addr_mutant_kill_flips: usize,
    f32_thresh_mutant_kill_flips: usize,
    critical_f1_poses: Vec<GoldenOcclusionPose>,
    grid_pose_count: usize,
    total_queries: usize,
    grid_poses: Vec<GoldenOcclusionPose>,
}

#[test]
fn sd_triangle_2d_matches_cw_ccw_degenerate_and_cat_ear() {
    let ccw_in = sd_triangle_2d(0.0, 1.0, -4.0, 0.0, 4.0, 0.0, 0.0, 6.0);
    let ccw_out = sd_triangle_2d(0.0, 9.0, -4.0, 0.0, 4.0, 0.0, 0.0, 6.0);
    assert!(ccw_in < -0.5, "ccw_in={ccw_in}");
    assert!(ccw_out > 2.5, "ccw_out={ccw_out}");

    let cw_in = sd_triangle_2d(0.0, 1.0, 0.0, 6.0, 4.0, 0.0, -4.0, 0.0);
    let cw_out = sd_triangle_2d(0.0, 9.0, 0.0, 6.0, 4.0, 0.0, -4.0, 0.0);
    assert!((cw_in - ccw_in).abs() < 1e-6);
    assert!((cw_out - ccw_out).abs() < 1e-6);

    let deg = sd_triangle_2d(2.0, 0.0, 0.0, 0.0, 4.0, 0.0, 8.0, 0.0);
    assert!(deg.is_finite() && deg >= 0.0);

    let ear_in = sd_triangle_2d(-5.2, -14.0, -9.0, -10.0, -5.0, -21.0, -1.8, -11.0);
    let ear_out = sd_triangle_2d(-14.0, -14.0, -9.0, -10.0, -5.0, -21.0, -1.8, -11.0);
    assert!(ear_in < -1.0 && ear_out > 3.0);
}

#[test]
fn golden_sdf_occlusion_zero_flips_and_kills_three_independent_mutants() {
    let raw = std::fs::read_to_string(golden_path("sdf_occlusion_golden.json"))
        .expect("read sdf_occlusion_golden.json");
    let golden: SdfOcclusionGolden =
        serde_json::from_str(&raw).expect("parse sdf_occlusion_golden.json");
    assert_eq!(golden.schema_version, 3, "expected schemaVersion=3 golden");

    let mut renderer = StickerRenderer::new();
    let dyn_default = ClipEvalDynamics::default();

    // 1. Verify ALL 3 critical RFC F1 poses against FULL production `StickerRenderer` query streams!
    assert_eq!(golden.critical_f1_poses.len(), 3);
    let mut total_critical_queries = 0usize;
    let mut addr_only_mutant_kills = 0usize;
    let mut thresh_only_mutant_kills = 0usize;

    for cp in &golden.critical_f1_poses {
        assert_eq!(cp.species_id, BLACK_CAT_ID);
        let sp = &BLACK_CAT;
        let clip = ClipId::from_str(&cp.clip_id).unwrap();
        let pose = evaluate_clip_pose(clip, cp.phase, sp, &dyn_default);
        let options = RenderPetOptions::new(&pose, cp.angle_rad, sp, 0.0, 0.0, 1.0);
        let report =
            renderer.collect_production_occlusion(&pose, cp.angle_rad, sp, false, options.outline_width);

        assert!((report.origin_x - cp.origin_x).abs() < 1e-9, "{}: originX", cp.tag);
        assert!((report.origin_y - cp.origin_y).abs() < 1e-9, "{}: originY", cp.tag);
        assert!((report.cell_size - cp.cell_size).abs() < 1e-9, "{}: cellSize", cp.tag);
        assert_eq!(report.fur_loop_count, cp.fur_loop_count, "{}: furLoopCount", cp.tag);
        assert_eq!(report.sticker_loop_count, cp.sticker_loop_count, "{}: stickerLoopCount", cp.tag);
        assert!(
            (report.fur_area - cp.fur_area).abs() < 1e-5,
            "{}: furArea got={} want={}",
            cp.tag,
            report.fur_area,
            cp.fur_area
        );
        assert!(
            (report.sticker_area - cp.sticker_area).abs() < 1e-5,
            "{}: stickerArea got={} want={}",
            cp.tag,
            report.sticker_area,
            cp.sticker_area
        );
        assert_eq!(
            report.queries.len(),
            cp.total_query_count,
            "{}: production query count mismatch got={} want={}",
            cp.tag,
            report.queries.len(),
            cp.total_query_count
        );
        assert_eq!(report.queries.len(), cp.queries.len());

        for (idx, (got, want)) in report.queries.iter().zip(cp.queries.iter()).enumerate() {
            total_critical_queries += 1;
            assert_eq!(want.query_index, idx);
            assert!(
                got.x.is_finite()
                    && got.y.is_finite()
                    && got.depth.is_finite()
                    && got.bias.is_finite()
                    && got.max_other_depth.is_finite(),
                "{}[{idx}]: non-finite query field",
                cp.tag
            );
            assert!(
                (got.x - want.x).abs() < 1e-9 && (got.y - want.y).abs() < 1e-9,
                "{}[{idx}]: coord mismatch got=({}, {}) want=({}, {})",
                cp.tag,
                got.x,
                got.y,
                want.x,
                want.y
            );
            assert!(
                (got.depth - want.depth).abs() < 1e-9
                    && (got.bias - want.bias).abs() < 1e-9
                    && got.exclude_mask == want.exclude_mask,
                "{}[{idx}]: depth/bias/mask mismatch",
                cp.tag
            );
            assert!(
                (got.max_other_depth - want.max_other_depth).abs() < 1e-5,
                "{}[{idx}]: maxOtherDepth mismatch got={} want={}",
                cp.tag,
                got.max_other_depth,
                want.max_other_depth
            );
            assert_eq!(
                got.occluded, want.occluded,
                "{}[{idx}]: OCCLUSION FLIP! got={} want={} otherD={} wantOtherD={} depth={} bias={}",
                cp.tag,
                got.occluded,
                want.occluded,
                got.max_other_depth,
                want.max_other_depth,
                got.depth,
                got.bias
            );

            // Mutant 1 (Addressing-only f32, f64 threshold):
            let c32 = paw_core::types::js_round(
                ((got.x as f32 - renderer.sdf.origin_x as f32) / (renderer.sdf.cell_size as f32))
                    as f64,
            );
            let r32 = paw_core::types::js_round(
                ((got.y as f32 - renderer.sdf.origin_y as f32) / (renderer.sdf.cell_size as f32))
                    as f64,
            );
            let x32 = renderer.sdf.origin_x + c32 * renderer.sdf.cell_size;
            let y32 = renderer.sdf.origin_y + r32 * renderer.sdf.cell_size;
            let occ_addr32 =
                renderer.sdf.max_other_depth(x32, y32, got.exclude_mask) > got.depth + got.bias;
            if occ_addr32 != want.occluded {
                addr_only_mutant_kills += 1;
            }

            // Mutant 2 (Threshold-only f32, exact f64 addressing):
            let occ_thresh32 =
                (got.max_other_depth as f32) > ((got.depth as f32) + (got.bias as f32));
            if occ_thresh32 != want.occluded {
                thresh_only_mutant_kills += 1;
            }
        }
    }
    assert!(
        addr_only_mutant_kills >= 2 && addr_only_mutant_kills == golden.f32_addr_mutant_kill_flips,
        "addressing-only f32 mutant kills mismatch: got={addr_only_mutant_kills} want={}",
        golden.f32_addr_mutant_kill_flips
    );
    assert!(
        thresh_only_mutant_kills >= 1
            && thresh_only_mutant_kills == golden.f32_thresh_mutant_kill_flips,
        "threshold-only f32 mutant kills mismatch: got={thresh_only_mutant_kills} want={}",
        golden.f32_thresh_mutant_kill_flips
    );

    // Mutant 3 (Rounding-boundary mutant: naive `(x + 0.5).floor()` vs exact ES262 `js_round`, P1-05!):
    let mut round_sdf = MultiPartSdfCompositor::new(96, 96);
    round_sdf.begin(47.5, 47.5, 1.0); // origin_x = 0.0, origin_y = 0.0, cell_size = 1.0
    round_sdf.add_ellipse(0, 1.0, 1.0, 5.0, 1.0, 1.0, 1.0, 0.0, 0.0);
    let edge_x = 0.49999999999999994_f64;
    let prod_occ = round_sdf.is_occluded(edge_x, 1.0, 0.0, 0, 0.0);
    assert!(
        !prod_occ,
        "ES262 js_round(0.49999999999999994)=0 must address empty col 0 (unoccluded)"
    );
    let naive_c = (edge_x + 0.5).floor();
    let naive_occ = round_sdf.max_other_depth(naive_c, 1.0, 0) > 0.0;
    assert!(
        naive_occ,
        "Mutant 3 proof failed: naive (x+0.5).floor() must flip to col 1 (occluded)"
    );

    // 2. Verify ALL 80 grid poses via FULL production `collect_production_occlusion()`!
    //    Checks production query count, sampled query stream parity, AND BOTH fur + sticker contours!
    let mut total_grid_queries = 0usize;
    let mut max_fur_area_diff = 0.0f64;
    let mut max_sticker_area_diff = 0.0f64;

    assert_eq!(golden.grid_pose_count, 80);
    assert_eq!(golden.grid_poses.len(), golden.grid_pose_count);
    for gp in &golden.grid_poses {
        assert_eq!(gp.species_id, BLACK_CAT_ID);
        let sp = &BLACK_CAT;
        let clip = ClipId::from_str(&gp.clip_id).unwrap();
        let pose = evaluate_clip_pose(clip, gp.phase, sp, &dyn_default);
        let options = RenderPetOptions::new(&pose, gp.angle_rad, sp, 0.0, 0.0, 1.0);
        let report =
            renderer.collect_production_occlusion(&pose, gp.angle_rad, sp, false, options.outline_width);

        assert_eq!(
            report.queries.len(),
            gp.total_query_count,
            "GRID query count mismatch on {}:{}:{}",
            gp.species_id,
            gp.clip_id,
            gp.direction
        );
        assert_eq!(
            gp.queries.len(),
            gp.total_query_count,
            "GRID fixture must contain ALL production queries (100% coverage) on {}:{}:{}",
            gp.species_id,
            gp.clip_id,
            gp.direction
        );
        assert_eq!(
            report.fur_loop_count, gp.fur_loop_count,
            "GRID furLoopCount mismatch on {}:{}:{}",
            gp.species_id, gp.clip_id, gp.direction
        );
        assert_eq!(
            report.sticker_loop_count, gp.sticker_loop_count,
            "GRID stickerLoopCount mismatch on {}:{}:{}",
            gp.species_id, gp.clip_id, gp.direction
        );

        let f_diff = (report.fur_area - gp.fur_area).abs();
        let s_diff = (report.sticker_area - gp.sticker_area).abs();
        max_fur_area_diff = max_fur_area_diff.max(f_diff);
        max_sticker_area_diff = max_sticker_area_diff.max(s_diff);
        assert!(
            f_diff < 1e-5,
            "GRID furArea mismatch on {}:{}:{}: got={} want={}",
            gp.species_id,
            gp.clip_id,
            gp.direction,
            report.fur_area,
            gp.fur_area
        );
        assert!(
            s_diff < 1e-5,
            "GRID stickerArea mismatch on {}:{}:{}: got={} want={}",
            gp.species_id,
            gp.clip_id,
            gp.direction,
            report.sticker_area,
            gp.sticker_area
        );

        for (idx, q) in gp.queries.iter().enumerate() {
            assert_eq!(q.query_index, idx);
            total_grid_queries += 1;
            let got = report
                .queries
                .get(q.query_index)
                .unwrap_or_else(|| panic!("missing query_index {} on {}", q.query_index, gp.tag));
            assert!(
                (got.x - q.x).abs() < 1e-9
                    && (got.y - q.y).abs() < 1e-9
                    && (got.depth - q.depth).abs() < 1e-9
                    && (got.bias - q.bias).abs() < 1e-9
                    && got.exclude_mask == q.exclude_mask,
                "GRID query stream drift on {} q[{}]",
                gp.tag,
                q.query_index
            );
            assert!(
                (got.max_other_depth - q.max_other_depth).abs() < 1e-5,
                "GRID maxOtherDepth mismatch on {} q[{}]",
                gp.tag,
                q.query_index
            );
            assert_eq!(
                got.occluded, q.occluded,
                "GRID OCCLUSION FLIP on {} q[{}]!",
                gp.tag, q.query_index
            );
        }
    }

    assert_eq!(total_grid_queries, 107);
    assert_eq!(total_critical_queries, 6);
    assert_eq!(golden.total_queries, total_grid_queries + total_critical_queries);
    eprintln!(
        "[M3 paw-render] sdf_occlusion_golden PASS: 0 flips across {total_critical_queries} critical F1 queries + {total_grid_queries} FULL production grid queries (80 poses, 100% coverage), mutants killed: addr={addr_only_mutant_kills}, thresh={thresh_only_mutant_kills}, round=1, max_fur_diff={max_fur_area_diff:.3e}, max_sticker_diff={max_sticker_area_diff:.3e}"
    );
}

#[test]
fn sdf_robustness_rollover_rim_precision_color_and_mask_reuse() {
    // 1. Forced march_stamp rollover at u32::MAX -> must match normal extraction identically (P2-03!)
    let sp = &BLACK_CAT;
    let pose = evaluate_clip_pose(ClipId::Walk, 0.25, sp, &ClipEvalDynamics::default());
    let mut sdf = MultiPartSdfCompositor::new(96, 96);
    let mut pool_a = ContourPool::with_capacity(4096, 32);
    let mut pool_b = ContourPool::with_capacity(4096, 32);
    let angle = Direction8::DownRight.angle_rad();
    let opts = RenderPetOptions::new(&pose, angle, sp, 0.0, 0.0, RENDER_SCALE);
    populate_character_sdf(&mut sdf, &pose, angle, sp, false);
    sdf.extract_union_contours_into(opts.outline_width, 2, 3, &mut pool_a);
    sdf.set_march_stamp_for_test(u32::MAX);
    sdf.extract_union_contours_into(opts.outline_width, 2, 3, &mut pool_b);
    assert_eq!(pool_a.ranges, pool_b.ranges);
    assert_eq!(pool_a.points, pool_b.points);
    assert!(!sdf.contour_truncated);

    // 2. P2-01 / P2-R3-06: two overlapping flat discs isolate rim precision from animal poses.
    // The body depth puts the first weight one f32 step above the 0.06 cutoff.
    // Keeping raw or smoothed weights in f64 drops that point, leaving only six.
    sdf.begin(0.0, 0.0, 1.0);
    sdf.add_ellipse(
        paw_render::sdf::PART_BODY,
        0.0,
        0.0,
        0.038_308_725,
        3.0,
        3.0,
        0.0,
        0.0,
        0.0,
    );
    sdf.add_ellipse(PART_LEG_FR, 1.0, 0.5, 3.8, 2.0, 2.0, 0.0, 0.0, 0.0);
    sdf.compose_union(0.0, 0.0);
    let mut rims = RimSpanPool::with_capacity(1024, 32);
    sdf.extract_part_rim_spans_into(PART_LEG_FR, 0, 2.6, 6.5, &mut rims);
    assert_eq!(rims.ranges.len(), 1, "expected 1 rim span on overlapping discs");
    assert_eq!(rims.weights.len(), 7, "P2-01 f32 rim weight span must have exact length 7");
    assert_eq!(
        rims.weights[0].to_bits(),
        0x3d75c290,
        "P2-R3-06 exact f32 rim boundary bit pin mismatch: got=0x{:08x} ({})",
        rims.weights[0].to_bits(),
        rims.weights[0]
    );
    for &w in &rims.weights {
        assert!(w.is_finite() && (w as f64) > 0.06);
    }

    // P2-R3-02: Exact ES262 `Number.prototype.toFixed` ties-away-from-zero parity!
    assert_eq!(round_to_fixed_js(0.5625, 3), 0.563, "0.5625 toFixed(3) must round half away from zero to 0.563");
    assert_eq!(
        round_to_fixed_js(0.9 * (1.0 - 0.4425 / 0.5), 3),
        0.103,
        "0.9*(1 - 0.4425/0.5) toFixed(3) must equal 0.103"
    );
    assert_eq!(round_to_fixed_js(0.0005, 3), 0.001);
    assert_eq!(round_to_fixed_js(0.0015, 3), 0.002);
    assert_eq!(round_to_fixed_js(0.0025, 3), 0.003);

    // P2-R3-03: Clockwise arc helper terminates in O(1) AND preserves non-degenerate geometry on huge finite start_angle=1e9!
    let huge_arc = build_elliptical_arc_path(0.0, 0.0, 10.0, 10.0, 1e9_f32, 0.0)
        .expect("huge_arc(1e9) must build valid path");
    let hb = huge_arc.bounds();
    assert!(
        hb.width() > 5.0 && hb.height() > 5.0,
        "P2-R3-03 huge_arc(1e9) collapsed geometrically: bounds={:?}",
        hb
    );

    // 3. Color parser safety (P1-14: no UTF-8 panic, rejects 5/7-digit, accepts #f008, empty custom preserves the palette)
    assert!(parse_hex_color_checked("#猫", None).is_none());
    assert!(parse_hex_color_checked("#12345", None).is_none());
    assert!(parse_hex_color_checked("#1234567", None).is_none());
    let rgba4 = parse_hex_color_checked("#f008", None).expect("#f008 valid CSS 4-digit hex");
    assert!((rgba4.red() - 1.0).abs() < 1e-5 && (rgba4.alpha() - (136.0 / 255.0)).abs() < 1e-4);

    let mut r1 = StickerRenderer::new();
    let mut r2 = StickerRenderer::new();
    let mut p1 = Pixmap::new(256, 256).unwrap();
    let mut p2 = Pixmap::new(256, 256).unwrap();
    let opts_none = RenderPetOptions::new(&pose, Direction8::DownRight.angle_rad(), sp, 128.0, 160.0, RENDER_SCALE);
    let mut opts_empty = opts_none.clone();
    opts_empty.custom_primary_color = Some("");
    r1.render_to_pixmap(&mut p1, 1.0, &opts_none);
    r2.render_to_pixmap(&mut p2, 1.0, &opts_empty);
    assert_eq!(p1.data(), p2.data(), "empty custom_primary_color must preserve the default coat");

    // 4. Reused vs fresh renderer pixel-identical check for fur_mask & sub_mask at fractional DPRs & clipped faces (P2-04!)
    let mut reused = StickerRenderer::new();
    let poses = [
        (ClipId::Meow, 0.45, 96.0, 110.0),     // open mouth + tongue + fangs
        (ClipId::Idle, 0.15, 96.0, 110.0),     // golden eye rings
        (ClipId::Sleep, 0.30, 8.0, 18.0),      // partially clipped off top-left edge
        (ClipId::Meow, 0.50, -400.0, -400.0),  // completely offscreen
        (ClipId::Walk, 0.33, 96.0, 118.0),     // back on-screen after offscreen
    ];
    for dpr in [1.0f32, 1.25, 1.5, 2.0] {
        let pw = (192.0 * dpr).round() as u32;
        let ph = (192.0 * dpr).round() as u32;
        for &(clip, ph_val, cx, gy) in &poses {
            let p = evaluate_clip_pose(clip, ph_val, sp, &ClipEvalDynamics::default());
            let opts = RenderPetOptions::new(&p, Direction8::DownRight.angle_rad(), sp, cx, gy, RENDER_SCALE);
            let mut pix_reused = Pixmap::new(pw, ph).unwrap();
            let mut pix_fresh = Pixmap::new(pw, ph).unwrap();
            reused.render_to_pixmap(&mut pix_reused, dpr, &opts);
            let mut fresh = StickerRenderer::new();
            fresh.render_to_pixmap(&mut pix_fresh, dpr, &opts);
            assert_eq!(
                pix_reused.data(),
                pix_fresh.data(),
                "Reused mask diverged from fresh at dpr={dpr}, clip={clip:?}, pos=({cx},{gy})"
            );
        }
    }

    // 5. Legacy bounds JS rounding parity at half-tie (P2-17: scale=1, cx=96.5 -> x=-20)
    let opts_tie = RenderPetOptions::new(&pose, 0.0, sp, 96.5, 100.0, 1.0);
    let mut dummy = Pixmap::new(32, 32).unwrap();
    let res_tie = reused.render_to_pixmap(&mut dummy, 1.0, &opts_tie);
    assert_eq!(res_tie.legacy_bounds.x, -20.0);

    // 6. Target ripple NaN guard (P2-16)
    let mut rbuf = CpuFrameBuffer::new(32, 32, 1.0);
    render_target_ripple(
        &mut rbuf,
        TargetRipple {
            x: 16.0,
            y: 16.0,
            alpha: f64::NAN,
        },
        0.0,
        0.0,
    );
    assert!(rbuf.rgba_bytes().iter().all(|&b| b == 0));
}

#[test]
#[should_panic(expected = "dst_stride_bytes")]
fn bgra_dirty_export_rejects_undersized_stride() {
    let buf = CpuFrameBuffer::new(4, 4, 1.0);
    let mut dst = vec![0u8; 16];
    buf.write_premultiplied_bgra_dirty(
        &mut dst,
        4,
        PhysicalDirtyRect {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        },
    );
}

#[test]
fn tight_bounds_encloses_100_percent_of_drawn_pixels() {
    let mut renderer = StickerRenderer::new();
    let mut buf = CpuFrameBuffer::new(320, 320, 2.0);
    let dyn_default = ClipEvalDynamics::default();

    let assert_encloses = |renderer: &mut StickerRenderer,
                           buf: &mut CpuFrameBuffer,
                           opts: &RenderPetOptions<'_>,
                           label: &str| {
        buf.clear_transparent();
        let res = renderer.render(buf, opts);
        let dpr = buf.scale_factor();
        let pw = buf.physical_width() as usize;
        let ph = buf.physical_height() as usize;
        let data = buf.rgba_bytes();

        let b_x0 = (res.tight_bounds.x * dpr).floor() as i32;
        let b_y0 = (res.tight_bounds.y * dpr).floor() as i32;
        let b_x1 = ((res.tight_bounds.x + res.tight_bounds.width) * dpr).ceil() as i32;
        let b_y1 = ((res.tight_bounds.y + res.tight_bounds.height) * dpr).ceil() as i32;

        let mut min_px = i32::MAX;
        let mut min_py = i32::MAX;
        let mut max_px = i32::MIN;
        let mut max_py = i32::MIN;
        for y in 0..ph {
            let row = y * pw * 4;
            for x in 0..pw {
                if data[row + x * 4 + 3] > 0 {
                    min_px = min_px.min(x as i32);
                    min_py = min_py.min(y as i32);
                    max_px = max_px.max(x as i32);
                    max_py = max_py.max(y as i32);
                }
            }
        }
        assert!(min_px <= max_px, "{label}: expected non-empty render");
        assert!(
            min_px >= b_x0 && min_py >= b_y0 && max_px < b_x1 && max_py < b_y1,
            "{label}: drawn pixels [{min_px}..={max_px}, {min_py}..={max_py}] exceeded tight_bounds [{b_x0}..{b_x1}, {b_y0}..{b_y1}]!"
        );
    };

    // Exercise the raised paw silhouette with and without ground shadow.
    let cat = &BLACK_CAT;
    let paw_pose = evaluate_clip_pose(ClipId::RightPaw, 0.8, cat, &dyn_default);
    for shadow in [false, true] {
        let mut opts = RenderPetOptions::new(
            &paw_pose,
            Direction8::UpRight.angle_rad(),
            cat,
            160.0,
            180.0,
            RENDER_SCALE,
        );
        opts.show_ground_shadow = shadow;
        assert_encloses(&mut renderer, &mut buf, &opts, &format!("black cat right-paw shadow={shadow}"));
    }

    // All clips, a loud call, skeleton and rebased world hit.
    for meta in &CLIP_LIST {
        let clip = meta.id;
        let phase = if clip == ClipId::BothPaws { 0.52 } else { 0.45 };
        let pose = evaluate_clip_pose(clip, phase, cat, &dyn_default);
        let opts = RenderPetOptions::new(&pose, Direction8::DownRight.angle_rad(), cat, 160.0, 195.0, RENDER_SCALE);
        assert_encloses(&mut renderer, &mut buf, &opts, &format!("black cat {clip:?}"));
    }
    let mut loud_dyn = ClipEvalDynamics::default();
    loud_dyn.loud_vocal = Some(true);
    let meow = evaluate_clip_pose(ClipId::Meow, 0.50, cat, &loud_dyn);
    let meow_opts = RenderPetOptions::new(&meow, Direction8::DownRight.angle_rad(), cat, 160.0, 195.0, RENDER_SCALE);
    assert_encloses(&mut renderer, &mut buf, &meow_opts, "loud meow");

    let mut bones_opts = meow_opts.clone();
    bones_opts.show_bones = true;
    assert_encloses(&mut renderer, &mut buf, &bones_opts, "skeleton");

    // Rebased world_hit ticks inside PetWindow (P1-06 + P1-08!)
    let mut wh_pose = evaluate_clip_pose(ClipId::BothPaws, 0.52, cat, &dyn_default);
    wh_pose.vfx.paw_impact = Some(PawImpactVfx {
        side: PawSide::Both,
        progress: 0.4,
        world_hit: Some((1240.0, 720.0)),
    });
    let mut wh_opts = RenderPetOptions::new(&wh_pose, Direction8::DownRight.angle_rad(), cat, 160.0, 195.0, RENDER_SCALE);
    wh_opts.surface_origin = (1000.0, 500.0); // -> local (240, 220)
    wh_opts.render_world_hit_ticks = true;
    assert_encloses(&mut renderer, &mut buf, &wh_opts, "rebased world_hit inside surface");
}

#[test]
fn world_hit_rebasing_and_remote_foreground_window() {
    let cat = &BLACK_CAT;
    let mut pose = evaluate_clip_pose(ClipId::LeftPaw, 0.50, cat, &ClipEvalDynamics::default());
    pose.vfx.paw_impact = Some(PawImpactVfx {
        side: PawSide::Left,
        progress: 0.35,
        world_hit: Some((1140.0, 680.0)),
    });

    let mut renderer = StickerRenderer::new();
    let mut buf = CpuFrameBuffer::new(192, 192, 1.0);

    // Case A: rebased inside local 192x192 window (`surface_origin = (1000, 600)` -> `(140, 80)`)
    let mut opts = RenderPetOptions::new(&pose, Direction8::Right.angle_rad(), cat, 60.0, 120.0, RENDER_SCALE);
    opts.surface_origin = (1000.0, 600.0);
    opts.render_world_hit_ticks = true;
    buf.clear_transparent();
    renderer.render(&mut buf, &opts);
    let count_box = |b: &CpuFrameBuffer, x0: u32, y0: u32, x1: u32, y1: u32| -> usize {
        let w = b.physical_width();
        let d = b.rgba_bytes();
        let mut c = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                if d[((y * w + x) * 4 + 3) as usize] > 0 {
                    c += 1;
                }
            }
        }
        c
    };
    let local_hit_pixels = count_box(&buf, 130, 70, 165, 105);
    assert!(local_hit_pixels > 12, "expected rebased world_hit ticks at (140,80), got {local_hit_pixels} px");

    // Case B: owned by remote WorldHitForeground slot (`render_world_hit_ticks = false`) -> 0 px in PetWindow!
    opts.render_world_hit_ticks = false;
    buf.clear_transparent();
    renderer.render(&mut buf, &opts);
    assert_eq!(count_box(&buf, 130, 70, 165, 105), 0, "PetWindow must NOT draw remote-owned world_hit!");

    // Remote WorldHitForeground window draws cleanly at rebased origin `(1100, 640)` -> `(40, 40)`!
    let mut remote_buf = CpuFrameBuffer::new(80, 80, 1.0);
    remote_buf.clear_transparent();
    render_paw_impact_ticks_in_window(
        &mut remote_buf, (1140.0, 680.0), 0.35, RENDER_SCALE, (1100.0, 640.0), Direction8::Right.angle_rad(),
    );
    let remote_hit_pixels = count_box(&remote_buf, 30, 30, 65, 65);
    assert!(remote_hit_pixels > 12, "expected remote WorldHitForeground ticks, got {remote_hit_pixels} px");
}

#[test]
fn production_benchmark_window_layout_has_zero_clipped_pixels_vs_oversized_reference() {
    // P1-R3-03 & P2-R3-04: Exercises the EXACT shared production `OverlayLayoutEngine` used by `paw-app`
    // at native benchmark DPR = 2.0x across ALL 4 benchmark trajectories (30 warmup + 240 frames = 270/270 rendered),
    // comparing against an integer-aligned oversized reference surface with EXACT 0 clipped pixels outside the window,
    // Also check overlapping click ripples and TargetDot positioning.
    const DPR: f64 = 2.0;
    const PAD_LOGICAL: u32 = 80;
    const PAD_PHYS: usize = (PAD_LOGICAL as usize) * 2;

    let mut r_prod = StickerRenderer::new();
    let mut r_ref = StickerRenderer::new();
    let cx0 = 700.0;
    let cy0 = 700.0;

    let assert_zero_border_alpha = |b: &CpuFrameBuffer, ctx: &str| {
        let w = b.physical_width() as usize;
        let h = b.physical_height() as usize;
        let d = b.rgba_bytes();
        for x in 0..w {
            assert_eq!(d[x * 4 + 3], 0, "{ctx}: top border pixel ({x},0) touched!");
            assert_eq!(d[((h - 1) * w + x) * 4 + 3], 0, "{ctx}: bottom border pixel ({x},{}) touched!", h - 1);
        }
        for y in 0..h {
            assert_eq!(d[(y * w) * 4 + 3], 0, "{ctx}: left border pixel (0,{y}) touched!");
            assert_eq!(d[(y * w + (w - 1)) * 4 + 3], 0, "{ctx}: right border pixel ({},{y}) touched!", w - 1);
        }
    };

    // Exact 0-clipped-pixel verifier: renders into an oversized reference shifted by exact integer PAD_LOGICAL
    // (identical subpixel AA phase!), asserting ZERO non-transparent pixels exist anywhere outside `inner_rect`!
    let assert_zero_clipped_outside = |ref_buf: &CpuFrameBuffer, inner_pw: usize, inner_ph: usize, ctx: &str| {
        let rw = ref_buf.physical_width() as usize;
        let rh = ref_buf.physical_height() as usize;
        let d = ref_buf.rgba_bytes();
        let x0 = PAD_PHYS;
        let y0 = PAD_PHYS;
        let x1 = PAD_PHYS + inner_pw;
        let y1 = PAD_PHYS + inner_ph;
        for y in 0..rh {
            for x in 0..rw {
                if x >= x0 && x < x1 && y >= y0 && y < y1 {
                    continue;
                }
                let a = d[(y * rw + x) * 4 + 3];
                assert_eq!(
                    a, 0,
                    "{ctx}: CLIPPED pixel outside window at ref({x},{y}) alpha={a} (window=[{x0}..{x1},{y0}..{y1}])"
                );
            }
        }
    };

    // Reference-window coverage at minimum, default, high-activity and maximum size.
    let species = &BLACK_CAT;
    for &(tag, base_tier, pet_scale, stress_vfx) in &[
        ("black_cat_small", 192u32, 0.5, false),
        ("black_cat_default", 192, 1.0, false),
        ("black_cat_vfx_stress", 192, 1.0, true),
        ("black_cat_giant", 576, 2.5, false),
    ] {
        let mut ctrl = PetController::new(cx0, cy0, 0x5041_5732);
        ctrl.update_settings(PetSettings {
            size: pet_scale,
            sound_enabled: false,
            ..PetSettings::default()
        });
        let mut layout = OverlayLayoutEngine::new_with_render_scale(
            cx0,
            cy0,
            base_tier,
            pet_scale * RENDER_SCALE,
        );
        let mut pet_buf = CpuFrameBuffer::new(base_tier, base_tier, DPR);
        let mut ref_buf = CpuFrameBuffer::new(base_tier + PAD_LOGICAL * 2, base_tier + PAD_LOGICAL * 2, DPR);
        let (rw, rh) = layout.ripple_surface_size();
        let mut bg_bufs = [
            CpuFrameBuffer::new(rw, rh, DPR),
            CpuFrameBuffer::new(rw, rh, DPR),
        ];
        let mut rip_ref = CpuFrameBuffer::new(rw + PAD_LOGICAL * 2, rh + PAD_LOGICAL * 2, DPR);
        let mut now_ms = 1000.0;
        let max_render_scale = pet_scale * RENDER_SCALE;

        // Warmup (all 30 frames rendered & checked!)
        for w in 0..30usize {
            let ang = (w as f64) * 0.08;
            ctrl.set_cursor_target(cx0 + ang.cos() * 140.0, cy0 + ang.sin() * 90.0, now_ms);
            now_ms += 8.3333;
            let pose = ctrl.step(1.0 / 120.0, now_ms, None);
            let render_scale = ctrl.get_effective_scale() * RENDER_SCALE;
            let ground_world_y = ctrl.y;
            let plan = layout.plan_frame(
                &pose, ctrl.facing_angle, species, ctrl.x, ground_world_y,
                render_scale, max_render_scale, DPR, 1.0 / 120.0, true, false,
                &ctrl.click_ripples, ctrl.get_target_ripple(),
            );
            pet_buf.resize_if_needed(plan.pet_tier, plan.pet_tier, DPR);
            pet_buf.clear_transparent();
            let mut opts = RenderPetOptions::new(
                &pose, ctrl.facing_angle, species,
                ctrl.x - plan.pet_rect.x, ground_world_y - plan.pet_rect.y, render_scale,
            );
            opts.surface_origin = (plan.pet_rect.x, plan.pet_rect.y);
            opts.render_world_hit_ticks = plan.render_world_hit_local;
            r_prod.render(&mut pet_buf, &opts);
            assert_zero_border_alpha(&pet_buf, &format!("{tag} warmup {w}"));
        }

        // All 240 benchmark frames checked for 0 border alpha AND exact 0-clipped-pixel oversized reference!
        let mut checked_ref_frames = 0usize;
        for i in 0..240usize {
            let ang = (i as f64) * 0.055;
            let tx = cx0 + ang.cos() * 210.0;
            let ty = cy0 + (ang * 1.4).sin() * 110.0;
            ctrl.set_cursor_target(tx, ty, now_ms);
            if stress_vfx {
                if i == 20 { ctrl.on_mouse_down(0, tx, ty, now_ms); }
                if i == 90 { ctrl.on_mouse_down(0, ctrl.x + 2.0, ctrl.y + 2.0, now_ms); }
                if i == 140 { ctrl.on_scroll(120.0, now_ms); }
                if i == 175 { ctrl.trigger_meow(true); }
            } else {
                if i % 90 == 45 { ctrl.trigger_meow(true); }
                if i % 120 == 20 { ctrl.on_mouse_down(0, tx, ty, now_ms); }
            }
            now_ms += 8.3333;
            let pose = ctrl.step(1.0 / 120.0, now_ms, None);
            let render_scale = ctrl.get_effective_scale() * RENDER_SCALE;
            let ground_world_y = ctrl.y;
            let plan = layout.plan_frame(
                &pose, ctrl.facing_angle, species, ctrl.x, ground_world_y,
                render_scale, max_render_scale, DPR, 1.0 / 120.0, true, false,
                &ctrl.click_ripples, ctrl.get_target_ripple(),
            );
            // Assert RFC F3 aggregate 3-window WorldFx cap (`<= 2 bg + 1 fg = 3`)!
            let active_fx_windows = plan.bg_slots.iter().filter(|s| !matches!(s, BgSlotPlan::Idle)).count()
                + usize::from(plan.remote_hit.is_some());
            assert!(active_fx_windows <= MAX_TOTAL_WORLD_FX_WINDOWS);

            pet_buf.resize_if_needed(plan.pet_tier, plan.pet_tier, DPR);
            pet_buf.clear_transparent();
            if plan.local_ripples.count > 0 {
                render_click_ripples(
                    &mut pet_buf,
                    plan.local_ripples.slice(),
                    now_ms,
                    render_scale,
                    plan.pet_rect.x,
                    plan.pet_rect.y,
                );
            }
            let mut opts_p = RenderPetOptions::new(
                &pose, ctrl.facing_angle, species,
                ctrl.x - plan.pet_rect.x, ground_world_y - plan.pet_rect.y, render_scale,
            );
            opts_p.surface_origin = (plan.pet_rect.x, plan.pet_rect.y);
            opts_p.render_world_hit_ticks = plan.render_world_hit_local;
            let res_p = r_prod.render(&mut pet_buf, &opts_p);
            assert!(
                res_p.tight_bounds.x >= -0.5
                    && res_p.tight_bounds.y >= -0.5
                    && res_p.tight_bounds.right() <= plan.pet_rect.width + 0.5
                    && res_p.tight_bounds.bottom() <= plan.pet_rect.height + 0.5,
                "{tag} frame {i}: tight_bounds {:?} clipped against {}x{}!",
                res_p.tight_bounds, plan.pet_rect.width, plan.pet_rect.height
            );
            assert_zero_border_alpha(&pet_buf, &format!("{tag} frame {i}"));

            // Oversized integer-aligned exact 0-clipped-pixel reference check on ALL 240/240 frames (PetWindow + local ripples)!
            ref_buf.resize_if_needed(plan.pet_tier + PAD_LOGICAL * 2, plan.pet_tier + PAD_LOGICAL * 2, DPR);
            ref_buf.clear_transparent();
            let ref_ox = plan.pet_rect.x - (PAD_LOGICAL as f64);
            let ref_oy = plan.pet_rect.y - (PAD_LOGICAL as f64);
            if plan.local_ripples.count > 0 {
                render_click_ripples(
                    &mut ref_buf,
                    plan.local_ripples.slice(),
                    now_ms,
                    render_scale,
                    ref_ox,
                    ref_oy,
                );
            }
            let mut opts_r = RenderPetOptions::new(
                &pose, ctrl.facing_angle, species,
                ctrl.x - ref_ox, ground_world_y - ref_oy, render_scale,
            );
            opts_r.surface_origin = (ref_ox, ref_oy);
            opts_r.render_world_hit_ticks = plan.render_world_hit_local;
            r_ref.render(&mut ref_buf, &opts_r);
            assert_zero_clipped_outside(
                &ref_buf,
                pet_buf.physical_width() as usize,
                pet_buf.physical_height() as usize,
                &format!("{tag} frame {i}"),
            );
            checked_ref_frames += 1;

            // Verify EVERY active ripple (local PetWindow OR background slot) is accounted for & zero-clipped!
            let mut assigned_ripples = plan.local_ripples.count;
            for s in 0..MAX_BG_FX_SLOTS {
                match plan.bg_slots[s] {
                    BgSlotPlan::Idle => {}
                    BgSlotPlan::ClickRipples(sp) => {
                        assigned_ripples += sp.count;
                        let sw = sp.rect.width as u32;
                        let sh = sp.rect.height as u32;
                        bg_bufs[s].resize_if_needed(sw, sh, DPR);
                        bg_bufs[s].clear_transparent();
                        render_click_ripples(&mut bg_bufs[s], sp.slice(), now_ms, render_scale, sp.rect.x, sp.rect.y);
                        assert_zero_border_alpha(&bg_bufs[s], &format!("{tag} frame {i} ripple slot {s}"));

                        rip_ref.resize_if_needed(sw + PAD_LOGICAL * 2, sh + PAD_LOGICAL * 2, DPR);
                        rip_ref.clear_transparent();
                        render_click_ripples(
                            &mut rip_ref,
                            sp.slice(),
                            now_ms,
                            render_scale,
                            sp.rect.x - (PAD_LOGICAL as f64),
                            sp.rect.y - (PAD_LOGICAL as f64),
                        );
                        assert_zero_clipped_outside(
                            &rip_ref,
                            bg_bufs[s].physical_width() as usize,
                            bg_bufs[s].physical_height() as usize,
                            &format!("{tag} frame {i} ripple slot {s}"),
                        );
                    }
                    BgSlotPlan::TargetDot(td_plan) => {
                        if let Some(raw_dot) = ctrl.get_target_ripple() {
                            let drawn_world_x = td_plan.rect.x + td_plan.local_dot.x;
                            let drawn_world_y = td_plan.rect.y + td_plan.local_dot.y;
                            let err_phys_x = ((drawn_world_x - raw_dot.x) * DPR).abs();
                            let err_phys_y = ((drawn_world_y - raw_dot.y) * DPR).abs();
                            assert!(
                                err_phys_x <= 0.5001 && err_phys_y <= 0.5001,
                                "{tag} frame {i}: TargetDot per-axis drift ({err_phys_x:.3}, {err_phys_y:.3}) > 0.5px!"
                            );
                        }
                    }
                }
            }
            assert_eq!(
                assigned_ripples,
                ctrl.click_ripples.len(),
                "{tag} frame {i}: dropped active click ripple ({assigned_ripples} != {})",
                ctrl.click_ripples.len()
            );
        }
        assert_eq!(checked_ref_frames, 240);
    }

    // Record one real contact, then replay its payload at controlled positions
    // and intervals. A burst can be faster than the cat's paw animation.
    let mut source = PetController::new(420.0, 300.0, 7);
    source.on_mouse_down(0, 420.0, 300.0, 1000.0);
    assert!(source.click_ripples.is_empty());
    for frame in 1..=12 {
        source.step(0.016, 1000.0 + frame as f64 * 16.0, None);
    }
    assert_eq!(source.click_ripples.len(), 1);
    let contact = |x, started_at| ClickRipple {
        x,
        y: 300.0,
        started_at,
        ..source.click_ripples[0]
    };

    // 2. P1-R5-01 nearby-ripple + active TargetDot regression:
    //    A 320px PetWindow fits both full-size ripples centered 20px either side of the pet.
    //    clicks at (400, 300) and (440, 300) -> BOTH ripples fit inside PetWindow and MUST be immutably owned
    //    by `PetWindow` (`local_ripples.count == 2`), using 0 background ripple slots while TargetDot stays active!
    {
        let mut ctrl = PetController::new(420.0, 300.0, 7);
        ctrl.update_settings(PetSettings {
            size: 1.0,
            show_pointer_dot: true,
            sound_enabled: false,
            ..PetSettings::default()
        });
        let mut layout = OverlayLayoutEngine::new(420.0, 300.0, 320, 1.0);
        let mut now_ms = 1000.0;
        ctrl.click_ripples.push(contact(400.0, now_ms));
        assert_eq!(ctrl.click_ripples.len(), 1);
        let mut both_local_with_dot_frames = 0usize;
        let mut pb = CpuFrameBuffer::new(192, 192, DPR);
        let mut pref = CpuFrameBuffer::new(192 + PAD_LOGICAL * 2, 192 + PAD_LOGICAL * 2, DPR);

        for f in 0..75usize {
            now_ms = 1000.0 + (f as f64) * 8.3333;
            if f == 11 {
                ctrl.on_scroll(120.0, now_ms);
            }
            if f == 12 {
                ctrl.click_ripples.push(contact(440.0, now_ms));
            }
            let pose = ctrl.step(1.0 / 120.0, now_ms, None);
            let render_scale = ctrl.get_effective_scale() * RENDER_SCALE;
            let ground_world_y = ctrl.y;
            let plan = layout.plan_frame(
                &pose, ctrl.facing_angle, species, ctrl.x, ground_world_y,
                render_scale, RENDER_SCALE, DPR, 1.0 / 120.0, true, false,
                &ctrl.click_ripples, ctrl.get_target_ripple(),
            );

            let has_target_dot = plan.bg_slots.iter().any(|s| matches!(s, BgSlotPlan::TargetDot(_)));
            assert!(has_target_dot, "P1-R5-01 frame {f}: TargetDot must remain active with show_pointer_dot=true");
            let bg_ripple_count: usize = plan.bg_slots.iter().map(|s| match s {
                BgSlotPlan::ClickRipples(rp) => rp.count,
                _ => 0,
            }).sum();
            assert_eq!(bg_ripple_count, 0, "P1-R5-01 frame {f}: nearby ripples must stay in PetWindow, not consume bg slots!");
            assert_eq!(
                plan.local_ripples.count,
                ctrl.click_ripples.len(),
                "P1-R5-01 frame {f}: PetWindow must immutably own all nearby ripples ({} != {})",
                plan.local_ripples.count,
                ctrl.click_ripples.len()
            );
            if plan.local_ripples.count == 2 {
                both_local_with_dot_frames += 1;
                pb.resize_if_needed(plan.pet_tier, plan.pet_tier, DPR);
                pb.clear_transparent();
                render_click_ripples(&mut pb, plan.local_ripples.slice(), now_ms, render_scale, plan.pet_rect.x, plan.pet_rect.y);
                let mut o = RenderPetOptions::new(&pose, ctrl.facing_angle, species, ctrl.x - plan.pet_rect.x, ground_world_y - plan.pet_rect.y, render_scale);
                o.surface_origin = (plan.pet_rect.x, plan.pet_rect.y);
                r_prod.render(&mut pb, &o);
                assert_zero_border_alpha(&pb, &format!("P1-R5-01 local ripples frame {f}"));

                pref.resize_if_needed(plan.pet_tier + PAD_LOGICAL * 2, plan.pet_tier + PAD_LOGICAL * 2, DPR);
                pref.clear_transparent();
                let rox = plan.pet_rect.x - (PAD_LOGICAL as f64);
                let roy = plan.pet_rect.y - (PAD_LOGICAL as f64);
                render_click_ripples(&mut pref, plan.local_ripples.slice(), now_ms, render_scale, rox, roy);
                let mut or = RenderPetOptions::new(&pose, ctrl.facing_angle, species, ctrl.x - rox, ground_world_y - roy, render_scale);
                or.surface_origin = (rox, roy);
                r_ref.render(&mut pref, &or);
                assert_zero_clipped_outside(&pref, pb.physical_width() as usize, pb.physical_height() as usize, &format!("P1-R5-01 frame {f}"));
            }
        }
        assert!(
            both_local_with_dot_frames >= 40,
            "P1-R5-01 expected >= 40 overlapping local-ripple frames alongside TargetDot, got {both_local_with_dot_frames}"
        );
    }

    // 3. P1-R3-03 Defect A (Background WorldFx slots): 4 non-sharing far ripples outside PetWindow ->
    //    evicted ripples MUST stay tombstoned with ZERO migration AND ZERO same-slot resurrection!
    {
        let pose = evaluate_clip_pose(ClipId::Idle, 0.15, species, &ClipEvalDynamics::default());
        // PetWindow at (700, 300); ripples around x=100..220 strictly outside PetWindow -> all use bg_slots!
        let mut layout = OverlayLayoutEngine::new(700.0, 300.0, 192, 1.0);
        let spawns = [
            (0usize, 100.0f64, 200.0f64),
            (6, 220.0, 200.0),
            (12, 100.0, 340.0),
            (18, 220.0, 340.0),
        ];
        let mut live_ripples: Vec<ClickRipple> = Vec::new();
        let mut owner_map: std::collections::HashMap<(u64, u64, u64), usize> = std::collections::HashMap::new();
        let mut evicted_seen: std::collections::HashSet<(u64, u64, u64)> = std::collections::HashSet::new();
        let mut prev_active: std::collections::HashSet<(u64, u64, u64)> = std::collections::HashSet::new();
        let mut saw_eviction = false;

        for f in 0..75usize {
            let now_ms = 1000.0 + (f as f64) * 8.3333;
            live_ripples.retain(|r| (now_ms - r.started_at) / 1000.0 < r.duration);
            for &(cf, cx, cy) in &spawns {
                if f == cf {
                    live_ripples.push(ClickRipple {
                        x: cx,
                        y: cy,
                        started_at: now_ms,
                        duration: 0.5,
                        scale_mult: 1.0,
                    });
                }
            }
            let plan = layout.plan_frame(
                &pose, 0.0, species, 700.0, 300.0,
                RENDER_SCALE, RENDER_SCALE, DPR, 1.0 / 120.0, true, false,
                &live_ripples, None,
            );
            assert_eq!(plan.local_ripples.count, 0, "Far ripples must use bg_slots");
            let mut cur_active: std::collections::HashSet<(u64, u64, u64)> = std::collections::HashSet::new();
            for (s_idx, slot) in plan.bg_slots.iter().enumerate() {
                let BgSlotPlan::ClickRipples(sp) = slot else { continue };
                for r in sp.slice() {
                    let k = (r.started_at.to_bits(), r.x.to_bits(), r.y.to_bits());
                    assert!(
                        !evicted_seen.contains(&k),
                        "P2-R5-01 tombstone resurrection: evicted ripple {:?} reappeared in slot {s_idx} on frame {f}!",
                        (r.x, r.y)
                    );
                    if let Some(&prev_slot) = owner_map.get(&k) {
                        assert_eq!(
                            prev_slot, s_idx,
                            "P1-R3-03A thrashing: surviving ripple {:?} migrated from slot {prev_slot} to {s_idx} on frame {f}!",
                            (r.x, r.y)
                        );
                    } else {
                        owner_map.insert(k, s_idx);
                    }
                    cur_active.insert(k);
                }
            }
            // Any ripple that was active last frame, is STILL alive in `live_ripples`, and is absent now was evicted!
            for &pk in &prev_active {
                let still_alive = live_ripples.iter().any(|r| (r.started_at.to_bits(), r.x.to_bits(), r.y.to_bits()) == pk);
                if still_alive && !cur_active.contains(&pk) {
                    evicted_seen.insert(pk);
                    saw_eviction = true;
                }
            }
            prev_active = cur_active;
        }
        assert!(saw_eviction, "4-click far-ripple test must actually exercise eviction + tombstones!");
        assert!(evicted_seen.len() >= 2, "Expected >= 2 evicted far ripples tombstoned, got {}", evicted_seen.len());
    }

    // P2-R5-01: at hover release the second contact fits in the first slot only
    // at the current shrunken size. Its full-size lifetime bounds require a separate slot.
    {
        let mut ctrl = PetController::new(410.0, 300.0, 7);
        ctrl.set_hover_shrink(true);
        // Strictly monotonic warmup timestamps ending at 2264ms
        for i in 0..80 {
            ctrl.step(0.016, 1000.0 + (i as f64) * 16.0, None);
        }
        assert!(ctrl.get_effective_scale() < 0.60, "Expected settled hover-shrunk scale");

        // The pet window is remote so these contacts must use background slots.
        let mut layout = OverlayLayoutEngine::new(120.0, 300.0, 192, 1.0);
        let t0 = 2300.0;
        ctrl.click_ripples.push(contact(380.0, t0));
        assert_eq!(ctrl.click_ripples.len(), 1);
        let mut verified_mutant_killer_on_frame12 = false;
        let mut hover_released_scale_seen = 0.0f64;
        let mut slot1_rect_opt = None;

        for f in 0..85usize {
            let now_ms = t0 + (f as f64) * 8.3333;
            if f == 11 {
                ctrl.on_scroll(120.0, now_ms);
            }
            if f == 12 {
                ctrl.click_ripples.push(contact(440.0, now_ms));
                ctrl.set_hover_shrink(false);
            }
            let pose = ctrl.step(1.0 / 120.0, now_ms, None);
            let render_scale = ctrl.get_effective_scale() * RENDER_SCALE;
            hover_released_scale_seen = hover_released_scale_seen.max(render_scale);
            let plan = layout.plan_frame(
                &pose, ctrl.facing_angle, species, 120.0, 300.0,
                render_scale, ctrl.settings.size * RENDER_SCALE, DPR, 1.0 / 120.0, true, false,
                &ctrl.click_ripples, None,
            );

            if f == 0 {
                for slot in &plan.bg_slots {
                    if let BgSlotPlan::ClickRipples(sp) = slot {
                        slot1_rect_opt = Some(sp.rect);
                    }
                }
            }
            if f == 12 {
                assert_eq!(ctrl.click_ripples.len(), 2, "P2-R5-01 frame 12 must have both contacts active");
                let s1_rect = slot1_rect_opt.expect("slot 1 rect from frame 0");
                let rip2 = ctrl.click_ripples[1];
                let cur_bounds = click_ripple_max_bounds(&rip2, render_scale);
                let life_bounds = click_ripple_max_bounds(&rip2, ctrl.settings.size * RENDER_SCALE);
                assert!(
                    s1_rect.contains_rect(cur_bounds, 0.0),
                    "P2-R5-01 mutant precondition failed: cur_bounds {:?} must fit in s1_rect {:?} at render_scale={render_scale:.4}",
                    cur_bounds, s1_rect
                );
                assert!(
                    !s1_rect.contains_rect(life_bounds, 0.0),
                    "P2-R5-01 mutant precondition failed: life_bounds {:?} must exceed s1_rect {:?}",
                    life_bounds, s1_rect
                );
                // Because lifetime bounds exceed s1_rect, BOTH background slots must be active (not wrongly shared!)
                let active_rip_slots = plan.bg_slots.iter().filter(|s| matches!(s, BgSlotPlan::ClickRipples(_))).count();
                assert_eq!(active_rip_slots, 2, "P2-R5-01 frame 12: ripple 2 must NOT share slot 1!");
                verified_mutant_killer_on_frame12 = true;
            }

            for (s_idx, slot) in plan.bg_slots.iter().enumerate() {
                let BgSlotPlan::ClickRipples(sp) = slot else { continue };
                let sw = sp.rect.width as u32;
                let sh = sp.rect.height as u32;
                let mut sb = CpuFrameBuffer::new(sw, sh, DPR);
                sb.clear_transparent();
                render_click_ripples(&mut sb, sp.slice(), now_ms, render_scale, sp.rect.x, sp.rect.y);
                assert_zero_border_alpha(&sb, &format!("hover-release frame {f} slot {s_idx}"));

                let mut sref = CpuFrameBuffer::new(sw + PAD_LOGICAL * 2, sh + PAD_LOGICAL * 2, DPR);
                sref.clear_transparent();
                render_click_ripples(
                    &mut sref,
                    sp.slice(),
                    now_ms,
                    render_scale,
                    sp.rect.x - (PAD_LOGICAL as f64),
                    sp.rect.y - (PAD_LOGICAL as f64),
                );
                assert_zero_clipped_outside(
                    &sref,
                    sb.physical_width() as usize,
                    sb.physical_height() as usize,
                    &format!("hover-release frame {f} slot {s_idx}"),
                );
            }
        }
        assert!(verified_mutant_killer_on_frame12, "Hover-release frame-12 mutant killer never executed!");
        assert!(
            hover_released_scale_seen > 0.97 * RENDER_SCALE,
            "Expected hover release to expand render_scale near {RENDER_SCALE}, saw {hover_released_scale_seen}"
        );
    }

    // 5. P1-R6-01 Moving-pet max-tier overflow regression:
    //    Pet at (420,300), size=1.0, follow_speed=2.5. Click at center (immortal PetWindow ownership!),
    //    then sprint cursor horizontally at 2,000 px/s across 400ms+ so pet_bounds U ripple_bounds exceeds 576px.
    //    Verifies: (a) pet_tier <= 576, (b) 0 clipped pixels vs oversized 2.0x DPR reference on EVERY frame
    //    (both PetWindow & surviving local ripples!), (c) outrun local ripple is tombstoned — NEVER migrates
    //    to WorldFxBackground and NEVER resurrects even when pet sprints back toward (420,300)!
    {
        let mut ctrl = PetController::new(420.0, 300.0, 7);
        ctrl.update_settings(PetSettings {
            size: 1.0,
            follow_speed: 2.5,
            sound_enabled: false,
            ..PetSettings::default()
        });
        let mut layout = OverlayLayoutEngine::new(420.0, 300.0, 320, 1.0);
        let t0 = 1000.0;
        ctrl.click_ripples.push(contact(420.0, t0));
        assert_eq!(ctrl.click_ripples.len(), 1);
        let mut saw_local_at_start = false;
        let mut saw_tombstoned_while_alive = false;
        let mut pb = CpuFrameBuffer::new(192, 192, DPR);
        let mut pref = CpuFrameBuffer::new(192 + PAD_LOGICAL * 2, 192 + PAD_LOGICAL * 2, DPR);

        for f in 0..70usize {
            let now_ms = t0 + (f as f64) * 8.3333;
            let elapsed_s = (now_ms - t0) / 1000.0;
            // Sprint right at 2,000 px/s until 430ms (pushing union past 730px > 576px), then reverse back
            // to verify the tombstoned local ripple NEVER resurrects while still alive (< 500ms)!
            let tx = if elapsed_s <= 0.43 {
                420.0 + 2000.0 * elapsed_s
            } else {
                420.0
            };
            ctrl.set_cursor_target(tx, 300.0, now_ms);
            let pose = ctrl.step(1.0 / 120.0, now_ms, None);
            let render_scale = ctrl.get_effective_scale() * RENDER_SCALE;
            let ground_world_y = ctrl.y;
            let plan = layout.plan_frame(
                &pose, ctrl.facing_angle, species, ctrl.x, ground_world_y,
                render_scale, RENDER_SCALE, DPR, 1.0 / 120.0, true, false,
                &ctrl.click_ripples, None,
            );
            assert!(plan.pet_tier <= 576, "P1-R6-01 frame {f}: pet_tier {} exceeded 576!", plan.pet_tier);
            if f == 0 {
                assert_eq!(plan.local_ripples.count, 1, "P1-R6-01 frame 0: center click must start owned by PetWindow");
                saw_local_at_start = true;
            }
            // Outrun local ripple MUST NEVER migrate to any WorldFxBackground slot!
            let bg_rip_count: usize = plan.bg_slots.iter().map(|s| match s {
                BgSlotPlan::ClickRipples(sp) => sp.count,
                _ => 0,
            }).sum();
            assert_eq!(
                bg_rip_count, 0,
                "P1-R6-01 frame {f}: PetWindow-owned ripple migrated to WorldFxBackground!"
            );
            if saw_tombstoned_while_alive {
                assert_eq!(
                    plan.local_ripples.count, 0,
                    "P1-R6-01 frame {f}: tombstoned outrun local ripple resurrected!"
                );
            } else if !ctrl.click_ripples.is_empty() && plan.local_ripples.count == 0 {
                saw_tombstoned_while_alive = true;
            }

            // Verify exact 0 clipped pixels vs oversized 2.0x DPR reference on EVERY frame!
            pb.resize_if_needed(plan.pet_tier, plan.pet_tier, DPR);
            pb.clear_transparent();
            if plan.local_ripples.count > 0 {
                render_click_ripples(&mut pb, plan.local_ripples.slice(), now_ms, render_scale, plan.pet_rect.x, plan.pet_rect.y);
            }
            let mut o = RenderPetOptions::new(&pose, ctrl.facing_angle, species, ctrl.x - plan.pet_rect.x, ground_world_y - plan.pet_rect.y, render_scale);
            o.surface_origin = (plan.pet_rect.x, plan.pet_rect.y);
            o.render_world_hit_ticks = plan.render_world_hit_local;
            r_prod.render(&mut pb, &o);
            assert_zero_border_alpha(&pb, &format!("P1-R6-01 moving-pet frame {f}"));

            pref.resize_if_needed(plan.pet_tier + PAD_LOGICAL * 2, plan.pet_tier + PAD_LOGICAL * 2, DPR);
            pref.clear_transparent();
            let rox = plan.pet_rect.x - (PAD_LOGICAL as f64);
            let roy = plan.pet_rect.y - (PAD_LOGICAL as f64);
            if plan.local_ripples.count > 0 {
                render_click_ripples(&mut pref, plan.local_ripples.slice(), now_ms, render_scale, rox, roy);
            }
            let mut or = RenderPetOptions::new(&pose, ctrl.facing_angle, species, ctrl.x - rox, ground_world_y - roy, render_scale);
            or.surface_origin = (rox, roy);
            or.render_world_hit_ticks = plan.render_world_hit_local;
            r_ref.render(&mut pref, &or);
            assert_zero_clipped_outside(
                &pref,
                pb.physical_width() as usize,
                pb.physical_height() as usize,
                &format!("P1-R6-01 moving-pet frame {f}"),
            );
        }
        assert!(saw_local_at_start, "P1-R6-01 must start with PetWindow-owned ripple");
        assert!(
            saw_tombstoned_while_alive,
            "P1-R6-01 must actually reach >576px overflow and tombstone the outrun local ripple while still alive!"
        );
    }

    // 6. P2-R6-01 9-click stationary burst with active TargetDot:
    //    Verifies local ripple capacity matches PetController's 16-ripple cap so >= 9 simultaneous
    //    nearby ripples stay immutably owned by PetWindow with 0 background ripple slots consumed!
    {
        let mut ctrl = PetController::new(420.0, 300.0, 7);
        ctrl.update_settings(PetSettings {
            size: 1.0,
            show_pointer_dot: true,
            sound_enabled: false,
            ..PetSettings::default()
        });
        let mut layout = OverlayLayoutEngine::new(420.0, 300.0, 320, 1.0);
        let t0 = 1000.0;
        let mut max_live_local = 0usize;

        for step_idx in 0..55usize {
            let now_ms = t0 + (step_idx as f64) * 10.0;
            // Nine separate paw contacts at 50 ms intervals.
            if step_idx % 5 == 0 && step_idx <= 40 {
                ctrl.click_ripples.push(contact(420.0, now_ms));
            }
            let pose = ctrl.step(0.01, now_ms, None);
            let render_scale = ctrl.get_effective_scale() * RENDER_SCALE;
            let ground_world_y = ctrl.y;
            let plan = layout.plan_frame(
                &pose, ctrl.facing_angle, species, ctrl.x, ground_world_y,
                render_scale, RENDER_SCALE, DPR, 0.01, true, false,
                &ctrl.click_ripples, ctrl.get_target_ripple(),
            );
            let has_dot = plan.bg_slots.iter().any(|s| matches!(s, BgSlotPlan::TargetDot(_)));
            assert!(has_dot, "P2-R6-01 step {step_idx}: TargetDot must stay active");
            let bg_rip_count: usize = plan.bg_slots.iter().map(|s| match s {
                BgSlotPlan::ClickRipples(sp) => sp.count,
                _ => 0,
            }).sum();
            assert_eq!(
                bg_rip_count, 0,
                "P2-R6-01 step {step_idx}: all {} live nearby ripples must stay in PetWindow (0 bg ripple slots!)",
                ctrl.click_ripples.len()
            );
            assert_eq!(plan.local_ripples.count, ctrl.click_ripples.len());
            max_live_local = max_live_local.max(plan.local_ripples.count);
        }
        assert!(
            max_live_local >= 9,
            "P2-R6-01 must observe >= 9 simultaneous PetWindow-owned ripples, got {max_live_local}"
        );
    }
}


#[test]
fn black_cat_walk_and_avatar_render_in_all_directions() {
    let mut renderer = StickerRenderer::new();
    let cat = &BLACK_CAT;
    let pose = evaluate_clip_pose(ClipId::Walk, 0.22, cat, &ClipEvalDynamics::default());
    let mut pix = Pixmap::new(288, 288).unwrap();
    for dir in Direction8::ALL {
        let mut opts = RenderPetOptions::new(&pose, dir.angle_rad(), cat, 96.0, 123.0, RENDER_SCALE);
        for head_only in [false, true] {
            opts.head_only = head_only;
            pix.data_mut().fill(0);
            let result = renderer.render_to_pixmap(&mut pix, 1.5, &opts);
            assert!(
                result.tight_bounds.width > 24.0 && result.tight_bounds.height > 24.0,
                "empty bounds for {dir:?} head_only={head_only}"
            );
            assert!(pix.pixels().iter().any(|pixel| pixel.alpha() == 255));
        }
    }
}

#[test]
fn black_cat_color_and_skeleton_overrides_change_pixels() {
    let cat = &BLACK_CAT;
    let pose = evaluate_clip_pose(ClipId::Idle, 0.15, cat, &ClipEvalDynamics::default());
    let opts = RenderPetOptions::new(&pose, Direction8::DownRight.angle_rad(), cat, 96.0, 118.0, RENDER_SCALE);
    let mut renderer = StickerRenderer::new();
    let mut render = |options: &RenderPetOptions<'_>| {
        let mut pix = Pixmap::new(384, 384).unwrap();
        renderer.render_to_pixmap(&mut pix, 2.0, options);
        pix.take()
    };
    let untouched = render(&opts);
    let mut custom = opts.clone();
    custom.custom_primary_color = Some("#f008");
    assert!(render(&custom) != untouched, "custom fur color must affect the coat");
    custom.custom_primary_color = Some("#7B8394");
    let coat = render(&custom);
    custom.custom_eye_color = Some("#6EE7B7");
    assert!(render(&custom) != coat, "custom eye color must affect the ring");
    let mut bones = opts.clone();
    bones.show_bones = true;
    assert!(render(&bones) != untouched, "skeleton overlay must be visible");
}
