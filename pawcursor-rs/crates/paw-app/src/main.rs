#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]
//! TailKitty v2 Native CPU Entry Point & M1 4-Workload Hardware Benchmark Suite (RFC F2/F3/F5).
//! Round-2 hardened:
//! - Per-frame `objc2::rc::autoreleasepool`
//! - Strict CLI validation (non-zero exit on invalid backend / zero frames / failed click-through check)
//! - Per-backend live WindowServer / Win32 underneath-receiver click-through verification (P2-10)
//! - 5-way split P50/P95/P99 timings + consistent `attempted_fps` and `submitted_fps` (P2-13)
//! - L3 multi-display migration (when >=2 displays) + dynamic scale (`1.0 <-> primary_scale`) +
//!   forced 576x576 dual-pool rebuild + DisplayEpoch stale-frame rejection & slot hiding (P1-4/P1-5)
//! - L4 Coordinator-driven 3-layer stress with genuine effect expiry & idle buffer reclamation (P2-9)
//! - Full Windows M1 L1–L4 + ULWIndirect + RawInput/Broadcast pump + WindowFromPoint suite (P1-2/P1-3)

mod hotkeys;
mod instance;
#[cfg(target_os = "macos")]
mod prefs_macos;
mod prefs_shared;
#[cfg(target_os = "windows")]
mod prefs_windows;
mod provenance;
#[cfg(target_os = "macos")]
mod runtime_macos;
#[cfg(target_os = "windows")]
mod runtime_windows;
mod scheduler;
mod settings_store;
mod timeline;
mod tray;

/// MAKEINTRESOURCEW(1) matches the RT_GROUP_ICON in pawcursor.rc and build.rs.
#[cfg(target_os = "windows")]
const APP_ICON_RESOURCE: windows::core::PCWSTR = windows::core::PCWSTR(1usize as *const u16);

use paw_core::controller::PetController;
use paw_core::species::{BLACK_CAT, BLACK_CAT_ID, RENDER_SCALE};
use paw_core::types::PetSettings;
use paw_core::{
    DisplayEpoch, EffectOwner, LogicalRect, PhysicalDirtyRect, SubmissionPlan, SurfaceLayerRole,
};
use paw_platform::coordinator::{EffectKind, WindowCoordinator, MAX_WORLD_FX_SLOTS};
#[cfg(target_os = "macos")]
use paw_platform::MacPresenterKind;
use paw_platform::{NativeOverlayWindow, PresentOutcome, PresentTimingUs};
use paw_render::layout::{BgSlotPlan, OverlayLayoutEngine, MAX_BG_FX_SLOTS};
use paw_render::sticker::{
    click_ripple_max_bounds, render_click_ripples, render_paw_impact_ticks_in_window,
    render_target_ripple, RenderPetOptions, StickerRenderer,
};
use paw_render::{
    render_m1_click_ripple, render_m1_dynamic_pet, render_m1_hit_spark, render_m1_target_dot,
    CpuFrameBuffer,
};
use serde::{Deserialize, Serialize};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Zero-overhead gated global allocation counter for RFC Clause F1 telemetry (P1-04).
struct PawCountingAlloc;

thread_local! {
    static PAW_ALLOC_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

static PAW_ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static PAW_ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
static PAW_DEALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static PAW_DEALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
static PAW_ALLOC_MAX_SINGLE: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static PAW_GLOBAL_ALLOC: PawCountingAlloc = PawCountingAlloc;

unsafe impl GlobalAlloc for PawCountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if PAW_ALLOC_ACTIVE.try_with(|c| c.get()).unwrap_or(false) {
            PAW_ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            let sz = layout.size();
            PAW_ALLOC_BYTES.fetch_add(sz, Ordering::Relaxed);
            let mut cur = PAW_ALLOC_MAX_SINGLE.load(Ordering::Relaxed);
            while sz > cur {
                match PAW_ALLOC_MAX_SINGLE.compare_exchange_weak(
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
        if PAW_ALLOC_ACTIVE.try_with(|c| c.get()).unwrap_or(false) {
            PAW_DEALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            PAW_DEALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        }
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if PAW_ALLOC_ACTIVE.try_with(|c| c.get()).unwrap_or(false) {
            PAW_DEALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            PAW_DEALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
            PAW_ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            PAW_ALLOC_BYTES.fetch_add(new_size, Ordering::Relaxed);
            let mut cur = PAW_ALLOC_MAX_SINGLE.load(Ordering::Relaxed);
            while new_size > cur {
                match PAW_ALLOC_MAX_SINGLE.compare_exchange_weak(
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

#[cfg(target_os = "macos")]
pub(crate) fn measure_net_rust_heap<R, F: FnOnce() -> R>(enabled: bool, f: F) -> (R, isize, isize) {
    if !enabled {
        return (f(), 0, 0);
    }
    PAW_ALLOC_COUNT.store(0, Ordering::SeqCst);
    PAW_ALLOC_BYTES.store(0, Ordering::SeqCst);
    PAW_DEALLOC_COUNT.store(0, Ordering::SeqCst);
    PAW_DEALLOC_BYTES.store(0, Ordering::SeqCst);
    PAW_ALLOC_ACTIVE.with(|c| c.set(true));
    let out = f();
    PAW_ALLOC_ACTIVE.with(|c| c.set(false));
    let net_a = (PAW_ALLOC_COUNT.load(Ordering::SeqCst) as isize)
        - (PAW_DEALLOC_COUNT.load(Ordering::SeqCst) as isize);
    let net_b = (PAW_ALLOC_BYTES.load(Ordering::SeqCst) as isize)
        - (PAW_DEALLOC_BYTES.load(Ordering::SeqCst) as isize);
    (out, net_a, net_b)
}

pub(crate) fn measure_allocs_scope<R, F: FnOnce() -> R>(f: F) -> (R, usize, usize, usize) {
    PAW_ALLOC_COUNT.store(0, Ordering::SeqCst);
    PAW_ALLOC_BYTES.store(0, Ordering::SeqCst);
    PAW_ALLOC_MAX_SINGLE.store(0, Ordering::SeqCst);
    PAW_ALLOC_ACTIVE.with(|c| c.set(true));
    let out = f();
    PAW_ALLOC_ACTIVE.with(|c| c.set(false));
    (
        out,
        PAW_ALLOC_COUNT.load(Ordering::SeqCst),
        PAW_ALLOC_BYTES.load(Ordering::SeqCst),
        PAW_ALLOC_MAX_SINGLE.load(Ordering::SeqCst),
    )
}

fn parse_frames_arg(args: &[String], default_frames: usize) -> usize {
    const MAX_FRAMES: usize = 100_000;
    let Some(raw) = args.iter().find_map(|a| a.strip_prefix("--frames=")) else {
        return default_frames;
    };
    match raw.parse::<usize>() {
        Ok(n) if (1..=MAX_FRAMES).contains(&n) => n,
        _ => {
            eprintln!("Invalid --frames value '{raw}'. Expected integer in 1..={MAX_FRAMES}.");
            std::process::exit(2);
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct LatencyStatsUs {
    pub p50_us: f64,
    pub p95_us: f64,
    pub p99_us: f64,
    pub mean_us: f64,
}

#[derive(Debug, Serialize)]
struct ClickThroughReport {
    backend: String,
    attempted: u64,
    hit_underneath_receiver: u64,
    intercepted_by_overlay: u64,
    other_window_above: u64,
    focus_stolen: u64,
    overlay_property_failures: u64,
}

#[derive(Debug, Serialize)]
struct WorkloadResult {
    workload: String,
    backend: String,
    tier_logical_px: u32,
    scale_factor: f64,
    monitor_id: u32,
    color_space_id: u32,
    attempted_frames: usize,
    attempted_fps: f64,
    submitted_fps: f64,
    missed_deadlines: u64,
    raster: LatencyStatsUs,
    pixel_export: LatencyStatsUs,
    present_api: LatencyStatsUs,
    runloop: LatencyStatsUs,
    total_frame: LatencyStatsUs,
    submitted: u64,
    move_only: u64,
    skipped_busy: u64,
    partial_frames: u64,
    fully_skipped_frames: u64,
    idle_reclamations: u64,
    rejected_stale_epoch: u64,
    pool_rebuilds: u64,
    active_pool_mib: f64,
    actual_peak_mib: f64,
    theoretical_budget_mib: f64,
    immutable_owner_violations: u64,
    click_through_property_failures: u64,
}

#[derive(Debug, Serialize)]
struct M1BenchBundle {
    platform: String,
    display_count: usize,
    primary_monitor_id: u32,
    primary_color_space_id: u32,
    primary_logical_size: [f64; 2],
    primary_scale: f64,
    input_primary_ok: bool,
    input_fallback_ok: bool,
    click_through_live_checks: Vec<ClickThroughReport>,
    workloads: Vec<WorkloadResult>,
}

pub(crate) fn compute_stats(samples: &mut [f64]) -> LatencyStatsUs {
    if samples.is_empty() {
        return LatencyStatsUs {
            p50_us: 0.0,
            p95_us: 0.0,
            p99_us: 0.0,
            mean_us: 0.0,
        };
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    let n = samples.len();
    let p = |q: f64| -> f64 {
        let idx = ((q * (n as f64 - 1.0)).round() as usize).min(n - 1);
        samples[idx]
    };
    let mean = samples.iter().sum::<f64>() / (n as f64);
    LatencyStatsUs {
        p50_us: p(0.50),
        p95_us: p(0.95),
        p99_us: p(0.99),
        mean_us: mean,
    }
}

fn pet_scale_for_tier(tier: u32) -> f32 {
    match tier {
        0..=192 => 1.0,
        193..=256 => 1.3,
        257..=384 => 1.8,
        _ => 2.5,
    }
}

#[cfg(target_os = "macos")]
fn pump_runloop_once() -> f64 {
    use objc2_foundation::{NSDate, NSRunLoop};
    let t0 = Instant::now();
    let rl = NSRunLoop::mainRunLoop();
    let until = NSDate::dateWithTimeIntervalSinceNow(0.0);
    rl.runUntilDate(&until);
    t0.elapsed().as_secs_f64() * 1e6
}

#[cfg(target_os = "macos")]
fn run_macos_m1_bench(
    backends: &[MacPresenterKind],
    frames_per_workload: usize,
) -> Result<M1BenchBundle, String> {
    use objc2::rc::autoreleasepool;
    use objc2::MainThreadMarker;
    use paw_platform::macos::{
        all_displays_info, init_macos_accessory_app, probe_macos_input_capabilities,
        verify_live_windowserver_click_through, MacOverlayWindow,
    };

    let mtm = MainThreadMarker::new().ok_or_else(|| "Must run on macOS main thread".to_string())?;
    let _app = init_macos_accessory_app(mtm);
    let displays = all_displays_info(mtm);
    let disp = displays[0];
    let scale = disp.key.scale_factor();
    let primary_h = disp.primary_logical_height;
    let (listen_access, cg_fallback_ok) = probe_macos_input_capabilities();

    let cx0 = disp.logical_bounds.x + disp.logical_bounds.width * 0.5;
    let cy0 = disp.logical_bounds.y + disp.logical_bounds.height * 0.5;
    let period_ns: u64 = 8_333_333; // 120Hz absolute deadline step

    let mut click_reports = Vec::new();
    let mut all_workloads = Vec::new();

    for &backend in backends {
        let backend_name = match backend {
            MacPresenterKind::CgImage => "cgimage",
            MacPresenterKind::IoSurface => "iosurface",
        };

        // --- Per-Backend Live WindowServer Underneath-Receiver Click-Through Check (P2-10!) ---
        let click_report = autoreleasepool(|_| -> Result<ClickThroughReport, String> {
            let ep = DisplayEpoch(1);
            let mut bg = MacOverlayWindow::new(
                mtm,
                SurfaceLayerRole::WorldFxBackground,
                backend,
                LogicalRect::centered(cx0, cy0, 192.0, 192.0),
                scale,
                primary_h,
            )?;
            let mut pet = MacOverlayWindow::new(
                mtm,
                SurfaceLayerRole::PetBody,
                backend,
                LogicalRect::centered(cx0, cy0, 192.0, 192.0),
                scale,
                primary_h,
            )?;
            let mut fg = MacOverlayWindow::new(
                mtm,
                SurfaceLayerRole::WorldHitForeground,
                backend,
                LogicalRect::centered(cx0, cy0, 192.0, 192.0),
                scale,
                primary_h,
            )?;
            let mut b1 = CpuFrameBuffer::new(192, 192, scale);
            render_m1_click_ripple(&mut b1, 0.35, 1.3);
            let mut b2 = CpuFrameBuffer::new(192, 192, scale);
            render_m1_dynamic_pet(&mut b2, 1, 1.0, 0.0, 0.0);
            let mut b3 = CpuFrameBuffer::new(192, 192, scale);
            render_m1_hit_spark(&mut b3, 0.3);

            bg.present(ep, LogicalRect::centered(cx0, cy0, 192.0, 192.0), scale, SubmissionPlan::Full, Some(&b1))?;
            pet.present(ep, LogicalRect::centered(cx0, cy0, 192.0, 192.0), scale, SubmissionPlan::Full, Some(&b2))?;
            fg.present(ep, LogicalRect::centered(cx0, cy0, 192.0, 192.0), scale, SubmissionPlan::Full, Some(&b3))?;
            pump_runloop_once();

            let res = verify_live_windowserver_click_through(mtm, &[&bg, &pet, &fg], cx0, cy0, primary_h);
            fg.close_and_release();
            pet.close_and_release();
            bg.close_and_release();
            pump_runloop_once();

            // P2-10: Strict 25/25 click-through gate — zero unrelated hits, interceptions, focus steals, or property failures!
            if res.attempted != 25
                || res.hit_underneath_receiver != 25
                || res.other_window_above != 0
                || res.intercepted_by_overlay != 0
                || res.focus_stolen != 0
                || res.overlay_property_failures != 0
            {
                return Err(format!(
                    "Live click-through verification FAILED for {backend_name}: {:?}",
                    res
                ));
            }

            Ok(ClickThroughReport {
                backend: backend_name.to_string(),
                attempted: res.attempted,
                hit_underneath_receiver: res.hit_underneath_receiver,
                intercepted_by_overlay: res.intercepted_by_overlay,
                other_window_above: res.other_window_above,
                focus_stolen: res.focus_stolen,
                overlay_property_failures: res.overlay_property_failures,
            })
        })?;
        click_reports.push(click_report);

        // --- L1: Move-only (fixed 192x192 pixels, moving at 120Hz absolute deadline) ---
        {
            let ep = DisplayEpoch(1);
            let mut win = MacOverlayWindow::new(
                mtm,
                SurfaceLayerRole::PetBody,
                backend,
                LogicalRect::centered(cx0, cy0, 192.0, 192.0),
                scale,
                primary_h,
            )?;
            let mut buf = CpuFrameBuffer::new(192, 192, scale);
            render_m1_dynamic_pet(&mut buf, 0, 1.0, 0.0, 0.0);
            win.present(ep, LogicalRect::centered(cx0, cy0, 192.0, 192.0), scale, SubmissionPlan::Full, Some(&buf))?;
            pump_runloop_once();
            win.reset_telemetry_counters();

            let mut raster_us = Vec::with_capacity(frames_per_workload);
            let mut export_us = Vec::with_capacity(frames_per_workload);
            let mut api_us = Vec::with_capacity(frames_per_workload);
            let mut rl_us = Vec::with_capacity(frames_per_workload);
            let mut total_us = Vec::with_capacity(frames_per_workload);
            let mut missed = 0u64;
            let mut ct_prop_fail = 0u64;
            let bench_start = Instant::now();

            for i in 0..frames_per_workload {
                let deadline = bench_start + Duration::from_nanos((i as u64 + 1) * period_ns);
                autoreleasepool(|_| -> Result<(), String> {
                    let t0 = Instant::now();
                    let ang = (i as f64) * 0.06;
                    let rect = LogicalRect::centered(cx0 + ang.cos() * 140.0, cy0 + ang.sin() * 90.0, 192.0, 192.0);
                    raster_us.push(0.0);
                    let (outcome, timing) = win.present(ep, rect, scale, SubmissionPlan::MoveOnly, None)?;
                    if matches!(outcome, PresentOutcome::MovedOnly | PresentOutcome::Submitted) {
                        export_us.push(timing.pixel_export_us);
                        api_us.push(timing.present_api_us);
                    }
                    rl_us.push(pump_runloop_once());
                    total_us.push(t0.elapsed().as_secs_f64() * 1e6);
                    if !win.verify_click_through_properties() {
                        ct_prop_fail += 1;
                    }
                    Ok(())
                })?;
                let now = Instant::now();
                if now < deadline {
                    std::thread::sleep(deadline - now);
                } else {
                    missed += 1;
                }
            }
            if ct_prop_fail > 0 {
                return Err(format!("L1_move_only click-through property failures={ct_prop_fail} ({backend_name})"));
            }
            let elapsed_s = bench_start.elapsed().as_secs_f64().max(1e-6);
            let tel = win.telemetry();
            all_workloads.push(WorkloadResult {
                workload: "L1_move_only".to_string(),
                backend: backend_name.to_string(),
                tier_logical_px: 192,
                scale_factor: scale,
                monitor_id: disp.key.monitor_id,
                color_space_id: disp.key.color_space_id,
                attempted_frames: frames_per_workload,
                attempted_fps: (frames_per_workload as f64) / elapsed_s,
                submitted_fps: ((tel.submitted_frames + tel.move_only_frames) as f64) / elapsed_s,
                missed_deadlines: missed,
                raster: compute_stats(&mut raster_us),
                pixel_export: compute_stats(&mut export_us),
                present_api: compute_stats(&mut api_us),
                runloop: compute_stats(&mut rl_us),
                total_frame: compute_stats(&mut total_us),
                submitted: tel.submitted_frames,
                move_only: tel.move_only_frames,
                skipped_busy: tel.skipped_busy_frames,
                partial_frames: 0,
                fully_skipped_frames: 0,
                idle_reclamations: 0,
                rejected_stale_epoch: tel.rejected_stale_epoch_frames,
                pool_rebuilds: tel.pool_rebuilds,
                active_pool_mib: tel.active_pool_bytes as f64 / (1024.0 * 1024.0),
                actual_peak_mib: tel.actual_peak_bytes as f64 / (1024.0 * 1024.0),
                theoretical_budget_mib: tel.theoretical_budget_bytes as f64 / (1024.0 * 1024.0),
                immutable_owner_violations: 0,
                click_through_property_failures: ct_prop_fail,
            });
            win.close_and_release();
            pump_runloop_once();
        }

        // --- L2: Dynamic pixels every frame across ALL key tiers (192, 256, 384, 576) ---
        for &tier in &[192u32, 256, 384, 576] {
            let ep = DisplayEpoch(1);
            let pet_scale = pet_scale_for_tier(tier);
            let mut win = MacOverlayWindow::new(
                mtm,
                SurfaceLayerRole::PetBody,
                backend,
                LogicalRect::centered(cx0, cy0, tier as f64, tier as f64),
                scale,
                primary_h,
            )?;
            let mut buf = CpuFrameBuffer::new(tier, tier, scale);

            let mut raster_us = Vec::with_capacity(frames_per_workload);
            let mut export_us = Vec::with_capacity(frames_per_workload);
            let mut api_us = Vec::with_capacity(frames_per_workload);
            let mut rl_us = Vec::with_capacity(frames_per_workload);
            let mut total_us = Vec::with_capacity(frames_per_workload);
            let mut missed = 0u64;
            let mut ct_prop_fail = 0u64;
            let bench_start = Instant::now();

            for i in 0..frames_per_workload {
                let deadline = bench_start + Duration::from_nanos((i as u64 + 1) * period_ns);
                autoreleasepool(|_| -> Result<(), String> {
                    let t0 = Instant::now();
                    let ang = (i as f64) * 0.055;
                    let rect = LogicalRect::centered(cx0 + ang.cos() * 120.0, cy0 + ang.sin() * 80.0, tier as f64, tier as f64);
                    let tr = Instant::now();
                    render_m1_dynamic_pet(&mut buf, i as u64, pet_scale, (ang.sin() * 8.0) as f32, 0.0);
                    raster_us.push(tr.elapsed().as_secs_f64() * 1e6);

                    let (outcome, timing) = win.present(ep, rect, scale, SubmissionPlan::Full, Some(&buf))?;
                    if outcome == PresentOutcome::Submitted {
                        export_us.push(timing.pixel_export_us);
                        api_us.push(timing.present_api_us);
                    }
                    rl_us.push(pump_runloop_once());
                    total_us.push(t0.elapsed().as_secs_f64() * 1e6);
                    if !win.verify_click_through_properties() {
                        ct_prop_fail += 1;
                    }
                    Ok(())
                })?;
                let now = Instant::now();
                if now < deadline {
                    std::thread::sleep(deadline - now);
                } else {
                    missed += 1;
                }
            }
            if ct_prop_fail > 0 {
                return Err(format!("L2_dynamic_{tier} click-through property failures={ct_prop_fail} ({backend_name})"));
            }
            let elapsed_s = bench_start.elapsed().as_secs_f64().max(1e-6);
            let tel = win.telemetry();
            all_workloads.push(WorkloadResult {
                workload: format!("L2_dynamic_{tier}"),
                backend: backend_name.to_string(),
                tier_logical_px: tier,
                scale_factor: scale,
                monitor_id: disp.key.monitor_id,
                color_space_id: disp.key.color_space_id,
                attempted_frames: frames_per_workload,
                attempted_fps: (frames_per_workload as f64) / elapsed_s,
                submitted_fps: (tel.submitted_frames as f64) / elapsed_s,
                missed_deadlines: missed,
                raster: compute_stats(&mut raster_us),
                pixel_export: compute_stats(&mut export_us),
                present_api: compute_stats(&mut api_us),
                runloop: compute_stats(&mut rl_us),
                total_frame: compute_stats(&mut total_us),
                submitted: tel.submitted_frames,
                move_only: tel.move_only_frames,
                skipped_busy: tel.skipped_busy_frames,
                partial_frames: 0,
                fully_skipped_frames: tel.skipped_busy_frames,
                idle_reclamations: 0,
                rejected_stale_epoch: tel.rejected_stale_epoch_frames,
                pool_rebuilds: tel.pool_rebuilds,
                active_pool_mib: tel.active_pool_bytes as f64 / (1024.0 * 1024.0),
                actual_peak_mib: tel.actual_peak_bytes as f64 / (1024.0 * 1024.0),
                theoretical_budget_mib: tel.theoretical_budget_bytes as f64 / (1024.0 * 1024.0),
                immutable_owner_violations: 0,
                click_through_property_failures: ct_prop_fail,
            });
            win.close_and_release();
            pump_runloop_once();
        }

        // --- L3: Real multi-display migration (when >=2 displays) + dynamic scale (1x<->2x) +
        //         forced 576->576 dual-pool rebuild + DisplayEpoch stale rejection (P1-4 / P1-5!) ---
        {
            let tiers = [192u32, 256, 384, 576, 576, 320, 480, 576];
            let alt_scale = if (scale - 1.0).abs() < 0.1 { 2.0 } else { 1.0 };
            let mut coord = WindowCoordinator::new(cx0, cy0);
            let _ = coord.sync_display(disp.key, cx0, cy0);
            let mut win = MacOverlayWindow::new(
                mtm,
                SurfaceLayerRole::PetBody,
                backend,
                LogicalRect::centered(cx0, cy0, 192.0, 192.0),
                scale,
                primary_h,
            )?;
            let mut buf = CpuFrameBuffer::new(192, 192, scale);

            let mut raster_us = Vec::with_capacity(frames_per_workload);
            let mut export_us = Vec::with_capacity(frames_per_workload);
            let mut api_us = Vec::with_capacity(frames_per_workload);
            let mut rl_us = Vec::with_capacity(frames_per_workload);
            let mut total_us = Vec::with_capacity(frames_per_workload);
            let mut missed = 0u64;
            let mut ct_prop_fail = 0u64;
            let bench_start = Instant::now();

            for i in 0..frames_per_workload {
                let deadline = bench_start + Duration::from_nanos((i as u64 + 1) * period_ns);
                autoreleasepool(|_| -> Result<(), String> {
                    let t0 = Instant::now();
                    let step = i / 15;
                    let slot = step % 8;
                    let tier = tiers[slot];

                    // P1-4: Reserve slot 3 & slot 4 on primary display[0] at native scale for a guaranteed
                    // same-display, same-scale 576->576 forced dual-pool rebuild, while all other slots cycle
                    // cleanly across attached physical displays (or dynamic 1x<->2x scale on single display)
                    // AND always sync `active_display` first so multi-display returns NEVER miss an epoch!
                    let force_same_576_pair = slot == 3 || slot == 4;
                    let target_disp = if force_same_576_pair || displays.len() == 1 {
                        displays[0]
                    } else {
                        displays[slot % displays.len()]
                    };
                    let target_cx = target_disp.logical_bounds.x + target_disp.logical_bounds.width * 0.5;
                    let target_cy = target_disp.logical_bounds.y + target_disp.logical_bounds.height * 0.5;
                    let step_scale = if displays.len() >= 2 || force_same_576_pair {
                        target_disp.key.scale_factor()
                    } else if slot % 4 == 1 {
                        alt_scale
                    } else {
                        scale
                    };

                    if i > 0 && (i % 15 == 0) {
                        let old_ep = coord.display_epoch();
                        let mut target_key = target_disp.key;
                        target_key.scale_milli = (step_scale * 1000.0).round() as u32;
                        let synced = coord.sync_display(target_key, target_cx, target_cy);
                        if slot == 4 {
                            // Guaranteed same-display, same-scale 576->576 dual-pool rebuild!
                            let new_ep = match synced {
                                Some((ep, _)) => ep,
                                None => coord.invalidate_epoch(target_cx, target_cy).0,
                            };
                            win.set_display_epoch(new_ep);
                            let pw = ((576.0 * step_scale).round()) as u32;
                            win.force_pool_rebuild(pw, pw)?;
                            let (stale_res, _) = win.present(
                                old_ep,
                                LogicalRect::centered(target_cx, target_cy, 576.0, 576.0),
                                step_scale,
                                SubmissionPlan::Full,
                                Some(&buf),
                            )?;
                            assert_eq!(stale_res, PresentOutcome::RejectedStaleEpoch);
                        } else if let Some((new_ep, _freed)) = synced {
                            win.set_display_epoch(new_ep);
                            let (stale_res, _) = win.present(
                                old_ep,
                                LogicalRect::centered(target_cx, target_cy, tier as f64, tier as f64),
                                step_scale,
                                SubmissionPlan::Full,
                                Some(&buf),
                            )?;
                            assert_eq!(stale_res, PresentOutcome::RejectedStaleEpoch);
                        }
                    }

                    buf.resize_if_needed(tier, tier, step_scale);
                    let tr = Instant::now();
                    render_m1_dynamic_pet(&mut buf, i as u64, pet_scale_for_tier(tier), 0.0, 0.0);
                    raster_us.push(tr.elapsed().as_secs_f64() * 1e6);

                    let ep = coord.display_epoch();
                    let rect = LogicalRect::centered(target_cx, target_cy, tier as f64, tier as f64);
                    let (outcome, timing) = win.present(ep, rect, step_scale, SubmissionPlan::Full, Some(&buf))?;
                    if outcome == PresentOutcome::Submitted {
                        export_us.push(timing.pixel_export_us);
                        api_us.push(timing.present_api_us);
                    }
                    rl_us.push(pump_runloop_once());
                    total_us.push(t0.elapsed().as_secs_f64() * 1e6);
                    if !win.verify_click_through_properties() {
                        ct_prop_fail += 1;
                    }
                    Ok(())
                })?;
                let now = Instant::now();
                if now < deadline {
                    std::thread::sleep(deadline - now);
                } else {
                    missed += 1;
                }
            }
            if ct_prop_fail > 0 {
                return Err(format!("L3_scale_and_576_dualpool click-through property failures={ct_prop_fail} ({backend_name})"));
            }
            let elapsed_s = bench_start.elapsed().as_secs_f64().max(1e-6);
            let tel = win.telemetry();
            all_workloads.push(WorkloadResult {
                workload: "L3_scale_and_576_dualpool".to_string(),
                backend: backend_name.to_string(),
                tier_logical_px: 576,
                scale_factor: scale,
                monitor_id: disp.key.monitor_id,
                color_space_id: disp.key.color_space_id,
                attempted_frames: frames_per_workload,
                attempted_fps: (frames_per_workload as f64) / elapsed_s,
                submitted_fps: (tel.submitted_frames as f64) / elapsed_s,
                missed_deadlines: missed,
                raster: compute_stats(&mut raster_us),
                pixel_export: compute_stats(&mut export_us),
                present_api: compute_stats(&mut api_us),
                runloop: compute_stats(&mut rl_us),
                total_frame: compute_stats(&mut total_us),
                submitted: tel.submitted_frames,
                move_only: tel.move_only_frames,
                skipped_busy: tel.skipped_busy_frames,
                partial_frames: 0,
                fully_skipped_frames: tel.skipped_busy_frames,
                idle_reclamations: 0,
                rejected_stale_epoch: tel.rejected_stale_epoch_frames,
                pool_rebuilds: tel.pool_rebuilds,
                active_pool_mib: tel.active_pool_bytes as f64 / (1024.0 * 1024.0),
                actual_peak_mib: tel.actual_peak_bytes as f64 / (1024.0 * 1024.0),
                theoretical_budget_mib: tel.theoretical_budget_bytes as f64 / (1024.0 * 1024.0),
                immutable_owner_violations: 0,
                click_through_property_failures: ct_prop_fail,
            });
            win.close_and_release();
            pump_runloop_once();
        }

        // --- L4: Coordinator-driven 3-layer multi-window stress with immutable EffectOwner,
        //         genuine effect expiry & idle reclamation (P2-9 / P2-13!) ---
        {
            let mut coord = WindowCoordinator::new(cx0, cy0);
            let _ = coord.sync_display(disp.key, cx0, cy0);
            let mut pet_win = MacOverlayWindow::new(
                mtm,
                SurfaceLayerRole::PetBody,
                backend,
                coord.pet_rect(),
                scale,
                primary_h,
            )?;

            let mut fx_wins: Vec<MacOverlayWindow> = (0..MAX_WORLD_FX_SLOTS)
                .map(|i| {
                    let role = coord.world_fx_slots()[i].role;
                    MacOverlayWindow::new(
                        mtm,
                        role,
                        backend,
                        LogicalRect::centered(cx0, cy0, 64.0, 64.0),
                        scale,
                        primary_h,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut fx_bufs: Vec<CpuFrameBuffer> = (0..MAX_WORLD_FX_SLOTS)
                .map(|_| CpuFrameBuffer::new(64, 64, scale))
                .collect();
            let mut pet_buf = CpuFrameBuffer::new(192, 192, scale);

            let mut owner_registry: HashMap<u64, EffectOwner> = HashMap::new();
            let mut owner_violations = 0u64;
            let mut idle_reclamations = 0u64;
            let mut partial_frames = 0u64;
            let mut fully_skipped_frames = 0u64;
            let mut complete_frames = 0u64;
            let mut raster_us = Vec::with_capacity(frames_per_workload);
            let mut export_us = Vec::with_capacity(frames_per_workload);
            let mut api_us = Vec::with_capacity(frames_per_workload);
            let mut rl_us = Vec::with_capacity(frames_per_workload);
            let mut total_us = Vec::with_capacity(frames_per_workload);
            let mut missed = 0u64;
            let mut ct_prop_fail = 0u64;
            let bench_start = Instant::now();

            for i in 0..frames_per_workload {
                let deadline = bench_start + Duration::from_nanos((i as u64 + 1) * period_ns);
                autoreleasepool(|_| -> Result<(), String> {
                    let t0 = Instant::now();
                    let now_sec = (i as f64) * 0.0083333;
                    let ang = (i as f64) * 0.05;
                    let px = cx0 + ang.cos() * 220.0;
                    let py = cy0 + ang.sin() * 120.0;
                    let _ = coord.update_pet_bounds(px, py, 160, 48.0, 0.0083333);

                    let dot_rect = LogicalRect::centered(px + 260.0, py - 50.0, 28.0, 28.0);
                    if let Some((eid, owner)) = coord.upsert_target_dot(dot_rect, now_sec) {
                        if let Some(&prev) = owner_registry.get(&eid) {
                            if prev != owner {
                                owner_violations += 1;
                            }
                        } else {
                            owner_registry.insert(eid, owner);
                        }
                    }

                    // P2-9: Spawn every 48 frames (0.40s) with 0.22s / 0.15s durations so prune_effects()
                    // genuinely expires & reclaims WorldFx slots and calls release_idle_buffers()!
                    if i % 48 == 0 {
                        let spawn_x = px + 240.0;
                        let spawn_y = py + 24.0;
                        if let Some((eid, owner)) = coord.spawn_effect(
                            EffectKind::ClickRipple,
                            LogicalRect::centered(spawn_x, spawn_y, 140.0, 72.0),
                            now_sec,
                            0.22,
                        ) {
                            owner_registry.insert(eid, owner);
                        }
                        if let Some((eid, owner)) = coord.spawn_effect(
                            EffectKind::WorldHitSpark,
                            LogicalRect::centered(spawn_x, spawn_y, 64.0, 64.0),
                            now_sec,
                            0.15,
                        ) {
                            owner_registry.insert(eid, owner);
                        }
                    }

                    let freed_slots = coord.prune_effects(now_sec);
                    for sidx in freed_slots {
                        fx_wins[sidx].set_visible(false);
                        fx_wins[sidx].release_idle_buffers();
                        idle_reclamations += 1;
                    }
                    // P2-14: Deferred reclamation poll for inactive hidden presenters holding busy retired pools!
                    for w in &mut fx_wins {
                        if !w.is_visible() {
                            w.poll_reclaim();
                        }
                    }

                    for eff in coord.active_effects() {
                        if let Some(&expected) = owner_registry.get(&eff.id) {
                            if expected != eff.owner {
                                owner_violations += 1;
                            }
                        }
                    }

                    let ep = coord.display_epoch();
                    let tr = Instant::now();
                    let pet_rect = coord.pet_rect();
                    pet_buf.resize_if_needed(pet_rect.width as u32, pet_rect.height as u32, scale);
                    let off_x = (px - (pet_rect.x + pet_rect.width * 0.5)) as f32;
                    let off_y = (py - (pet_rect.y + pet_rect.height * 0.5)) as f32;
                    render_m1_dynamic_pet(&mut pet_buf, i as u64, 1.0, off_x, off_y);

                    let mut active_slot_renders: Vec<(usize, LogicalRect)> = Vec::new();
                    for slot in coord.world_fx_slots() {
                        if !slot.active {
                            continue;
                        }
                        let Some(eid) = slot.owner_effect_id else { continue };
                        let Some(eff) = coord.effect_by_id(eid) else { continue };
                        let sidx = slot.slot_index;
                        let w = eff.max_bounds.width.round().max(16.0) as u32;
                        let h = eff.max_bounds.height.round().max(16.0) as u32;
                        fx_bufs[sidx].resize_if_needed(w, h, scale);
                        let prog = eff.progress(now_sec);
                        match eff.kind {
                            EffectKind::ClickRipple => render_m1_click_ripple(&mut fx_bufs[sidx], prog, 1.3),
                            EffectKind::TargetDot => render_m1_target_dot(&mut fx_bufs[sidx], 0.9),
                            EffectKind::WorldHitSpark => render_m1_hit_spark(&mut fx_bufs[sidx], prog),
                        }
                        active_slot_renders.push((sidx, eff.max_bounds));
                    }
                    raster_us.push(tr.elapsed().as_secs_f64() * 1e6);

                    // Present strictly bottom-to-top: WorldFxBackground -> PetBody -> WorldHitForeground
                    let mut frame_export = 0.0;
                    let mut frame_api = 0.0;
                    let mut any_submitted = false;
                    let mut all_submitted = true;
                    for &(sidx, srect) in &active_slot_renders {
                        if fx_wins[sidx].layer_role() == SurfaceLayerRole::WorldFxBackground {
                            let (oc, tm) = fx_wins[sidx].present(ep, srect, scale, SubmissionPlan::Full, Some(&fx_bufs[sidx]))?;
                            if oc == PresentOutcome::Submitted {
                                frame_export += tm.pixel_export_us;
                                frame_api += tm.present_api_us;
                                any_submitted = true;
                            } else {
                                all_submitted = false;
                            }
                        }
                    }
                    {
                        let (oc, tm) = pet_win.present(ep, pet_rect, scale, SubmissionPlan::Full, Some(&pet_buf))?;
                        if oc == PresentOutcome::Submitted {
                            frame_export += tm.pixel_export_us;
                            frame_api += tm.present_api_us;
                            any_submitted = true;
                        } else {
                            all_submitted = false;
                        }
                    }
                    for &(sidx, srect) in &active_slot_renders {
                        if fx_wins[sidx].layer_role() == SurfaceLayerRole::WorldHitForeground {
                            let (oc, tm) = fx_wins[sidx].present(ep, srect, scale, SubmissionPlan::Full, Some(&fx_bufs[sidx]))?;
                            if oc == PresentOutcome::Submitted {
                                frame_export += tm.pixel_export_us;
                                frame_api += tm.present_api_us;
                                any_submitted = true;
                            } else {
                                all_submitted = false;
                            }
                        }
                    }
                    // P2-13: Distinguish partial frames (`any_submitted && !all_submitted`) from completely skipped frames!
                    if any_submitted {
                        export_us.push(frame_export);
                        api_us.push(frame_api);
                    }
                    if all_submitted {
                        complete_frames += 1;
                    } else if any_submitted {
                        partial_frames += 1;
                    } else {
                        fully_skipped_frames += 1;
                    }

                    rl_us.push(pump_runloop_once());
                    total_us.push(t0.elapsed().as_secs_f64() * 1e6);

                    if !pet_win.verify_click_through_properties() {
                        ct_prop_fail += 1;
                    }
                    for w in &fx_wins {
                        if w.is_visible() && !w.verify_click_through_properties() {
                            ct_prop_fail += 1;
                        }
                    }
                    Ok(())
                })?;
                let now = Instant::now();
                if now < deadline {
                    std::thread::sleep(deadline - now);
                } else {
                    missed += 1;
                }
            }

            if ct_prop_fail > 0 || owner_violations > 0 {
                return Err(format!(
                    "L4_coordinator_multi_window gate failure ({backend_name}): ct_prop_fail={ct_prop_fail}, owner_violations={owner_violations}"
                ));
            }
            // Final deferred reclaim pass for inactive WorldFx windows after runloop flush
            pump_runloop_once();
            for w in &mut fx_wins {
                if !w.is_visible() {
                    w.poll_reclaim();
                }
            }
            let elapsed_s = bench_start.elapsed().as_secs_f64().max(1e-6);
            let mut submitted = pet_win.telemetry().submitted_frames;
            let mut skipped_busy = pet_win.telemetry().skipped_busy_frames;
            let mut pool_rebuilds = pet_win.telemetry().pool_rebuilds;
            let mut active_b = pet_win.telemetry().active_pool_bytes;
            let mut actual_peak_b = pet_win.telemetry().actual_peak_bytes;
            let mut theo_b = pet_win.telemetry().theoretical_budget_bytes;
            for w in &fx_wins {
                let t = w.telemetry();
                submitted += t.submitted_frames;
                skipped_busy += t.skipped_busy_frames;
                pool_rebuilds += t.pool_rebuilds;
                active_b += t.active_pool_bytes;
                actual_peak_b += t.actual_peak_bytes;
                theo_b += t.theoretical_budget_bytes;
            }

            all_workloads.push(WorkloadResult {
                workload: "L4_coordinator_multi_window".to_string(),
                backend: backend_name.to_string(),
                tier_logical_px: 192,
                scale_factor: scale,
                monitor_id: disp.key.monitor_id,
                color_space_id: disp.key.color_space_id,
                attempted_frames: frames_per_workload,
                attempted_fps: (frames_per_workload as f64) / elapsed_s,
                submitted_fps: (complete_frames as f64) / elapsed_s,
                missed_deadlines: missed,
                raster: compute_stats(&mut raster_us),
                pixel_export: compute_stats(&mut export_us),
                present_api: compute_stats(&mut api_us),
                runloop: compute_stats(&mut rl_us),
                total_frame: compute_stats(&mut total_us),
                submitted,
                move_only: 0,
                skipped_busy,
                partial_frames,
                fully_skipped_frames,
                idle_reclamations,
                rejected_stale_epoch: 0,
                pool_rebuilds,
                active_pool_mib: active_b as f64 / (1024.0 * 1024.0),
                actual_peak_mib: actual_peak_b as f64 / (1024.0 * 1024.0),
                theoretical_budget_mib: theo_b as f64 / (1024.0 * 1024.0),
                immutable_owner_violations: owner_violations,
                click_through_property_failures: ct_prop_fail,
            });

            for w in fx_wins {
                w.close_and_release();
            }
            pet_win.close_and_release();
            pump_runloop_once();
        }
    }

    Ok(M1BenchBundle {
        platform: "macos".to_string(),
        display_count: displays.len(),
        primary_monitor_id: disp.key.monitor_id,
        primary_color_space_id: disp.key.color_space_id,
        primary_logical_size: [disp.logical_bounds.width, disp.logical_bounds.height],
        primary_scale: scale,
        input_primary_ok: listen_access,
        input_fallback_ok: cg_fallback_ok,
        click_through_live_checks: click_reports,
        workloads: all_workloads,
    })
}

#[cfg(target_os = "macos")]
fn run_macos_sustain(
    backend: MacPresenterKind,
    tier: u32,
    warmup_secs: u64,
    measure_secs: u64,
) -> Result<(), String> {
    use objc2::rc::autoreleasepool;
    use objc2::MainThreadMarker;
    use paw_platform::macos::{init_macos_accessory_app, primary_display_info, MacOverlayWindow};

    let mtm = MainThreadMarker::new().ok_or_else(|| "Must run on macOS main thread".to_string())?;
    let _app = init_macos_accessory_app(mtm);
    let disp = primary_display_info(mtm);
    let scale = disp.key.scale_factor();
    let primary_h = disp.primary_logical_height;
    let cx0 = disp.logical_bounds.x + disp.logical_bounds.width * 0.5;
    let cy0 = disp.logical_bounds.y + disp.logical_bounds.height * 0.5;
    let pet_scale = pet_scale_for_tier(tier);

    let mut coord = WindowCoordinator::new(cx0, cy0);
    let _ = coord.sync_display(disp.key, cx0, cy0);
    let mut win = MacOverlayWindow::new(
        mtm,
        SurfaceLayerRole::PetBody,
        backend,
        LogicalRect::centered(cx0, cy0, tier as f64, tier as f64),
        scale,
        primary_h,
    )?;
    let mut buf = CpuFrameBuffer::new(tier, tier, scale);
    let period_ns: u64 = 8_333_333;

    let warmup_end = Instant::now() + Duration::from_secs(warmup_secs);
    let mut frame_idx = 0u64;
    let ep = coord.display_epoch();
    while Instant::now() < warmup_end {
        let next_t = Instant::now() + Duration::from_nanos(period_ns);
        autoreleasepool(|_| -> Result<(), String> {
            let ang = (frame_idx as f64) * 0.04;
            let px = cx0 + ang.cos() * 220.0;
            let py = cy0 + (ang * 2.0).sin() * 120.0;
            let _ = coord.update_pet_bounds(px, py, tier, 48.0 * pet_scale as f64, 0.0083333);
            let rect = coord.pet_rect();
            let off_x = (px - (rect.x + rect.width * 0.5)) as f32;
            let off_y = (py - (rect.y + rect.height * 0.5)) as f32;
            render_m1_dynamic_pet(&mut buf, frame_idx, pet_scale, off_x, off_y);
            let _ = win.present(ep, rect, scale, SubmissionPlan::Full, Some(&buf))?;
            pump_runloop_once();
            Ok(())
        })?;
        frame_idx += 1;
        let now = Instant::now();
        if now < next_t {
            std::thread::sleep(next_t - now);
        }
    }

    win.reset_telemetry_counters();
    eprintln!("MEASURE_START");
    let m_start = Instant::now();
    let mut attempted = 0u64;
    let mut missed = 0u64;
    let total_target = measure_secs * 120;
    for k in 0..total_target {
        let deadline = m_start + Duration::from_nanos((k + 1) * period_ns);
        autoreleasepool(|_| -> Result<(), String> {
            let ang = (frame_idx as f64) * 0.04;
            let px = cx0 + ang.cos() * 220.0;
            let py = cy0 + (ang * 2.0).sin() * 120.0;
            let _ = coord.update_pet_bounds(px, py, tier, 48.0 * pet_scale as f64, 0.0083333);
            let rect = coord.pet_rect();
            let off_x = (px - (rect.x + rect.width * 0.5)) as f32;
            let off_y = (py - (rect.y + rect.height * 0.5)) as f32;
            render_m1_dynamic_pet(&mut buf, frame_idx, pet_scale, off_x, off_y);
            let _ = win.present(ep, rect, scale, SubmissionPlan::Full, Some(&buf))?;
            pump_runloop_once();
            Ok(())
        })?;
        attempted += 1;
        frame_idx += 1;
        let now = Instant::now();
        if now < deadline {
            std::thread::sleep(deadline - now);
        } else {
            missed += 1;
        }
    }
    let elapsed_s = m_start.elapsed().as_secs_f64().max(1e-6);
    let tel = win.telemetry();
    eprintln!(
        "MEASURE_END backend={backend:?} tier={tier} pet_scale={pet_scale:.1} elapsed_s={elapsed_s:.2} attempted={attempted} submitted={} skipped_busy={} missed_deadlines={missed} attempted_fps={:.1} submitted_fps={:.1} active_mib={:.2} actual_peak_mib={:.2}",
        tel.submitted_frames,
        tel.skipped_busy_frames,
        (attempted as f64) / elapsed_s,
        (tel.submitted_frames as f64) / elapsed_s,
        tel.active_pool_bytes as f64 / (1024.0 * 1024.0),
        tel.actual_peak_bytes as f64 / (1024.0 * 1024.0),
    );
    win.close_and_release();
    pump_runloop_once();
    Ok(())
}

/// Complete Windows M1 acceptance harness (P1-2 / P1-3 / P2-10):
/// - Real monitor enumeration (`enumerate_windows_displays`) + live `GetCursorPos` probe (`probe_windows_cursor_ok`)
/// - Strict 25/25 `WindowFromPoint` underneath-receiver click-through verification across all 3 layers
/// - L1 MoveOnly (`hdcSrc=NULL`), L2 Full `ULW` across all 4 tiers (192/256/384/576) + Partial Dirty `ULWIndirect`,
///   L3 physical multi-monitor + tier + DPI rebuild + `RejectedStaleEpoch`, L4 Coordinator 3-layer Z-order + idle reclamation
#[cfg(target_os = "windows")]
fn run_windows_m1_bench(frames_per_workload: usize) -> Result<M1BenchBundle, String> {
    use paw_platform::windows::{
        drain_lifecycle_state, drain_raw_input_events, enable_per_monitor_v2_dpi,
        enumerate_windows_displays, probe_windows_cursor_ok, pump_windows_messages,
        verify_live_windows_click_through, WinLayeredOverlayWindow, WindowsBroadcastCoordinator,
        WindowsRawInputSink,
    };

    enable_per_monitor_v2_dpi()?;
    let _raw_sink = WindowsRawInputSink::new()?;
    let _broadcast = WindowsBroadcastCoordinator::new()?;
    let displays = enumerate_windows_displays()?;
    let (primary_disp, primary_origin) = displays[0];
    let scale = primary_disp.key.scale_factor();
    let cursor_ok = probe_windows_cursor_ok();

    let cx0 = primary_disp.logical_bounds.x + primary_disp.logical_bounds.width * 0.5;
    let cy0 = primary_disp.logical_bounds.y + primary_disp.logical_bounds.height * 0.5;
    let center_phys = primary_origin.logical_to_physical_pt(cx0, cy0);
    let period_ns: u64 = 8_333_333;

    // Strict 25/25 WindowFromPoint underneath-receiver click-through verification across all 3 layers!
    let click_report = {
        let ep = DisplayEpoch(1);
        let mut bg = WinLayeredOverlayWindow::new(
            SurfaceLayerRole::WorldFxBackground,
            LogicalRect::centered(cx0, cy0, 192.0, 192.0),
            primary_origin,
        )?;
        let mut pet = WinLayeredOverlayWindow::new(
            SurfaceLayerRole::PetBody,
            LogicalRect::centered(cx0, cy0, 192.0, 192.0),
            primary_origin,
        )?;
        let mut fg = WinLayeredOverlayWindow::new(
            SurfaceLayerRole::WorldHitForeground,
            LogicalRect::centered(cx0, cy0, 192.0, 192.0),
            primary_origin,
        )?;
        let mut b1 = CpuFrameBuffer::new(192, 192, scale);
        render_m1_click_ripple(&mut b1, 0.35, 1.3);
        let mut b2 = CpuFrameBuffer::new(192, 192, scale);
        render_m1_dynamic_pet(&mut b2, 1, 1.0, 0.0, 0.0);
        let mut b3 = CpuFrameBuffer::new(192, 192, scale);
        render_m1_hit_spark(&mut b3, 0.3);

        bg.present(ep, LogicalRect::centered(cx0, cy0, 192.0, 192.0), scale, SubmissionPlan::Full, Some(&b1))?;
        pet.present(ep, LogicalRect::centered(cx0, cy0, 192.0, 192.0), scale, SubmissionPlan::Full, Some(&b2))?;
        fg.present(ep, LogicalRect::centered(cx0, cy0, 192.0, 192.0), scale, SubmissionPlan::Full, Some(&b3))?;
        let res = verify_live_windows_click_through(&[&bg, &pet, &fg], center_phys.x, center_phys.y)?;
        if res.attempted != 25
            || res.hit_underneath_receiver != 25
            || res.other_window_above != 0
            || res.intercepted_by_overlay != 0
            || res.focus_stolen != 0
            || res.overlay_property_failures != 0
        {
            return Err(format!("Windows live click-through verification FAILED: {:?}", res));
        }
        ClickThroughReport {
            backend: "win32_ulw".to_string(),
            attempted: res.attempted,
            hit_underneath_receiver: res.hit_underneath_receiver,
            intercepted_by_overlay: res.intercepted_by_overlay,
            other_window_above: res.other_window_above,
            focus_stolen: res.focus_stolen,
            overlay_property_failures: res.overlay_property_failures,
        }
    };

    let mut workloads = Vec::new();

    // L1: Move-only (hdcSrc = NULL)
    {
        let ep = DisplayEpoch(1);
        let mut win = WinLayeredOverlayWindow::new(
            SurfaceLayerRole::PetBody,
            LogicalRect::centered(cx0, cy0, 192.0, 192.0),
            primary_origin,
        )?;
        let mut buf = CpuFrameBuffer::new(192, 192, scale);
        render_m1_dynamic_pet(&mut buf, 0, 1.0, 0.0, 0.0);
        win.present(ep, LogicalRect::centered(cx0, cy0, 192.0, 192.0), scale, SubmissionPlan::Full, Some(&buf))?;
        win.reset_telemetry_counters();

        let (mut r_us, mut e_us, mut a_us, mut rl_us, mut tot_us) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut missed = 0u64;
        let mut ct_prop_fail = 0u64;
        let start = Instant::now();
        for i in 0..frames_per_workload {
            let dl = start + Duration::from_nanos((i as u64 + 1) * period_ns);
            let t0 = Instant::now();
            let ang = (i as f64) * 0.06;
            let rect = LogicalRect::centered(cx0 + ang.cos() * 140.0, cy0 + ang.sin() * 90.0, 192.0, 192.0);
            r_us.push(0.0);
            let (_, tm) = win.present(ep, rect, scale, SubmissionPlan::MoveOnly, None)?;
            e_us.push(tm.pixel_export_us);
            a_us.push(tm.present_api_us);
            let tp = Instant::now();
            let _ = pump_windows_messages();
            let _ = drain_raw_input_events();
            let _ = drain_lifecycle_state();
            rl_us.push(tp.elapsed().as_secs_f64() * 1e6);
            tot_us.push(t0.elapsed().as_secs_f64() * 1e6);
            if !win.verify_click_through_properties() { ct_prop_fail += 1; }
            let now = Instant::now();
            if now < dl { std::thread::sleep(dl - now); } else { missed += 1; }
        }
        if ct_prop_fail > 0 {
            return Err(format!("Windows L1_move_only click-through property failures={ct_prop_fail}"));
        }
        let es = start.elapsed().as_secs_f64().max(1e-6);
        let tel = win.telemetry();
        workloads.push(WorkloadResult {
            workload: "L1_move_only".to_string(),
            backend: "win32_ulw".to_string(),
            tier_logical_px: 192,
            scale_factor: scale,
            monitor_id: primary_disp.key.monitor_id,
            color_space_id: primary_disp.key.color_space_id,
            attempted_frames: frames_per_workload,
            attempted_fps: (frames_per_workload as f64) / es,
            submitted_fps: ((tel.submitted_frames + tel.move_only_frames) as f64) / es,
            missed_deadlines: missed,
            raster: compute_stats(&mut r_us),
            pixel_export: compute_stats(&mut e_us),
            present_api: compute_stats(&mut a_us),
            runloop: compute_stats(&mut rl_us),
            total_frame: compute_stats(&mut tot_us),
            submitted: tel.submitted_frames,
            move_only: tel.move_only_frames,
            skipped_busy: tel.skipped_busy_frames,
            partial_frames: 0,
            fully_skipped_frames: 0,
            idle_reclamations: 0,
            rejected_stale_epoch: tel.rejected_stale_epoch_frames,
            pool_rebuilds: tel.pool_rebuilds,
            active_pool_mib: tel.active_pool_bytes as f64 / (1024.0 * 1024.0),
            actual_peak_mib: tel.actual_peak_bytes as f64 / (1024.0 * 1024.0),
            theoretical_budget_mib: tel.theoretical_budget_bytes as f64 / (1024.0 * 1024.0),
            immutable_owner_violations: 0,
            click_through_property_failures: ct_prop_fail,
        });
    }

    // L2: Full ULW across ALL 4 tiers (192, 256, 384, 576) + Partial Dirty ULWIndirect (192) (P1-2!)
    for &(tier, use_partial) in &[
        (192u32, false),
        (192u32, true),
        (256u32, false),
        (384u32, false),
        (576u32, false),
    ] {
        let ep = DisplayEpoch(1);
        let mut win = WinLayeredOverlayWindow::new(
            SurfaceLayerRole::PetBody,
            LogicalRect::centered(cx0, cy0, tier as f64, tier as f64),
            primary_origin,
        )?;
        let mut buf = CpuFrameBuffer::new(tier, tier, scale);
        render_m1_dynamic_pet(&mut buf, 0, pet_scale_for_tier(tier), 0.0, 0.0);
        win.present(ep, LogicalRect::centered(cx0, cy0, tier as f64, tier as f64), scale, SubmissionPlan::Full, Some(&buf))?;
        win.reset_telemetry_counters();

        let (mut r_us, mut e_us, mut a_us, mut rl_us, mut tot_us) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut missed = 0u64;
        let mut ct_prop_fail = 0u64;
        let start = Instant::now();
        for i in 0..frames_per_workload {
            let dl = start + Duration::from_nanos((i as u64 + 1) * period_ns);
            let t0 = Instant::now();
            let tr = Instant::now();
            render_m1_dynamic_pet(&mut buf, i as u64 + 1, pet_scale_for_tier(tier), 0.0, 0.0);
            r_us.push(tr.elapsed().as_secs_f64() * 1e6);
            let plan = if use_partial {
                let pw = buf.physical_width();
                let ph = buf.physical_height();
                SubmissionPlan::PartialDirty(PhysicalDirtyRect {
                    x: pw / 8,
                    y: ph / 8,
                    width: (pw * 3) / 4,
                    height: (ph * 3) / 4,
                })
            } else {
                SubmissionPlan::Full
            };
            let (_, tm) = win.present(ep, LogicalRect::centered(cx0, cy0, tier as f64, tier as f64), scale, plan, Some(&buf))?;
            e_us.push(tm.pixel_export_us);
            a_us.push(tm.present_api_us);
            let tp = Instant::now();
            let _ = pump_windows_messages();
            rl_us.push(tp.elapsed().as_secs_f64() * 1e6);
            tot_us.push(t0.elapsed().as_secs_f64() * 1e6);
            if !win.verify_click_through_properties() { ct_prop_fail += 1; }
            let now = Instant::now();
            if now < dl { std::thread::sleep(dl - now); } else { missed += 1; }
        }
        if ct_prop_fail > 0 {
            return Err(format!("Windows L2 ({tier}) click-through property failures={ct_prop_fail}"));
        }
        let es = start.elapsed().as_secs_f64().max(1e-6);
        let tel = win.telemetry();
        let name = if use_partial { format!("L2_partial_ulwindirect_{tier}") } else { format!("L2_dynamic_{tier}") };
        workloads.push(WorkloadResult {
            workload: name,
            backend: "win32_ulw".to_string(),
            tier_logical_px: tier,
            scale_factor: scale,
            monitor_id: primary_disp.key.monitor_id,
            color_space_id: primary_disp.key.color_space_id,
            attempted_frames: frames_per_workload,
            attempted_fps: (frames_per_workload as f64) / es,
            submitted_fps: (tel.submitted_frames as f64) / es,
            missed_deadlines: missed,
            raster: compute_stats(&mut r_us),
            pixel_export: compute_stats(&mut e_us),
            present_api: compute_stats(&mut a_us),
            runloop: compute_stats(&mut rl_us),
            total_frame: compute_stats(&mut tot_us),
            submitted: tel.submitted_frames,
            move_only: tel.move_only_frames,
            skipped_busy: tel.skipped_busy_frames,
            partial_frames: 0,
            fully_skipped_frames: 0,
            idle_reclamations: 0,
            rejected_stale_epoch: tel.rejected_stale_epoch_frames,
            pool_rebuilds: tel.pool_rebuilds,
            active_pool_mib: tel.active_pool_bytes as f64 / (1024.0 * 1024.0),
            actual_peak_mib: tel.actual_peak_bytes as f64 / (1024.0 * 1024.0),
            theoretical_budget_mib: tel.theoretical_budget_bytes as f64 / (1024.0 * 1024.0),
            immutable_owner_violations: 0,
            click_through_property_failures: ct_prop_fail,
        });
    }

    // L3: Physical multi-monitor migration (when >=2 monitors) + tiers (192..576) + DPI scale transitions + DisplayEpoch rejection (P1-2!)
    {
        let tiers = [192u32, 256, 384, 576, 576, 320, 480, 576];
        let alt_scale = if (scale - 1.0).abs() < 0.1 { 1.5 } else { 1.0 };
        let mut coord = WindowCoordinator::new(cx0, cy0);
        let _ = coord.sync_display(primary_disp.key, cx0, cy0);
        let mut win = WinLayeredOverlayWindow::new(
            SurfaceLayerRole::PetBody,
            LogicalRect::centered(cx0, cy0, 192.0, 192.0),
            primary_origin,
        )?;
        let mut buf = CpuFrameBuffer::new(192, 192, scale);
        let (mut r_us, mut e_us, mut a_us, mut rl_us, mut tot_us) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut missed = 0u64;
        let mut ct_prop_fail = 0u64;
        let start = Instant::now();
        for i in 0..frames_per_workload {
            let dl = start + Duration::from_nanos((i as u64 + 1) * period_ns);
            let t0 = Instant::now();
            let slot = (i / 15) % 8;
            let tier = tiers[slot];
            let force_same_576_pair = slot == 3 || slot == 4;
            let (target_disp, mut target_origin) = if force_same_576_pair || displays.len() == 1 {
                displays[0]
            } else {
                displays[slot % displays.len()]
            };
            let tcx = target_disp.logical_bounds.x + target_disp.logical_bounds.width * 0.5;
            let tcy = target_disp.logical_bounds.y + target_disp.logical_bounds.height * 0.5;
            let step_scale = if displays.len() >= 2 || force_same_576_pair {
                target_disp.key.scale_factor()
            } else if slot % 4 == 1 {
                alt_scale
            } else {
                scale
            };
            target_origin.scale = step_scale;
            if i > 0 && i % 15 == 0 {
                let old_ep = coord.display_epoch();
                let mut key = target_disp.key;
                key.scale_milli = (step_scale * 1000.0).round() as u32;
                let synced = coord.sync_display(key, tcx, tcy);
                win.set_monitor_origin(target_origin);
                if slot == 4 {
                    let new_ep = match synced {
                        Some((ep, _)) => ep,
                        None => coord.invalidate_epoch(tcx, tcy).0,
                    };
                    win.set_display_epoch(new_ep);
                    win.release_idle_buffers();
                    let (stale, _) = win.present(old_ep, LogicalRect::centered(tcx, tcy, 576.0, 576.0), step_scale, SubmissionPlan::Full, Some(&buf))?;
                    assert_eq!(stale, PresentOutcome::RejectedStaleEpoch);
                } else if let Some((new_ep, _)) = synced {
                    win.set_display_epoch(new_ep);
                    let (stale, _) = win.present(old_ep, LogicalRect::centered(tcx, tcy, tier as f64, tier as f64), step_scale, SubmissionPlan::Full, Some(&buf))?;
                    assert_eq!(stale, PresentOutcome::RejectedStaleEpoch);
                }
            }
            buf.resize_if_needed(tier, tier, step_scale);
            let tr = Instant::now();
            render_m1_dynamic_pet(&mut buf, i as u64, pet_scale_for_tier(tier), 0.0, 0.0);
            r_us.push(tr.elapsed().as_secs_f64() * 1e6);
            let (_, tm) = win.present(coord.display_epoch(), LogicalRect::centered(tcx, tcy, tier as f64, tier as f64), step_scale, SubmissionPlan::Full, Some(&buf))?;
            e_us.push(tm.pixel_export_us);
            a_us.push(tm.present_api_us);
            let tp = Instant::now();
            let _ = pump_windows_messages();
            rl_us.push(tp.elapsed().as_secs_f64() * 1e6);
            tot_us.push(t0.elapsed().as_secs_f64() * 1e6);
            if !win.verify_click_through_properties() { ct_prop_fail += 1; }
            let now = Instant::now();
            if now < dl { std::thread::sleep(dl - now); } else { missed += 1; }
        }
        if ct_prop_fail > 0 {
            return Err(format!("Windows L3 click-through property failures={ct_prop_fail}"));
        }
        let es = start.elapsed().as_secs_f64().max(1e-6);
        let tel = win.telemetry();
        workloads.push(WorkloadResult {
            workload: "L3_scale_and_576_dualpool".to_string(),
            backend: "win32_ulw".to_string(),
            tier_logical_px: 576,
            scale_factor: scale,
            monitor_id: primary_disp.key.monitor_id,
            color_space_id: primary_disp.key.color_space_id,
            attempted_frames: frames_per_workload,
            attempted_fps: (frames_per_workload as f64) / es,
            submitted_fps: (tel.submitted_frames as f64) / es,
            missed_deadlines: missed,
            raster: compute_stats(&mut r_us),
            pixel_export: compute_stats(&mut e_us),
            present_api: compute_stats(&mut a_us),
            runloop: compute_stats(&mut rl_us),
            total_frame: compute_stats(&mut tot_us),
            submitted: tel.submitted_frames,
            move_only: tel.move_only_frames,
            skipped_busy: tel.skipped_busy_frames,
            partial_frames: 0,
            fully_skipped_frames: 0,
            idle_reclamations: 0,
            rejected_stale_epoch: tel.rejected_stale_epoch_frames,
            pool_rebuilds: tel.pool_rebuilds,
            active_pool_mib: tel.active_pool_bytes as f64 / (1024.0 * 1024.0),
            actual_peak_mib: tel.actual_peak_bytes as f64 / (1024.0 * 1024.0),
            theoretical_budget_mib: tel.theoretical_budget_bytes as f64 / (1024.0 * 1024.0),
            immutable_owner_violations: 0,
            click_through_property_failures: ct_prop_fail,
        });
    }

    // L4: Coordinator 3-layer Z-order (`order_layer_stack_noactivate`) + idle reclamation
    {
        let mut coord = WindowCoordinator::new(cx0, cy0);
        let _ = coord.sync_display(primary_disp.key, cx0, cy0);
        let mut pet_win = WinLayeredOverlayWindow::new(SurfaceLayerRole::PetBody, coord.pet_rect(), primary_origin)?;
        let mut fx_wins: Vec<WinLayeredOverlayWindow> = (0..MAX_WORLD_FX_SLOTS)
            .map(|i| WinLayeredOverlayWindow::new(coord.world_fx_slots()[i].role, LogicalRect::centered(cx0, cy0, 64.0, 64.0), primary_origin))
            .collect::<Result<Vec<_>, _>>()?;
        let mut fx_bufs: Vec<CpuFrameBuffer> = (0..MAX_WORLD_FX_SLOTS).map(|_| CpuFrameBuffer::new(64, 64, scale)).collect();
        let mut pet_buf = CpuFrameBuffer::new(192, 192, scale);
        let mut owner_registry: HashMap<u64, EffectOwner> = HashMap::new();
        let mut owner_violations = 0u64;
        let mut idle_reclamations = 0u64;
        let mut ct_prop_fail = 0u64;
        let (mut r_us, mut e_us, mut a_us, mut rl_us, mut tot_us) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut missed = 0u64;
        let start = Instant::now();
        for i in 0..frames_per_workload {
            let dl = start + Duration::from_nanos((i as u64 + 1) * period_ns);
            let t0 = Instant::now();
            let now_sec = (i as f64) * 0.0083333;
            let px = cx0 + ((i as f64) * 0.05).cos() * 180.0;
            let py = cy0 + ((i as f64) * 0.05).sin() * 100.0;
            let _ = coord.update_pet_bounds(px, py, 160, 48.0, 0.0083333);
            if let Some((eid, ow)) = coord.upsert_target_dot(LogicalRect::centered(px + 220.0, py, 28.0, 28.0), now_sec) {
                if let Some(&prev) = owner_registry.get(&eid) { if prev != ow { owner_violations += 1; } } else { owner_registry.insert(eid, ow); }
            }
            if i % 48 == 0 {
                if let Some((eid, ow)) = coord.spawn_effect(EffectKind::ClickRipple, LogicalRect::centered(px + 220.0, py + 24.0, 140.0, 72.0), now_sec, 0.22) {
                    owner_registry.insert(eid, ow);
                }
                if let Some((eid, ow)) = coord.spawn_effect(EffectKind::WorldHitSpark, LogicalRect::centered(px + 220.0, py + 24.0, 64.0, 64.0), now_sec, 0.15) {
                    owner_registry.insert(eid, ow);
                }
            }
            for sidx in coord.prune_effects(now_sec) {
                fx_wins[sidx].set_visible(false);
                fx_wins[sidx].release_idle_buffers();
                idle_reclamations += 1;
            }
            let ep = coord.display_epoch();
            let tr = Instant::now();
            let pet_rect = coord.pet_rect();
            render_m1_dynamic_pet(&mut pet_buf, i as u64, 1.0, 0.0, 0.0);
            let mut active_renders = Vec::new();
            for slot in coord.world_fx_slots() {
                if !slot.active { continue; }
                let Some(eid) = slot.owner_effect_id else { continue };
                let Some(eff) = coord.effect_by_id(eid) else { continue };
                let sidx = slot.slot_index;
                fx_bufs[sidx].resize_if_needed(eff.max_bounds.width as u32, eff.max_bounds.height as u32, scale);
                match eff.kind {
                    EffectKind::ClickRipple => render_m1_click_ripple(&mut fx_bufs[sidx], eff.progress(now_sec), 1.3),
                    EffectKind::TargetDot => render_m1_target_dot(&mut fx_bufs[sidx], 0.9),
                    EffectKind::WorldHitSpark => render_m1_hit_spark(&mut fx_bufs[sidx], eff.progress(now_sec)),
                }
                active_renders.push((sidx, eff.max_bounds));
            }
            r_us.push(tr.elapsed().as_secs_f64() * 1e6);

            let (mut fe, mut fa) = (0.0, 0.0);
            for &(sidx, sr) in &active_renders {
                if fx_wins[sidx].layer_role() == SurfaceLayerRole::WorldFxBackground {
                    let (_, tm) = fx_wins[sidx].present(ep, sr, scale, SubmissionPlan::Full, Some(&fx_bufs[sidx]))?;
                    fe += tm.pixel_export_us; fa += tm.present_api_us;
                }
            }
            let (_, tm) = pet_win.present(ep, pet_rect, scale, SubmissionPlan::Full, Some(&pet_buf))?;
            fe += tm.pixel_export_us; fa += tm.present_api_us;
            for &(sidx, sr) in &active_renders {
                if fx_wins[sidx].layer_role() == SurfaceLayerRole::WorldHitForeground {
                    let (_, tm) = fx_wins[sidx].present(ep, sr, scale, SubmissionPlan::Full, Some(&fx_bufs[sidx]))?;
                    fe += tm.pixel_export_us; fa += tm.present_api_us;
                }
            }
            WinLayeredOverlayWindow::order_layer_stack_noactivate(&[&fx_wins[0], &fx_wins[1], &pet_win, &fx_wins[2]]);
            e_us.push(fe);
            a_us.push(fa);
            let tp = Instant::now();
            let _ = pump_windows_messages();
            rl_us.push(tp.elapsed().as_secs_f64() * 1e6);
            tot_us.push(t0.elapsed().as_secs_f64() * 1e6);
            if !pet_win.verify_click_through_properties() { ct_prop_fail += 1; }
            for w in &fx_wins { if w.is_visible() && !w.verify_click_through_properties() { ct_prop_fail += 1; } }
            let now = Instant::now();
            if now < dl { std::thread::sleep(dl - now); } else { missed += 1; }
        }
        if ct_prop_fail > 0 || owner_violations > 0 {
            return Err(format!("Windows L4 gate failure: ct_prop_fail={ct_prop_fail}, owner_violations={owner_violations}"));
        }
        let es = start.elapsed().as_secs_f64().max(1e-6);
        let sub = pet_win.telemetry().submitted_frames + fx_wins.iter().map(|w| w.telemetry().submitted_frames).sum::<u64>();
        workloads.push(WorkloadResult {
            workload: "L4_coordinator_multi_window".to_string(),
            backend: "win32_ulw".to_string(),
            tier_logical_px: 192,
            scale_factor: scale,
            monitor_id: primary_disp.key.monitor_id,
            color_space_id: primary_disp.key.color_space_id,
            attempted_frames: frames_per_workload,
            attempted_fps: (frames_per_workload as f64) / es,
            submitted_fps: (frames_per_workload as f64) / es,
            missed_deadlines: missed,
            raster: compute_stats(&mut r_us),
            pixel_export: compute_stats(&mut e_us),
            present_api: compute_stats(&mut a_us),
            runloop: compute_stats(&mut rl_us),
            total_frame: compute_stats(&mut tot_us),
            submitted: sub,
            move_only: 0,
            skipped_busy: 0,
            partial_frames: 0,
            fully_skipped_frames: 0,
            idle_reclamations,
            rejected_stale_epoch: 0,
            pool_rebuilds: 0,
            active_pool_mib: (pet_win.telemetry().active_pool_bytes + fx_wins.iter().map(|w| w.telemetry().active_pool_bytes).sum::<usize>()) as f64 / (1024.0 * 1024.0),
            actual_peak_mib: (pet_win.telemetry().actual_peak_bytes + fx_wins.iter().map(|w| w.telemetry().actual_peak_bytes).sum::<usize>()) as f64 / (1024.0 * 1024.0),
            theoretical_budget_mib: (pet_win.telemetry().theoretical_budget_bytes + fx_wins.iter().map(|w| w.telemetry().theoretical_budget_bytes).sum::<usize>()) as f64 / (1024.0 * 1024.0),
            immutable_owner_violations: owner_violations,
            click_through_property_failures: ct_prop_fail,
        });
    }

    Ok(M1BenchBundle {
        platform: "windows".to_string(),
        display_count: displays.len(),
        primary_monitor_id: primary_disp.key.monitor_id,
        primary_color_space_id: primary_disp.key.color_space_id,
        primary_logical_size: [primary_disp.logical_bounds.width, primary_disp.logical_bounds.height],
        primary_scale: scale,
        input_primary_ok: true,
        input_fallback_ok: cursor_ok,
        click_through_live_checks: vec![click_report],
        workloads,
    })
}

#[derive(Debug, Default, Clone, Copy, Serialize)]
struct LayerOutcomeCounts {
    submitted: u64,
    moved_only: u64,
    skipped_unchanged: u64,
    skipped_busy: u64,
    rejected_stale_epoch: u64,
}

impl LayerOutcomeCounts {
    fn record(&mut self, oc: PresentOutcome) -> bool {
        match oc {
            PresentOutcome::Submitted => {
                self.submitted += 1;
                true
            }
            PresentOutcome::MovedOnly => {
                self.moved_only += 1;
                true
            }
            PresentOutcome::SkippedUnchanged => {
                self.skipped_unchanged += 1;
                true
            }
            PresentOutcome::SkippedAllSlotsBusy => {
                self.skipped_busy += 1;
                false
            }
            PresentOutcome::RejectedStaleEpoch => {
                self.rejected_stale_epoch += 1;
                false
            }
        }
    }
}

#[derive(Debug, Serialize)]
struct M3AllocTelemetry {
    core_step_allocs_total: usize,
    core_step_bytes_total: usize,
    raster_allocs_per_frame: f64,
    raster_kib_per_frame: f64,
    submit_allocs_per_frame: f64,
    submit_kib_per_frame: f64,
    max_frame_total_allocs: usize,
    max_frame_total_kib: f64,
    frame_total_alloc_limit: usize,
    frame_total_kib_limit: f64,
    max_single_raster_alloc_bytes: usize,
    tier_resizes: u64,
    tier_resize_allocs_total: usize,
    tier_resize_kib_total: f64,
    alloc_budget_enforced: bool,
}

#[derive(Debug, Serialize)]
struct M3VfxCoverage {
    speech_bubble_frames: u64,
    click_ripple_frames: u64,
    local_click_ripple_frames: u64,
    target_dot_frames: u64,
    local_world_hit_frames: u64,
    remote_world_hit_frames: u64,
}

#[derive(Debug, Serialize)]
struct M3EngineBenchCase {
    workload_tag: String,
    species_id: String,
    backend: String,
    tier_logical_px: u32,
    pet_scale: f64,
    scale_factor: f64,
    frames: usize,
    all_layers_complete_frames: u64,
    pet_layer: LayerOutcomeCounts,
    ripple_layer: LayerOutcomeCounts,
    target_layer: LayerOutcomeCounts,
    remote_hit_layer: LayerOutcomeCounts,
    attempted_fps: f64,
    pet_submitted_fps: f64,
    all_layers_complete_fps: f64,
    pacing_overruns: u64,
    cpu_ms_per_sec: Option<f64>,
    phys_footprint_mib: Option<f64>,
    controller_step: LatencyStatsUs,
    pet_sdf_and_raster: LatencyStatsUs,
    world_fx_raster: LatencyStatsUs,
    sdf_and_raster: LatencyStatsUs,
    pixel_export_pet_submitted: LatencyStatsUs,
    pixel_export_all_layers_complete: LatencyStatsUs,
    pet_present_api_submitted: LatencyStatsUs,
    all_layers_present_api_complete: LatencyStatsUs,
    runloop: LatencyStatsUs,
    total_frame_all: LatencyStatsUs,
    total_frame_pet_submitted: LatencyStatsUs,
    total_frame_all_layers_complete: LatencyStatsUs,
    active_pool_mib: f64,
    simultaneous_peak_pool_mib: f64,
    sum_window_peaks_mib: f64,
    vfx_coverage: M3VfxCoverage,
    alloc_telemetry: M3AllocTelemetry,
}

fn logical_bounds_to_dirty_rect(
    bounds: LogicalRect,
    scale: f64,
    max_w: u32,
    max_h: u32,
) -> Option<PhysicalDirtyRect> {
    let x0 = ((bounds.x * scale).floor() - 2.0).max(0.0) as u32;
    let y0 = ((bounds.y * scale).floor() - 2.0).max(0.0) as u32;
    let x1 = (((bounds.x + bounds.width) * scale).ceil() + 2.0).clamp(0.0, max_w as f64) as u32;
    let y1 = (((bounds.y + bounds.height) * scale).ceil() + 2.0).clamp(0.0, max_h as f64) as u32;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(PhysicalDirtyRect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

#[cfg(target_os = "macos")]
pub(crate) fn process_cpu_time_sec() -> Result<f64, String> {
    #[repr(C)]
    struct Timeval {
        tv_sec: i64,
        tv_usec: i32,
        _pad: i32,
    }
    #[repr(C)]
    struct Rusage {
        ru_utime: Timeval,
        ru_stime: Timeval,
        _rest: [i64; 14],
    }
    extern "C" {
        fn getrusage(who: i32, usage: *mut Rusage) -> i32;
    }
    let mut ru = Rusage {
        ru_utime: Timeval { tv_sec: 0, tv_usec: 0, _pad: 0 },
        ru_stime: Timeval { tv_sec: 0, tv_usec: 0, _pad: 0 },
        _rest: [0; 14],
    };
    let rc = unsafe { getrusage(0 /* RUSAGE_SELF */, &mut ru) };
    if rc != 0 {
        return Err(format!("getrusage(RUSAGE_SELF) failed with rc={rc}"));
    }
    let u = (ru.ru_utime.tv_sec as f64) + (ru.ru_utime.tv_usec as f64) * 1e-6;
    let s = (ru.ru_stime.tv_sec as f64) + (ru.ru_stime.tv_usec as f64) * 1e-6;
    Ok(u + s)
}

/// Reads real macOS process physical memory footprint (`phys_footprint`, matching Activity Monitor
/// and `footprint` / M0 baseline report!) via Mach `task_info(TASK_VM_INFO)`.
#[cfg(target_os = "macos")]
pub(crate) fn process_phys_footprint_mib() -> Result<f64, String> {
    #[repr(C)]
    struct TaskVmInfoRev1 {
        virtual_size: u64,
        region_count: i32,
        page_size: i32,
        resident_size: u64,
        resident_size_peak: u64,
        device: u64,
        device_peak: u64,
        internal: u64,
        internal_peak: u64,
        external: u64,
        external_peak: u64,
        reusable: u64,
        reusable_peak: u64,
        purgeable_volatile_pmap: u64,
        purgeable_volatile_resident: u64,
        purgeable_volatile_virtual: u64,
        compressed: u64,
        compressed_peak: u64,
        compressed_lifetime: u64,
        phys_footprint: u64,
    }
    extern "C" {
        fn mach_task_self() -> u32;
        fn task_info(
            target_task: u32,
            flavor: u32,
            task_info_out: *mut u32,
            task_info_out_cnt: *mut u32,
        ) -> i32;
    }
    const TASK_VM_INFO: u32 = 22;
    let mut raw = [0u64; 64]; // 512 bytes >= full TASK_VM_INFO_COUNT
    let mut count: u32 = (std::mem::size_of_val(&raw) / std::mem::size_of::<u32>()) as u32;
    let kr = unsafe {
        task_info(
            mach_task_self(),
            TASK_VM_INFO,
            raw.as_mut_ptr() as *mut u32,
            &mut count,
        )
    };
    if kr != 0 {
        return Err(format!("task_info(TASK_VM_INFO) failed with kern_return={kr}"));
    }
    let rev1_count = (std::mem::size_of::<TaskVmInfoRev1>() / std::mem::size_of::<u32>()) as u32;
    if count < rev1_count {
        return Err(format!(
            "task_info(TASK_VM_INFO) returned too few words: {count} < {rev1_count}"
        ));
    }
    let info = unsafe { &*(raw.as_ptr() as *const TaskVmInfoRev1) };
    Ok((info.phys_footprint as f64) / (1024.0 * 1024.0))
}

#[cfg(target_os = "macos")]
fn run_macos_m3_bench(frames: usize) -> Result<Vec<M3EngineBenchCase>, String> {
    use objc2::rc::autoreleasepool;
    use objc2::MainThreadMarker;
    use paw_platform::macos::{all_displays_info, init_macos_accessory_app, MacOverlayWindow};

    let mtm = MainThreadMarker::new().ok_or_else(|| "Must run on macOS main thread".to_string())?;
    let _app = init_macos_accessory_app(mtm);
    let displays = all_displays_info(mtm);
    let disp = displays[0];
    let scale = disp.key.scale_factor();
    let primary_h = disp.primary_logical_height;
    let cx0 = disp.logical_bounds.x + disp.logical_bounds.width * 0.5;
    let cy0 = disp.logical_bounds.y + disp.logical_bounds.height * 0.5;
    let period_ns: u64 = 8_333_333; // 120Hz

    // 4 canonical workloads + worst-case active VFX stress workload (all 192px cases before 576px giant)!
    let cases: [(&str, MacPresenterKind, u32, f64, bool); 4] = [
        ("black_cat_default", MacPresenterKind::IoSurface, 192, 1.0, false),
        ("black_cat_cgimage", MacPresenterKind::CgImage, 192, 1.0, false),
        ("black_cat_vfx_stress", MacPresenterKind::IoSurface, 192, 1.0, true),
        ("black_cat_giant", MacPresenterKind::IoSurface, 576, 2.5, false),
    ];

    let mut results = Vec::new();
    for (tag, backend, base_tier, pet_scale, stress_vfx) in cases {
        let mut ctrl = PetController::new(cx0, cy0, 0x5041_5732);
        ctrl.update_settings(PetSettings {
            size: pet_scale,
            sound_enabled: false,
            ..PetSettings::default()
        });
        let mut renderer = StickerRenderer::new();
        let mut coord = WindowCoordinator::new(cx0, cy0);
        let _ = coord.sync_display(disp.key, cx0, cy0);
        let epoch = coord.display_epoch();

        // Shared production layout engine enforcing RFC F3 aggregate 3-window WorldFx cap
        // (2 WorldFxBackground windows + 1 WorldHitForeground window = 3 total WorldFx windows!)
        let max_render_scale = pet_scale * RENDER_SCALE;
        let mut layout = OverlayLayoutEngine::new_with_render_scale(cx0, cy0, base_tier, max_render_scale);
        let (ripple_w, ripple_h) = layout.ripple_surface_size();
        let (remote_hit_w, remote_hit_h) = layout.remote_hit_surface_size();

        let mut pet_buf = CpuFrameBuffer::new(base_tier, base_tier, scale);
        renderer.preallocate_masks(pet_buf.physical_width(), pet_buf.physical_height());
        let mut pet_win = MacOverlayWindow::new(
            mtm,
            SurfaceLayerRole::PetBody,
            backend,
            layout.current_pet_rect(),
            scale,
            primary_h,
        )?;

        // Strictly 2 WorldFxBackground windows (Slots 0 & 1) sharing TargetDot & ClickRipple payloads!
        let mut target_buf = CpuFrameBuffer::new(28, 28, scale);
        let mut ripple_bufs = [
            CpuFrameBuffer::new(ripple_w, ripple_h, scale),
            CpuFrameBuffer::new(ripple_w, ripple_h, scale),
        ];
        let mut bg_wins = [
            MacOverlayWindow::new(
                mtm,
                SurfaceLayerRole::WorldFxBackground,
                backend,
                LogicalRect::centered(cx0, cy0, 28.0, 28.0),
                scale,
                primary_h,
            )?,
            MacOverlayWindow::new(
                mtm,
                SurfaceLayerRole::WorldFxBackground,
                backend,
                LogicalRect::centered(cx0, cy0, ripple_w as f64, ripple_h as f64),
                scale,
                primary_h,
            )?,
        ];
        let mut bg_visible = [false; MAX_BG_FX_SLOTS];
        let mut bg_target_alpha_bits: [Option<u64>; MAX_BG_FX_SLOTS] = [None; MAX_BG_FX_SLOTS];
        for w in &mut bg_wins {
            w.set_visible(false);
            w.release_idle_buffers();
        }

        // Strictly 1 WorldHitForeground window (Slot 2) -> total WorldFx windows = 2 + 1 = 3 (RFC F3!)
        let mut remote_hit_buf = CpuFrameBuffer::new(remote_hit_w, remote_hit_h, scale);
        let mut remote_hit_win = MacOverlayWindow::new(
            mtm,
            SurfaceLayerRole::WorldHitForeground,
            backend,
            LogicalRect::centered(cx0, cy0, remote_hit_w as f64, remote_hit_h as f64),
            scale,
            primary_h,
        )?;
        remote_hit_win.set_visible(false);
        remote_hit_win.release_idle_buffers();
        let mut remote_hit_visible = false;

        let mut prev_pet_dirty: Option<PhysicalDirtyRect> = None;

        // 30-frame warmup (pre-warms pools, masks, and PetWindow IOSurfaces)
        let mut now_ms = 1000.0;
        for w in 0..30usize {
            let ang = (w as f64) * 0.08;
            ctrl.set_cursor_target(cx0 + ang.cos() * 140.0, cy0 + ang.sin() * 90.0, now_ms);
            now_ms += 8.3333;
            let pose = ctrl.step(1.0 / 120.0, now_ms, None);
            let render_scale = ctrl.get_effective_scale() * RENDER_SCALE;
            let ground_world_y = ctrl.y;
            let plan = layout.plan_frame(
                &pose,
                ctrl.facing_angle,
                &BLACK_CAT,
                ctrl.x,
                ground_world_y,
                render_scale,
                max_render_scale,
                scale,
                1.0 / 120.0,
                true,
                false,
                &ctrl.click_ripples,
                ctrl.get_target_ripple(),
            );
            if pet_buf.resize_if_needed(plan.pet_tier, plan.pet_tier, scale) {
                prev_pet_dirty = None;
                renderer.preallocate_masks(pet_buf.physical_width(), pet_buf.physical_height());
            }
            if let Some(d) = prev_pet_dirty {
                pet_buf.clear_transparent_rect(d);
            } else {
                pet_buf.clear_transparent();
            }
            let mut opts = RenderPetOptions::new(
                &pose,
                ctrl.facing_angle,
                &BLACK_CAT,
                ctrl.x - plan.pet_rect.x,
                ground_world_y - plan.pet_rect.y,
                render_scale,
            );
            opts.surface_origin = (plan.pet_rect.x, plan.pet_rect.y);
            let rres = renderer.render(&mut pet_buf, &opts);
            let mut dirty_union = rres.tight_bounds;
            for rip in plan.local_ripples.slice() {
                let rb = click_ripple_max_bounds(rip, render_scale);
                dirty_union = dirty_union.union(LogicalRect {
                    x: rb.x - plan.pet_rect.x,
                    y: rb.y - plan.pet_rect.y,
                    width: rb.width,
                    height: rb.height,
                });
            }
            prev_pet_dirty = logical_bounds_to_dirty_rect(
                dirty_union,
                scale,
                pet_buf.physical_width(),
                pet_buf.physical_height(),
            );
            let _ = pet_win.present(epoch, plan.pet_rect, scale, SubmissionPlan::Full, Some(&pet_buf))?;
            pump_runloop_once();
        }
        pet_win.reset_telemetry_counters();
        for w in &mut bg_wins {
            w.reset_telemetry_counters();
        }
        remote_hit_win.reset_telemetry_counters();

        let mut step_us = Vec::with_capacity(frames);
        let mut pet_raster_us = Vec::with_capacity(frames);
        let mut fx_raster_us = Vec::with_capacity(frames);
        let mut raster_us = Vec::with_capacity(frames);
        let mut pet_export_us = Vec::with_capacity(frames);
        let mut complete_export_us = Vec::with_capacity(frames);
        let mut pet_api_us = Vec::with_capacity(frames);
        let mut complete_api_us = Vec::with_capacity(frames);
        let mut rl_us = Vec::with_capacity(frames);
        let mut total_all_us = Vec::with_capacity(frames);
        let mut total_pet_sub_us = Vec::with_capacity(frames);
        let mut total_complete_us = Vec::with_capacity(frames);

        let mut all_layers_complete_frames = 0u64;
        let mut pet_layer = LayerOutcomeCounts::default();
        let mut ripple_layer = LayerOutcomeCounts::default();
        let mut target_layer = LayerOutcomeCounts::default();
        let mut remote_hit_layer = LayerOutcomeCounts::default();
        let mut pacing_overruns = 0u64;

        let mut speech_bubble_frames = 0u64;
        let mut click_ripple_frames = 0u64;
        let mut local_click_ripple_frames = 0u64;
        let mut target_dot_frames = 0u64;
        let mut local_world_hit_frames = 0u64;
        let mut remote_world_hit_frames = 0u64;

        let mut core_allocs_total = 0usize;
        let mut core_bytes_total = 0usize;
        let mut raster_allocs_total = 0usize;
        let mut raster_bytes_total = 0usize;
        let mut raster_max_single = 0usize;
        let mut submit_allocs_total = 0usize;
        let mut submit_bytes_total = 0usize;
        let mut max_frame_total_allocs = 0usize;
        let mut max_frame_total_bytes = 0usize;
        let mut tier_resizes = 0u64;
        let mut tier_resize_allocs_total = 0usize;
        let mut tier_resize_bytes_total = 0usize;
        let mut simultaneous_peak_pool_bytes = 0usize;

        let frame_total_alloc_limit: usize = 500;
        let frame_total_kib_limit: f64 = 500.0;

        let cpu_start = process_cpu_time_sec()?;
        let bench_start = Instant::now();
        for i in 0..frames {
            let deadline = bench_start + Duration::from_nanos((i as u64 + 1) * period_ns);
            autoreleasepool(|_| -> Result<(), String> {
                let t0 = Instant::now();
                let ang = (i as f64) * 0.055;
                let tx = cx0 + ang.cos() * 210.0;
                let ty = cy0 + (ang * 1.4).sin() * 110.0;
                ctrl.set_cursor_target(tx, ty, now_ms);
                if stress_vfx {
                    if i == 20 {
                        ctrl.on_mouse_down(0, tx, ty, now_ms);
                    }
                    if i == 90 {
                        ctrl.on_mouse_down(0, ctrl.x + 2.0, ctrl.y + 2.0, now_ms);
                    }
                    if i == 140 {
                        ctrl.on_scroll(120.0, now_ms);
                    }
                    if i == 175 {
                        ctrl.trigger_meow(true);
                    }
                } else {
                    if i % 90 == 45 {
                        ctrl.trigger_meow(true);
                    }
                    if i % 120 == 20 {
                        ctrl.on_mouse_down(0, tx, ty, now_ms);
                    }
                }
                now_ms += 8.3333;

                let ts = Instant::now();
                let (pose, ca, cb, _) = measure_allocs_scope(|| ctrl.step(1.0 / 120.0, now_ms, None));
                step_us.push(ts.elapsed().as_secs_f64() * 1e6);
                core_allocs_total += ca;
                core_bytes_total += cb;

                let render_scale = ctrl.get_effective_scale() * RENDER_SCALE;
                let ground_world_y = ctrl.y;

                let (plan, la, lb, _) = measure_allocs_scope(|| {
                    layout.plan_frame(
                        &pose,
                        ctrl.facing_angle,
                        &BLACK_CAT,
                        ctrl.x,
                        ground_world_y,
                        render_scale,
                        max_render_scale,
                        scale,
                        1.0 / 120.0,
                        true,
                        false,
                        &ctrl.click_ripples,
                        ctrl.get_target_ripple(),
                    )
                });
                core_allocs_total += la;
                core_bytes_total += lb;

                let (resized_res, rza, rzb, _) = measure_allocs_scope(|| -> Result<bool, String> {
                    if pet_buf.resize_if_needed(plan.pet_tier, plan.pet_tier, scale) {
                        prev_pet_dirty = None;
                        renderer.preallocate_masks(pet_buf.physical_width(), pet_buf.physical_height());
                        pet_win.preallocate_backing(
                            pet_buf.physical_width(),
                            pet_buf.physical_height(),
                        )?;
                        Ok(true)
                    } else {
                        Ok(false)
                    }
                });
                if resized_res? {
                    tier_resizes += 1;
                    tier_resize_allocs_total += rza;
                    tier_resize_bytes_total += rzb;
                }

                if pose.vfx.speech_bubble.as_ref().map(|s| s.progress > 0.05).unwrap_or(false) {
                    speech_bubble_frames += 1;
                }
                if plan.render_world_hit_local {
                    local_world_hit_frames += 1;
                }
                if plan.remote_hit.is_some() {
                    remote_world_hit_frames += 1;
                }
                if plan.local_ripples.count > 0 {
                    local_click_ripple_frames += 1;
                }
                if plan.local_ripples.count > 0
                    || plan.bg_slots.iter().any(|s| matches!(s, BgSlotPlan::ClickRipples(_)))
                {
                    click_ripple_frames += 1;
                }
                if plan.bg_slots.iter().any(|s| matches!(s, BgSlotPlan::TargetDot(_))) {
                    target_dot_frames += 1;
                }

                // 1) Rasterize PetBody (including PetWindow-owned local click ripples underneath shadow & fur, RFC F3!)
                let tr_pet = Instant::now();
                let (rres, pra, prb, prmax) = measure_allocs_scope(|| {
                    if let Some(d) = prev_pet_dirty {
                        pet_buf.clear_transparent_rect(d);
                    } else {
                        pet_buf.clear_transparent();
                    }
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
                    let mut opts = RenderPetOptions::new(
                        &pose,
                        ctrl.facing_angle,
                        &BLACK_CAT,
                        ctrl.x - plan.pet_rect.x,
                        ground_world_y - plan.pet_rect.y,
                        render_scale,
                    );
                    opts.surface_origin = (plan.pet_rect.x, plan.pet_rect.y);
                    opts.render_world_hit_ticks = plan.render_world_hit_local;
                    renderer.render(&mut pet_buf, &opts)
                });
                let pet_r_us = tr_pet.elapsed().as_secs_f64() * 1e6;
                pet_raster_us.push(pet_r_us);

                // 2) Rasterize strictly <= 3 WorldFx surfaces (2 bg + 1 fg)
                let tr_fx = Instant::now();
                let (bg_target_redraw, fra, frb, frmax) = measure_allocs_scope(|| {
                    let mut need_redraw = [false; MAX_BG_FX_SLOTS];
                    for s in 0..MAX_BG_FX_SLOTS {
                        match plan.bg_slots[s] {
                            BgSlotPlan::Idle => {
                                bg_target_alpha_bits[s] = None;
                            }
                            BgSlotPlan::ClickRipples(sp) => {
                                bg_target_alpha_bits[s] = None;
                                ripple_bufs[s].clear_transparent();
                                render_click_ripples(
                                    &mut ripple_bufs[s],
                                    sp.slice(),
                                    now_ms,
                                    render_scale,
                                    sp.rect.x,
                                    sp.rect.y,
                                );
                            }
                            BgSlotPlan::TargetDot(td) => {
                                let redraw = bg_target_alpha_bits[s] != Some(td.alpha_bits);
                                need_redraw[s] = redraw;
                                if redraw {
                                    target_buf.clear_transparent();
                                    render_target_ripple(&mut target_buf, td.local_dot, 0.0, 0.0);
                                }
                            }
                        }
                    }

                    if let Some(rh) = plan.remote_hit {
                        remote_hit_buf.clear_transparent();
                        render_paw_impact_ticks_in_window(
                            &mut remote_hit_buf,
                            rh.world_pt,
                            rh.progress,
                            render_scale,
                            (rh.rect.x, rh.rect.y),
                            ctrl.facing_angle,
                        );
                    }
                    need_redraw
                });
                let fx_r_us = tr_fx.elapsed().as_secs_f64() * 1e6;
                fx_raster_us.push(fx_r_us);
                raster_us.push(pet_r_us + fx_r_us);
                raster_allocs_total += pra + fra;
                raster_bytes_total += prb + frb;
                raster_max_single = raster_max_single.max(prmax).max(frmax);

                let mut dirty_union = rres.tight_bounds;
                for rip in plan.local_ripples.slice() {
                    let rb = click_ripple_max_bounds(rip, render_scale);
                    dirty_union = dirty_union.union(LogicalRect {
                        x: rb.x - plan.pet_rect.x,
                        y: rb.y - plan.pet_rect.y,
                        width: rb.width,
                        height: rb.height,
                    });
                }
                prev_pet_dirty = logical_bounds_to_dirty_rect(
                    dirty_union,
                    scale,
                    pet_buf.physical_width(),
                    pet_buf.physical_height(),
                );

                // 3) Present strictly 1 PetWindow + <= 3 WorldFx windows (2 bg + 1 fg)
                //    Track ONLY `pet_win` deferred resize replenishment (never ordinary first-use / idle-reactivation FX allocs, P2-R6-02!)
                let deferred_allocs_before = pet_win.telemetry().deferred_resize_allocs;
                let deferred_bytes_before = pet_win.telemetry().deferred_resize_alloc_bytes;
                let (present_res, sa, sb, _) = measure_allocs_scope(
                    || -> Result<(PresentOutcome, PresentTimingUs, bool, f64, f64), String> {
                        let mut frame_all_ok = true;
                        let mut frame_export_us = 0.0;
                        let mut frame_api_us = 0.0;

                        for s in 0..MAX_BG_FX_SLOTS {
                            match plan.bg_slots[s] {
                                BgSlotPlan::Idle => {
                                    if bg_visible[s] {
                                        bg_wins[s].set_visible(false);
                                        bg_wins[s].release_idle_buffers();
                                        bg_visible[s] = false;
                                        bg_target_alpha_bits[s] = None;
                                    } else {
                                        bg_wins[s].poll_reclaim();
                                    }
                                }
                                BgSlotPlan::ClickRipples(sp) => {
                                    let (roc, rtm) = bg_wins[s].present(
                                        epoch,
                                        sp.rect,
                                        scale,
                                        SubmissionPlan::Full,
                                        Some(&ripple_bufs[s]),
                                    )?;
                                    bg_visible[s] = true;
                                    bg_target_alpha_bits[s] = None;
                                    frame_all_ok &= ripple_layer.record(roc);
                                    frame_export_us += rtm.pixel_export_us;
                                    frame_api_us += rtm.present_api_us;
                                }
                                BgSlotPlan::TargetDot(td) => {
                                    let (toc, ttm) = if bg_target_redraw[s] {
                                        let res = bg_wins[s].present(
                                            epoch,
                                            td.rect,
                                            scale,
                                            SubmissionPlan::Full,
                                            Some(&target_buf),
                                        )?;
                                        if res.0 == PresentOutcome::Submitted {
                                            bg_target_alpha_bits[s] = Some(td.alpha_bits);
                                        }
                                        res
                                    } else {
                                        bg_wins[s].present(
                                            epoch,
                                            td.rect,
                                            scale,
                                            SubmissionPlan::MoveOnly,
                                            None,
                                        )?
                                    };
                                    bg_visible[s] = true;
                                    frame_all_ok &= target_layer.record(toc);
                                    frame_export_us += ttm.pixel_export_us;
                                    frame_api_us += ttm.present_api_us;
                                }
                            }
                        }

                        let (poc, ptm) = pet_win.present(
                            epoch,
                            plan.pet_rect,
                            scale,
                            SubmissionPlan::Full,
                            Some(&pet_buf),
                        )?;
                        frame_all_ok &= pet_layer.record(poc);
                        frame_export_us += ptm.pixel_export_us;
                        frame_api_us += ptm.present_api_us;

                        if let Some(rh) = plan.remote_hit {
                            let (hoc, htm) = remote_hit_win.present(
                                epoch,
                                rh.rect,
                                scale,
                                SubmissionPlan::Full,
                                Some(&remote_hit_buf),
                            )?;
                            remote_hit_visible = true;
                            frame_all_ok &= remote_hit_layer.record(hoc);
                            frame_export_us += htm.pixel_export_us;
                            frame_api_us += htm.present_api_us;
                        } else if remote_hit_visible {
                            remote_hit_win.set_visible(false);
                            remote_hit_win.release_idle_buffers();
                            remote_hit_visible = false;
                        } else {
                            remote_hit_win.poll_reclaim();
                        }

                        Ok((poc, ptm, frame_all_ok, frame_export_us, frame_api_us))
                    },
                );
                let (poc, ptm, frame_all_ok, frame_export_us, frame_api_us) = present_res?;
                let deferred_pool_allocs = pet_win
                    .telemetry()
                    .deferred_resize_allocs
                    .saturating_sub(deferred_allocs_before) as usize;
                let deferred_pool_bytes = pet_win
                    .telemetry()
                    .deferred_resize_alloc_bytes
                    .saturating_sub(deferred_bytes_before);
                if deferred_pool_allocs > 0 || deferred_pool_bytes > 0 {
                    tier_resize_allocs_total += deferred_pool_allocs;
                    tier_resize_bytes_total += deferred_pool_bytes;
                }
                let steady_sa = sa.saturating_sub(deferred_pool_allocs);
                let steady_sb = sb.saturating_sub(deferred_pool_bytes);
                submit_allocs_total += steady_sa;
                submit_bytes_total += steady_sb;

                let cur_sim_pool = pet_win.telemetry().active_pool_bytes
                    + bg_wins.iter().map(|w| w.telemetry().active_pool_bytes).sum::<usize>()
                    + remote_hit_win.telemetry().active_pool_bytes;
                simultaneous_peak_pool_bytes = simultaneous_peak_pool_bytes.max(cur_sim_pool);

                let frame_allocs = ca + la + pra + fra + steady_sa;
                let frame_bytes = cb + lb + prb + frb + steady_sb;
                max_frame_total_allocs = max_frame_total_allocs.max(frame_allocs);
                max_frame_total_bytes = max_frame_total_bytes.max(frame_bytes);

                if poc == PresentOutcome::Submitted {
                    pet_export_us.push(ptm.pixel_export_us);
                    pet_api_us.push(ptm.present_api_us);
                }
                if frame_all_ok {
                    all_layers_complete_frames += 1;
                    complete_export_us.push(frame_export_us);
                    complete_api_us.push(frame_api_us);
                }
                rl_us.push(pump_runloop_once());
                let tot = t0.elapsed().as_secs_f64() * 1e6;
                total_all_us.push(tot);
                if poc == PresentOutcome::Submitted {
                    total_pet_sub_us.push(tot);
                }
                if frame_all_ok {
                    total_complete_us.push(tot);
                }
                Ok(())
            })?;
            let now = Instant::now();
            if now < deadline {
                std::thread::sleep(deadline - now);
            } else {
                pacing_overruns += 1;
            }
        }
        let elapsed_sec = bench_start.elapsed().as_secs_f64().max(1e-6);
        let cpu_ms_per_sec = ((process_cpu_time_sec()? - cpu_start) * 1000.0) / elapsed_sec;
        let phys_footprint_mib = process_phys_footprint_mib()?;
        let active_bytes = pet_win.telemetry().active_pool_bytes
            + bg_wins.iter().map(|w| w.telemetry().active_pool_bytes).sum::<usize>()
            + remote_hit_win.telemetry().active_pool_bytes;
        let sum_window_peak_bytes = pet_win.telemetry().actual_peak_bytes
            + bg_wins.iter().map(|w| w.telemetry().actual_peak_bytes).sum::<usize>()
            + remote_hit_win.telemetry().actual_peak_bytes;

        pet_win.set_visible(false);
        pet_win.release_idle_buffers();
        for w in &mut bg_wins {
            w.set_visible(false);
            w.release_idle_buffers();
        }
        remote_hit_win.set_visible(false);
        remote_hit_win.release_idle_buffers();
        pump_runloop_once();

        let max_frame_total_kib = (max_frame_total_bytes as f64) / 1024.0;
        if core_allocs_total > 0 {
            return Err(format!(
                "M3 F1 budget violated on {tag}: core_step_allocs_total={core_allocs_total} != 0"
            ));
        }
        if raster_max_single >= 65_536 {
            return Err(format!(
                "M3 F1 budget violated on {tag}: max_single_raster_alloc_bytes={raster_max_single} >= 65536"
            ));
        }
        if max_frame_total_allocs > frame_total_alloc_limit {
            return Err(format!(
                "M3 F1 budget violated on {tag}: max_frame_total_allocs={max_frame_total_allocs} > limit {frame_total_alloc_limit}"
            ));
        }
        if max_frame_total_kib > frame_total_kib_limit {
            return Err(format!(
                "M3 F1 budget violated on {tag}: max_frame_total_kib={max_frame_total_kib:.1} > limit {frame_total_kib_limit:.1}"
            ));
        }

        results.push(M3EngineBenchCase {
            workload_tag: tag.to_string(),
            species_id: BLACK_CAT_ID.to_owned(),
            backend: match backend {
                MacPresenterKind::CgImage => "cgimage".to_string(),
                MacPresenterKind::IoSurface => "iosurface".to_string(),
            },
            tier_logical_px: layout.current_pet_tier(),
            pet_scale,
            scale_factor: scale,
            frames,
            all_layers_complete_frames,
            pet_layer,
            ripple_layer,
            target_layer,
            remote_hit_layer,
            attempted_fps: (frames as f64) / elapsed_sec,
            pet_submitted_fps: (pet_layer.submitted as f64) / elapsed_sec,
            all_layers_complete_fps: (all_layers_complete_frames as f64) / elapsed_sec,
            pacing_overruns,
            cpu_ms_per_sec: Some(cpu_ms_per_sec),
            phys_footprint_mib: Some(phys_footprint_mib),
            controller_step: compute_stats(&mut step_us),
            pet_sdf_and_raster: compute_stats(&mut pet_raster_us),
            world_fx_raster: compute_stats(&mut fx_raster_us),
            sdf_and_raster: compute_stats(&mut raster_us),
            pixel_export_pet_submitted: compute_stats(&mut pet_export_us),
            pixel_export_all_layers_complete: compute_stats(&mut complete_export_us),
            pet_present_api_submitted: compute_stats(&mut pet_api_us),
            all_layers_present_api_complete: compute_stats(&mut complete_api_us),
            runloop: compute_stats(&mut rl_us),
            total_frame_all: compute_stats(&mut total_all_us),
            total_frame_pet_submitted: compute_stats(&mut total_pet_sub_us),
            total_frame_all_layers_complete: compute_stats(&mut total_complete_us),
            active_pool_mib: (active_bytes as f64) / (1024.0 * 1024.0),
            simultaneous_peak_pool_mib: (simultaneous_peak_pool_bytes as f64) / (1024.0 * 1024.0),
            sum_window_peaks_mib: (sum_window_peak_bytes as f64) / (1024.0 * 1024.0),
            vfx_coverage: M3VfxCoverage {
                speech_bubble_frames,
                click_ripple_frames,
                local_click_ripple_frames,
                target_dot_frames,
                local_world_hit_frames,
                remote_world_hit_frames,
            },
            alloc_telemetry: M3AllocTelemetry {
                core_step_allocs_total: core_allocs_total,
                core_step_bytes_total: core_bytes_total,
                raster_allocs_per_frame: (raster_allocs_total as f64) / (frames as f64),
                raster_kib_per_frame: ((raster_bytes_total as f64) / (frames as f64)) / 1024.0,
                submit_allocs_per_frame: (submit_allocs_total as f64) / (frames as f64),
                submit_kib_per_frame: ((submit_bytes_total as f64) / (frames as f64)) / 1024.0,
                max_frame_total_allocs,
                max_frame_total_kib,
                frame_total_alloc_limit,
                frame_total_kib_limit,
                max_single_raster_alloc_bytes: raster_max_single,
                tier_resizes,
                tier_resize_allocs_total,
                tier_resize_kib_total: (tier_resize_bytes_total as f64) / 1024.0,
                alloc_budget_enforced: true,
            },
        });
    }
    Ok(results)
}

#[cfg(target_os = "windows")]
fn run_windows_m3_bench(frames: usize) -> Result<Vec<M3EngineBenchCase>, String> {
    use paw_platform::windows::{
        enable_per_monitor_v2_dpi, enumerate_windows_displays, pump_windows_messages,
        WinLayeredOverlayWindow,
    };

    enable_per_monitor_v2_dpi()?;
    let displays = enumerate_windows_displays()?;
    let (disp, primary_origin) = displays[0];
    let scale = disp.key.scale_factor();
    let cx0 = disp.logical_bounds.x + disp.logical_bounds.width * 0.5;
    let cy0 = disp.logical_bounds.y + disp.logical_bounds.height * 0.5;
    let period_ns: u64 = 8_333_333;

    let cases: [(&str, u32, f64, bool); 3] = [
        ("black_cat_default", 192, 1.0, false),
        ("black_cat_vfx_stress", 192, 1.0, true),
        ("black_cat_giant", 576, 2.5, false),
    ];

    let mut results = Vec::new();
    for (tag, base_tier, pet_scale, stress_vfx) in cases {
        let mut ctrl = PetController::new(cx0, cy0, 0x5041_5732);
        ctrl.update_settings(PetSettings {
            size: pet_scale,
            sound_enabled: false,
            ..PetSettings::default()
        });
        let mut renderer = StickerRenderer::new();
        let epoch = DisplayEpoch(1);

        let max_render_scale = pet_scale * RENDER_SCALE;
        let mut layout = OverlayLayoutEngine::new_with_render_scale(cx0, cy0, base_tier, max_render_scale);
        let (ripple_w, ripple_h) = layout.ripple_surface_size();
        let (remote_hit_w, remote_hit_h) = layout.remote_hit_surface_size();

        let mut pet_buf = CpuFrameBuffer::new(base_tier, base_tier, scale);
        renderer.preallocate_masks(pet_buf.physical_width(), pet_buf.physical_height());
        let mut pet_win = WinLayeredOverlayWindow::new(
            SurfaceLayerRole::PetBody,
            layout.current_pet_rect(),
            primary_origin,
        )?;

        // Strictly 2 WorldFxBackground windows + 1 WorldHitForeground window = 3 total WorldFx windows (RFC F3!)
        let mut target_buf = CpuFrameBuffer::new(28, 28, scale);
        let mut ripple_bufs = [
            CpuFrameBuffer::new(ripple_w, ripple_h, scale),
            CpuFrameBuffer::new(ripple_w, ripple_h, scale),
        ];
        let mut bg_wins = [
            WinLayeredOverlayWindow::new(
                SurfaceLayerRole::WorldFxBackground,
                LogicalRect::centered(cx0, cy0, 28.0, 28.0),
                primary_origin,
            )?,
            WinLayeredOverlayWindow::new(
                SurfaceLayerRole::WorldFxBackground,
                LogicalRect::centered(cx0, cy0, ripple_w as f64, ripple_h as f64),
                primary_origin,
            )?,
        ];
        let mut bg_visible = [false; MAX_BG_FX_SLOTS];
        let mut bg_target_alpha_bits: [Option<u64>; MAX_BG_FX_SLOTS] = [None; MAX_BG_FX_SLOTS];
        for w in &mut bg_wins {
            w.set_visible(false);
            w.release_idle_buffers();
        }

        let mut remote_hit_buf = CpuFrameBuffer::new(remote_hit_w, remote_hit_h, scale);
        let mut remote_hit_win = WinLayeredOverlayWindow::new(
            SurfaceLayerRole::WorldHitForeground,
            LogicalRect::centered(cx0, cy0, remote_hit_w as f64, remote_hit_h as f64),
            primary_origin,
        )?;
        remote_hit_win.set_visible(false);
        remote_hit_win.release_idle_buffers();
        let mut remote_hit_visible = false;

        let mut prev_pet_dirty: Option<PhysicalDirtyRect> = None;
        let mut now_ms = 1000.0;

        for w in 0..30usize {
            let ang = (w as f64) * 0.08;
            ctrl.set_cursor_target(cx0 + ang.cos() * 140.0, cy0 + ang.sin() * 90.0, now_ms);
            now_ms += 8.3333;
            let pose = ctrl.step(1.0 / 120.0, now_ms, None);
            let render_scale = ctrl.get_effective_scale() * RENDER_SCALE;
            let ground_world_y = ctrl.y;
            let plan = layout.plan_frame(
                &pose,
                ctrl.facing_angle,
                &BLACK_CAT,
                ctrl.x,
                ground_world_y,
                render_scale,
                max_render_scale,
                scale,
                1.0 / 120.0,
                true,
                false,
                &ctrl.click_ripples,
                ctrl.get_target_ripple(),
            );
            if pet_buf.resize_if_needed(plan.pet_tier, plan.pet_tier, scale) {
                prev_pet_dirty = None;
                renderer.preallocate_masks(pet_buf.physical_width(), pet_buf.physical_height());
            }
            if let Some(d) = prev_pet_dirty {
                pet_buf.clear_transparent_rect(d);
            } else {
                pet_buf.clear_transparent();
            }
            let mut opts = RenderPetOptions::new(
                &pose,
                ctrl.facing_angle,
                &BLACK_CAT,
                ctrl.x - plan.pet_rect.x,
                ground_world_y - plan.pet_rect.y,
                render_scale,
            );
            opts.surface_origin = (plan.pet_rect.x, plan.pet_rect.y);
            let rres = renderer.render(&mut pet_buf, &opts);
            let mut dirty_union = rres.tight_bounds;
            for rip in plan.local_ripples.slice() {
                let rb = click_ripple_max_bounds(rip, render_scale);
                dirty_union = dirty_union.union(LogicalRect {
                    x: rb.x - plan.pet_rect.x,
                    y: rb.y - plan.pet_rect.y,
                    width: rb.width,
                    height: rb.height,
                });
            }
            prev_pet_dirty = logical_bounds_to_dirty_rect(
                dirty_union,
                scale,
                pet_buf.physical_width(),
                pet_buf.physical_height(),
            );
            let _ = pet_win.present(epoch, plan.pet_rect, scale, SubmissionPlan::Full, Some(&pet_buf))?;
            let _ = pump_windows_messages();
        }
        pet_win.reset_telemetry_counters();
        for w in &mut bg_wins {
            w.reset_telemetry_counters();
        }
        remote_hit_win.reset_telemetry_counters();

        let mut step_us = Vec::with_capacity(frames);
        let mut pet_raster_us = Vec::with_capacity(frames);
        let mut fx_raster_us = Vec::with_capacity(frames);
        let mut raster_us = Vec::with_capacity(frames);
        let mut pet_export_us = Vec::with_capacity(frames);
        let mut complete_export_us = Vec::with_capacity(frames);
        let mut pet_api_us = Vec::with_capacity(frames);
        let mut complete_api_us = Vec::with_capacity(frames);
        let mut rl_us = Vec::with_capacity(frames);
        let mut total_all_us = Vec::with_capacity(frames);
        let mut total_pet_sub_us = Vec::with_capacity(frames);
        let mut total_complete_us = Vec::with_capacity(frames);

        let mut all_layers_complete_frames = 0u64;
        let mut pet_layer = LayerOutcomeCounts::default();
        let mut ripple_layer = LayerOutcomeCounts::default();
        let mut target_layer = LayerOutcomeCounts::default();
        let mut remote_hit_layer = LayerOutcomeCounts::default();
        let mut pacing_overruns = 0u64;

        let mut speech_bubble_frames = 0u64;
        let mut click_ripple_frames = 0u64;
        let mut local_click_ripple_frames = 0u64;
        let mut target_dot_frames = 0u64;
        let mut local_world_hit_frames = 0u64;
        let mut remote_world_hit_frames = 0u64;

        let mut core_allocs_total = 0usize;
        let mut core_bytes_total = 0usize;
        let mut raster_allocs_total = 0usize;
        let mut raster_bytes_total = 0usize;
        let mut raster_max_single = 0usize;
        let mut submit_allocs_total = 0usize;
        let mut submit_bytes_total = 0usize;
        let mut max_frame_total_allocs = 0usize;
        let mut max_frame_total_bytes = 0usize;
        let mut tier_resizes = 0u64;
        let mut tier_resize_allocs_total = 0usize;
        let mut tier_resize_bytes_total = 0usize;
        let mut simultaneous_peak_pool_bytes = 0usize;

        let frame_total_alloc_limit: usize = 500;
        let frame_total_kib_limit: f64 = 500.0;

        let bench_start = Instant::now();
        for i in 0..frames {
            let deadline = bench_start + Duration::from_nanos((i as u64 + 1) * period_ns);
            let t0 = Instant::now();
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

            let ts = Instant::now();
            let (pose, ca, cb, _) = measure_allocs_scope(|| ctrl.step(1.0 / 120.0, now_ms, None));
            step_us.push(ts.elapsed().as_secs_f64() * 1e6);
            core_allocs_total += ca;
            core_bytes_total += cb;

            let render_scale = ctrl.get_effective_scale() * RENDER_SCALE;
            let ground_world_y = ctrl.y;
            let (plan, la, lb, _) = measure_allocs_scope(|| {
                layout.plan_frame(
                    &pose,
                    ctrl.facing_angle,
                    &BLACK_CAT,
                    ctrl.x,
                    ground_world_y,
                    render_scale,
                    max_render_scale,
                    scale,
                    1.0 / 120.0,
                    true,
                    false,
                    &ctrl.click_ripples,
                    ctrl.get_target_ripple(),
                )
            });
            core_allocs_total += la;
            core_bytes_total += lb;

            let (resized, rza, rzb, _) = measure_allocs_scope(|| {
                if pet_buf.resize_if_needed(plan.pet_tier, plan.pet_tier, scale) {
                    prev_pet_dirty = None;
                    renderer.preallocate_masks(pet_buf.physical_width(), pet_buf.physical_height());
                    true
                } else {
                    false
                }
            });
            if resized {
                tier_resizes += 1;
                tier_resize_allocs_total += rza;
                tier_resize_bytes_total += rzb;
            }

            if pose.vfx.speech_bubble.as_ref().map(|s| s.progress > 0.05).unwrap_or(false) {
                speech_bubble_frames += 1;
            }
            if plan.render_world_hit_local { local_world_hit_frames += 1; }
            if plan.remote_hit.is_some() { remote_world_hit_frames += 1; }
            if plan.local_ripples.count > 0 { local_click_ripple_frames += 1; }
            if plan.local_ripples.count > 0 || plan.bg_slots.iter().any(|s| matches!(s, BgSlotPlan::ClickRipples(_))) { click_ripple_frames += 1; }
            if plan.bg_slots.iter().any(|s| matches!(s, BgSlotPlan::TargetDot(_))) { target_dot_frames += 1; }

            let tr_pet = Instant::now();
            let (rres, pra, prb, prmax) = measure_allocs_scope(|| {
                if let Some(d) = prev_pet_dirty {
                    pet_buf.clear_transparent_rect(d);
                } else {
                    pet_buf.clear_transparent();
                }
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
                let mut opts = RenderPetOptions::new(
                    &pose,
                    ctrl.facing_angle,
                    &BLACK_CAT,
                    ctrl.x - plan.pet_rect.x,
                    ground_world_y - plan.pet_rect.y,
                    render_scale,
                );
                opts.surface_origin = (plan.pet_rect.x, plan.pet_rect.y);
                opts.render_world_hit_ticks = plan.render_world_hit_local;
                renderer.render(&mut pet_buf, &opts)
            });
            let pet_r_us = tr_pet.elapsed().as_secs_f64() * 1e6;
            pet_raster_us.push(pet_r_us);

            let tr_fx = Instant::now();
            let (bg_target_redraw, fra, frb, frmax) = measure_allocs_scope(|| {
                let mut need_redraw = [false; MAX_BG_FX_SLOTS];
                for s in 0..MAX_BG_FX_SLOTS {
                    match plan.bg_slots[s] {
                        BgSlotPlan::Idle => {
                            bg_target_alpha_bits[s] = None;
                        }
                        BgSlotPlan::ClickRipples(sp) => {
                            bg_target_alpha_bits[s] = None;
                            ripple_bufs[s].clear_transparent();
                            render_click_ripples(
                                &mut ripple_bufs[s],
                                sp.slice(),
                                now_ms,
                                render_scale,
                                sp.rect.x,
                                sp.rect.y,
                            );
                        }
                        BgSlotPlan::TargetDot(td) => {
                            let redraw = bg_target_alpha_bits[s] != Some(td.alpha_bits);
                            need_redraw[s] = redraw;
                            if redraw {
                                target_buf.clear_transparent();
                                render_target_ripple(&mut target_buf, td.local_dot, 0.0, 0.0);
                            }
                        }
                    }
                }
                if let Some(rh) = plan.remote_hit {
                    remote_hit_buf.clear_transparent();
                    render_paw_impact_ticks_in_window(
                        &mut remote_hit_buf,
                        rh.world_pt,
                        rh.progress,
                        render_scale,
                        (rh.rect.x, rh.rect.y),
                        ctrl.facing_angle,
                    );
                }
                need_redraw
            });
            let fx_r_us = tr_fx.elapsed().as_secs_f64() * 1e6;
            fx_raster_us.push(fx_r_us);
            raster_us.push(pet_r_us + fx_r_us);
            raster_allocs_total += pra + fra;
            raster_bytes_total += prb + frb;
            raster_max_single = raster_max_single.max(prmax).max(frmax);
            let mut dirty_union = rres.tight_bounds;
            for rip in plan.local_ripples.slice() {
                let rb = click_ripple_max_bounds(rip, render_scale);
                dirty_union = dirty_union.union(LogicalRect {
                    x: rb.x - plan.pet_rect.x,
                    y: rb.y - plan.pet_rect.y,
                    width: rb.width,
                    height: rb.height,
                });
            }
            prev_pet_dirty = logical_bounds_to_dirty_rect(
                dirty_union,
                scale,
                pet_buf.physical_width(),
                pet_buf.physical_height(),
            );

            let (present_res, sa, sb, _) = measure_allocs_scope(
                || -> Result<(PresentOutcome, PresentTimingUs, bool, f64, f64), String> {
                    let mut frame_all_ok = true;
                    let mut frame_export_us = 0.0;
                    let mut frame_api_us = 0.0;

                    for s in 0..MAX_BG_FX_SLOTS {
                        match plan.bg_slots[s] {
                            BgSlotPlan::Idle => {
                                if bg_visible[s] {
                                    bg_wins[s].set_visible(false);
                                    bg_wins[s].release_idle_buffers();
                                    bg_visible[s] = false;
                                    bg_target_alpha_bits[s] = None;
                                }
                            }
                            BgSlotPlan::ClickRipples(sp) => {
                                let (roc, rtm) = bg_wins[s].present(
                                    epoch,
                                    sp.rect,
                                    scale,
                                    SubmissionPlan::Full,
                                    Some(&ripple_bufs[s]),
                                )?;
                                bg_visible[s] = true;
                                bg_target_alpha_bits[s] = None;
                                frame_all_ok &= ripple_layer.record(roc);
                                frame_export_us += rtm.pixel_export_us;
                                frame_api_us += rtm.present_api_us;
                            }
                            BgSlotPlan::TargetDot(td) => {
                                let (toc, ttm) = if bg_target_redraw[s] {
                                    let res = bg_wins[s].present(
                                        epoch,
                                        td.rect,
                                        scale,
                                        SubmissionPlan::Full,
                                        Some(&target_buf),
                                    )?;
                                    if res.0 == PresentOutcome::Submitted {
                                        bg_target_alpha_bits[s] = Some(td.alpha_bits);
                                    }
                                    res
                                } else {
                                    bg_wins[s].present(
                                        epoch,
                                        td.rect,
                                        scale,
                                        SubmissionPlan::MoveOnly,
                                        None,
                                    )?
                                };
                                bg_visible[s] = true;
                                frame_all_ok &= target_layer.record(toc);
                                frame_export_us += ttm.pixel_export_us;
                                frame_api_us += ttm.present_api_us;
                            }
                        }
                    }

                    let (poc, ptm) = pet_win.present(
                        epoch,
                        plan.pet_rect,
                        scale,
                        SubmissionPlan::Full,
                        Some(&pet_buf),
                    )?;
                    frame_all_ok &= pet_layer.record(poc);
                    frame_export_us += ptm.pixel_export_us;
                    frame_api_us += ptm.present_api_us;

                    if let Some(rh) = plan.remote_hit {
                        let (hoc, htm) = remote_hit_win.present(
                            epoch,
                            rh.rect,
                            scale,
                            SubmissionPlan::Full,
                            Some(&remote_hit_buf),
                        )?;
                        remote_hit_visible = true;
                        frame_all_ok &= remote_hit_layer.record(hoc);
                        frame_export_us += htm.pixel_export_us;
                        frame_api_us += htm.present_api_us;
                    } else if remote_hit_visible {
                        remote_hit_win.set_visible(false);
                        remote_hit_win.release_idle_buffers();
                        remote_hit_visible = false;
                    }

                    if bg_visible.iter().any(|&v| v) || remote_hit_visible {
                        WinLayeredOverlayWindow::order_layer_stack_noactivate(&[
                            &bg_wins[0],
                            &bg_wins[1],
                            &pet_win,
                            &remote_hit_win,
                        ]);
                    }
                    Ok((poc, ptm, frame_all_ok, frame_export_us, frame_api_us))
                },
            );
            let (poc, ptm, frame_all_ok, frame_export_us, frame_api_us) = present_res?;
            submit_allocs_total += sa;
            submit_bytes_total += sb;

            let cur_sim_pool = pet_win.telemetry().active_pool_bytes
                + bg_wins.iter().map(|w| w.telemetry().active_pool_bytes).sum::<usize>()
                + remote_hit_win.telemetry().active_pool_bytes;
            simultaneous_peak_pool_bytes = simultaneous_peak_pool_bytes.max(cur_sim_pool);

            let frame_allocs = ca + la + pra + fra + sa;
            let frame_bytes = cb + lb + prb + frb + sb;
            max_frame_total_allocs = max_frame_total_allocs.max(frame_allocs);
            max_frame_total_bytes = max_frame_total_bytes.max(frame_bytes);

            if poc == PresentOutcome::Submitted {
                pet_export_us.push(ptm.pixel_export_us);
                pet_api_us.push(ptm.present_api_us);
            }
            if frame_all_ok {
                all_layers_complete_frames += 1;
                complete_export_us.push(frame_export_us);
                complete_api_us.push(frame_api_us);
            }
            let tp = Instant::now();
            let _ = pump_windows_messages();
            rl_us.push(tp.elapsed().as_secs_f64() * 1e6);
            let tot = t0.elapsed().as_secs_f64() * 1e6;
            total_all_us.push(tot);
            if poc == PresentOutcome::Submitted {
                total_pet_sub_us.push(tot);
            }
            if frame_all_ok {
                total_complete_us.push(tot);
            }
            let now = Instant::now();
            if now < deadline {
                std::thread::sleep(deadline - now);
            } else {
                pacing_overruns += 1;
            }
        }
        let elapsed_sec = bench_start.elapsed().as_secs_f64().max(1e-6);
        let active_bytes = pet_win.telemetry().active_pool_bytes
            + bg_wins.iter().map(|w| w.telemetry().active_pool_bytes).sum::<usize>()
            + remote_hit_win.telemetry().active_pool_bytes;
        let sum_window_peak_bytes = pet_win.telemetry().actual_peak_bytes
            + bg_wins.iter().map(|w| w.telemetry().actual_peak_bytes).sum::<usize>()
            + remote_hit_win.telemetry().actual_peak_bytes;

        pet_win.set_visible(false);
        pet_win.release_idle_buffers();
        for w in &mut bg_wins {
            w.set_visible(false);
            w.release_idle_buffers();
        }
        remote_hit_win.set_visible(false);
        remote_hit_win.release_idle_buffers();
        let _ = pump_windows_messages();

        let max_frame_total_kib = (max_frame_total_bytes as f64) / 1024.0;
        if core_allocs_total > 0 {
            return Err(format!(
                "M3 F1 budget violated on {tag}: core_step_allocs_total={core_allocs_total} != 0"
            ));
        }
        if raster_max_single >= 65_536 {
            return Err(format!(
                "M3 F1 budget violated on {tag}: max_single_raster_alloc_bytes={raster_max_single} >= 65536"
            ));
        }
        if max_frame_total_allocs > frame_total_alloc_limit {
            return Err(format!(
                "M3 F1 budget violated on {tag}: max_frame_total_allocs={max_frame_total_allocs} > limit {frame_total_alloc_limit}"
            ));
        }
        if max_frame_total_kib > frame_total_kib_limit {
            return Err(format!(
                "M3 F1 budget violated on {tag}: max_frame_total_kib={max_frame_total_kib:.1} > limit {frame_total_kib_limit:.1}"
            ));
        }

        results.push(M3EngineBenchCase {
            workload_tag: tag.to_string(),
            species_id: BLACK_CAT_ID.to_owned(),
            backend: "win32_ulw".to_string(),
            tier_logical_px: layout.current_pet_tier(),
            pet_scale,
            scale_factor: scale,
            frames,
            all_layers_complete_frames,
            pet_layer,
            ripple_layer,
            target_layer,
            remote_hit_layer,
            attempted_fps: (frames as f64) / elapsed_sec,
            pet_submitted_fps: (pet_layer.submitted as f64) / elapsed_sec,
            all_layers_complete_fps: (all_layers_complete_frames as f64) / elapsed_sec,
            pacing_overruns,
            cpu_ms_per_sec: None,
            phys_footprint_mib: None,
            controller_step: compute_stats(&mut step_us),
            pet_sdf_and_raster: compute_stats(&mut pet_raster_us),
            world_fx_raster: compute_stats(&mut fx_raster_us),
            sdf_and_raster: compute_stats(&mut raster_us),
            pixel_export_pet_submitted: compute_stats(&mut pet_export_us),
            pixel_export_all_layers_complete: compute_stats(&mut complete_export_us),
            pet_present_api_submitted: compute_stats(&mut pet_api_us),
            all_layers_present_api_complete: compute_stats(&mut complete_api_us),
            runloop: compute_stats(&mut rl_us),
            total_frame_all: compute_stats(&mut total_all_us),
            total_frame_pet_submitted: compute_stats(&mut total_pet_sub_us),
            total_frame_all_layers_complete: compute_stats(&mut total_complete_us),
            active_pool_mib: (active_bytes as f64) / (1024.0 * 1024.0),
            simultaneous_peak_pool_mib: (simultaneous_peak_pool_bytes as f64) / (1024.0 * 1024.0),
            sum_window_peaks_mib: (sum_window_peak_bytes as f64) / (1024.0 * 1024.0),
            vfx_coverage: M3VfxCoverage {
                speech_bubble_frames,
                click_ripple_frames,
                local_click_ripple_frames,
                target_dot_frames,
                local_world_hit_frames,
                remote_world_hit_frames,
            },
            alloc_telemetry: M3AllocTelemetry {
                core_step_allocs_total: core_allocs_total,
                core_step_bytes_total: core_bytes_total,
                raster_allocs_per_frame: (raster_allocs_total as f64) / (frames as f64),
                raster_kib_per_frame: ((raster_bytes_total as f64) / (frames as f64)) / 1024.0,
                submit_allocs_per_frame: (submit_allocs_total as f64) / (frames as f64),
                submit_kib_per_frame: ((submit_bytes_total as f64) / (frames as f64)) / 1024.0,
                max_frame_total_allocs,
                max_frame_total_kib,
                frame_total_alloc_limit,
                frame_total_kib_limit,
                max_single_raster_alloc_bytes: raster_max_single,
                tier_resizes,
                tier_resize_allocs_total,
                tier_resize_kib_total: (tier_resize_bytes_total as f64) / 1024.0,
                alloc_budget_enforced: true,
            },
        });
    }
    Ok(results)
}
fn main() {
    let args: Vec<String> = std::env::args().collect();

    #[cfg(target_os = "macos")]
    {
        if args.len() == 2 && args[1] == "--session-observer" {
            if runtime_macos::serve_session_queries().is_err() {
                std::process::exit(1);
            }
            return;
        }

        if let Some(b_arg) = args.iter().find_map(|a| a.strip_prefix("--sustain=")) {
            let backend = match b_arg {
                "cgimage" => MacPresenterKind::CgImage,
                "iosurface" => MacPresenterKind::IoSurface,
                other => {
                    eprintln!("Invalid --sustain backend '{other}'. Expected 'cgimage' or 'iosurface'.");
                    std::process::exit(2);
                }
            };
            let tier: u32 = args
                .iter()
                .find_map(|a| a.strip_prefix("--tier="))
                .and_then(|v| v.parse().ok())
                .unwrap_or(192);
            let warmup_secs: u64 = args
                .iter()
                .find_map(|a| a.strip_prefix("--warmup-secs="))
                .and_then(|v| v.parse().ok())
                .unwrap_or(2);
            let measure_secs: u64 = args
                .iter()
                .find_map(|a| a.strip_prefix("--measure-secs="))
                .and_then(|v| v.parse().ok())
                .unwrap_or(5);
            if measure_secs == 0 {
                eprintln!("--measure-secs must be > 0");
                std::process::exit(2);
            }
            if let Err(e) = run_macos_sustain(backend, tier, warmup_secs, measure_secs) {
                eprintln!("ERROR: {e}");
                std::process::exit(1);
            }
            return;
        }

        if args.iter().any(|a| a == "--m3-bench") {
            let frames = parse_frames_arg(&args, 240);
            match run_macos_m3_bench(frames) {
                Ok(res) => {
                    println!("{}", serde_json::to_string_pretty(&res).unwrap());
                }
                Err(e) => {
                    eprintln!("M3 bench error: {e}");
                    std::process::exit(1);
                }
            }
            return;
        }

        if let Some(lock_path) = args.iter().find_map(|a| a.strip_prefix("--test-lock-child=")) {
            match instance::SingleInstanceGuard::acquire_at_path(std::path::Path::new(lock_path)) {
                Err(instance::InstanceLockError::AlreadyRunning) => std::process::exit(42),
                Ok(_g) => std::process::exit(0),
                Err(_) => std::process::exit(1),
            }
        }

        if args.iter().any(|a| a == "--u2-leak-bench") {
            let cycles: usize = args
                .iter()
                .find_map(|a| a.strip_prefix("--cycles="))
                .and_then(|v| v.parse().ok())
                .unwrap_or(20);
            if cycles == 0 || cycles > 200 {
                eprintln!("--cycles must be in 1..=200");
                std::process::exit(2);
            }
            match runtime_macos::run_macos_u2_leak_bench(cycles) {
                Ok(report) => {
                    println!("{}", serde_json::to_string_pretty(&report).unwrap());
                    if !report.passed {
                        eprintln!(
                            "U2 leak bench FAILED: steady_delta_mib={:.2} ({:.1} KiB/cycle)",
                            report.steady_delta_mib, report.steady_kib_per_cycle
                        );
                        std::process::exit(1);
                    }
                }
                Err(e) => {
                    eprintln!("U2 leak bench error: {e}");
                    std::process::exit(1);
                }
            }
            return;
        }

        if let Some(secs_str) = args.iter().find_map(|a| a.strip_prefix("--m4-smoke-secs=")) {
            let secs: f64 = secs_str.parse().unwrap_or(2.0);
            match runtime_macos::run_macos_m4_smoke(secs) {
                Ok(report) => {
                    println!("{}", serde_json::to_string_pretty(&report).unwrap());
                }
                Err(e) => {
                    eprintln!("M4 smoke error: {e}");
                    std::process::exit(1);
                }
            }
            return;
        }

        if let Some(value) = args.iter().find_map(|a| a.strip_prefix("--follow-bench-secs=")) {
            let with_audio = args.iter().any(|a| a == "--follow-bench-audio");
            let live = args.iter().any(|a| a == "--follow-bench-live-audio");
            let species = args.iter().find_map(|a| a.strip_prefix("--follow-bench-species="))
                .unwrap_or(BLACK_CAT_ID);
            use runtime_macos::FollowInput;
            let input = if args.iter().any(|a| a == "--follow-bench-mouse") {
                FollowInput::Mouse
            } else if args.iter().any(|a| a == "--follow-bench-display") {
                FollowInput::SyntheticDisplay
            } else {
                FollowInput::Synthetic
            };
            match runtime_macos::run_follow_bench(value.parse().unwrap_or(0), with_audio, live, species, input) {
                Ok(report) => println!("{}", serde_json::to_string_pretty(&report).unwrap()),
                Err(e) => {
                    eprintln!("Tracking measurement failed: {e}");
                    std::process::exit(1);
                }
            }
            return;
        }

        if let Some(suite_arg) = args.iter().find_map(|a| a.strip_prefix("--m5-bench-child=")) {
            let kind = match suite_arg {
                "cgimage" => MacPresenterKind::CgImage,
                "iosurface" => MacPresenterKind::IoSurface,
                other => {
                    eprintln!("Invalid --m5-bench-child '{other}'");
                    std::process::exit(2);
                }
            };
            match runtime_macos::run_macos_m5_bench_child(kind) {
                Ok(suite) => {
                    println!("{}", serde_json::to_string(&suite).unwrap());
                }
                Err(e) => {
                    eprintln!("M5 bench child error: {e}");
                    std::process::exit(1);
                }
            }
            return;
        }

        if args.iter().any(|a| a == "--m5-bench") {
            match runtime_macos::run_macos_m5_bench() {
                Ok(report) => {
                    println!("{}", serde_json::to_string_pretty(&report).unwrap());
                }
                Err(e) => {
                    eprintln!("M5 bench error: {e}");
                    std::process::exit(1);
                }
            }
            return;
        }

        if args.iter().any(|a| a == "--help" || a == "-h") {
            eprintln!(
                "Usage:\n  paw-app [--background] [--open-prefs] [--presenter=cgimage|iosurface]\n  paw-app --m5-bench\n  paw-app --follow-bench-secs=10 [--follow-bench-species=ID] [--follow-bench-mouse | --follow-bench-display] [--follow-bench-audio | --follow-bench-live-audio]\n  paw-app --u2-leak-bench [--cycles=20]\n  paw-app --m4-smoke-secs=2.0\n  paw-app --m1-bench [--backend=both|cgimage|iosurface] [--frames=180]\n  paw-app --m3-bench [--frames=240]\n  paw-app --sustain=cgimage|iosurface [--tier=192] [--warmup-secs=2] [--measure-secs=5]"
            );
            return;
        }

        if args.iter().any(|a| a == "--m1-bench") {
            let frames = parse_frames_arg(&args, 180);
            let backend_arg = args
                .iter()
                .find_map(|a| a.strip_prefix("--backend="))
                .unwrap_or("both");
            let backends: Vec<MacPresenterKind> = match backend_arg {
                "both" => vec![MacPresenterKind::CgImage, MacPresenterKind::IoSurface],
                "cgimage" => vec![MacPresenterKind::CgImage],
                "iosurface" => vec![MacPresenterKind::IoSurface],
                other => {
                    eprintln!("Invalid --backend '{other}'. Expected 'both', 'cgimage', or 'iosurface'.");
                    std::process::exit(2);
                }
            };

            match run_macos_m1_bench(&backends, frames) {
                Ok(bundle) => {
                    println!("{}", serde_json::to_string_pretty(&bundle).unwrap());
                }
                Err(e) => {
                    eprintln!("M1 bench error: {e}");
                    std::process::exit(1);
                }
            }
            return;
        }

        let open_prefs = args.iter().any(|a| a == "--open-prefs");
        // RFC F2 & M1 baseline: CGImage is the official production default; IOSurface requires explicit opt-in!
        let presenter = match args.iter().find_map(|a| a.strip_prefix("--presenter=")) {
            None => runtime_macos::default_macos_presenter_kind(),
            Some("cgimage") => MacPresenterKind::CgImage,
            Some("iosurface") => MacPresenterKind::IoSurface,
            Some(other) => {
                eprintln!("Invalid --presenter '{other}'. Expected 'cgimage' or 'iosurface'.");
                std::process::exit(2);
            }
        };
        if let Err(e) = runtime_macos::run_macos_desktop_app(open_prefs, presenter) {
            eprintln!("TailKitty runtime error: {e}");
            std::process::exit(1);
        }
        return;
    }

    #[cfg(target_os = "windows")]
    {
        if args.iter().any(|a| a == "--help" || a == "-h") {
            eprintln!(
                "Usage:\n  paw-app [--background] [--open-prefs]\n  paw-app --m1-bench [--frames=180]\n  paw-app --m3-bench [--frames=240]"
            );
            return;
        }

        if args.iter().any(|a| a == "--m3-bench") {
            let frames = parse_frames_arg(&args, 240);
            match run_windows_m3_bench(frames) {
                Ok(res) => {
                    println!("{}", serde_json::to_string_pretty(&res).unwrap());
                }
                Err(e) => {
                    eprintln!("Windows M3 bench error: {e}");
                    std::process::exit(1);
                }
            }
            return;
        }

        if args.iter().any(|a| a == "--m1-bench") {
            let frames = parse_frames_arg(&args, 180);
            match run_windows_m1_bench(frames) {
                Ok(bundle) => {
                    println!("{}", serde_json::to_string_pretty(&bundle).unwrap());
                }
                Err(e) => {
                    eprintln!("Windows M1 bench error: {e}");
                    std::process::exit(1);
                }
            }
            return;
        }

        let open_prefs = args.iter().any(|a| a == "--open-prefs");
        if let Err(e) = runtime_windows::run_windows_desktop_app(open_prefs) {
            eprintln!("TailKitty Windows runtime error: {e}");
            std::process::exit(1);
        }
        return;
    }

    #[allow(unreachable_code)]
    {
        eprintln!("Unsupported target OS");
        std::process::exit(2);
    }
}
