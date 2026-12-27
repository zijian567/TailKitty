# PawCursor v2 — Milestone M3 Engine Port, Allocation Audit & Benchmark Report (Round 7)

- **Date**: 2026-12-27 (Round 7 — Post GPT-6.3 Round 6 Adversarial Review Remediation)
- **Target Spec**: `docs/PURE_RUST_ARCHITECTURE_RFC.md` (v2.1, Clauses F1–F5)
- **Host**: macOS Apple Silicon (`2056×1329 @ 2.0x`, single built-in display)
- **Raw Benchmark Artifact**: `docs/m3_raw_results.json`
- **Visual QA Contact Sheets**: `docs/qa/m3_matrix_7x8.png` (full 7 species × 8 directions = 56 poses), `docs/qa/m3_vocals_actions_qa.png` (all 6 species vocals `MEOW!/WOOF!/ARF!/YAP!/PEEP!/THUMP!`, active impacts, VFX, custom CSS colors, bones, yarn ball, ripples & target dot)
- **Baseline Reference**: `docs/M0_BASELINE_REPORT.md` (v1 Tauri Release State D: `187.3 ms/s` CPU, `355.46 MiB` Footprint)

---

## 1. Executive Gate Summary & Prerequisite Disclosure

| Gate | Status | Evidence & Notes |
|---|---|---|
| Cross-Platform Build (`macOS` + `x86_64-pc-windows-gnu`) | **PASS (0 warnings)** | `cargo check --target x86_64-pc-windows-gnu --workspace` (0 warnings, 0 errors), `cargo test --workspace` (0 warnings), and `cargo build --release -p paw-app` all exit `0`. Windows *runtime execution* remains `PENDING` Windows hardware/CI. |
| M1 Hardware-Absent Prerequisites | **PENDING (Hardware/CI)** | M1 macOS single-display software gate passed; physical Windows runtime execution, physical multi-display migration, physical external Display P3, and final `IOSurface` vs `CGImage` promotion remain explicitly `PENDING` until Windows CI & multi-display hardware verification in M5. |
| F1 — Numerical & Full-Grid SDF Occlusion Parity | **PASS (100% Grid)** | `0` flips across `536` critical F1 queries + **`15,517 / 15,517` (100%)** complete production grid queries across all `560` poses (`max_fur_area_diff = 2.274e-13`, `max_sticker_area_diff = 2.274e-13`); all 3 independent mutants killed (`addr=2`, `thresh=1`, `round=1`); `P2-01` f32 rim boundary pinned bit-exact (`len = 7`, `weights[0].to_bits() == 0x3d75c290`). |
| F1 — Engine Zero-Alloc Contract (`paw-core` + `paw-render` SDF + `OverlayLayoutEngine`) | **PASS (Enforced)** | Measured via `#[global_allocator]` `CountingAlloc` post-warmup: `paw-core::PetController::step()` + `OverlayLayoutEngine::plan_frame()` = **`0 allocs / 0 B`** across all `1,200` live M3 benchmark frames; `paw-render` SDF engine (`populate` + dual union contours + 6× rim spans + occlusion) = **`0 allocs / 0 B`**. |
| F1 — Per-Frame Full-Raster + Export Allocation Caps | **PASS (Enforced)** | **Per-frame maxima** enforced in BOTH `alloc_budget.rs` (including `write_premultiplied_bgra_strided` export) AND `--m3-bench` (`alloc_budget_enforced: true`, hard `Err` on violation; tier-resize allocations incl. `CpuFrameBuffer`, `StickerRenderer` masks & presenter backing preallocation tracked separately with `tier_resizes == 0` across all 5 steady-state workloads): `black-cat` unit max `243 / 300` (`267.8 / 320.0 KiB`), live bench max `426 / 500` (`446.3 / 500.0 KiB`, `max_single = 20,480 B`); `orange-tabby` unit max `648 / 700` (`570.4 / 600.0 KiB`), live bench max `688 / 900` (`729.8 / 850.0 KiB`, `max_single = 40,960 B`); `yarn_reused` unit max `143 / 200` (`209.2 / 260.0 KiB`, `giant 1152×1152 max_single = 40,960 B`). |
| F2/F3 — Shared Zero-Clipping Layout, Immutable Local Ripple Ownership, Strict 3-Window WorldFx Pool & Bounded IOSurface Retirement | **PASS** | Shared `paw_render::layout::OverlayLayoutEngine` implements **immutable `PetWindow` vs `WorldFx` spawn-time ownership** for BOTH `ClickRipple` (`plan.local_ripples` capacity `16` matching `PetController`, rendered underneath pet shadow/fur in `pet_buf` on macOS & Windows) and `world_hit`, explicit `<= 576px` max-tier overflow handling (outrun local ripples tombstone in `evicted_ripples` so they never clip `PetWindow`, never migrate to `WorldFx`, and never resurrect), **strictly `<= 3` aggregate WorldFx windows total** (`2` `WorldFxBackground` slots sharing `TargetDot`/`ClickRipples` under RFC P2-01 + `1` `WorldHitForeground` remote-hit slot; `4` OS windows total incl. `PetWindow`), evicted-ripple tombstones (rejecting BOTH migration AND same-slot resurrection), maximum-attainable lifetime scale (`max_render_scale = settings.size * 1.3`), and pixel-grid-snapped `TargetDot` (`<= 0.5` physical px **per axis** / `<= √0.5 px ≈ 0.7071 px` Euclidean under `MoveOnly`). Verified exact `0` clipped pixels outside the window vs integer-aligned oversized reference for `PetWindow` (incl. local ripples) and active `ClickRipple` slots across all `240/240` frames (`960/960` total) at `2.0x` DPR, plus `P1-R5-01` stationary nearby-ripple + active `TargetDot` (`(400,300)` & `(440,300)`), `P1-R6-01` moving-pet `2,000 px/s` max-tier overflow (`>576px` tombstone & `0` clipped pixels), `P2-R6-01` 9-click stationary burst + active `TargetDot` (`>= 9` local ripples, `0` bg ripple slots), 4-click far-ripple tombstone anti-resurrection (`(100,200)/(220,200)/(100,340)/(220,340)`), and monotonic frame-11-interrupted hover-release (`(390,300)/(430,300)`, `cur_bounds` fits while `life_bounds` exceeds slot 1, `0` clipped pixels). Pure headless retired-generation cap test (`<= 2` generations) is decoupled from hardware-backed `IOSurface` rebuild peak test; `CGImage` deferred pool replenishment after retained-generation resize is metered in `tier_resize_allocs_total` / `tier_resize_kib_total` while preserving the global 3-buffer cap. |
| F4 — Velocity, Sleep-Wake Shake Invariance, Guided-Scroll Packet Invariance & Exhaustive Determinism | **PASS** | Linear FOH velocity (`WINDOW_MS = 32, tau = 0.014`): `<= 2.70%` spread on low-speed fixture cases (`A=40/T=3000 & 3192` at phases `0/3/5/7`) and `< 4.0%` (`< 5.0%` RFC limit) across expanded `80..3200 ms` sweeps; sharp reversal `< 1e-6 px/s`; `±0.5 px` alternating micro-jitter `0.00 px/s`. Sleep-wake noise suppression preserves 8 ms gesture resampler alignment (`(200,200)`, seed `7`, `rest@1001`, `A=54, T=232, ph=59` agrees identically in gesture & timestamp across `125/250/500/1000 Hz`). First valid manual wheel packet (including sub-threshold `-0.1` micro-deltas at the expiry boundary) immediately terminates scripted guided-scroll ownership & momentum while preserving manual deltas. 5,000-frame `.to_bits()` determinism uses compiler-enforced **114/114 exhaustive** `PetController::determinism_state_bits()` destructuring + `YarnBallPhysics::determinism_state_bits()` + isolated `hover_shrink` and same-timestamp `pending_scroll_delta` (`-0.5` vs `-0.25` at `1200.0 ms`) mutation sensitivity checks. |
| Visual QA Matrix (`7 species × 8 dirs` + `6 vocals` + VFX) | **PASS** | Both committed sheets (`docs/qa/m3_matrix_7x8.png`, `docs/qa/m3_vocals_actions_qa.png`) generated by tests and visually inspected. |
| F5 — Performance Targets (`<= 600 µs` default raster P95, `<= 50 ms/s` CPU) | **FAIL (Tracked for M4/M5)** | Exact workload subsets — **two `*_default` 192px `IOSurface` workloads** (`black_cat_default`, `orange_tabby_default`): **`161.5–211.9 ms/s`** CPU, **`16.70–17.27 MiB`** `phys_footprint` (**-95.1% to -95.3%** vs M0 `355.46 MiB`), **`709.1–1095.3 µs`** `pet_sdf_and_raster` P95; **all three 192px `IOSurface` workloads** (incl. `orange_tabby_vfx_stress`): **`161.5–219.5 ms/s`** CPU, **`16.70–22.67 MiB`** `phys_footprint`; **all five recorded workloads** (incl. `orange_tabby_cgimage` & giant 576px): **`161.5–318.9 ms/s`** CPU, **`16.70–42.56 MiB`** `phys_footprint`. Isolated release `alloc_budget` averages `full_black_cat = 386.9 µs`, `full_orange_tabby = 602.0 µs`. Final F5 sign-off belongs to M5. |

---

## 2. Deterministic Parity, Mutant-Killing & Regression Verification

| Suite | Command | Result | Key Verified Metrics |
|---|---|---|---|
| TypeScript Reference Engine | `pnpm test` | **19/19 PASS** | Linear FOH velocity (`<= 2.70%` fixture spread), sleep-wake shake rate invariance (`125/250/500/1000 Hz`), guided scroll cancellation/opposite-wheel/cursor-cancel/grab-release AND expiry-boundary split-wheel (`1×-1` vs `10×-0.1`), `cancelClickAndImpactState`, `clearScrollState`, direct-spin clock guard, yarn NaN/rot guard, degenerate IK guard, monitor-reset parity |
| TypeScript Typecheck | `pnpm typecheck` | **PASS** | `tsc -p tsconfig.json --noEmit` exits `0` |
| Golden Exporter Round-Trip | `node scripts/export-golden.mjs` | **PASS** | Schema v3 (`maxErr = 0`), strict non-finite rejection, 3 critical F1 poses (`536` queries), **100% full production grid (`15,517 / 15,517` queries across `560` poses)** |
| Windows x64 Cross-Check | `cargo check --target x86_64-pc-windows-gnu --workspace` | **PASS (0 warnings)** | `paw-core`, `paw-render` (`layout`, `sticker`, `sdf`, `glyphs`), `paw-platform` (`win32`), `paw-app` (`run_windows_m3_bench` with immutable local ripples, strict 3-window WorldFx budget, `None` for unmeasured CPU/footprint & `order_layer_stack_noactivate`) |
| `paw-core` Unit + Golden + Regression | `cargo test -p paw-core` | **9/9 PASS (0 warnings)** | `max_pose_err = 7.105e-15`, `controller_replay_1000 max_err = 1.296e-11`, compiler-verified **114/114 exhaustive** `determinism_state_bits()` 5,000-frame replay + `hover_shrink` & isolated same-timestamp `pending_scroll_delta` sensitivity, F4 velocity `<5%` sweep, sleep-wake shake invariance, guided scroll expiry-boundary split-wheel invariance, degenerate IK & yarn NaN guards |
| `paw-platform` Unit Suite | `cargo test -p paw-platform` | **11/11 PASS** | 5-state IOSurface FSM, **standalone headless** `retired_pool_generation_cap_under_compositor_busy_pressure` (0 `IOSurfaceCreate` calls; retains `[5, 6]` across 6 busy generations), separate hardware-backed `iosurface_rebuild_records_transient_simultaneous_peak_and_bounds_retired`, bounded CGImage pool + `P2-R6-02` retained-generation deferred-replenishment accounting test (first-use & post-idle reactivation stay at `deferred_resize_allocs == 0`; `3` retained old images -> `preallocate_pool(512,512)` -> deferred `1,024 KiB` tracked strictly in `deferred_resize_alloc_*` while keeping global `<= 3` cap), WindowCoordinator deadzone, immutable ownership, `DisplayEpoch` invalidation |
| `paw-render` Golden + Zero-Clip + QA | `cargo test -p paw-render --test sdf_golden_parity` | **8/8 PASS** | `0/536` critical flips, **`0/15,517` FULL grid flips (560 poses, 100%)**, `max_fur_diff = 2.274e-13`, `max_sticker_diff = 2.274e-13`, 3 mutants killed (`addr=2`, `thresh=1`, `round=1`), **exact `0` clipped pixels for `PetWindow` (incl. local ripples) + active `ClickRipple` slots across `960/960` 2.0x DPR frames + `P1-R5-01` stationary nearby-ripple `(400,300)`/`(440,300)` + active `TargetDot` local ownership + `P1-R6-01` moving-pet `2,000 px/s` max-tier overflow (`<= 576px`, tombstoned outrun ripple, `0` clipped pixels) + `P2-R6-01` 9-click stationary burst + active `TargetDot` (`>= 9` local ripples, `0` bg ripple slots) + 4-click far-ripple tombstone anti-resurrection + monotonic frame-11-interrupted hover-release `(390,300)`/`(430,300)` (`cur_bounds` fits while `life_bounds` exceeds slot 1, `0` clipped pixels) + TargetDot `<= 0.5 px` per-axis drift (`<= √0.5 px ≈ 0.7071 px` Euclidean) + `<= 3` aggregate WorldFx window check**, exact `0x3d75c290` rim bit pin, exact ES262 `round_to_fixed_js(0.5625, 3) == 0.563` & `0.103`, `huge_arc(1e9)` geometry check (`w,h > 5.0`), `sub_mask` reuse 0-diff at DPR `1.0/1.25/1.5/2.0`, forced `u32::MAX` stamp rollover |
| `paw-render` F1 Allocation Budget | `cargo test --release -p paw-render --test alloc_budget` | **1/1 PASS** | Per-frame max enforcement + `write_premultiplied_bgra_strided`: `core = 0/0 B`, `sdf = 0/0 B`, `black-cat max = 243 allocs / 267.8 KiB`, `orange-tabby max = 648 allocs / 570.4 KiB`, `yarn max = 143 allocs / 209.2 KiB` (`giant 1152×1152 max_single = 40,960 B`) |
| `paw-render` Pixel Export Unit | `cargo test -p paw-render --lib` | **2/2 PASS** | Premultiplied BGRA strided export & dirty-rect validation |

### Isolated Release Stage Breakdown (`192×192 @ 2.0x`, `alloc_budget --release`)
- `populate_character_sdf`: **`31.6 µs`** (`0` allocs)
- `extract_union_contours_into` (sticker + fur): **`22.1 µs`** (`0` allocs)
- `extract_part_rim_spans_into` (all 6 parts): **`25.0 µs`** (`0` allocs)
- Total SDF engine: **`78.7 µs`** (`0` allocs / `0 B`)
- Full `StickerRenderer::render()` (SDF + `tiny-skia` raster): `full_black_cat = 386.9 µs`, `full_orange_tabby = 602.0 µs`

---

## 3. Live 120Hz Multi-Layer Hardware Benchmark (`docs/m3_raw_results.json`)

Executed with `./pawcursor-rs/target/release/paw-app --m3-bench --frames=240` on macOS Apple Silicon (`2.0x` Retina, 30-frame warmup per workload, shared `OverlayLayoutEngine` enforcing immutable `PetWindow` vs `WorldFx` ownership and strictly `<= 3` aggregate WorldFx windows total: `2` `WorldFxBackground` windows + `1` `WorldHitForeground` window alongside `1` `PetWindow`).

### 3.1 Per-Layer Completion, Frame Submission, CPU, Memory Footprint & Pool Bounds

| Workload | Backend | Tier (`scale`) | Pet `sub/busy` | Ripple `sub/busy` | Target `sub/mv/busy` | RemoteHit `sub/busy` | All-Layers Complete (`f`) | Pet Sub FPS | All-Layers FPS | Overruns | CPU (`ms/s`) | `phys_footprint` (`MiB`) | Pool Active / PostPresentSimPeak / SumWinPeaks (`MiB`) |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `black_cat_default` | `iosurface` | `192` (`1.0x`) | `239 / 1` | `121 / 0` | `41 / 74 / 64` | `44 / 0` | `175 / 240` | `119.4` | `87.4` | `3` | `161.5` | **`16.70`** | `1.69 / 2.86 / 2.86` |
| `orange_tabby_default` | `iosurface` | `192` (`1.0x`) | `239 / 1` | `121 / 0` | `41 / 74 / 64` | `44 / 0` | `175 / 240` | `119.5` | `87.5` | `1` | `211.9` | **`17.27`** | `1.69 / 2.81 / 2.86` |
| `orange_tabby_cgimage` | `cgimage` | `192` (`1.0x`) | `240 / 0` | `121 / 0` | `75 / 104 / 0` | `44 / 0` | **`240 / 240`** | **`120.0`** | **`120.0`** | `2` | `307.4` | **`19.24`** | `1.13 / 1.83 / 1.83` |
| `orange_tabby_vfx_stress` | `iosurface` | `192` (`1.0x`) | `217 / 23` | `90 / 30` | `32 / 91 / 48` | `34 / 10` | `166 / 240` | `108.4` | `82.9` | `0` | `219.5` | **`22.67`** | `1.73 / 2.86 / 2.86` |
| `orange_tabby_giant` | `iosurface` | `576` (`2.5x`) | `240 / 0` | `0 / 0` | `48 / 75 / 69` | `0 / 0` | `171 / 240` | `119.9` | `85.4` | `0` | `318.9` | **`42.56`** | `15.19 / 15.23 / 15.23` |

> **Exact Workload-Subset Summary (`P2-R3-08` — No Mixed Populations)**:
> - **Two `*_default` 192px `IOSurface` workloads** (`black_cat_default`, `orange_tabby_default`): CPU **`161.5–211.9 ms/s`**, `phys_footprint` **`16.70–17.27 MiB`** (**-95.1% to -95.3%** vs M0 `355.46 MiB`).
> - **All three 192px `IOSurface` workloads** (`black_cat_default`, `orange_tabby_default`, `orange_tabby_vfx_stress`): CPU **`161.5–219.5 ms/s`**, `phys_footprint` **`16.70–22.67 MiB`**.
> - **All five recorded workloads** (incl. `orange_tabby_cgimage` & giant 576px `orange_tabby_giant`): CPU **`161.5–318.9 ms/s`**, `phys_footprint` **`16.70–42.56 MiB`**.
> - **Immutable Local Ripple Ownership Live Proof (`P1-R5-01`)**: On `orange_tabby_giant` (`576px`), clicks fit inside `PetWindow` and bind immutably to `PetWindow` (`local_click_ripple_frames = 120`, `ripple_layer.submitted = 0`, `local_world_hit_frames = 39`, `remote_world_hit_frames = 0`), avoiding any background ripple surface allocation (`PostPresentSimPeak = 15.23 MiB`). On 192px workloads, clicks at the orbiting cursor fall outside `PetWindow` and bind to `WorldFxBackground` (`ripple_layer.submitted = 121` / `90`).
> - `PostPresentSimPeak` (`simultaneous_peak_pool_mib`) measures the maximum sum of active pool bytes across all 4 windows sampled after each frame's presentations; `SumWinPeaks` (`sum_window_peaks_mib`) sums each window's `actual_peak_bytes` (recording transient simultaneous `old + new` rebuild allocations before draining).

### 3.2 Per-Stage Latency Breakdown (`µs`, P50 / P95) — Strictly Separated Populations

- `pet_*_submitted` metrics are sampled strictly on frames where `PetBody` returned `PresentOutcome::Submitted`.
- `*_all_layers_complete` metrics are sampled strictly on frames where **EVERY active layer on that frame** succeeded (`frame_all_ok == true`, `0` incomplete frames included).

| Workload | `controller_step` | `pet_sdf_and_raster` | RFC Raster P95 (`<=600 µs`) | `world_fx_raster` | `pixel_export_pet_sub` | `pixel_export_all_complete` | `pet_present_api_sub` | `all_layers_present_api_complete` | `total_frame_all` | `total_frame_pet_sub` | `total_frame_all_complete` |
|---|---:|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `black_cat_default` | `7.0 / 11.9` | `606.3 / 709.1` | **FAIL** | `33.8 / 140.5` | `17.1 / 56.7` | `26.0 / 91.3` | `33.0 / 1499.4` | `1239.8 / 2601.9` | `1806.4 / 3563.2` | `1806.4 / 3563.2` | `1966.3 / 3563.2` |
| `orange_tabby_default` | `8.0 / 17.2` | `895.6 / 1095.3` | **FAIL** | `35.0 / 153.8` | `18.0 / 64.7` | `28.0 / 103.2` | `41.2 / 345.1` | `397.2 / 1683.7` | `1387.2 / 2771.8` | `1387.2 / 2771.8` | `1480.4 / 2836.3` |
| `orange_tabby_cgimage` | `7.2 / 14.2` | `900.8 / 1081.5` | **FAIL** | `36.4 / 149.6` | `15.2 / 23.3` | `19.5 / 32.0` | `555.9 / 1082.5` | `1061.2 / 3549.5` | `2099.8 / 4920.8` | `2099.8 / 4920.8` | `2099.8 / 4920.8` |
| `orange_tabby_vfx_stress` | `7.0 / 17.2` | `780.8 / 1031.2` | **FAIL** | `30.3 / 143.2` | `19.8 / 65.1` | `29.8 / 158.1` | `57.6 / 279.9` | `379.0 / 2908.3` | `1232.6 / 3998.3` | `1201.0 / 4022.6` | `1236.6 / 4506.3` |
| `orange_tabby_giant` | `7.1 / 15.3` | `1873.4 / 2204.6` | *N/A (giant 576)* | `0.3 / 23.7` | `161.6 / 486.9` | `143.7 / 470.8` | `65.8 / 104.5` | `1484.3 / 2614.8` | `3051.2 / 4585.8` | `3051.2 / 4585.8` | `3579.0 / 4804.8` |

### 3.3 Active VFX Coverage & Enforced Per-Frame Allocation Telemetry

| Workload | Speech Bubble (`f`) | Click Ripples (`f`, total / local) | Target Dot (`f`) | Local Hit (`f`) | Remote Hit (`f`) | `core+layout` Allocs | Avg Raster (`allocs / KiB`) | Peak Frame Total (`allocs / limit`) | Peak Frame Total (`KiB / limit`) | `max_single` (`B`) | Tier Resizes (`count / KiB`) | Enforced |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `black_cat_default` | `168` | `121 / 0` | `179` | `0` | `44` | **`0`** | `309.8 / 340.0` | `426 / 500` | `446.3 / 500.0` | `20,480` | `0 / 0.0` | **`true`** |
| `orange_tabby_default` | `168` | `121 / 0` | `179` | `0` | `44` | **`0`** | `494.2 / 500.5` | `687 / 900` | `644.0 / 850.0` | `40,960` | `0 / 0.0` | **`true`** |
| `orange_tabby_cgimage` | `168` | `121 / 0` | `179` | `0` | `44` | **`0`** | `490.8 / 498.5` | `688 / 900` | `729.8 / 850.0` | `40,960` | `0 / 0.0` | **`true`** |
| `orange_tabby_vfx_stress` | `56` | `120 / 0` | `171` | `0` | `44` | **`0`** | `439.0 / 428.9` | `687 / 900` | `619.1 / 850.0` | `40,960` | `0 / 0.0` | **`true`** |
| `orange_tabby_giant` | `168` | `120 / 120` | `192` | `39` | `0` | **`0`** | `498.3 / 528.4` | `660 / 900` | `650.3 / 850.0` | `40,960` | `0 / 0.0` | **`true`** |

*(All 5 steady-state workloads incur `0` tier resizes and enforce `core_step_allocs_total == 0`, `max_single_raster_alloc_bytes < 65,536`, `max_frame_total_allocs <= limit`, and `max_frame_total_kib <= limit` directly at runtime in `--m3-bench`, returning `Err(...)` on violation. Tier-resize allocations on dynamic tier changes — including `CpuFrameBuffer`, `StickerRenderer` masks, and presenter backing pool preallocation — are metered explicitly in `tier_resize_allocs_total` / `tier_resize_kib_total`.)*

---

## 4. Visual QA Artifact Verification

- **`docs/qa/m3_matrix_7x8.png`**: Complete 56-pose grid (`7` species × `8` directions in `Walk` mid-stride at `1.5x` DPR).
- **`docs/qa/m3_vocals_actions_qa.png`**: 24-cell verification sheet (`2.0x` DPR) confirming all 6 species vocal bubbles (`MEOW!`, `WOOF!`, `ARF!`, `YAP!`, `PEEP!`, `THUMP!`), active impacts, VFX, custom CSS colors, bones, head-only avatars, reused-mask 3D yarn ball, click ripples, target dot, and rebased world hits.

---

## 5. Open Items Carried Forward into M4 / M5

1. **RFC F5 Performance Closure (M4/M5)**: Live 120Hz active CPU (`161.5–211.9 ms/s` on the two `*_default` 192px `IOSurface` workloads; `161.5–219.5 ms/s` across all three 192px `IOSurface` workloads; `161.5–318.9 ms/s` across all five recorded workloads) and default-size 192px `pet_sdf_and_raster` P95 (`709.1–1095.3 µs`) currently exceed final M5 targets (`<= 50 ms/s`, `<= 600 µs`). Planned reductions: M4 tiered framerate scheduler (Sit/Sleep/Paused throttling) + partial dirty presentation + analytical ground shadow / `tiny-skia` raster optimization.
2. **Hardware-Absent Cross-Platform Verification (M5)**: Real Windows 10/11 execution of `--m1-bench` and `--m3-bench`, physical multi-display migration, physical external Display P3 verification, and final `IOSurface` vs `CGImage` hardware promotion remain explicitly `PENDING` until target hardware/CI runs.
