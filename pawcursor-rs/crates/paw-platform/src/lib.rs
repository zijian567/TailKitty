//! Native OS overlay presentation, Window Coordinator, and input adapters for TailKitty v2.
//! Zero WebView, zero winit, zero wgpu — single native event loop ownership per OS.

pub mod coordinator;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "windows")]
pub mod windows;

use paw_core::{DisplayEpoch, DisplayKey, LogicalRect, SubmissionPlan, SurfaceLayerRole};
use paw_render::CpuFrameBuffer;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

static GLOBAL_CAPTURE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Allocates a strictly monotonic process-wide capture sequence shared across ALL input, lifecycle,
/// tray, hotkey, and U2 preferences event sources (`P1-R5-03`, `P1-R7-03`).
pub fn next_capture_seq() -> u64 {
    GLOBAL_CAPTURE_SEQ.fetch_add(1, Ordering::AcqRel)
}

/// Returns the current unified monotonic millisecond timestamp matching OS pointer event timestamps:
/// - macOS: occurrence timestamp of the actively dispatched `NSEvent` / Carbon `EventRef` when
///   inside event dispatch (`P1-R9-02`), falling back to `NSProcessInfo.systemUptime * 1000.0`.
/// - Windows: unified `Win32MsgClockMapper`-mapped `MSG.time` / `GetTickCount()` (`P1-R9-01`).
pub fn monotonic_clock_ms() -> f64 {
    #[cfg(target_os = "macos")]
    {
        macos::macos_event_clock_ms()
    }
    #[cfg(target_os = "windows")]
    {
        windows::windows_event_clock_ms()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        static FALLBACK_EPOCH: std::sync::OnceLock<std::time::Instant> =
            std::sync::OnceLock::new();
        FALLBACK_EPOCH
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_secs_f64()
            * 1000.0
    }
}

/// Shared refresh-rate sanitizer (`P1-M5-04`): accepts `30..=360 Hz` so `144/165/240/360 Hz`
/// high-refresh displays propagate end-to-end into `FrameScheduler`, falling back to `60 Hz` on
/// missing or out-of-range OS values.
pub fn sanitize_display_refresh_hz(raw_hz: u32) -> u32 {
    if (30..=360).contains(&raw_hz) {
        raw_hz
    } else {
        60
    }
}

/// Tri-state OS session lock status returned by strictly public OS APIs (`P1-R12-02`):
/// distinguishes unavailable/malformed OS state from confirmed `Unlocked` so an absent key or
/// failed session query can NEVER silently unlock a locked session or bypass startup suspension!
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsSessionLockState {
    /// Public OS APIs affirmatively confirmed the session is locked / off-console / behind a
    /// screen-saver-level `loginwindow` or `ScreenSaverEngine` window.
    Locked,
    /// Public OS APIs affirmatively confirmed the session is active and unlocked.
    Unlocked,
    /// OS session API failed, returned NULL, or contained missing/malformed properties.
    Unavailable,
}

/// Pure classifier for macOS public `CGSessionCopyCurrentDictionary` (`kCGSessionOnConsoleKey`,
/// `kCGSessionLoginDoneKey`) + public `CGWindowListCopyWindowInfo` (`kCGWindowOwnerName`,
/// `kCGWindowLayer` vs `CGWindowLevelForKey(kCGScreenSaverWindowLevelKey)`) (`P1-R12-02`, `P1-R13-02`, `P1-R14-02`):
/// 1. Known negative session flags (`on_console == Some(false)` or `login_done == Some(false)`)
///    immediately return `Locked` — EVEN if the sibling key is `None` or the window list is absent!
/// 2. Confirmed locking window evidence (`layer >= lock_layer_floor` with `loginwindow` or
///    `ScreenSaverEngine`) takes precedence over missing session keys or malformed entries -> `Locked`.
/// 3. Missing/malformed session keys (`on_console != Some(true)` or `login_done != Some(true)`)
///    return `Unavailable`.
/// 4. Missing/empty window list, any malformed window entry, unreadable layer (`None`), OR
///    unidentified/empty owner at `layer >= lock_layer_floor` prevents affirmative `Unlocked` ->
///    `Unavailable` (`P1-R13-02`).
/// 5. Only confirmed `(Some(true), Some(true))` with a non-empty, complete on-screen window list
///    and zero locking or unidentified screen-saver-level windows returns `Unlocked`.
pub fn classify_macos_session_and_windows(
    on_console: Option<bool>,
    login_done: Option<bool>,
    onscreen_windows: Option<&[(Option<&str>, Option<i32>)]>,
    lock_layer_floor: i32,
    had_malformed_entry: bool,
) -> OsSessionLockState {
    // P1-R14-02: Evaluate affirmative suspension evidence BEFORE missing-key fallback!
    if on_console == Some(false) || login_done == Some(false) {
        return OsSessionLockState::Locked;
    }
    let mut saw_ambiguous_window = had_malformed_entry;
    if let Some(wins) = onscreen_windows {
        for &(owner, layer) in wins {
            match layer {
                Some(l) if l >= lock_layer_floor => match owner {
                    Some("loginwindow") | Some("ScreenSaverEngine") => {
                        return OsSessionLockState::Locked;
                    }
                    Some(name) if !name.is_empty() => {}
                    // Apple CGWindow.h marks kCGWindowOwnerName optional: an unidentified window
                    // at >= kCGScreenSaverWindowLevelKey could be the lock screen -> never Unlocked!
                    _ => {
                        saw_ambiguous_window = true;
                    }
                },
                Some(_) => {}
                None => {
                    // Unreadable layer could be >= lock_layer_floor -> prevent affirmative Unlocked!
                    saw_ambiguous_window = true;
                }
            }
        }
    }
    if on_console != Some(true) || login_done != Some(true) {
        return OsSessionLockState::Unavailable;
    }
    let Some(wins) = onscreen_windows else {
        return OsSessionLockState::Unavailable;
    };
    if wins.is_empty() || saw_ambiguous_window {
        OsSessionLockState::Unavailable
    } else {
        OsSessionLockState::Unlocked
    }
}

/// Per-channel coalesced lifecycle/power state drained from `LifecycleInbox` (`P1-R12-01` Counterexample B,
/// `P1-R14-01`): stores independent latest state slots per suspension reason (`screen_locked`,
/// `session_disconnected`, `system_asleep`, `display_asleep`) PLUS per-drain `saw_screen_lock` so:
/// - an unbounded burst of unrelated `DisplayChanged` / `DpiChanged` storms can NEVER evict a
///   `Wake`, `DisplayOn`, or `SessionUnlocked` notification, AND
/// - a `SessionDidResignActive` (`true`) followed by `SessionDidBecomeActive` (`false`) inside the
///   same drain NEVER loses the affirmative lock signal when the live OS poll is `Unavailable`!
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LifecycleChannelState {
    pub screen_locked: Option<bool>,
    pub saw_screen_lock: bool,
    pub session_disconnected: Option<bool>,
    pub system_asleep: Option<bool>,
    pub display_asleep: Option<bool>,
    pub saw_system_wake: bool,
    pub saw_display_or_dpi_change: bool,
    pub latest_boundary: Option<(f64, u64)>,
}

impl LifecycleChannelState {
    pub fn any_event(&self) -> bool {
        self.screen_locked.is_some()
            || self.saw_screen_lock
            || self.session_disconnected.is_some()
            || self.system_asleep.is_some()
            || self.display_asleep.is_some()
            || self.saw_system_wake
            || self.saw_display_or_dpi_change
    }
}

/// Overflow-immune lifecycle notification accumulator shared by macOS and Windows (`P1-R12-01`, `P1-R14-01`).
#[derive(Debug, Default)]
pub struct LifecycleInbox {
    state: LifecycleChannelState,
}

impl LifecycleInbox {
    pub const fn new() -> Self {
        Self {
            state: LifecycleChannelState {
                screen_locked: None,
                saw_screen_lock: false,
                session_disconnected: None,
                system_asleep: None,
                display_asleep: None,
                saw_system_wake: false,
                saw_display_or_dpi_change: false,
                latest_boundary: None,
            },
        }
    }

    fn bump_boundary(&mut self, ts_ms: f64, seq: u64) {
        if !ts_ms.is_finite() {
            return;
        }
        self.state.latest_boundary = Some(match self.state.latest_boundary {
            Some((prev_ts, prev_seq)) => (prev_ts.max(ts_ms), prev_seq.max(seq)),
            None => (ts_ms, seq),
        });
    }

    pub fn record_screen_locked(&mut self, locked: bool, ts_ms: f64, seq: u64) {
        if locked {
            self.state.saw_screen_lock = true;
        }
        self.state.screen_locked = Some(locked);
        self.bump_boundary(ts_ms, seq);
    }

    pub fn record_session_disconnected(&mut self, disconnected: bool, ts_ms: f64, seq: u64) {
        self.state.session_disconnected = Some(disconnected);
        self.bump_boundary(ts_ms, seq);
    }

    pub fn record_system_asleep(&mut self, asleep: bool, ts_ms: f64, seq: u64) {
        self.state.system_asleep = Some(asleep);
        if !asleep {
            self.state.saw_system_wake = true;
        }
        self.bump_boundary(ts_ms, seq);
    }

    pub fn record_display_asleep(&mut self, asleep: bool, ts_ms: f64, seq: u64) {
        self.state.display_asleep = Some(asleep);
        self.bump_boundary(ts_ms, seq);
    }

    pub fn record_display_or_dpi_change(&mut self, ts_ms: f64, seq: u64) {
        self.state.saw_display_or_dpi_change = true;
        self.bump_boundary(ts_ms, seq);
    }

    pub fn take(&mut self) -> LifecycleChannelState {
        std::mem::take(&mut self.state)
    }
}

/// Overflow summary returned alongside drained pointer events (`P1-R9-03`, `P1-R10-02`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct QueueOverflowMeta {
    /// `true` if a button transition had to be evicted (queue 100% full of button events).
    pub button_overflowed: bool,
    /// `true` if ANY non-button pointer packet (`Move`/`Scroll`) was evicted before drain,
    /// meaning an intermediate foreign-display crossing could have been lost (`P1-R10-02`).
    pub movement_evicted: bool,
    /// Maximum timestamp among any evicted packets (`P1-R10-02`).
    pub max_evicted_ts_ms: Option<f64>,
    /// Maximum capture sequence among any evicted packets (`P1-R10-02`).
    pub max_evicted_seq: u64,
}

impl QueueOverflowMeta {
    pub fn any_overflow(&self) -> bool {
        self.button_overflowed || self.movement_evicted
    }
}

/// Bounded pointer queue that:
/// 1. NEVER evicts a button transition (`MouseDown`/`MouseUp`) to make room for `Move`/`Scroll` (`P1-R9-03`).
/// 2. Tracks `QueueOverflowMeta` (`movement_evicted`, `max_evicted_ts_ms`, `max_evicted_seq`) on EVERY
///    eviction so an overflowing `A -> B -> A` burst can NEVER erase a display-epoch boundary (`P1-R10-02`).
#[derive(Debug, Clone)]
pub struct BoundedPointerQueue<T> {
    items: VecDeque<(T, bool, f64, u64)>,
    capacity: usize,
    overflow: QueueOverflowMeta,
}

impl<T> BoundedPointerQueue<T> {
    pub fn with_capacity(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            items: VecDeque::with_capacity(cap),
            capacity: cap,
            overflow: QueueOverflowMeta::default(),
        }
    }

    fn record_eviction(&mut self, is_button: bool, ts_ms: f64, capture_seq: u64) {
        if is_button {
            self.overflow.button_overflowed = true;
        } else {
            self.overflow.movement_evicted = true;
        }
        if ts_ms.is_finite() {
            self.overflow.max_evicted_ts_ms = Some(match self.overflow.max_evicted_ts_ms {
                Some(prev) => prev.max(ts_ms),
                None => ts_ms,
            });
        }
        self.overflow.max_evicted_seq = self.overflow.max_evicted_seq.max(capture_seq);
    }

    pub fn push(&mut self, item: T, is_button_transition: bool, ts_ms: f64, capture_seq: u64) {
        if self.items.len() < self.capacity {
            self.items.push_back((item, is_button_transition, ts_ms, capture_seq));
            return;
        }
        // Preferentially evict the oldest non-button event (`Move`/`Scroll`) so a queued
        // `MouseDown`/`MouseUp` is never lost under 1000 Hz mouse-move bursts (`P1-R9-03`),
        // WHILE recording exact evicted `(ts_ms, seq)` so lost foreign-display crossings
        // fail closed at the epoch filter (`P1-R10-02`)!
        if let Some(non_btn_idx) = self.items.iter().position(|(_, is_btn, _, _)| !*is_btn) {
            if let Some((_, ev_btn, ev_ts, ev_seq)) = self.items.remove(non_btn_idx) {
                self.record_eviction(ev_btn, ev_ts, ev_seq);
            }
            self.items.push_back((item, is_button_transition, ts_ms, capture_seq));
            return;
        }
        // Queue is 100% full of button transitions:
        if is_button_transition {
            if let Some((_, ev_btn, ev_ts, ev_seq)) = self.items.pop_front() {
                self.record_eviction(ev_btn, ev_ts, ev_seq);
            }
            self.items.push_back((item, true, ts_ms, capture_seq));
        } else {
            // Incoming Move/Scroll dropped without evicting queued button transitions,
            // STILL recording `movement_evicted` so display-crossing ambiguity fails closed!
            self.record_eviction(false, ts_ms, capture_seq);
        }
    }

    pub fn drain(&mut self) -> (Vec<T>, QueueOverflowMeta) {
        let meta = std::mem::take(&mut self.overflow);
        let drained = self.items.drain(..).map(|(ev, _, _, _)| ev).collect();
        (drained, meta)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// Selectable presentation backend for M1 A/B benchmarking and runtime operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacPresenterKind {
    /// Correctness & compatibility baseline: bounded BGRA pool (in-flight + free <= 3) + CGDataProvider callback.
    CgImage,
    /// Competing bounded 3-slot IOSurface with strict 5-state ownership FSM.
    IoSurface,
}

/// Outcome of submitting a frame to a native overlay surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentOutcome {
    Submitted,
    MovedOnly,
    SkippedUnchanged,
    /// Bounded pool had all 3 slots in use by OS compositor/current frame; window NOT moved.
    SkippedAllSlotsBusy,
    /// Frame belonged to an older DisplayEpoch and was dropped safely before presentation.
    RejectedStaleEpoch,
}

/// Split per-call timing breakdown so pixel export and OS presentation API are measured cleanly (RFC P1-12).
#[derive(Debug, Clone, Copy, Default)]
pub struct PresentTimingUs {
    pub pixel_export_us: f64,
    pub present_api_us: f64,
}

/// Resource & telemetry snapshot for a single overlay surface presenter.
#[derive(Debug, Clone, Copy, Default)]
pub struct PresenterTelemetry {
    pub active_pool_bytes: usize,
    pub actual_peak_bytes: usize,
    pub theoretical_budget_bytes: usize,
    pub submitted_frames: u64,
    pub move_only_frames: u64,
    pub skipped_busy_frames: u64,
    pub rejected_stale_epoch_frames: u64,
    pub pool_rebuilds: u64,
    /// Deferred backing-buffer replenishment allocations attributable strictly to an actual resize
    /// generation whose upfront `preallocate_pool` was capped by retained old-generation frames (P2-R6-02).
    /// Ordinary first-use and post-idle reactivation allocations are NEVER counted here.
    pub deferred_resize_allocs: u64,
    pub deferred_resize_alloc_bytes: usize,
}

/// Platform-neutral interface implemented by macOS `NSPanel` and Windows `Layered HWND` overlays.
pub trait NativeOverlayWindow {
    fn layer_role(&self) -> SurfaceLayerRole;
    fn display_epoch(&self) -> DisplayEpoch;
    fn set_display_epoch(&mut self, epoch: DisplayEpoch);
    fn set_visible(&mut self, visible: bool);
    fn is_visible(&self) -> bool;
    fn verify_click_through_properties(&self) -> bool;
    fn present(
        &mut self,
        frame_epoch: DisplayEpoch,
        rect: LogicalRect,
        scale_factor: f64,
        plan: SubmissionPlan,
        frame: Option<&CpuFrameBuffer>,
    ) -> Result<(PresentOutcome, PresentTimingUs), String>;
    fn release_idle_buffers(&mut self);
    /// Deferred reclamation poll for inactive windows holding compositor-busy retired pools (P2-14).
    fn poll_reclaim(&mut self) {}
    fn reset_telemetry_counters(&mut self);
    fn telemetry(&self) -> PresenterTelemetry;
}

/// Global display/input snapshot for the active desktop environment.
#[derive(Debug, Clone, Copy)]
pub struct DesktopDisplayInfo {
    pub key: DisplayKey,
    pub logical_bounds: LogicalRect,
    pub primary_logical_height: f64,
}

/// Converts a Win32 `MSG.time` (`GetTickCount` 32-bit wrap-around ms) onto the unified monotonic
/// millisecond clock using a pump-consistent `(anchor_now_ms, anchor_tick)` snapshot (`P1-R5-04`, `P1-R9-01`, `P1-R10-03`):
/// - Wrap-safe unsigned age (`anchor_tick.wrapping_sub(msg_time)`) is immune to 24.86-day `i32`
///   and 49.7-day `u32` rollovers.
/// - When `msg_time` is strictly ahead of `anchor_tick` within the unsigned wrapping half-range
///   (including >60s modal move/resize overruns, `P1-R10-03`), advances by the full positive
///   tick delta (NO 60_000 ms clamp!) so distinct post-overrun ticks (`62015` vs `62031`) NEVER collapse!
pub fn convert_win32_msg_time_anchored(
    msg_time: u32,
    anchor_now_ms: f64,
    anchor_tick: u32,
) -> f64 {
    let age_ms = anchor_tick.wrapping_sub(msg_time);
    if age_ms > 0x8000_0000 {
        let ahead_ms = msg_time.wrapping_sub(anchor_tick) as f64;
        anchor_now_ms + ahead_ms
    } else if age_ms == 0x8000_0000 {
        anchor_now_ms + (0x8000_0000u32 as f64)
    } else {
        (anchor_now_ms - (age_ms as f64)).max(0.0)
    }
}

/// Maximum unambiguous monotonic/tick age window (`1e9 ms` ≈ `11.57 days`, strictly `< 2^31 ms`
/// half-range `24.86 days` and `<< 2^32 ms` full wrap `49.7 days`): preserves >60s modal overruns
/// (`P1-R10-03`) while unconditionally rejecting 24.86-day / 49.7-day full-wrap cache aliases (`P2-R8-03`).
const MAX_FRESH_TICK_WINDOW_U32: u32 = 1_000_000_000;
const MAX_FRESH_MONO_WINDOW_MS: f64 = 1_000_000_000.0;

/// Stateful cross-pump monotonic mapper for Win32 `MSG.time` (`P1-R6-04`, `P1-R7-02`, `P1-R8-03`,
/// `P2-R8-03`, `P1-R9-01`, `P1-R9-03`, `P1-R10-03`, `P2-R10-01`):
/// - `recent[512]`: pump anchors, pure moves, and per-frame cursor observations (`map()`).
/// - `pinned[32]`: control/lifecycle/button events (`map_and_pin()`, untouched by `map()`).
/// - `active_boundary_pin`: dedicated non-evictable boundary register (`map_and_pin_boundary()`)
///   for active `MouseDown` / migration boundaries — immune even to 600+ interleaved `map()` AND
///   `map_and_pin()` calls (`P2-R10-01`)!
/// - `oldest_fresh`: earliest fresh watermark across the freshness window.
/// - Validates EVERY cached entry against BOTH monotonic elapsed age (`< 1e9 ms`) AND raw tick
///   proximity (`< 1e9 ms`), preventing `2^32 ms` full-wrap aliasing while supporting >60s modal loops.
#[derive(Debug, Clone)]
pub struct Win32MsgClockMapper {
    last: Option<(u32, f64)>,
    oldest_fresh: Option<(u32, f64)>,
    active_boundary_pin: Option<(u32, f64)>,
    recent: [(u32, f64); 512],
    recent_len: usize,
    recent_head: usize,
    pinned: [(u32, f64); 32],
    pinned_len: usize,
    pinned_head: usize,
}

impl Default for Win32MsgClockMapper {
    fn default() -> Self {
        Self::new()
    }
}

impl Win32MsgClockMapper {
    pub const fn new() -> Self {
        Self {
            last: None,
            oldest_fresh: None,
            active_boundary_pin: None,
            recent: [(0, 0.0); 512],
            recent_len: 0,
            recent_head: 0,
            pinned: [(0, 0.0); 32],
            pinned_len: 0,
            pinned_head: 0,
        }
    }

    fn is_entry_fresh(cached_tick: u32, cached_ms: f64, anchor_now_ms: f64, anchor_tick: u32) -> bool {
        // P2-R8-03 & P1-R10-03: Unambiguous < 11.5-day freshness window rejects 24.86d/49.7d wraps
        // while preserving >60s modal overruns!
        let mono_age = (anchor_now_ms - cached_ms).abs();
        if !mono_age.is_finite() || mono_age >= MAX_FRESH_MONO_WINDOW_MS {
            return false;
        }
        let age_fwd = anchor_tick.wrapping_sub(cached_tick);
        let age_bwd = cached_tick.wrapping_sub(anchor_tick);
        age_fwd < MAX_FRESH_TICK_WINDOW_U32 || age_bwd < MAX_FRESH_TICK_WINDOW_U32
    }

    fn lookup_cached(&self, msg_time: u32, anchor_now_ms: f64, anchor_tick: u32) -> Option<f64> {
        if let Some((rt, ms)) = self.active_boundary_pin {
            if rt == msg_time && Self::is_entry_fresh(rt, ms, anchor_now_ms, anchor_tick) {
                return Some(ms);
            }
        }
        for i in 0..self.pinned_len {
            let (rt, ms) = self.pinned[i];
            if rt == msg_time && Self::is_entry_fresh(rt, ms, anchor_now_ms, anchor_tick) {
                return Some(ms);
            }
        }
        for i in 0..self.recent_len {
            let (rt, ms) = self.recent[i];
            if rt == msg_time && Self::is_entry_fresh(rt, ms, anchor_now_ms, anchor_tick) {
                return Some(ms);
            }
        }
        if let Some((rt, ms)) = self.oldest_fresh {
            if rt == msg_time && Self::is_entry_fresh(rt, ms, anchor_now_ms, anchor_tick) {
                return Some(ms);
            }
        }
        None
    }

    /// Finds the tightest fresh chronological lower neighbor (`rt < msg_time`) and upper neighbor
    /// (`msg_time < rt`) across `active_boundary_pin`, `pinned`, `recent`, and `oldest_fresh`
    /// (`P1-R8-03`, `P1-R9-03`, `P2-R10-01`).
    fn find_fresh_neighbors(
        &self,
        msg_time: u32,
        anchor_now_ms: f64,
        anchor_tick: u32,
    ) -> (Option<(u32, f64, u32)>, Option<(u32, f64, u32)>) {
        let mut best_lo: Option<(u32, f64, u32)> = None; // (tick, ms, dist_below)
        let mut best_hi: Option<(u32, f64, u32)> = None; // (tick, ms, dist_above)
        let mut consider = |rt: u32, ms: f64| {
            if !Self::is_entry_fresh(rt, ms, anchor_now_ms, anchor_tick) {
                return;
            }
            let dist_below = msg_time.wrapping_sub(rt);
            let dist_above = rt.wrapping_sub(msg_time);
            if dist_below > 0 && dist_below < MAX_FRESH_TICK_WINDOW_U32 {
                if best_lo.map_or(true, |b| dist_below < b.2) {
                    best_lo = Some((rt, ms, dist_below));
                }
            } else if dist_above > 0 && dist_above < MAX_FRESH_TICK_WINDOW_U32 {
                if best_hi.map_or(true, |b| dist_above < b.2) {
                    best_hi = Some((rt, ms, dist_above));
                }
            }
        };
        if let Some((rt, ms)) = self.active_boundary_pin {
            consider(rt, ms);
        }
        for i in 0..self.pinned_len {
            let (rt, ms) = self.pinned[i];
            consider(rt, ms);
        }
        for i in 0..self.recent_len {
            let (rt, ms) = self.recent[i];
            consider(rt, ms);
        }
        if let Some((rt, ms)) = self.oldest_fresh {
            consider(rt, ms);
        }
        (best_lo, best_hi)
    }

    fn record_oldest_fresh(
        &mut self,
        msg_time: u32,
        mapped_ms: f64,
        anchor_now_ms: f64,
        anchor_tick: u32,
    ) {
        match self.oldest_fresh {
            Some((ot, om)) if Self::is_entry_fresh(ot, om, anchor_now_ms, anchor_tick) => {
                let dist_earlier = ot.wrapping_sub(msg_time);
                if dist_earlier > 0 && dist_earlier < MAX_FRESH_TICK_WINDOW_U32 {
                    self.oldest_fresh = Some((msg_time, mapped_ms));
                }
            }
            _ => {
                self.oldest_fresh = Some((msg_time, mapped_ms));
            }
        }
    }

    fn record_recent(&mut self, msg_time: u32, mapped_ms: f64) {
        for i in 0..self.recent_len {
            if self.recent[i].0 == msg_time {
                self.recent[i].1 = mapped_ms;
                return;
            }
        }
        if self.recent_len < self.recent.len() {
            self.recent[self.recent_len] = (msg_time, mapped_ms);
            self.recent_len += 1;
        } else {
            self.recent[self.recent_head] = (msg_time, mapped_ms);
            self.recent_head = (self.recent_head + 1) % self.recent.len();
        }
    }

    fn record_pinned(&mut self, msg_time: u32, mapped_ms: f64) {
        for i in 0..self.pinned_len {
            if self.pinned[i].0 == msg_time {
                self.pinned[i].1 = mapped_ms;
                return;
            }
        }
        if self.pinned_len < self.pinned.len() {
            self.pinned[self.pinned_len] = (msg_time, mapped_ms);
            self.pinned_len += 1;
        } else {
            self.pinned[self.pinned_head] = (msg_time, mapped_ms);
            self.pinned_head = (self.pinned_head + 1) % self.pinned.len();
        }
    }

    fn map_internal(
        &mut self,
        msg_time: u32,
        anchor_now_ms: f64,
        anchor_tick: u32,
        pin: bool,
        boundary_pin: bool,
    ) -> f64 {
        if let Some(cached) = self.lookup_cached(msg_time, anchor_now_ms, anchor_tick) {
            if pin {
                self.record_pinned(msg_time, cached);
            }
            if boundary_pin {
                self.active_boundary_pin = Some((msg_time, cached));
            }
            return cached;
        }
        let raw = convert_win32_msg_time_anchored(msg_time, anchor_now_ms, anchor_tick);
        let (lo, hi) = self.find_fresh_neighbors(msg_time, anchor_now_ms, anchor_tick);

        // P1-R8-03, P1-R9-03, P2-R10-01: Linearly interpolate strictly inside `[lo_ms, hi_ms]`!
        if let (Some((_, lo_ms, d_lo)), Some((_, hi_ms, d_hi))) = (lo, hi) {
            let span = (d_lo as f64) + (d_hi as f64);
            let frac = if span > 0.0 { (d_lo as f64) / span } else { 0.5 };
            let interp = (lo_ms + (hi_ms - lo_ms) * frac).clamp(lo_ms, hi_ms);
            self.record_recent(msg_time, interp);
            if pin {
                self.record_pinned(msg_time, interp);
            }
            if boundary_pin {
                self.active_boundary_pin = Some((msg_time, interp));
            }
            self.record_oldest_fresh(msg_time, interp, anchor_now_ms, anchor_tick);
            return interp;
        }

        // Only a lower neighbor exists -> strictly newer than all fresh cached ticks!
        if let Some((_, lo_ms, _)) = lo {
            let mapped = raw.max(lo_ms);
            self.record_recent(msg_time, mapped);
            if pin {
                self.record_pinned(msg_time, mapped);
            }
            if boundary_pin {
                self.active_boundary_pin = Some((msg_time, mapped));
            }
            self.record_oldest_fresh(msg_time, mapped, anchor_now_ms, anchor_tick);
            self.last = Some((msg_time, mapped));
            return mapped;
        }

        // Only an upper neighbor exists -> strictly older than all fresh cached ticks!
        if let Some((_, hi_ms, d_hi)) = hi {
            let mapped = (hi_ms - (d_hi as f64)).max(0.0).min(hi_ms);
            self.record_recent(msg_time, mapped);
            if pin {
                self.record_pinned(msg_time, mapped);
            }
            if boundary_pin {
                self.active_boundary_pin = Some((msg_time, mapped));
            }
            self.record_oldest_fresh(msg_time, mapped, anchor_now_ms, anchor_tick);
            return mapped;
        }

        // No fresh cached neighbors (cold start, > 11.5d sleep, or 2^32 ms full wrap):
        // clear stale entries and re-anchor cleanly monotonically forward!
        let prev_ms = self.last.map(|(_, ms)| ms).unwrap_or(0.0);
        let mapped = raw.max(prev_ms);
        self.recent_len = 0;
        self.recent_head = 0;
        self.pinned_len = 0;
        self.pinned_head = 0;
        self.active_boundary_pin = if boundary_pin {
            Some((msg_time, mapped))
        } else {
            None
        };
        self.oldest_fresh = Some((msg_time, mapped));
        self.record_recent(msg_time, mapped);
        if pin {
            self.record_pinned(msg_time, mapped);
        }
        self.last = Some((msg_time, mapped));
        mapped
    }

    /// Maps an ordinary pump anchor, pointer-move, or per-frame cursor observation tick
    /// (writes ONLY `recent`, NEVER evicting `pinned` or `active_boundary_pin`, `P2-R10-01`).
    pub fn map(&mut self, msg_time: u32, anchor_now_ms: f64, anchor_tick: u32) -> f64 {
        self.map_internal(msg_time, anchor_now_ms, anchor_tick, false, false)
    }

    /// Maps AND pins a control/lifecycle/button-up tick into the 32-slot `pinned` table.
    pub fn map_and_pin(&mut self, msg_time: u32, anchor_now_ms: f64, anchor_tick: u32) -> f64 {
        self.map_internal(msg_time, anchor_now_ms, anchor_tick, true, false)
    }

    /// Maps AND pins an active `MouseDown` / migration boundary into the dedicated non-evictable
    /// `active_boundary_pin` register so neither 600+ pump anchors nor 600+ `map_and_pin` calls
    /// can ever evict it (`P2-R10-01`).
    pub fn map_and_pin_boundary(
        &mut self,
        msg_time: u32,
        anchor_now_ms: f64,
        anchor_tick: u32,
    ) -> f64 {
        self.map_internal(msg_time, anchor_now_ms, anchor_tick, true, true)
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;

    #[test]
    fn anchored_win32_msg_time_preserves_equal_time_order_and_survives_rollover() {
        // Equal MSG.time = 1000 converted within one pump anchor produces identical monotonic ts_ms
        let t_a = convert_win32_msg_time_anchored(1000, 101.0, 1000);
        let t_b = convert_win32_msg_time_anchored(1000, 101.0, 1000);
        assert_eq!(t_a, 101.0);
        assert_eq!(t_b, 101.0);

        // P1-R9-01B & P1-R10-03 (>60s pump overrun!): ticks 62015 and 62031 past anchor (100.0, 1000)
        // MUST advance by full forward delta and NEVER collapse onto 60100.0!
        let mut overrun_mapper = Win32MsgClockMapper::new();
        let a0 = overrun_mapper.map(1000, 100.0, 1000);
        let r_ts = overrun_mapper.map_and_pin(62031, 100.0, 1000);
        let d_ts = overrun_mapper.map_and_pin(62015, 100.0, 1000);
        let valid_ts = overrun_mapper.map_and_pin(62031, 100.0, 1000);
        assert_eq!(a0, 100.0);
        assert_eq!(r_ts, 61131.0);
        assert_eq!(valid_ts, 61131.0);
        assert!(
            d_ts < r_ts && d_ts > 60100.0,
            "P1-R10-03: >60s pump overrun must keep older Down@62015 ({d_ts}) strictly < Resume@62031 ({r_ts})"
        );

        // P1-R6-04 & P1-R7-02: Interleaved delayed equal MSG.time returns cached 100.0
        let mut mapper = Win32MsgClockMapper::new();
        let down_ts = mapper.map_and_pin_boundary(1000, 100.0, 1000);
        let move_ts = mapper.map(1016, 108.4, 1016);
        let delayed_up_ts = mapper.map_and_pin(1000, 108.4, 1016);
        assert_eq!(down_ts, 100.0);
        assert_eq!(move_ts, 108.4);
        assert_eq!(delayed_up_ts, 100.0);
        let stale_ts = mapper.map(984, 116.0, 1016);
        assert!(stale_ts < down_ts);

        // P2-R10-01 & P2-R11-01 (GPT-6.3 exact 600-iteration map + map_and_pin + secondary RightDown):
        // LeftDown@56000 pinned via map_and_pin_boundary MUST NOT be overwritten by secondary
        // RightDown@56031 (map_and_pin) or 600 interleaved map() + map_and_pin() calls!
        let mut pinned_stress = Win32MsgClockMapper::new();
        let _ = pinned_stress.map(1000, 1000.0, 1000);
        let d56 = pinned_stress.map_and_pin_boundary(56000, 56000.0, 56000);
        let _ = pinned_stress.map(56031, 56015.8, 56031);
        // Secondary button Down uses map_and_pin (NOT map_and_pin_boundary!) so primary LeftDown stays pinned:
        let _ = pinned_stress.map_and_pin(56031, 56015.8, 56031);
        for k in 1u32..=600 {
            let tick = 56031u32.wrapping_add(k * 16);
            let now = 56015.8 + (k as f64) * 16.0;
            let _ = pinned_stress.map(tick, now, tick);
            let _ = pinned_stress.map_and_pin(tick, now, tick);
        }
        let u56 = pinned_stress.map_and_pin(56015, 65615.8, 65631);
        assert_eq!(d56, 56000.0);
        assert!(
            u56 >= 56000.0,
            "P2-R11-01: Primary LeftDown@56000 pin must survive RightDown@56031 + 600 map+map_and_pin calls (got {u56})"
        );

        // Plain map() (unpinned) also survives GPT-6.3's 31-anchor eviction trace!
        let mut plain_mapper = Win32MsgClockMapper::new();
        assert_eq!(plain_mapper.map(1000, 100.0, 1000), 100.0);
        assert_eq!(plain_mapper.map(1031, 115.8, 1031), 115.8);
        for k in 1u32..=31 {
            let tick = 1031 + k * 16;
            let now = 115.8 + (k as f64) * 16.0;
            let _ = plain_mapper.map(tick, now, tick);
        }
        let u_plain = plain_mapper.map(1015, 115.8 + 31.0 * 16.0, 1031 + 31 * 16);
        assert!(
            u_plain >= 100.0 && u_plain <= 115.8,
            "P1-R9-03: Unpinned mapper must preserve [100.0, 115.8] after 31 anchors (got {u_plain})"
        );

        // P2-R8-03 (Full 2^32 ms wrap alias guard): after exactly 2^32 ms, raw tick 1000 MUST NOT
        // return the 49.7-day-old 100.0 ms cached value!
        let mut wrap_mapper = Win32MsgClockMapper::new();
        let w1 = wrap_mapper.map_and_pin_boundary(1000, 100.0, 1000);
        assert_eq!(w1, 100.0);
        let full_wrap_now = 100.0 + 4_294_967_296.0;
        let w2 = wrap_mapper.map_and_pin(1000, full_wrap_now, 1000);
        assert!(
            (w2 - full_wrap_now).abs() < 1e-3,
            "P2-R8-03: Full 2^32ms wrap must evict 49.7-day-old cache entry (got {w2})"
        );

        // Exact half-range difference (0x8000_0000 = i32::MIN): MUST NOT panic/overflow!
        let mut half_mapper = Win32MsgClockMapper::new();
        let h1 = half_mapper.map(0, 100.0, 0);
        let h2 = half_mapper.map(0x8000_0000, 2_147_483_748.0, 0x8000_0000);
        assert!(h2 >= h1);

        // 24.86-day signed i32 boundary & 49.7-day u32 rollover
        let t_24d = convert_win32_msg_time_anchored(0x7FFF_FFFA, 2_147_483_660.0, 0x8000_0006);
        assert!((t_24d - 2_147_483_648.0).abs() < 1e-6);
        let t_49d = convert_win32_msg_time_anchored(0xFFFF_FFFC, 4_294_967_310.0, 0x0000_0008);
        assert!((t_49d - 4_294_967_298.0).abs() < 1e-6);

        // Cross-rollover progression in Win32MsgClockMapper
        let mut r_mapper = Win32MsgClockMapper::new();
        let r1 = r_mapper.map_and_pin_boundary(0xFFFF_FFFC, 4_294_967_300.0, 0xFFFF_FFFC);
        let r2 = r_mapper.map(0x0000_000C, 4_294_967_308.4, 0x0000_000C);
        let r3 = r_mapper.map_and_pin(0xFFFF_FFFC, 4_294_967_308.4, 0x0000_000C);
        assert_eq!(r1, r3);
        assert!(r2 >= r1);
    }

    #[test]
    fn bounded_pointer_queue_preserves_buttons_and_reports_movement_eviction_for_f3() {
        // P1-R9-03 Part B + P1-R10-02: Down(A)#1, Up(A)#2, Move(B)#3, + 510 Move(A)#4..513:
        // Evicting Move(B)#3 preserves button events AND MUST report movement_evicted=true
        // with max_evicted_seq=3 and max_evicted_ts_ms=Some(12.0) so epoch filter fails closed!
        let mut q: BoundedPointerQueue<&'static str> = BoundedPointerQueue::with_capacity(512);
        q.push("down_a", true, 10.0, 1);
        q.push("up_a", true, 11.0, 2);
        q.push("move_b", false, 12.0, 3);
        for i in 0u64..510 {
            q.push("move_a", false, 13.0 + i as f64, 4 + i);
        }
        let (events, meta) = q.drain();
        assert!(!meta.button_overflowed, "Moves must never evict buttons");
        assert!(meta.movement_evicted, "P1-R10-02: Evicted Move(B) MUST set movement_evicted!");
        assert_eq!(meta.max_evicted_seq, 3);
        assert_eq!(meta.max_evicted_ts_ms, Some(12.0));
        assert_eq!(events.len(), 512);
        assert_eq!(events[0], "down_a");
        assert_eq!(events[1], "up_a");

        // 513 pure button events must set button_overflowed = true!
        for i in 1u64..=512 {
            q.push("btn", true, i as f64, i);
        }
        // Incoming Move while 100% full of buttons drops incoming Move AND sets movement_evicted!
        q.push("move_dropped", false, 513.0, 513);
        q.push("btn_513", true, 514.0, 514);
        let (btn_events, ov_after) = q.drain();
        assert!(ov_after.button_overflowed, "513th button event must flag button_overflowed");
        assert!(ov_after.movement_evicted, "Dropped incoming Move must also flag movement_evicted");
        assert_eq!(ov_after.max_evicted_seq, 513);
        assert_eq!(btn_events.len(), 512);
        assert_eq!(*btn_events.last().unwrap(), "btn_513");
    }

    #[test]
    fn lifecycle_inbox_preserves_wake_and_display_on_across_arbitrary_display_storms() {
        // P1-R12-01 Counterexample B: Wake / DisplayOn followed by 1,000 unrelated DisplayChanged
        // events (exceeding both old 64-entry macOS and 128-entry Windows FIFO caps!) MUST NEVER
        // evict the wake or display-on state!
        let mut inbox = LifecycleInbox::new();
        inbox.record_system_asleep(false, 100.0, 10);
        inbox.record_display_asleep(false, 101.0, 11);
        inbox.record_screen_locked(false, 102.0, 12);
        for i in 0u64..1_000 {
            inbox.record_display_or_dpi_change(103.0 + i as f64, 13 + i);
        }
        let drained = inbox.take();
        assert_eq!(drained.system_asleep, Some(false), "SystemWake must survive 1000 display storms");
        assert!(drained.saw_system_wake);
        assert_eq!(drained.display_asleep, Some(false), "DisplayOn must survive 1000 display storms");
        assert_eq!(drained.screen_locked, Some(false), "SessionUnlocked must survive 1000 display storms");
        assert!(!drained.saw_screen_lock);
        assert!(drained.saw_display_or_dpi_change);
        assert_eq!(drained.latest_boundary, Some((1102.0, 1012)));
        assert!(!inbox.take().any_event(), "Inbox must be empty after take()");

        // P1-R14-01: Same-drain lock (#7) followed by unlock (#8) MUST preserve saw_screen_lock=true
        // while keeping final screen_locked=Some(false) and boundary (80.0, 8)!
        inbox.record_screen_locked(true, 70.0, 7);
        inbox.record_screen_locked(false, 80.0, 8);
        let coalesced = inbox.take();
        assert!(coalesced.saw_screen_lock, "P1-R14-01: Same-drain lock evidence must not be overwritten!");
        assert_eq!(coalesced.screen_locked, Some(false));
        assert_eq!(coalesced.latest_boundary, Some((80.0, 8)));
    }

    #[test]
    fn sanitize_display_refresh_hz_accepts_up_to_360hz_and_rejects_out_of_range() {
        assert_eq!(sanitize_display_refresh_hz(0), 60);
        assert_eq!(sanitize_display_refresh_hz(15), 60);
        assert_eq!(sanitize_display_refresh_hz(29), 60);
        assert_eq!(sanitize_display_refresh_hz(30), 30);
        assert_eq!(sanitize_display_refresh_hz(60), 60);
        assert_eq!(sanitize_display_refresh_hz(120), 120);
        assert_eq!(sanitize_display_refresh_hz(144), 144);
        assert_eq!(sanitize_display_refresh_hz(240), 240);
        assert_eq!(sanitize_display_refresh_hz(360), 360);
        assert_eq!(sanitize_display_refresh_hz(361), 60);
        assert_eq!(sanitize_display_refresh_hz(1000), 60);
    }

    #[test]
    fn public_macos_session_and_window_classifier_distinguishes_locked_unlocked_and_unavailable() {
        // P1-R14-02: Known negative session flags MUST return Locked even when sibling key or window list is missing!
        assert_eq!(
            classify_macos_session_and_windows(Some(false), None, None, 1000, false),
            OsSessionLockState::Locked
        );
        assert_eq!(
            classify_macos_session_and_windows(None, Some(false), None, 1000, false),
            OsSessionLockState::Locked
        );
        assert_eq!(
            classify_macos_session_and_windows(
                Some(false),
                None,
                Some(&[(Some("Finder"), Some(0))]),
                1000,
                false,
            ),
            OsSessionLockState::Locked
        );
        assert_eq!(
            classify_macos_session_and_windows(
                None,
                Some(false),
                Some(&[(Some("Finder"), Some(0))]),
                1000,
                false,
            ),
            OsSessionLockState::Locked
        );
        // Confirmed on-screen locking window ALSO overrides missing session keys -> Locked!
        assert_eq!(
            classify_macos_session_and_windows(
                None,
                None,
                Some(&[(Some("loginwindow"), Some(2004))]),
                1000,
                false,
            ),
            OsSessionLockState::Locked
        );
        assert_eq!(
            classify_macos_session_and_windows(
                Some(true),
                None,
                Some(&[(Some("ScreenSaverEngine"), Some(1000))]),
                1000,
                false,
            ),
            OsSessionLockState::Locked
        );
        // P1-R12-02: Missing/malformed public keys (without negative flag or locking window) -> Unavailable!
        assert_eq!(
            classify_macos_session_and_windows(
                None,
                Some(true),
                Some(&[(Some("Finder"), Some(0))]),
                1000,
                false,
            ),
            OsSessionLockState::Unavailable
        );
        assert_eq!(
            classify_macos_session_and_windows(
                Some(true),
                None,
                Some(&[(Some("Finder"), Some(0))]),
                1000,
                false,
            ),
            OsSessionLockState::Unavailable
        );
        assert_eq!(
            classify_macos_session_and_windows(Some(true), Some(true), None, 1000, false),
            OsSessionLockState::Unavailable
        );
        assert_eq!(
            classify_macos_session_and_windows(Some(true), Some(true), Some(&[]), 1000, false),
            OsSessionLockState::Unavailable
        );
        // Off-console or login not done -> Locked
        assert_eq!(
            classify_macos_session_and_windows(
                Some(false),
                Some(true),
                Some(&[(Some("Finder"), Some(0))]),
                1000,
                false,
            ),
            OsSessionLockState::Locked
        );
        assert_eq!(
            classify_macos_session_and_windows(
                Some(true),
                Some(false),
                Some(&[(Some("Finder"), Some(0))]),
                1000,
                false,
            ),
            OsSessionLockState::Locked
        );
        // P1-R13-02: Unidentified/empty owner or missing layer at/potentially at >= 1000 MUST return Unavailable!
        assert_eq!(
            classify_macos_session_and_windows(
                Some(true),
                Some(true),
                Some(&[(Some(""), Some(1000)), (Some("Finder"), Some(0))]),
                1000,
                false,
            ),
            OsSessionLockState::Unavailable,
            "P1-R13-02: Empty owner at screen-saver layer 1000 must NOT classify as Unlocked!"
        );
        assert_eq!(
            classify_macos_session_and_windows(
                Some(true),
                Some(true),
                Some(&[(None, Some(1000)), (Some("Finder"), Some(0))]),
                1000,
                false,
            ),
            OsSessionLockState::Unavailable
        );
        assert_eq!(
            classify_macos_session_and_windows(
                Some(true),
                Some(true),
                Some(&[(Some("Finder"), None), (Some("Finder"), Some(0))]),
                1000,
                false,
            ),
            OsSessionLockState::Unavailable
        );
        assert_eq!(
            classify_macos_session_and_windows(
                Some(true),
                Some(true),
                Some(&[(Some("Finder"), Some(0))]),
                1000,
                true,
            ),
            OsSessionLockState::Unavailable
        );
        // P1-R13-02: Confirmed locking evidence takes precedence over incomplete/malformed entries!
        assert_eq!(
            classify_macos_session_and_windows(
                Some(true),
                Some(true),
                Some(&[(Some(""), Some(1000)), (Some("loginwindow"), Some(2004)), (Some("Finder"), Some(0))]),
                1000,
                true,
            ),
            OsSessionLockState::Locked
        );
        assert_eq!(
            classify_macos_session_and_windows(
                Some(true),
                Some(true),
                Some(&[(Some("ScreenSaverEngine"), Some(1000)), (Some("Finder"), Some(0))]),
                1000,
                false,
            ),
            OsSessionLockState::Locked
        );
        // Active unlocked desktop (normal Finder + low-level loginwindow helper < 1000) -> Unlocked
        assert_eq!(
            classify_macos_session_and_windows(
                Some(true),
                Some(true),
                Some(&[(Some("loginwindow"), Some(8)), (Some("Finder"), Some(0))]),
                1000,
                false,
            ),
            OsSessionLockState::Unlocked
        );
    }
}
