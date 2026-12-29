//! Full macOS Native Desktop Runtime for TailKitty v2 (M4 Round 3 — All P0/P1/P2 Hardened):
//! - **P1-06**: Official production default is `MacPresenterKind::CgImage` (`--presenter=iosurface` opt-in).
//! - **P1-R2-01**: Unified monotonic OS uptime clock (`NSProcessInfo::processInfo().systemUptime() * 1000.0`,
//!   identical to `NSEvent::timestamp()`) + `TimelineStepper` chronological event/substep execution.
//! - **P1-R2-05**: Display-epoch tagged input filtering prevents stale Display-A clicks replaying on Display B;
//!   independent `system_asleep` / `screens_asleep` / `screen_locked` suspension tracking.
//! - **P1-R2-06**: Active-monitor `NSScreenNumber` lookup + macOS 11-safe `respondsToSelector:` guard
//!   around `maximumFramesPerSecond` (60 Hz fallback on macOS 11).
//! - **P1-R2-07 / P1-09**: Occupied ripple slot rects expand dynamically on live `settings.size` changes
//!   and `ripple_bufs` / `remote_hit_buf` allocate to match before draw.
//! - **P1-R2-09**: Shared `MacProductionRuntime::tick_once()` drives BOTH `run_macos_desktop_app` AND
//!   `run_macos_m4_smoke` (counting real `PresentOutcome::Submitted` deltas, verifying actual allocated
//!   framebuffer widths, strict 4-window intersection click-through, and mandatory exit assertions).

mod audio_probe;
mod follow_trace;
mod frame_clock;
pub use follow_trace::FollowInput;
use follow_trace::Observation;
mod session_poll;

use crate::hotkeys::{HotkeyAction, HotkeyController};
use crate::instance::SingleInstanceGuard;
use crate::prefs_macos::MacPrefsWindow;
use crate::prefs_shared::{PrefsEvent, SoundPreview};
use crate::scheduler::{FrameScheduler, FrameTier, SchedulerInput};
use crate::settings_store::{load_settings, save_settings};
use crate::timeline::{
    append_resume_cursor_sync, apply_sequenced_control_actions, normalize_macos_scroll_delta,
    reconcile_runtime_lifecycle_tick, resolve_authoritative_dest_cursor,
    resolve_initial_displays_asleep, resolve_initial_lock_state, should_fire_post_reset_meow,
    ControlActionKind, PointerInputKind, RuntimeLifecycleFlags, StampedControlAction,
    TimelineStepper, TimestampedPointerEvent,
};
use crate::tray::TrayController;
use audio_probe::{wait_for_live_audio, AudioProbe, LiveAudioProbe};
use block2::RcBlock;
use frame_clock::{DisplayPhase, FrameClock};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{msg_send, sel, MainThreadMarker};
use objc2_app_kit::{
    NSApplication, NSApplicationDidChangeScreenParametersNotification, NSEvent, NSEventMask,
    NSEventPhase, NSEventType, NSScreen, NSWorkspace, NSWorkspaceDidWakeNotification,
    NSWorkspaceScreensDidSleepNotification, NSWorkspaceScreensDidWakeNotification,
    NSWorkspaceSessionDidBecomeActiveNotification, NSWorkspaceSessionDidResignActiveNotification,
    NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    NSActivityOptions, NSDate, NSNotification, NSNotificationCenter, NSObjectProtocol, NSProcessInfo, NSRunLoop,
    NSString,
};
use paw_audio::MacAudio;
use paw_core::controller::PetController;
use paw_core::species::{BLACK_CAT, BLACK_CAT_ID, RENDER_SCALE};
use paw_core::types::PetSettings;
use paw_core::{
    DisplayEpoch, DisplayKey, LogicalRect, PhysicalDirtyRect, SubmissionPlan, SurfaceLayerRole,
};
use paw_platform::macos::{
    all_displays_info, init_macos_accessory_app, is_primary_mouse_button_down, primary_display_info,
    query_macos_displays_asleep, query_macos_session_lock_state,
    verify_live_windowserver_click_through_in_overlap, MacOverlayWindow, MacosDispatchScope,
};
use paw_platform::{
    BoundedPointerQueue, DesktopDisplayInfo, LifecycleChannelState, LifecycleInbox,
    MacPresenterKind, NativeOverlayWindow, PresentOutcome, QueueOverflowMeta,
};
use paw_render::layout::{BgSlotPlan, OverlayLayoutEngine, MAX_BG_FX_SLOTS};
use paw_render::sticker::{
    click_ripple_max_bounds, render_click_ripples, render_paw_impact_ticks_in_window,
    render_target_ripple, RenderPetOptions, StickerRenderer,
};
use paw_render::CpuFrameBuffer;
use serde::{Deserialize, Serialize};
pub(crate) use session_poll::serve_session_queries;
use session_poll::SessionPoll;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Single authoritative production presenter default for macOS (`P1-06`, `P1-R2-09`),
/// shared by BOTH CLI startup (`main.rs`) and `--m4-smoke-secs` verification.
pub fn default_macos_presenter_kind() -> MacPresenterKind {
    MacPresenterKind::CgImage
}

/// Single unified macOS monotonic clock matching `NSEvent::timestamp()` (`P1-R2-01`).
fn macos_uptime_ms() -> f64 {
    NSProcessInfo::processInfo().systemUptime() * 1000.0
}

fn macos_screen_number(screen: &NSScreen) -> Option<u32> {
    let desc = screen.deviceDescription();
    let key = NSString::from_str("NSScreenNumber");
    let val = desc.objectForKey(&key)?;
    let num: u32 = unsafe { msg_send![&*val, unsignedIntValue] };
    Some(num)
}

/// Do not phase-lock to the main screen when the active monitor disappears.
fn screen_for_id(mtm: MainThreadMarker, target_monitor_id: u32) -> Option<Retained<NSScreen>> {
    let screens = NSScreen::screens(mtm);
    let count = screens.count();
    (0..count)
        .map(|i| screens.objectAtIndex(i))
        .find(|screen| macos_screen_number(screen) == Some(target_monitor_id))
}

fn query_macos_display_refresh_hz(mtm: MainThreadMarker, target_monitor_id: u32) -> u32 {
    let Some(selected) = screen_for_id(mtm, target_monitor_id) else {
        return 60;
    };
    let responds: bool =
        unsafe { msg_send![&*selected, respondsToSelector: sel!(maximumFramesPerSecond)] };
    if !responds {
        return 60;
    }
    let hz = selected.maximumFramesPerSecond();
    paw_platform::sanitize_display_refresh_hz(hz.clamp(0, u32::MAX as isize) as u32)
}

// Read one display phase on entry to active tracking, never from the
// steady-state render path. Older systems retain the fixed cadence.
fn display_phase(mtm: MainThreadMarker, monitor: u32) -> Option<DisplayPhase> {
    let screen = screen_for_id(mtm, monitor)?;
    let supported: bool =
        unsafe { msg_send![&*screen, respondsToSelector: sel!(lastDisplayUpdateTimestamp)] };
    if !supported {
        return None;
    }
    DisplayPhase::new(
        screen.lastDisplayUpdateTimestamp(),
        screen.minimumRefreshInterval(),
        macos_uptime_ms() / 1000.,
    )
}

// All characters use the same active cadence, capped at the display refresh rate.
fn tracking_hz(display_hz: u32) -> u32 {
    display_hz.min(60)
}

#[derive(Debug, Clone, Copy)]
enum OsMoveProvenance {
    LeftDragged,
    Released,
    OtherDragged,
}

#[derive(Debug, Clone, Copy)]
enum OsPointerEvent {
    Move { seq: u64, appkit_x: f64, appkit_y: f64, ts_ms: f64, provenance: OsMoveProvenance },
    MouseDown { seq: u64, button: i32, appkit_x: f64, appkit_y: f64, ts_ms: f64 },
    MouseUp { seq: u64, button: i32, appkit_x: f64, appkit_y: f64, ts_ms: f64 },
    Scroll { seq: u64, delta_y: f64, appkit_x: f64, appkit_y: f64, ts_ms: f64 },
}

#[derive(Debug, Clone, Copy)]
enum OsLifecycleEvent {
    DisplayChanged,
    SystemSleep,
    SystemWake,
    ScreensSleep,
    ScreensWake,
    ScreenLocked,
    ScreenUnlocked,
}

struct MacEventMonitors {
    global_mon: Option<Retained<AnyObject>>,
    local_mon: Option<Retained<AnyObject>>,
    workspace_observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
    default_observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
    pointer_queue: Arc<Mutex<BoundedPointerQueue<OsPointerEvent>>>,
    lifecycle_inbox: Arc<Mutex<LifecycleInbox>>,
}

impl MacEventMonitors {
    fn install() -> Self {
        let pointer_queue = Arc::new(Mutex::new(BoundedPointerQueue::with_capacity(512)));
        let lifecycle_inbox = Arc::new(Mutex::new(LifecycleInbox::new()));

        let mask = NSEventMask::MouseMoved
            | NSEventMask::LeftMouseDragged
            | NSEventMask::RightMouseDragged
            | NSEventMask::OtherMouseDragged
            | NSEventMask::LeftMouseDown
            | NSEventMask::RightMouseDown
            | NSEventMask::OtherMouseDown
            | NSEventMask::LeftMouseUp
            | NSEventMask::RightMouseUp
            | NSEventMask::OtherMouseUp
            | NSEventMask::ScrollWheel;

        let handle_ns_event =
            |ev: &NSEvent, pq: &Arc<Mutex<BoundedPointerQueue<OsPointerEvent>>>| {
                let ts_ms = ev.timestamp() * 1000.0;
                // P1-R2-01B: Preserve exact event-time coordinates (NOT current NSEvent::mouseLocation()!)
                // For global monitors (`window == None`), `locationInWindow` IS already in global AppKit
                // screen coordinates; for local window events, convert to screen coordinates!
                let loc_in_win = ev.locationInWindow();
                let loc = match ev.window(unsafe { MainThreadMarker::new_unchecked() }) {
                    Some(win) => {
                        // A preferences gesture should play only its preview. Still forward
                        // releases so a drag begun outside the panel cannot get stuck.
                        if matches!(
                            ev.r#type(),
                            NSEventType::LeftMouseDown | NSEventType::RightMouseDown
                                | NSEventType::OtherMouseDown | NSEventType::LeftMouseDragged
                                | NSEventType::RightMouseDragged | NSEventType::OtherMouseDragged
                                | NSEventType::ScrollWheel
                        ) && (MacPrefsWindow::is_preferences_window(&win)
                            || win.contentView().and_then(|view| view.hitTest(loc_in_win))
                                .and_then(|view| view.enclosingMenuItem()).is_some())
                        {
                            return;
                        }
                        win.convertPointToScreen(loc_in_win)
                    }
                    None => loc_in_win,
                };
                let etype = ev.r#type();
                let mapped = match etype {
                    NSEventType::LeftMouseDragged => Some(OsPointerEvent::Move {
                        seq: paw_platform::next_capture_seq(),
                        appkit_x: loc.x,
                        appkit_y: loc.y,
                        ts_ms,
                        provenance: OsMoveProvenance::LeftDragged,
                    }),
                    NSEventType::MouseMoved => Some(OsPointerEvent::Move {
                        seq: paw_platform::next_capture_seq(),
                        appkit_x: loc.x,
                        appkit_y: loc.y,
                        ts_ms,
                        // P1-R10-01: AppKit guarantees MouseMoved fires only when left button is UP!
                        provenance: OsMoveProvenance::Released,
                    }),
                    NSEventType::RightMouseDragged | NSEventType::OtherMouseDragged => {
                        // P1-R11-01: Never classify historical right/other drag events using
                        // asynchronous `NSEvent::pressedMouseButtons()`; route as cursor-only sync!
                        Some(OsPointerEvent::Move {
                            seq: paw_platform::next_capture_seq(),
                            appkit_x: loc.x,
                            appkit_y: loc.y,
                            ts_ms,
                            provenance: OsMoveProvenance::OtherDragged,
                        })
                    }
                    NSEventType::LeftMouseDown => Some(OsPointerEvent::MouseDown {
                        seq: paw_platform::next_capture_seq(),
                        button: 0,
                        appkit_x: loc.x,
                        appkit_y: loc.y,
                        ts_ms,
                    }),
                    NSEventType::RightMouseDown => Some(OsPointerEvent::MouseDown {
                        seq: paw_platform::next_capture_seq(),
                        button: 2,
                        appkit_x: loc.x,
                        appkit_y: loc.y,
                        ts_ms,
                    }),
                    NSEventType::OtherMouseDown => Some(OsPointerEvent::MouseDown {
                        seq: paw_platform::next_capture_seq(),
                        button: 1,
                        appkit_x: loc.x,
                        appkit_y: loc.y,
                        ts_ms,
                    }),
                    NSEventType::LeftMouseUp => Some(OsPointerEvent::MouseUp {
                        seq: paw_platform::next_capture_seq(),
                        button: 0,
                        appkit_x: loc.x,
                        appkit_y: loc.y,
                        ts_ms,
                    }),
                    NSEventType::RightMouseUp => Some(OsPointerEvent::MouseUp {
                        seq: paw_platform::next_capture_seq(),
                        button: 2,
                        appkit_x: loc.x,
                        appkit_y: loc.y,
                        ts_ms,
                    }),
                    NSEventType::OtherMouseUp => Some(OsPointerEvent::MouseUp {
                        seq: paw_platform::next_capture_seq(),
                        button: 1,
                        appkit_x: loc.x,
                        appkit_y: loc.y,
                        ts_ms,
                    }),
                    NSEventType::ScrollWheel => {
                        if ev.momentumPhase() != NSEventPhase::None {
                            None
                        } else {
                            // P2-R12-01: Preserve ALL finite nonzero precise scroll deltas so
                            // packet splitting (1×0.125 vs 32×0.00390625) accumulates identically!
                            normalize_macos_scroll_delta(
                                ev.scrollingDeltaY(),
                                ev.hasPreciseScrollingDeltas(),
                            )
                            .map(|norm_dy| OsPointerEvent::Scroll {
                                seq: paw_platform::next_capture_seq(),
                                delta_y: norm_dy,
                                appkit_x: loc.x,
                                appkit_y: loc.y,
                                ts_ms,
                            })
                        }
                    }
                    _ => None,
                };
                if let Some(item) = mapped {
                    let (is_button, item_ts, item_seq) = match item {
                        OsPointerEvent::MouseDown { seq, ts_ms, .. }
                        | OsPointerEvent::MouseUp { seq, ts_ms, .. } => (true, ts_ms, seq),
                        OsPointerEvent::Move { seq, ts_ms, .. }
                        | OsPointerEvent::Scroll { seq, ts_ms, .. } => (false, ts_ms, seq),
                    };
                    if let Ok(mut q) = pq.lock() {
                        q.push(item, is_button, item_ts, item_seq);
                    }
                }
            };

        let pq_g = pointer_queue.clone();
        let global_block = RcBlock::new(move |ev_ptr: NonNull<NSEvent>| {
            let ev = unsafe { ev_ptr.as_ref() };
            handle_ns_event(ev, &pq_g);
        });
        // Passive movement is sampled twice per active frame. Subscribing to
        // every global move makes AppKit drain an unbounded WindowServer burst
        // inside nextEvent, even with a nonblocking deadline. Buttons, drags
        // and scroll retain their original event times and coordinates.
        let global_mon = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
            mask & !NSEventMask::MouseMoved,
            &global_block,
        );

        let pq_l = pointer_queue.clone();
        let local_block = RcBlock::new(move |ev_ptr: NonNull<NSEvent>| -> *mut NSEvent {
            let ev = unsafe { ev_ptr.as_ref() };
            handle_ns_event(ev, &pq_l);
            ev_ptr.as_ptr()
        });
        let local_mon =
            unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &local_block) };

        let push_lc = |li: &Arc<Mutex<LifecycleInbox>>, ev: OsLifecycleEvent| {
            let seq = paw_platform::next_capture_seq();
            let ts_ms = macos_uptime_ms();
            if let Ok(mut inbox) = li.lock() {
                match ev {
                    OsLifecycleEvent::DisplayChanged => {
                        inbox.record_display_or_dpi_change(ts_ms, seq);
                    }
                    OsLifecycleEvent::SystemSleep => inbox.record_system_asleep(true, ts_ms, seq),
                    OsLifecycleEvent::SystemWake => inbox.record_system_asleep(false, ts_ms, seq),
                    OsLifecycleEvent::ScreensSleep => inbox.record_display_asleep(true, ts_ms, seq),
                    OsLifecycleEvent::ScreensWake => inbox.record_display_asleep(false, ts_ms, seq),
                    OsLifecycleEvent::ScreenLocked => inbox.record_screen_locked(true, ts_ms, seq),
                    OsLifecycleEvent::ScreenUnlocked => {
                        inbox.record_screen_locked(false, ts_ms, seq);
                    }
                }
            }
        };

        // P1-R12-01 & P1-R12-02: Subscribe ONLY to 100% Apple-SDK-documented NSWorkspace
        // notifications (zero undocumented distributed notification strings!) routed into the
        // overflow-immune `LifecycleInbox`!
        let mut workspace_observers = Vec::new();
        let ws_nc = NSWorkspace::sharedWorkspace().notificationCenter();
        for (name, ev) in [
            (unsafe { NSWorkspaceWillSleepNotification }, OsLifecycleEvent::SystemSleep),
            (unsafe { NSWorkspaceDidWakeNotification }, OsLifecycleEvent::SystemWake),
            (
                unsafe { NSWorkspaceScreensDidSleepNotification },
                OsLifecycleEvent::ScreensSleep,
            ),
            (
                unsafe { NSWorkspaceScreensDidWakeNotification },
                OsLifecycleEvent::ScreensWake,
            ),
            (
                unsafe { NSWorkspaceSessionDidResignActiveNotification },
                OsLifecycleEvent::ScreenLocked,
            ),
            (
                unsafe { NSWorkspaceSessionDidBecomeActiveNotification },
                OsLifecycleEvent::ScreenUnlocked,
            ),
        ] {
            let li = lifecycle_inbox.clone();
            let blk = RcBlock::new(move |_n: NonNull<NSNotification>| {
                push_lc(&li, ev);
            });
            let obs = unsafe {
                ws_nc.addObserverForName_object_queue_usingBlock(Some(name), None, None, &blk)
            };
            workspace_observers.push(obs);
        }

        let mut default_observers = Vec::new();
        let def_nc = NSNotificationCenter::defaultCenter();
        {
            let li = lifecycle_inbox.clone();
            let blk = RcBlock::new(move |_n: NonNull<NSNotification>| {
                push_lc(&li, OsLifecycleEvent::DisplayChanged);
            });
            let obs = unsafe {
                def_nc.addObserverForName_object_queue_usingBlock(
                    Some(NSApplicationDidChangeScreenParametersNotification),
                    None,
                    None,
                    &blk,
                )
            };
            default_observers.push(obs);
        }

        Self {
            global_mon,
            local_mon,
            workspace_observers,
            default_observers,
            pointer_queue,
            lifecycle_inbox,
        }
    }

    fn next_capture_seq(&self) -> u64 {
        paw_platform::next_capture_seq()
    }

    fn drain_pointer(&self) -> (Vec<OsPointerEvent>, QueueOverflowMeta) {
        self.pointer_queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
    }

    fn drain_lifecycle(&self) -> LifecycleChannelState {
        self.lifecycle_inbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

impl Drop for MacEventMonitors {
    fn drop(&mut self) {
        unsafe {
            if let Some(m) = self.global_mon.take() {
                NSEvent::removeMonitor(&m);
            }
            if let Some(m) = self.local_mon.take() {
                NSEvent::removeMonitor(&m);
            }
            let ws_nc = NSWorkspace::sharedWorkspace().notificationCenter();
            for obs in self.workspace_observers.drain(..) {
                let raw: &AnyObject =
                    &*((&*obs as *const ProtocolObject<dyn NSObjectProtocol>) as *const AnyObject);
                ws_nc.removeObserver(raw);
            }
            let def_nc = NSNotificationCenter::defaultCenter();
            for obs in self.default_observers.drain(..) {
                let raw: &AnyObject =
                    &*((&*obs as *const ProtocolObject<dyn NSObjectProtocol>) as *const AnyObject);
                def_nc.removeObserver(raw);
            }
        }
    }
}

fn cursor_moved(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() > 0.25 || (a.1 - b.1).abs() > 0.25
}

fn append_hover_samples(
    events: &mut Vec<TimestampedPointerEvent>,
    mid: TimestampedPointerEvent,
    end: (f64, f64),
    ts_ms: f64,
    capture_seq: u64,
    display: DisplayKey,
) {
    let moved = mid.display_key != Some(display)
        || mid.capture_pos.is_some_and(|pos| cursor_moved(pos, end));
    events.push(mid);
    if moved {
        events.push(TimestampedPointerEvent {
            ts_ms,
            capture_seq,
            display_key: Some(display),
            capture_pos: Some(end),
            kind: PointerInputKind::MoveReleased { x: end.0, y: end.1 },
        });
    }
}

fn find_display_for_point(displays: &[DesktopDisplayInfo], x: f64, y: f64) -> DesktopDisplayInfo {
    for &d in displays {
        let b = d.logical_bounds;
        if x >= b.x && x < b.x + b.width && y >= b.y && y < b.y + b.height {
            return d;
        }
    }
    displays[0]
}

/// Track the user's pointer at interactive timer precision only while
/// following. Idle, sleep, pause and shutdown release the activity token.
#[derive(Default)]
struct TrackingActivity(Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>);

impl TrackingActivity {
    fn set_active(&mut self, active: bool) {
        if active == self.0.is_some() {
            return;
        }
        let process = NSProcessInfo::processInfo();
        if let Some(token) = self.0.take() {
            // SAFETY: token comes from the matching begin call on this process.
            unsafe { process.endActivity(&token) };
        } else {
            let options = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep
                | NSActivityOptions::LatencyCritical;
            self.0 = Some(process.beginActivityWithOptions_reason(
                options, &NSString::from_str("Tracking pointer movement"),
            ));
        }
    }
}

impl Drop for TrackingActivity {
    fn drop(&mut self) {
        self.set_active(false);
    }
}

fn pump_macos_events_nonblocking(mtm: MainThreadMarker) {
    dispatch_events(mtm, Duration::ZERO);
}

/// AppKit can block on a WindowServer round trip even when passed distantPast.
/// During active tracking, service the main run loop while waiting between
/// submissions. Stop fetching when the budget expires, including after a menu.
/// Only a nil response proves the queue drained. A full batch, a nested
/// menu loop or a dispatch that consumed the budget still needs a fresh poll.
fn dispatch_events(mtm: MainThreadMarker, budget: Duration) -> bool {
    let app = NSApplication::sharedApplication(mtm);
    let start = Instant::now();
    let stop = if budget.is_zero() {
        NSDate::distantPast()
    } else {
        NSDate::dateWithTimeIntervalSinceNow(budget.as_secs_f64())
    };
    let mode = unsafe { objc2_foundation::NSDefaultRunLoopMode };
    let mut drained = false;
    for _ in 0..32 {
        let ev = app.nextEventMatchingMask_untilDate_inMode_dequeue(
            NSEventMask::Any,
            Some(&stop),
            mode,
            true,
        );
        match ev {
            Some(e) => {
                // P1-R9-02: Enter RAII dispatch scope with `e.timestamp() * 1000.0` so hotkey,
                // tray menu, and U2 control callbacks inside `sendEvent:` stamp exact event
                // occurrence time rather than post-sleep callback time!
                let _dispatch_scope = MacosDispatchScope::enter(e.timestamp() * 1000.0);
                app.sendEvent(&e);
                if !budget.is_zero() && start.elapsed() >= budget {
                    break;
                }
            }
            None => {
                drained = true;
                break;
            }
        }
    }
    // A timed AppKit wait already runs the default mode. Only immediate
    // polls need a separate chance to deliver timers and dispatch sources.
    if budget.is_zero() {
        let _ = NSRunLoop::mainRunLoop().runMode_beforeDate(mode, &stop);
    }
    drained
}

// Leave room for WindowServer to return from the last AppKit poll. The
// frame deadline itself stays fixed. The cursor is still sampled at the tick.
const EVENT_HEADROOM: Duration = Duration::from_millis(4);

fn final_poll_budget(remaining: Duration, elapsed: Duration) -> Duration {
    remaining.saturating_sub(elapsed + EVENT_HEADROOM)
}

fn needs_appkit_poll(drained_age: Option<Duration>, button_held: bool) -> bool {
    button_held || !matches!(drained_age, Some(age) if age <= EVENT_HEADROOM + Duration::from_millis(2))
}

fn logical_bounds_to_dirty_rect(
    bounds: LogicalRect,
    scale: f64,
    phys_w: u32,
    phys_h: u32,
) -> Option<PhysicalDirtyRect> {
    if phys_w == 0 || phys_h == 0 || bounds.width <= 0.0 || bounds.height <= 0.0 {
        return None;
    }
    let s = scale.max(1.0);
    let pad = (4.0 * s).ceil() as i32;
    let x0 = ((bounds.x * s).floor() as i32 - pad).clamp(0, phys_w as i32);
    let y0 = ((bounds.y * s).floor() as i32 - pad).clamp(0, phys_h as i32);
    let x1 = (((bounds.x + bounds.width) * s).ceil() as i32 + pad).clamp(0, phys_w as i32);
    let y1 = (((bounds.y + bounds.height) * s).ceil() as i32 + pad).clamp(0, phys_h as i32);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(PhysicalDirtyRect {
        x: x0 as u32,
        y: y0 as u32,
        width: (x1 - x0) as u32,
        height: (y1 - y0) as u32,
    })
}

fn open_preferences(
    mtm: MainThreadMarker,
    settings: &PetSettings,
    audio: &Rc<MacAudio>,
    tray: &TrayController,
) -> Result<MacPrefsWindow, String> {
    let mut window = MacPrefsWindow::open(mtm, settings, true)?;
    window.bind_sound_menu(tray.item_controls());
    let audio = Rc::clone(audio);
    window.set_sound_preview(SoundPreview::new(move |settings, event| {
        audio.preview(settings, event);
    }));
    Ok(window)
}

/// Shared production macOS runtime state driving BOTH `run_macos_desktop_app` AND `run_macos_m4_smoke` (`P1-R2-09`)!
struct MacProductionRuntime {
    mtm: MainThreadMarker,
    settings: PetSettings,
    persist_settings: bool,
    tray: TrayController,
    hotkeys: HotkeyController,
    audio: Rc<MacAudio>,
    monitors: MacEventMonitors,
    displays: Vec<DesktopDisplayInfo>,
    display_hz: u32,
    cur_display_key: DisplayKey,
    scale: f64,
    primary_h: f64,
    ctrl: PetController,
    renderer: StickerRenderer,
    layout: OverlayLayoutEngine,
    epoch: DisplayEpoch,
    pet_buf: CpuFrameBuffer,
    pet_win: MacOverlayWindow,
    target_buf: CpuFrameBuffer,
    ripple_bufs: [CpuFrameBuffer; MAX_BG_FX_SLOTS],
    bg_wins: [MacOverlayWindow; MAX_BG_FX_SLOTS],
    bg_target_alpha_bits: [Option<u64>; MAX_BG_FX_SLOTS],
    remote_hit_buf: CpuFrameBuffer,
    remote_hit_win: MacOverlayWindow,
    prefs_win: Option<MacPrefsWindow>,
    sched: FrameScheduler,
    timeline: TimelineStepper,
    screen_locked: bool,
    system_asleep: bool,
    screens_asleep: bool,
    was_stopped: bool,
    buffers_dirty_on_resume: bool,
    last_input_at: Instant,
    last_tick: Instant,
    last_cursor: (f64, f64),
    prev_pet_dirty: Option<PhysicalDirtyRect>,
    prev_pet_pos: (f64, f64),
    last_has_speech_bubble: bool,
    last_target_dot_alpha_bits: Option<u64>,
    session_poll: SessionPoll,
    startup_event_pump_ms: f64,
    tracking_activity: TrackingActivity,
    active_epoch: Option<DisplayEpoch>,
    display_phase: Option<DisplayPhase>,
    mid_frame_hover: Option<TimestampedPointerEvent>,
    drained_at: Option<Instant>,
    observation: Option<Observation>,
    last_pump_us: f64,
    last_before_raster_us: f64,
    last_raster_us: f64,
    last_pixel_export_us: f64,
    last_present_api_us: f64,
    last_present_done_ms: f64,
    last_pet_submitted: bool,
    running: Arc<AtomicBool>,
}

impl MacProductionRuntime {
    fn new(
        mtm: MainThreadMarker,
        settings: PetSettings,
        presenter_kind: MacPresenterKind,
        open_prefs_on_start: bool,
        persist_settings: bool,
        initial_pos: Option<(f64, f64)>,
    ) -> Result<Self, String> {
        let tray = TrayController::new(&settings)?;
        let hotkeys = HotkeyController::new()?;
        let audio = Rc::new(
            MacAudio::new(settings.sound_enabled, settings.volume)
                .map_err(|err| format!("Start CoreAudio worker: {err}"))?,
        );
        audio.apply_settings(&settings);
        let menu_audio = Rc::clone(&audio);
        tray.item_controls().set_preview(SoundPreview::new(move |settings, event| {
            menu_audio.preview(settings, event);
        }));

        let displays = all_displays_info(mtm);
        let cur_disp = primary_display_info(mtm);
        let cur_display_key = cur_disp.key;
        let display_hz = query_macos_display_refresh_hz(mtm, cur_display_key.monitor_id);
        let scale = cur_disp.key.scale_factor();
        let primary_h = cur_disp.primary_logical_height;

        let (init_x, init_y) = initial_pos.unwrap_or_else(|| {
            let loc = NSEvent::mouseLocation();
            (loc.x, primary_h - loc.y)
        });

        let monitors = MacEventMonitors::install();
        let mut ctrl = PetController::new(init_x, init_y, 0x5041_5732);
        ctrl.update_settings(settings.clone());
        let mut renderer = StickerRenderer::new();
        let layout = OverlayLayoutEngine::new_with_render_scale(
            init_x,
            init_y,
            192,
            settings.size * RENDER_SCALE,
        );
        let (ripple_w, ripple_h) = layout.ripple_surface_size();
        let (remote_hit_w, remote_hit_h) = layout.remote_hit_surface_size();

        let epoch = DisplayEpoch(1);
        let pet_buf = CpuFrameBuffer::new(192, 192, scale);
        renderer.preallocate_masks(pet_buf.physical_width(), pet_buf.physical_height());
        let mut pet_win = MacOverlayWindow::new(
            mtm,
            SurfaceLayerRole::PetBody,
            presenter_kind,
            layout.current_pet_rect(),
            scale,
            primary_h,
        )?;
        let target_buf = CpuFrameBuffer::new(28, 28, scale);
        let ripple_bufs = [
            CpuFrameBuffer::new(ripple_w, ripple_h, scale),
            CpuFrameBuffer::new(ripple_w, ripple_h, scale),
        ];
        let mut bg_wins = [
            MacOverlayWindow::new(
                mtm,
                SurfaceLayerRole::WorldFxBackground,
                presenter_kind,
                LogicalRect::centered(init_x, init_y, 28.0, 28.0),
                scale,
                primary_h,
            )?,
            MacOverlayWindow::new(
                mtm,
                SurfaceLayerRole::WorldFxBackground,
                presenter_kind,
                LogicalRect::centered(init_x, init_y, ripple_w as f64, ripple_h as f64),
                scale,
                primary_h,
            )?,
        ];
        for w in &mut bg_wins {
            w.set_visible(false);
            w.release_idle_buffers();
        }
        let remote_hit_buf = CpuFrameBuffer::new(remote_hit_w, remote_hit_h, scale);
        let mut remote_hit_win = MacOverlayWindow::new(
            mtm,
            SurfaceLayerRole::WorldHitForeground,
            presenter_kind,
            LogicalRect::centered(init_x, init_y, remote_hit_w as f64, remote_hit_h as f64),
            scale,
            primary_h,
        )?;
        remote_hit_win.set_visible(false);
        remote_hit_win.release_idle_buffers();

        let prefs_win = if open_prefs_on_start {
            open_preferences(mtm, &settings, &audio, &tray).ok()
        } else {
            None
        };

        // Finish dispatching launch notifications and queued window events
        // before starting the frame clock. The monitors are already installed,
        // so the first tick still observes all pending input and lifecycle edges.
        // No controller step, audio trigger or window submission during setup.
        let startup_pump = Instant::now();
        autoreleasepool(|_| pump_macos_events_nonblocking(mtm));
        let startup_event_pump_ms = startup_pump.elapsed().as_secs_f64() * 1000.;

        // P1-R11-02, P1-R12-01, P1-R12-02: Initialize desktop session lock AND display-sleep state
        // from strictly public CoreGraphics APIs (fail-closed if Unavailable!).
        // (Synthetic smoke tests pass `persist_settings=false`.)
        let initial_screen_locked =
            persist_settings && resolve_initial_lock_state(query_macos_session_lock_state());
        let initial_screens_asleep =
            persist_settings && resolve_initial_displays_asleep(query_macos_displays_asleep());
        if initial_screen_locked || initial_screens_asleep {
            pet_win.set_visible(false);
            pet_win.release_idle_buffers();
        } else if !settings.paused {
            pet_win.preallocate_backing(pet_buf.physical_width(), pet_buf.physical_height())?;
        }

        let now_ms = macos_uptime_ms();
        ctrl.set_cursor_target(init_x, init_y, now_ms);
        Ok(Self {
            mtm,
            settings,
            persist_settings,
            tray,
            hotkeys,
            audio,
            monitors,
            displays,
            display_hz,
            cur_display_key,
            scale,
            primary_h,
            ctrl,
            renderer,
            layout,
            epoch,
            pet_buf,
            pet_win,
            target_buf,
            ripple_bufs,
            bg_wins,
            bg_target_alpha_bits: [None; MAX_BG_FX_SLOTS],
            remote_hit_buf,
            remote_hit_win,
            prefs_win,
            sched: FrameScheduler::new(display_hz),
            timeline: TimelineStepper::new(now_ms),
            screen_locked: initial_screen_locked,
            system_asleep: false,
            screens_asleep: initial_screens_asleep,
            was_stopped: false,
            buffers_dirty_on_resume: false,
            last_input_at: Instant::now(),
            last_tick: Instant::now(),
            last_cursor: (init_x, init_y),
            prev_pet_dirty: None,
            prev_pet_pos: (init_x, init_y),
            last_has_speech_bubble: false,
            last_target_dot_alpha_bits: None,
            session_poll: SessionPoll::new(),
            startup_event_pump_ms,
            tracking_activity: TrackingActivity::default(),
            active_epoch: None,
            display_phase: None,
            mid_frame_hover: None,
            drained_at: None,
            observation: None,
            last_pump_us: 0.,
            last_before_raster_us: 0.,
            last_raster_us: 0.0,
            last_pixel_export_us: 0.0,
            last_present_api_us: 0.0,
            last_present_done_ms: 0.0,
            last_pet_submitted: false,
            running: Arc::new(AtomicBool::new(true)),
        })
    }

    fn apply_settings_update(&mut self, next: PetSettings) {
        let was_paused = self.settings.paused;
        if self.settings.species_id != next.species_id {
            self.prev_pet_dirty = None;
        }
        self.settings = next;
        self.settings.sanitize();
        // Cut the live callback before settings file I/O or menu updates.
        self.audio.apply_settings(&self.settings);
        if self.persist_settings {
            if let Err(err) = save_settings(&self.settings) {
                eprintln!("[TailKitty] Failed to save settings: {err}");
            }
        }
        self.ctrl.update_settings(self.settings.clone());
        self.layout
            .update_render_scale(self.settings.size * RENDER_SCALE);
        self.tray.sync_settings(&self.settings);
        if let Some(pw) = self.prefs_win.as_mut() {
            pw.sync_external_settings(&self.settings);
        }
        if was_paused && !self.settings.paused {
            let resume_ts = macos_uptime_ms();
            let resume_seq = self.monitors.next_capture_seq();
            self.timeline
                .record_lifecycle_epoch_boundary(resume_ts, Some(resume_seq));
        }
        self.last_input_at = Instant::now();
    }

    fn bump_display_epoch(
        &mut self,
        now_ms: f64,
        reset_pt: (f64, f64),
        lifecycle_boundary: Option<(f64, Option<u64>)>,
    ) {
        self.displays = all_displays_info(self.mtm);
        let fresh_primary_h = self.displays[0].primary_logical_height;
        let cur_disp = find_display_for_point(&self.displays, reset_pt.0, reset_pt.1);
        self.cur_display_key = cur_disp.key;
        self.display_hz = query_macos_display_refresh_hz(self.mtm, self.cur_display_key.monitor_id);
        self.scale = cur_disp.key.scale_factor();
        self.primary_h = fresh_primary_h;
        self.last_cursor = reset_pt;
        if let Some((lc_ts, lc_seq)) = lifecycle_boundary {
            self.timeline.record_lifecycle_epoch_boundary(lc_ts, lc_seq);
            self.timeline.resync_clock(now_ms.max(lc_ts));
        } else {
            self.timeline.reset_drag();
        }

        self.epoch = self.epoch.next();
        self.ctrl
            .reset_for_monitor_change(reset_pt.0, reset_pt.1, Some(self.epoch.0));
        self.layout.reset_transient_effects();
        self.prev_pet_dirty = None;
        self.bg_target_alpha_bits = [None; MAX_BG_FX_SLOTS];

        self.pet_win.set_primary_logical_height(self.primary_h);
        self.pet_win.set_display_epoch(self.epoch);
        self.pet_win.release_idle_buffers();
        for w in &mut self.bg_wins {
            w.set_primary_logical_height(self.primary_h);
            w.set_display_epoch(self.epoch);
            w.release_idle_buffers();
        }
        self.remote_hit_win
            .set_primary_logical_height(self.primary_h);
        self.remote_hit_win.set_display_epoch(self.epoch);
        self.remote_hit_win.release_idle_buffers();
        self.buffers_dirty_on_resume = true;
    }

    /// Service AppKit in the slack between submissions, with a mid-frame
    /// hover sample and a second drain close to the next scheduled tick.
    /// Never extend the absolute interval to pay for event dispatch.
    fn wait_for_frame(&mut self, clock: &mut FrameClock, start: Instant, interval: Duration) -> u64 {
        let active = self.tracking_activity.0.is_some();
        let epoch = active.then_some(self.epoch);
        let mut alignment = None;
        if epoch != self.active_epoch {
            self.active_epoch = epoch;
            self.display_phase = epoch.and_then(|_| display_phase(self.mtm, self.cur_display_key.monitor_id));
            alignment = self.display_phase;
        }
        clock.wait(start, interval, alignment, |remaining| {
            if !active {
                return;
            }
            autoreleasepool(|_| {
                let begin = Instant::now();
                let mid = remaining.saturating_sub(interval / 2);
                let mut drained = None;
                if !mid.is_zero() && dispatch_events(self.mtm, mid) && NSEvent::pressedMouseButtons() == 0 {
                    drained = Some(Instant::now());
                    let pos = NSEvent::mouseLocation();
                    let (x, y) = (pos.x, self.primary_h - pos.y);
                    if cursor_moved(self.last_cursor, (x, y)) {
                        self.mid_frame_hover = Some(TimestampedPointerEvent {
                            ts_ms: macos_uptime_ms(),
                            capture_seq: self.monitors.next_capture_seq(),
                            display_key: Some(find_display_for_point(&self.displays, x, y).key),
                            capture_pos: Some((x, y)),
                            kind: PointerInputKind::MoveReleased { x, y },
                        });
                    }
                }
                // A slow frame may still have time for the final poll even
                // if it already missed the midpoint. If the first drain ran
                // late and returned nil, retain it for the freshness check.
                let tail = final_poll_budget(remaining, begin.elapsed());
                self.drained_at = if tail.is_zero() {
                    drained
                } else if dispatch_events(self.mtm, tail) && NSEvent::pressedMouseButtons() == 0 {
                    Some(Instant::now())
                } else {
                    None
                };
            });
        })
    }

    /// Executes ONE real production runtime tick (`P1-R2-01`, `P1-R2-05`, `P1-R2-06`, `P1-R2-07`, `P1-R2-09`).
    /// When `injected_events` is `Some(...)` (used by `--m4-smoke-secs`), synthetic pointer events
    /// flow through the EXACT same epoch filter, chronological `TimelineStepper`, `FrameScheduler`,
    /// framebuffer resize, and `MacOverlayWindow::present` path as live OS events!
    fn tick_once(
        &mut self,
        injected_events: Option<Vec<TimestampedPointerEvent>>,
        poll_live_os: bool,
    ) -> Result<FrameTier, String> {
        let frame_start = Instant::now();
        let mut out_tier = FrameTier::Stopped;
        self.last_raster_us = 0.0;
        self.last_pixel_export_us = 0.0;
        self.last_present_api_us = 0.0;
        self.last_pet_submitted = false;

        autoreleasepool(|_| -> Result<(), String> {
            // P1-R5-03: Pump AppKit events FIRST, then read `now_ms` so tick timestamps are never
            // earlier than pumped lifecycle/pointer notifications!
            // Consume a successful pre-drain only once. Fall back for busy
            // queues, stale observations, buttons, startup and inactive tiers.
            let age = self.drained_at.take().map(|at| at.elapsed());
            if needs_appkit_poll(age, NSEvent::pressedMouseButtons() != 0) {
                pump_macos_events_nonblocking(self.mtm);
            }
            let mid_frame_hover = self.mid_frame_hover.take();
            self.last_pump_us = frame_start.elapsed().as_secs_f64() * 1e6;
            let now_ms = macos_uptime_ms();

            // 1. Apply overflow-immune per-channel lifecycle state + public OS session/display-power
            // reconciliation (`P1-11`, `P1-R5-03`, `P1-R11-02`, `P1-R12-01`, `P1-R12-02`, `P1-R13-01`, `P2-R13-01`)!
            let lc = self.monitors.drain_lifecycle();
            let mut lc_flags = RuntimeLifecycleFlags {
                screen_locked: self.screen_locked,
                session_disconnected: false,
                system_asleep: self.system_asleep,
                display_asleep: self.screens_asleep,
            };
            let (os_lock_poll, os_disp_poll) = if poll_live_os {
                self.session_poll.read(lc.any_event() || lc_flags.is_suspended())
            } else {
                (paw_platform::OsSessionLockState::Unavailable, None)
            };
            // A recorded pointer path stays on its own monitor even if the user's
            // physical mouse is on another screen. Keep live power/session checks.
            let poll_live_os_cursor = poll_live_os && injected_events.is_none();
            let lc_out = reconcile_runtime_lifecycle_tick(
                &mut lc_flags,
                lc,
                poll_live_os,
                os_lock_poll,
                os_disp_poll,
                || (now_ms, self.monitors.next_capture_seq()),
            );
            self.screen_locked = lc_flags.screen_locked;
            self.system_asleep = lc_flags.system_asleep;
            self.screens_asleep = lc_flags.display_asleep;
            let mut need_epoch_reset = lc_out.need_epoch_reset;
            let latest_lc_boundary = lc_out.latest_lc_boundary;
            if lc_out.saw_system_wake {
                self.audio.notify_device_change();
            }
            let suspended_env = lc_out.suspended_env;

            // 2. Poll Tray + Global Hotkeys + Lazy U2 Preferences events and replay in exact
            // capture-sequence order (`P1-R7-03`)!
            let mut merged_controls: Vec<StampedControlAction> = Vec::new();
            merged_controls.extend(self.tray.poll_actions().into_iter().map(StampedControlAction::from));
            for st_hk in self.hotkeys.poll_actions() {
                let kind = match st_hk.action {
                    HotkeyAction::TogglePause => ControlActionKind::TogglePause,
                    HotkeyAction::TriggerMeow => ControlActionKind::TriggerMeow,
                    HotkeyAction::OpenPreferences => ControlActionKind::OpenPreferences,
                };
                merged_controls.push(StampedControlAction {
                    seq: st_hk.seq,
                    ts_ms: st_hk.ts_ms,
                    kind,
                });
            }
            if let Some(pw) = self.prefs_win.as_mut() {
                let dt_p = frame_start
                    .duration_since(self.last_tick)
                    .as_secs_f64()
                    .clamp(0.0, 0.1);
                for st_pev in pw.poll_events(dt_p, suspended_env) {
                    match st_pev.event {
                        PrefsEvent::Delta(delta) => {
                            merged_controls.push(StampedControlAction {
                                seq: st_pev.seq,
                                ts_ms: st_pev.ts_ms,
                                kind: ControlActionKind::PrefsDelta(delta),
                            });
                        }
                        PrefsEvent::Closed => {}
                    }
                }
                if pw.is_closed() {
                    pw.close_and_release();
                    self.prefs_win = None;
                }
            }

            let ctrl_outcome = if merged_controls.is_empty() {
                crate::timeline::ControlReplayOutcome::default()
            } else {
                let mut next_settings = self.settings.clone();
                let outcome = apply_sequenced_control_actions(&mut next_settings, merged_controls);
                if outcome.quit_req {
                    self.running.store(false, Ordering::Relaxed);
                }
                if outcome.open_prefs_req {
                    if let Some(pw) = &self.prefs_win {
                        pw.focus(self.mtm);
                    } else if let Ok(pw) = open_preferences(self.mtm, &next_settings, &self.audio, &self.tray) {
                        self.prefs_win = Some(pw);
                    }
                }
                if outcome.settings_dirty {
                    // Skip redundant resume boundary inside apply_settings_update when outcome carries
                    // the exact capture-time `(r_ts, r_seq)` below!
                    let prev_paused_before_apply = self.settings.paused;
                    if self.settings.species_id != next_settings.species_id {
                        self.prev_pet_dirty = None;
                    }
                    self.settings = next_settings;
                    self.settings.sanitize();
                    self.audio.apply_settings(&self.settings);
                    if self.persist_settings {
                        if let Err(err) = save_settings(&self.settings) {
                            eprintln!("[TailKitty] Failed to save settings: {err}");
                        }
                    }
                    self.ctrl.update_settings(self.settings.clone());
                    self.layout.update_render_scale(self.settings.size * RENDER_SCALE);
                    self.tray.sync_settings(&self.settings);
                    if let Some(pw) = self.prefs_win.as_mut() {
                        pw.sync_external_settings(&self.settings);
                    }
                    if prev_paused_before_apply
                        && !self.settings.paused
                        && outcome.latest_resume_boundary.is_none()
                    {
                        self.timeline.record_lifecycle_epoch_boundary(
                            now_ms,
                            Some(self.monitors.next_capture_seq()),
                        );
                    }
                    self.last_input_at = Instant::now();
                }
                outcome
            };
            // P1-R7-03: Apply the EXACT capture-time `(r_ts, r_seq)` boundary from the latest Resume
            // action so pre-resume clicks are dropped while post-resume clicks survive, and cancel
            // active grabs/strikes SILENTLY (zero spurious YarnDrop)!
            if ctrl_outcome.saw_pause_transition && !self.settings.paused {
                if let Some((r_ts, r_seq)) = ctrl_outcome.latest_resume_boundary {
                    self.timeline
                        .record_lifecycle_epoch_boundary(r_ts, Some(r_seq));
                }
                self.ctrl.cancel_all_transient_interactions_silent();
                self.layout.reset_transient_effects();
            }

            if !self.running.load(Ordering::Relaxed) {
                return Ok(());
            }

            // 3. Resolve Display & DisplayEpoch BEFORE applying destination pointer events (P1-R2-05, P1-R8-04!)
            // P1-R8-04: Sample `cursor_obs_ms` and `cursor_obs_seq` IMMEDIATELY adjacent to
            // `NSEvent::mouseLocation()` AFTER prefs opening/persistence/sync so display observation
            // timestamps never lag behind main-thread UI work!
            let live_loc = NSEvent::mouseLocation();
            let cursor_obs_ms = macos_uptime_ms();
            let cursor_obs_seq = self.monitors.next_capture_seq();
            let now_ms = now_ms.max(cursor_obs_ms);
            let probe_x = live_loc.x;
            let probe_y = self.primary_h - live_loc.y;
            if poll_live_os_cursor {
                let active_disp = find_display_for_point(&self.displays, probe_x, probe_y);
                if active_disp.key != self.cur_display_key {
                    need_epoch_reset = true;
                }
            }
            if need_epoch_reset {
                let fresh_displays = all_displays_info(self.mtm);
                let fresh_primary_h = fresh_displays[0].primary_logical_height;
                let reset_pt = if poll_live_os_cursor {
                    (live_loc.x, fresh_primary_h - live_loc.y)
                } else {
                    self.last_cursor
                };
                self.bump_display_epoch(now_ms, reset_pt, latest_lc_boundary);
            }

            // 4. Collect pointer events tagged with originating DisplayKey, capture_seq & capture_pos (`P1-R5-01..03`).
            // IMPORTANT (`P1-R5-02`): Never mutate `self.last_cursor` from raw unfiltered events!
            let active_input = !self.settings.paused && !suspended_env;
            let mut frame_events: Vec<TimestampedPointerEvent> = Vec::new();
            let (os_drained, pointer_overflow) = self.monitors.drain_pointer();
            let overflow_epoch_reset = self
                .timeline
                .apply_pointer_queue_overflow(pointer_overflow, now_ms, &mut self.ctrl);
            let live_pt_on_cur_display = if poll_live_os_cursor {
                let qx = live_loc.x;
                let qy = self.primary_h - live_loc.y;
                let d = find_display_for_point(&self.displays, qx, qy);
                if d.key == self.cur_display_key {
                    Some((qx, qy))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(inj) = injected_events {
                if !inj.is_empty() && active_input {
                    self.last_input_at = Instant::now();
                }
                frame_events.extend(inj);
            } else {
                // Hardware events own the entire interval across transitions.
                // Never infer a release during a drag, replay through a resume,
                // or transplant a sample across display/lifecycle boundaries.
                if let (Some(mid), Some(end)) = (mid_frame_hover, live_pt_on_cur_display) {
                    if active_input && os_drained.is_empty() && !need_epoch_reset
                        && !overflow_epoch_reset && !self.was_stopped
                        && !ctrl_outcome.saw_pause_transition && NSEvent::pressedMouseButtons() == 0
                    {
                        append_hover_samples(
                            &mut frame_events, mid, end, cursor_obs_ms, cursor_obs_seq,
                            self.cur_display_key,
                        );
                        self.last_input_at = Instant::now();
                    }
                }
                for ev in os_drained {
                    match ev {
                        OsPointerEvent::Move {
                            seq,
                            appkit_x,
                            appkit_y,
                            ts_ms,
                            provenance,
                        } => {
                            let qx = appkit_x;
                            let qy = self.primary_h - appkit_y;
                            let ev_disp = find_display_for_point(&self.displays, qx, qy);
                            if active_input {
                                self.last_input_at = Instant::now();
                                frame_events.push(TimestampedPointerEvent {
                                    ts_ms,
                                    capture_seq: seq,
                                    display_key: Some(ev_disp.key),
                                    capture_pos: Some((qx, qy)),
                                    kind: match provenance {
                                        OsMoveProvenance::LeftDragged => {
                                            PointerInputKind::Move { x: qx, y: qy }
                                        }
                                        OsMoveProvenance::Released => {
                                            PointerInputKind::MoveReleased { x: qx, y: qy }
                                        }
                                        OsMoveProvenance::OtherDragged => {
                                            PointerInputKind::CursorSync { x: qx, y: qy }
                                        }
                                    },
                                });
                            }
                        }
                        OsPointerEvent::MouseDown {
                            seq,
                            button,
                            appkit_x,
                            appkit_y,
                            ts_ms,
                        } => {
                            let qx = appkit_x;
                            let qy = self.primary_h - appkit_y;
                            let ev_disp = find_display_for_point(&self.displays, qx, qy);
                            if active_input {
                                self.last_input_at = Instant::now();
                                frame_events.push(TimestampedPointerEvent {
                                    ts_ms,
                                    capture_seq: seq,
                                    display_key: Some(ev_disp.key),
                                    capture_pos: Some((qx, qy)),
                                    kind: PointerInputKind::MouseDown {
                                        button,
                                        x: qx,
                                        y: qy,
                                    },
                                });
                            }
                        }
                        OsPointerEvent::MouseUp {
                            seq,
                            button,
                            appkit_x,
                            appkit_y,
                            ts_ms,
                        } => {
                            let qx = appkit_x;
                            let qy = self.primary_h - appkit_y;
                            let ev_disp = find_display_for_point(&self.displays, qx, qy);
                            frame_events.push(TimestampedPointerEvent {
                                ts_ms,
                                capture_seq: seq,
                                display_key: Some(ev_disp.key),
                                capture_pos: Some((qx, qy)),
                                kind: PointerInputKind::MouseUp { button },
                            });
                        }
                        OsPointerEvent::Scroll {
                            seq,
                            delta_y,
                            appkit_x,
                            appkit_y,
                            ts_ms,
                        } => {
                            if active_input {
                                let qx = appkit_x;
                                let qy = self.primary_h - appkit_y;
                                let ev_disp = find_display_for_point(&self.displays, qx, qy);
                                self.last_input_at = Instant::now();
                                frame_events.push(TimestampedPointerEvent {
                                    ts_ms,
                                    capture_seq: seq,
                                    display_key: Some(ev_disp.key),
                                    capture_pos: Some((qx, qy)),
                                    kind: PointerInputKind::Scroll { delta_y },
                                });
                            }
                        }
                    }
                }
            }

            let confirmed_obs = if poll_live_os_cursor {
                Some((cursor_obs_ms, cursor_obs_seq))
            } else {
                Some((cursor_obs_ms, 0))
            };
            let (mut filtered_events, crossed_foreign) = self.timeline.filter_and_advance_epoch(
                frame_events,
                self.cur_display_key,
                confirmed_obs,
            );

            // Live cursor move fallback strictly on `self.cur_display_key` if no surviving Move occurred
            let saw_surviving_move = filtered_events.iter().any(|e| {
                matches!(
                    e.kind,
                    PointerInputKind::Move { .. }
                        | PointerInputKind::MoveReleased { .. }
                        | PointerInputKind::CursorSync { .. }
                )
            });
            if !saw_surviving_move {
                if let Some((qx, qy)) = live_pt_on_cur_display {
                    if cursor_moved(self.last_cursor, (qx, qy)) {
                        if active_input {
                            self.last_input_at = Instant::now();
                            let held = is_primary_mouse_button_down();
                            filtered_events.push(TimestampedPointerEvent {
                                ts_ms: now_ms,
                                capture_seq: self.monitors.next_capture_seq(),
                                display_key: Some(self.cur_display_key),
                                capture_pos: Some((qx, qy)),
                                kind: if held {
                                    PointerInputKind::Move { x: qx, y: qy }
                                } else {
                                    PointerInputKind::MoveReleased { x: qx, y: qy }
                                },
                            });
                        }
                    }
                }
            }

            // P1-R5-02: Resolve authoritative destination cursor strictly from surviving destination
            // events or live cursor on `self.cur_display_key` — NEVER from rejected foreign Move(B)!
            let dest_cursor = resolve_authoritative_dest_cursor(
                &filtered_events,
                live_pt_on_cur_display,
                self.last_cursor,
            );
            self.last_cursor = dest_cursor;

            if (crossed_foreign || overflow_epoch_reset) && !need_epoch_reset {
                // Rapid A -> B -> A crossing or evicted queue history: reset strictly on A (`dest_cursor`)!
                self.bump_display_epoch(now_ms, dest_cursor, None);
            }

            // P2-R9-01: Execute surviving post-reset Meow AFTER all lifecycle/epoch resets complete
            // so an earlier `Unlock #8` reset never wipes out a later `Resume #11 -> Meow #12`!
            if should_fire_post_reset_meow(
                ctrl_outcome.trigger_meow_seq,
                latest_lc_boundary.and_then(|(_, s)| s),
                self.settings.paused,
                suspended_env,
            ) {
                self.ctrl.trigger_meow(true);
                self.last_input_at = Instant::now();
            }

            // 5. Tiered frame scheduler evaluation (active monitor Hz, stationary TargetDot doesn't pin Active)
            let dt_wall = frame_start
                .duration_since(self.last_tick)
                .as_secs_f64()
                .clamp(1.0 / 360.0, 0.25);
            self.last_tick = frame_start;
            let pet_speed = (self.ctrl.x - self.prev_pet_pos.0)
                .hypot(self.ctrl.y - self.prev_pet_pos.1)
                / dt_wall.max(1e-4);
            self.prev_pet_pos = (self.ctrl.x, self.ctrl.y);

            let cur_dot_bits = self.ctrl.get_target_ripple().map(|d| d.alpha.to_bits());
            let target_dot_animating = cur_dot_bits != self.last_target_dot_alpha_bits;
            self.last_target_dot_alpha_bits = cur_dot_bits;

            let (tier, _hz, entered_stopped) = self.sched.evaluate(SchedulerInput {
                paused: self.settings.paused,
                screen_locked: self.screen_locked,
                display_asleep: self.system_asleep || self.screens_asleep,
                active_clip: self.ctrl.get_active_clip(),
                has_active_ripples: !self.ctrl.click_ripples.is_empty(),
                has_speech_bubble: self.last_has_speech_bubble,
                has_target_dot: target_dot_animating,
                is_grabbing: self.ctrl.is_grabbing(),
                pet_speed_px_s: pet_speed,
                recent_input_age_sec: self.last_input_at.elapsed().as_secs_f64(),
                display_refresh_hz: tracking_hz(self.display_hz),
            });
            out_tier = tier;
            self.tracking_activity.set_active(tier == FrameTier::Active);

            if entered_stopped {
                self.audio.release_for_suspend();
                self.was_stopped = true;
                self.timeline.reset_drag();
                self.ctrl.cancel_all_transient_interactions_silent();
                self.layout.reset_transient_effects();
                self.pet_win.set_visible(false);
                self.pet_win.release_idle_buffers();
                for w in &mut self.bg_wins {
                    w.set_visible(false);
                    w.release_idle_buffers();
                }
                self.remote_hit_win.set_visible(false);
                self.remote_hit_win.release_idle_buffers();
                self.bg_target_alpha_bits = [None; MAX_BG_FX_SLOTS];
                self.prev_pet_dirty = None;
                self.buffers_dirty_on_resume = true;
            }

            if tier == FrameTier::Stopped {
                // P1-08: Continue polling retired IOSurface reclamation while Stopped!
                self.pet_win.poll_reclaim();
                for w in &mut self.bg_wins {
                    w.poll_reclaim();
                }
                self.remote_hit_win.poll_reclaim();
                return Ok(());
            }

            let mut step_events = filtered_events;
            if self.was_stopped {
                self.was_stopped = false;
                self.audio.resume();
                self.timeline.resync_clock(now_ms);
                // P2-08 & P1-R11-01: Cursor-target-only resync on resume (never synthesizes drag!)
                append_resume_cursor_sync(
                    &mut step_events,
                    now_ms,
                    self.monitors.next_capture_seq(),
                    self.cur_display_key,
                    self.last_cursor,
                );
            }
            if self.buffers_dirty_on_resume {
                self.buffers_dirty_on_resume = false;
                let (rw, rh) = self.layout.ripple_surface_size();
                let (hw, hh) = self.layout.remote_hit_surface_size();
                self.pet_buf.resize_if_needed(
                    self.layout.current_pet_tier(),
                    self.layout.current_pet_tier(),
                    self.scale,
                );
                self.renderer.preallocate_masks(
                    self.pet_buf.physical_width(),
                    self.pet_buf.physical_height(),
                );
                self.pet_win.preallocate_backing(
                    self.pet_buf.physical_width(),
                    self.pet_buf.physical_height(),
                )?;
                self.target_buf.resize_if_needed(28, 28, self.scale);
                for b in &mut self.ripple_bufs {
                    b.resize_if_needed(rw, rh, self.scale);
                }
                self.remote_hit_buf.resize_if_needed(hw, hh, self.scale);
            }

            // 6. Unified chronological input + bounded <= 50ms simulation stepping (`P1-R2-01`)
            if let Some(trace) = &mut self.observation {
                trace.sample(&step_events);
            }
            let (pose, mut sound_events) =
                self.timeline
                    .step_chronological(&mut self.ctrl, step_events, now_ms, active_input);
            // P1-R9-03: Reconcile physical primary mouse button state (disarms drag cleanly if an
            // AppKit nested control tracking loop swallowed `LeftMouseUp`!).
            if poll_live_os_cursor && active_input {
                sound_events.extend(
                    self.timeline
                        .reconcile_physical_left_button(is_primary_mouse_button_down(), &mut self.ctrl),
                );
            }
            for ev in sound_events {
                self.audio.trigger(ev);
            }
            let sim_now_ms = self.timeline.sim_clock_ms();
            self.last_has_speech_bubble = pose.vfx.speech_bubble.is_some();

            let render_scale = self.ctrl.get_effective_scale() * RENDER_SCALE;
            let ground_world_y = self.ctrl.y;
            let plan = self.layout.plan_frame(
                &pose,
                self.ctrl.facing_angle,
                self.settings.species(),
                self.ctrl.x,
                ground_world_y,
                render_scale,
                self.settings.size * RENDER_SCALE,
                self.scale,
                dt_wall,
                true,
                false,
                &self.ctrl.click_ripples,
                self.ctrl.get_target_ripple(),
            );

            if self
                .pet_buf
                .resize_if_needed(plan.pet_tier, plan.pet_tier, self.scale)
            {
                self.prev_pet_dirty = None;
                self.renderer.preallocate_masks(
                    self.pet_buf.physical_width(),
                    self.pet_buf.physical_height(),
                );
                self.pet_win.preallocate_backing(
                    self.pet_buf.physical_width(),
                    self.pet_buf.physical_height(),
                )?;
            }
            let raster_t0 = Instant::now();
            self.last_before_raster_us = raster_t0.duration_since(frame_start).as_secs_f64() * 1e6;
            if let Some(d) = self.prev_pet_dirty {
                self.pet_buf.clear_transparent_rect(d);
            } else {
                self.pet_buf.clear_transparent();
            }
            if plan.local_ripples.count > 0 {
                render_click_ripples(
                    &mut self.pet_buf,
                    plan.local_ripples.slice(),
                    sim_now_ms,
                    render_scale,
                    plan.pet_rect.x,
                    plan.pet_rect.y,
                );
            }
            let mut opts = RenderPetOptions::new(
                &pose,
                self.ctrl.facing_angle,
                self.settings.species(),
                self.ctrl.x - plan.pet_rect.x,
                ground_world_y - plan.pet_rect.y,
                render_scale,
            );
            opts.surface_origin = (plan.pet_rect.x, plan.pet_rect.y);
            opts.render_world_hit_ticks = plan.render_world_hit_local;
            opts.custom_primary_color = self.settings.custom_primary_color.as_deref();
            opts.custom_eye_color = self.settings.custom_eye_color.as_deref();
            let rres = self.renderer.render(&mut self.pet_buf, &opts);
            self.last_raster_us = raster_t0.elapsed().as_secs_f64() * 1e6;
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
            self.prev_pet_dirty = logical_bounds_to_dirty_rect(
                dirty_union,
                self.scale,
                self.pet_buf.physical_width(),
                self.pet_buf.physical_height(),
            );

            for s in 0..MAX_BG_FX_SLOTS {
                match plan.bg_slots[s] {
                    BgSlotPlan::Idle => {
                        if self.bg_wins[s].is_visible()
                            || self.bg_wins[s].telemetry().active_pool_bytes > 0
                        {
                            self.bg_wins[s].set_visible(false);
                            self.bg_wins[s].release_idle_buffers();
                            self.bg_target_alpha_bits[s] = None;
                        } else {
                            self.bg_wins[s].poll_reclaim();
                        }
                    }
                    BgSlotPlan::ClickRipples(sp) => {
                        self.bg_target_alpha_bits[s] = None;
                        self.ripple_bufs[s].resize_if_needed(
                            sp.rect.width.ceil().max(16.0) as u32,
                            sp.rect.height.ceil().max(16.0) as u32,
                            self.scale,
                        );
                        self.ripple_bufs[s].clear_transparent();
                        render_click_ripples(
                            &mut self.ripple_bufs[s],
                            sp.slice(),
                            sim_now_ms,
                            render_scale,
                            sp.rect.x,
                            sp.rect.y,
                        );
                        let _ = self.bg_wins[s].present(
                            self.epoch,
                            sp.rect,
                            self.scale,
                            SubmissionPlan::Full,
                            Some(&self.ripple_bufs[s]),
                        )?;
                    }
                    BgSlotPlan::TargetDot(td) => {
                        let need_draw = self.bg_target_alpha_bits[s] != Some(td.alpha_bits);
                        if need_draw {
                            self.target_buf.resize_if_needed(28, 28, self.scale);
                            self.target_buf.clear_transparent();
                            render_target_ripple(&mut self.target_buf, td.local_dot, 0.0, 0.0);
                            let (oc, _) = self.bg_wins[s].present(
                                self.epoch,
                                td.rect,
                                self.scale,
                                SubmissionPlan::Full,
                                Some(&self.target_buf),
                            )?;
                            if oc == PresentOutcome::Submitted {
                                self.bg_target_alpha_bits[s] = Some(td.alpha_bits);
                            }
                        } else {
                            let _ = self.bg_wins[s].present(
                                self.epoch,
                                td.rect,
                                self.scale,
                                SubmissionPlan::MoveOnly,
                                None,
                            )?;
                        }
                    }
                }
            }

            if let Some(trace) = &mut self.observation {
                trace.submit_start_ms = macos_uptime_ms();
            }
            let (pet_oc, pet_timing) = self.pet_win.present(
                self.epoch,
                plan.pet_rect,
                self.scale,
                SubmissionPlan::Full,
                Some(&self.pet_buf),
            )?;
            // P1-M5-03: Preserve platform-separated `pixel_export_us` and `present_api_us`
            // directly from `PresentTimingUs` instead of wrapping the entire call!
            self.last_pixel_export_us = pet_timing.pixel_export_us;
            self.last_present_api_us = pet_timing.present_api_us;
            self.last_present_done_ms = macos_uptime_ms();
            self.last_pet_submitted = pet_oc == PresentOutcome::Submitted;

            if let Some(rh) = plan.remote_hit {
                self.remote_hit_buf.resize_if_needed(
                    rh.rect.width.ceil().max(16.0) as u32,
                    rh.rect.height.ceil().max(16.0) as u32,
                    self.scale,
                );
                self.remote_hit_buf.clear_transparent();
                render_paw_impact_ticks_in_window(
                    &mut self.remote_hit_buf,
                    rh.world_pt,
                    rh.progress,
                    render_scale,
                    (rh.rect.x, rh.rect.y),
                    self.ctrl.facing_angle,
                );
                let _ = self.remote_hit_win.present(
                    self.epoch,
                    rh.rect,
                    self.scale,
                    SubmissionPlan::Full,
                    Some(&self.remote_hit_buf),
                )?;
            } else if self.remote_hit_win.is_visible()
                || self.remote_hit_win.telemetry().active_pool_bytes > 0
            {
                self.remote_hit_win.set_visible(false);
                self.remote_hit_win.release_idle_buffers();
            } else {
                self.remote_hit_win.poll_reclaim();
            }

            Ok(())
        })?;

        // All panels have finished committing. Also poll on early-return
        // frames (idle or paused), before waiting for the next deadline.
        if poll_live_os {
            autoreleasepool(|_| self.session_poll.after_frame());
        }
        Ok(out_tier)
    }

    fn shutdown(mut self) {
        if let Some(mut pw) = self.prefs_win.take() {
            pw.close_and_release();
        }
        self.audio.release_for_suspend();
        self.pet_win.close_and_release();
        for w in self.bg_wins {
            w.close_and_release();
        }
        self.remote_hit_win.close_and_release();
    }
}

#[derive(Debug, Serialize)]
pub struct U2LeakBenchSample {
    pub cycle: usize,
    pub phys_footprint_mib: f64,
}

fn session_lock_state_label(st: paw_platform::OsSessionLockState) -> &'static str {
    match st {
        paw_platform::OsSessionLockState::Locked => "locked",
        paw_platform::OsSessionLockState::Unlocked => "unlocked",
        paw_platform::OsSessionLockState::Unavailable => "unavailable",
    }
}

/// Tri-state session-lock tally preserving `Locked`, `Unlocked`, and `Unavailable` independently
/// so unavailable OS observations NEVER masquerade as affirmative unlocked verification (`P1-R3-02`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct SessionStateTally {
    locked_samples: usize,
    unlocked_samples: usize,
    unavailable_samples: usize,
}

impl SessionStateTally {
    fn record(&mut self, st: paw_platform::OsSessionLockState) {
        match st {
            paw_platform::OsSessionLockState::Locked => self.locked_samples += 1,
            paw_platform::OsSessionLockState::Unlocked => self.unlocked_samples += 1,
            paw_platform::OsSessionLockState::Unavailable => self.unavailable_samples += 1,
        }
    }

    fn all_confirmed_unlocked(&self) -> bool {
        self.unlocked_samples > 0 && self.locked_samples == 0 && self.unavailable_samples == 0
    }
}

#[derive(Debug, Serialize)]
pub struct U2LeakBenchReport {
    pub provenance: crate::provenance::ExeProvenance,
    pub total_cycles: usize,
    pub warmup_cycles: usize,
    pub measured_cycles: usize,
    pub activate_app_used: bool,
    pub session_state_before: String,
    pub session_state_after: String,
    pub session_locked_samples: usize,
    pub session_unlocked_samples: usize,
    pub session_unavailable_samples: usize,
    pub all_samples_confirmed_unlocked: bool,
    pub control_change_events_total: usize,
    pub exercised_real_controls: bool,
    pub exercised_user_perform_close: bool,
    pub baseline_mib: f64,
    pub after_cycle_1_mib: f64,
    pub after_warmup_mib: f64,
    pub final_after_close_mib: f64,
    pub steady_delta_mib: f64,
    pub steady_kib_per_cycle: f64,
    pub delta_from_baseline_mib: f64,
    pub steady_net_rust_allocs: isize,
    pub steady_net_rust_bytes: isize,
    pub live_prefs_handlers_after_close: usize,
    pub passed: bool,
    pub samples: Vec<U2LeakBenchSample>,
}

// Nine existing control changes plus a switch and level for each individual sound.
const U2_DELTAS_PER_CYCLE: usize = 9 + 2 * paw_core::controller::SoundKind::ALL.len();

/// M4/M5 Exit Gate Benchmark (Round 4 hardened — production activation & tri-state session provenance):
/// - Opens the real AppKit U2 Preferences Window with production `activate_app = true`, exercises
///   ACTUAL control actions verifying emitted `PrefsEvent::Delta` counts for all controls,
///   and closes via user-driven `performClose:` -> `windowWillClose:`!
/// - Preserves full tri-state CoreGraphics `OsSessionLockState` (`locked | unlocked | unavailable`)
///   counts across pre-run, all cycles, and post-run (`P1-R3-02`) so `Unavailable` observations can
///   NEVER falsely certify `all_samples_confirmed_unlocked == true`!
pub fn run_macos_u2_leak_bench(measured_cycles: usize) -> Result<U2LeakBenchReport, String> {
    let mtm = MainThreadMarker::new().ok_or_else(|| "Must run on macOS main thread".to_string())?;
    let _app = init_macos_accessory_app(mtm);
    let settings = PetSettings::default();
    let warmup_cycles = 10usize;
    let total_cycles = warmup_cycles + measured_cycles;
    let activate_app_used = true;
    let mut session_tally = SessionStateTally::default();
    let state_before = query_macos_session_lock_state();
    session_tally.record(state_before);

    autoreleasepool(|_| {
        pump_macos_events_nonblocking(mtm);
    });
    let baseline_mib = crate::process_phys_footprint_mib()?;
    let mut samples = Vec::with_capacity(total_cycles + 1);
    samples.push(U2LeakBenchSample {
        cycle: 0,
        phys_footprint_mib: baseline_mib,
    });

    let mut after_cycle_1_mib = baseline_mib;
    let mut after_warmup_mib = baseline_mib;
    let mut steady_net_rust_allocs: isize = 0;
    let mut steady_net_rust_bytes: isize = 0;
    let mut saw_user_close_count = 0usize;
    let mut control_change_events_total = 0usize;

    for c in 1..=total_cycles {
        session_tally.record(query_macos_session_lock_state());
        let track_rust_heap = c > warmup_cycles;
        let (cycle_res, net_a, net_b) =
            crate::measure_net_rust_heap(track_rust_heap, || -> Result<(bool, usize), String> {
                autoreleasepool(|_| -> Result<(bool, usize), String> {
                    let mut prefs = MacPrefsWindow::open(mtm, &settings, activate_app_used)?;
                    pump_macos_events_nonblocking(mtm);
                    let emitted = prefs.exercise_real_control_actions(c);
                    pump_macos_events_nonblocking(mtm);
                    prefs.perform_user_close();
                    pump_macos_events_nonblocking(mtm);
                    let delegate_fired = prefs.is_closed();
                    prefs.close_and_release();
                    drop(prefs);
                    Ok((delegate_fired, emitted))
                })
            });
        let (closed_by_delegate, emitted) = cycle_res?;
        if closed_by_delegate {
            saw_user_close_count += 1;
        }
        control_change_events_total += emitted;
        if track_rust_heap {
            steady_net_rust_allocs += net_a;
            steady_net_rust_bytes += net_b;
        }

        for _ in 0..3 {
            autoreleasepool(|_| {
                pump_macos_events_nonblocking(mtm);
            });
        }
        std::thread::sleep(Duration::from_millis(25));
        let cur_mib = crate::process_phys_footprint_mib()?;
        if c == 1 {
            after_cycle_1_mib = cur_mib;
        }
        if c == warmup_cycles || c == total_cycles {
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(100));
                autoreleasepool(|_| {
                    pump_macos_events_nonblocking(mtm);
                });
            }
            let settled_mib = crate::process_phys_footprint_mib()?;
            if c == warmup_cycles {
                after_warmup_mib = settled_mib;
            }
            samples.push(U2LeakBenchSample {
                cycle: c,
                phys_footprint_mib: settled_mib,
            });
            continue;
        }
        samples.push(U2LeakBenchSample {
            cycle: c,
            phys_footprint_mib: cur_mib,
        });
    }

    let state_after = query_macos_session_lock_state();
    session_tally.record(state_after);
    let live_prefs_handlers_after_close = crate::prefs_macos::live_prefs_handler_count();
    let final_mib = samples
        .last()
        .map(|s| s.phys_footprint_mib)
        .unwrap_or(baseline_mib);
    let steady_delta_mib = final_mib - after_warmup_mib;
    let steady_kib_per_cycle = (steady_delta_mib * 1024.0) / (measured_cycles.max(1) as f64);
    let delta_from_baseline_mib = final_mib - baseline_mib;
    let exercised_real_controls = control_change_events_total == total_cycles * U2_DELTAS_PER_CYCLE;
    let exercised_user_perform_close = saw_user_close_count == total_cycles;
    let passed = exercised_real_controls
        && exercised_user_perform_close
        && live_prefs_handlers_after_close == 0
        && steady_delta_mib < 1.5
        && steady_net_rust_allocs == 0
        && steady_net_rust_bytes == 0;

    Ok(U2LeakBenchReport {
        provenance: crate::provenance::current_exe_provenance()?,
        total_cycles,
        warmup_cycles,
        measured_cycles,
        activate_app_used,
        session_state_before: session_lock_state_label(state_before).to_string(),
        session_state_after: session_lock_state_label(state_after).to_string(),
        session_locked_samples: session_tally.locked_samples,
        session_unlocked_samples: session_tally.unlocked_samples,
        session_unavailable_samples: session_tally.unavailable_samples,
        all_samples_confirmed_unlocked: session_tally.all_confirmed_unlocked(),
        control_change_events_total,
        exercised_real_controls,
        exercised_user_perform_close,
        baseline_mib,
        after_cycle_1_mib,
        after_warmup_mib,
        final_after_close_mib: final_mib,
        steady_delta_mib,
        steady_kib_per_cycle,
        delta_from_baseline_mib,
        steady_net_rust_allocs,
        steady_net_rust_bytes,
        live_prefs_handlers_after_close,
        passed,
        samples,
    })
}

#[derive(Debug, Serialize)]
pub struct M4SmokeReport {
    pub provenance: crate::provenance::ExeProvenance,
    pub platform: String,
    pub requested_duration_secs: f64,
    pub presenter_default: String,
    pub display_refresh_hz: u32,
    pub app_initialization_ms: f64,
    pub startup_event_pump_ms: f64,
    pub cross_process_single_instance_blocked: bool,
    pub tray_initialized: bool,
    pub hotkeys_registered: usize,
    pub audio_lazy_at_start: bool,
    pub audio_device_watcher_registered: bool,
    pub audio_open_attempts: u64,
    pub audio_open_successes: u64,
    pub audio_open_failures: u64,
    pub audio_opens_phase_a: u64,
    pub audio_opens_phase_bc: u64,
    pub audio_opens_phase_d: u64,
    pub audio_opens_phase_e: u64,
    pub audio_silence_drops: u64,
    pub audio_device_change_drops: u64,
    pub audio_device_switch_drop_delta: u64,
    pub audio_device_switch_reopens: usize,
    pub audio_cold_trigger_ack_ms: f64,
    pub audio_switch_request_times_ms: Vec<f64>,
    pub audio_switch_ack_times_ms: Vec<f64>,
    pub audio_dropped_commands: u64,
    pub audio_suspend_drops: u64,
    pub audio_pause_suspend_drop_delta: u64,
    pub audio_xrun_notifications: u64,
    pub audio_auto_reroutes: u64,
    pub audio_dropped_on_pause: bool,
    pub active_target_hz: u32,
    pub active_attempted_frames: u64,
    pub active_submitted_frames: u64,
    pub active_missed_refresh_deadlines: u64,
    pub active_submit_times_ms: Vec<f64>,
    pub active_first_submit_ms: f64,
    pub active_submit_intervals: crate::LatencyStatsUs,
    pub active_longest_gap_ms: f64,
    pub active_elapsed_secs: f64,
    pub measured_active_hz: f64,
    pub idle_sit_submitted_frames: u64,
    pub idle_sit_elapsed_secs: f64,
    pub measured_idle_sit_hz: f64,
    pub deep_sleep_submitted_frames: u64,
    pub deep_sleep_elapsed_secs: f64,
    pub measured_deep_sleep_hz: f64,
    pub stopped_submitted_frames: u64,
    pub live_resize_allocated_ripple_buf_w: u32,
    pub display_epoch_final: u64,
    pub click_through_all_4_visible: bool,
    pub click_through_session_lock_state: String,
    pub click_through_session_screen_locked: bool,
    pub click_through_hit_underneath: u64,
    pub click_through_other_window_above: u64,
    pub click_through_below_lock_ceiling_hit_underneath: u64,
    pub click_through_below_lock_ceiling_intercepted: u64,
    pub click_through_attempted: u64,
    pub click_through_intercepted: u64,
    pub u2_prefs_opened_and_released: bool,
    pub phys_footprint_mib: f64,
}

// End the benchmark sweep in front of the resting paws. Dropping the cursor
// on the root makes the black cat orbit it again after 500 ms of stillness,
// just as the low-power sampling interval would begin.
fn benchmark_rest_target(ctrl: &PetController) -> (f64, f64) {
    let reach = ctrl.cat_follow_reach();
    let angle = paw_core::types::Direction8::DownLeft.angle_rad();
    (
        ctrl.x + reach * angle.cos(),
        ctrl.y + reach * angle.sin() * paw_core::rig3d::sin_pitch(),
    )
}

/// Rigorous Production-Path M4 Live Smoke Verification (`P1-R2-09`):
/// - Exercises the **EXACT** `MacProductionRuntime::tick_once()` production loop (zero duplicated
///   scripted render loop, zero self-confirming assertions!)
/// - Respects `duration_secs` (clamped `[1.2, 30.0]`)
/// - Counts ACTUAL `pet_win.telemetry().submitted_frames` deltas across Active, IdleSit, DeepSleep,
///   and Stopped (so `stopped_submitted_frames` directly observes real OS presentation submissions!)
/// - Verifies ACTUAL allocated `ripple_bufs[slot].logical_width()` (`>= 380 px`) while rendering an
///   in-flight far ripple grown live from `settings.size = 1.0 -> 2.5` (`P1-R2-07`!)
/// - Reads ACTUAL runtime `pet_win.presenter_kind()` instead of hardcoded string
/// - Verifies strict 4-window geometric intersection click-through (`25/25` strictly inside ALL 4 overlays!)
/// - Enforces EVERY mandatory contract gate in the exit condition!
pub fn run_macos_m4_smoke(duration_secs: f64) -> Result<M4SmokeReport, String> {
    let dur_clamped = if duration_secs.is_finite() {
        duration_secs.clamp(1.2, 30.0)
    } else {
        2.0
    };
    let mtm = MainThreadMarker::new().ok_or_else(|| "Must run on macOS main thread".to_string())?;
    // 1. REAL separate child-process single-instance lock verification
    let smoke_lock_path =
        std::env::temp_dir().join(format!("pawcursor_m4_smoke_{}.lock", std::process::id()));
    let _lock = SingleInstanceGuard::acquire_at_path(&smoke_lock_path)
        .map_err(|e| format!("smoke lock failed: {e}"))?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let child_status = std::process::Command::new(exe)
        .arg(format!("--test-lock-child={}", smoke_lock_path.display()))
        .status()
        .map_err(|e| format!("spawn child lock check failed: {e}"))?;
    let cross_process_single_instance_blocked = child_status.code() == Some(42);

    // Account for application launch separately from the external lock test.
    let init_start = Instant::now();
    let _app = init_macos_accessory_app(mtm);
    let mut settings = PetSettings::default();
    settings.sound_enabled = true;
    settings.volume = 0.04;
    // Allow the meow stream three silent seconds before the first sleep purr.
    // The black cat now counts idle time during its turn toward the pointer.
    settings.idle_sleep_seconds = 2.5;
    settings.show_pointer_dot = false;

    let primary = primary_display_info(mtm);
    let cx0 = primary.logical_bounds.x + primary.logical_bounds.width * 0.5;
    let cy0 = primary.logical_bounds.y + primary.logical_bounds.height * 0.5;

    let mut rt = MacProductionRuntime::new(
        mtm,
        settings,
        default_macos_presenter_kind(),
        false,
        false,
        Some((cx0, cy0)),
    )?;
    let app_initialization_ms = init_start.elapsed().as_secs_f64() * 1000.;
    let startup_event_pump_ms = rt.startup_event_pump_ms;
    let presenter_default = match rt.pet_win.presenter_kind() {
        MacPresenterKind::CgImage => "cgimage",
        MacPresenterKind::IoSurface => "iosurface",
    }
    .to_string();

    // Scale phase windows proportionally to requested `duration_secs`
    let scale_t = dur_clamped / 2.0;
    let active_ms = (450.0 * scale_t).round() as u64;
    let sit_ms = (550.0 * scale_t).round() as u64;
    let sleep_ms = (650.0 * scale_t).round() as u64;
    let stop_ms = (350.0 * scale_t).round() as u64;

    // Phase A: Real production Active chase + audio open + guaranteed device-change invalidation & reopen
    let active_target_hz = tracking_hz(rt.display_hz);
    let mut active_attempted_frames = 0;
    let mut active_missed_refresh_deadlines = 0;
    let mut active_submit_times_ms = Vec::with_capacity(
        (active_ms * u64::from(active_target_hz)).div_ceil(1000) as usize + 1,
    );
    let mut probe = AudioProbe::new(active_ms);
    let mut clock = FrameClock::new();
    let active_t0 = clock.origin();
    let start_ms = macos_uptime_ms();
    let sub_before_active = rt.pet_win.telemetry().submitted_frames;
    rt.ctrl.trigger_meow(false);
    while active_t0.elapsed() < Duration::from_millis(active_ms) {
        let f0 = Instant::now();
        let ang = active_t0.elapsed().as_secs_f64() * 6.0;
        let ts = macos_uptime_ms();
        let evs = vec![TimestampedPointerEvent {
            ts_ms: ts,
            capture_seq: 0,
            display_key: Some(rt.cur_display_key),
            capture_pos: Some((cx0 + ang.cos() * 140.0, cy0 + ang.sin() * 80.0)),
            kind: PointerInputKind::Move {
                x: cx0 + ang.cos() * 140.0,
                y: cy0 + ang.sin() * 80.0,
            },
        }];
        let tier = rt.tick_once(Some(evs), false)?;
        if tier != FrameTier::Active {
            return Err(format!("Expected Active tier during Phase A, got {tier:?}"));
        }
        active_attempted_frames += 1;
        if rt.last_pet_submitted {
            active_submit_times_ms.push(rt.last_present_done_ms - start_ms);
        }
        // An invalidation is injected, but every stream and callback is real.
        // The next normal tick drains the meow. Never synthesize a second frame.
        if probe.observe(rt.audio.status(), macos_uptime_ms() - start_ms) {
            rt.audio.notify_device_change();
            rt.ctrl.trigger_meow(false);
        }
        let iv = rt.sched.frame_interval().ok_or("Phase A tracking suspended")?;
        active_missed_refresh_deadlines += rt.wait_for_frame(&mut clock, f0, iv);
    }
    let active_duration = active_t0.elapsed();
    active_missed_refresh_deadlines += clock.terminal_misses(active_duration);
    let active_elapsed_secs = active_duration.as_secs_f64();
    let active_submitted_frames = rt
        .pet_win
        .telemetry()
        .submitted_frames
        .saturating_sub(sub_before_active);
    let measured_active_hz = (active_submitted_frames as f64) / active_elapsed_secs;
    if active_submit_times_ms.len() as u64 != active_submitted_frames
        || active_submitted_frames < 2
        || active_submitted_frames > active_attempted_frames
    {
        return Err("Missing or inconsistent native window submission times in Phase A".into());
    }
    let mut intervals: Vec<_> = active_submit_times_ms
        .windows(2)
        .map(|pair| (pair[1] - pair[0]) * 1000.0)
        .collect();
    let active_longest_gap_ms = intervals.iter().copied().fold(0.0, f64::max) / 1000.0;
    let active_submit_intervals = crate::compute_stats(&mut intervals);
    let after_a = rt.audio.status();
    let audio_lazy_at_start = after_a.lazy_at_start;
    let audio_device_watcher_registered = after_a.watcher_registered;
    let audio_opens_phase_a = after_a.telemetry.open_successes;
    let device_switch_reopened = probe.complete();
    let audio_device_switch_drop_delta = probe.drops;

    // Phase B: Settle naturally into Sit -> measure REAL production IdleSit (~20 Hz) via submitted frames!
    let (x, y) = benchmark_rest_target(&rt.ctrl);
    let ts_settle = macos_uptime_ms();
    let _ = rt.tick_once(
        Some(vec![TimestampedPointerEvent {
            ts_ms: ts_settle,
            capture_seq: 0,
            display_key: Some(rt.cur_display_key),
            capture_pos: Some((x, y)),
            kind: PointerInputKind::Move { x, y },
        }]),
        false,
    )?;
    let settle_deadline = Instant::now() + Duration::from_millis(900);
    while Instant::now() < settle_deadline {
        rt.last_input_at = Instant::now() - Duration::from_millis(600);
        let tier = rt.tick_once(Some(Vec::new()), false)?;
        if tier == FrameTier::IdleSit {
            break;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    let sit_t0 = Instant::now();
    let sub_before_sit = rt.pet_win.telemetry().submitted_frames;
    let mut sit_end_sub = sub_before_sit;
    let mut sit_end_elapsed = 0.0f64;
    while sit_t0.elapsed() < Duration::from_millis(sit_ms) {
        let f0 = Instant::now();
        let sub_before_tick = rt.pet_win.telemetry().submitted_frames;
        let elapsed_before_tick = sit_t0.elapsed().as_secs_f64();
        rt.last_input_at = Instant::now() - Duration::from_millis(600);
        let tier = rt.tick_once(Some(Vec::new()), false)?;
        if tier == FrameTier::DeepSleep {
            // P2-R5-05: Exclude the first DeepSleep tick's submission & duration from IdleSit counts!
            sit_end_sub = sub_before_tick;
            sit_end_elapsed = elapsed_before_tick;
            break;
        }
        if tier != FrameTier::IdleSit {
            return Err(format!("Expected IdleSit tier during Phase B, got {tier:?}"));
        }
        sit_end_sub = rt.pet_win.telemetry().submitted_frames;
        if let Some(iv) = rt.sched.frame_interval() {
            let rem = iv.saturating_sub(f0.elapsed());
            if !rem.is_zero() {
                std::thread::sleep(rem);
            }
        }
        sit_end_elapsed = sit_t0.elapsed().as_secs_f64();
    }
    let idle_sit_elapsed_secs = sit_end_elapsed.max(1e-4);
    let idle_sit_submitted_frames = sit_end_sub.saturating_sub(sub_before_sit);
    let measured_idle_sit_hz = (idle_sit_submitted_frames as f64) / idle_sit_elapsed_secs;

    // Phase C: Let PetController transition naturally (Sit -> LieDown -> Sleep ~3.0s wall-clock)
    // and measure REAL production DeepSleep (~12 Hz) submitted frames!
    let sleep_wait_deadline = Instant::now() + Duration::from_millis(5000);
    let mut reached_deep_sleep = false;
    while Instant::now() < sleep_wait_deadline {
        rt.last_input_at = Instant::now() - Duration::from_secs(5);
        let tier = rt.tick_once(Some(Vec::new()), false)?;
        if tier == FrameTier::DeepSleep {
            reached_deep_sleep = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if !reached_deep_sleep {
        return Err(format!(
            "PetController did not reach DeepSleep within 5s (clip={:?})",
            rt.ctrl.get_active_clip()
        ));
    }
    let sleep_t0 = Instant::now();
    let sub_before_sleep = rt.pet_win.telemetry().submitted_frames;
    while sleep_t0.elapsed() < Duration::from_millis(sleep_ms) {
        let f0 = Instant::now();
        rt.last_input_at = Instant::now() - Duration::from_secs(5);
        let tier = rt.tick_once(Some(Vec::new()), false)?;
        if tier != FrameTier::DeepSleep {
            return Err(format!("Expected DeepSleep tier during Phase C, got {tier:?}"));
        }
        if let Some(iv) = rt.sched.frame_interval() {
            let rem = iv.saturating_sub(f0.elapsed());
            if !rem.is_zero() {
                std::thread::sleep(rem);
            }
        }
    }
    let deep_sleep_elapsed_secs = sleep_t0.elapsed().as_secs_f64().max(1e-4);
    let deep_sleep_submitted_frames = rt
        .pet_win
        .telemetry()
        .submitted_frames
        .saturating_sub(sub_before_sleep);
    let measured_deep_sleep_hz = (deep_sleep_submitted_frames as f64) / deep_sleep_elapsed_secs;
    let opens_after_bc = rt.audio.status().telemetry.open_successes;
    let audio_opens_phase_bc = opens_after_bc.saturating_sub(audio_opens_phase_a);

    // Phase D: Ensure a live stream is active BEFORE Pause so we verify an ACTUAL suspend drop delta (`P1-R2-09`)!
    if !rt.audio.status().stream_open {
        rt.ctrl.trigger_meow(false);
        let _ = rt.tick_once(Some(Vec::new()), false)?;
    }
    let before_pause = wait_for_live_audio(&rt.audio, "before Pause")?;
    let opens_after_d = before_pause.telemetry.open_successes;
    let audio_opens_phase_d = opens_after_d.saturating_sub(opens_after_bc);
    let suspend_drops_before_pause = before_pause.telemetry.suspend_drops;
    let mut paused_settings = rt.settings.clone();
    paused_settings.paused = true;
    rt.apply_settings_update(paused_settings);
    let sub_before_stop = rt.pet_win.telemetry().submitted_frames;
    let stop_t0 = Instant::now();
    while stop_t0.elapsed() < Duration::from_millis(stop_ms) {
        let _ = rt.tick_once(Some(Vec::new()), false)?;
        std::thread::sleep(Duration::from_millis(50));
    }
    let stopped_submitted_frames = rt
        .pet_win
        .telemetry()
        .submitted_frames
        .saturating_sub(sub_before_stop);
    let paused = rt.audio.status();
    let audio_pause_suspend_drop_delta = paused
        .telemetry
        .suspend_drops
        .saturating_sub(suspend_drops_before_pause);
    let audio_dropped_on_pause = !paused.stream_open && audio_pause_suspend_drop_delta >= 1;

    // Phase E: Resume -> spawn an IN-FLIGHT far middle-click ripple at size=1.0, grow live to size=2.5,
    // tick REAL production path, and read ACTUAL allocated `ripple_bufs` logical width (`P1-R2-07` & `P1-R2-09`)!
    let mut resumed_settings = rt.settings.clone();
    resumed_settings.paused = false;
    resumed_settings.size = 1.0;
    rt.apply_settings_update(resumed_settings);
    let resume_ts = macos_uptime_ms();
    rt.bump_display_epoch(resume_ts, (cx0, cy0), Some((resume_ts, None)));

    // A middle click in reach starts the windup. Wait for the actual two-paw contact
    // before resizing, so this exercises an occupied background slot.
    let ts_rip = macos_uptime_ms();
    let rip_x = rt.ctrl.x + 55.0;
    let rip_y = rt.ctrl.y;
    let _ = rt.tick_once(
        Some(vec![TimestampedPointerEvent {
            ts_ms: ts_rip,
            capture_seq: 0,
            display_key: Some(rt.cur_display_key),
            capture_pos: Some((rip_x, rip_y)),
            kind: PointerInputKind::MouseDown {
                button: 1,
                x: rip_x,
                y: rip_y,
            },
        }]),
        false,
    )?;
    if rt.ctrl.get_active_clip() != paw_core::types::ClipId::BothPaws || !rt.ctrl.click_ripples.is_empty() {
        return Err("Expected a two-paw windup before the middle-click ripple".into());
    }
    let contact_deadline = Instant::now() + Duration::from_millis(300);
    while rt.ctrl.click_ripples.is_empty() && Instant::now() < contact_deadline {
        std::thread::sleep(Duration::from_millis(8));
        let _ = rt.tick_once(Some(Vec::new()), false)?;
    }
    let Some(ripple) = rt.ctrl.click_ripples.first().copied() else {
        return Err("Middle-click contact did not produce a ripple".into());
    };
    let initial_ripple_width = rt
        .ripple_bufs
        .iter()
        .map(|b| b.logical_width())
        .max()
        .unwrap_or(0);
    // Grow live to size=2.5 while that EXACT ripple is in flight!
    let mut grown = rt.settings.clone();
    grown.size = 2.5;
    rt.apply_settings_update(grown);
    std::thread::sleep(Duration::from_millis(20));
    let _ = rt.tick_once(Some(Vec::new()), false)?;
    let live_resize_allocated_ripple_buf_w = rt
        .ripple_bufs
        .iter()
        .map(|b| b.logical_width())
        .max()
        .unwrap_or(0);
    let grown_scale = rt.settings.size * RENDER_SCALE;
    if !rt
        .ctrl
        .click_ripples
        .iter()
        .any(|r| r.started_at == ripple.started_at)
        || live_resize_allocated_ripple_buf_w <= initial_ripple_width
        || (live_resize_allocated_ripple_buf_w as f64) < click_ripple_max_bounds(&ripple, grown_scale).width
    {
        return Err("Active ripple did not survive the size change in a large enough surface".into());
    }
    let audio_opens_phase_e = wait_for_live_audio(&rt.audio, "after Resume")?
        .telemetry
        .open_successes
        .saturating_sub(opens_after_d);

    // Phase F: Render ALL 4 overlay windows overlapping at (cx0, cy0) and verify strict 4-window
    // intersection click-through (ALL 25 probe points inside ALL 4 visible overlays simultaneously!)
    let mut restore_sz = rt.settings.clone();
    restore_sz.size = 1.0;
    rt.apply_settings_update(restore_sz);
    let sim_now = macos_uptime_ms();
    autoreleasepool(|_| -> Result<(), String> {
        let dot = paw_core::controller::TargetRipple {
            x: 14.0,
            y: 14.0,
            alpha: 0.9,
        };
        rt.target_buf.resize_if_needed(28, 28, rt.scale);
        rt.target_buf.clear_transparent();
        render_target_ripple(&mut rt.target_buf, dot, 0.0, 0.0);
        let _ = rt.bg_wins[0].present(
            rt.epoch,
            LogicalRect::centered(cx0, cy0, 28.0, 28.0),
            rt.scale,
            SubmissionPlan::Full,
            Some(&rt.target_buf),
        )?;

        let rip = paw_core::controller::ClickRipple {
            x: cx0,
            y: cy0,
            started_at: sim_now - 120.0,
            duration: 0.5,
            scale_mult: 1.0,
        };
        let render_scale = rt.settings.size * RENDER_SCALE;
        let (rw, rh) = rt.layout.ripple_surface_size();
        let rip_rect = LogicalRect::centered(cx0, cy0, rw as f64, rh as f64);
        rt.ripple_bufs[1].resize_if_needed(rw, rh, rt.scale);
        rt.ripple_bufs[1].clear_transparent();
        render_click_ripples(
            &mut rt.ripple_bufs[1],
            &[rip],
            sim_now,
            render_scale,
            rip_rect.x,
            rip_rect.y,
        );
        let _ = rt.bg_wins[1].present(
            rt.epoch,
            rip_rect,
            rt.scale,
            SubmissionPlan::Full,
            Some(&rt.ripple_bufs[1]),
        )?;

        // Ensure pet window is centered right over (cx0, cy0)
        let _ = rt.pet_win.present(
            rt.epoch,
            LogicalRect::centered(
                cx0,
                cy0,
                rt.pet_buf.logical_width() as f64,
                rt.pet_buf.logical_height() as f64,
            ),
            rt.scale,
            SubmissionPlan::Full,
            Some(&rt.pet_buf),
        )?;

        let hit_rect = LogicalRect::centered(cx0, cy0, 120.0, 120.0);
        rt.remote_hit_buf.resize_if_needed(120, 120, rt.scale);
        rt.remote_hit_buf.clear_transparent();
        render_paw_impact_ticks_in_window(
            &mut rt.remote_hit_buf,
            (cx0, cy0),
            0.35,
            render_scale,
            (hit_rect.x, hit_rect.y),
            rt.ctrl.facing_angle,
        );
        let _ = rt.remote_hit_win.present(
            rt.epoch,
            hit_rect,
            rt.scale,
            SubmissionPlan::Full,
            Some(&rt.remote_hit_buf),
        )?;
        pump_macos_events_nonblocking(mtm);
        Ok(())
    })?;

    let click_through_all_4_visible = rt.bg_wins[0].is_visible()
        && rt.bg_wins[1].is_visible()
        && rt.pet_win.is_visible()
        && rt.remote_hit_win.is_visible();
    let ct = verify_live_windowserver_click_through_in_overlap(
        mtm,
        &[&rt.bg_wins[0], &rt.bg_wins[1], &rt.pet_win, &rt.remote_hit_win],
        rt.primary_h,
    );

    // Open & close U2 Preferences once via real user performClose + control actions path
    let mut u2_ok = false;
    autoreleasepool(|_| -> Result<(), String> {
        let mut prefs = MacPrefsWindow::open(mtm, &rt.settings, false)?;
        pump_macos_events_nonblocking(mtm);
        let emitted = prefs.exercise_real_control_actions(1);
        prefs.perform_user_close();
        pump_macos_events_nonblocking(mtm);
        u2_ok = prefs.is_closed() && emitted == U2_DELTAS_PER_CYCLE;
        prefs.close_and_release();
        drop(prefs);
        Ok(())
    })?;
    pump_macos_events_nonblocking(mtm);

    let hotkeys_registered = rt.hotkeys.registered_count();
    let display_refresh_hz = rt.display_hz;
    let display_epoch_final = rt.epoch.0;
    let audio_tel = rt.audio.status().telemetry;
    let phys_footprint_mib = crate::process_phys_footprint_mib()?;

    rt.shutdown();
    let _ = std::fs::remove_file(&smoke_lock_path);

    // P1-R2-09: EVERY mandatory contract gate & phase-specific telemetry delta participates strictly!
    let all_gates_ok = cross_process_single_instance_blocked
        && presenter_default == "cgimage"
        && hotkeys_registered == 3
        && audio_lazy_at_start
        && audio_device_watcher_registered
        && audio_tel.open_successes >= 3
        && audio_tel.open_failures == 0
        && audio_tel.dropped_commands == 0
        && audio_opens_phase_a == 1 + probe.ack_times_ms.len() as u64
        && audio_opens_phase_e >= 1
        && audio_tel.silence_drops >= 1
        && audio_device_switch_drop_delta >= 1
        && device_switch_reopened
        && audio_pause_suspend_drop_delta >= 1
        && audio_dropped_on_pause
        && display_epoch_final >= 2
        && measured_active_hz > 25.0
        && (17.5..=22.5).contains(&measured_idle_sit_hz)
        && (10.5..=13.5).contains(&measured_deep_sleep_hz)
        && stopped_submitted_frames == 0
        && live_resize_allocated_ripple_buf_w >= 380
        && click_through_all_4_visible
        && ct.attempted == 25
        && (if ct.session_screen_locked {
            ct.below_lock_ceiling_hit_underneath == 25
                && ct.below_lock_ceiling_intercepted == 0
                && ct.intercepted_by_overlay == 0
        } else {
            ct.hit_underneath_receiver == 25
                && ct.intercepted_by_overlay == 0
                && ct.other_window_above == 0
        })
        && ct.focus_stolen == 0
        && ct.overlay_property_failures == 0
        && u2_ok;

    if !all_gates_ok {
        return Err(format!(
            "M4 smoke gate failed: lock={cross_process_single_instance_blocked}, presenter={presenter_default}, \
             hotkeys={hotkeys_registered}, audio_lazy={audio_lazy_at_start}, watcher={audio_device_watcher_registered}, \
             audio_tel={audio_tel:?}, probe={probe:?}, dev_reopen={device_switch_reopened}, \
             missed={active_missed_refresh_deadlines}, gap_ms={active_longest_gap_ms:.2}, \
             pause_drop_delta={audio_pause_suspend_drop_delta}, dropped_pause={audio_dropped_on_pause}, epoch={display_epoch_final}, \
             hz=({measured_active_hz:.1}/{measured_idle_sit_hz:.1}/{measured_deep_sleep_hz:.1}), \
             stopped_sub={stopped_submitted_frames}, alloc_rip_w={live_resize_allocated_ripple_buf_w}, \
             all4vis={click_through_all_4_visible}, ct={ct:?}, u2={u2_ok}"
        ));
    }

    Ok(M4SmokeReport {
        provenance: crate::provenance::current_exe_provenance()?,
        platform: "macos".to_string(),
        requested_duration_secs: dur_clamped,
        presenter_default,
        display_refresh_hz,
        app_initialization_ms,
        startup_event_pump_ms,
        cross_process_single_instance_blocked,
        tray_initialized: true,
        hotkeys_registered,
        audio_lazy_at_start,
        audio_device_watcher_registered,
        audio_open_attempts: audio_tel.open_attempts,
        audio_open_successes: audio_tel.open_successes,
        audio_open_failures: audio_tel.open_failures,
        audio_opens_phase_a,
        audio_opens_phase_bc,
        audio_opens_phase_d,
        audio_opens_phase_e,
        audio_silence_drops: audio_tel.silence_drops,
        audio_device_change_drops: audio_tel.device_change_drops,
        audio_device_switch_drop_delta,
        audio_device_switch_reopens: probe.ack_times_ms.len(),
        audio_cold_trigger_ack_ms: probe.cold_ack_ms.unwrap(),
        audio_switch_request_times_ms: probe.request_times_ms,
        audio_switch_ack_times_ms: probe.ack_times_ms,
        audio_dropped_commands: audio_tel.dropped_commands,
        audio_suspend_drops: audio_tel.suspend_drops,
        audio_pause_suspend_drop_delta,
        audio_xrun_notifications: audio_tel.xrun_notifications,
        audio_auto_reroutes: audio_tel.auto_reroutes,
        audio_dropped_on_pause,
        active_target_hz,
        active_attempted_frames,
        active_submitted_frames,
        active_missed_refresh_deadlines,
        active_first_submit_ms: active_submit_times_ms[0],
        active_submit_times_ms,
        active_submit_intervals,
        active_longest_gap_ms,
        active_elapsed_secs,
        measured_active_hz,
        idle_sit_submitted_frames,
        idle_sit_elapsed_secs,
        measured_idle_sit_hz,
        deep_sleep_submitted_frames,
        deep_sleep_elapsed_secs,
        measured_deep_sleep_hz,
        stopped_submitted_frames,
        live_resize_allocated_ripple_buf_w,
        display_epoch_final,
        click_through_all_4_visible,
        click_through_session_lock_state: session_lock_state_label(ct.session_lock_state).to_string(),
        click_through_session_screen_locked: ct.session_screen_locked,
        click_through_hit_underneath: ct.hit_underneath_receiver,
        click_through_other_window_above: ct.other_window_above,
        click_through_below_lock_ceiling_hit_underneath: ct.below_lock_ceiling_hit_underneath,
        click_through_below_lock_ceiling_intercepted: ct.below_lock_ceiling_intercepted,
        click_through_attempted: ct.attempted,
        click_through_intercepted: ct.intercepted_by_overlay,
        u2_prefs_opened_and_released: u2_ok,
        phys_footprint_mib,
    })
}

/// RFC F5 isolated pure-raster micro-benchmark entry (zero window/OS noise).
#[derive(Debug, Serialize)]
pub struct M5RasterMicroEntry {
    pub label: String,
    pub species_id: String,
    pub logical_px: u32,
    pub scale_factor: f64,
    pub pet_scale: f64,
    pub frames: usize,
    pub raster: crate::LatencyStatsUs,
    pub avg_allocs_per_frame: f64,
    pub avg_kib_per_frame: f64,
    pub max_single_alloc_bytes: usize,
}

/// RFC F5 tiered active chase metrics on the real production runtime (NO preferences window).
/// - `P1-M5-01`: Explicitly distinguishes synthetic injection-to-present latency from genuine OS HID
///   event latency, and separates attempted-frame skips from missed refresh deadlines.
/// - `P1-M5-03`: Separates `pixel_export` and `present_api` from `PresentTimingUs` and excludes
///   non-submitted frames from presentation API distributions.
/// - `P2-M5-06`: Records initial, periodic, peak, and final `phys_footprint_mib` samples.
#[derive(Debug, Serialize, Deserialize)]
pub struct M5ActiveTierMetrics {
    pub attempted_frames: usize,
    pub submitted_frames: u64,
    pub expected_frames_at_refresh: usize,
    pub target_hz: u32,
    pub expected_frames_at_target: usize,
    pub attempted_skip_ratio: f64,
    pub missed_refresh_deadlines: u64,
    pub elapsed_secs: f64,
    pub measured_hz: f64,
    pub cpu_ms_per_sec: f64,
    pub raster: crate::LatencyStatsUs,
    pub pixel_export_submitted: crate::LatencyStatsUs,
    pub present_api_submitted: crate::LatencyStatsUs,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synthetic_inject_to_present_p50_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synthetic_inject_to_present_p95_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synthetic_inject_to_present_p99_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synthetic_inject_to_present_mean_ms: Option<f64>,
    pub initial_phys_footprint_mib: f64,
    pub final_phys_footprint_mib: f64,
    pub peak_phys_footprint_mib: f64,
    pub periodic_phys_footprint_mib: Vec<f64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct M5LowPowerTierMetrics {
    pub submitted_frames: u64,
    pub elapsed_secs: f64,
    pub measured_hz: f64,
    pub cpu_ms_per_sec: f64,
    pub phys_footprint_mib: f64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct M5Giant576PeakMetrics {
    pub logical_px: u32,
    pub physical_px: u32,
    pub scale_factor_used: f64,
    pub submitted_at_576: u64,
    pub pool_rebuilds_at_576: u64,
    pub scale_576_peak_phys_footprint_mib: f64,
    pub pre_pause_phys_footprint_mib: f64,
    pub after_idle_release_phys_footprint_mib: f64,
    pub active_pool_mib_at_576: f64,
    pub simultaneous_peak_pool_mib_at_576: f64,
    pub post_pause_visible: bool,
    pub post_pause_active_pool_mib: f64,
}

/// Pure phase-locked deadline advancer that counts EVERY elapsed refresh deadline including
/// multi-interval stalls (`P1-R2-02`):
/// - Returns `(new_deadline_baseline_ns, sleep_ns, missed_deadlines)`.
/// - On time (`now_ns < prev_baseline_ns + iv`): sleeps `scheduled - now_ns`, returns `new_baseline = scheduled`, `missed = 0`.
/// - Late (`now_ns >= scheduled`): counts `missed = 1 + (now_ns - scheduled) / iv`, sleeps `0`, and
///   advances `new_baseline` to the last missed deadline `scheduled + (missed - 1) * iv` so the
///   subsequent frame targets the next unelapsed grid slot (`scheduled + missed * iv > now_ns`).
fn advance_frame_deadline_ns(
    prev_baseline_ns: u64,
    now_ns: u64,
    interval_ns: u64,
) -> (u64, u64, u64) {
    let iv = interval_ns.max(1);
    let scheduled = prev_baseline_ns.saturating_add(iv);
    if now_ns < scheduled {
        (scheduled, scheduled - now_ns, 0)
    } else {
        let late = now_ns - scheduled;
        let missed = 1 + (late / iv);
        let new_baseline = scheduled.saturating_add((missed - 1).saturating_mul(iv));
        (new_baseline, 0, missed)
    }
}

/// Counts any remaining scheduled refresh deadlines strictly crossed by `end_elapsed_ns` beyond
/// `last_baseline_ns` when the pacing loop terminates (e.g., terminal `thread::sleep` oversleep
/// past the benchmark duration, `P1-R3-03`) without double-counting `last_baseline_ns` itself.
fn count_terminal_missed_deadlines_ns(
    last_baseline_ns: u64,
    end_elapsed_ns: u64,
    interval_ns: u64,
) -> u64 {
    let iv = interval_ns.max(1);
    let next_scheduled = last_baseline_ns.saturating_add(iv);
    if end_elapsed_ns < next_scheduled {
        0
    } else {
        1 + ((end_elapsed_ns - next_scheduled) / iv)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct M5PresenterSuite {
    pub presenter: String,
    pub is_production_default: bool,
    pub species_id: String,
    pub active_chase: M5ActiveTierMetrics,
    pub idle_sit: M5LowPowerTierMetrics,
    pub deep_sleep: M5LowPowerTierMetrics,
    pub stopped_paused: M5LowPowerTierMetrics,
    pub giant_576_peak: M5Giant576PeakMetrics,
}

#[derive(Debug, Serialize)]
pub struct M5PerfReport {
    pub provenance: crate::provenance::ExeProvenance,
    pub platform: String,
    pub display_refresh_hz: u32,
    pub primary_scale_factor: f64,
    pub production_default_presenter: String,
    pub raster_micro: Vec<M5RasterMicroEntry>,
    pub presenter_suites: Vec<M5PresenterSuite>,
}

fn bench_isolated_raster(
    label: &str,
    logical_px: u32,
    scale_factor: f64,
    pet_scale: f64,
    frames: usize,
) -> M5RasterMicroEntry {
    let dyn_default = paw_core::clips::ClipEvalDynamics::default();
    let mut renderer = StickerRenderer::new();
    let mut buf = CpuFrameBuffer::new(logical_px, logical_px, scale_factor);
    renderer.preallocate_masks(buf.physical_width(), buf.physical_height());
    let render_scale = pet_scale * RENDER_SCALE;
    let cx = (logical_px as f64) * 0.5;
    let cy = (logical_px as f64) * 0.62;
    let warm_pose = paw_core::clips::evaluate_clip_pose(
        paw_core::types::ClipId::Run,
        0.25,
        &BLACK_CAT,
        &dyn_default,
    );
    let warm_opts = RenderPetOptions::new(
        &warm_pose,
        paw_core::types::Direction8::DownRight.angle_rad(),
        &BLACK_CAT,
        cx,
        cy,
        render_scale,
    );
    for _ in 0..10 {
        buf.clear_transparent();
        renderer.render(&mut buf, &warm_opts);
    }
    let mut times_us = Vec::with_capacity(frames);
    let mut total_allocs = 0usize;
    let mut total_bytes = 0usize;
    let mut max_single = 0usize;
    for i in 0..frames {
        let phase = (i as f64) / (frames as f64);
        let pose = paw_core::clips::evaluate_clip_pose(
            paw_core::types::ClipId::Run,
            phase,
            &BLACK_CAT,
            &dyn_default,
        );
        let opts = RenderPetOptions::new(
            &pose,
            paw_core::types::Direction8::DownRight.angle_rad(),
            &BLACK_CAT,
            cx,
            cy,
            render_scale,
        );
        let t0 = Instant::now();
        let (_, ac, ab, ms) = crate::measure_allocs_scope(|| {
            buf.clear_transparent();
            renderer.render(&mut buf, &opts);
        });
        times_us.push(t0.elapsed().as_secs_f64() * 1e6);
        total_allocs += ac;
        total_bytes += ab;
        max_single = max_single.max(ms);
    }
    let raster = crate::compute_stats(&mut times_us);
    M5RasterMicroEntry {
        label: label.to_string(),
        species_id: BLACK_CAT_ID.to_owned(),
        logical_px,
        scale_factor,
        pet_scale,
        frames,
        raster,
        avg_allocs_per_frame: (total_allocs as f64) / (frames.max(1) as f64),
        avg_kib_per_frame: ((total_bytes as f64) / (frames.max(1) as f64)) / 1024.0,
        max_single_alloc_bytes: max_single,
    }
}

/// Keep stage timings for slow ticks only. Collection never performs I/O
/// or changes the scheduler, and includes work following the pet submission.
#[derive(Serialize)]
struct FollowDelay {
    frame: usize,
    missed: u64,
    wake_us: f64,
    pump_us: f64,
    input_and_layout_us: f64,
    raster_us: f64,
    export_us: f64,
    present_us: f64,
    geometry_us: f64,
    assignment_us: f64,
    commit_us: f64,
    flush_us: f64,
    tick_us: f64,
}

/// Window submission times, independent of the synthetic sample clock.
/// These do not measure scanout or end-to-end HID latency.
#[derive(Serialize)]
pub struct FollowReport {
    display_phase: Option<DisplayPhase>,
    input_source: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    observations: Vec<Observation>,
    species_id: String,
    provenance: crate::provenance::ExeProvenance,
    start_uptime_ms: f64,
    display_hz: u32,
    run_frames: usize,
    active_chase: M5ActiveTierMetrics,
    submit_intervals: crate::LatencyStatsUs,
    longest_gap_ms: f64,
    submit_times_ms: Vec<f64>,
    slow_frames: Vec<FollowDelay>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_switches: Option<AudioProbe>,
    #[serde(skip_serializing_if = "Option::is_none")]
    live_audio: Option<LiveAudioProbe>,
    session_observer_samples: usize,
    session_observer_peak_mib: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FollowAudio {
    Off,
    Injected,
    Live,
}

pub fn run_follow_bench(
    seconds: u64,
    with_audio: bool,
    live: bool,
    species_id: &str,
    input: FollowInput,
) -> Result<FollowReport, String> {
    if paw_core::species::species_by_id(species_id).is_none() {
        return Err(format!("Unknown follow benchmark species {species_id}"));
    }
    let mode = match (with_audio, live) {
        (false, false) => FollowAudio::Off,
        (true, false) => FollowAudio::Injected,
        (false, true) => FollowAudio::Live,
        (true, true) => return Err("Choose either simulated or live audio changes".into()),
    };
    if !(1..=120).contains(&seconds) {
        return Err("--follow-bench-secs must be 1..=120".into());
    }
    let mtm = MainThreadMarker::new().ok_or("Tracking requires the main thread")?;
    let _app = init_macos_accessory_app(mtm);
    let bounds = primary_display_info(mtm).logical_bounds;
    let center = (bounds.x + bounds.width * 0.5, bounds.y + bounds.height * 0.5);
    let mut settings = PetSettings::default();
    settings.switch_species(species_id);
    if mode != FollowAudio::Off {
        settings.sound_enabled = true;
        settings.volume = 0.02;
    }
    let mut rt = MacProductionRuntime::new(
        mtm,
        settings,
        default_macos_presenter_kind(),
        false,
        false,
        (input != FollowInput::Mouse).then_some(center),
    )?;
    let result = measure_active_chase(&mut rt, center, Duration::from_secs(seconds), true, mode, input);
    if input != FollowInput::Synthetic && result.is_ok() {
        // Keep the last image visible for the independent observer, outside
        // the timed measurement. No extra ticks or submissions are produced.
        autoreleasepool(|_| {
            dispatch_events(mtm, Duration::from_millis(100));
        });
    }
    rt.shutdown();
    result
}

fn measure_active_chase(
    rt: &mut MacProductionRuntime,
    (cx0, cy0): (f64, f64),
    duration: Duration,
    live_session: bool,
    audio_mode: FollowAudio,
    input: FollowInput,
) -> Result<FollowReport, String> {
    let synthetic = input != FollowInput::Mouse;
    let trace = input != FollowInput::Synthetic;
    // Approach the measurement path at the actual refresh rate. An unpaced
    // warmup looks like a violently shaken mouse to the stroke recognizer.
    let mut warmup = FrameClock::new();
    let display_hz = rt.display_hz;
    let hz = tracking_hz(display_hz);
    // Give an optional single-window display observer time to attach.
    // The live path never injects events, including during warm-up.
    let warm_frames = if trace { hz as usize * 2 } else { 12 };
    let mut moving = 0;
    for i in 0..warm_frames + hz as usize * 12 {
        let f0 = Instant::now();
        let ang = (i as f64 - warm_frames as f64) * 5.0 / f64::from(hz);
        let before = rt.last_cursor;
        let events = input.event((cx0, cy0), ang, macos_uptime_ms(), rt.cur_display_key);
        let tier = rt.tick_once(events, live_session)?;
        if trace && i == 0 {
            eprintln!("PET_WINDOW {}", rt.pet_win.window_number());
        }
        if !synthetic {
            moving = if tier == FrameTier::Active && cursor_moved(before, rt.last_cursor) {
                moving + 1
            } else {
                0
            };
        }
        let interval = rt.sched.frame_interval().ok_or("Tracking suspended during warmup")?;
        rt.wait_for_frame(&mut warmup, f0, interval);
        if i + 1 >= warm_frames && (synthetic || moving >= 6) {
            break;
        }
        if warmup.origin().elapsed() > Duration::from_secs(12) {
            return Err("No sustained pointer motion during warmup".into());
        }
    }
    if !synthetic && moving < 6 {
        return Err("No live pointer movement".into());
    }

    // Same scheduler, rendering and window submission as the desktop.
    let reserve = (duration.as_secs_f64() * f64::from(hz)).ceil() as usize + 1;
    let mut submits = Vec::with_capacity(reserve);
    let mut slow_frames = Vec::with_capacity(reserve);
    let mut observations = if trace { Vec::with_capacity(reserve) } else { Vec::new() };
    let mut run_frames = 0;
    let mut raster_us = Vec::with_capacity(reserve);
    let mut pixel_export_us = Vec::with_capacity(reserve);
    let mut present_api_us = Vec::with_capacity(reserve);
    let mut synthetic_inject_to_present_us = Vec::with_capacity(reserve);
    let mut periodic_fp = Vec::with_capacity(reserve / 20 + 2);
    let mut attempted_frames = 0usize;
    let mut missed_refresh_deadlines = 0u64;
    let initial_fp = crate::process_phys_footprint_mib()?;
    let mut peak_fp = initial_fp;
    periodic_fp.push(initial_fp);
    let sub_before_active = rt.pet_win.telemetry().submitted_frames;
    let cpu_before_active = crate::process_cpu_time_sec()?;
    let mut audio_switches = (audio_mode == FollowAudio::Injected)
        .then(|| AudioProbe::sustained(duration.as_secs()));
    let mut live_audio = (audio_mode == FollowAudio::Live).then(LiveAudioProbe::default);
    let mut clock = FrameClock::new();
    let active_t0 = clock.origin();
    let start_ms = macos_uptime_ms();
    // Use the regular sound queue without replacing the running animation
    // with a vocal clip. The default measurement remains silent.
    let sound = paw_core::controller::SoundEvent::Vocal {
        pitch_factor: 1.,
        quiet: true,
    };
    if let Some(probe) = &mut live_audio {
        probe.observe(rt.audio.status(), 0.);
    }
    if audio_mode != FollowAudio::Off {
        rt.audio.trigger(sound);
    }
    while active_t0.elapsed() < duration {
        let f0 = Instant::now();
        let ang = f0.duration_since(active_t0).as_secs_f64() * 5.0;
        let sample_ms = macos_uptime_ms();
        let events = input.event((cx0, cy0), ang, sample_ms, rt.cur_display_key);
        let previous = (rt.ctrl.x, rt.ctrl.y);
        if trace {
            rt.observation = Some(Observation::default());
        }
        let tier = rt.tick_once(events, live_session)?;
        if tier != FrameTier::Active {
            return Err(format!(
                "Tracking left Active tier ({tier:?}, paused={}, locked={}, display asleep={}, system asleep={})",
                rt.settings.paused, rt.screen_locked, rt.screens_asleep, rt.system_asleep
            ));
        }
        attempted_frames += 1;
        raster_us.push(rt.last_raster_us);
        // P1-M5-03: Exclude non-submitted frames from presentation API & export statistics!
        if rt.last_pet_submitted {
            submits.push(rt.last_present_done_ms - start_ms);
            if rt.ctrl.get_active_clip() == paw_core::types::ClipId::Run {
                run_frames += 1;
            }
            pixel_export_us.push(rt.last_pixel_export_us);
            present_api_us.push(rt.last_present_api_us);
            if let Some(mut observation) = rt.observation.take() {
                let moved = cursor_moved(previous, (rt.ctrl.x, rt.ctrl.y));
                observation.finish(
                    &rt.pet_buf,
                    rt.last_present_done_ms,
                    moved,
                    rt.pet_win.content_placement_px(),
                );
                observations.push(observation);
            }
            if synthetic && rt.last_present_done_ms >= sample_ms {
                synthetic_inject_to_present_us.push((rt.last_present_done_ms - sample_ms) * 1000.0);
            }
        }
        if let Some(probe) = &mut audio_switches {
            if probe.observe(rt.audio.status(), macos_uptime_ms() - start_ms) {
                rt.audio.notify_device_change();
                rt.audio.trigger(sound);
            }
        } else if let Some(probe) = &mut live_audio {
            if probe.observe(rt.audio.status(), macos_uptime_ms() - start_ms) {
                rt.audio.trigger(sound);
            }
        }
        if attempted_frames % 20 == 0 {
            if let Ok(fp) = crate::process_phys_footprint_mib() {
                peak_fp = peak_fp.max(fp);
                periodic_fp.push(fp);
            }
        }
        if rt.display_hz != display_hz || tracking_hz(rt.display_hz) != hz {
            return Err("Display refresh rate changed during the tracking measurement".into());
        }
        let iv = rt.sched.frame_interval().ok_or("Tracking suspended")?;
        let wake_us = clock.wake_delay_us(f0, iv);
        let tick_us = f0.elapsed().as_secs_f64() * 1e6;
        let missed = rt.wait_for_frame(&mut clock, f0, iv);
        missed_refresh_deadlines += missed;
        if missed > 0 || wake_us + tick_us >= iv.as_secs_f64() * 500_000. {
            let (geometry_us, assignment_us, commit_us, flush_us) = rt.pet_win.last_commit_times_us();
            slow_frames.push(FollowDelay {
                frame: attempted_frames,
                missed,
                wake_us,
                pump_us: rt.last_pump_us,
                input_and_layout_us: rt.last_before_raster_us - rt.last_pump_us,
                raster_us: rt.last_raster_us,
                export_us: rt.last_pixel_export_us,
                present_us: rt.last_present_api_us,
                geometry_us,
                assignment_us,
                commit_us,
                flush_us,
                tick_us,
            });
        }
    }
    let active_end_dur = active_t0.elapsed();
    missed_refresh_deadlines += clock.terminal_misses(active_end_dur);
    let active_elapsed = active_end_dur.as_secs_f64().max(1e-4);
    let cpu_after_active = crate::process_cpu_time_sec()?;
    let active_submitted = rt
        .pet_win
        .telemetry()
        .submitted_frames
        .saturating_sub(sub_before_active);
    let final_fp = crate::process_phys_footprint_mib()?;
    peak_fp = peak_fp.max(final_fp);
    periodic_fp.push(final_fp);
    let expected_frames_at_refresh = (active_elapsed * (rt.display_hz as f64)).round() as usize;
    let i2p_stats = crate::compute_stats(&mut synthetic_inject_to_present_us);
    let active_chase = M5ActiveTierMetrics {
        attempted_frames,
        submitted_frames: active_submitted,
        expected_frames_at_refresh,
        target_hz: hz,
        expected_frames_at_target: (active_elapsed * f64::from(hz)).round() as usize,
        attempted_skip_ratio: if attempted_frames > 0 {
            1.0 - (active_submitted as f64) / (attempted_frames as f64)
        } else {
            0.0
        },
        missed_refresh_deadlines,
        elapsed_secs: active_elapsed,
        measured_hz: (active_submitted as f64) / active_elapsed,
        cpu_ms_per_sec: ((cpu_after_active - cpu_before_active).max(0.0) * 1000.0) / active_elapsed,
        raster: crate::compute_stats(&mut raster_us),
        pixel_export_submitted: crate::compute_stats(&mut pixel_export_us),
        present_api_submitted: crate::compute_stats(&mut present_api_us),
        synthetic_inject_to_present_p50_ms: synthetic.then_some(i2p_stats.p50_us / 1000.0),
        synthetic_inject_to_present_p95_ms: synthetic.then_some(i2p_stats.p95_us / 1000.0),
        synthetic_inject_to_present_p99_ms: synthetic.then_some(i2p_stats.p99_us / 1000.0),
        synthetic_inject_to_present_mean_ms: synthetic.then_some(i2p_stats.mean_us / 1000.0),
        initial_phys_footprint_mib: initial_fp,
        final_phys_footprint_mib: final_fp,
        peak_phys_footprint_mib: peak_fp,
        periodic_phys_footprint_mib: periodic_fp,
    };

    if submits.len() as u64 != active_submitted || submits.len() < 2 {
        return Err("Incomplete window presentation timestamps".into());
    }
    if let Some(probe) = &audio_switches {
        let stats = rt.audio.status().telemetry;
        if !probe.complete() || stats.open_failures != 0 || stats.dropped_commands != 0 {
            return Err(format!("Audio switch verification failed: {probe:?}, {stats:?}"));
        }
    }
    let mut intervals: Vec<_> = submits.windows(2).map(|p| (p[1] - p[0]) * 1000.0).collect();
    Ok(FollowReport {
        display_phase: rt.display_phase,
        input_source: if synthetic { "synthetic" } else { "system-pointer" },
        observations,
        species_id: rt.settings.species_id.clone(),
        provenance: crate::provenance::current_exe_provenance()?,
        start_uptime_ms: start_ms,
        display_hz,
        run_frames,
        longest_gap_ms: intervals.iter().copied().fold(0.0_f64, f64::max) / 1000.0,
        submit_intervals: crate::compute_stats(&mut intervals),
        submit_times_ms: submits,
        slow_frames,
        audio_switches,
        live_audio,
        session_observer_samples: rt.session_poll.samples,
        session_observer_peak_mib: rt.session_poll.peak_mib,
        active_chase,
    })
}

fn run_m5_presenter_suite(
    mtm: MainThreadMarker,
    presenter_kind: MacPresenterKind,
) -> Result<M5PresenterSuite, String> {
    let presenter = match presenter_kind {
        MacPresenterKind::CgImage => "cgimage",
        MacPresenterKind::IoSurface => "iosurface",
    }
    .to_string();
    let is_production_default = presenter_kind == default_macos_presenter_kind();

    let mut settings = PetSettings::default();
    settings.size = 1.0;
    settings.sound_enabled = false;
    settings.idle_sleep_seconds = 0.5;
    settings.show_pointer_dot = false;

    let primary = primary_display_info(mtm);
    let cx0 = primary.logical_bounds.x + primary.logical_bounds.width * 0.5;
    let cy0 = primary.logical_bounds.y + primary.logical_bounds.height * 0.5;

    let mut rt = MacProductionRuntime::new(
        mtm,
        settings,
        presenter_kind,
        false,
        false,
        Some((cx0, cy0)),
    )?;

    let active_chase =
        measure_active_chase(&mut rt, (cx0, cy0), Duration::from_secs(2), false, FollowAudio::Off, FollowInput::Synthetic)?.active_chase;

    // 2. Idle Sit (1.2s uninterrupted sustain at 20 Hz target — strict tier maintenance per P2-R3-01)
    let mut sit_cfg = rt.settings.clone();
    sit_cfg.idle_sleep_seconds = 60.0;
    rt.apply_settings_update(sit_cfg);
    let (x, y) = benchmark_rest_target(&rt.ctrl);
    let ts_settle = macos_uptime_ms();
    let _ = rt.tick_once(
        Some(vec![TimestampedPointerEvent {
            ts_ms: ts_settle,
            capture_seq: 0,
            display_key: Some(rt.cur_display_key),
            capture_pos: Some((x, y)),
            kind: PointerInputKind::Move { x, y },
        }]),
        false,
    )?;
    let settle_dl = Instant::now() + Duration::from_secs(2);
    let mut reached_idle_sit = false;
    while Instant::now() < settle_dl {
        rt.last_input_at = Instant::now() - Duration::from_millis(600);
        if rt.tick_once(Some(Vec::new()), false)? == FrameTier::IdleSit {
            reached_idle_sit = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    if !reached_idle_sit {
        return Err("P2-R3-01: M5 IdleSit settling failed to reach FrameTier::IdleSit".to_string());
    }
    let sub_before_sit = rt.pet_win.telemetry().submitted_frames;
    let cpu_before_sit = crate::process_cpu_time_sec()?;
    let sit_t0 = Instant::now();
    let mut sit_dl = sit_t0;
    while sit_t0.elapsed() < Duration::from_secs_f64(1.2) {
        rt.last_input_at = Instant::now() - Duration::from_millis(600);
        let tier = rt.tick_once(Some(Vec::new()), false)?;
        if tier != FrameTier::IdleSit {
            return Err(format!("P2-R3-01: M5 IdleSit phase unexpectedly exited to {tier:?}"));
        }
        if let Some(iv) = rt.sched.frame_interval() {
            sit_dl += iv;
            let now = Instant::now();
            if sit_dl > now {
                std::thread::sleep(sit_dl - now);
            }
        }
    }
    let sit_el = sit_t0.elapsed().as_secs_f64().max(1e-4);
    let cpu_after_sit = crate::process_cpu_time_sec()?;
    let sit_sub = rt
        .pet_win
        .telemetry()
        .submitted_frames
        .saturating_sub(sub_before_sit);
    if sit_sub == 0 {
        return Err("P2-R3-01: M5 IdleSit phase recorded 0 submitted frames".to_string());
    }
    let idle_sit = M5LowPowerTierMetrics {
        submitted_frames: sit_sub,
        elapsed_secs: sit_el,
        measured_hz: (sit_sub as f64) / sit_el,
        cpu_ms_per_sec: ((cpu_after_sit - cpu_before_sit).max(0.0) * 1000.0) / sit_el,
        phys_footprint_mib: crate::process_phys_footprint_mib()?,
    };

    // 3. Deep Sleep (1.2s sustain at 12 Hz target — strict tier assertions per P2-R2-08)
    let mut sleep_cfg = rt.settings.clone();
    sleep_cfg.idle_sleep_seconds = 0.5;
    rt.apply_settings_update(sleep_cfg);
    let sleep_wait = Instant::now() + Duration::from_secs(5);
    let mut reached_deep_sleep = false;
    while Instant::now() < sleep_wait {
        rt.last_input_at = Instant::now() - Duration::from_secs(5);
        if rt.tick_once(Some(Vec::new()), false)? == FrameTier::DeepSleep {
            reached_deep_sleep = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if !reached_deep_sleep {
        return Err("P2-R2-08: M5 DeepSleep settling failed to reach FrameTier::DeepSleep".to_string());
    }
    let sub_before_sleep = rt.pet_win.telemetry().submitted_frames;
    let cpu_before_sleep = crate::process_cpu_time_sec()?;
    let sleep_t0 = Instant::now();
    let mut sleep_dl = sleep_t0;
    while sleep_t0.elapsed() < Duration::from_secs_f64(1.2) {
        rt.last_input_at = Instant::now() - Duration::from_secs(5);
        let tier = rt.tick_once(Some(Vec::new()), false)?;
        if tier != FrameTier::DeepSleep {
            return Err(format!("P2-R2-08: M5 DeepSleep phase exited to {tier:?}"));
        }
        if let Some(iv) = rt.sched.frame_interval() {
            sleep_dl += iv;
            let now = Instant::now();
            if sleep_dl > now {
                std::thread::sleep(sleep_dl - now);
            }
        }
    }
    let sleep_el = sleep_t0.elapsed().as_secs_f64().max(1e-4);
    let cpu_after_sleep = crate::process_cpu_time_sec()?;
    let sleep_sub = rt
        .pet_win
        .telemetry()
        .submitted_frames
        .saturating_sub(sub_before_sleep);
    if sleep_sub == 0 {
        return Err("P2-R2-08: M5 DeepSleep phase recorded 0 submitted frames".to_string());
    }
    let deep_sleep = M5LowPowerTierMetrics {
        submitted_frames: sleep_sub,
        elapsed_secs: sleep_el,
        measured_hz: (sleep_sub as f64) / sleep_el,
        cpu_ms_per_sec: ((cpu_after_sleep - cpu_before_sleep).max(0.0) * 1000.0) / sleep_el,
        phys_footprint_mib: crate::process_phys_footprint_mib()?,
    };

    // 4. Stopped / Paused (0.8s sustain at 0 Hz target — strict tier assertions per P2-R2-08)
    let mut paused_st = rt.settings.clone();
    paused_st.paused = true;
    rt.apply_settings_update(paused_st);
    let enter_stop_tier = rt.tick_once(Some(Vec::new()), false)?;
    if enter_stop_tier != FrameTier::Stopped {
        return Err(format!("P2-R2-08: M5 Stopped entry expected Stopped, got {enter_stop_tier:?}"));
    }
    let sub_before_stop = rt.pet_win.telemetry().submitted_frames;
    let cpu_before_stop = crate::process_cpu_time_sec()?;
    let stop_t0 = Instant::now();
    while stop_t0.elapsed() < Duration::from_secs_f64(0.8) {
        let tier = rt.tick_once(Some(Vec::new()), false)?;
        if tier != FrameTier::Stopped {
            return Err(format!("P2-R2-08: M5 Stopped phase exited to {tier:?}"));
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    let stop_el = stop_t0.elapsed().as_secs_f64().max(1e-4);
    let cpu_after_stop = crate::process_cpu_time_sec()?;
    let stop_sub = rt
        .pet_win
        .telemetry()
        .submitted_frames
        .saturating_sub(sub_before_stop);
    if stop_sub != 0 {
        return Err(format!("P2-R2-08: M5 Stopped phase submitted {stop_sub} frames (must be 0)"));
    }
    let stopped_paused = M5LowPowerTierMetrics {
        submitted_frames: stop_sub,
        elapsed_secs: stop_el,
        measured_hz: (stop_sub as f64) / stop_el,
        cpu_ms_per_sec: ((cpu_after_stop - cpu_before_stop).max(0.0) * 1000.0) / stop_el,
        phys_footprint_mib: crate::process_phys_footprint_mib()?,
    };

    // 5. Genuine forced & asserted 576×576 (1152×1152 @ >=2x) max-scale dual-pool rebuild peak &
    // TRUE `Active -> Stopped` Pause reclamation (`P1-R2-01` & RFC F5)!
    let mut giant_st = rt.settings.clone();
    giant_st.paused = false;
    giant_st.size = 2.5;
    rt.apply_settings_update(giant_st);
    // Explicitly enter & assert `FrameTier::Active` BEFORE the forced 576 phase so the subsequent
    // Pause executes a real `Active -> Stopped` (`entered_stopped == true`) hide + active-pool release!
    let ts_wake_576 = macos_uptime_ms();
    let active_tier_576 = rt.tick_once(
        Some(vec![TimestampedPointerEvent {
            ts_ms: ts_wake_576,
            capture_seq: 0,
            display_key: Some(rt.cur_display_key),
            capture_pos: Some((cx0 + 120.0, cy0 + 40.0)),
            kind: PointerInputKind::Move {
                x: cx0 + 120.0,
                y: cy0 + 40.0,
            },
        }]),
        false,
    )?;
    if active_tier_576 != FrameTier::Active {
        return Err(format!(
            "P1-R2-01: Giant 576 phase failed to enter Active before forced presents (got {active_tier_576:?})"
        ));
    }

    let giant_logical = 576u32;
    let giant_scale = rt.scale.max(2.0);
    let giant_rect = LogicalRect::centered(cx0, cy0, giant_logical as f64, giant_logical as f64);
    rt.pet_buf
        .resize_if_needed(giant_logical, giant_logical, giant_scale);
    let giant_phys = rt.pet_buf.physical_width();
    if rt.pet_buf.logical_width() != giant_logical
        || rt.pet_buf.logical_height() != giant_logical
        || rt.pet_buf.physical_width() != giant_phys
        || rt.pet_buf.physical_height() != giant_phys
        || giant_phys < 1152
    {
        return Err(format!(
            "P1-R2-01: Failed to allocate >=1152x1152 backing (got {}x{} logical, {}x{} phys @ scale={giant_scale})",
            rt.pet_buf.logical_width(),
            rt.pet_buf.logical_height(),
            rt.pet_buf.physical_width(),
            rt.pet_buf.physical_height(),
        ));
    }
    rt.renderer.preallocate_masks(giant_phys, giant_phys);
    rt.pet_win.preallocate_backing(giant_phys, giant_phys)?;
    let dyn_default = paw_core::clips::ClipEvalDynamics::default();
    let sub_before_576 = rt.pet_win.telemetry().submitted_frames;
    let rebuilds_before_576 = rt.pet_win.telemetry().pool_rebuilds;
    let mut peak_576 = crate::process_phys_footprint_mib()?;
    for i in 0..8usize {
        autoreleasepool(|_| -> Result<(), String> {
            let phase = (i as f64) / 8.0;
            let pose = paw_core::clips::evaluate_clip_pose(
                paw_core::types::ClipId::Run,
                phase,
                &BLACK_CAT,
                &dyn_default,
            );
            rt.pet_buf.clear_transparent();
            let opts = RenderPetOptions::new(
                &pose,
                paw_core::types::Direction8::DownRight.angle_rad(),
                &BLACK_CAT,
                (giant_logical as f64) * 0.5,
                (giant_logical as f64) * 0.62,
                2.5 * RENDER_SCALE,
            );
            rt.renderer.render(&mut rt.pet_buf, &opts);
            let (oc, _) = rt.pet_win.present(
                rt.epoch,
                giant_rect,
                giant_scale,
                SubmissionPlan::Full,
                Some(&rt.pet_buf),
            )?;
            if oc != PresentOutcome::Submitted {
                return Err(format!(
                    "P1-R2-01: Expected Submitted at 576x576 step {i}, got {oc:?}"
                ));
            }
            pump_macos_events_nonblocking(mtm);
            Ok(())
        })?;
        peak_576 = peak_576.max(crate::process_phys_footprint_mib()?);
        if i == 3 {
            // Genuine simultaneous 576->576 pool rebuild while committed 576x576 slot is live!
            rt.pet_win.force_pool_rebuild(giant_phys, giant_phys)?;
            peak_576 = peak_576.max(crate::process_phys_footprint_mib()?);
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    let tel_576 = rt.pet_win.telemetry();
    let submitted_at_576 = tel_576.submitted_frames.saturating_sub(sub_before_576);
    let pool_rebuilds_at_576 = tel_576.pool_rebuilds.saturating_sub(rebuilds_before_576);
    let min_single_576_bytes = (giant_phys as usize) * (giant_phys as usize) * 4;
    if submitted_at_576 != 8
        || pool_rebuilds_at_576 < 1
        || tel_576.actual_peak_bytes < min_single_576_bytes
        || !rt.pet_win.is_visible()
        || tel_576.active_pool_bytes < min_single_576_bytes
    {
        return Err(format!(
            "P1-R2-01: 576x576 pre-pause assertion failed (submitted={submitted_at_576}, rebuilds={pool_rebuilds_at_576}, visible={}, active={}, peak={}, min_single={min_single_576_bytes})",
            rt.pet_win.is_visible(),
            tel_576.active_pool_bytes,
            tel_576.actual_peak_bytes
        ));
    }
    let pre_pause_phys_footprint_mib = crate::process_phys_footprint_mib()?;
    let active_pool_mib_at_576 = (tel_576.active_pool_bytes as f64) / (1024.0 * 1024.0);
    let simultaneous_peak_pool_mib_at_576 =
        (tel_576.actual_peak_bytes as f64) / (1024.0 * 1024.0);

    // Pause now transitions `Active -> Stopped`, firing `entered_stopped == true` -> `set_visible(false)` + `release_idle_buffers()`!
    let mut pause_after_576 = rt.settings.clone();
    pause_after_576.paused = true;
    rt.apply_settings_update(pause_after_576);
    let post_pause_tier = rt.tick_once(Some(Vec::new()), false)?;
    if post_pause_tier != FrameTier::Stopped {
        return Err(format!(
            "P1-R2-01: Giant 576 pause did not transition to Stopped (got {post_pause_tier:?})"
        ));
    }
    for _ in 0..6 {
        std::thread::sleep(Duration::from_millis(50));
        let t = rt.tick_once(Some(Vec::new()), false)?;
        if t != FrameTier::Stopped {
            return Err(format!("P1-R2-01: Post-pause settle exited Stopped to {t:?}"));
        }
    }
    let post_pause_visible = rt.pet_win.is_visible();
    let post_pause_active_bytes = rt.pet_win.telemetry().active_pool_bytes;
    let post_pause_active_pool_mib = (post_pause_active_bytes as f64) / (1024.0 * 1024.0);
    if post_pause_visible || post_pause_active_bytes != 0 {
        return Err(format!(
            "P1-R2-01: Giant 576 pause failed to hide/release active pool (visible={post_pause_visible}, active_bytes={post_pause_active_bytes})"
        ));
    }
    let after_idle_release_phys_footprint_mib = crate::process_phys_footprint_mib()?;

    rt.shutdown();

    Ok(M5PresenterSuite {
        presenter,
        is_production_default,
        species_id: BLACK_CAT_ID.to_owned(),
        active_chase,
        idle_sit,
        deep_sleep,
        stopped_paused,
        giant_576_peak: M5Giant576PeakMetrics {
            logical_px: giant_logical,
            physical_px: giant_phys,
            scale_factor_used: giant_scale,
            submitted_at_576,
            pool_rebuilds_at_576,
            scale_576_peak_phys_footprint_mib: peak_576,
            pre_pause_phys_footprint_mib,
            after_idle_release_phys_footprint_mib,
            active_pool_mib_at_576,
            simultaneous_peak_pool_mib_at_576,
            post_pause_visible,
            post_pause_active_pool_mib,
        },
    })
}

/// Isolated single-presenter child entry point so `phys_footprint_mib` has zero cross-suite
/// or prior-576×576 VM page contamination.
pub fn run_macos_m5_bench_child(presenter_kind: MacPresenterKind) -> Result<M5PresenterSuite, String> {
    let mtm = MainThreadMarker::new().ok_or_else(|| "Must run on macOS main thread".to_string())?;
    let _app = init_macos_accessory_app(mtm);
    run_m5_presenter_suite(mtm, presenter_kind)
}

/// Milestone M5 comprehensive RFC Clause F5 hardware performance benchmark (`--m5-bench`).
/// Spawns isolated child processes for `cgimage` and `iosurface` so each presenter's no-prefs
/// `phys_footprint_mib` and 576×576 peak are completely uncontaminated by prior benchmark buffers.
pub fn run_macos_m5_bench() -> Result<M5PerfReport, String> {
    let mtm = MainThreadMarker::new().ok_or_else(|| "Must run on macOS main thread".to_string())?;
    let _app = init_macos_accessory_app(mtm);
    let primary = primary_display_info(mtm);
    let scale = primary.key.scale_factor();
    let display_hz = query_macos_display_refresh_hz(mtm, primary.key.monitor_id);

    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let mut presenter_suites = Vec::with_capacity(2);
    for arg in ["cgimage", "iosurface"] {
        let out = std::process::Command::new(&exe)
            .arg(format!("--m5-bench-child={arg}"))
            .output()
            .map_err(|e| format!("spawn --m5-bench-child={arg} failed: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "--m5-bench-child={arg} failed ({}): {}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        let suite: M5PresenterSuite = serde_json::from_slice(&out.stdout)
            .map_err(|e| format!("parse --m5-bench-child={arg} json failed: {e}"))?;
        presenter_suites.push(suite);
    }

    let raster_micro = vec![
        bench_isolated_raster("black_cat_default_192", 192, scale, 1.0, 240),
        bench_isolated_raster("black_cat_giant_576", 576, scale, 2.5, 120),
    ];

    Ok(M5PerfReport {
        provenance: crate::provenance::current_exe_provenance()?,
        platform: "macos".to_string(),
        display_refresh_hz: display_hz,
        primary_scale_factor: scale,
        production_default_presenter: match default_macos_presenter_kind() {
            MacPresenterKind::CgImage => "cgimage".to_string(),
            MacPresenterKind::IoSurface => "iosurface".to_string(),
        },
        raster_micro,
        presenter_suites,
    })
}

/// Production macOS Desktop Runtime Entry Point (`paw-app` / `--open-prefs` / `--presenter=cgimage|iosurface`).
/// Default presenter is `MacPresenterKind::CgImage` per RFC F2 & M1 baseline (P1-06).
pub fn run_macos_desktop_app(
    open_prefs_on_start: bool,
    presenter_kind: MacPresenterKind,
) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or_else(|| "Must run on macOS main thread".to_string())?;
    let _instance_lock = SingleInstanceGuard::acquire_default().map_err(|e| format!("{e}"))?;
    let _app = init_macos_accessory_app(mtm);

    let settings = load_settings();
    let mut rt = MacProductionRuntime::new(
        mtm,
        settings,
        presenter_kind,
        open_prefs_on_start,
        true,
        None,
    )?;

    let mut clock = FrameClock::new();
    while rt.running.load(Ordering::Relaxed) {
        let start = Instant::now();
        rt.tick_once(None, true)?;
        let interval = rt.sched.frame_interval().unwrap_or(Duration::from_millis(80));
        rt.wait_for_frame(&mut clock, start, interval);
    }

    rt.shutdown();
    Ok(())
}

#[cfg(test)]
mod deadline_tests {
    use super::{
        advance_frame_deadline_ns, count_terminal_missed_deadlines_ns, SessionStateTally,
    };
    use paw_platform::OsSessionLockState;

    #[test]
    fn short_frames_still_have_a_final_poll_and_late_drains_remain_valid() {
        use super::*;
        let slack = Duration::from_micros(6220);
        assert!(slack < Duration::from_secs_f64(1. / 120.));
        assert_eq!(final_poll_budget(slack, Duration::ZERO), Duration::from_micros(2220));
        let left = Duration::from_millis(3);
        assert!(final_poll_budget(slack, slack - left).is_zero());
        assert!(!needs_appkit_poll(Some(left), false));
        assert!(needs_appkit_poll(None, false));
    }

    #[test]
    fn only_recent_unpressed_drains_can_replace_a_frame_start_poll() {
        use super::*;
        assert!(needs_appkit_poll(None, false));
        assert!(needs_appkit_poll(Some(Duration::ZERO), true));
        assert!(needs_appkit_poll(Some(Duration::from_millis(8)), false));
        assert!(!needs_appkit_poll(Some(EVENT_HEADROOM), false));
    }

    #[test]
    fn sampled_turn_keeps_the_return_leg_and_rejects_stale_midpoints() {
        use super::*;
        let local = DisplayKey {
            monitor_id: 1, physical_x: 0, physical_y: 0,
            physical_w: 2400, physical_h: 1400, scale_milli: 2000, color_space_id: 1,
        };
        let mid = TimestampedPointerEvent {
            ts_ms: 1008., capture_seq: 20, display_key: Some(local),
            capture_pos: Some((240., 80.)),
            kind: PointerInputKind::MoveReleased { x: 240., y: 80. },
        };
        let end = (180., 80.);
        let batch = |sample, end| {
            let mut events = Vec::new();
            append_hover_samples(&mut events, sample, end, 1016., 22, local);
            events
        };
        let turn = batch(mid, end);
        assert_eq!(turn.len(), 2);
        assert_eq!(turn[0], mid);
        assert_eq!(turn[1].event_pos(), Some(end));
        assert_eq!(turn[1].ts_ms, 1016.);
        assert_eq!(turn[1].capture_seq, 22);
        assert_eq!(batch(mid, (240., 80.)).len(), 1);
        let other = DisplayKey { monitor_id: 2, ..local };
        let foreign = TimestampedPointerEvent { display_key: Some(other), ..mid };
        let mut timeline = TimelineStepper::new(1000.);
        let (kept, crossed) = timeline.filter_and_advance_epoch(
            batch(foreign, end), local, Some((1016., 22)),
        );
        assert!(crossed);
        assert_eq!(kept, turn[1..]);
        let mut timeline = TimelineStepper::new(1000.);
        timeline.record_lifecycle_epoch_boundary(1012., Some(21));
        let (kept, crossed) = timeline.filter_and_advance_epoch(
            turn.clone(), local, Some((1016., 22)),
        );
        assert!(!crossed);
        assert_eq!(kept, turn[1..]);
    }

    #[test]
    fn cat_tracks_at_sixty_without_exceeding_display_rate() {
        use super::tracking_hz;
        for (display, target) in [(30, 30), (60, 60), (120, 60), (240, 60)] {
            assert_eq!(tracking_hz(display), target);
        }
    }

    #[test]
    fn multi_interval_overrun_counts_every_missed_refresh_deadline_and_recovers_phase() {
        // 120 Hz interval ≈ 8_333_333 ns
        let iv = 8_333_333u64;

        // 1. On-time frame finishing at 1 ms -> 0 missed, sleeps 7.333_333 ms to grid slot 8.333_333 ms
        let (base1, sleep1, missed1) = advance_frame_deadline_ns(0, 1_000_000, iv);
        assert_eq!(missed1, 0);
        assert_eq!(base1, iv);
        assert_eq!(sleep1, iv - 1_000_000);

        // 2. 40 ms stall starting from baseline 0 crosses 4 deadlines (8.33, 16.67, 25.00, 33.33 ms)!
        let (base2, sleep2, missed2) = advance_frame_deadline_ns(0, 40_000_000, iv);
        assert_eq!(missed2, 4, "40 ms stall at 120 Hz must count all 4 crossed deadlines");
        assert_eq!(sleep2, 0);
        assert_eq!(base2, 4 * iv);

        // 3. Catch-up frame finishing at 40.8 ms targets 5 * iv (41.67 ms) -> 0 missed!
        let (base3, sleep3, missed3) = advance_frame_deadline_ns(base2, 40_800_000, iv);
        assert_eq!(missed3, 0);
        assert_eq!(base3, 5 * iv);
        assert_eq!(sleep3, 5 * iv - 40_800_000);

        // 4. Exact boundary `now == scheduled` counts 1 missed deadline with 0 sleep
        let (base4, sleep4, missed4) = advance_frame_deadline_ns(base3, 6 * iv, iv);
        assert_eq!(missed4, 1);
        assert_eq!(sleep4, 0);
        assert_eq!(base4, 6 * iv);

        // 5. P1-R3-03 exact terminal oversleep reproduction:
        // Last completed frame 236 scheduled wake at 236 * iv = 1_966_666_588 ns;
        // 40 ms wake delay lands at 2_006_666_588 ns -> crosses 4 remaining deadlines (237..=240)!
        let wake_236 = 236 * iv;
        assert_eq!(wake_236, 1_966_666_588);
        assert_eq!(
            count_terminal_missed_deadlines_ns(wake_236, wake_236 + 40_000_000, iv),
            4,
            "Terminal 40 ms oversleep after frame 236 must count all 4 crossed deadlines"
        );
        // Normal on-time exit right after frame 240 (1_999_999_920 ns, woke at 2_001_500_000 ns) -> 0 missed!
        assert_eq!(
            count_terminal_missed_deadlines_ns(240 * iv, 2_001_500_000, iv),
            0,
            "Normal exit before next scheduled slot 241 * iv must not double-count baseline"
        );
    }

    #[test]
    fn tri_state_session_tally_rejects_unavailable_as_unlocked() {
        // P1-R3-02: 32 Unavailable samples MUST NOT falsely certify an unlocked run!
        let mut unavail = SessionStateTally::default();
        for _ in 0..32 {
            unavail.record(OsSessionLockState::Unavailable);
        }
        assert_eq!(unavail.locked_samples, 0);
        assert_eq!(unavail.unlocked_samples, 0);
        assert_eq!(unavail.unavailable_samples, 32);
        assert!(!unavail.all_confirmed_unlocked());

        let mut mixed = SessionStateTally::default();
        mixed.record(OsSessionLockState::Unlocked);
        mixed.record(OsSessionLockState::Unavailable);
        assert!(!mixed.all_confirmed_unlocked());

        let mut unlocked = SessionStateTally::default();
        for _ in 0..32 {
            unlocked.record(OsSessionLockState::Unlocked);
        }
        assert!(unlocked.all_confirmed_unlocked());
    }
}
