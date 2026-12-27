# PawCursor v2 — Milestone M5 Optimization, Packaging, CI & Final Acceptance Report (Round 4)

- **Date**: 2026-12-27 (Round 4 — Post GPT-6.3 Astra M5 Round 3 Adversarial Review Remediation)
- **Frozen Spec**: `docs/PURE_RUST_ARCHITECTURE_RFC.md` (v2.1, Clauses F1–F5 & Section 3 Roadmap)
- **Prior Approved Milestones (Unchanged)**:
  - **M0 (`APPROVED`)**: `docs/M0_BASELINE_REPORT.md` (v1 Tauri Release State D: `355.46 MiB` Footprint, `187.3 ms/s` in-app CPU + `+138.3 ms/s` WindowServer, `.app = 10.71 MiB`)
  - **M1 (`APPROVED`)**: `docs/M1_PROTOTYPE_BENCHMARK.md`
  - **M2 (`APPROVED`)**: `pawcursor-rs/tests/golden/` & `scripts/test-engine.mjs`
  - **M3 (`APPROVED` Round 8)**: `docs/M3_ENGINE_BENCHMARK.md`
  - **M4 (`APPROVED` Round 15)**: `docs/M4_NATIVE_RUNTIME_REPORT.md`
- **Host Environment**: macOS `27.0.1 (26A434)` Apple Silicon (`2.0x` Retina, `120 Hz` built-in display)
- **Scope & Honest Disposition**:
  - **Local M5 Engineering, Optimization, Verification & Packaging Scope**: Completed and verified locally on Apple Silicon macOS with 100% verbatim SHA-256 and `arm64` Mach-O UUID provenance across all **four live Universal executable evidence files** (`docs/m5_perf_results.json`, `docs/m5_smoke_results.json`, `docs/m5_u2_leak_results.json`, and `docs/m5_u2_leaks_audit.txt`). A fifth file, `docs/m5_alloc_budget_output.txt`, records the separate Cargo release-profile `alloc_budget` integration-test executable transcript.
  - **Frozen RFC Clause F5 Active 120 Hz CPU (`<= 50 ms/s`)**: **FAIL (UNMET)** on continuous 120 Hz pure-CPU software rasterization (`147.9741 ms/s` `cgimage`, `101.7046 ms/s` `iosurface`). Frozen RFC thresholds are retained intact without weakening; formal M5 release exit requires either satisfying `<= 50 ms/s` or obtaining a separately authorized RFC F5 amendment.
  - **External Release, Hardware, Unlocked-Desktop, CI & 24h Soak Gates**: Explicitly retained as **`PENDING`** in Section 6; formal public Release sign-off under RFC Section 3 remains **`BLOCKED`** until those external gates and the active CPU threshold are resolved.

---

## 1. Delivered Universal macOS Artifact Provenance & Exact Mach-O Slices

All M5 Round 4 live benchmarks were executed directly against the delivered ad-hoc signed Universal `PawCursor.app` executable (`dist/PawCursor.app/Contents/MacOS/PawCursor`, workspace version `2.0.0`, `Info.plist` `CFBundleShortVersionString=2.0.0`, `CFBundleVersion=2.0.0`).

| Artifact / Mach-O Component | Exact Bytes | Exact MiB (`decimal MB`) | Offset / Metadata / SHA-256 |
|---|---:|---:|---|
| `dist/PawCursor.app` (bundle total) | `4,460,222` | `4.2535991668701172` (`4.460222 MB`) | **−60.28%** (`-60.283855%`) vs M0 `10.71 MiB`; local ad-hoc provisional check `<= 8 MB (8,000,000 B)` (final signed & notarized weight remains `PENDING`) |
| `PawCursor.app/Contents/MacOS/PawCursor` (Universal fat binary) | `4,092,368` | `3.9027862548828125` (`4.092368 MB`) | SHA-256: `83dd67687a5754664abc1833cb9a003278e4c2f09bfacba3f0e9915f99270efb` |
| Signed Mach-O slice: `x86_64` (post-signing fat header) | `2,177,616` | `2.0767364501953125` | `offset=16384`, `align=2^14`, UUID: `3E141D1E-6013-3868-8C7B-130EC6FA759D` |
| Signed Mach-O slice: `arm64` (post-signing fat header) | `1,896,912` | `1.8090362548828125` | `offset=2195456`, `align=2^14`, UUID: `B0B8C35A-7259-369A-BC42-727D73A77F5D` |
| Pre-lipo thin inputs (`aarch64` / `x86_64`, informational only) | `1,907,888` / `2,160,444` | `1.819504` / `2.060360` | Unpackaged Cargo release outputs before `lipo` & `codesign` |
| Bundle resources (`AppIcon.icns` / `Info.plist` / `CodeResources`) | `364,349` / `1,059` / `2,446` | `0.350813` (sum) | `4,092,368 + 364,349 + 1,059 + 2,446 = 4,460,222` exact |
| `dist/PawCursor-macos-universal.zip` | `2,310,453` | `2.2034196853637695` (`2.310453 MB`) | SHA-256: `8d51c34c8eaf2a96a8f52b6a73c19b5273092ed5025cfe9912fcfd2022b081b9` |
| Code Signature Verification | — | — | `codesign --verify --deep --strict --all-architectures` **PASS** (local **ad-hoc**, no Team Identifier; Developer ID signing & notarization remain `PENDING`) |

### Cross-Artifact SHA-256 & Explicit `arm64` Mach-O UUID Reconciliation (`P2-R3-02`)

All **four live Universal executable artifacts** embed `exe_size_bytes`, `exe_sha256`, `arch`, and `macho_uuid` directly from `paw-app/src/provenance.rs` (pure-Rust `LC_UUID` parser validating header `cputype` on both thin and Universal fat Mach-O files):

| Evidence File | Binary Source | `exe_size_bytes` | `exe_sha256` (`83dd6768...99270efb`) | `arch` / `macho_uuid` (`B0B8C35A-...73A77F5D`) |
|---|---|---:|---|---|
| `dist/PawCursor-macos-universal.sha256` | Delivered Universal package | — | **MATCH** (both executable & ZIP) | — |
| `docs/m5_perf_results.json` | Delivered Universal executable | `4092368` | **MATCH** | `aarch64` / **MATCH** |
| `docs/m5_smoke_results.json` | Delivered Universal executable | `4092368` | **MATCH** | `aarch64` / **MATCH** |
| `docs/m5_u2_leak_results.json` | Delivered Universal executable | `4092368` | **MATCH** | `aarch64` / **MATCH** |
| `docs/m5_u2_leaks_audit.txt` | Delivered Universal executable (`leaks --atExit`) | `4092368` | **MATCH** | `aarch64` / **MATCH** (lines 8 & 524) |
| `docs/m5_alloc_budget_output.txt` | Separate Cargo release `alloc_budget` test binary | *Separate test bin* | *Not applicable* | *Not applicable* |

---

## 2. Round 3 -> Round 4 Finding Remediation Summary

| Round 3 Ref | Root Cause | Implemented Fix & Verification |
|---|---|---|
| **P1-R3-01** | Both Windows CI jobs bound only `asm` (`asm.v1`) and selected `/asm:assembly/asm:application/asm:windowsSettings/ws2:dpiAwareness`, missing `<application>`'s actual `urn:schemas-microsoft-com:asm.v3` namespace. | Added `$ns.AddNamespace("asm3", "urn:schemas-microsoft-com:asm.v3")` and switched XPath to `/asm:assembly/asm3:application/asm3:windowsSettings/ws2:dpiAwareness` with strict `-cne "PerMonitorV2"` first-token check in both `windows-validate` and `release-windows`; locally verified against `pawcursor.manifest` (passing `PerMonitorV2` & `PerMonitorV2, System`, rejecting `System,PerMonitorV2` & `PerMonitorV2Extra`). |
| **P1-R3-02** | U2 & smoke reduced tri-state `OsSessionLockState` (`Locked \| Unlocked \| Unavailable`) to a boolean, allowing `Unavailable` observations to masquerade as unlocked. | Preserved full tri-state `session_state_before`, `session_state_after`, `session_locked_samples`, `session_unlocked_samples`, `session_unavailable_samples`, and affirmative `all_samples_confirmed_unlocked` in `U2LeakBenchReport`, plus `click_through_session_lock_state` in `M4SmokeReport` + unit test `tri_state_session_tally_rejects_unavailable_as_unlocked`. |
| **P1-R3-03** | Active loop exited immediately if final `thread::sleep` overslept past 2.0s without counting crossed terminal grid deadlines. | Added `count_terminal_missed_deadlines_ns(deadline_baseline_ns, end_ns, iv_ns)` invoked at active-loop exit + unit test reproducing exact Round 3 case (`frame 236 @ 1,966,666,588 ns + 40 ms wake delay -> 4` missed deadlines; normal exit after frame 240 -> `0`). |
| **P1-R3-04** | Formal CI package-size assertions enforced `8 MiB` (`8,388,608 B`) / `6 MiB` (`6,291,456 B`) instead of frozen RFC decimal `8 MB` (`8,000,000 B`) / `6 MB` (`6,000,000 B`). | Updated `release-macos` gate to `<= 8_000_000` bytes and `release-windows` gate to `<= 6_000_000` bytes; aligned report consistently to decimal `MB` for frozen package thresholds. |
| **P2-R3-01** | `IdleSit` loop accepted premature `DeepSleep` transitions via `break`, skewing CPU vs elapsed time. | Configured `idle_sleep_seconds = 60.0` for the uninterrupted 1.2s `IdleSit` window and rejected any non-`IdleSit` tier with `Err(...)`, then switched to `0.5` before `DeepSleep` settling. |
| **P2-R3-02** | Report claimed Universal SHA-256 & UUID provenance across 5 files including `m5_alloc_budget_output.txt`. | Scoped Universal executable provenance strictly to the 4 live artifacts; documented `docs/m5_alloc_budget_output.txt` as a separate Cargo release-profile test transcript. |
| **P2-R3-03** | Thin Mach-O branch of `extract_macho_uuid_for_arch` checked `MH_MAGIC_64` without validating header `cputype == target_cpu`. | Added strict `read_u32_le(slice_off + 4)? != target_cpu` guard + unit test `macho_uuid_parser_enforces_cputype_on_thin_and_fat_inputs` testing positive and opposite-architecture thin & fat inputs. |
| **P2-R3-04** | Report omitted 3 of the 5 independent populations in `alloc_budget.rs` and wrote `0 Rust allocs` instead of `0 net Rust allocations` in Section 5. | Explicitly documented all 5 `alloc_budget.rs` workloads (with exact frame counts and BGRA export scope) and updated Section 5 to **`0` net Rust allocations / `0` net Rust bytes**. |

---

## 3. Automated Test Suite & Static Compliance Matrix (Exact Populations)

| Suite / Check | Exact Command | Executed Population | Result |
|---|---|---|---|
| Windows Manifest XPath Verification | Python ElementTree `asm3` XPath + first-token test against `pawcursor.manifest` | `PerMonitorV2` (pass), `PerMonitorV2, System` (pass), `System,PerMonitorV2` (fail), `PerMonitorV2Extra` (fail), Common Controls `6.0.0.0` (pass) | **PASS** |
| JS Frozen Lockfile & Typecheck | `pnpm install --frozen-lockfile && pnpm typecheck` | `pnpm@10.33.0`, full `tsconfig.json` | **PASS** |
| JS Reference Engine Regression | `pnpm test` (`node scripts/test-engine.mjs`) | 19/19 tests | **19/19 PASS** |
| Forbidden Private API / Dep Scan | `grep -rnE ... pawcursor-rs/crates pawcursor-rs/Cargo.toml` (non-comment code & manifests) | All crates + workspace manifest | **0 hits** |
| Rust Zero-Warning (macOS arm64) | `RUSTFLAGS="-Dwarnings" cargo check --workspace --all-targets` | All workspace crates, bins, tests, benches | **PASS (0 warnings)** |
| Rust Zero-Warning (macOS x86_64) | `RUSTFLAGS="-Dwarnings" cargo check --workspace --target x86_64-apple-darwin` | Full macOS x86_64 cross-check | **PASS (0 warnings)** |
| Rust Zero-Warning (Windows x64) | `RUSTFLAGS="-Dwarnings" cargo check --workspace --target x86_64-pc-windows-gnu` | Full Windows x64 GNU cross-check (`0` `muda`/`tray-icon`) | **PASS (0 warnings)** |
| `paw-app` Unit Tests | `cargo test -p paw-app` | 19/19 tests (incl. SHA-256 KATs, `arch` + Mach-O `LC_UUID` thin/fat `cputype` enforcement, multi-interval & terminal oversleep deadlines, tri-state session tally, exact tray volume checkmarks + macOS & Win32 `400..=403` command mappings, timeline, U2 layout) | **19/19 PASS** |
| `paw-audio` Unit + RT-Alloc Tests | `cargo test -p paw-audio` | 13/13 tests (`12` lib unit + `1` `rt_alloc_zero` integration) | **13/13 PASS** |
| `paw-core` Unit + Golden Tests | `cargo test -p paw-core` | 9/9 tests | **9/9 PASS** |
| `paw-platform` Unit Tests | `cargo test -p paw-platform` | 17/17 tests (incl. `sanitize_display_refresh_hz` 240/360/invalid, IOSurface FSM, CGImage pool, session/display-sleep policy) | **17/17 PASS** |
| `paw-render` Library + Visual Regression Tests | `cargo test -p paw-render --lib` | 5/5 tests (BGRA swizzle, dynamic frames, live ripple expansion, `P2-R2-01` clamped shadow reproduction, `P2-R2-02` translucent chest 2-pass SrcOver reproduction) | **5/5 PASS** |
| `paw-render` SDF Golden Parity | `cargo test -p paw-render --test sdf_golden_parity --release` | 8/8 tests locally (`0/536` critical flips, `0/15,517` full grid flips, 3 mutants killed, 0 clipped pixels; CI filters `qa_sheets` -> 7/7) | **8/8 PASS** |
| `paw-render` Allocation Budget | `cargo test -p paw-render --test alloc_budget --release -- --nocapture` | 1/1 test (full verbatim stderr+stdout saved in `docs/m5_alloc_budget_output.txt`) | **1/1 PASS** |
| Vendored `cpal 0.18.2` Unit Tests | `cargo test --manifest-path vendor/cpal-0.18.2/Cargo.toml --lib -- --skip test_record --skip test_play` | 19/19 passed; **3 hardware audio tests filtered out** (`test_play`, `test_record`, `test_record_output`) | **19/19 PASS (3 filtered)** |
| Vendored `cpal 0.18.2` Doc Tests | `cargo test --manifest-path vendor/cpal-0.18.2/Cargo.toml --doc` | 13/13 tests | **13/13 PASS** |
| **Total Local Automated Assertions** | — | **123 executed tests (3 hardware cpal tests filtered out)** | **123/123 PASS** |

### Complete 5-Population Breakdown of `alloc_budget.rs` (`P2-R3-04`, `docs/m5_alloc_budget_output.txt`)

`paw-render/tests/alloc_budget.rs` executes **five independent release-profile workloads** (separate Cargo test executable, not the Universal app binary):

1. **Controller Engine Allocation Check** (`240` steps, **no** BGRA export): `core = 0 allocs / 0 B`.
2. **Mixed-Species SDF Allocation Check** (`60` poses, **no** BGRA export): `sdf = 0 allocs / 0 B`.
3. **Isolated Stage-Timing Loop** (`100` repetitions at fixed `Run` phase `0.25`, `192×192 @ 2.0x`, **no** BGRA export):
   - `populate = 40.3 µs`, `union_contours = 16.7 µs`, `rim_spans = 25.0 µs` (`82.0 µs` total SDF)
   - `full_black_cat = 223.2 µs` (**−42.31%** vs M3 isolated `386.9 µs`)
   - `full_orange_tabby = 516.9 µs` (**−14.14%** vs M3 isolated `602.0 µs`)
4. **Cat & Standard Yarn Per-Frame Allocation Check** (`60` varying frames each at `192×192 @ 2.0x`, **including** `write_premultiplied_bgra_strided` BGRA export):
   - `black-cat`: avg **`91.6 allocs/f`**, max **`95`** (avg `132.2 KiB/f`, max `154.7 KiB/f`, `max_single = 20,480 B`) — **−58.23%** avg vs M5 Round 1 isolated (`219.3`) and **−60.91%** max vs M3 isolated (`243`)
   - `orange-tabby`: avg **`414.0 allocs/f`**, max **`470`** (avg `353.2 KiB/f`, max `431.3 KiB/f`, `max_single = 40,960 B`) — **−25.08%** avg vs M5 Round 1 isolated (`552.6`) and **−27.47%** max vs M3 isolated (`648`)
   - `yarn`: avg `142.1 allocs/f`, max `143` (avg `199.1 KiB/f`, max `209.2 KiB/f`)
5. **Giant `1152×1152` Yarn Allocation Check** (`8` iterations, **no** BGRA export): `giant_1152_max = 40,960 B`.

*Visual parity note*: Golden parity (`0/15,517` occlusion flips) plus the two targeted visual regression tests (`P2-R2-01` clamped shadow & `P2-R2-02` translucent chest) verify occlusion, geometry, clipping, and specific compositing invariants; they do not claim exhaustive pixel-byte identity across all frames against pre-batching renders.

---

## 4. Empirical Hardware Benchmarks on Delivered Universal `PawCursor.app` (100% Verbatim)

### 4.1 Isolated Pure-Raster Micro-Benchmarks (`docs/m5_perf_results.json`)

| Label | Species | Logical (`scale`) | Frames | `p50_us` | `p95_us` | `p99_us` | `mean_us` | `avg_allocs_per_frame` | `avg_kib_per_frame` | `max_single_alloc_bytes` | RFC F5 (`<= 600 µs` P95) |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `black_cat_default_192` | `black-cat` | `192` (`2.0x`, `1.0x`) | `240` | `304.666` | `361.875` | `448.25` | `294.3993` | `91.44166666666666` | `131.6103759765625` | `20480` | **PASS** |
| `orange_tabby_default_192` | `orange-tabby` | `192` (`2.0x`, `1.0x`) | `240` | `476.5` | `551.5` | `633.417` | `474.4599333333335` | `412.875` | `351.33778076171876` | `40960` | **PASS** |
| `orange_tabby_giant_576` | `orange-tabby` | `576` (`2.0x`, `2.5x`) | `120` | `1159.292` | `1313.542` | `1358.417` | `1158.4072666666664` | `416.8` | `364.9937255859375` | `40960` | *N/A (576 giant tier)* |

### 4.2 Isolated-Process Live Presenter Suites (`docs/m5_perf_results.json`)

> **Workload & Methodology Disclosure**:
> - Each presenter (`cgimage` production default; `iosurface` opt-in) executes in a **fresh isolated child process** (`--m5-bench-child=<kind>`, `black-cat`, `192×192 @ 2.0x`, `120 Hz` phase-locked deadline pacing, **no preferences window**; live `orange-tabby` presentation is not part of this presenter suite).
> - Controlled benchmark configuration: `sound_enabled = false`, `show_pointer_dot = false`, and synthetic injected pointer stream (`poll_live_os_cursor = false`, so periodic `CGWindowListCopyWindowInfo` lock polling is inactive). Full production-loop profiling with live HID, audio, and OS lock polling remains to be characterized separately.
> - `synthetic_inject_to_present_*_ms` measures synthetic event injection to `pet_win.present()` return — it is **NOT** genuine OS HID event-occurrence latency (which remains `PENDING`).
> - `pixel_export_submitted` and `present_api_submitted` come directly from `PresentTimingUs` on `PresentOutcome::Submitted` frames only. Whole-process CPU (`cpu_ms_per_sec`) comes from `getrusage(RUSAGE_SELF)` without inferring CPU breakdown from wall-clock sums.

| Metric (Raw JSON Field) | `cgimage` (`is_production_default: true`) | `iosurface` (`is_production_default: false`) | Comparison vs M0 / RFC F5 |
|---|---:|---:|---|
| `active_chase.attempted_frames` / `submitted_frames` / `expected_frames_at_refresh` | `240` / `240` / `240` | `240` / `240` / `240` | `100%` submission on both presenters |
| `active_chase.attempted_skip_ratio` / `missed_refresh_deadlines` | `0.0` / `0` | `0.0` / `0` | Multi-interval + terminal oversleep accounting (`P1-R3-03`) |
| `active_chase.elapsed_secs` / `measured_hz` | `2.001404583` / `119.91578416406576` | `2.001511583` / `119.90937351472724` | Phase-locked 120 Hz pacing |
| `active_chase.cpu_ms_per_sec` | `147.9740790620544` | `101.70463250324342` | **−21.00% / −45.70%** vs M0 `187.3 ms/s`; **FAIL** vs RFC F5 `<= 50 ms/s` (`2.96×` / `2.03×`) |
| `active_chase.raster` (`p50` / `p95` / `p99` / `mean` µs) | `336.75` / **`464.209`** / `504.37500000000006` / `349.6789791666667` | `384.916` / **`434.291`** / `460.0` / `383.2150874999999` | **PASS** vs RFC F5 `<= 600 µs` P95 (both presenters) |
| `active_chase.pixel_export_submitted` (`p50` / `p95` / `p99` / `mean` µs) | `10.959` / `15.334` / `20.875` / `11.840983333333323` | `17.959` / `26.167` / `53.5` / `19.28837083333334` | Submitted-only `PresentTimingUs.pixel_export_us` |
| `active_chase.present_api_submitted` (`p50` / `p95` / `p99` / `mean` µs) | `487.458` / `749.375` / `991.542` / `538.5225666666666` | `47.375` / `329.959` / `442.542` / `79.56945833333334` | Submitted-only `PresentTimingUs.present_api_us` |
| `active_chase.synthetic_inject_to_present_*_ms` (`p50` / `p95` / `p99` / `mean` ms) | `1.156916618347168` / `1.613333225250244` / `4.562208294868469` / `1.1968199546138447` | `0.6862082481384277` / `1.4664167165756226` / `3.844458222389221` / `0.8216461832324663` | Synthetic harness only (genuine OS HID latency `PENDING`) |
| `active_chase.initial` / `peak` / `final_phys_footprint_mib` | `18.110198974609375` / `19.28211975097656` / `18.68836975097656` | `17.407119750976562` / `18.141517639160156` / `18.094642639160156` | **−94.74% / −94.91%** vs M0 `355.46 MiB`; **PASS `<= 25 MiB`** (sampled 2s workload) |
| `idle_sit` (`sub` / `elapsed` / `hz` / `cpu` / `fp`) | `24` / `1.20202825` / `19.966252873008603` / `25.141672003133085` / `18.82899475097656` | `24` / `1.202010667` / `19.96654493915569` / `14.642132955380886` / `18.235267639160156` | **−86.58% / −92.18%** CPU vs M0 State D (uninterrupted `IdleSit` strictly asserted, `P2-R3-01`) |
| `deep_sleep` (`sub` / `elapsed` / `hz` / `cpu` / `fp`) | `15` / `1.252014084` / `11.980695897666914` / `17.37600261691622` / `18.78211975097656` | `15` / `1.252015375` / `11.980683543922131` / `8.011083729702587` / `18.141517639160156` | **−90.72% / −95.72%** CPU vs M0 State D (`DeepSleep` strictly asserted) |
| `stopped_paused` (`sub` / `elapsed` / `hz` / `cpu` / `fp`) | `0` / `0.816854833` / `0.0` / `3.2062000421561296` / `18.21961975097656` | `0` / `0.821072083` / `0.0` / `2.8194844861142494` / `16.454017639160156` | **0** frames submitted; **−98.29% / −98.49%** CPU vs M0 (`Stopped` strictly asserted) |
| `giant_576_peak` (`logical_px` / `physical_px` / `scale_factor_used` / `submitted_at_576` / `pool_rebuilds_at_576`) | `576` / `1152` / `2.0` / `8` / `1` | `576` / `1152` / `2.0` / `8` / `1` | Entered `Active` before 576 phase; forced `>= 1152²` + genuine `576→576` rebuild (`P1-R2-01`) |
| `giant_576_peak` (`active_pool_mib_at_576` / `simultaneous_peak_pool_mib_at_576`) | `10.125` / `11.125` | `15.1875` / `30.375` | `cgimage` 2 giant slots (`10.125`) + 1 prior-tier slot (`1.0`); `iosurface` exact 3 active (`15.1875`) / 6 simultaneous dual-pool (`30.375`) |
| `giant_576_peak` (`scale_576_peak` / `pre_pause` -> `after_idle_release_phys_footprint_mib`) | `48.65716552734375` / `48.65716552734375` -> `43.57904052734375` | `54.95404052734375` / `39.76654052734375` -> `24.516517639160156` | True `Active -> Stopped` Pause release: **−5.078125 MiB** (`cgimage`) & **−15.250023 MiB** from pre-pause / **−30.437523 MiB** from dual-pool peak (`iosurface`) |
| `giant_576_peak` (`post_pause_visible` / `post_pause_active_pool_mib`) | `false` / `0.0` | `false` / `0.0` | Window hidden and active backing pool verified strictly `0 B` after Pause |

#### Periodic `active_chase.periodic_phys_footprint_mib` Series (14 samples every 20 frames across 2.0s; rounded to 4 decimals below, exact raw floats in `docs/m5_perf_results.json`)

- **`cgimage`**: `[18.1102, 18.2977, 18.3133, 18.6259, 18.6259, 18.6571, 19.2821, 18.6727, 18.6727, 18.6727, 18.6884, 18.6884, 18.6884, 18.6884]` MiB (plateaus around `18.69 MiB` over the final 4 samples; 24-hour stability remains `PENDING`).
- **`iosurface`**: `[17.4071, 17.6727, 17.7040, 18.0165, 18.0321, 18.0321, 18.0946, 18.0790, 18.0790, 18.1415, 18.1259, 18.0946, 18.0946, 18.0946]` MiB (plateaus around `18.09 MiB` over the final 3 samples; 24-hour stability remains `PENDING`).

### 4.3 Production-Path Live Smoke Verification (`docs/m5_smoke_results.json`)

> **Methodology Distinction**: `--m4-smoke-secs=2.0` runs a short `~0.45s` per-iteration sleep-paced active phase (without the accumulated deadline tracking of `--m5-bench`) interleaved with live CoreAudio opens/teardown (`78.60005288604559 Hz` in approved M4 Round 15; `79.43872866364565 Hz` in this M5 Round 4 smoke run), distinct from the dedicated 2.0s phase-locked `--m5-bench` harness (`119.92 / 119.91 Hz`).

| Raw Field (`docs/m5_smoke_results.json`) | Exact Value | Notes |
|---|---:|---|
| `presenter_default` / `display_refresh_hz` / `hotkeys_registered` | `cgimage` / `120` / `3` | Production default presenter |
| `cross_process_single_instance_blocked` / `tray_initialized` | `true` / `true` | Real separate child-process `flock` check |
| `audio_lazy_at_start` / `audio_device_watcher_registered` | `true` / `true` | Lazy CoreAudio open + HAL listener |
| `audio_open_attempts` / `audio_open_successes` / `audio_open_failures` | `4` / `4` / `0` | Phase opens: A=`2`, BC=`1`, D=`0`, E=`1` |
| `audio_silence_drops` / `audio_device_change_drops` (`delta`) / `audio_suspend_drops` (`delta`) | `1` / `1` (`1`) / `1` (`1`) | `audio_xrun_notifications = 0`, `audio_auto_reroutes = 0`, `audio_dropped_on_pause = true` |
| `active_submitted_frames` / `active_elapsed_secs` / `measured_active_hz` | `36` / `0.453179458` / `79.43872866364565` | Compare approved M4 smoke `78.60005288604559 Hz` |
| `idle_sit_submitted_frames` / `idle_sit_elapsed_secs` / `measured_idle_sit_hz` | `11` / `0.570727` / `19.273663240042964` | Target `20 Hz` |
| `deep_sleep_submitted_frames` / `deep_sleep_elapsed_secs` / `measured_deep_sleep_hz` | `8` / `0.678179917` / `11.796279717908543` | Target `12 Hz` |
| `stopped_submitted_frames` / `live_resize_allocated_ripple_buf_w` / `display_epoch_final` | `0` / `402` / `2` | `>= 380` live resize ripple allocation |
| `click_through_all_4_visible` / `click_through_session_lock_state` / `click_through_session_screen_locked` | `true` / `locked` / `true` | Tri-state CoreGraphics session query reported `locked` (`P1-R3-02`) |
| `click_through_hit_underneath` / `click_through_other_window_above` / `attempted` / `intercepted` | `0` / `25` / `25` / `0` | Raw unoccluded `belowWindow=0` probe (`25` points hit an unspecified higher window whose owner/level was not inspected by the hit-test call; `0` intercepted by overlays); affirmative unlocked `belowWindow=0` (`click_through_session_lock_state == "unlocked"`) re-run on final binary remains `PENDING` |
| `click_through_below_lock_ceiling_hit_underneath` / `below_lock_ceiling_intercepted` | `25` / `0` | Live WindowServer probe strictly below sentinel ceiling `NSWindow` at level `35`, traversing all 4 visible overlays (`levels 25, 25, 26, 27`) and hitting receiver (`level 24`) `25/25` with `0` intercepted |
| `u2_prefs_opened_and_released` / `phys_footprint_mib` | `true` / `38.36035919189453` | Post-U2 full stack footprint (**−89.21%** vs M0 `355.46 MiB`; within `<= 40 MiB` cap) |

### 4.4 U2 Native AppKit Preferences 30-Cycle Leak Bench & `/usr/bin/leaks` Audit (`P1-R3-02`)

Both `MacPrefsWindow` (`prefs_macos.rs`) and `MacOverlayWindow` (`paw-platform/src/macos/mod.rs`) set the documented public AppKit API `setAnimationBehavior(NSWindowAnimationBehavior::None)` (macOS 10.7+), and `--u2-leak-bench` exercises production `activate_app = true` while preserving tri-state CoreGraphics session counts (`locked / unlocked / unavailable`). Because this final binary run occurred while macOS reported `locked` across all 32 observations (`all_samples_confirmed_unlocked: false`), affirmative unlocked-desktop U2 leak verification (`all_samples_confirmed_unlocked == true`, `0` locked and `0` unavailable observations) on the final binary is explicitly retained as **`PENDING`** in Section 6.

| Metric | Standalone (`docs/m5_u2_leak_results.json`) | Instrumented (`docs/m5_u2_leaks_audit.txt`, `MallocStackLogging=lite`) |
|---|---:|---:|
| `total_cycles` (`warmup` + `measured`) | `30` (`10` + `20`) | `30` (`10` + `20`) |
| `activate_app_used` | `true` | `true` |
| `session_state_before` -> `session_state_after` | `locked` -> `locked` | `locked` -> `locked` |
| `session_locked_samples` / `unlocked` / `unavailable` | `32` / `0` / `0` | `32` / `0` / `0` |
| `all_samples_confirmed_unlocked` | `false` | `false` |
| `control_change_events_total` / `exercised_real_controls` / `exercised_user_perform_close` | `105` / `true` / `true` | `105` / `true` / `true` |
| `baseline_mib` / `after_cycle_1_mib` | `8.250663757324219` / `23.92279052734375` | `13.672538757324219` / `42.42279052734375` |
| `after_warmup_mib` / `final_after_close_mib` | `27.235313415527344` / `27.235313415527344` | `45.454063415527344` / `92.87600708007812` |
| `steady_delta_mib` / `steady_kib_per_cycle` | **`0.0`** (`0.0 KiB`) / **`0.0`** | `47.42194366455078` / `2428.003515625` *(MSL table pages counted in footprint; line 1 warning)* |
| `delta_from_baseline_mib` | `18.984649658203125` | `79.2034683227539` |
| `steady_net_rust_allocs` / `steady_net_rust_bytes` / `live_prefs_handlers_after_close` | **`0`** / **`0`** / **`0`** | **`0`** / **`0`** / **`0`** |
| `passed` | **`true`** | `false` *(disclosed: MSL stack-logging tables inflate `phys_footprint`)* |

- **`/usr/bin/leaks --atExit` Audit (`docs/m5_u2_leaks_audit.txt`)**: Process `PawCursor [24994]` (`2026-12-27 14:27:03.073 +0800`, `arm64` UUID `B0B8C35A-7259-369A-BC42-727D73A77F5D` at lines 8 and 524) reported `37,182` malloced nodes (`8,595 KB`) and `294` leaks (`19,312` bytes), **100% (`277 + 17 = 294`, three `NSXPCConnection` cycles of `139 + 138 + 17`)** inside Apple `com.apple.AppIntents` (`-[LNProcessInstanceRegistryClient makeXPCConnection]` / `LNDaemonApplicationInterface`). Zero occurrences of `PawCursor`, `PawPrefs`, `MacPrefs`, `NSWindow`, `NSImage`, or `CGImage` appear in the leak trees. Standard macOS non-debuggable readonly inspection limitation applies to ad-hoc signed executables.

---

## 5. Frozen RFC v2.1 Clause F5 Compliance Matrix (Exact Verbatim Thresholds)

| RFC F5 Dimension | Frozen RFC v2.1 Requirement (`docs/PURE_RUST_ARCHITECTURE_RFC.md` §2 F5) | M5 Round 4 Measured Evidence | Formal Disposition |
|---|---|---|---|
| **Process Private Memory (no prefs window)** | Target `<= 25 MiB`, initial ceiling `<= 40 MiB` (macOS `vmmap`/VM Tracker; Windows Private Bytes) | `cgimage` final `18.69 MiB` (`peak 19.28`); `iosurface` final `18.09 MiB` (`peak 18.14`) via `phys_footprint` on 2s active workload; post-U2 smoke `38.36 MiB` | **PROVISIONAL LOCAL PASS** (2s sampled macOS `phys_footprint`; separate `vmmap` private/shared split, Windows Private Bytes & 24h soak **`PENDING`**) |
| **Shared Surface / WindowServer / Peak Memory** | Recorded separately and disclosed in report (incl. 576-tier pool-rebuild dual peak; never hide shared/GPU growth) | 576×576 (`1152² @ 2x`) pool telemetry recorded (`cgimage`: `10.125 / 11.125 MiB`, `peak fp 48.66 MiB -> 43.58 MiB`; `iosurface`: `15.1875 / 30.375 MiB`, `peak fp 54.95 MiB -> 24.52 MiB`, `post_pool = 0.0`) | **PARTIAL / PENDING** (pool telemetry & Pause release verified; distinct WindowServer & DWM memory deltas remain **`PENDING`**) |
| **Default-Size Raster P95** | `<= 0.6 ms` (`600 µs`) | `black-cat` micro `361.88 µs`, `orange-tabby` micro `551.50 µs`, `cgimage` live `black-cat` `464.21 µs`, `iosurface` live `black-cat` `434.29 µs` | **PASS** (4 measured default-size workloads; live `orange-tabby` presentation & Windows **`PENDING`**) |
| **Whole-Process Active CPU** | Average `<= 50 CPU ms/s` (`<= 0.417 ms/frame` @ 120 Hz) | `cgimage`: `147.9741 ms/s` (`2.96×`); `iosurface`: `101.7046 ms/s` (`2.03×`) on controlled no-audio/no-lock-poll workload | **FAIL (UNMET — Requires Optimization or Authorized RFC F5 Amendment)** |
| **Single-Frame Present API Wall-Clock** | Measured independently from CPU raster (Windows ULW `1.2 ms` investigation line) | Separated `pixel_export_submitted` (`15.33 / 26.17 µs` P95) & `present_api_submitted` (`749.38 / 329.96 µs` P95) | **PASS (macOS)**; Windows ULW/ULWIndirect **`PENDING`** |
| **Input Latency (Software + Optical)** | Original **OS event timestamp -> app pixel submission** P50/P95/P99 & drop rate (explicitly NO unconditional `< 8.3 ms` promise); optical E2E target `P95 <= 25 ms` | Synthetic harness only (`1.61 / 1.47 ms` P95); `attempted_skip_ratio` `0.0 / 0.0`, `missed_refresh_deadlines` `0 / 0` | **PENDING** (genuine OS HID timestamping + optical E2E measurement not yet executed) |
| **Tiered Refresh Rate** | Pause/Lock/Sleep `0 Hz`; DeepSleep `10–15 Hz`; IdleSit `15–30 Hz`; Active display-matched (Instruments Energy Log / Windows WPA) | Local harness verified `119.92 / 119.91 Hz` Active, `19.97 / 19.97 Hz` uninterrupted IdleSit, `11.98 / 11.98 Hz` DeepSleep, `0.0 Hz` (`0` frames) Stopped | **PROVISIONAL LOCAL PASS** (Instruments Energy Log, Windows WPA, and physical `>120 Hz` displays **`PENDING`**) |
| **Click-Through & 24h Stability** | `0` click-through failures; 24h soak with **zero leaks, zero ghost strikes, and zero unintended audio silence** (incl. sleep/wake, hot-plug, Bluetooth switch, lock, remote desktop) | Local smoke `25/25` below lock ceiling (`0` intercepted); 30-cycle locked-session U2 `0.0000 MiB` (`0` net Rust allocations / `0` net Rust bytes, `0` surviving ObjC handlers); 2s active plateau | **PENDING** (affirmative unlocked `belowWindow=0` re-run, affirmative unlocked U2 re-run, 24h soak, sleep/wake, hot-plug, Bluetooth & remote-session tests) |
| **Final Package Weight** | Post-signing & post-notarization actual weight: macOS Universal `<= 8 MB (8,000,000 B)`, Windows x64 `<= 6 MB (6,000,000 B)` (real CI artifacts) | Local ad-hoc macOS `.app = 4,460,222 B (4.460222 MB / 4.2536 MiB)`, ZIP `2,310,453 B (2.310453 MB / 2.2034 MiB)`; Windows PE unbuilt locally | **PENDING** (provisional ad-hoc macOS `<= 8 MB`; formal signed/notarized CI macOS & Windows artifacts **`PENDING`**) |

---

## 6. Complete Outstanding Release, Hardware & Deferred Scope Register

Formal M5 exit and public Release sign-off under RFC §3 remain **`BLOCKED`** pending closure of the following tracked items (none claimed closed by local macOS execution):

1. **Frozen RFC F5 Active 120 Hz CPU Budget (`<= 50 ms/s`)**: Unmet (`147.97 ms/s` `cgimage`, `101.70 ms/s` `iosurface`, controlled workload without audio/pointer-dot/OS-lock-poll); requires either further profiling/optimization, GPU/Metal offscreen rendering outside RFC F2, or a separately authorized formal RFC F5 amendment.
2. **Genuine OS-Timestamp Software Latency & Optical E2E (`P95 <= 25 ms`)**: Real OS HID event-occurrence timestamp -> app pixel submission (`P50/P95/P99` + drop rate) and high-speed optical glass measurement on 60 Hz and 120 Hz+ monitors.
3. **Distinct Shared-Surface & Compositor Overhead Measurements**: Independent `WindowServer` (macOS VM Tracker / `vmmap` private vs shared + CPU) and `DWM` (Windows Private Bytes + DWM CPU/memory) measurements across default and `576×576` giant workloads.
4. **Physical macOS Hardware & Interactive Session Matrix**:
   - **Affirmatively unlocked U2 leak bench (`--u2-leak-bench --cycles=20`, `activate_app_used == true`, `all_samples_confirmed_unlocked == true`, i.e. `0` locked and `0` unavailable samples)** and **unobstructed affirmatively unlocked `belowWindow=0` `25/25` click-through re-run (`click_through_session_lock_state == "unlocked"`)** on the exact final delivered binary.
   - Physical multi-display migration, physical external Display P3 verification, physical `>120 Hz` monitor validation (144/165/240/360 Hz), physical CoreAudio Bluetooth/USB endpoint hot-unplug, live desktop lock/unlock & sleep/wake transitions, remote-session (Screen Sharing / Fast User Switching) handling, live unlocked AppKit nested tracking loop verification, Instruments Energy Log audit, final `IOSurface` vs `CGImage` hardware promotion decision, and 24-hour stability soak (zero leaks, zero ghost strikes, zero unintended audio silence).
5. **Physical Windows 10/11 Runtime & Hosted CI Verification**:
   - Hosted GitHub Actions execution of `.github/workflows/ci-release.yml` (`reference-js`, `macos-validate`, `windows-validate`), verifying MSVC build, `mt.exe` canonical `asm3` `PerMonitorV2` + `Common-Controls 6.0.0.0` XML DOM check, `dumpbin.exe /IMPORTS` (`0` `uxtheme.dll`) & `/HEADERS` (`Windows GUI`), and clean hosted `pnpm install --frozen-lockfile`.
   - Physical Windows 10/11 hardware verification: manifested PMv2 startup, Common Controls v6 visuals, `WM_DPICHANGED`, `IsDialogMessageW`, `TaskbarCreated` Explorer restart, WTS lock-state / RDP remote-session / `GUID_SESSION_DISPLAY_STATUS` sleep-wake runtime, WASAPI COM `CoTaskMemFree` & failed-detach runtime, 20-cycle Win32 U2 leak bench, Windows WPA energy audit, and `--m1-bench` / `--m3-bench` on Windows (incl. ULW `1.2 ms` line).
6. **Protected Formal Dual-Platform Signed Release Execution**: Configuring actual GitHub `release` environment protection rules & reviewers, then running `release-macos` (Apple Developer ID P12 + Notarytool + Stapler + `spctl` + post-staple `<= 8,000,000 B` measurements & `.sha256`) and `release-windows` (Authenticode signing + timestamping + final-PE `mt.exe`/`dumpbin.exe`/`<= 6,000,000 B` validation & `.sha256`).
7. **Retained M4 UI/UX Polish Items (`P2-M5-08`)**:
   - `P2-09`: Modal tray-menu polling during open macOS `NSMenu` tracking loops.
   - Collapsible Behavior Tuning section in U2 Preferences.
   - Win32 top-header upper-right language toggle placement alignment with macOS U2 layout.
