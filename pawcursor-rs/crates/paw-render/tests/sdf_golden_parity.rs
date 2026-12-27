//! M3 SDF Occlusion Golden Parity (RFC Clause F1: 0 flips, 3 independent mutant killers!)
//! + Full 560-pose production query stream & dual-contour topology verification
//! + Tight-bounds 100% pixel enclosure, `sub_mask` reuse invariance, rollover & color hardening
//! + Full 56-pose (7 species × 8 directions) & 6-vocal Visual QA Contact Sheets.

use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
use paw_core::controller::{ClickRipple, PetController, TargetRipple};
use paw_core::rig3d::{PawImpactVfx, PawSide};
use paw_core::species::{resolve_species, resolve_species_str, SPECIES_LIST};
use paw_core::types::{ClipId, Direction8, PetSettings, SpeciesId, CLIP_LIST};
use paw_core::yarn::YarnBallPhysics;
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
use tiny_skia::{Color, Pixmap};

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden")
        .join(name)
}

fn repo_qa_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../docs/qa")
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
        let sp = resolve_species_str(&cp.species_id);
        let clip = ClipId::from_str(&cp.clip_id).unwrap();
        let pose = evaluate_clip_pose(clip, cp.phase, sp, &dyn_default);
        let report = renderer.collect_production_occlusion(&pose, cp.angle_rad, sp, false, 3.0);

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

    // 2. Verify ALL 560 grid poses via FULL production `collect_production_occlusion()`!
    //    Checks production query count, sampled query stream parity, AND BOTH fur + sticker contours!
    let mut total_grid_queries = 0usize;
    let mut max_fur_area_diff = 0.0f64;
    let mut max_sticker_area_diff = 0.0f64;

    assert_eq!(golden.grid_poses.len(), 560);
    for gp in &golden.grid_poses {
        let sp = resolve_species_str(&gp.species_id);
        let clip = ClipId::from_str(&gp.clip_id).unwrap();
        let pose = evaluate_clip_pose(clip, gp.phase, sp, &dyn_default);
        let report = renderer.collect_production_occlusion(&pose, gp.angle_rad, sp, false, 3.0);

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

        for q in &gp.queries {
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

    assert!(
        total_grid_queries >= 15_000,
        "Expected full 15,517+ grid queries, only checked {total_grid_queries}"
    );
    eprintln!(
        "[M3 paw-render] sdf_occlusion_golden PASS: 0 flips across {total_critical_queries} critical F1 queries + {total_grid_queries} FULL production grid queries (560 poses, 100% coverage), mutants killed: addr={addr_only_mutant_kills}, thresh={thresh_only_mutant_kills}, round=1, max_fur_diff={max_fur_area_diff:.3e}, max_sticker_diff={max_sticker_area_diff:.3e}"
    );
}

#[test]
fn sdf_robustness_rollover_rim_precision_color_and_mask_reuse() {
    // 1. Forced march_stamp rollover at u32::MAX -> must match normal extraction identically (P2-03!)
    let sp = resolve_species(SpeciesId::OrangeTabby);
    let pose = evaluate_clip_pose(ClipId::Walk, 0.25, sp, &ClipEvalDynamics::default());
    let mut sdf = MultiPartSdfCompositor::new(96, 96);
    let mut pool_a = ContourPool::with_capacity(4096, 32);
    let mut pool_b = ContourPool::with_capacity(4096, 32);
    populate_character_sdf(&mut sdf, &pose, Direction8::DownRight.angle_rad(), sp, false);
    sdf.extract_union_contours_into(3.0, 2, 3, &mut pool_a);
    sdf.set_march_stamp_for_test(u32::MAX);
    sdf.extract_union_contours_into(3.0, 2, 3, &mut pool_b);
    assert_eq!(pool_a.ranges, pool_b.ranges);
    assert_eq!(pool_a.points, pool_b.points);
    assert!(!sdf.contour_truncated);

    // 2. P2-01 / P2-R3-06 exact f32 rim weight bit pin on black-cat idle right phase=0.015924547:
    //    must produce exact 7-point span beginning at 0x3d75c290 (killing f64 rim mutant!).
    let black = resolve_species(SpeciesId::BlackCat);
    let p_rim = evaluate_clip_pose(ClipId::Idle, 0.015924547, black, &ClipEvalDynamics::default());
    populate_character_sdf(&mut sdf, &p_rim, Direction8::Right.angle_rad(), black, false);
    let mut rims = RimSpanPool::with_capacity(1024, 32);
    sdf.extract_part_rim_spans_into(PART_LEG_FR, 0, 2.6, 6.5, &mut rims);
    assert_eq!(rims.ranges.len(), 1, "expected 1 rim span on black-cat idle right PART_LEG_FR");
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

    // 3. Color parser safety (P1-14: no UTF-8 panic, rejects 5/7-digit, accepts #f008, empty custom preserves orange)
    assert!(parse_hex_color_checked("#猫", None).is_none());
    assert!(parse_hex_color_checked("#12345", None).is_none());
    assert!(parse_hex_color_checked("#1234567", None).is_none());
    let rgba4 = parse_hex_color_checked("#f008", None).expect("#f008 valid CSS 4-digit hex");
    assert!((rgba4.red() - 1.0).abs() < 1e-5 && (rgba4.alpha() - (136.0 / 255.0)).abs() < 1e-4);

    let mut r1 = StickerRenderer::new();
    let mut r2 = StickerRenderer::new();
    let mut p1 = Pixmap::new(256, 256).unwrap();
    let mut p2 = Pixmap::new(256, 256).unwrap();
    let opts_none = RenderPetOptions::new(&pose, Direction8::DownRight.angle_rad(), sp, 128.0, 160.0, 1.3);
    let mut opts_empty = opts_none.clone();
    opts_empty.custom_primary_color = Some("");
    r1.render_to_pixmap(&mut p1, 1.0, &opts_none);
    r2.render_to_pixmap(&mut p2, 1.0, &opts_empty);
    assert_eq!(p1.data(), p2.data(), "empty custom_primary_color must preserve flagship orange!");

    // 4. Reused vs fresh renderer pixel-identical check for fur_mask & sub_mask at fractional DPRs & clipped faces (P2-04!)
    let mut reused = StickerRenderer::new();
    let poses = [
        (ClipId::Meow, 0.45, 96.0, 110.0),     // open mouth + tongue + fangs
        (ClipId::Idle, 0.15, 96.0, 110.0),     // detailed orange iris + catchlights
        (ClipId::Sleep, 0.30, 8.0, 18.0),      // partially clipped off top-left edge
        (ClipId::Meow, 0.50, -400.0, -400.0),  // completely offscreen
        (ClipId::Walk, 0.33, 96.0, 118.0),     // back on-screen after offscreen
    ];
    for dpr in [1.0f32, 1.25, 1.5, 2.0] {
        let pw = (192.0 * dpr).round() as u32;
        let ph = (192.0 * dpr).round() as u32;
        for &(clip, ph_val, cx, gy) in &poses {
            let p = evaluate_clip_pose(clip, ph_val, sp, &ClipEvalDynamics::default());
            let opts = RenderPetOptions::new(&p, Direction8::DownRight.angle_rad(), sp, cx, gy, 1.3);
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

    // Exact GPT-6.3 counterexample (P1-08): Dachshund right-paw up-right phase=0.8 shadow=false/true!
    let dach = resolve_species(SpeciesId::Dachshund);
    let dach_pose = evaluate_clip_pose(ClipId::RightPaw, 0.8, dach, &dyn_default);
    for shadow in [false, true] {
        let mut opts = RenderPetOptions::new(
            &dach_pose,
            Direction8::UpRight.angle_rad(),
            dach,
            160.0,
            180.0,
            1.3,
        );
        opts.show_ground_shadow = shadow;
        assert_encloses(&mut renderer, &mut buf, &opts, &format!("dachshund right-paw shadow={shadow}"));
    }

    // All 16 clips on Orange Tabby + loudest vocal label ("THUMP!") + bones + rebased world_hit!
    let orange = resolve_species(SpeciesId::OrangeTabby);
    let rabbit = resolve_species(SpeciesId::GreyRabbit);
    for meta in &CLIP_LIST {
        let clip = meta.id;
        let phase = if clip == ClipId::BothPaws { 0.52 } else { 0.45 };
        let pose = evaluate_clip_pose(clip, phase, orange, &dyn_default);
        let opts = RenderPetOptions::new(&pose, Direction8::DownRight.angle_rad(), orange, 160.0, 195.0, 1.3);
        assert_encloses(&mut renderer, &mut buf, &opts, &format!("orange {clip:?}"));
    }
    let mut loud_dyn = ClipEvalDynamics::default();
    loud_dyn.loud_vocal = Some(true);
    let rabbit_meow = evaluate_clip_pose(ClipId::Meow, 0.50, rabbit, &loud_dyn);
    let opts_rm = RenderPetOptions::new(&rabbit_meow, Direction8::DownRight.angle_rad(), rabbit, 160.0, 195.0, 1.3);
    assert_encloses(&mut renderer, &mut buf, &opts_rm, "rabbit THUMP! speech bubble");

    let mut bones_opts = opts_rm.clone();
    bones_opts.show_bones = true;
    assert_encloses(&mut renderer, &mut buf, &bones_opts, "rabbit show_bones");

    // Rebased world_hit ticks inside PetWindow (P1-06 + P1-08!)
    let mut wh_pose = evaluate_clip_pose(ClipId::BothPaws, 0.52, orange, &dyn_default);
    wh_pose.vfx.paw_impact = Some(PawImpactVfx {
        side: PawSide::Both,
        progress: 0.4,
        world_hit: Some((1240.0, 720.0)),
    });
    let mut wh_opts = RenderPetOptions::new(&wh_pose, Direction8::DownRight.angle_rad(), orange, 160.0, 195.0, 1.3);
    wh_opts.surface_origin = (1000.0, 500.0); // -> local (240, 220)
    wh_opts.render_world_hit_ticks = true;
    assert_encloses(&mut renderer, &mut buf, &wh_opts, "rebased world_hit inside surface");
}

#[test]
fn world_hit_rebasing_and_remote_foreground_window() {
    let orange = resolve_species(SpeciesId::OrangeTabby);
    let mut pose = evaluate_clip_pose(ClipId::LeftPaw, 0.50, orange, &ClipEvalDynamics::default());
    pose.vfx.paw_impact = Some(PawImpactVfx {
        side: PawSide::Left,
        progress: 0.35,
        world_hit: Some((1140.0, 680.0)),
    });

    let mut renderer = StickerRenderer::new();
    let mut buf = CpuFrameBuffer::new(192, 192, 1.0);

    // Case A: rebased inside local 192x192 window (`surface_origin = (1000, 600)` -> `(140, 80)`)
    let mut opts = RenderPetOptions::new(&pose, Direction8::Right.angle_rad(), orange, 60.0, 120.0, 1.3);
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
    render_paw_impact_ticks_in_window(&mut remote_buf, (1140.0, 680.0), 0.35, 1.3, (1100.0, 640.0));
    let remote_hit_pixels = count_box(&remote_buf, 30, 30, 65, 65);
    assert!(remote_hit_pixels > 12, "expected remote WorldHitForeground ticks, got {remote_hit_pixels} px");
}

#[test]
fn production_benchmark_window_layout_has_zero_clipped_pixels_vs_oversized_reference() {
    // P1-R3-03 & P2-R3-04: Exercises the EXACT shared production `OverlayLayoutEngine` used by `paw-app`
    // at native benchmark DPR = 2.0x across ALL 4 benchmark trajectories (30 warmup + 240 frames = 270/270 rendered),
    // comparing against an integer-aligned oversized reference surface with EXACT 0 clipped pixels outside the window,
    // PLUS GPT-6.3's overlapping click-ripple regression `(390,300)` + `(450,300)` 100ms apart AND TargetDot MoveOnly precision!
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

    // 1. ALL 4 benchmark trajectories at 2.0x DPR: 30 warmup + 240 bench frames (100% rendered & zero-clipped!)
    for &(tag, species_id, base_tier, pet_scale, stress_vfx) in &[
        ("black_cat_default", "black-cat", 192u32, 1.0f64, false),
        ("orange_tabby_default", "orange-tabby", 192u32, 1.0f64, false),
        ("orange_tabby_vfx_stress", "orange-tabby", 192u32, 1.0f64, true),
        ("orange_tabby_giant", "orange-tabby", 576u32, 2.5f64, false),
    ] {
        let species = resolve_species_str(species_id);
        let mut ctrl = PetController::new(cx0, cy0, 0x5041_5732);
        ctrl.update_settings(PetSettings {
            species_id: species_id.to_string(),
            size: pet_scale,
            sound_enabled: false,
            ..PetSettings::default()
        });
        let mut layout = OverlayLayoutEngine::new(cx0, cy0, base_tier, pet_scale);
        let mut pet_buf = CpuFrameBuffer::new(base_tier, base_tier, DPR);
        let mut ref_buf = CpuFrameBuffer::new(base_tier + PAD_LOGICAL * 2, base_tier + PAD_LOGICAL * 2, DPR);
        let (rw, rh) = layout.ripple_surface_size();
        let mut bg_bufs = [
            CpuFrameBuffer::new(rw, rh, DPR),
            CpuFrameBuffer::new(rw, rh, DPR),
        ];
        let mut rip_ref = CpuFrameBuffer::new(rw + PAD_LOGICAL * 2, rh + PAD_LOGICAL * 2, DPR);
        let mut now_ms = 1000.0;
        let max_render_scale = pet_scale * 1.3;

        // Warmup (all 30 frames rendered & checked!)
        for w in 0..30usize {
            let ang = (w as f64) * 0.08;
            ctrl.set_cursor_target(cx0 + ang.cos() * 140.0, cy0 + ang.sin() * 90.0, now_ms);
            now_ms += 8.3333;
            let pose = ctrl.step(1.0 / 120.0, now_ms, None);
            let render_scale = ctrl.get_effective_scale() * 1.3;
            let ground_world_y = ctrl.y + 8.0 * render_scale;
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
            let render_scale = ctrl.get_effective_scale() * 1.3;
            let ground_world_y = ctrl.y + 8.0 * render_scale;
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

    // 2. P1-R5-01 EXACT nearby-ripple + active TargetDot regression:
    //    Stationary 192px PetWindow centered at (420, 300), size 1.0 (scale 1.3), `show_pointer_dot = true`,
    //    clicks at (400, 300) and (440, 300) -> BOTH ripples fit inside PetWindow and MUST be immutably owned
    //    by `PetWindow` (`local_ripples.count == 2`), using 0 background ripple slots while TargetDot stays active!
    {
        let species = resolve_species(SpeciesId::OrangeTabby);
        let mut ctrl = PetController::new(420.0, 300.0, 7);
        ctrl.update_settings(PetSettings {
            species_id: "orange-tabby".to_string(),
            size: 1.0,
            show_pointer_dot: true,
            sound_enabled: false,
            ..PetSettings::default()
        });
        let mut layout = OverlayLayoutEngine::new(420.0, 300.0, 192, 1.0);
        let mut now_ms = 1000.0;
        ctrl.on_mouse_down(0, 400.0, 300.0, now_ms);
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
                ctrl.on_mouse_down(0, 440.0, 300.0, now_ms);
            }
            let pose = ctrl.step(1.0 / 120.0, now_ms, None);
            let render_scale = ctrl.get_effective_scale() * 1.3;
            let ground_world_y = ctrl.y + 8.0 * render_scale;
            let plan = layout.plan_frame(
                &pose, ctrl.facing_angle, species, ctrl.x, ground_world_y,
                render_scale, 1.3, DPR, 1.0 / 120.0, true, false,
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
        let species = resolve_species(SpeciesId::OrangeTabby);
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
                &pose, 0.0, species, 700.0, 300.0 + 8.0 * 1.3,
                1.3, 1.3, DPR, 1.0 / 120.0, true, false,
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

    // 4. P2-R5-01 / P1-R3-03 Defect B: Mutant-killing Hover-shrink release regression!
    //    Strictly monotonic warmup timestamps (1000..2264ms -> click 1 @ 2300ms), frame-11 scroll interruption
    //    so click 2 spawns IMMEDIATELY on frame 12 while `render_scale ≈ 0.815` (BEFORE expanding to 1.3)!
    //    Explicitly verifies on frame 12 that current-scale bounds WOULD fit in Slot 1 while lifetime-scale
    //    bounds EXCEED Slot 1 (killing any current-scale mutant!), AND 0 clipped pixels through expansion to 1.3!
    {
        let species = resolve_species(SpeciesId::OrangeTabby);
        let mut ctrl = PetController::new(410.0, 300.0, 7);
        ctrl.set_hover_shrink(true);
        // Strictly monotonic warmup timestamps ending at 2264ms
        for i in 0..80 {
            ctrl.step(0.016, 1000.0 + (i as f64) * 16.0, None);
        }
        assert!(ctrl.get_effective_scale() * 1.3 < 0.78, "Expected settled hover-shrunk scale");

        // Place PetWindow away from (390,300)/(430,300) when planning background ripple slots so BOTH ripples
        // test background-slot sharing eligibility directly under the real controller's hover-shrink scale curve!
        let mut layout = OverlayLayoutEngine::new(120.0, 300.0, 192, 1.0);
        let t0 = 2300.0;
        ctrl.on_mouse_down(0, 390.0, 300.0, t0);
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
                ctrl.on_mouse_down(0, 430.0, 300.0, now_ms);
                ctrl.set_hover_shrink(false);
            }
            let pose = ctrl.step(1.0 / 120.0, now_ms, None);
            let render_scale = ctrl.get_effective_scale() * 1.3;
            hover_released_scale_seen = hover_released_scale_seen.max(render_scale);
            let plan = layout.plan_frame(
                &pose, ctrl.facing_angle, species, 120.0, 300.0 + 8.0 * render_scale,
                render_scale, ctrl.settings.size * 1.3, DPR, 1.0 / 120.0, true, false,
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
                assert_eq!(ctrl.click_ripples.len(), 2, "P2-R5-01 frame 12 must have BOTH ripples live immediately!");
                let s1_rect = slot1_rect_opt.expect("slot 1 rect from frame 0");
                let rip2 = ctrl.click_ripples[1];
                let cur_bounds = click_ripple_max_bounds(&rip2, render_scale);
                let life_bounds = click_ripple_max_bounds(&rip2, ctrl.settings.size * 1.3);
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
            hover_released_scale_seen > 1.25,
            "Expected hover release to expand render_scale near 1.3, saw {hover_released_scale_seen}"
        );
    }

    // 5. P1-R6-01 Moving-pet max-tier overflow regression:
    //    Pet at (420,300), size=1.0, follow_speed=2.5. Click at center (immortal PetWindow ownership!),
    //    then sprint cursor horizontally at 2,000 px/s across 400ms+ so pet_bounds U ripple_bounds exceeds 576px.
    //    Verifies: (a) pet_tier <= 576, (b) 0 clipped pixels vs oversized 2.0x DPR reference on EVERY frame
    //    (both PetWindow & surviving local ripples!), (c) outrun local ripple is tombstoned — NEVER migrates
    //    to WorldFxBackground and NEVER resurrects even when pet sprints back toward (420,300)!
    {
        let species = resolve_species(SpeciesId::OrangeTabby);
        let mut ctrl = PetController::new(420.0, 300.0, 7);
        ctrl.update_settings(PetSettings {
            species_id: "orange-tabby".to_string(),
            size: 1.0,
            follow_speed: 2.5,
            sound_enabled: false,
            ..PetSettings::default()
        });
        let mut layout = OverlayLayoutEngine::new(420.0, 300.0, 192, 1.0);
        let t0 = 1000.0;
        ctrl.on_mouse_down(0, 420.0, 300.0, t0);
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
            let render_scale = ctrl.get_effective_scale() * 1.3;
            let ground_world_y = ctrl.y + 8.0 * render_scale;
            let plan = layout.plan_frame(
                &pose, ctrl.facing_angle, species, ctrl.x, ground_world_y,
                render_scale, 1.3, DPR, 1.0 / 120.0, true, false,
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
        let species = resolve_species(SpeciesId::OrangeTabby);
        let mut ctrl = PetController::new(420.0, 300.0, 7);
        ctrl.update_settings(PetSettings {
            species_id: "orange-tabby".to_string(),
            size: 1.0,
            show_pointer_dot: true,
            sound_enabled: false,
            ..PetSettings::default()
        });
        let mut layout = OverlayLayoutEngine::new(420.0, 300.0, 192, 1.0);
        let t0 = 1000.0;
        let mut max_live_local = 0usize;

        for step_idx in 0..55usize {
            let now_ms = t0 + (step_idx as f64) * 10.0;
            // Every 50ms: wheel-interrupt at -10ms so click spawns immediately at 0,50,100,...,400ms (9 clicks!)
            if step_idx > 0 && step_idx % 5 == 4 && step_idx <= 44 {
                ctrl.on_scroll(120.0, now_ms);
            }
            if step_idx % 5 == 0 && step_idx <= 40 {
                ctrl.on_mouse_down(0, 420.0, 300.0, now_ms);
            }
            let pose = ctrl.step(0.01, now_ms, None);
            let render_scale = ctrl.get_effective_scale() * 1.3;
            let ground_world_y = ctrl.y + 8.0 * render_scale;
            let plan = layout.plan_frame(
                &pose, ctrl.facing_angle, species, ctrl.x, ground_world_y,
                render_scale, 1.3, DPR, 0.01, true, false,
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
fn render_full_56_pose_matrix_and_vocals_qa_sheets() {
    let mut renderer = StickerRenderer::new();
    let dyn_default = ClipEvalDynamics::default();

    // Sheet 1: Full 7 species × 8 directions = 56 poses matrix (P1-18!)
    let cell = 152u32;
    let dpr = 1.5f32;
    let lw1 = 8 * cell;
    let lh1 = 7 * cell;
    let mut pix1 = Pixmap::new((lw1 as f32 * dpr) as u32, (lh1 as f32 * dpr) as u32).unwrap();
    pix1.fill(Color::from_rgba8(236, 236, 232, 255));

    for (row, sp) in SPECIES_LIST.iter().enumerate() {
        for (col, dir) in Direction8::ALL.iter().enumerate() {
            let cx = (col as f64 + 0.5) * (cell as f64);
            let gy = (row as f64 + 0.66) * (cell as f64);
            let pose = evaluate_clip_pose(ClipId::Walk, 0.22, sp, &dyn_default);
            let opts = RenderPetOptions::new(&pose, dir.angle_rad(), sp, cx, gy, 1.42);
            let res = renderer.render_to_pixmap(&mut pix1, dpr, &opts);
            assert!(
                res.tight_bounds.width > 24.0 && res.tight_bounds.height > 24.0,
                "empty bounds for {}:{}",
                sp.id.as_str(),
                dir.as_str()
            );
        }
    }
    let png1 = pix1.encode_png().expect("encode 7x8 matrix PNG");
    assert!(png1.len() > 80_000, "7x8 matrix PNG unexpectedly small: {}", png1.len());

    // Sheet 2: All 6 vocal labels (`MEOW!/WOOF!/ARF!/YAP!/PEEP!/THUMP!`), active impacts, custom colors,
    // VFX, show_bones, yarn ball reused, click ripples & target dot (4 rows × 6 cols = 24 cells)!
    let cell2 = 168u32;
    let dpr2 = 2.0f32;
    let mut pix2 = Pixmap::new((6 * cell2) * 2, (4 * cell2) * 2).unwrap();
    pix2.fill(Color::from_rgba8(236, 236, 232, 255));
    let c2 = |col: u32, row: u32| -> (f64, f64) {
        ((col as f64 + 0.5) * (cell2 as f64), (row as f64 + 0.68) * (cell2 as f64))
    };

    // Row 0: ALL 6 unique vocal labels loud (`MEOW!`, `WOOF!`, `ARF!`, `YAP!`, `PEEP!`, `THUMP!`)!
    let vocal_species = [
        SpeciesId::OrangeTabby,   // MEOW!
        SpeciesId::BrownDog,      // WOOF!
        SpeciesId::PugDog,        // ARF!
        SpeciesId::Dachshund,     // YAP!
        SpeciesId::GoldenHamster, // PEEP!
        SpeciesId::GreyRabbit,    // THUMP!
    ];
    let mut loud_dyn = ClipEvalDynamics::default();
    loud_dyn.loud_vocal = Some(true);
    for (col, sid) in vocal_species.iter().enumerate() {
        let sp = resolve_species(*sid);
        let pose = evaluate_clip_pose(ClipId::Meow, 0.50, sp, &loud_dyn);
        let (cx, gy) = c2(col as u32, 0);
        let opts = RenderPetOptions::new(&pose, Direction8::DownRight.angle_rad(), sp, cx, gy, 1.45);
        renderer.render_to_pixmap(&mut pix2, dpr2, &opts);
    }

    // Row 1: Active paw impacts & core VFX!
    let orange = resolve_species(SpeciesId::OrangeTabby);
    let dach = resolve_species(SpeciesId::Dachshund);
    let row1: [(&paw_core::species::SpeciesProfile, ClipId, f64, Direction8); 6] = [
        (orange, ClipId::BothPaws, 0.52, Direction8::DownRight), // ACTIVE both-paws impact!
        (dach, ClipId::RightPaw, 0.80, Direction8::UpRight),     // P1-08 dachshund right-paw impact!
        (orange, ClipId::PurrAndTurn, 0.52, Direction8::DownRight),
        (orange, ClipId::SpinAndFall, 0.70, Direction8::DownRight),
        (orange, ClipId::Sleep, 0.35, Direction8::DownRight),
        (orange, ClipId::Loading, 0.30, Direction8::Down),
    ];
    for (col, &(sp, clip, phase, dir)) in row1.iter().enumerate() {
        let pose = evaluate_clip_pose(clip, phase, sp, &dyn_default);
        let (cx, gy) = c2(col as u32, 1);
        let opts = RenderPetOptions::new(&pose, dir.angle_rad(), sp, cx, gy, 1.42);
        renderer.render_to_pixmap(&mut pix2, dpr2, &opts);
    }

    // Row 2: Stretch, Roll, Black Cat Meow, Custom `#f008` coat, Custom `#7B8394` coat, Show Bones!
    let black = resolve_species(SpeciesId::BlackCat);
    let (cx, gy) = c2(0, 2);
    let p_str = evaluate_clip_pose(ClipId::Stretch, 0.42, orange, &dyn_default);
    renderer.render_to_pixmap(&mut pix2, dpr2, &RenderPetOptions::new(&p_str, Direction8::Right.angle_rad(), orange, cx, gy, 1.42));

    let (cx, gy) = c2(1, 2);
    let p_roll = evaluate_clip_pose(ClipId::Roll, 0.48, orange, &dyn_default);
    renderer.render_to_pixmap(&mut pix2, dpr2, &RenderPetOptions::new(&p_roll, Direction8::Right.angle_rad(), orange, cx, gy, 1.42));

    let (cx, gy) = c2(2, 2);
    let p_bm = evaluate_clip_pose(ClipId::Meow, 0.50, black, &loud_dyn);
    renderer.render_to_pixmap(&mut pix2, dpr2, &RenderPetOptions::new(&p_bm, Direction8::DownRight.angle_rad(), black, cx, gy, 1.42));

    let (cx, gy) = c2(3, 2);
    let p_idle = evaluate_clip_pose(ClipId::Idle, 0.15, black, &dyn_default);
    let mut o_c1 = RenderPetOptions::new(&p_idle, Direction8::DownRight.angle_rad(), black, cx, gy, 1.42);
    o_c1.custom_primary_color = Some("#f008");
    renderer.render_to_pixmap(&mut pix2, dpr2, &o_c1);

    let (cx, gy) = c2(4, 2);
    let mut o_c2 = RenderPetOptions::new(&p_idle, Direction8::DownRight.angle_rad(), orange, cx, gy, 1.42);
    o_c2.custom_primary_color = Some("#7B8394");
    o_c2.custom_eye_color = Some("#6EE7B7");
    renderer.render_to_pixmap(&mut pix2, dpr2, &o_c2);

    let (cx, gy) = c2(5, 2);
    let p_bw = evaluate_clip_pose(ClipId::Walk, 0.30, black, &dyn_default);
    let mut o_bones = RenderPetOptions::new(&p_bw, Direction8::DownRight.angle_rad(), black, cx, gy, 1.42);
    o_bones.show_bones = true;
    renderer.render_to_pixmap(&mut pix2, dpr2, &o_bones);

    // Row 3: Head-only avatars (Black Cat, Orange Tabby, Rabbit), Yarn ball (reused mask), Click Ripples + Target Dot, Rebased WorldHit!
    for (col, sid) in [SpeciesId::BlackCat, SpeciesId::OrangeTabby, SpeciesId::GreyRabbit].iter().enumerate() {
        let sp = resolve_species(*sid);
        let p = evaluate_clip_pose(ClipId::Idle, 0.15, sp, &dyn_default);
        let (cx, gy) = c2(col as u32, 3);
        let mut o = RenderPetOptions::new(&p, Direction8::Down.angle_rad(), sp, cx, gy - 18.0, 1.6);
        o.head_only = true;
        renderer.render_to_pixmap(&mut pix2, dpr2, &o);
    }
    {
        let (cx, gy) = c2(3, 3);
        let mut yarn = YarnBallPhysics::new(cx, gy - 16.0);
        yarn.apply_roll_delta(18.0, -9.0);
        renderer.render_yarn_ball_reused(&mut pix2, dpr2, &yarn, 0.0, 0.0, 1.35);
    }
    {
        // Draw click ripples & target dot into a small buffer and composite onto sheet cell (4, 3)
        let mut fx_buf = CpuFrameBuffer::new(cell2, cell2, dpr2 as f64);
        fx_buf.clear_transparent();
        let ripples = [
            ClickRipple {
                x: cell2 as f64 * 0.5,
                y: cell2 as f64 * 0.62,
                started_at: 1000.0,
                duration: 0.44,
                scale_mult: 1.0,
            },
            ClickRipple {
                x: cell2 as f64 * 0.5,
                y: cell2 as f64 * 0.62,
                started_at: 1120.0,
                duration: 0.44,
                scale_mult: 1.35,
            },
        ];
        render_click_ripples(&mut fx_buf, &ripples, 1200.0, 1.3, 0.0, 0.0);
        render_target_ripple(
            &mut fx_buf,
            TargetRipple {
                x: cell2 as f64 * 0.5,
                y: cell2 as f64 * 0.34,
                alpha: 0.9,
            },
            0.0,
            0.0,
        );
        pix2.draw_pixmap(
            (4 * cell2 * 2) as i32,
            (3 * cell2 * 2) as i32,
            fx_buf.pixmap_mut().as_ref(),
            &tiny_skia::PixmapPaint::default(),
            tiny_skia::Transform::identity(),
            None,
        );
    }
    {
        let (cx, gy) = c2(5, 3);
        let mut wh_pose = evaluate_clip_pose(ClipId::LeftPaw, 0.50, orange, &dyn_default);
        wh_pose.vfx.paw_impact = Some(PawImpactVfx {
            side: PawSide::Left,
            progress: 0.32,
            world_hit: Some((cx + 22.0, gy - 4.0)),
        });
        let o = RenderPetOptions::new(&wh_pose, Direction8::Right.angle_rad(), orange, cx - 10.0, gy, 1.38);
        renderer.render_to_pixmap(&mut pix2, dpr2, &o);
    }

    let png2 = pix2.encode_png().expect("encode vocals/actions QA PNG");
    assert!(png2.len() > 60_000, "vocals QA PNG unexpectedly small: {}", png2.len());

    if std::env::var("PAW_WRITE_QA_SHEETS").ok().as_deref() == Some("1") {
        let dir = repo_qa_dir();
        std::fs::create_dir_all(&dir).expect("create docs/qa");
        let p1 = dir.join("m3_matrix_7x8.png");
        let p2 = dir.join("m3_vocals_actions_qa.png");
        std::fs::write(&p1, &png1).expect("write m3_matrix_7x8.png");
        std::fs::write(&p2, &png2).expect("write m3_vocals_actions_qa.png");
        eprintln!(
            "[M3 paw-render] wrote committed QA sheets: {} ({} bytes), {} ({} bytes)",
            p1.display(),
            png1.len(),
            p2.display(),
            png2.len()
        );
    }
}
