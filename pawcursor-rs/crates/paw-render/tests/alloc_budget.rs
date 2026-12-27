//! RFC Clause F1 Mandatory Global Allocation Counter Acceptance Suite (P1-01, P1-02, P1-03, P1-04):
//! Measures exact heap allocation counts & bytes AFTER warmup, cleanly separating:
//! 1. `paw-core::PetController::step()` hot path -> STRICT 0 allocations, 0 bytes!
//! 2. `paw-render` SDF engine (`populate_character_sdf` + `extract_union_contours_into` +
//!    `extract_part_rim_spans_into` + `is_occluded`) -> STRICT 0 allocations, 0 bytes!
//! 3. Full `StickerRenderer::render()` chain (including `tiny-skia` internal path/gradient allocs) ->
//!    measured per-frame & enforced against tight explicit acceptance caps (zero mask-sized allocs!).

use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
use paw_core::controller::PetController;
use paw_core::species::resolve_species;
use paw_core::types::{ClipId, Direction8, PetSettings, SpeciesId, CLIP_LIST};
use paw_core::yarn::YarnBallPhysics;
use paw_render::sdf::{
    populate_character_sdf, ContourPool, MultiPartSdfCompositor, RimSpanPool, PART_EAR_L,
    PART_EAR_R, PART_LEG_BL, PART_LEG_BR, PART_LEG_FL, PART_LEG_FR, PART_SKULL, PART_TAIL,
};
use paw_render::sticker::{RenderPetOptions, StickerRenderer};
use paw_render::CpuFrameBuffer;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

struct CountingAlloc;

thread_local! {
    static COUNTING_ENABLED: Cell<bool> = const { Cell::new(false) };
}

static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
static MAX_SINGLE_ALLOC: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING_ENABLED.try_with(|c| c.get()).unwrap_or(false) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
            let sz = layout.size();
            let mut cur = MAX_SINGLE_ALLOC.load(Ordering::Relaxed);
            while sz > cur {
                match MAX_SINGLE_ALLOC.compare_exchange_weak(
                    cur,
                    sz,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(next) => cur = next,
                }
            }
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNTING_ENABLED.try_with(|c| c.get()).unwrap_or(false) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(new_size, Ordering::Relaxed);
            let mut cur = MAX_SINGLE_ALLOC.load(Ordering::Relaxed);
            while new_size > cur {
                match MAX_SINGLE_ALLOC.compare_exchange_weak(
                    cur,
                    new_size,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(next) => cur = next,
                }
            }
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

fn measure_allocs<F: FnOnce()>(f: F) -> (usize, usize, usize) {
    ALLOC_COUNT.store(0, Ordering::SeqCst);
    ALLOC_BYTES.store(0, Ordering::SeqCst);
    MAX_SINGLE_ALLOC.store(0, Ordering::SeqCst);
    COUNTING_ENABLED.with(|c| c.set(true));
    f();
    COUNTING_ENABLED.with(|c| c.set(false));
    (
        ALLOC_COUNT.load(Ordering::SeqCst),
        ALLOC_BYTES.load(Ordering::SeqCst),
        MAX_SINGLE_ALLOC.load(Ordering::SeqCst),
    )
}

#[test]
fn f1_engine_zero_alloc_and_full_raster_allocation_budget() {
    // Run sequentially in one test so the global allocator counters are 100% isolated!

    // =========================================================================
    // 1. paw-core::PetController hot path (chase + clicks + scroll + meow + sit + sleep)
    // =========================================================================
    let mut ctrl = PetController::new(500.0, 400.0, 0xA110_C001);
    ctrl.update_settings(PetSettings {
        species_id: "orange-tabby".to_string(),
        size: 1.0,
        sound_enabled: true,
        ..PetSettings::default()
    });
    let mut now_ms = 1000.0;
    // Warmup
    for i in 0..30 {
        ctrl.set_cursor_target(500.0 + (i as f64) * 5.0, 400.0, now_ms);
        now_ms += 16.0;
        let _ = ctrl.step(0.016, now_ms, None);
        let _ = ctrl.drain_sound_events();
    }

    let (core_count, core_bytes, _) = measure_allocs(|| {
        for i in 0..240usize {
            let ang = (i as f64) * 0.09;
            ctrl.set_cursor_target(520.0 + ang.cos() * 240.0, 400.0 + ang.sin() * 140.0, now_ms);
            if i == 30 || i == 36 {
                ctrl.on_mouse_down(0, ctrl.x + 12.0, ctrl.y + 4.0, now_ms);
            }
            if i == 90 {
                ctrl.on_scroll(120.0, now_ms);
            }
            if i == 150 {
                ctrl.trigger_meow(true);
            }
            if i == 190 {
                ctrl.toggle_loading(3500.0, now_ms);
            }
            now_ms += 16.0;
            let _ = ctrl.step(0.016, now_ms, None);
            for _ev in ctrl.drain_sound_events() {}
        }
    });
    assert_eq!(
        core_count, 0,
        "RFC F1 violation: paw-core::PetController::step allocated {core_count} times ({core_bytes} bytes) over 240 active frames!"
    );
    assert_eq!(core_bytes, 0);

    // =========================================================================
    // 2. paw-render SDF engine (populate + dual union contours + 6 part rim spans + occlusion)
    // =========================================================================
    let orange = resolve_species(SpeciesId::OrangeTabby);
    let black = resolve_species(SpeciesId::BlackCat);
    let mut sdf = MultiPartSdfCompositor::new(96, 96);
    let mut sticker_pool = ContourPool::with_capacity(4096, 32);
    let mut fur_pool = ContourPool::with_capacity(4096, 32);
    let mut rim_pool = RimSpanPool::with_capacity(2048, 64);
    let dyn_default = ClipEvalDynamics::default();

    let rim_rules: [(usize, u32, f64, f64); 6] = [
        (PART_LEG_FL, 0, 2.6, 6.5),
        (PART_LEG_FR, 0, 2.6, 6.5),
        (PART_LEG_BL, 0, 2.6, 6.5),
        (PART_LEG_BR, 0, 2.6, 6.5),
        (PART_TAIL, 0, 2.2, 5.8),
        (PART_SKULL, (1u32 << PART_EAR_L) | (1u32 << PART_EAR_R), 5.5, 12.5),
    ];

    // Warmup
    let warm_pose = evaluate_clip_pose(ClipId::Run, 0.25, orange, &dyn_default);
    populate_character_sdf(&mut sdf, &warm_pose, Direction8::DownRight.angle_rad(), orange, false);
    sdf.extract_union_contours_into(3.0, 2, 3, &mut sticker_pool);
    sdf.extract_union_contours_into(0.0, 1, 2, &mut fur_pool);
    for &(part, excl, lo, hi) in &rim_rules {
        sdf.extract_part_rim_spans_into(part, excl, lo, hi, &mut rim_pool);
    }

    let (sdf_count, sdf_bytes, _) = measure_allocs(|| {
        for i in 0..60usize {
            let sp = if i % 2 == 0 { orange } else { black };
            let dir = Direction8::ALL[i % 8];
            let clip = CLIP_LIST[i % CLIP_LIST.len()].id;
            let phase = ((i as f64) * 0.13) % 1.0;
            let pose = evaluate_clip_pose(clip, phase, sp, &dyn_default);
            let rig = populate_character_sdf(&mut sdf, &pose, dir.angle_rad(), sp, false);
            sdf.extract_union_contours_into(3.0, 2, 3, &mut sticker_pool);
            sdf.extract_union_contours_into(0.0, 1, 2, &mut fur_pool);
            for &(part, excl, lo, hi) in &rim_rules {
                sdf.extract_part_rim_spans_into(part, excl, lo, hi, &mut rim_pool);
            }
            let _ = sdf.is_occluded(rig.head.sx, rig.head.sy, rig.head.depth, 1 << PART_SKULL, 1.2);
        }
    });
    assert_eq!(
        sdf_count, 0,
        "RFC F1 violation: paw-render SDF engine allocated {sdf_count} times ({sdf_bytes} bytes) over 60 frames!"
    );
    assert_eq!(sdf_bytes, 0);

    // Stage timing breakdown (separate from alloc check)
    {
        use std::time::Instant;
        let pose = evaluate_clip_pose(ClipId::Run, 0.25, orange, &dyn_default);
        let n = 100usize;
        let t0 = Instant::now();
        for _ in 0..n {
            populate_character_sdf(&mut sdf, &pose, Direction8::DownRight.angle_rad(), orange, false);
        }
        let pop_us = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
        let t1 = Instant::now();
        for _ in 0..n {
            sdf.extract_union_contours_into(3.0, 2, 3, &mut sticker_pool);
            sdf.extract_union_contours_into(0.0, 1, 2, &mut fur_pool);
        }
        let union_us = t1.elapsed().as_secs_f64() * 1e6 / n as f64;
        let t2 = Instant::now();
        for _ in 0..n {
            for &(part, excl, lo, hi) in &rim_rules {
                sdf.extract_part_rim_spans_into(part, excl, lo, hi, &mut rim_pool);
            }
        }
        let rim_us = t2.elapsed().as_secs_f64() * 1e6 / n as f64;
        let mut r_tmp = StickerRenderer::new();
        let mut b_tmp = CpuFrameBuffer::new(192, 192, 2.0);
        let opts = RenderPetOptions::new(&pose, Direction8::DownRight.angle_rad(), orange, 96.0, 118.0, 1.3);
        r_tmp.render(&mut b_tmp, &opts);
        let t3 = Instant::now();
        for _ in 0..n {
            b_tmp.clear_transparent();
            r_tmp.render(&mut b_tmp, &opts);
        }
        let full_ot_us = t3.elapsed().as_secs_f64() * 1e6 / n as f64;
        let bpose = evaluate_clip_pose(ClipId::Run, 0.25, black, &dyn_default);
        let bopts = RenderPetOptions::new(&bpose, Direction8::DownRight.angle_rad(), black, 96.0, 118.0, 1.3);
        r_tmp.render(&mut b_tmp, &bopts);
        let t4 = Instant::now();
        for _ in 0..n {
            b_tmp.clear_transparent();
            r_tmp.render(&mut b_tmp, &bopts);
        }
        let full_bc_us = t4.elapsed().as_secs_f64() * 1e6 / n as f64;
        eprintln!(
            "[Stage Timing] populate={pop_us:.1}us | union_contours={union_us:.1}us | rim_spans={rim_us:.1}us | full_black_cat={full_bc_us:.1}us | full_orange_tabby={full_ot_us:.1}us"
        );
    }

    // =========================================================================
    // 3. Full StickerRenderer::render() rasterization chain (including tiny-skia internals)
    // =========================================================================
    let mut renderer = StickerRenderer::new();
    let mut buf = CpuFrameBuffer::new(192, 192, 2.0);
    let mut yarn = YarnBallPhysics::new(96.0, 110.0);

    // Warmup masks & pools at 384x384 physical pixels
    let warm_opts = RenderPetOptions::new(&warm_pose, Direction8::DownRight.angle_rad(), orange, 96.0, 118.0, 1.3);
    renderer.render(&mut buf, &warm_opts);
    renderer.render_yarn_ball_reused(buf.pixmap_mut(), 2.0, &yarn, 0.0, 0.0, 1.3);

    let frames = 60usize;
    let mut bgra_out = vec![0u8; (buf.physical_width() as usize) * 4 * (buf.physical_height() as usize)];
    let stride = (buf.physical_width() as usize) * 4;

    let mut bc_max_f_allocs = 0usize;
    let mut bc_max_f_bytes = 0usize;
    let mut bc_max_single = 0usize;
    let mut bc_total_allocs = 0usize;
    let mut bc_total_bytes = 0usize;
    for i in 0..frames {
        let phase = (i as f64) / (frames as f64);
        let pose = evaluate_clip_pose(ClipId::Run, phase, black, &dyn_default);
        let (c, b, m) = measure_allocs(|| {
            buf.clear_transparent();
            let opts = RenderPetOptions::new(&pose, Direction8::DownRight.angle_rad(), black, 96.0, 118.0, 1.3);
            renderer.render(&mut buf, &opts);
            buf.write_premultiplied_bgra_strided(&mut bgra_out, stride);
        });
        bc_max_f_allocs = bc_max_f_allocs.max(c);
        bc_max_f_bytes = bc_max_f_bytes.max(b);
        bc_max_single = bc_max_single.max(m);
        bc_total_allocs += c;
        bc_total_bytes += b;
    }

    let mut ot_max_f_allocs = 0usize;
    let mut ot_max_f_bytes = 0usize;
    let mut ot_max_single = 0usize;
    let mut ot_total_allocs = 0usize;
    let mut ot_total_bytes = 0usize;
    for i in 0..frames {
        let phase = (i as f64) / (frames as f64);
        let pose = evaluate_clip_pose(ClipId::Run, phase, orange, &dyn_default);
        let (c, b, m) = measure_allocs(|| {
            buf.clear_transparent();
            let opts = RenderPetOptions::new(&pose, Direction8::DownRight.angle_rad(), orange, 96.0, 118.0, 1.3);
            renderer.render(&mut buf, &opts);
            buf.write_premultiplied_bgra_strided(&mut bgra_out, stride);
        });
        ot_max_f_allocs = ot_max_f_allocs.max(c);
        ot_max_f_bytes = ot_max_f_bytes.max(b);
        ot_max_single = ot_max_single.max(m);
        ot_total_allocs += c;
        ot_total_bytes += b;
    }

    let mut yarn_max_f_allocs = 0usize;
    let mut yarn_max_f_bytes = 0usize;
    let mut yarn_max_single = 0usize;
    let mut yarn_total_allocs = 0usize;
    let mut yarn_total_bytes = 0usize;
    for _ in 0..frames {
        let (c, b, m) = measure_allocs(|| {
            yarn.apply_roll_delta(4.0, -2.0);
            buf.clear_transparent();
            renderer.render_yarn_ball_reused(buf.pixmap_mut(), 2.0, &yarn, 0.0, 0.0, 1.3);
            buf.write_premultiplied_bgra_strided(&mut bgra_out, stride);
        });
        yarn_max_f_allocs = yarn_max_f_allocs.max(c);
        yarn_max_f_bytes = yarn_max_f_bytes.max(b);
        yarn_max_single = yarn_max_single.max(m);
        yarn_total_allocs += c;
        yarn_total_bytes += b;
    }

    // Also prove P2-05 at giant tier 576x576@2x (1152x1152 mask = 1,327,104 B!): reused yarn_mask -> 0 mask reallocs!
    let mut big_buf = CpuFrameBuffer::new(576, 576, 2.0);
    renderer.render_yarn_ball_reused(big_buf.pixmap_mut(), 2.0, &yarn, 0.0, 0.0, 2.5);
    let (_, _, big_yarn_max) = measure_allocs(|| {
        for _ in 0..8 {
            yarn.apply_roll_delta(5.0, -3.0);
            renderer.render_yarn_ball_reused(big_buf.pixmap_mut(), 2.0, &yarn, 0.0, 0.0, 2.5);
        }
    });

    let bc_per_frame = bc_total_allocs as f64 / frames as f64;
    let bc_kb_per_frame = (bc_total_bytes as f64 / frames as f64) / 1024.0;
    let ot_per_frame = ot_total_allocs as f64 / frames as f64;
    let ot_kb_per_frame = (ot_total_bytes as f64 / frames as f64) / 1024.0;
    let yarn_per_frame = yarn_total_allocs as f64 / frames as f64;
    let yarn_kb_per_frame = (yarn_total_bytes as f64 / frames as f64) / 1024.0;

    eprintln!(
        "[RFC F1 Alloc Budget (PER-FRAME + BGRA export)] core=0 allocs/0B | sdf=0 allocs/0B | black-cat avg={bc_per_frame:.1} max={bc_max_f_allocs} allocs/f (avg={bc_kb_per_frame:.1} max={:.1} KiB/f, max_single={bc_max_single}B) | orange-tabby avg={ot_per_frame:.1} max={ot_max_f_allocs} allocs/f (avg={ot_kb_per_frame:.1} max={:.1} KiB/f, max_single={ot_max_single}B) | yarn avg={yarn_per_frame:.1} max={yarn_max_f_allocs} allocs/f (avg={yarn_kb_per_frame:.1} max={:.1} KiB/f, giant_1152_max={big_yarn_max}B)",
        bc_max_f_bytes as f64 / 1024.0,
        ot_max_f_bytes as f64 / 1024.0,
        yarn_max_f_bytes as f64 / 1024.0,
    );

    // Enforce STRICT PER-FRAME ceilings (not just averages!) for full raster + BGRA export (P1-R2-01):
    assert!(bc_max_single < 65_536, "black-cat unexpected large allocation: {bc_max_single}B");
    assert!(ot_max_single < 65_536, "orange-tabby unexpected large allocation: {ot_max_single}B");
    assert!(yarn_max_single < 65_536, "yarn_reused unexpected large allocation: {yarn_max_single}B");
    assert!(big_yarn_max < 65_536, "giant 1152x1152 yarn_reused allocated a full mask: {big_yarn_max}B");
    assert!(bc_max_f_allocs <= 300, "black-cat single-frame alloc count exceeded 300: {bc_max_f_allocs}");
    assert!(bc_max_f_bytes <= 320 * 1024, "black-cat single-frame bytes exceeded 320 KiB: {bc_max_f_bytes}");
    assert!(ot_max_f_allocs <= 700, "orange-tabby single-frame alloc count exceeded 700: {ot_max_f_allocs}");
    assert!(ot_max_f_bytes <= 600 * 1024, "orange-tabby single-frame bytes exceeded 600 KiB: {ot_max_f_bytes}");
    assert!(yarn_max_f_allocs <= 200, "yarn single-frame alloc count exceeded 200: {yarn_max_f_allocs}");
    assert!(yarn_max_f_bytes <= 260 * 1024, "yarn single-frame bytes exceeded 260 KiB: {yarn_max_f_bytes}");
}
