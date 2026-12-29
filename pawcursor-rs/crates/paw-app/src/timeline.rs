//! Unified Monotonic Input, Capture-Sequenced Control & Simulation Timeline Stepper
//! (`P1-R2-01`, `P1-R2-05`, `P1-R5-01..05`, `P1-R6-01..05`, `P1-R7-01..03`).
//!
//! Guarantees:
//! 1. **Zero clock origin skew, zero sub-millisecond/first-frame inflation & ZERO stale outer pose cache (`P1-R6-05`)**:
//!    All OS pointer events and simulation steps share ONE monotonic millisecond timeline.
//!    `ctrl.step(dt, now_ms, None)` is ONLY invoked with `dt >= 1.0 ms` (bounded `[1.0 ms, 50.0 ms]`
//!    substeps), carrying `< 1.0 ms` residuals cleanly into the next frame. `TimelineStepper` keeps
//!    NO persistent outer `RigPose3D` cache — whenever ANY input event runs after the last positive
//!    timestep (or when zero elapsed time occurs), it queries `ctrl.step(0.0, step_now, None)` directly.
//! 2. **Latest-confirmed display observation migration cutoffs (`P1-R7-01`)**:
//!    `current_display_latest_confirmed_obs` tracks the **latest** confirmed `(obs_ms, obs_seq)` on
//!    the current display (updated across repeated empty drains when cursor acquisition succeeded, and
//!    NEVER updated when `GetCursorPos` failed!). On migration (`active_display != last_active_display`),
//!    both `migration_ts_cutoff_ms` and `migration_seq_cutoff` advance **BEFORE** Step 1 filtering.
//! 3. **Cross-source capture-time control sequencing (`P1-R7-03`)**:
//!    `apply_sequenced_control_actions` merges Tray, Hotkey, and U2 Preferences events by their
//!    capture-time `seq` (from the single shared `paw_platform::next_capture_seq()` counter), records
//!    the **exact** `(ts_ms, seq)` of the latest Resume transition so pre-resume clicks are rejected
//!    while post-resume clicks captured in the same pump are preserved, and signals silent cancellation.

use crate::prefs_shared::{apply_prefs_delta, PrefsDelta};
use crate::tray::{StampedTrayAction, TrayAction};
use paw_core::controller::{GrabOptions, GrabSource, PetController, SoundEvent, SoundKind};
use paw_core::rig3d::RigPose3D;
use paw_core::types::PetSettings;
use paw_core::DisplayKey;
use paw_platform::OsSessionLockState;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerInputKind {
    Move { x: f64, y: f64 },
    /// Pointer movement whose OS event provenance explicitly confirms the primary (left) button is
    /// NOT held (e.g. macOS `NSEventType::MouseMoved` or synthetic fallback with physical button UP),
    /// disarming any swallowed-`MouseUp` drag BEFORE checking the 12 px grab threshold (`P1-R10-01`).
    MoveReleased { x: f64, y: f64 },
    /// Cursor-position-only synchronization (used on resume from `Stopped` and for secondary-button
    /// drags `RightMouseDragged`/`OtherMouseDragged` on macOS): updates `ctrl.set_cursor_target`
    /// WITHOUT ever initiating, updating, or dropping a primary-button desktop grab (`P1-R11-01`).
    CursorSync { x: f64, y: f64 },
    MouseDown { button: i32, x: f64, y: f64 },
    MouseUp { button: i32 },
    Scroll { delta_y: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimestampedPointerEvent {
    /// Event-time timestamp on the single unified monotonic millisecond timeline.
    pub ts_ms: f64,
    /// Shared process-wide monotonic capture sequence (`0` = unsequenced synthetic event).
    pub capture_seq: u64,
    /// Capture-time display key of this event's coordinates (if known).
    pub display_key: Option<DisplayKey>,
    /// Capture-time logical coordinates on the originating display (preserved for ALL event kinds
    /// including `MouseUp` and `Scroll`, `P1-R5-02`).
    pub capture_pos: Option<(f64, f64)>,
    pub kind: PointerInputKind,
}

impl TimestampedPointerEvent {
    pub fn event_pos(&self) -> Option<(f64, f64)> {
        match self.kind {
            PointerInputKind::Move { x, y }
            | PointerInputKind::MoveReleased { x, y }
            | PointerInputKind::CursorSync { x, y }
            | PointerInputKind::MouseDown { x, y, .. } => Some((x, y)),
            PointerInputKind::MouseUp { .. } | PointerInputKind::Scroll { .. } => self.capture_pos,
        }
    }
}

/// Appends the `P2-08` post-`Stopped` resume cursor target resync as a strictly cursor-only
/// `PointerInputKind::CursorSync` (NEVER an ordinary `Move`), so a resumed batch containing
/// `MoveReleased -> LeftDown -> [swallowed Up] -> Scroll@(430,300)` NEVER synthesizes a phantom
/// 30 px drag or emits `YarnRub`/`YarnDrop` (`P1-R11-01`).
pub fn append_resume_cursor_sync(
    step_events: &mut Vec<TimestampedPointerEvent>,
    ts_ms: f64,
    capture_seq: u64,
    display_key: DisplayKey,
    cursor: (f64, f64),
) {
    step_events.push(TimestampedPointerEvent {
        ts_ms,
        capture_seq,
        display_key: Some(display_key),
        capture_pos: Some(cursor),
        kind: PointerInputKind::CursorSync {
            x: cursor.0,
            y: cursor.1,
        },
    });
}

/// Unified control-action variant merged across Tray, Global Hotkey, and U2 Preferences sources
/// in exact capture-sequence order (`P1-R7-03`).
#[derive(Debug, Clone, PartialEq)]
pub enum ControlActionKind {
    TogglePause,
    TriggerMeow,
    SetSize(f64),
    ToggleSound,
    ToggleInteractionSound,
    ToggleCharacterSound,
    ToggleSoundItem(SoundKind),
    SetVolume(f64),
    OpenPreferences,
    Quit,
    /// Field-specific U2 Preferences delta (`P1-R8-02`): only modifies the edited field(s)
    /// (or performs explicit `ResetDefaults`), so an unrelated U2 edit never clobbers `paused`!
    PrefsDelta(PrefsDelta),
}

#[derive(Debug, Clone, PartialEq)]
pub struct StampedControlAction {
    pub seq: u64,
    pub ts_ms: f64,
    pub kind: ControlActionKind,
}

/// Tray and preferences edits use the same field-specific updates on both platforms.
impl From<StampedTrayAction> for StampedControlAction {
    fn from(action: StampedTrayAction) -> Self {
        use ControlActionKind as Kind;
        let kind = match action.action {
            TrayAction::TogglePause => Kind::TogglePause,
            TrayAction::TriggerMeow => Kind::TriggerMeow,
            TrayAction::SetSpecies(id) => Kind::PrefsDelta(PrefsDelta::SetSpecies(id)),
            TrayAction::SetSize(size) => Kind::SetSize(size),
            TrayAction::ToggleSound => Kind::ToggleSound,
            TrayAction::ToggleInteractionSound => Kind::ToggleInteractionSound,
            TrayAction::ToggleCharacterSound => Kind::ToggleCharacterSound,
            TrayAction::ToggleSoundItem(kind) => Kind::ToggleSoundItem(kind),
            TrayAction::SetSoundItemVolume(kind, level) => {
                Kind::PrefsDelta(PrefsDelta::SetSoundItemVolume(kind, level))
            }
            TrayAction::SetVolume(level) => Kind::SetVolume(level),
            TrayAction::SetInteractionVolume(level) => {
                Kind::PrefsDelta(PrefsDelta::SetInteractionVolume(level))
            }
            TrayAction::SetCharacterVolume(level) => {
                Kind::PrefsDelta(PrefsDelta::SetCharacterVolume(level))
            }
            TrayAction::SetLanguage(lang) => Kind::PrefsDelta(PrefsDelta::SetLanguage(lang.into())),
            TrayAction::OpenPreferences => Kind::OpenPreferences,
            TrayAction::Quit => Kind::Quit,
        };
        Self { seq: action.seq, ts_ms: action.ts_ms, kind }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ControlReplayOutcome {
    pub settings_dirty: bool,
    pub open_prefs_req: bool,
    /// Exact capture sequence of the surviving `TriggerMeow` request (cleared to `None` if a
    /// subsequent Pause occurs in the same batch), enabling post-reset ordering (`P2-R8-02`, `P2-R9-01`).
    pub trigger_meow_seq: Option<u64>,
    pub quit_req: bool,
    /// `true` if ANY pause/resume transition occurred during this batch (even if initial and final
    /// `paused` states match, e.g. `Active -> Pause -> Resume -> Active`).
    pub saw_pause_transition: bool,
    /// Exact capture `(ts_ms, seq)` of the latest `paused: true -> false` resume transition inside
    /// this batch so pre-resume clicks are rejected while post-resume clicks survive (`P1-R7-03`).
    pub latest_resume_boundary: Option<(f64, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockReconcileTransition {
    Unchanged,
    BecameLocked,
    BecameUnlocked,
}

/// Resolves startup session lock state from a strictly public tri-state OS query (`P1-R12-02`):
/// fails closed (`true`) when the OS session query is `Unavailable` so an unavailable or malformed
/// initial query can NEVER be misclassified as confirmed `Unlocked`!
pub fn resolve_initial_lock_state(os_state: OsSessionLockState) -> bool {
    !matches!(os_state, OsSessionLockState::Unlocked)
}

/// Resolves startup display-sleep state from public `CGDisplayIsAsleep` (`P1-R12-01` Counterexample A):
/// fails closed (`true`) if displays are asleep or the display list could not be queried.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn resolve_initial_displays_asleep(os_displays_asleep: Option<bool>) -> bool {
    !matches!(os_displays_asleep, Some(false))
}

/// Reconciles runtime `screen_locked` state against BOTH coalesced `LifecycleInbox` notifications
/// (including per-drain `saw_screen_lock`) and authoritative public OS session state (`P1-R11-02`,
/// `P1-R12-02`, `P1-R13-01`, `P1-R14-01`):
/// - `Unavailable` NEVER clears an active lock — NEITHER a previously active `was_locked` NOR a
///   lock observed during the current drain (`saw_screen_lock == true`, even if `SessionDidBecomeActive`
///   subsequently overwrote `inbox_lock` to `Some(false)` in the same pump)!
/// - Same-tick contradictions fail closed: if EITHER the latest notification in this tick OR the
///   live public OS query indicates `Locked`, the runtime stays/becomes `Locked`.
pub fn reconcile_session_lock_state(
    was_locked: bool,
    inbox_lock: Option<bool>,
    saw_screen_lock: bool,
    os_poll: OsSessionLockState,
) -> (bool, LockReconcileTransition) {
    let effective_locked = was_locked || saw_screen_lock;
    let next = match inbox_lock {
        Some(true) => true,
        Some(false) => match os_poll {
            OsSessionLockState::Unlocked => false,
            OsSessionLockState::Locked => true,
            // P1-R13-01 & P1-R14-01: Require affirmative Unlocked confirmation before clearing
            // either a prior lock OR a lock observed earlier in this same drain!
            OsSessionLockState::Unavailable => effective_locked,
        },
        None => match os_poll {
            OsSessionLockState::Locked => true,
            OsSessionLockState::Unlocked => false,
            OsSessionLockState::Unavailable => effective_locked,
        },
    };
    let tr = if !was_locked && next {
        LockReconcileTransition::BecameLocked
    } else if was_locked && !next {
        LockReconcileTransition::BecameUnlocked
    } else {
        LockReconcileTransition::Unchanged
    };
    (next, tr)
}

/// Updates `latest_lc_boundary` after reconciliation WITHOUT overwriting an already-captured
/// notification sequence when the OS poll merely corroborated the inbox event (`P2-R13-01`):
/// - Corroborated notification (`inbox_flag == Some(next_state)` and `latest_lc_boundary.is_some()`):
///   retains the notification's exact captured `(ts_ms, seq)` so later same-pump actions
///   (`Unlock #8 -> Resume #11 -> Meow #12`) and fresh clicks survive!
/// - Independently discovered missed transition (`inbox_flag != Some(next_state)`):
///   allocates a fresh boundary via `fresh_boundary()`.
pub fn update_lifecycle_boundary_for_reconcile(
    latest_lc_boundary: &mut Option<(f64, Option<u64>)>,
    inbox_flag: Option<bool>,
    next_state: bool,
    transition: LockReconcileTransition,
    fresh_boundary: impl FnOnce() -> (f64, u64),
) {
    if transition == LockReconcileTransition::Unchanged {
        return;
    }
    if inbox_flag == Some(next_state) && latest_lc_boundary.is_some() {
        return;
    }
    let (ts, seq) = fresh_boundary();
    *latest_lc_boundary = Some(match *latest_lc_boundary {
        Some((prev_ts, prev_seq)) => (prev_ts.max(ts), Some(prev_seq.unwrap_or(0).max(seq))),
        None => (ts, Some(seq)),
    });
}

/// Unified production lifecycle reconciliation state shared by `runtime_macos.rs` and
/// `runtime_windows.rs` (`P1-R12-01`, `P1-R12-02`, `P1-R13-01`, `P1-R13-02`, `P2-R13-01`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuntimeLifecycleFlags {
    pub screen_locked: bool,
    pub session_disconnected: bool,
    pub system_asleep: bool,
    pub display_asleep: bool,
}

impl RuntimeLifecycleFlags {
    pub fn is_suspended(self) -> bool {
        self.screen_locked
            || self.session_disconnected
            || self.system_asleep
            || self.display_asleep
    }
}

/// Output of one production runtime lifecycle reconciliation step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LifecycleStepOutcome {
    pub need_epoch_reset: bool,
    pub latest_lc_boundary: Option<(f64, Option<u64>)>,
    pub saw_system_wake: bool,
    pub suspended_env: bool,
}

/// Executes the EXACT per-tick lifecycle reconciliation shared by `MacProductionRuntime::tick_once`
/// and `run_windows_production_loop` (`P1-R12-01`, `P1-R12-02`, `P1-R13-01`, `P1-R13-02`, `P2-R13-01`).
pub fn reconcile_runtime_lifecycle_tick(
    flags: &mut RuntimeLifecycleFlags,
    lc: paw_platform::LifecycleChannelState,
    poll_live_os: bool,
    os_lock_poll: OsSessionLockState,
    os_display_asleep_poll: Option<bool>,
    mut fresh_boundary: impl FnMut() -> (f64, u64),
) -> LifecycleStepOutcome {
    let mut need_epoch_reset = lc.any_event();
    let mut latest_lc_boundary: Option<(f64, Option<u64>)> =
        lc.latest_boundary.map(|(ts, seq)| (ts, Some(seq)));
    if let Some(asleep) = lc.system_asleep {
        flags.system_asleep = asleep;
    }
    if let Some(disc) = lc.session_disconnected {
        flags.session_disconnected = disc;
    }
    if poll_live_os {
        let (next_locked, lock_transition) = reconcile_session_lock_state(
            flags.screen_locked,
            lc.screen_locked,
            lc.saw_screen_lock,
            os_lock_poll,
        );
        if lock_transition != LockReconcileTransition::Unchanged {
            flags.screen_locked = next_locked;
            need_epoch_reset = true;
            update_lifecycle_boundary_for_reconcile(
                &mut latest_lc_boundary,
                lc.screen_locked,
                next_locked,
                lock_transition,
                &mut fresh_boundary,
            );
        }
        let (next_asleep, disp_transition) = reconcile_display_sleep_state(
            flags.display_asleep,
            lc.display_asleep,
            os_display_asleep_poll,
        );
        if disp_transition != LockReconcileTransition::Unchanged {
            flags.display_asleep = next_asleep;
            need_epoch_reset = true;
            update_lifecycle_boundary_for_reconcile(
                &mut latest_lc_boundary,
                lc.display_asleep,
                next_asleep,
                disp_transition,
                &mut fresh_boundary,
            );
        }
    } else {
        if let Some(locked) = lc.screen_locked {
            flags.screen_locked = locked;
        }
        if let Some(asleep) = lc.display_asleep {
            flags.display_asleep = asleep;
        }
    }
    LifecycleStepOutcome {
        need_epoch_reset,
        latest_lc_boundary,
        saw_system_wake: lc.saw_system_wake,
        suspended_env: flags.is_suspended(),
    }
}

/// Reconciles runtime display-power (`screens_asleep` / `display_off`) against BOTH coalesced
/// `LifecycleInbox` notifications and public OS display-sleep polling (`P1-R12-01`):
/// - `None` (unavailable poll) NEVER reverses an observed state.
/// - Same-tick contradictions fail closed (stays asleep if either notification or OS poll says asleep).
pub fn reconcile_display_sleep_state(
    was_asleep: bool,
    inbox_asleep: Option<bool>,
    os_poll: Option<bool>,
) -> (bool, LockReconcileTransition) {
    let next = match inbox_asleep {
        Some(true) => true,
        Some(false) => os_poll == Some(true),
        None => os_poll.unwrap_or(was_asleep),
    };
    let tr = if !was_asleep && next {
        LockReconcileTransition::BecameLocked
    } else if was_asleep && !next {
        LockReconcileTransition::BecameUnlocked
    } else {
        LockReconcileTransition::Unchanged
    };
    (next, tr)
}

/// Normalizes a macOS `NSEvent::scrollingDeltaY` packet while preserving ALL finite nonzero
/// precise-scroll deltas so packet splitting (`1 × 0.125` vs `32 × 0.00390625`) remains strictly
/// equivalent in `PetController::on_scroll` accumulation (`P2-R12-01`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn normalize_macos_scroll_delta(scrolling_delta_y: f64, has_precise_deltas: bool) -> Option<f64> {
    if !scrolling_delta_y.is_finite() {
        return None;
    }
    let norm_dy = if has_precise_deltas {
        -scrolling_delta_y * 2.0
    } else {
        -scrolling_delta_y * 40.0
    };
    if norm_dy.is_finite() && norm_dy != 0.0 {
        Some(norm_dy)
    } else {
        None
    }
}

/// Evaluates whether a surviving `TriggerMeow` request should execute AFTER lifecycle/epoch resets
/// complete in the current frame (`P2-R9-01`):
/// - `Unlock #8 -> Resume #11 -> Meow #12`: `12 > 8` -> `true` (executes AFTER reset and emits audio!)
/// - `Meow #7 -> Unlock #8`: `7 <= 8` -> `false` (pre-unlock Meow is suppressed!)
pub fn should_fire_post_reset_meow(
    meow_seq: Option<u64>,
    latest_lifecycle_seq: Option<u64>,
    paused: bool,
    suspended: bool,
) -> bool {
    if paused || suspended {
        return false;
    }
    match (meow_seq, latest_lifecycle_seq) {
        (Some(ms), Some(ls)) => ms > ls,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// Replays Tray, Hotkey, and U2 Preferences actions in exact capture-sequence order (`P1-R7-03`, `P1-R8-02`, `P2-R8-02`, `P2-R9-01`):
/// - Field-specific `PrefsDelta` guarantees an unrelated U2 edit (e.g. volume slider) never undoes Pause.
/// - `TriggerMeow` is gated strictly by `!settings.paused` AT its capture sequence and cleared if a
///   subsequent Pause occurs later in the same drain (`P2-R8-02`).
pub fn apply_sequenced_control_actions(
    settings: &mut PetSettings,
    mut actions: Vec<StampedControlAction>,
) -> ControlReplayOutcome {
    actions.sort_by_key(|a| a.seq);
    let mut out = ControlReplayOutcome::default();
    for act in actions {
        let prev_paused = settings.paused;
        match act.kind {
            ControlActionKind::TogglePause => {
                settings.paused = !settings.paused;
                out.settings_dirty = true;
            }
            ControlActionKind::TriggerMeow => {
                // P2-R8-02 & P2-R9-01: Record exact capture seq if active at this capture sequence!
                if !settings.paused {
                    out.trigger_meow_seq = Some(act.seq);
                }
            }
            ControlActionKind::SetSize(sz) => {
                settings.size = sz;
                out.settings_dirty = true;
            }
            ControlActionKind::ToggleSound => {
                settings.sound_enabled = !settings.sound_enabled;
                out.settings_dirty = true;
            }
            ControlActionKind::ToggleInteractionSound => {
                settings.interaction_sound_enabled = !settings.interaction_sound_enabled;
                out.settings_dirty = true;
            }
            ControlActionKind::ToggleCharacterSound => {
                settings.character_sound_enabled = !settings.character_sound_enabled;
                out.settings_dirty = true;
            }
            ControlActionKind::ToggleSoundItem(kind) => {
                let item = settings.sound_mut(kind);
                item.enabled = !item.enabled;
                out.settings_dirty = true;
            }
            ControlActionKind::SetVolume(vol) => {
                if vol.is_finite() {
                    let clamped = vol.clamp(0.0, 1.0);
                    settings.volume = clamped;
                    settings.sound_enabled = clamped > 0.01;
                    out.settings_dirty = true;
                }
            }
            ControlActionKind::OpenPreferences => {
                out.open_prefs_req = true;
            }
            ControlActionKind::Quit => {
                out.quit_req = true;
            }
            ControlActionKind::PrefsDelta(delta) => {
                if let PrefsDelta::SetSpecies(id) = delta {
                    if settings.species_id == id || paw_core::species::species_by_id(id).is_none() {
                        continue;
                    }
                    // A shortcut captured before the switch must not play the next pet's voice.
                    out.trigger_meow_seq = None;
                }
                apply_prefs_delta(settings, delta);
                out.settings_dirty = true;
            }
        }
        if settings.paused != prev_paused {
            out.saw_pause_transition = true;
            if !prev_paused && settings.paused {
                // P2-R8-02: Any earlier pre-pause Meow request in this batch is canceled by Pause!
                out.trigger_meow_seq = None;
            } else if prev_paused && !settings.paused {
                out.latest_resume_boundary = Some((act.ts_ms, act.seq));
            }
        }
    }
    out
}

/// Persistent monotonic simulation clock, irreversible epoch filter, and desktop drag tracker.
/// Keeps NO persistent outer `RigPose3D` cache (`P1-R6-05`).
pub struct TimelineStepper {
    /// Cumulative monotonic simulation time actually stepped through `ctrl.step(...)`.
    sim_clock_ms: f64,
    /// Monotonic watermark of the latest applied event or step timestamp (prevents any backwards jump).
    monotonic_watermark_ms: f64,
    /// Strictly non-decreasing authoritative lifecycle boundary (lock/sleep/wake/reconfig/resume).
    lifecycle_cutoff_ms: f64,
    /// Strictly non-decreasing capture-sequence boundary paired with lifecycle/resume notifications (`0` = unset).
    lifecycle_cutoff_seq: u64,
    /// Latest dropped foreign-display timestamp across drains.
    foreign_ts_cutoff_ms: Option<f64>,
    /// Persistent migration timestamp boundary advanced BEFORE filtering whenever `active_display_key`
    /// changes across drains (`P1-R6-01`, `P1-R7-01`).
    migration_ts_cutoff_ms: Option<f64>,
    /// Persistent migration capture-sequence boundary paired with confirmed display observations (`P1-R7-01`).
    migration_seq_cutoff: u64,
    /// Highest timestamp of any accepted event so far.
    max_accepted_ts_ms: Option<f64>,
    /// Last active display key observed by `filter_and_advance_epoch`.
    last_active_display: Option<DisplayKey>,
    /// **Latest** confirmed `(obs_ms, obs_seq)` while active on `last_active_display` (`P1-R7-01`):
    /// updated on EVERY confirmed tick (including repeated empty drains!), never updated when a
    /// cursor probe fails (`None`). When leaving that display, any event from an earlier visit to
    /// another display strictly predates this latest confirmed observation!
    current_display_latest_confirmed_obs: Option<(f64, u64)>,
    drag_down_pt: Option<(f64, f64)>,
}

impl TimelineStepper {
    pub fn new(initial_now_ms: f64) -> Self {
        Self {
            sim_clock_ms: initial_now_ms,
            monotonic_watermark_ms: initial_now_ms,
            lifecycle_cutoff_ms: initial_now_ms,
            lifecycle_cutoff_seq: 0,
            foreign_ts_cutoff_ms: None,
            migration_ts_cutoff_ms: None,
            migration_seq_cutoff: 0,
            max_accepted_ts_ms: None,
            last_active_display: None,
            current_display_latest_confirmed_obs: None,
            drag_down_pt: None,
        }
    }

    pub fn sim_clock_ms(&self) -> f64 {
        self.sim_clock_ms
    }

    pub fn reset_drag(&mut self) {
        self.drag_down_pt = None;
    }

    #[cfg(test)]
    pub fn is_drag_armed(&self) -> bool {
        self.drag_down_pt.is_some()
    }

    /// Handles `BoundedPointerQueue` overflow (`P1-R9-03`, `P1-R10-02`):
    /// When ANY pointer packet (movement or button transition) was evicted before drain, an
    /// intermediate foreign-display crossing or `MouseUp` may have been lost. Fails closed by
    /// advancing the irreversible lifecycle epoch boundary to `(max_evicted_ts_ms, max_evicted_seq)`,
    /// disarming drag, and canceling active transient interactions silently. Returns `true` when
    /// overflow occurred so the caller also bumps `DisplayEpoch`.
    pub fn apply_pointer_queue_overflow(
        &mut self,
        meta: paw_platform::QueueOverflowMeta,
        fallback_now_ms: f64,
        ctrl: &mut PetController,
    ) -> bool {
        if !meta.any_overflow() {
            return false;
        }
        let cutoff_ts = meta.max_evicted_ts_ms.unwrap_or(fallback_now_ms);
        let cutoff_seq = if meta.max_evicted_seq > 0 {
            Some(meta.max_evicted_seq)
        } else {
            None
        };
        self.record_lifecycle_epoch_boundary(cutoff_ts, cutoff_seq);
        self.drag_down_pt = None;
        ctrl.cancel_all_transient_interactions_silent();
        true
    }

    /// Reconciles live physical primary-button state after stepping frame events (`P1-R9-03`):
    /// if the OS reports the left mouse button is physically UP (e.g. an AppKit nested control
    /// tracking loop swallowed `LeftMouseUp`), immediately disarms `drag_down_pt` and releases
    /// any active `DesktopPointer` grab so a subsequent >12 px move can NEVER create a phantom grab.
    pub fn reconcile_physical_left_button(
        &mut self,
        left_button_down: bool,
        ctrl: &mut PetController,
    ) -> Vec<SoundEvent> {
        if !left_button_down && (self.drag_down_pt.is_some() || ctrl.is_grabbing()) {
            self.drag_down_pt = None;
            if ctrl.is_grabbing() {
                ctrl.end_grab(Some(GrabSource::DesktopPointer));
                return ctrl.drain_sound_events().collect();
            }
        }
        Vec::new()
    }

    /// Re-anchors the simulation clock forward (never backward!) after a `Stopped` pause/sleep gap
    /// or epoch reset, clearing drag tracking state.
    pub fn resync_clock(&mut self, now_ms: f64) {
        if now_ms.is_finite() && now_ms > self.sim_clock_ms {
            self.sim_clock_ms = now_ms;
            self.monotonic_watermark_ms = self.monotonic_watermark_ms.max(now_ms);
        }
        self.drag_down_pt = None;
    }

    /// Persists an IRREVERSIBLE authoritative lifecycle epoch boundary (lock/unlock/sleep/wake/
    /// display-reconfig/manual-resume/coalesced-pause-resume) across ALL future drains (`P1-R2-05`, `P1-R7-03`).
    pub fn record_lifecycle_epoch_boundary(
        &mut self,
        boundary_ts_ms: f64,
        boundary_seq: Option<u64>,
    ) {
        if boundary_ts_ms.is_finite() {
            self.lifecycle_cutoff_ms = self.lifecycle_cutoff_ms.max(boundary_ts_ms);
        }
        if let Some(seq) = boundary_seq {
            if seq > 0 {
                self.lifecycle_cutoff_seq = self.lifecycle_cutoff_seq.max(seq);
            }
        }
        self.drag_down_pt = None;
    }

    /// Filters a capture-ordered OS event batch for `active_display_key`, given optional confirmed
    /// display observation `confirmed_display_obs: Option<(obs_ms, obs_seq)>` (`None` when OS cursor
    /// acquisition failed, `P1-R7-01`), returning `(kept_events, crossed_foreign_display)`.
    pub fn filter_and_advance_epoch(
        &mut self,
        events: Vec<TimestampedPointerEvent>,
        active_display_key: DisplayKey,
        confirmed_display_obs: Option<(f64, u64)>,
    ) -> (Vec<TimestampedPointerEvent>, bool) {
        // Step 0 (`P1-R6-01`, `P1-R7-01`): If active display changed since the previous drain,
        // advance migration boundaries from BOTH `max_accepted_ts_ms` AND the departed display's
        // LATEST confirmed observation (`current_display_latest_confirmed_obs`) BEFORE Step 1!
        let migrated_display =
            matches!(self.last_active_display, Some(prev) if prev != active_display_key);
        if migrated_display {
            let mut next_mig = self.migration_ts_cutoff_ms.unwrap_or(f64::NEG_INFINITY);
            if let Some(prev_max) = self.max_accepted_ts_ms {
                next_mig = next_mig.max(prev_max);
            }
            if let Some((prev_obs_ms, prev_obs_seq)) = self.current_display_latest_confirmed_obs {
                if prev_obs_ms.is_finite() {
                    next_mig = next_mig.max(prev_obs_ms);
                }
                if prev_obs_seq > 0 {
                    self.migration_seq_cutoff = self.migration_seq_cutoff.max(prev_obs_seq);
                }
            }
            if next_mig.is_finite() {
                self.migration_ts_cutoff_ms = Some(next_mig);
            }
            self.drag_down_pt = None;
            self.current_display_latest_confirmed_obs = confirmed_display_obs
                .filter(|(t, _)| t.is_finite());
        } else if let Some((obs_ms, obs_seq)) = confirmed_display_obs.filter(|(t, _)| t.is_finite())
        {
            // P1-R7-01: Update LATEST confirmed observation on every confirmed tick (including
            // repeated empty observations on the same display!), never when probe failed (`None`).
            self.current_display_latest_confirmed_obs =
                Some(match self.current_display_latest_confirmed_obs {
                    Some((prev_ms, prev_seq)) => (prev_ms.max(obs_ms), prev_seq.max(obs_seq)),
                    None => (obs_ms, obs_seq),
                });
        }

        let prev_foreign_cutoff = self.foreign_ts_cutoff_ms;
        let active_migration_cutoff = self.migration_ts_cutoff_ms;
        let active_migration_seq = self.migration_seq_cutoff;

        // Step 1: Reject obsolete packets FIRST so stale delayed packets can never trigger
        // a spurious foreign crossing or invalidate fresh destination input (`P1-R5-01` #1).
        let candidates: Vec<TimestampedPointerEvent> = events
            .into_iter()
            .filter(|ev| {
                if !ev.ts_ms.is_finite() {
                    return false;
                }
                if ev.ts_ms < self.lifecycle_cutoff_ms {
                    return false;
                }
                if ev.capture_seq > 0
                    && self.lifecycle_cutoff_seq > 0
                    && ev.capture_seq <= self.lifecycle_cutoff_seq
                {
                    return false;
                }
                if let Some(prev_ft) = prev_foreign_cutoff {
                    if ev.ts_ms < prev_ft {
                        return false;
                    }
                }
                if let Some(mig_cut) = active_migration_cutoff {
                    if ev.ts_ms < mig_cut {
                        return false;
                    }
                }
                if ev.capture_seq > 0
                    && active_migration_seq > 0
                    && ev.capture_seq <= active_migration_seq
                {
                    return false;
                }
                true
            })
            .collect();

        // Step 2: Scan ONLY non-obsolete candidates in capture order for foreign-display crossings.
        let mut last_foreign_idx: Option<usize> = None;
        let mut max_foreign_ts_this_batch: Option<f64> = None;
        for (idx, ev) in candidates.iter().enumerate() {
            if let Some(dk) = ev.display_key {
                if dk != active_display_key {
                    last_foreign_idx = Some(idx);
                    max_foreign_ts_this_batch = Some(match max_foreign_ts_this_batch {
                        Some(cur) => cur.max(ev.ts_ms),
                        None => ev.ts_ms,
                    });
                }
            }
        }

        let crossed_foreign = last_foreign_idx.is_some();
        if let Some(ft) = max_foreign_ts_this_batch {
            self.foreign_ts_cutoff_ms = Some(match self.foreign_ts_cutoff_ms {
                Some(cur) => cur.max(ft),
                None => ft,
            });
            self.drag_down_pt = None;
        }

        let kept: Vec<TimestampedPointerEvent> = candidates
            .into_iter()
            .enumerate()
            .filter(|(idx, ev)| {
                if let Some(lfi) = last_foreign_idx {
                    if *idx <= lfi {
                        return false;
                    }
                    if let Some(ft) = max_foreign_ts_this_batch {
                        if ev.ts_ms < ft {
                            return false;
                        }
                    }
                }
                if let Some(dk) = ev.display_key {
                    if dk != active_display_key {
                        return false;
                    }
                }
                true
            })
            .map(|(_, ev)| ev)
            .collect();

        // Step 3: Post-filter watermark updates.
        if migrated_display {
            if let Some(dest_min) = kept.iter().map(|e| e.ts_ms).reduce(f64::min) {
                self.migration_ts_cutoff_ms = Some(match self.migration_ts_cutoff_ms {
                    Some(cur) => cur.max(dest_min),
                    None => dest_min,
                });
            }
        }
        self.last_active_display = Some(active_display_key);

        if let Some(batch_max) = kept.iter().map(|e| e.ts_ms).reduce(f64::max) {
            self.max_accepted_ts_ms = Some(match self.max_accepted_ts_ms {
                Some(cur) => cur.max(batch_max),
                None => batch_max,
            });
        }

        (kept, crossed_foreign)
    }

    /// Steps `ctrl` chronologically without sub-millisecond or first-frame `dt` inflation (`P1-R2-01`)
    /// and with ZERO persistent outer pose cache (`P1-R6-05`).
    pub fn step_chronological(
        &mut self,
        ctrl: &mut PetController,
        mut events: Vec<TimestampedPointerEvent>,
        frame_now_ms: f64,
        active_input: bool,
    ) -> (RigPose3D, Vec<SoundEvent>) {
        let target_ms = if frame_now_ms.is_finite() {
            frame_now_ms.max(self.monotonic_watermark_ms)
        } else {
            self.monotonic_watermark_ms
        };
        if target_ms - self.sim_clock_ms > 250.0 {
            self.sim_clock_ms = (target_ms - 250.0).max(self.sim_clock_ms);
        }

        events.sort_by(|a, b| {
            a.ts_ms
                .total_cmp(&b.ts_ms)
                .then_with(|| a.capture_seq.cmp(&b.capture_seq))
        });

        let mut sounds = Vec::new();
        let mut latest_step_pose: Option<RigPose3D> = None;

        for ev in events {
            let ev_ts = if ev.ts_ms.is_finite() {
                ev.ts_ms.clamp(self.monotonic_watermark_ms, target_ms)
            } else {
                self.monotonic_watermark_ms
            };

            // Integrate a free-moving cat using the sample at the end of this
            // interval. Waiting for another tick adds one full frame of lag
            // when move events and display refreshes share a timestamp. Keep
            // drags, clicks, and catch-up steps in their original order.
            let mut sampled_motion = false;
            while ev_ts - self.sim_clock_ms >= 1.0 {
                let rem = ev_ts - self.sim_clock_ms;
                let step_ms = rem.min(50.0);
                self.sim_clock_ms += step_ms;
                let step_now = self.sim_clock_ms.max(self.monotonic_watermark_ms);
                self.monotonic_watermark_ms = step_now;
                if active_input
                    && rem <= 1000.0 / 30.0 + 0.001
                    && self.drag_down_pt.is_none()
                    && !ctrl.is_grabbing()
                {
                    if let PointerInputKind::Move { x, y } | PointerInputKind::MoveReleased { x, y } = ev.kind
                    {
                        ctrl.set_cursor_target(x, y, step_now);
                        sampled_motion = true;
                    }
                }
                latest_step_pose = Some(ctrl.step(step_ms / 1000.0, step_now, None));
                sounds.extend(ctrl.drain_sound_events());
            }

            if !active_input {
                self.drag_down_pt = None;
                continue;
            }

            if sampled_motion {
                continue;
            }
            let apply_ts = ev_ts.max(self.monotonic_watermark_ms);
            self.monotonic_watermark_ms = apply_ts;
            latest_step_pose = None;
            match ev.kind {
                PointerInputKind::Move { x, y } => {
                    ctrl.set_cursor_target(x, y, apply_ts);
                    if let Some((dx0, dy0)) = self.drag_down_pt {
                        if !ctrl.is_grabbing() && (x - dx0).hypot(y - dy0) >= 12.0 {
                            let _ = ctrl.start_grab(
                                (x, y),
                                GrabOptions {
                                    height: 2.0,
                                    dy: 0.0,
                                    source: GrabSource::DesktopPointer,
                                },
                            );
                        }
                        if ctrl.is_grabbing() {
                            ctrl.update_grab_target((x, y));
                        }
                    }
                }
                PointerInputKind::MoveReleased { x, y } => {
                    ctrl.set_cursor_target(x, y, apply_ts);
                    // P1-R10-01: Movement provenance confirms left button is UP (e.g. macOS
                    // `NSEventType::MouseMoved` after a nested tracking loop swallowed `LeftMouseUp`,
                    // or synthetic cursor fallback with physical button UP). Disarm BEFORE the
                    // 12 px grab check so click semantics are preserved with ZERO phantom grab,
                    // ZERO YarnRub, and ZERO YarnDrop!
                    self.drag_down_pt = None;
                    if ctrl.is_grabbing() {
                        ctrl.end_grab(Some(GrabSource::DesktopPointer));
                    }
                }
                PointerInputKind::CursorSync { x, y } => {
                    // P1-R11-01: Strictly cursor-target-only synchronization (resume from Stopped,
                    // or macOS Right/OtherMouseDragged). Never arms, triggers, or drops a desktop grab!
                    ctrl.set_cursor_target(x, y, apply_ts);
                }
                PointerInputKind::MouseDown { button, x, y } => {
                    if button == 0 {
                        self.drag_down_pt = Some((x, y));
                    }
                    ctrl.on_mouse_down(button, x, y, apply_ts);
                }
                PointerInputKind::MouseUp { button } => {
                    // P2-R10-02: Only primary (left) button release disarms or ends a desktop
                    // left-button grab; right/middle button release must never drop an active grab!
                    if button == 0 {
                        self.drag_down_pt = None;
                        ctrl.end_grab(Some(GrabSource::DesktopPointer));
                    }
                }
                PointerInputKind::Scroll { delta_y } => {
                    ctrl.on_scroll(delta_y, apply_ts);
                }
            }
            sounds.extend(ctrl.drain_sound_events());
        }

        while target_ms - self.sim_clock_ms >= 1.0 {
            let rem = target_ms - self.sim_clock_ms;
            let step_ms = rem.min(50.0);
            self.sim_clock_ms += step_ms;
            let step_now = self.sim_clock_ms.max(self.monotonic_watermark_ms);
            self.monotonic_watermark_ms = step_now;
            latest_step_pose = Some(ctrl.step(step_ms / 1000.0, step_now, None));
            sounds.extend(ctrl.drain_sound_events());
        }

        let pose = match latest_step_pose {
            Some(p) => p,
            None => {
                let step_now = self.sim_clock_ms.max(self.monotonic_watermark_ms);
                ctrl.step(0.0, step_now, None)
            }
        };
        (pose, sounds)
    }
}

/// Resolves the authoritative destination cursor position strictly from surviving destination events
/// (or live OS pointer if it lies on `active_display_key`), never from rejected foreign events (`P1-R5-02`).
pub fn resolve_authoritative_dest_cursor(
    filtered_events: &[TimestampedPointerEvent],
    live_cursor_on_active_display: Option<(f64, f64)>,
    fallback_cursor: (f64, f64),
) -> (f64, f64) {
    for ev in filtered_events.iter().rev() {
        if let Some(pos) = ev.event_pos() {
            return pos;
        }
    }
    live_cursor_on_active_display.unwrap_or(fallback_cursor)
}

/// Reconciles confirmed display/cursor state during a lifecycle reset when live OS cursor acquisition
/// (`GetCursorPos`) fails (`P1-R6-02`): preserves the last confirmed display & cursor instead of
/// fabricating `(0, 0)`, and flags `pending_reanchor = true` until a valid cursor read succeeds.
#[allow(dead_code)]
pub fn resolve_reset_anchor_on_cursor_probe(
    cursor_acquired: Option<(DisplayKey, (f64, f64))>,
    confirmed_display: DisplayKey,
    confirmed_cursor: (f64, f64),
) -> (DisplayKey, (f64, f64), bool) {
    match cursor_acquired {
        Some((disp, pt)) => (disp, pt, false),
        None => (confirmed_display, confirmed_cursor, true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paw_core::types::ClipId;
    use paw_platform::Win32MsgClockMapper;

    #[test]
    fn interleaved_switches_route_edits_to_the_pet_selected_at_capture_time() {
        use paw_core::species::{BLACK_CAT_ID, ORANGE_CAT_ID};
        let tray = |seq, action| StampedTrayAction { seq, ts_ms: seq as f64, action }.into();
        let prefs = |seq, delta| StampedControlAction {
            seq, ts_ms: seq as f64, kind: ControlActionKind::PrefsDelta(delta),
        };
        let mut settings = PetSettings::default();
        let out = apply_sequenced_control_actions(&mut settings, vec![
            prefs(8, PrefsDelta::SetSpecies(BLACK_CAT_ID)),
            tray(6, TrayAction::ToggleSoundItem(SoundKind::Meow)),
            tray(3, TrayAction::SetSpecies(ORANGE_CAT_ID)),
            prefs(4, PrefsDelta::SetSize(1.3)),
            tray(1, TrayAction::SetSize(0.75)),
            tray(2, TrayAction::TriggerMeow),
            prefs(5, PrefsDelta::SetSoundItemVolume(SoundKind::Purr, 0.23)),
            tray(7, TrayAction::SetSoundItemVolume(SoundKind::Drag, 0.39)),
        ]);
        assert!(out.settings_dirty && out.trigger_meow_seq.is_none());
        assert_eq!(settings.species_id, BLACK_CAT_ID);
        assert_eq!(settings.size, 0.75);
        assert!(settings.sound(SoundKind::Meow).enabled);
        assert_eq!(settings.sound(SoundKind::Purr).volume, 1.);
        assert_eq!(settings.sound(SoundKind::Drag).volume, 0.39);
        settings.switch_species(ORANGE_CAT_ID);
        assert_eq!(settings.size, 1.3);
        assert!(!settings.sound(SoundKind::Meow).enabled);
        assert_eq!(settings.sound(SoundKind::Purr).volume, 0.23);
        assert_eq!(settings.sound(SoundKind::Drag).volume, 0.39);
    }

    #[test]
    fn individual_tray_and_window_edits_replay_in_capture_order_under_mute() {
        let tray = |seq, action| StampedTrayAction { seq, ts_ms: seq as f64, action }.into();
        let prefs = |seq, delta| StampedControlAction {
            seq, ts_ms: seq as f64, kind: ControlActionKind::PrefsDelta(delta),
        };
        let mut settings = PetSettings {
            sound_enabled: false, interaction_sound_enabled: false, character_sound_enabled: false,
            volume: 0.39, interaction_volume: 0.71, character_volume: 0.83,
            ..PetSettings::default()
        };
        let mut expected = settings.clone();
        for (index, kind) in SoundKind::ALL.into_iter().enumerate() {
            let volume = index as f64 * 0.17;
            let enabled = index % 2 == 1;
            let result = apply_sequenced_control_actions(&mut settings, vec![
                tray(4, TrayAction::ToggleSoundItem(kind)),
                prefs(1, PrefsDelta::SetSoundItemEnabled(kind, !enabled)),
                tray(3, TrayAction::SetSoundItemVolume(kind, volume)),
                prefs(2, PrefsDelta::SetSoundItemVolume(kind, 0.97)),
            ]);
            expected.sound_mut(kind).enabled = enabled;
            expected.sound_mut(kind).volume = volume;
            assert!(result.settings_dirty);
            assert_eq!(settings, expected);
        }
    }

    #[test]
    fn tray_and_preferences_mix_in_order_without_changing_mute_or_language_implicitly() {
        use crate::prefs_shared::sound_group_titles;
        let tray = |seq, action| StampedTrayAction { seq, ts_ms: seq as f64, action }.into();
        let prefs = |seq, delta| StampedControlAction {
            seq, ts_ms: seq as f64, kind: ControlActionKind::PrefsDelta(delta),
        };
        let mut settings = PetSettings {
            sound_enabled: false,
            interaction_sound_enabled: false,
            volume: 0.39,
            ..PetSettings::default()
        };
        let result = apply_sequenced_control_actions(&mut settings, vec![
            tray(5, TrayAction::SetLanguage("zh")),
            prefs(4, PrefsDelta::SetCharacterVolume(0.68)),
            tray(3, TrayAction::SetCharacterVolume(0.5)),
            tray(2, TrayAction::SetInteractionVolume(0.25)),
            prefs(1, PrefsDelta::SetInteractionVolume(0.9)),
        ]);
        assert!(result.settings_dirty);
        assert_eq!(settings.volume, 0.39);
        assert_eq!((settings.interaction_volume, settings.character_volume), (0.25, 0.68));
        assert!(!settings.sound_enabled && !settings.interaction_sound_enabled);
        assert!(settings.character_sound_enabled);
        assert_eq!(sound_group_titles(&settings), ["操作音效 25%", "黑猫声音 68%"]);
        apply_sequenced_control_actions(&mut settings, vec![
            tray(6, TrayAction::SetLanguage("en")),
            prefs(7, PrefsDelta::SetLanguage("en".into())),
            tray(8, TrayAction::SetVolume(0.5)),
        ]);
        assert_eq!(sound_group_titles(&settings), ["Interaction sounds 25%", "Cat sounds 68%"]);
        assert!(!settings.interaction_sound_enabled && settings.character_sound_enabled);
        apply_prefs_delta(&mut settings, PrefsDelta::SetLanguage("zh".into()));
        apply_prefs_delta(&mut settings, PrefsDelta::ResetDefaults);
        assert_eq!(settings.language, "zh");
        assert_eq!((settings.interaction_volume, settings.character_volume), (1.0, 1.0));
    }

    #[test]
    fn tray_and_preferences_share_independent_sound_switches() {
        use ControlActionKind as Action;
        let mut settings = PetSettings::default();
        let replay = |settings: &mut PetSettings, items: Vec<(u64, Action)>| {
            let actions = items.into_iter().map(|(seq, kind)| StampedControlAction {
                seq, ts_ms: seq as f64, kind,
            }).collect();
            assert!(apply_sequenced_control_actions(settings, actions).settings_dirty);
        };
        replay(&mut settings, vec![
            (3, Action::ToggleInteractionSound),
            (1, Action::PrefsDelta(PrefsDelta::SetInteractionSoundEnabled(false))),
            (2, Action::PrefsDelta(PrefsDelta::SetCharacterSoundEnabled(false))),
            (4, Action::ToggleSound),
        ]);
        assert!(!settings.sound_enabled);
        assert!(settings.interaction_sound_enabled);
        assert!(!settings.character_sound_enabled);

        replay(&mut settings, vec![(5, Action::SetVolume(0.25))]);
        assert!(settings.sound_enabled && settings.interaction_sound_enabled);
        assert!(!settings.character_sound_enabled);
        replay(&mut settings, vec![
            (6, Action::ToggleCharacterSound),
            (7, Action::ToggleInteractionSound),
        ]);
        assert!(settings.character_sound_enabled && !settings.interaction_sound_enabled);
        assert_eq!(settings.volume, 0.25);
        replay(&mut settings, vec![(8, Action::PrefsDelta(PrefsDelta::ResetDefaults))]);
        assert!(settings.interaction_sound_enabled && settings.character_sound_enabled);
    }

    fn test_display(id: u32) -> DisplayKey {
        DisplayKey {
            monitor_id: id,
            physical_x: 0,
            physical_y: 0,
            physical_w: 1920,
            physical_h: 1080,
            scale_milli: 2000,
            color_space_id: 1,
        }
    }

    fn mk_ev(
        ts_ms: f64,
        capture_seq: u64,
        dk: Option<DisplayKey>,
        capture_pos: Option<(f64, f64)>,
        kind: PointerInputKind,
    ) -> TimestampedPointerEvent {
        TimestampedPointerEvent {
            ts_ms,
            capture_seq,
            display_key: dk,
            capture_pos,
            kind,
        }
    }

    #[test]
    fn submillisecond_event_burst_never_inflates_controller_simulation_time() {
        let mut ctrl = PetController::new(400.0, 300.0, 17);
        let mut tl = TimelineStepper::new(0.0);
        let dk = Some(test_display(1));
        let mut seq = 1u64;
        for frame in 0..10 {
            let f_start = (frame as f64) * 8.0;
            let f_end = f_start + 8.0;
            let mut evs = Vec::new();
            for k in 1..=8 {
                let x = 400.0 + (frame as f64) * 2.0 + (k as f64) * 0.2;
                evs.push(mk_ev(
                    f_start + 7.0 + (k as f64) * 0.1,
                    seq,
                    dk,
                    Some((x, 300.0)),
                    PointerInputKind::Move { x, y: 300.0 },
                ));
                seq += 1;
            }
            let _ = tl.step_chronological(&mut ctrl, evs, f_end, true);
        }
        assert!(
            (tl.sim_clock_ms() - 79.1).abs() < 1e-6,
            "10x8ms frames with 7.1..7.8ms bursts must advance exact 79.1ms (got {:.6}ms)",
            tl.sim_clock_ms()
        );
    }

    #[test]
    fn black_cat_tracks_samples_delivered_exactly_at_frame_boundaries() {
        // OS events can arrive on the same timestamp as the render tick.
        // Exercise the real queue, including a move and press on the final sample.
        for (distance, expected) in [(240.0, 66.6), (600.0, 87.9), (1200.0, 87.9)] {
            let mut ctrl = PetController::new(300.0, 400.0, 10);
            let mut tl = TimelineStepper::new(1000.0);
            ctrl.set_cursor_target(300.0, 400.0, 1000.0);
            let dk = Some(test_display(1));
            for i in 1..=18 {
                let t = 1000.0 + i as f64 * 1000.0 / 60.0;
                let x = 300.0 + distance * i as f64 / 18.0;
                let pos = Some((x, 400.0));
                let mut events = vec![mk_ev(
                    t,
                    i,
                    dk,
                    pos,
                    PointerInputKind::MoveReleased { x, y: 400.0 },
                )];
                if i == 18 {
                    events.push(mk_ev(
                        t,
                        19,
                        dk,
                        pos,
                        PointerInputKind::MouseDown {
                            button: 0,
                            x,
                            y: 400.0,
                        },
                    ));
                }
                tl.step_chronological(&mut ctrl, events, t, true);
            }
            let gap = 300.0 + distance - ctrl.x;
            assert!((gap - expected).abs() < 1., "sweep {distance}, actual lag {gap}");
            assert_eq!(ctrl.get_active_clip(), ClipId::LeftPaw);
            assert!(ctrl.click_ripples.is_empty());
            tl.step_chronological(&mut ctrl, Vec::new(), 1467., true);
            assert!(ctrl.click_ripples.is_empty());
            tl.step_chronological(&mut ctrl, Vec::new(), 1468.5, true);
            assert_eq!(ctrl.click_ripples.len(), 1);
            assert!((ctrl.x + 48.5 - 300.0 - distance).abs() < 1.);
        }
    }

    #[test]
    fn delayed_first_input_preserves_ripple_without_clock_regression() {
        let base_ms = 500_000.0;
        let mut ctrl = PetController::new(400.0, 300.0, 7);
        let mut tl = TimelineStepper::new(base_ms);

        for i in 1..=50 {
            let _ = tl.step_chronological(&mut ctrl, Vec::new(), base_ms + (i as f64) * 50.0, true);
        }
        let click_ts = base_ms + 2510.0;
        let frame_ts = base_ms + 2520.0;
        let evs = vec![mk_ev(
            click_ts,
            1,
            Some(test_display(1)),
            Some((432.0, 310.0)),
            PointerInputKind::MouseDown {
                button: 0,
                x: 432.0,
                y: 310.0,
            },
        )];
        let (_, sounds) = tl.step_chronological(&mut ctrl, evs, frame_ts, true);
        assert_eq!(ctrl.get_active_clip(), ClipId::LeftPaw);
        assert!(ctrl.click_ripples.is_empty());
        assert!(!sounds.iter().any(|s| matches!(s, SoundEvent::PawTap { .. })));

        // Even after 2.5 s idle the paw should strike 168 ms after this click, on the
        // first simulation step crossing contact, without replaying the idle interval.
        let _ = tl.step_chronological(&mut ctrl, Vec::new(), click_ts + 167.5, true);
        assert!(ctrl.click_ripples.is_empty());
        let (_, sounds) = tl.step_chronological(&mut ctrl, Vec::new(), click_ts + 168.5, true);
        assert_eq!(ctrl.click_ripples.len(), 1);
        assert!((ctrl.click_ripples[0].started_at - (click_ts + 168.0)).abs() < 1.0);
        assert_eq!(
            sounds
                .iter()
                .filter(|s| matches!(s, SoundEvent::PawTap { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn queued_multi_event_burst_steps_chronologically_and_triggers_desktop_drag() {
        let base_ms = 120_000.0;
        let mut ctrl = PetController::new(400.0, 300.0, 9);
        let mut tl = TimelineStepper::new(base_ms);
        let dk = Some(test_display(1));

        let evs = vec![
            mk_ev(base_ms + 2.0, 1, dk, Some((400.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 400.0, y: 300.0 }),
            mk_ev(base_ms + 6.0, 2, dk, Some((408.0, 300.0)), PointerInputKind::Move { x: 408.0, y: 300.0 }),
            mk_ev(base_ms + 11.0, 3, dk, Some((425.0, 306.0)), PointerInputKind::Move { x: 425.0, y: 306.0 }),
            mk_ev(base_ms + 14.0, 4, dk, Some((460.0, 320.0)), PointerInputKind::Move { x: 460.0, y: 320.0 }),
        ];
        let (_, mut sounds) = tl.step_chronological(&mut ctrl, evs, base_ms + 16.0, true);
        assert!(ctrl.is_grabbing());
        // A drag takes over before the paw lands, so no deferred tap should fire.
        sounds.extend(
            tl.step_chronological(&mut ctrl, Vec::new(), base_ms + 220.0, true)
                .1,
        );
        assert!(ctrl.click_ripples.is_empty());
        assert!(!sounds.iter().any(|s| matches!(s, SoundEvent::PawTap { .. })));
    }

    #[test]
    fn deep_sleep_83ms_substeps_never_regress_with_midframe_input() {
        let base_ms = 800_000.0;
        let mut ctrl = PetController::new(400.0, 300.0, 11);
        let mut tl = TimelineStepper::new(base_ms);
        let evs = vec![mk_ev(
            base_ms + 65.0,
            1,
            Some(test_display(1)),
            Some((435.0, 310.0)),
            PointerInputKind::MouseDown { button: 0, x: 435.0, y: 310.0 },
        )];
        let _ = tl.step_chronological(&mut ctrl, evs, base_ms + 83.333, true);
        assert_eq!(ctrl.get_active_clip(), ClipId::LeftPaw);
        assert!(ctrl.click_ripples.is_empty());
        assert!((tl.sim_clock_ms() - (base_ms + 83.333)).abs() < 1e-4);
        let _ = tl.step_chronological(&mut ctrl, Vec::new(), base_ms + 234.0, true);
        assert_eq!(ctrl.click_ripples.len(), 1);
        assert!((ctrl.click_ripples[0].started_at - (base_ms + 233.0)).abs() <= 1.0);
    }

    #[test]
    fn epoch_filter_closes_all_round4_through_round7_counterexamples() {
        let disp_a = test_display(1);
        let disp_b = test_display(2);

        // Round 4 #1: Irreversible lifecycle boundary at 10,016ms rejects delayed B click@10,012
        {
            let mut tl = TimelineStepper::new(9_000.0);
            tl.record_lifecycle_epoch_boundary(10_016.0, Some(10));
            let batch = vec![
                mk_ev(10_012.0, 9, Some(disp_b), Some((2400.0, 400.0)), PointerInputKind::MouseDown { button: 0, x: 2400.0, y: 400.0 }),
                mk_ev(10_024.0, 11, Some(disp_b), Some((2420.0, 410.0)), PointerInputKind::Move { x: 2420.0, y: 410.0 }),
            ];
            let (kept, crossed) = tl.filter_and_advance_epoch(batch, disp_b, Some((10_025.0, 12)));
            assert!(!crossed);
            assert_eq!(kept.len(), 1);
            assert_eq!(kept[0].ts_ms, 10_024.0);
        }

        // Round 4 #2 & #3: Equal-timestamp A->B & rapid A->B->A
        {
            let mut tl = TimelineStepper::new(9_000.0);
            let batch = vec![
                mk_ev(10_010.0, 1, Some(disp_a), Some((500.0, 300.0)), PointerInputKind::Move { x: 500.0, y: 300.0 }),
                mk_ev(10_010.0, 2, Some(disp_b), Some((2400.0, 400.0)), PointerInputKind::MouseDown { button: 0, x: 2400.0, y: 400.0 }),
            ];
            let (kept, crossed) = tl.filter_and_advance_epoch(batch, disp_b, Some((10_016.0, 3)));
            assert!(crossed);
            assert_eq!(kept.len(), 1);
            assert_eq!(kept[0].display_key, Some(disp_b));
        }
        {
            let mut tl = TimelineStepper::new(9_000.0);
            let batch = vec![
                mk_ev(10_005.0, 1, Some(disp_a), Some((500.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 500.0, y: 300.0 }),
                mk_ev(10_010.0, 2, Some(disp_b), Some((2400.0, 400.0)), PointerInputKind::Move { x: 2400.0, y: 400.0 }),
                mk_ev(10_015.0, 3, Some(disp_a), Some((520.0, 310.0)), PointerInputKind::Move { x: 520.0, y: 310.0 }),
            ];
            let (kept, crossed) = tl.filter_and_advance_epoch(batch, disp_a, Some((10_016.0, 4)));
            assert!(crossed);
            assert_eq!(kept.len(), 1);
            assert_eq!(kept[0].ts_ms, 10_015.0);
        }

        // P1-R5-01 #1: Lifecycle boundary=100, fresh A MouseDown@110, delayed B Move@90
        {
            let mut tl = TimelineStepper::new(0.0);
            tl.record_lifecycle_epoch_boundary(100.0, Some(50));
            let batch = vec![
                mk_ev(110.0, 51, Some(disp_a), Some((500.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 500.0, y: 300.0 }),
                mk_ev(90.0, 48, Some(disp_b), Some((2400.0, 400.0)), PointerInputKind::Move { x: 2400.0, y: 400.0 }),
            ];
            let (kept, crossed) = tl.filter_and_advance_epoch(batch, disp_a, Some((112.0, 52)));
            assert!(!crossed);
            assert_eq!(kept.len(), 1);
            assert_eq!(kept[0].ts_ms, 110.0);
        }

        // P1-R6-01: Return-drain delayed click after B@29
        {
            let mut tl = TimelineStepper::new(0.0);
            let _ = tl.filter_and_advance_epoch(vec![], disp_a, Some((5.0, 1)));
            let (k2, _) = tl.filter_and_advance_epoch(
                vec![
                    mk_ev(20.0, 2, Some(disp_b), Some((2400.0, 300.0)), PointerInputKind::Move { x: 2400.0, y: 300.0 }),
                    mk_ev(29.0, 3, Some(disp_b), Some((2420.0, 300.0)), PointerInputKind::Move { x: 2420.0, y: 300.0 }),
                ],
                disp_b,
                Some((30.0, 4)),
            );
            assert_eq!(k2.len(), 2);
            let (k3, _) = tl.filter_and_advance_epoch(
                vec![
                    mk_ev(25.0, 5, Some(disp_a), Some((405.0, 305.0)), PointerInputKind::MouseDown { button: 0, x: 405.0, y: 305.0 }),
                    mk_ev(30.0, 6, Some(disp_a), Some((420.0, 305.0)), PointerInputKind::Move { x: 420.0, y: 305.0 }),
                ],
                disp_a,
                Some((32.0, 7)),
            );
            assert_eq!(k3.len(), 1);
            assert_eq!(k3[0].ts_ms, 30.0);
        }

        // P1-R7-01 (GPT-6.3 exact 4-drain repeated empty B observation counterexample):
        // Drain 1: A Move@10 (obs 10)
        // Drain 2: B empty (obs 22)
        // Drain 3: B empty (obs 40) -> MUST update latest confirmed B observation to 40!
        // Drain 4: A [delayed Down@25, Move@50] (obs 52) -> MUST reject Down@25 (< 40) and keep ONLY Move@50!
        {
            let mut tl = TimelineStepper::new(0.0);
            let _ = tl.filter_and_advance_epoch(
                vec![mk_ev(10.0, 1, Some(disp_a), Some((400.0, 300.0)), PointerInputKind::Move { x: 400.0, y: 300.0 })],
                disp_a,
                Some((10.0, 2)),
            );
            let _ = tl.filter_and_advance_epoch(vec![], disp_b, Some((22.0, 3)));
            let _ = tl.filter_and_advance_epoch(vec![], disp_b, Some((40.0, 4)));
            // Also verify failed cursor probe (`None`) does not corrupt or lower the confirmed 40.0 obs
            let _ = tl.filter_and_advance_epoch(vec![], disp_b, None);
            let (k4, _) = tl.filter_and_advance_epoch(
                vec![
                    mk_ev(25.0, 5, Some(disp_a), Some((405.0, 305.0)), PointerInputKind::MouseDown { button: 0, x: 405.0, y: 305.0 }),
                    mk_ev(50.0, 6, Some(disp_a), Some((415.0, 305.0)), PointerInputKind::Move { x: 415.0, y: 305.0 }),
                ],
                disp_a,
                Some((52.0, 7)),
            );
            assert_eq!(k4.len(), 1, "P1-R7-01: Delayed A Down@25 (< confirmed B obs@40) must be rejected!");
            assert_eq!(k4[0].ts_ms, 50.0);
        }

        // P1-R7-02 (Integrated Win32MsgClockMapper + TimelineStepper interleaved delayed release):
        // Pump 1: B Down raw=1000 @ (100.0, 1000) -> 100.0 (establishes migration cutoff 100.0)
        // Pump 2: B Move raw=1016 @ (108.4, 1016) -> 108.4
        // Pump 2: Delayed B Up raw=1000 @ (108.4, 1016) -> cached 100.0 -> SURVIVES cutoff & disarms drag!
        {
            let mut mapper = Win32MsgClockMapper::new();
            let mut ctrl = PetController::new(400.0, 300.0, 21);
            let mut tl = TimelineStepper::new(0.0);
            let _ = tl.filter_and_advance_epoch(vec![], disp_a, Some((50.0, 1)));

            let down_ts = mapper.map(1000, 100.0, 1000);
            let (k1, _) = tl.filter_and_advance_epoch(
                vec![mk_ev(down_ts, 10, Some(disp_b), Some((400.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 400.0, y: 300.0 })],
                disp_b,
                Some((100.0, 11)),
            );
            let _ = tl.step_chronological(&mut ctrl, k1, 100.0, true);

            let move_ts = mapper.map(1016, 108.4, 1016);
            let delayed_up_ts = mapper.map(1000, 108.4, 1016);
            assert_eq!(delayed_up_ts, 100.0);
            let (k2, _) = tl.filter_and_advance_epoch(
                vec![
                    mk_ev(move_ts, 12, Some(disp_b), Some((404.0, 300.0)), PointerInputKind::Move { x: 404.0, y: 300.0 }),
                    mk_ev(delayed_up_ts, 13, Some(disp_b), Some((404.0, 300.0)), PointerInputKind::MouseUp { button: 0 }),
                ],
                disp_b,
                Some((108.4, 14)),
            );
            assert_eq!(k2.len(), 2, "P1-R7-02: Delayed equal-tick B MouseUp must survive migration cutoff!");
            let _ = tl.step_chronological(&mut ctrl, k2, 108.4, true);

            let far_move_ts = mapper.map(1032, 124.0, 1032);
            let (k3, _) = tl.filter_and_advance_epoch(
                vec![mk_ev(far_move_ts, 15, Some(disp_b), Some((490.0, 370.0)), PointerInputKind::Move { x: 490.0, y: 370.0 })],
                disp_b,
                Some((124.0, 16)),
            );
            let _ = tl.step_chronological(&mut ctrl, k3, 124.0, true);
            assert!(!ctrl.is_grabbing(), "P1-R7-02: Survived MouseUp must disarm drag latch!");
        }

        // P1-R7-03, P1-R8-01, P1-R8-02, P1-R8-03 & P2-R8-02 integrated regressions:
        // (a) U2 Prefs Pause@10 followed by Hotkey Resume@11 -> Active (`paused=false`)
        // (b) P1-R8-02: Hotkey Pause@10 followed by unrelated U2 Volume delta@11 -> MUST stay Paused!
        // (c) P2-R8-02: Meow@9 -> Pause@10 -> Resume@11 suppresses pre-resume Meow;
        //               Pause@10 -> Resume@11 -> Meow@12 preserves post-resume Meow!
        // (d) P1-R8-01: Integrated Win32MsgClockMapper pump-start seed (1000 -> 100.0) -> Resume@20
        //               mapped via shared clock (100.0) -> Down@21 (raw tick 1000 & 1016) SURVIVES!
        // (e) P1-R8-03: Integrated unseen intermediate delayed release (Down@1000 -> Move@1031 ->
        //               Delayed Up@1015) maps inside [100.0, 115.8] and disarms drag cleanly!
        {
            // (a) Mixed-source Pause@10 -> Resume@11
            let mut settings = PetSettings::default();
            let out = apply_sequenced_control_actions(
                &mut settings,
                vec![
                    StampedControlAction {
                        seq: 11,
                        ts_ms: 51.0,
                        kind: ControlActionKind::TogglePause,
                    },
                    StampedControlAction {
                        seq: 10,
                        ts_ms: 50.0,
                        kind: ControlActionKind::PrefsDelta(PrefsDelta::SetPaused(true)),
                    },
                ],
            );
            assert!(!settings.paused);
            assert!(out.saw_pause_transition);
            assert_eq!(out.latest_resume_boundary, Some((51.0, 11)));

            // (b) P1-R8-02: Hotkey Pause@10 + unrelated U2 Volume edit@11 MUST NOT undo Pause!
            let mut s_vol = PetSettings::default();
            let out_vol = apply_sequenced_control_actions(
                &mut s_vol,
                vec![
                    StampedControlAction {
                        seq: 10,
                        ts_ms: 60.0,
                        kind: ControlActionKind::TogglePause,
                    },
                    StampedControlAction {
                        seq: 11,
                        ts_ms: 61.0,
                        kind: ControlActionKind::PrefsDelta(PrefsDelta::SetVolume(0.42)),
                    },
                ],
            );
            assert!(s_vol.paused, "P1-R8-02: Unrelated U2 volume edit must NOT undo Pause!");
            assert!((s_vol.volume - 0.42).abs() < 1e-6);
            assert_eq!(out_vol.latest_resume_boundary, None);

            // (c) P2-R8-02: Capture-ordered Meow vs Pause/Resume
            let mut s_m1 = PetSettings::default();
            let out_m1 = apply_sequenced_control_actions(
                &mut s_m1,
                vec![
                    StampedControlAction { seq: 9, ts_ms: 70.0, kind: ControlActionKind::TriggerMeow },
                    StampedControlAction { seq: 10, ts_ms: 71.0, kind: ControlActionKind::TogglePause },
                    StampedControlAction { seq: 11, ts_ms: 72.0, kind: ControlActionKind::TogglePause },
                ],
            );
            assert_eq!(out_m1.trigger_meow_seq, None, "P2-R8-02: Pre-pause Meow must be canceled by Pause!");

            let mut s_m2 = PetSettings::default();
            let out_m2 = apply_sequenced_control_actions(
                &mut s_m2,
                vec![
                    StampedControlAction { seq: 10, ts_ms: 71.0, kind: ControlActionKind::TogglePause },
                    StampedControlAction { seq: 11, ts_ms: 72.0, kind: ControlActionKind::TogglePause },
                    StampedControlAction { seq: 12, ts_ms: 73.0, kind: ControlActionKind::TriggerMeow },
                ],
            );
            assert_eq!(out_m2.trigger_meow_seq, Some(12), "P2-R8-02: Post-resume Meow must survive!");

            // (c2) P2-R9-01: Unlock #8 -> Resume #11 -> Meow #12 MUST survive epoch reset and emit SoundEvent::Meow!
            {
                let mut mctrl = PetController::new(400.0, 300.0, 37);
                let _ = mctrl.drain_sound_events();
                let mut sm = PetSettings::default();
                sm.paused = true;
                let out_u = apply_sequenced_control_actions(
                    &mut sm,
                    vec![
                        StampedControlAction { seq: 11, ts_ms: 85.0, kind: ControlActionKind::TogglePause },
                        StampedControlAction { seq: 12, ts_ms: 86.0, kind: ControlActionKind::TriggerMeow },
                    ],
                );
                // Unlock #8 epoch reset executes BEFORE post-reset Meow check:
                let unlock_seq = Some(8u64);
                mctrl.reset_for_monitor_change(400.0, 300.0, Some(2));
                assert!(
                    should_fire_post_reset_meow(out_u.trigger_meow_seq, unlock_seq, sm.paused, false),
                    "P2-R9-01: Meow #12 after Unlock #8 must survive epoch reset!"
                );
                mctrl.trigger_meow(true);
                let emitted: Vec<SoundEvent> = mctrl.drain_sound_events().collect();
                assert!(
                    emitted.iter().any(|s| matches!(s, SoundEvent::Vocal { .. })),
                    "P2-R9-01: Controller must emit SoundEvent::Vocal after post-reset trigger!"
                );
                // Negative control: Meow #7 BEFORE Unlock #8 must be suppressed!
                assert!(
                    !should_fire_post_reset_meow(Some(7), Some(8), false, false),
                    "P2-R9-01: Pre-unlock Meow #7 must not play after Unlock #8!"
                );
            }

            // (d) P1-R8-01 & P1-R9-01: Production Windows pump anchoring, dialog keyboard Resume
            // (Counterexample A), and pump-overrun inverted posting order (Counterexample B)!
            let mut win_mapper = Win32MsgClockMapper::new();
            // Pump starts at (100.0, tick=1000) and seeds mapper:
            let _seed = win_mapper.map(1000, 100.0, 1000);
            // Resume callback at seq=20 when live clock is 100.2, tick still 1000 -> maps via shared mapper to 100.0!
            let resume_ts = win_mapper.map_and_pin(1000, 100.2, 1000);
            // Subsequent Down#21 with raw tick 1000 (and another with raw tick 1016) under pump anchor (100.0, 1000):
            let down21_ts = win_mapper.map_and_pin(1000, 100.0, 1000);
            let down22_ts = win_mapper.map_and_pin(1016, 100.0, 1000);

            let mut ctrl = PetController::new(400.0, 300.0, 29);
            assert!(ctrl.start_grab(
                (440.0, 300.0),
                GrabOptions {
                    height: 2.0,
                    dy: 0.0,
                    source: GrabSource::DesktopPointer,
                },
            ));
            let _ = ctrl.drain_sound_events();

            let mut s2 = PetSettings::default();
            let out2 = apply_sequenced_control_actions(
                &mut s2,
                vec![
                    StampedControlAction { seq: 18, ts_ms: 99.0, kind: ControlActionKind::TogglePause },
                    StampedControlAction { seq: 20, ts_ms: resume_ts, kind: ControlActionKind::TogglePause },
                ],
            );
            assert_eq!(out2.latest_resume_boundary, Some((100.0, 20)));
            let mut tl = TimelineStepper::new(0.0);
            if let Some((r_ts, r_seq)) = out2.latest_resume_boundary {
                tl.record_lifecycle_epoch_boundary(r_ts, Some(r_seq));
                ctrl.cancel_all_transient_interactions_silent();
            }
            assert!(ctrl.drain_sound_events().next().is_none());
            let batch = vec![
                mk_ev(99.5, 19, Some(disp_a), Some((410.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 410.0, y: 300.0 }),
                mk_ev(down21_ts, 21, Some(disp_a), Some((420.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 420.0, y: 300.0 }),
                mk_ev(down22_ts, 22, Some(disp_a), Some((422.0, 300.0)), PointerInputKind::Move { x: 422.0, y: 300.0 }),
            ];
            let (kept, _) = tl.filter_and_advance_epoch(batch, disp_a, Some((100.5, 23)));
            assert_eq!(kept.len(), 2, "P1-R8-01: Pre-resume #19 dropped; post-resume #21 and #22 MUST survive!");
            assert_eq!(kept[0].capture_seq, 21);
            assert_eq!(kept[1].capture_seq, 22);

            // (d2) P1-R9-01 Counterexample A (delayed U2 keyboard Resume during 80ms stopped wait):
            // Previous pump anchor (100.0, 1000); next pump anchor (180.0, 1078);
            // Dialog keyboard Resume MSG.time=1016 (dispatched inside IsDialogMessageW with dispatch meta!)
            // followed by WM_INPUT Down MSG.time=1031!
            {
                let mut dm = Win32MsgClockMapper::new();
                let _ = dm.map(1000, 100.0, 1000);
                let _ = dm.map(1078, 180.0, 1078);
                let dlg_resume_ts = dm.map_and_pin(1016, 180.0, 1078);
                let post_down_ts = dm.map_and_pin(1031, 180.0, 1078);
                assert!(
                    dlg_resume_ts < 180.0 && post_down_ts > dlg_resume_ts,
                    "P1-R9-01A: Dialog keyboard Resume@1016 ({dlg_resume_ts}) must precede Down@1031 ({post_down_ts})!"
                );
                let mut dtl = TimelineStepper::new(0.0);
                dtl.record_lifecycle_epoch_boundary(dlg_resume_ts, Some(20));
                let (dk, _) = dtl.filter_and_advance_epoch(
                    vec![mk_ev(post_down_ts, 21, Some(disp_a), Some((420.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 420.0, y: 300.0 })],
                    disp_a,
                    Some((180.0, 22)),
                );
                assert_eq!(dk.len(), 1, "P1-R9-01A: Legitimate post-dialog-resume click MUST survive!");
            }

            // (d3) P1-R9-01B & P1-R10-03 (pump overrun BOTH short AND >60s modal overrun + WM_HOTKEY priority):
            // Anchor (100.0, 1000); after a >60s modal loop, Resume hotkey posts at 62031 (seq=20),
            // older Down posted at 62015 dispatches second (seq=21), valid Down@62031 dispatches third (seq=22).
            {
                let mut om = Win32MsgClockMapper::new();
                let _ = om.map(1000, 100.0, 1000);
                let hotkey_resume_ts = om.map_and_pin(62031, 100.0, 1000);
                let older_down_ts = om.map_and_pin(62015, 100.0, 1000);
                let valid_down_ts = om.map_and_pin(62031, 100.0, 1000);
                assert!(
                    older_down_ts < hotkey_resume_ts && valid_down_ts == hotkey_resume_ts,
                    "P1-R10-03: >60s overrun must keep older_down({older_down_ts}) < resume({hotkey_resume_ts}) == valid({valid_down_ts})"
                );
                let mut otl = TimelineStepper::new(0.0);
                otl.record_lifecycle_epoch_boundary(hotkey_resume_ts, Some(20));
                let (ok, _) = otl.filter_and_advance_epoch(
                    vec![
                        mk_ev(older_down_ts, 21, Some(disp_a), Some((410.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 410.0, y: 300.0 }),
                        mk_ev(valid_down_ts, 22, Some(disp_a), Some((420.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 420.0, y: 300.0 }),
                    ],
                    disp_a,
                    Some((hotkey_resume_ts, 23)),
                );
                assert_eq!(ok.len(), 1, "P1-R10-03: Older pre-resume Down@62015 MUST be dropped; post-resume Down@62031 survives!");
                assert_eq!(ok[0].capture_seq, 22);
            }

            // (d4) P1-R9-02 (macOS 80ms stopped wait delayed dispatch):
            // Resume hotkey occurred at 1010 ms (seq=20), MouseDown occurred at 1030 ms (seq=21),
            // stale pre-resume MouseDown occurred at 1005 ms (seq=19), all dispatched at 1080 ms.
            // Because macOS control callbacks now read event occurrence time (1010 ms) rather than
            // callback dispatch time (1080 ms), Down@1030 survives while stale Down@1005 is rejected!
            {
                let mut mtl = TimelineStepper::new(0.0);
                mtl.record_lifecycle_epoch_boundary(1010.0, Some(20));
                let (mk, _) = mtl.filter_and_advance_epoch(
                    vec![
                        mk_ev(1005.0, 21, Some(disp_a), Some((405.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 405.0, y: 300.0 }),
                        mk_ev(1030.0, 22, Some(disp_a), Some((420.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 420.0, y: 300.0 }),
                    ],
                    disp_a,
                    Some((1080.0, 23)),
                );
                assert_eq!(mk.len(), 1, "P1-R9-02: Occurrence-time boundary rejects 1005ms click and preserves 1030ms post-resume click!");
                assert_eq!(mk[0].capture_seq, 22);
            }

            // (e) P1-R8-03, P1-R9-03 & P2-R10-01: Integrated GPT-6.3 exact 600-iteration map+map_and_pin
            // eviction counterexample (`Down@56000` -> `Move@56031` -> 600× (map + map_and_pin) ->
            // delayed `Up@56015 >= 56000.0` disarms drag cleanly!).
            let mut im = Win32MsgClockMapper::new();
            let mut ictrl = PetController::new(400.0, 300.0, 31);
            let mut itl = TimelineStepper::new(0.0);
            let _ = im.map(1000, 1000.0, 1000);
            let _ = itl.filter_and_advance_epoch(vec![], disp_a, Some((1000.0, 1)));
            let t_down = im.map_and_pin_boundary(56000, 56000.0, 56000);
            let (ik1, _) = itl.filter_and_advance_epoch(
                vec![mk_ev(t_down, 10, Some(disp_b), Some((400.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 400.0, y: 300.0 })],
                disp_b,
                Some((56000.0, 11)),
            );
            let _ = itl.step_chronological(&mut ictrl, ik1, 56000.0, true);
            let t_move = im.map(56031, 56015.8, 56031);
            // P2-R11-01: Secondary RightDown@56031 uses map_and_pin (NOT map_and_pin_boundary!)
            // so it NEVER overwrites the primary LeftDown@56000 boundary pin!
            let _t_right_down = im.map_and_pin(56031, 56015.8, 56031);
            // Inject GPT-6.3's exact 600 interleaved `map()` + `map_and_pin()` calls!
            for k in 1u32..=600 {
                let tick = 56031 + k * 16;
                let now = 56015.8 + (k as f64) * 16.0;
                let _ = im.map(tick, now, tick);
                let _ = im.map_and_pin(tick, now, tick);
            }
            let latest_now = 56015.8 + 600.0 * 16.0;
            let latest_tick = 56031 + 600 * 16;
            let t_up = im.map_and_pin(56015, latest_now, latest_tick);
            assert!(
                t_up >= 56000.0,
                "P2-R11-01: Primary LeftDown@56000 boundary pin must survive RightDown@56031 + 600 map+map_and_pin calls (got {t_up})"
            );
            let (ik2, _) = itl.filter_and_advance_epoch(
                vec![
                    mk_ev(t_move, 12, Some(disp_b), Some((404.0, 300.0)), PointerInputKind::Move { x: 404.0, y: 300.0 }),
                    mk_ev(t_up, 13, Some(disp_b), Some((404.0, 300.0)), PointerInputKind::MouseUp { button: 0 }),
                ],
                disp_b,
                Some((latest_now, 14)),
            );
            assert_eq!(ik2.len(), 2, "P2-R10-01: Delayed Up@56015 must survive migration cutoff after 600 map+map_and_pin calls!");
            let _ = itl.step_chronological(&mut ictrl, ik2, latest_now, true);
            let t_far = im.map(latest_tick + 16, latest_now + 16.0, latest_tick + 16);
            let (ik3, _) = itl.filter_and_advance_epoch(
                vec![mk_ev(t_far, 15, Some(disp_b), Some((490.0, 370.0)), PointerInputKind::Move { x: 490.0, y: 370.0 })],
                disp_b,
                Some((latest_now + 16.0, 16)),
            );
            let _ = itl.step_chronological(&mut ictrl, ik3, latest_now + 16.0, true);
            assert!(!ictrl.is_grabbing(), "P2-R10-01: Survived delayed Up must disarm drag!");

            // (f) P1-R10-01 (Same-drain swallowed LeftMouseUp + released Move >= 12px):
            // MUST preserve click strike, NEVER start a grab, and emit ZERO YarnRub / YarnDrop!
            {
                let mut sctrl = PetController::new(400.0, 300.0, 41);
                let mut stl = TimelineStepper::new(20_000.0);
                let _ = sctrl.drain_sound_events();
                let same_drain = vec![
                    mk_ev(20_002.0, 1, Some(disp_a), Some((400.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 400.0, y: 300.0 }),
                    // Nested AppKit tracking swallowed LeftMouseUp; released pointer moved 30 px right -> MoveReleased!
                    mk_ev(20_010.0, 2, Some(disp_a), Some((430.0, 300.0)), PointerInputKind::MoveReleased { x: 430.0, y: 300.0 }),
                ];
                let (_pose, mut sounds) = stl.step_chronological(&mut sctrl, same_drain, 20_016.0, true);
                sounds.extend(stl.reconcile_physical_left_button(false, &mut sctrl));
                assert!(!stl.is_drag_armed(), "P1-R10-01: MoveReleased must disarm drag_down_pt!");
                assert!(!sctrl.is_grabbing(), "P1-R10-01: Same-drain MoveReleased must NEVER start a phantom grab!");
                assert_eq!(sctrl.get_active_clip(), ClipId::LeftPaw);
                assert!(sctrl.click_ripples.is_empty());
                sounds.extend(stl.step_chronological(&mut sctrl, Vec::new(), 20_171.0, true).1);
                assert!(
                    !sounds.iter().any(|s| matches!(s, SoundEvent::YarnRub | SoundEvent::YarnDrop)),
                    "P1-R10-01: Must emit ZERO YarnRub/YarnDrop on swallowed MouseUp (got {sounds:?})"
                );
                assert!(
                    !sctrl.click_ripples.is_empty(),
                    "P1-R10-01: Click semantics (click_ripples) must be preserved!"
                );
            }

            // (f2) P1-R11-01 (Exact production post-Stopped resume batch construction):
            // Case A: Resume -> MoveReleased(400,300) -> LeftDown(400,300) -> [tracking swallows Up] ->
            //   live cursor at (430,300) -> production `append_resume_cursor_sync(430,300)` -> physical button UP!
            //   MUST preserve active paw click-strike clip, NEVER start a grab, and emit ZERO YarnRub / YarnDrop!
            // Case B: GPT-6.3 exact Scroll@(430,300) + `append_resume_cursor_sync(430,300)` trace ->
            //   NEVER starts a grab and emits ZERO YarnRub / YarnDrop!
            {
                let mut rctrl = PetController::new(400.0, 300.0, 42);
                let mut rtl = TimelineStepper::new(25_000.0);
                let _ = rctrl.drain_sound_events();
                let mut batch_a = vec![
                    mk_ev(25_002.0, 2, Some(disp_a), Some((400.0, 300.0)), PointerInputKind::MoveReleased { x: 400.0, y: 300.0 }),
                    mk_ev(25_004.0, 3, Some(disp_a), Some((400.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 400.0, y: 300.0 }),
                ];
                append_resume_cursor_sync(&mut batch_a, 25_016.0, 4, disp_a, (430.0, 300.0));
                let (_pose, mut sounds_a) = rtl.step_chronological(&mut rctrl, batch_a, 25_016.0, true);
                sounds_a.extend(rtl.reconcile_physical_left_button(false, &mut rctrl));
                assert!(!rtl.is_drag_armed(), "P1-R11-01A: Physical button reconciliation must disarm drag!");
                assert!(!rctrl.is_grabbing(), "P1-R11-01A: Resume CursorSync must NEVER synthesize a phantom grab!");
                assert!(
                    !sounds_a.iter().any(|s| matches!(s, SoundEvent::YarnRub | SoundEvent::YarnDrop)),
                    "P1-R11-01A: Resume CursorSync must emit ZERO YarnRub/YarnDrop (got {sounds_a:?})"
                );
                let active_clip = rctrl.get_active_clip();
                assert!(
                    matches!(active_clip, ClipId::LeftPaw | ClipId::RightPaw | ClipId::BothPaws),
                    "P1-R11-01A: Active click-strike clip must be preserved (got {active_clip:?})"
                );

                let mut sctrl = PetController::new(400.0, 300.0, 42);
                let mut stl = TimelineStepper::new(25_000.0);
                let _ = sctrl.drain_sound_events();
                let mut batch_b = vec![
                    mk_ev(25_002.0, 2, Some(disp_a), Some((400.0, 300.0)), PointerInputKind::MoveReleased { x: 400.0, y: 300.0 }),
                    mk_ev(25_004.0, 3, Some(disp_a), Some((400.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 400.0, y: 300.0 }),
                    mk_ev(25_010.0, 4, Some(disp_a), Some((430.0, 300.0)), PointerInputKind::Scroll { delta_y: 8.0 }),
                ];
                let dest = resolve_authoritative_dest_cursor(&batch_b, Some((430.0, 300.0)), (400.0, 300.0));
                assert_eq!(dest, (430.0, 300.0));
                append_resume_cursor_sync(&mut batch_b, 25_016.0, 5, disp_a, dest);
                let (_pose, mut sounds_b) = stl.step_chronological(&mut sctrl, batch_b, 25_016.0, true);
                sounds_b.extend(stl.reconcile_physical_left_button(false, &mut sctrl));
                assert!(!stl.is_drag_armed());
                assert!(!sctrl.is_grabbing(), "P1-R11-01B: Resume Scroll+CursorSync must NEVER synthesize a phantom grab!");
                assert!(
                    !sounds_b.iter().any(|s| matches!(s, SoundEvent::YarnRub | SoundEvent::YarnDrop)),
                    "P1-R11-01B: Resume Scroll+CursorSync must emit ZERO YarnRub/YarnDrop (got {sounds_b:?})"
                );
            }
            // (g) P2-R10-02: Right-button MouseUp while holding left-button drag MUST NOT drop grab or emit YarnDrop!
            {
                let mut rctrl = PetController::new(400.0, 300.0, 43);
                let mut rtl = TimelineStepper::new(30_000.0);
                let (_, _) = rtl.step_chronological(
                    &mut rctrl,
                    vec![
                        mk_ev(30_002.0, 1, Some(disp_a), Some((400.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 400.0, y: 300.0 }),
                        mk_ev(30_010.0, 2, Some(disp_a), Some((435.0, 300.0)), PointerInputKind::Move { x: 435.0, y: 300.0 }),
                    ],
                    30_016.0,
                    true,
                );
                assert!(rctrl.is_grabbing());
                let (_, r_sounds) = rtl.step_chronological(
                    &mut rctrl,
                    vec![mk_ev(30_024.0, 3, Some(disp_a), Some((435.0, 300.0)), PointerInputKind::MouseUp { button: 2 })],
                    30_032.0,
                    true,
                );
                assert!(rctrl.is_grabbing(), "P2-R10-02: Right MouseUp must NOT cancel active left drag!");
                assert!(
                    !r_sounds.iter().any(|s| matches!(s, SoundEvent::YarnDrop)),
                    "P2-R10-02: Right MouseUp must NOT emit YarnDrop!"
                );
            }

            // (h) P1-R10-02 (Overflowing A -> B -> A pointer queue MUST NOT erase display-epoch boundary!):
            {
                let mut q: paw_platform::BoundedPointerQueue<TimestampedPointerEvent> =
                    paw_platform::BoundedPointerQueue::with_capacity(512);
                let mut octrl = PetController::new(400.0, 300.0, 47);
                let mut otl = TimelineStepper::new(0.0);
                // Pre-existing active grab on Display A before the overflowing burst!
                assert!(octrl.start_grab(
                    (440.0, 300.0),
                    GrabOptions { height: 2.0, dy: 0.0, source: GrabSource::DesktopPointer }
                ));
                let e1 = mk_ev(10.0, 1, Some(disp_a), Some((400.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 400.0, y: 300.0 });
                let e2 = mk_ev(11.0, 2, Some(disp_a), Some((400.0, 300.0)), PointerInputKind::MouseUp { button: 0 });
                let e3 = mk_ev(12.0, 3, Some(disp_b), Some((2400.0, 300.0)), PointerInputKind::Move { x: 2400.0, y: 300.0 });
                q.push(e1, true, e1.ts_ms, e1.capture_seq);
                q.push(e2, true, e2.ts_ms, e2.capture_seq);
                q.push(e3, false, e3.ts_ms, e3.capture_seq);
                for i in 0u64..510 {
                    let em = mk_ev(13.0 + i as f64, 4 + i, Some(disp_a), Some((410.0, 300.0)), PointerInputKind::Move { x: 410.0, y: 300.0 });
                    q.push(em, false, em.ts_ms, em.capture_seq);
                }
                let (drained, meta) = q.drain();
                assert!(otl.apply_pointer_queue_overflow(meta, 525.0, &mut octrl));
                assert!(!octrl.is_grabbing(), "P1-R10-02: Overflowing A->B->A must cancel pre-existing drag!");
                let (kept, _) = otl.filter_and_advance_epoch(drained, disp_a, Some((525.0, 520)));
                assert!(
                    !kept.iter().any(|e| e.capture_seq <= 3),
                    "P1-R10-02: Earlier clicks before evicted Move(B)#3 must be strictly rejected!"
                );
                assert_eq!(kept.len(), 510, "Fresh post-crossing Move(A) packets survive cleanly");
            }

            // (i) P1-R11-02, P1-R12-01 & P1-R12-02:
            // - Startup with locked session, sleeping displays, OR Unavailable OS query (fail-closed!)
            // - Missed lock / missed display-sleep -> silent cancellation, Stopped (0 Hz), epoch cutoff
            // - Unavailable & contradictory same-tick observations never reverse an active lock!
            // - Missed unlock / missed wake recovery restores Active with fresh epoch!
            {
                use crate::scheduler::{FrameScheduler, FrameTier, SchedulerInput};

                // 1. Startup resolution: Locked & Unavailable fail closed; only Unlocked/Some(false) starts Active!
                assert!(resolve_initial_lock_state(OsSessionLockState::Locked));
                assert!(resolve_initial_lock_state(OsSessionLockState::Unavailable));
                assert!(!resolve_initial_lock_state(OsSessionLockState::Unlocked));
                assert!(resolve_initial_displays_asleep(Some(true)));
                assert!(resolve_initial_displays_asleep(None));
                assert!(!resolve_initial_displays_asleep(Some(false)));

                // P1-R12-01 Counterexample A: System awake + session unlocked + displays ALREADY asleep at startup -> Stopped!
                let mut sleep_sched = FrameScheduler::new(120);
                let init_asleep = resolve_initial_displays_asleep(Some(true));
                let (tier_asleep_start, _, entered_asleep) = sleep_sched.evaluate(SchedulerInput {
                    paused: false,
                    screen_locked: resolve_initial_lock_state(OsSessionLockState::Unlocked),
                    display_asleep: init_asleep,
                    active_clip: ClipId::Idle,
                    has_active_ripples: false,
                    has_speech_bubble: false,
                    has_target_dot: false,
                    is_grabbing: false,
                    pet_speed_px_s: 0.0,
                    recent_input_age_sec: 0.0,
                    display_refresh_hz: 120,
                });
                assert_eq!(tier_asleep_start, FrameTier::Stopped, "P1-R12-01A: Already-asleep displays at startup must enter Stopped (0 Hz)!");
                assert!(entered_asleep);

                // Display wakes via live poll even if wake notification was lost:
                let (asleep_after_wake, tr_disp_wake) =
                    reconcile_display_sleep_state(init_asleep, None, Some(false));
                assert_eq!((asleep_after_wake, tr_disp_wake), (false, LockReconcileTransition::BecameUnlocked));
                let (tier_awake, _, _) = sleep_sched.evaluate(SchedulerInput {
                    paused: false,
                    screen_locked: false,
                    display_asleep: asleep_after_wake,
                    active_clip: ClipId::Idle,
                    has_active_ripples: false,
                    has_speech_bubble: false,
                    has_target_dot: false,
                    is_grabbing: false,
                    pet_speed_px_s: 0.0,
                    recent_input_age_sec: 0.0,
                    display_refresh_hz: 120,
                });
                assert_eq!(tier_awake, FrameTier::Active);

                // 2. P1-R12-02, P1-R13-01 & P1-R13-02: End-to-end runtime-integration test using the
                // EXACT production `reconcile_runtime_lifecycle_tick` path shared by macOS & Windows,
                // wired to `LifecycleInbox`, `classify_macos_session_and_windows`, `FrameScheduler`,
                // `AudioEngine`, `apply_sequenced_control_actions`, `TimelineStepper`, and
                // `should_fire_post_reset_meow`!
                {
                    let mut flags = RuntimeLifecycleFlags {
                        screen_locked: resolve_initial_lock_state(
                            paw_platform::classify_macos_session_and_windows(
                                Some(true),
                                Some(true),
                                Some(&[(None, Some(1000)), (Some("Finder"), Some(0))]),
                                1000,
                                false,
                            ),
                        ),
                        ..RuntimeLifecycleFlags::default()
                    };
                    assert!(
                        flags.screen_locked,
                        "P1-R13-02: Unidentified window at >= kCGScreenSaverWindowLevelKey must start Locked!"
                    );

                    let mut inbox = paw_platform::LifecycleInbox::default();
                    let mut unavail_sched = FrameScheduler::new(120);
                    let mut audio = paw_audio::AudioEngine::new(true, 0.72);
                    let mut audio_lc = paw_audio::AudioStreamLifecycle::new(3.0);
                    audio_lc.record_open_attempt(true);
                    assert_eq!(audio_lc.state(), paw_audio::AudioEngineState::Running);

                    // First tick: NSWorkspaceSessionDidBecomeActiveNotification (#8) arrives while
                    // missing-owner / unreadable-layer CoreGraphics query classifies as Unavailable!
                    inbox.record_screen_locked(false, 80.0, 8);
                    let os_unavail_owner = paw_platform::classify_macos_session_and_windows(
                        Some(true),
                        Some(true),
                        Some(&[(Some(""), Some(1000)), (Some("Finder"), Some(0))]),
                        1000,
                        false,
                    );
                    assert_eq!(os_unavail_owner, OsSessionLockState::Unavailable);
                    let out1 = reconcile_runtime_lifecycle_tick(
                        &mut flags,
                        inbox.take(),
                        true,
                        os_unavail_owner,
                        Some(false),
                        || (90.0, 13),
                    );
                    assert!(
                        flags.screen_locked && out1.suspended_env,
                        "P1-R13-01: Session activation with Unavailable poll MUST NOT clear lock!"
                    );
                    let (tier1, _, entered1) = unavail_sched.evaluate(SchedulerInput {
                        paused: false,
                        screen_locked: flags.screen_locked,
                        display_asleep: flags.system_asleep || flags.display_asleep,
                        active_clip: ClipId::Idle,
                        has_active_ripples: false,
                        has_speech_bubble: false,
                        has_target_dot: false,
                        is_grabbing: false,
                        pet_speed_px_s: 0.0,
                        recent_input_age_sec: 0.0,
                        display_refresh_hz: 120,
                    });
                    assert_eq!(tier1, FrameTier::Stopped);
                    assert!(entered1);
                    // Production runtime invokes `release_for_suspend()` when entering Stopped and
                    // gates post-reset Meow on `!out1.suspended_env`:
                    assert!(audio_lc.on_suspend());
                    assert_eq!(audio_lc.state(), paw_audio::AudioEngineState::IdleClosed);
                    assert_eq!(audio_lc.telemetry().suspend_drops, 1);
                    audio.release_for_suspend();
                    assert!(
                        !should_fire_post_reset_meow(
                            Some(12),
                            out1.latest_lc_boundary.and_then(|(_, s)| s),
                            false,
                            out1.suspended_env,
                        ),
                        "P1-R13-01: Audio/Meow must remain blocked while lock is unconfirmed!"
                    );
                    assert!(!audio.is_stream_open());
                    assert_eq!(audio.lifecycle().telemetry().open_attempts, 0);

                    // Second & third ticks: repeated Unavailable polls (unreadable layer + malformed
                    // entry) MUST keep runtime Locked, scheduler Stopped, and audio suspended!
                    for os_poll in [
                        paw_platform::classify_macos_session_and_windows(
                            Some(true),
                            Some(true),
                            Some(&[(Some("Finder"), None)]),
                            1000,
                            false,
                        ),
                        paw_platform::classify_macos_session_and_windows(
                            Some(true),
                            Some(true),
                            Some(&[(Some("Finder"), Some(0))]),
                            1000,
                            true,
                        ),
                    ] {
                        assert_eq!(os_poll, OsSessionLockState::Unavailable);
                        let out_rep = reconcile_runtime_lifecycle_tick(
                            &mut flags,
                            inbox.take(),
                            true,
                            os_poll,
                            Some(false),
                            || (95.0, 14),
                        );
                        assert!(flags.screen_locked && out_rep.suspended_env);
                        let (tier_rep, _, _) = unavail_sched.evaluate(SchedulerInput {
                            paused: false,
                            screen_locked: flags.screen_locked,
                            display_asleep: flags.system_asleep || flags.display_asleep,
                            active_clip: ClipId::Idle,
                            has_active_ripples: false,
                            has_speech_bubble: false,
                            has_target_dot: false,
                            is_grabbing: false,
                            pet_speed_px_s: 0.0,
                            recent_input_age_sec: 0.0,
                            display_refresh_hz: 120,
                        });
                        assert_eq!(tier_rep, FrameTier::Stopped);
                        assert!(!should_fire_post_reset_meow(
                            Some(15),
                            out_rep.latest_lc_boundary.and_then(|(_, s)| s),
                            false,
                            out_rep.suspended_env,
                        ));
                        assert!(!audio.is_stream_open());
                    }

                    // Confirmed loginwindow alongside malformed entry takes precedence -> Locked!
                    let mut unlocked_flags = RuntimeLifecycleFlags::default();
                    let os_locked_malformed = paw_platform::classify_macos_session_and_windows(
                        Some(true),
                        Some(true),
                        Some(&[(Some("loginwindow"), Some(2004)), (None, None)]),
                        1000,
                        true,
                    );
                    assert_eq!(os_locked_malformed, OsSessionLockState::Locked);
                    let out_ml = reconcile_runtime_lifecycle_tick(
                        &mut unlocked_flags,
                        inbox.take(),
                        true,
                        os_locked_malformed,
                        Some(false),
                        || (100.0, 20),
                    );
                    assert!(unlocked_flags.screen_locked && out_ml.suspended_env);

                    // Same-tick contradictions still fail closed:
                    assert_eq!(
                        reconcile_session_lock_state(false, None, false, OsSessionLockState::Unavailable),
                        (false, LockReconcileTransition::Unchanged)
                    );
                    assert_eq!(
                        reconcile_session_lock_state(false, Some(true), true, OsSessionLockState::Unlocked),
                        (true, LockReconcileTransition::BecameLocked),
                        "Same-tick lock notification + lagging Unlocked poll must fail closed (Locked)!"
                    );
                    assert_eq!(
                        reconcile_session_lock_state(true, Some(false), false, OsSessionLockState::Locked),
                        (true, LockReconcileTransition::Unchanged),
                        "Same-tick unlock notification while lock window still on screen must stay Locked!"
                    );
                }

                // 2a. P1-R14-01 (Drain-batching invariance) & P1-R14-02 (Missing sibling session key):
                // Starting unlocked (`screen_locked = false`), Lock #7 + SessionDidBecomeActive #8
                // followed by Unavailable polls MUST produce IDENTICAL suspension outcomes whether
                // drained separately OR coalesced into a single drain, AND must recover cleanly once
                // an affirmative Unlocked poll arrives!
                {
                    // (i) Separate drains:
                    let mut sep_flags = RuntimeLifecycleFlags::default();
                    let mut sep_inbox = paw_platform::LifecycleInbox::default();
                    let mut sep_sched = FrameScheduler::new(120);
                    let mut sep_audio_lc = paw_audio::AudioStreamLifecycle::new(3.0);
                    sep_audio_lc.record_open_attempt(true);
                    sep_inbox.record_screen_locked(true, 70.0, 7);
                    let sep_o1 = reconcile_runtime_lifecycle_tick(
                        &mut sep_flags,
                        sep_inbox.take(),
                        true,
                        OsSessionLockState::Unavailable,
                        Some(false),
                        || (75.0, 9),
                    );
                    sep_inbox.record_screen_locked(false, 80.0, 8);
                    let sep_o2 = reconcile_runtime_lifecycle_tick(
                        &mut sep_flags,
                        sep_inbox.take(),
                        true,
                        OsSessionLockState::Unavailable,
                        Some(false),
                        || (85.0, 10),
                    );
                    let sep_o3 = reconcile_runtime_lifecycle_tick(
                        &mut sep_flags,
                        sep_inbox.take(),
                        true,
                        OsSessionLockState::Unavailable,
                        Some(false),
                        || (90.0, 11),
                    );

                    // (ii) Single coalesced drain (the exact Round 14 counterexample!):
                    let mut bat_flags = RuntimeLifecycleFlags::default();
                    let mut bat_inbox = paw_platform::LifecycleInbox::default();
                    let mut bat_sched = FrameScheduler::new(120);
                    let mut bat_audio_lc = paw_audio::AudioStreamLifecycle::new(3.0);
                    bat_audio_lc.record_open_attempt(true);
                    bat_inbox.record_screen_locked(true, 70.0, 7);
                    bat_inbox.record_screen_locked(false, 80.0, 8);
                    let bat_o1 = reconcile_runtime_lifecycle_tick(
                        &mut bat_flags,
                        bat_inbox.take(),
                        true,
                        OsSessionLockState::Unavailable,
                        Some(false),
                        || (85.0, 10),
                    );
                    let bat_o2 = reconcile_runtime_lifecycle_tick(
                        &mut bat_flags,
                        bat_inbox.take(),
                        true,
                        OsSessionLockState::Unavailable,
                        Some(false),
                        || (90.0, 11),
                    );

                    assert!(sep_flags.screen_locked && sep_o1.suspended_env && sep_o2.suspended_env && sep_o3.suspended_env);
                    assert!(
                        bat_flags.screen_locked && bat_o1.suspended_env && bat_o2.suspended_env,
                        "P1-R14-01: Single-drain Lock #7 + Activate #8 + Unavailable MUST suspend identically to separate drains!"
                    );
                    for (sched, alc, flags_ref, out_ref) in [
                        (&mut sep_sched, &mut sep_audio_lc, &sep_flags, &sep_o3),
                        (&mut bat_sched, &mut bat_audio_lc, &bat_flags, &bat_o2),
                    ] {
                        let (tier, _, entered) = sched.evaluate(SchedulerInput {
                            paused: false,
                            screen_locked: flags_ref.screen_locked,
                            display_asleep: false,
                            active_clip: ClipId::Idle,
                            has_active_ripples: false,
                            has_speech_bubble: false,
                            has_target_dot: false,
                            is_grabbing: false,
                            pet_speed_px_s: 0.0,
                            recent_input_age_sec: 0.0,
                            display_refresh_hz: 120,
                        });
                        assert_eq!(tier, FrameTier::Stopped);
                        assert!(entered);
                        assert!(alc.on_suspend());
                        assert_eq!(alc.state(), paw_audio::AudioEngineState::IdleClosed);
                        assert_eq!(alc.telemetry().suspend_drops, 1);
                        assert!(
                            !should_fire_post_reset_meow(
                                Some(12),
                                out_ref.latest_lc_boundary.and_then(|(_, s)| s),
                                false,
                                out_ref.suspended_env,
                            ),
                            "P1-R14-01: Meow #12 MUST be blocked while unconfirmed lock holds!"
                        );
                    }

                    // Eventual confirmed Unlocked poll recovers BOTH arrangements cleanly:
                    let sep_rec = reconcile_runtime_lifecycle_tick(
                        &mut sep_flags,
                        sep_inbox.take(),
                        true,
                        OsSessionLockState::Unlocked,
                        Some(false),
                        || (100.0, 20),
                    );
                    let bat_rec = reconcile_runtime_lifecycle_tick(
                        &mut bat_flags,
                        bat_inbox.take(),
                        true,
                        OsSessionLockState::Unlocked,
                        Some(false),
                        || (100.0, 20),
                    );
                    assert!(!sep_flags.screen_locked && !sep_rec.suspended_env);
                    assert!(!bat_flags.screen_locked && !bat_rec.suspended_env);

                    // (iii) Single-drain Lock #7 + Activate #8 corroborated by affirmative Unlocked
                    // retains final unlock boundary #8 so Resume #11 -> Meow #12 & fresh input #12 survive!
                    let mut corr_flags = RuntimeLifecycleFlags::default();
                    let mut corr_inbox = paw_platform::LifecycleInbox::default();
                    corr_inbox.record_screen_locked(true, 70.0, 7);
                    corr_inbox.record_screen_locked(false, 80.0, 8);
                    let corr_out = reconcile_runtime_lifecycle_tick(
                        &mut corr_flags,
                        corr_inbox.take(),
                        true,
                        OsSessionLockState::Unlocked,
                        Some(false),
                        || (90.0, 13),
                    );
                    assert!(!corr_flags.screen_locked && !corr_out.suspended_env);
                    assert!(corr_out.need_epoch_reset);
                    assert_eq!(corr_out.latest_lc_boundary, Some((80.0, Some(8))));
                    assert!(should_fire_post_reset_meow(
                        Some(12),
                        corr_out.latest_lc_boundary.and_then(|(_, s)| s),
                        false,
                        corr_out.suspended_env,
                    ));

                    // (iv) P1-R14-02: Missing sibling session key with known negative flag locks an
                    // unlocked runtime even on a missed notification!
                    for (oc, ld) in [(Some(false), None), (None, Some(false))] {
                        let mut f = RuntimeLifecycleFlags::default();
                        let mut ib = paw_platform::LifecycleInbox::default();
                        let os = paw_platform::classify_macos_session_and_windows(
                            oc,
                            ld,
                            Some(&[(Some("Finder"), Some(0))]),
                            1000,
                            false,
                        );
                        assert_eq!(os, OsSessionLockState::Locked);
                        let o = reconcile_runtime_lifecycle_tick(
                            &mut f,
                            ib.take(),
                            true,
                            os,
                            Some(false),
                            || (110.0, 30),
                        );
                        assert!(f.screen_locked && o.suspended_env);
                    }
                }

                // 2b. P2-R13-01: Full production integration for confirmed Unlock #8 -> Resume #11 ->
                // Meow #12 & fresh MouseDown #12 via `reconcile_runtime_lifecycle_tick`!
                {
                    let mut flags = RuntimeLifecycleFlags {
                        screen_locked: true,
                        ..RuntimeLifecycleFlags::default()
                    };
                    let mut inbox = paw_platform::LifecycleInbox::default();
                    inbox.record_screen_locked(false, 80.0, 8);
                    let out = reconcile_runtime_lifecycle_tick(
                        &mut flags,
                        inbox.take(),
                        true,
                        OsSessionLockState::Unlocked,
                        Some(false),
                        || (90.0, 13),
                    );
                    assert!(!flags.screen_locked && !out.suspended_env);
                    assert!(out.need_epoch_reset);
                    assert_eq!(
                        out.latest_lc_boundary,
                        Some((80.0, Some(8))),
                        "P2-R13-01: Corroborated unlock must retain notification seq #8 (not overwrite with #13)!"
                    );

                    // Replay Resume #11 + Meow #12 through production control sequencer:
                    let mut st = PetSettings::default();
                    st.paused = true;
                    let ctrl_out = apply_sequenced_control_actions(
                        &mut st,
                        vec![
                            StampedControlAction { seq: 11, ts_ms: 82.0, kind: ControlActionKind::TogglePause },
                            StampedControlAction { seq: 12, ts_ms: 84.0, kind: ControlActionKind::TriggerMeow },
                        ],
                    );
                    assert!(!st.paused);
                    assert_eq!(ctrl_out.trigger_meow_seq, Some(12));
                    assert!(
                        should_fire_post_reset_meow(
                            ctrl_out.trigger_meow_seq,
                            out.latest_lc_boundary.and_then(|(_, s)| s),
                            st.paused,
                            out.suspended_env,
                        ),
                        "P2-R13-01: Same-pump Meow #12 after corroborated Unlock #8 MUST survive!"
                    );

                    // Verify fresh same-pump pointer MouseDown #12 ALSO survives epoch filtering!
                    let mut ptl = TimelineStepper::new(50.0);
                    if let Some((lc_ts, lc_seq)) = out.latest_lc_boundary {
                        ptl.record_lifecycle_epoch_boundary(lc_ts, lc_seq);
                    }
                    let (kept_fresh, _) = ptl.filter_and_advance_epoch(
                        vec![
                            mk_ev(75.0, 7, Some(disp_a), Some((410.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 410.0, y: 300.0 }),
                            mk_ev(85.0, 12, Some(disp_a), Some((420.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 420.0, y: 300.0 }),
                        ],
                        disp_a,
                        Some((90.0, 13)),
                    );
                    assert_eq!(kept_fresh.len(), 1);
                    assert_eq!(kept_fresh[0].capture_seq, 12);

                    // Independently discovered missed unlock (empty inbox + Unlocked poll) DOES
                    // allocate fresh boundary #13 and filters stale pre-boundary #12:
                    let mut missed_flags = RuntimeLifecycleFlags {
                        screen_locked: true,
                        ..RuntimeLifecycleFlags::default()
                    };
                    let out_missed = reconcile_runtime_lifecycle_tick(
                        &mut missed_flags,
                        inbox.take(),
                        true,
                        OsSessionLockState::Unlocked,
                        Some(false),
                        || (90.0, 13),
                    );
                    assert!(!missed_flags.screen_locked);
                    assert_eq!(out_missed.latest_lc_boundary, Some((90.0, Some(13))));
                    assert!(!should_fire_post_reset_meow(
                        Some(12),
                        out_missed.latest_lc_boundary.and_then(|(_, s)| s),
                        false,
                        out_missed.suspended_env,
                    ));
                }

                // 3. Missed lock -> silent cancellation, Stopped (0 Hz), stale click rejected, then missed unlock recovery:
                let mut lctrl = PetController::new(400.0, 300.0, 51);
                let mut ltl = TimelineStepper::new(40_000.0);
                let mut lsched = FrameScheduler::new(120);
                assert!(lctrl.start_grab(
                    (440.0, 300.0),
                    GrabOptions { height: 2.0, dy: 0.0, source: GrabSource::DesktopPointer },
                ));
                let _ = lctrl.drain_sound_events();
                let (next_locked, tr_lock) =
                    reconcile_session_lock_state(false, None, false, OsSessionLockState::Locked);
                assert_eq!((next_locked, tr_lock), (true, LockReconcileTransition::BecameLocked));
                ltl.record_lifecycle_epoch_boundary(40_100.0, Some(50));
                ltl.reset_drag();
                lctrl.cancel_all_transient_interactions_silent();
                assert!(
                    lctrl.drain_sound_events().next().is_none(),
                    "P1-R11-02: Missed-lock cancellation must be silent (zero YarnDrop)!"
                );
                let (tier_locked, _, entered_locked) = lsched.evaluate(SchedulerInput {
                    paused: false,
                    screen_locked: next_locked,
                    display_asleep: false,
                    active_clip: lctrl.get_active_clip(),
                    has_active_ripples: false,
                    has_speech_bubble: false,
                    has_target_dot: false,
                    is_grabbing: lctrl.is_grabbing(),
                    pet_speed_px_s: 0.0,
                    recent_input_age_sec: 0.0,
                    display_refresh_hz: 120,
                });
                assert_eq!(tier_locked, FrameTier::Stopped);
                assert!(entered_locked);
                let (kept_pre, _) = ltl.filter_and_advance_epoch(
                    vec![mk_ev(40_090.0, 49, Some(disp_a), Some((410.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 410.0, y: 300.0 })],
                    disp_a,
                    Some((40_100.0, 51)),
                );
                assert!(kept_pre.is_empty(), "P1-R11-02: Stale pre-lock click must be rejected!");

                let (unlocked_state, tr_unlock) =
                    reconcile_session_lock_state(next_locked, None, false, OsSessionLockState::Unlocked);
                assert_eq!((unlocked_state, tr_unlock), (false, LockReconcileTransition::BecameUnlocked));
                ltl.record_lifecycle_epoch_boundary(45_000.0, Some(60));
                let (tier_rec, _, _) = lsched.evaluate(SchedulerInput {
                    paused: false,
                    screen_locked: unlocked_state,
                    display_asleep: false,
                    active_clip: lctrl.get_active_clip(),
                    has_active_ripples: false,
                    has_speech_bubble: false,
                    has_target_dot: false,
                    is_grabbing: false,
                    pet_speed_px_s: 0.0,
                    recent_input_age_sec: 0.0,
                    display_refresh_hz: 120,
                });
                assert_eq!(tier_rec, FrameTier::Active);
                let (kept_post, _) = ltl.filter_and_advance_epoch(
                    vec![mk_ev(45_010.0, 61, Some(disp_a), Some((420.0, 300.0)), PointerInputKind::MouseDown { button: 0, x: 420.0, y: 300.0 })],
                    disp_a,
                    Some((45_015.0, 62)),
                );
                assert_eq!(kept_post.len(), 1);
            }

            // (j) P2-R12-01 (macOS precise-scroll packet-splitting equivalence):
            // 1 × 0.125 MUST equal 32 × 0.00390625 after normalization + PetController accumulation!
            {
                let single_dy = normalize_macos_scroll_delta(0.125, true).expect("0.125 must pass");
                let split_dy = normalize_macos_scroll_delta(0.00390625, true).expect("0.00390625 must NOT be dropped!");
                assert!((single_dy - split_dy * 32.0).abs() < 1e-12);
                assert_eq!(normalize_macos_scroll_delta(0.0, true), None);
                assert_eq!(normalize_macos_scroll_delta(f64::NAN, true), None);

                let mut c1 = PetController::new(400.0, 300.0, 77);
                let mut t1 = TimelineStepper::new(1000.0);
                let _ = t1.step_chronological(
                    &mut c1,
                    vec![mk_ev(1005.0, 1, Some(disp_a), Some((400.0, 300.0)), PointerInputKind::Scroll { delta_y: single_dy })],
                    1020.0,
                    true,
                );

                let mut c2 = PetController::new(400.0, 300.0, 77);
                let mut t2 = TimelineStepper::new(1000.0);
                let split_evs: Vec<TimestampedPointerEvent> = (0..32)
                    .map(|k| mk_ev(1005.0, 1 + k, Some(disp_a), Some((400.0, 300.0)), PointerInputKind::Scroll { delta_y: split_dy }))
                    .collect();
                let _ = t2.step_chronological(&mut c2, split_evs, 1020.0, true);
                assert_eq!(
                    c1.get_active_clip(),
                    c2.get_active_clip(),
                    "P2-R12-01: 1×0.125 and 32×0.00390625 precise scroll must produce identical clip transition!"
                );
                assert_eq!(c2.get_active_clip(), ClipId::Roll);
            }
        }

        // P1-R6-02 & P1-R5-02 helpers
        {
            let (disp, pt, pending) = resolve_reset_anchor_on_cursor_probe(None, disp_b, (2400.0, 400.0));
            assert_eq!(disp, disp_b);
            assert_eq!(pt, (2400.0, 400.0));
            assert!(pending);
            let (disp2, pt2, pending2) =
                resolve_reset_anchor_on_cursor_probe(Some((disp_a, (500.0, 300.0))), disp_b, (2400.0, 400.0));
            assert_eq!(disp2, disp_a);
            assert_eq!(pt2, (500.0, 300.0));
            assert!(!pending2);

            let mut tl = TimelineStepper::new(0.0);
            let batch = vec![
                mk_ev(100.0, 1, Some(disp_b), Some((2400.0, 400.0)), PointerInputKind::Move { x: 2400.0, y: 400.0 }),
                mk_ev(105.0, 2, Some(disp_a), Some((512.0, 320.0)), PointerInputKind::MouseUp { button: 0 }),
            ];
            let (kept, crossed) = tl.filter_and_advance_epoch(batch, disp_a, Some((106.0, 3)));
            assert!(crossed);
            assert_eq!(kept.len(), 1);
            let dest = resolve_authoritative_dest_cursor(&kept, Some((500.0, 300.0)), (400.0, 300.0));
            assert_eq!(dest, (512.0, 320.0));
        }
    }

    #[test]
    fn reset_resume_grab_and_spin_gesture_never_replay_canceled_paw_impact() {
        let base_ms = 50_000.0;
        let mut ctrl = PetController::new(400.0, 300.0, 13);
        let mut tl = TimelineStepper::new(base_ms);
        let dk = Some(test_display(1));

        let (_, _) = tl.step_chronological(&mut ctrl, Vec::new(), base_ms + 0.4, true);
        assert!((tl.sim_clock_ms() - base_ms).abs() < 1e-6);

        // P1-R6-05: Exact 6-move SpinAndFall shake-gesture counterexample
        {
            let mut g_ctrl = PetController::new(400.0, 300.0, 19);
            let mut s = g_ctrl.settings.clone();
            s.follow_distance = 40.0;
            s.size = 1.0;
            g_ctrl.update_settings(s);
            let mut g_tl = TimelineStepper::new(0.0);

            let _ = g_tl.step_chronological(
                &mut g_ctrl,
                vec![mk_ev(0.0, 1, dk, Some((360.0, 300.0)), PointerInputKind::MouseDown { button: 2, x: 360.0, y: 300.0 })],
                16.0,
                true,
            );
            let mut seq = 2u64;
            for &(t_ev, x) in &[(40.0, 360.0), (80.0, 440.0), (120.0, 360.0), (160.0, 440.0), (200.0, 360.0)] {
                let _ = g_tl.step_chronological(
                    &mut g_ctrl,
                    vec![mk_ev(t_ev, seq, dk, Some((x, 300.0)), PointerInputKind::Move { x, y: 300.0 })],
                    t_ev,
                    true,
                );
                seq += 1;
            }
            let (pose_after_shake, _) = g_tl.step_chronological(
                &mut g_ctrl,
                vec![mk_ev(208.0, seq, dk, Some((376.0, 300.0)), PointerInputKind::Move { x: 376.0, y: 300.0 })],
                208.5,
                true,
            );
            assert_eq!(g_ctrl.get_active_clip(), ClipId::SpinAndFall);
            assert!(pose_after_shake.vfx.paw_impact.is_none());
        }

        // P1-R5-05: start_grab cancels active paw_impact.world_hit
        let click_ev = vec![mk_ev(
            base_ms + 2.0,
            1,
            dk,
            Some((435.0, 305.0)),
            PointerInputKind::MouseDown { button: 0, x: 435.0, y: 305.0 },
        )];
        let (mut last_pose, _) = tl.step_chronological(&mut ctrl, click_ev, base_ms + 16.0, true);
        let mut t = base_ms + 16.0;
        for _ in 0..25 {
            if last_pose.vfx.paw_impact.as_ref().and_then(|pi| pi.world_hit).is_some() {
                break;
            }
            t += 16.0;
            let (p, _) = tl.step_chronological(&mut ctrl, Vec::new(), t, true);
            last_pose = p;
        }
        assert!(last_pose.vfx.paw_impact.as_ref().and_then(|pi| pi.world_hit).is_some());

        let drag_ev = vec![mk_ev(
            t + 0.3,
            2,
            dk,
            Some((465.0, 320.0)),
            PointerInputKind::Move { x: 465.0, y: 320.0 },
        )];
        let (grab_pose, _) = tl.step_chronological(&mut ctrl, drag_ev, t + 0.5, true);
        assert!(ctrl.is_grabbing());
        assert!(grab_pose.vfx.paw_impact.as_ref().and_then(|pi| pi.world_hit).is_none());

        // P1-R4-02: Zero-elapsed post-reset frame never replays pre-reset paw_impact.world_hit
        ctrl.end_grab(Some(GrabSource::DesktopPointer));
        t += 16.0;
        let click2 = vec![mk_ev(
            t + 2.0,
            3,
            dk,
            Some((435.0, 305.0)),
            PointerInputKind::MouseDown { button: 0, x: 435.0, y: 305.0 },
        )];
        let (mut strike2, _) = tl.step_chronological(&mut ctrl, click2, t + 16.0, true);
        t += 16.0;
        for _ in 0..25 {
            if strike2.vfx.paw_impact.as_ref().and_then(|pi| pi.world_hit).is_some() {
                break;
            }
            t += 16.0;
            let (p, _) = tl.step_chronological(&mut ctrl, Vec::new(), t, true);
            strike2 = p;
        }
        assert!(strike2.vfx.paw_impact.as_ref().and_then(|pi| pi.world_hit).is_some());

        let resume_ms = t + 500.0;
        ctrl.reset_for_monitor_change(500.0, 400.0, Some(2));
        tl.record_lifecycle_epoch_boundary(resume_ms, Some(10));
        tl.resync_clock(resume_ms);

        let (post_reset_pose, _) = tl.step_chronological(&mut ctrl, Vec::new(), resume_ms, true);
        assert!(post_reset_pose.vfx.paw_impact.as_ref().and_then(|pi| pi.world_hit).is_none());
    }
}
