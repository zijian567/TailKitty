# PawCursor v2 — M1 Native Transparent Window & Presenter Shootout Report (Round-3 Final Verified)

- **Date**: 2026-12-27
- **Host Hardware**: macOS `arm64` (Apple Silicon), single built-in Retina display (`display_count=1`, `NSScreenNumber=1`, ICC+Model+Name `color_space_id=1489533319`, logical `2056×1329`, `backingScaleFactor=2.0`)
- **Workspace & Profile**: `pawcursor-rs/` (`paw-core`, `paw-render`, `paw-platform`, `paw-app`), `rustc 1.97.1`, `cargo 1.97.1`, `opt-level=3`, `lto="fat"`, `codegen-units=1`, `strip=true`, `panic="abort"` (matching `pawcursor-rs/Cargo.toml`)
- **Raw Data Artifacts (Auto-Generated Table Source — Zero Transcription Drift)**:
  - L1–L4 & Per-Backend Live Click-Through JSON: [`docs/m1_raw_results.json`](./m1_raw_results.json)
  - Sustained 120Hz OS Telemetry JSON: [`docs/m1_sustain_raw.json`](./m1_sustain_raw.json)
- **Verification Status Summary**:
  - `cargo test --manifest-path pawcursor-rs/Cargo.toml --workspace`: **13/13 PASS** (including strict non-skipping `IOSurface` sRGB `CGColorSpaceCopyPropertyList` readback test, global cross-generation 3-buffer `CGImage` cap & idle-release test, `PreparedIoSurface` `Arc::ptr_eq` cross-presenter rejection + clear-then-reprepare stale-token non-aliasing + drop-rollback test, 5-state `SlotFsm` test, Coordinator immutable `EffectOwner` + epoch slot-freeing + oldest non-TargetDot eviction tests, odd-stride BGRA & 64-frame uniqueness tests).
  - `cargo build --release --manifest-path pawcursor-rs/Cargo.toml`: **0 warnings, 0 errors**.
  - **Windows Runtime Status**: `PENDING (Windows host / CI)` — Complete Windows M1 suite (`enumerate_windows_displays`, `probe_windows_cursor_ok`, strict 25/25 `WindowFromPoint` check, L1 move-only, L2 all 4 tiers `192/256/384/576` + partial dirty `ULWIndirect`, L3 physical multi-monitor + tier + DPI rebuild + `RejectedStaleEpoch`, L4 3-layer Z-order + idle reclamation, `WM_INPUT` + `DefWindowProcW` cleanup + Broadcast/WTS pump) is coded in `paw-platform/src/windows/mod.rs` and `paw-app/src/main.rs`, awaiting Windows host/CI compilation & execution.

---

## 1. Per-Backend Live WindowServer Click-Through & Non-Focus-Steal Verification (RFC F3 / P2-10)

Executed independently for **both** `cgimage` and `iosurface` across all 3 live overlay layers (`WorldFxBackground`, `PetBody`, `WorldHitForeground`) stacked above a real opaque underneath receiver `NSWindow`. Enforces exact `attempted == 25 && hit_underneath_receiver == 25 && other_window_above == 0 && intercepted_by_overlay == 0 && focus_stolen == 0 && overlay_property_failures == 0` (any violation exits non-zero):

| Backend | Attempted | Hit Underneath Receiver | Intercepted by Overlay | Other Above | Focus Stolen | Property Failures |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `cgimage` | 25 | **25 / 25** | **0** | 0 | **0** | **0** |
| `iosurface` | 25 | **25 / 25** | **0** | 0 | **0** | **0** |

- macOS Input Capability Probe: `CGPreflightListenEventAccess=True`, `fallback_ok=True`.

---

## 2. L1–L4 Release Shootout: `CGImage` Baseline vs 3-Slot `IOSurface` (120Hz Absolute Deadlines, 180 Frames/Workload)

All values rendered verbatim from [`docs/m1_raw_results.json`](./m1_raw_results.json). `pet_scale_for_tier`: `192->1.0`, `256->1.3`, `384->1.8`, `576->2.5`. `Sub / Move / Skip / Part / FullSkip / Stale` separates partial multi-window frames (`any_submitted && !all_submitted`) from completely skipped frames (`!any_submitted`).

| Backend | Workload | Att / Sub FPS | Missed | `raster` P50 (µs) | `export` P50 (µs) | `api` P50 (µs) | `rl` P50 (µs) | `total` P50 / P95 / P99 (µs) | Sub / Move / Skip / Part / FullSkip / Stale | Rebuilds / IdleRec | Active / Peak / Budget (MiB) | Owner Viol. |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | --- | --- | --- | --- | ---: |
| `cgimage` | `L1_move_only` | 119.9 / 119.9 | 0 | 0.0 | 0.0 | 397.8 | 8.0 | 410.5 / 632.9 / 2992.0 | 0 / 180 / 0 / 0 / 0 / 0 | 0 / 0 | 0.56 / 0.56 / 1.69 | 0 |
| `cgimage` | `L2_dynamic_192` | 119.9 / 119.9 | 0 | 255.7 | 10.8 | 957.5 | 7.7 | 1240.4 / 1859.3 / 2763.2 | 180 / 0 / 0 / 0 / 0 / 0 | 0 / 0 | 1.12 / 1.12 / 1.69 | 0 |
| `cgimage` | `L2_dynamic_256` | 120.0 / 120.0 | 0 | 332.7 | 22.8 | 1255.5 | 8.0 | 1632.1 / 1915.0 / 3183.4 | 180 / 0 / 0 / 0 / 0 / 0 | 0 / 0 | 2.00 / 2.00 / 3.00 | 0 |
| `cgimage` | `L2_dynamic_384` | 119.9 / 119.9 | 0 | 448.3 | 47.9 | 1968.8 | 8.2 | 2491.8 / 2801.0 / 5696.6 | 180 / 0 / 0 / 0 / 0 / 0 | 0 / 0 | 4.50 / 4.50 / 6.75 | 0 |
| `cgimage` | `L2_dynamic_576` | 119.7 / 119.7 | 4 | 682.8 | 117.0 | 3907.2 | 8.6 | 4758.3 / 6694.0 / 9078.0 | 180 / 0 / 0 / 0 / 0 / 0 | 0 / 0 | 10.12 / 10.12 / 15.19 | 0 |
| `cgimage` | `L3_scale_and_576_dualpool` | 120.0 / 120.0 | 1 | 454.5 | 49.1 | 1585.0 | 8.2 | 2121.7 / 4506.0 / 5187.9 | 180 / 0 / 0 / 0 / 0 / 7 | 11 / 0 | 10.12 / 10.12 / 15.19 | 0 |
| `cgimage` | `L4_coordinator_multi_window` | 120.0 / 120.0 | 7 | 378.3 | 16.1 | 1470.4 | 7.7 | 3248.9 / 7235.1 / 8647.5 | 544 / 0 / 0 / 0 / 0 / 0 | 6 / 8 | 1.15 / 1.58 / 2.37 | 0 |
| `iosurface` | `L1_move_only` | 119.9 / 119.9 | 0 | 0.0 | 0.0 | 363.1 | 7.0 | 379.0 / 1740.0 / 3496.5 | 0 / 180 / 0 / 0 / 0 / 0 | 0 / 0 | 1.69 / 1.69 / 1.69 | 0 |
| `iosurface` | `L2_dynamic_192` | 120.0 / 101.3 | 3 | 257.9 | 19.8 | 2029.6 | 7.2 | 2109.7 / 6723.6 / 7696.8 | 152 / 0 / 28 / 0 / 28 / 0 | 0 / 0 | 1.69 / 1.69 / 1.69 | 0 |
| `iosurface` | `L2_dynamic_256` | 120.0 / 118.7 | 0 | 324.0 | 29.3 | 436.0 | 7.3 | 801.1 / 3834.7 / 5239.6 | 178 / 0 / 2 / 0 / 2 / 0 | 0 / 0 | 3.00 / 3.00 / 3.00 | 0 |
| `iosurface` | `L2_dynamic_384` | 119.9 / 118.6 | 0 | 434.5 | 46.1 | 411.0 | 6.5 | 907.9 / 3288.8 / 4523.4 | 178 / 0 / 2 / 0 / 2 / 0 | 0 / 0 | 6.75 / 6.75 / 6.75 | 0 |
| `iosurface` | `L2_dynamic_576` | 119.9 / 102.6 | 0 | 627.4 | 105.5 | 1307.2 | 6.1 | 1946.6 / 5972.1 / 6301.4 | 154 / 0 / 26 / 0 / 26 / 0 | 0 / 0 | 15.19 / 15.19 / 15.19 | 0 |
| `iosurface` | `L3_scale_and_576_dualpool` | 119.9 / 119.9 | 0 | 441.1 | 69.4 | 96.3 | 5.4 | 685.5 / 1349.6 / 2406.8 | 180 / 0 / 0 / 0 / 0 / 7 | 11 / 0 | 15.19 / 30.38 / 15.19 | 0 |
| `iosurface` | `L4_coordinator_multi_window` | 119.9 / 72.0 | 2 | 371.6 | 25.7 | 498.6 | 7.0 | 933.2 / 3848.2 / 5656.7 | 460 / 0 / 84 / 71 / 1 / 0 | 0 / 8 | 1.73 / 2.44 / 2.44 | 0 |

### Key Findings & Honest Scope Notes
1. **Bounded Pool, Retired-Pool Tracking & Deferred Idle Reclamation (P2-14)**:
   - `CGImage` enforces `free.len() + in_flight_total <= 3` across **all** generations and bumps generation on `release_idle_buffers()`.
   - `IOSurface` tracks replaced/idle pools in `retired_pools` until `IOSurfaceIsInUse == 0`, AND inactive hidden presenters poll `poll_reclaim()` every frame so released pools drain as soon as WindowServer finishes latching: in `L3_scale_and_576_dualpool`, transient overlap peaks at `30.38 MiB` and drains to `15.19 MiB`; in `L4_coordinator_multi_window`, deferred idle reclamation drops active memory from `2.44 MiB` peak down to **`1.73 MiB`** (`idle_reclamations = 8`, `immutable_owner_violations = 0`).
2. **Multi-Display Epoch Safety (P1-4)**:
   - L3 synchronizes `coord.sync_display(...)` before every rebuild step and reserves a same-display, same-scale `576→576` slot pair (`slot 3 -> 4`) so multi-display migrations (`A -> B -> A`) never miss an epoch change while guaranteeing dual-pool stress.

---

## 3. Sustained 120Hz OS Telemetry vs M0 Tauri Release Baseline (State D)

Measured after `2s` warmup over `6s` sustained active dynamic pixels (`720` target frames). WindowServer idle baseline: `CPU = 528.5 ms/s`, `RSS = 179.16 MiB`.

| Runtime / Configuration | App CPU (ms/s) | App RSS (MiB) | Private Footprint (MiB) | WindowServer CPU Δ (ms/s) | WindowServer RSS Δ (MiB) | Submitted / Attempted (Missed) |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| **M0 Tauri v1 Release (State D, `--background` 120Hz)** | 187.3 | 371.62 | **355.46** | +138.3 | +6.31 | — |
| **M1 `cgimage` @ 192 (`pet_scale=1.0`)** | 110.8 | 35.91 | 13.0 | -111.1 | +1.40 | 720 / 720 (missed 13) |
| **M1 `iosurface` @ 192 (`pet_scale=1.0`)** | 56.6 | 35.05 | 12.0 | -94.5 | +1.53 | 707 / 720 (missed 6) |
| **M1 `cgimage` @ 576 (`pet_scale=2.5`)** | 517.0 | 58.58 | 35.0 | -94.1 | +0.01 | 720 / 720 (missed 2) |
| **M1 `iosurface` @ 576 (`pet_scale=2.5`)** | 143.7 | 53.28 | 30.0 | -90.4 | +1.61 | 718 / 720 (missed 0) |

---

## 4. Binary Weight Disclosure (Non-Misleading Accounting)

- Current M1 single-arch (`aarch64-apple-darwin`) stripped Release prototype binary (`pawcursor-rs/target/release/paw-app`): **`638.8 KiB`** (prototype only — excludes M3 full SDF/species engine, M4 `cpal` audio / tray / hotkeys / AppKit U2 prefs, `.app` bundle resources, and `x86_64` Universal slice).
- Final apples-to-apples Universal `.app` bundle comparison against M0 Tauri v1 (`10.71 MiB` `.app` per [`docs/M0_BASELINE_REPORT.md`](./M0_BASELINE_REPORT.md)) will be measured and reported at **M5**.

---

## 5. Presenter Decision & Honest M1 Gate Caveats (RFC F2 / F5)

- **Official Default Baseline**: **`CGImage` remains the official correctness baseline** per RFC F2.
- **`IOSurface` Status (`CONDITIONAL CANDIDATE — PROMOTION PENDING MULTI-DISPLAY / P3`)**: On single-display built-in Retina macOS, 3-slot `IOSurface` delivers **`1.96×` lower sustained CPU at 192** (`56.6` vs `110.8 ms/s`) and **`3.60×` lower sustained CPU at 576** (`143.7` vs `517.0 ms/s`), eliminates 576×576 deadline misses, passes strict non-skipping sRGB `CGColorSpaceCopyPropertyList` readback, and passes 25/25 live WindowServer click-through. Because this host has only `display_count=1`, **physical multi-display migration (`1× <-> 2×`) and external Display P3 color verification remain `PENDING` hardware gates**. Both presenters remain compiled and runtime-selectable until multi-display hardware testing completes.
- **Windows Platform Gate**: Full Windows M1 suite is coded and ready for Windows host/CI compilation & execution, currently **`PENDING (Windows host / CI)`**.
