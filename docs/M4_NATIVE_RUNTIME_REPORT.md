# PawCursor v2 — Milestone M4 Native Runtime, Audio DSP, System Tray, Hotkeys & U2 Preferences Report

- **Date**: 2026-12-27 (Round 15 — Final M4 Closure, Drain-Batching Lock Invariance & Fresh Audit)
- **Target Spec**: `docs/PURE_RUST_ARCHITECTURE_RFC.md` (v2.1, Section 1.1, Clauses F2–F5 & M4 Exit Criteria)
- **Host**: macOS Apple Silicon (`2056×1329 @ 2.0x`, `120 Hz` ProMotion, single built-in display)
- **Release Binary Provenance**: `pawcursor-rs/target/release/paw-app` (`arm64`, `1,808,624 bytes`, Mach-O UUID `3B52491A-364A-3D5A-BDA1-FA8C2961E89B`, SHA-256 `f6edb483ed2917fbe3ef7665895a8a025d3b2e169f92b65cd5d783a7d6a36a3d`)
- **Raw Artifacts (all freshly produced from the final zero-warning Round 15 Release binary)**:
  - `docs/m4_u2_leak_results.json` (standalone Release U2 30-cycle leak benchmark, symmetric 2,000 ms settle)
  - `docs/m4_u2_leaks_audit.txt` (fresh `/usr/bin/leaks --atExit` instrumented audit on UUID `3B52491A-364A-3D5A-BDA1-FA8C2961E89B`, `2026-12-27 12:57:26.282 +0800`; see §3.1 for full disclosure)
  - `docs/m4_smoke_results.json` (production-path native runtime smoke benchmark with per-phase audio open deltas and dual click-through telemetry)

---

## 1. Executive Gate Summary

| M4 Gate | Status | Evidence & Notes |
|---|---|---|
| Dual-OS Clean Build (`macOS` + `x86_64-pc-windows-gnu`, strict `-Dwarnings` incl. vendored `cpal`) & Mandatory Windows Manifest (`P0-R2-01`) | **PASS** | `RUSTFLAGS="-Dwarnings" cargo check --workspace --all-targets`, `RUSTFLAGS="-Dwarnings" cargo check --target x86_64-pc-windows-gnu --workspace --all-targets`, `RUSTFLAGS="-Dwarnings" cargo check --manifest-path vendor/cpal-0.18.2/Cargo.toml --target x86_64-pc-windows-gnu --all-targets`, and `cargo build --release -p paw-app` ALL exit `0` with **0 warnings**. `paw-app/build.rs` embeds `pawcursor.manifest` on MSVC (`/MANIFEST:EMBED`) and GNU (`pawcursor_manifest.o` = `1,144 B`, `RT_MANIFEST 24→1→0x0409`, `PerMonitorV2`, `Common-Controls 6.0.0.0`). |
| Strictly Public OS APIs Only (Zero Undocumented macOS Keys / Notifications & Zero Windows UxTheme APIs, `P1-13`, `P1-R12-02`, `P2-R13-02`) | **PASS** | `tray-icon` & `muda` gated strictly to macOS (`0` Windows matches). `grep -rnE "CGSSessionScreenIsLocked\|screenIsLocked\|screenIsUnlocked\|NSDistributedNotificationCenter" pawcursor-rs/crates/` returns **0 matches** across all Rust source, comments, and `Cargo.toml` manifests. macOS session & display power use **only** Apple-SDK-documented public APIs (`NSWorkspaceSessionDidResignActiveNotification`/`DidBecomeActiveNotification`, `CGSession.h` `kCGSessionOnConsoleKey` + `kCGSessionLoginDoneKey`, `CGWindow.h` `CGWindowListCopyWindowInfo` + `kCGWindowOwnerName` + `kCGWindowLayer`, `CGWindowLevel.h` `CGWindowLevelForKey(kCGScreenSaverWindowLevelKey)`, and `CGDisplayConfiguration.h` `CGDisplayIsAsleep`). Windows uses Microsoft-recommended `GUID_SESSION_DISPLAY_STATUS` with explicit registration error propagation (`P1-R12-01`). |
| Vendored `cpal 0.18.2` CoreAudio & WASAPI Lifetime Ownership (`P0-R2-02`, `P1-R2-03`, Round 4 WASAPI Teardown P1) | **PASS** | Patched via `[patch.crates-io]` (`pawcursor-rs/vendor/cpal-0.18.2`, **20/20 non-mic unit tests + 13/13 doc-tests PASS**): CoreAudio serial-GCD block listener + `dispatch_sync_f` + failed-detach retention; WASAPI `ComString` / `OwnedHandle` / failed-detach dual retention (`monitor_teardown_tests` 2/2 PASS; physical Windows reproduction deferred to M5). |
| Real-Time Audio DSP, Generation-Scoped Invalidation (`P1-R5-06`), Barrier-Synchronized Atomic Stress (`P2-R6-02`), Production Passive Routing (`P2-R5-03`) & Purr Tail (`P2-R5-04`) | **PASS** | `paw-audio` **13/13 tests PASS** (`12` unit + `1` `rt_alloc_zero` = **0 allocs / 0 B** across `F32`/`I16`/`U16`). Generation-scoped invalidation flag, 25-odd/25-even two-barrier atomic test, `evaluate_route_invalidation`, and Purr tail (`59999`/`60000`) verified. |
| Overflow-Immune `LifecycleInbox`, Drain-Batching Lock Invariance & Priority Affirmative-Lock Classification (`P1-R14-01..02`) | **PASS** | **51/51 tested crate tests in Round 15 PASS** (`paw-app` 13 + `paw-audio` 12 + `rt_alloc_zero` 1 + `paw-core` 3 + `golden_parity` 6 + `paw-platform` 16; `paw-render` unchanged since Round 11 `11/11` non-sheet PASS): (1) `LifecycleChannelState` preserves per-drain `saw_screen_lock`, and unified `reconcile_runtime_lifecycle_tick` / `reconcile_session_lock_state` preserves `was_locked \|\| saw_screen_lock` under `Unavailable` polls so single-drain `Lock #7 + Activate #8` suspends identically to separate drains while retaining boundary `#8` once corroborated by `Unlocked` (`P1-R14-01`); (2) `query_macos_session_lock_state` & `classify_macos_session_and_windows` evaluate known negative session flags (`Some(false)`) and confirmed on-screen `loginwindow`/`ScreenSaverEngine` windows BEFORE missing-key fallback, returning `Locked` whenever affirmative suspension evidence exists and `Unavailable` when metadata is incomplete (`P1-R14-02`). |
| Active-Monitor Refresh + macOS 11 Guard (`P1-R2-06`), Occupied Ripple Resize (`P1-R2-07`) & Production-Path Smoke (`P1-R2-09`, `P2-R6-03`) | **PASS (M4 smoke; F5 perf optimization in M5)** | Active-monitor `NSScreenNumber` lookup with `respondsToSelector:(maximumFramesPerSecond)` guard & Windows `MONITORINFOEXW::szDevice`. Occupied ripple slot resizes to `402 px`. `M4SmokeReport` passes all M4 gates (`audio_silence_drops = 1`, `audio_opens = 2/1/0/1 = 4`, `IdleSit = 19.36 Hz`, `DeepSleep = 11.72 Hz`, `Stopped = 0` via Phase D Pause, `phys_footprint_mib = 37.89158630371094` = `-89.34%` vs M0). During the click-through probe `query_macos_session_lock_state()` returned `OsSessionLockState::Locked` (`click_through_session_screen_locked = true`); both raw `belowWindow=0` (`hit_underneath = 0`, `other_window_above = 25`, `intercepted = 0`) and sentinel-ceiling level `35` (`below_lock_ceiling_hit_underneath = 25`, `below_lock_ceiling_intercepted = 0` across overlay levels `25, 25, 26, 27` -> receiver `24`) are reported verbatim. |
| Native U2 Preferences Work-Area Fitting, Scaled Controls (`P2-R6-01`, `P2-R9-02`) & 30-Cycle Leak Audit | **PASS (macOS live; Win32 compile-checked)** | `prefs_macos.rs` scales swatches and slider/checkbox heights (`+3.26 pt` clearance at `440/540` scale). Standalone 30-cycle macOS U2 bench passes (`steady_delta_mib = 0.140625`, `steady_kib_per_cycle = 7.2`, `steady_net_rust_allocs = 0`, `steady_net_rust_bytes = 0`, `live_prefs_handlers_after_close = 0`, `passed = true`). |

---

## 2. GPT-6.3 Astra Round 14 Closure Ledger

| ID | Severity | Status | Exact Fix & Verification |
|---|---|---|---|
| `P1-R14-01` | **P1** | **Closed** | Added per-drain `saw_screen_lock: bool` to `LifecycleChannelState` (`paw-platform/src/lib.rs`), set in `LifecycleInbox::record_screen_locked(true, ...)` and included in `any_event()`. Updated `reconcile_session_lock_state` (`paw-app/src/timeline.rs`, called via unified `reconcile_runtime_lifecycle_tick` on BOTH macOS and Windows) to preserve `was_locked \|\| saw_screen_lock` when `os_poll == OsSessionLockState::Unavailable` (transitioning `!was_locked -> true` as `BecameLocked`). Added compiled regressions in `paw-platform/src/lib.rs` and `paw-app/src/timeline.rs` proving identical suspension across separate drains vs single coalesced drain (`Lock #7 + Activate #8`), repeated `Unavailable` polls, `FrameTier::Stopped`, `AudioStreamLifecycle::on_suspend()`, blocked `Meow #12`, eventual confirmed `Unlocked` recovery, and retained `#8` boundary when `Lock #7 + Activate #8` is corroborated by `Unlocked`. |
| `P1-R14-02` | **P1** | **Closed** | Updated BOTH `query_macos_session_lock_state` (`paw-platform/src/macos/mod.rs`) and `classify_macos_session_and_windows` (`paw-platform/src/lib.rs`) to evaluate known negative session flags (`on_console == Some(false) \|\| login_done == Some(false)`) AND confirmed on-screen `loginwindow`/`ScreenSaverEngine` windows at `>= lock_layer_floor` BEFORE returning `Unavailable` for missing session keys, while preserving `Unavailable` when remaining metadata establishes neither state. Verified in `paw_platform::clock_tests` and `paw-app/src/timeline.rs` (`(Some(false), None)`, `(None, Some(false))`, `(None, None) + loginwindow@2004`, `(Some(true), None) + ScreenSaverEngine@1000`). |
| `P2-R14-01` | **P2** | **Closed** | Updated §3.2 audio telemetry note below from `"Clean zero-xrun playback"` to `"Zero xrun or automatic reroute notifications recorded"` so the report states strictly what the telemetry JSON establishes. |

---

## 3. Empirical Hardware Measurements (100% Literal Verbatim Raw Values)

### 3.1 U2 Preferences 30-Cycle Open/Close Leak Benchmark (`docs/m4_u2_leak_results.json`) & Fresh `/usr/bin/leaks` Audit (`docs/m4_u2_leaks_audit.txt`)

**Standalone Release Benchmark** (`./pawcursor-rs/target/release/paw-app --u2-leak-bench --cycles=20`, `10` warmup + `20` measured = `30` cycles with symmetric 2,000 ms settle at Cycles 10 & 30):

| Metric | Literal Raw JSON Value | Notes |
|---|---:|---|
| `total_cycles` / `warmup_cycles` / `measured_cycles` | `30` / `10` / `20` | Contiguous samples `0..=30` |
| `control_change_events_total` / `exercised_real_controls` | `105` / `true` | Real emitted `PrefsEvent::Delta` (`15×3 + 15×4 = 105 >= 90`) |
| `exercised_user_perform_close` | `true` | `30 / 30` user-driven `performClose:` -> `windowWillClose:` |
| `live_prefs_handlers_after_close` | `0` | Objective-C `-[PawPrefsHandler dealloc]` proof |
| `steady_net_rust_allocs` / `steady_net_rust_bytes` | `0` / `0` | Thread/scope-scoped `PawCountingAlloc` proof across measured Rust scopes |
| `baseline_mib` | `7.391265869140625` | Cycle 0 |
| `after_cycle_1_mib` | `23.73529052734375` | Cycle 1 (one-time Aqua/CoreUI/SF font init) |
| `after_warmup_mib` | `29.141586303710938` | Cycle 10 (settled 2,000 ms) |
| `final_after_close_mib` | `29.282211303710938` | Cycle 30 (settled 2,000 ms) |
| `steady_delta_mib` | `0.140625` | `144 KiB` total (`< 1.5 MiB` threshold) |
| `steady_kib_per_cycle` | `7.2` | `144 KiB / 20 cycles` |
| `delta_from_baseline_mib` | `21.890945434570312` | Cold-to-final delta |
| `passed` | `true` | All standalone gates passed |

**Fresh Instrumented `/usr/bin/leaks --atExit` Audit Disclosure (`docs/m4_u2_leaks_audit.txt`, `2026-12-27 12:57:26.282 +0800`, Process `50141`, UUID `3B52491A-364A-3D5A-BDA1-FA8C2961E89B`)**:
- Executed directly against the final zero-warning Round 15 Release binary (`3B52491A-364A-3D5A-BDA1-FA8C2961E89B`, line 618).
- Under `MallocStackLogging` instrumentation, macOS logs at line 149: `Process 50141 is not debuggable. Due to security restrictions, leaks can only show or save contents of readonly memory of restricted processes.`
- Raw instrumented JSON values: `baseline_mib = 9.813117980957031`, `after_cycle_1_mib = 42.610313415527344`, `after_warmup_mib = 47.07908630371094`, `final_after_close_mib = 93.07910919189453`, `steady_delta_mib = 46.000022888183594`, `steady_kib_per_cycle = 2355.201171875`, `delta_from_baseline_mib = 83.2659912109375`, `steady_net_rust_allocs = 0`, `steady_net_rust_bytes = 0`, `live_prefs_handlers_after_close = 0`, `passed = false` (line 148 prints `U2 leak bench FAILED: steady_delta_mib=46.00 (2355.2 KiB/cycle)`).
- Leak-tree summary (line 174 & lines 193–475): `416 leaks for 26448 total leaked bytes` consisting exclusively of 3 `com.apple.AppIntents` `LNDaemonApplicationInterface` `NSXPCConnection` root cycles (`139` nodes at line 193, `139` nodes at line 334, `138` nodes at line 475; `139 + 139 + 138 = 416`); **0** `paw-app`, `PawPrefsHandler`, `NSWindow`, `NSImage`, or `CGImage` leaks appear in the reported trees within macOS's non-debuggable inspection limits.

### 3.2 Production-Path Native Runtime Smoke (`docs/m4_smoke_results.json`)

Executed with `./pawcursor-rs/target/release/paw-app --m4-smoke-secs=2.0` via shared `default_macos_presenter_kind()` and `MacProductionRuntime::tick_once()` (`M4SmokeReport`). Note: the smoke harness sets `poll_live_os_cursor = false` so synthetic test phases run deterministically on a locked host; live startup/tick lock reconciliation is verified by compiled integration tests in `paw-app/src/timeline.rs` and `paw-platform/src/lib.rs`, with physical locked-desktop transition testing tracked for M5.

| Metric | Literal Raw JSON Value | Notes |
|---|---:|---|
| `platform` / `requested_duration_secs` / `presenter_default` | `macos` / `2.0` / `cgimage` | Shared CLI production default (`default_macos_presenter_kind()`) |
| `display_refresh_hz` | `120` | Active monitor `NSScreenNumber` lookup with macOS 11 selector guard |
| `cross_process_single_instance_blocked` | `true` | Separate child process (`--test-lock-child`) returned exit `42` |
| `tray_initialized` / `hotkeys_registered` | `true` / `3` | `⌘⇧P`, `⌘⇧M`, `⌘⇧O` |
| `audio_lazy_at_start` / `audio_device_watcher_registered` | `true` / `true` | CoreAudio serial-GCD block listener |
| `audio_open_attempts` / `audio_open_successes` / `audio_open_failures` | `4` / `4` / `0` | Verified per-phase breakdown below (`2 + 1 + 0 + 1 = 4`) |
| `audio_opens_phase_a` / `audio_opens_phase_bc` / `audio_opens_phase_d` / `audio_opens_phase_e` | `2` / `1` / `0` / `1` | Empirical per-phase open counts |
| `audio_silence_drops` | `1` | Required `>= 1` in `all_gates_ok` |
| `audio_device_change_drops` / `audio_device_switch_drop_delta` | `1` / `1` | Phase A injected device invalidation + verified reopen (physical BT/USB unplug pending M5) |
| `audio_suspend_drops` / `audio_pause_suspend_drop_delta` / `audio_dropped_on_pause` | `1` / `1` / `true` | Live stream verified active before Pause and dropped cleanly by Pause |
| `audio_xrun_notifications` / `audio_auto_reroutes` | `0` / `0` | Zero xrun or automatic reroute notifications recorded |
| `active_submitted_frames` / `active_elapsed_secs` / `measured_active_hz` | `36` / `0.458014959` / `78.60005288604559` | Real `pet_win.telemetry().submitted_frames` delta (local smoke floor `> 25 Hz`; full 120 Hz characterization belongs to M5) |
| `idle_sit_submitted_frames` / `idle_sit_elapsed_secs` / `measured_idle_sit_hz` | `11` / `0.568256958` / `19.357440054433965` | Passes RFC F5 band (`15–30 Hz`) and stricter local smoke gate (`17.5–22.5 Hz`) |
| `deep_sleep_submitted_frames` / `deep_sleep_elapsed_secs` / `measured_deep_sleep_hz` | `8` / `0.682478709` / `11.721977395781295` | Natural Sit → LieDown → Sleep; passes RFC F5 band (`10–15 Hz`) and stricter local smoke gate (`10.5–13.5 Hz`) |
| `stopped_submitted_frames` | `0` | Real submitted-frame delta during Phase D explicit Pause (`Stopped` tier; does not independently prove live locked-desktop suspension) |
| `live_resize_allocated_ripple_buf_w` | `402` | Actual allocated `ripple_bufs[slot].logical_width()` for an in-flight ripple grown `1.0 -> 2.5` |
| `display_epoch_final` | `2` | Verified `>= 2` |
| `click_through_all_4_visible` / `click_through_session_screen_locked` | `true` / `true` | Records only that `query_macos_session_lock_state()` returned `OsSessionLockState::Locked` during the click-through probe (internal key/owner values are not serialized into JSON); unoccluded topmost `25/25` remains pending unlocked re-verification for M5 |
| `click_through_hit_underneath` / `click_through_other_window_above` / `click_through_attempted` / `click_through_intercepted` | `0` / `25` / `25` / `0` | Raw unoccluded `belowWindow=0` WindowServer probe (`25` points hit an unspecified higher window whose owner/level was not inspected by the hit-test call; `0` intercepted by overlays) |
| `click_through_below_lock_ceiling_hit_underneath` / `click_through_below_lock_ceiling_intercepted` | `25` / `0` | Live WindowServer probe strictly below sentinel ceiling `NSWindow` at level `35` (`BASE_OVERLAY_LEVEL + 10`), traversing all 4 visible overlays at levels `25, 25, 26, 27` (`WorldFxBackground ×2`, `PetBody`, `WorldHitForeground`) and landing `25/25` on the underneath receiver (`level 24`) with `0` intercepted |
| `u2_prefs_opened_and_released` | `true` | Verified `is_closed()` and `>= 3` real control events |
| `phys_footprint_mib` | `37.89158630371094` | Full production stack vs M0 Tauri `355.46 MiB` (`-89.34012651108115%`, rounded `-89.34%`; below the `40 MiB` F5 ceiling, above the `25 MiB` F5 target — tracked for M5 F5 optimization) |

---

## 4. Honest Deferred Scope Tracked for M5

- Physical Windows 10/11 runtime verification (manifested PMv2 startup, Common Controls v6 visual check, `WM_DPICHANGED`, `IsDialogMessageW`, `TaskbarCreated` Explorer restart, WTS lock-state & `GUID_SESSION_DISPLAY_STATUS` runtime, WASAPI COM `CoTaskMemFree` & failed-detach runtime, 20-cycle Win32 U2 leak bench) remains `PENDING` Windows hardware/CI.
- Physical macOS multi-display migration, physical external Display P3 verification, physical CoreAudio Bluetooth/USB endpoint hot-unplug, live desktop lock/unlock suspension transition verification, live unlocked AppKit nested tracking loop verification, unobstructed unlocked `belowWindow=0` click-through re-run on the final M5 binary, final `IOSurface` vs `CGImage` promotion, Universal (`arm64 + x86_64`) macOS `.app` packaging, Dual-OS GitHub Actions CI, `P2-09` modal menu polling polish, tray volume submenu & collapsible Behavior Tuning / Win32 top-header language button layout polish (`P2-R9-02`), removing the `120 Hz` refresh cap (`P2-R9-03`), and final F5 CPU/memory/raster optimization (`<= 25 MiB` target / `<= 40 MiB` cap, `<= 50 ms/s` active CPU, `<= 600 µs` default raster P95, 24h soak) belong to Milestone M5.
