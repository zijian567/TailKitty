//! macOS native transparent click-through overlay panels (`NSPanel` + layer-hosting `NSView` + `CALayer`),
//! real `NSScreen` metadata extraction, live WindowServer click-through receiver verification,
//! and input capability probing (RFC v2.1 Clauses F2, F3, F4, P0-01/P0-02/P1-05/P1-07/P2-02/P2-03).

pub mod cgimage;
pub mod iosurface;
mod visible_pixels;

use crate::macos::cgimage::{CgImagePresenter, PreparedCgImage};
use crate::macos::iosurface::{IoSurfacePresenter, PreparedIoSurface};
use crate::{
    classify_macos_session_and_windows, DesktopDisplayInfo, MacPresenterKind, NativeOverlayWindow,
    OsSessionLockState, PresentOutcome, PresentTimingUs, PresenterTelemetry,
};
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSColor, NSPanel, NSScreen,
    NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSNumber, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::{CALayer, CATransaction};
use paw_core::{DisplayEpoch, DisplayKey, LogicalRect, SubmissionPlan, SurfaceLayerRole};
use paw_render::CpuFrameBuffer;
use std::cell::Cell;
use std::collections::hash_map::DefaultHasher;
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::time::Instant;

// NSStatusWindowLevel = 25 (floats above standard windows without abusing NSScreenSaverWindowLevel=1000)
const BASE_OVERLAY_LEVEL: isize = 25;

// kCGScreenSaverWindowLevelKey = 13 (CoreGraphics/CGWindowLevel.h)
const K_CG_SCREEN_SAVER_WINDOW_LEVEL_KEY: i32 = 13;
// kCGWindowListOptionOnScreenOnly = 1 << 0 (CoreGraphics/CGWindow.h)
const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1;
// kCFStringEncodingUTF8 = 0x0800_0100, kCFNumberSInt32Type = 3 (CoreFoundation)
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT32_TYPE: isize = 3;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    static kCGWindowLayer: *const c_void;
    static kCGWindowOwnerName: *const c_void;
    fn CGEventSourceButtonState(state_id: u32, button: u32) -> bool;
    fn CGPreflightListenEventAccess() -> bool;
    fn CGEventSourceSecondsSinceLastEventType(state_id: u32, event_type: u32) -> f64;
    fn CGSessionCopyCurrentDictionary() -> *const c_void;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> *const c_void;
    fn CGWindowLevelForKey(key: i32) -> i32;
    fn CGGetOnlineDisplayList(
        max_displays: u32,
        online_displays: *mut u32,
        display_count: *mut u32,
    ) -> i32;
    fn CGDisplayIsAsleep(display: u32) -> u32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, idx: isize) -> *const c_void;
    fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
    fn CFBooleanGetValue(boolean: *const c_void) -> bool;
    fn CFNumberGetValue(number: *const c_void, the_type: isize, value_ptr: *mut c_void) -> bool;
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut std::ffi::c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFRelease(cf: *const c_void);
}

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn GetCurrentEvent() -> *const c_void;
    fn GetEventTime(in_event: *const c_void) -> f64;
}

thread_local! {
    /// Active AppKit `sendEvent:` dispatch occurrence timestamp in ms (`P1-R9-02`), saved/restored
    /// via `MacosDispatchScope` so nested modal loops never leak stale timestamps outside dispatch.
    static CURRENT_MACOS_DISPATCH_TS_MS: Cell<Option<f64>> = const { Cell::new(None) };
}

/// RAII scope active strictly during `NSApplication::sendEvent` so hotkey, menu, and U2 control
/// callbacks inside event dispatch receive the exact event occurrence timestamp (`P1-R9-02`).
pub struct MacosDispatchScope {
    prev: Option<f64>,
}

impl MacosDispatchScope {
    pub fn enter(event_ts_ms: f64) -> Self {
        let val = if event_ts_ms.is_finite() && event_ts_ms > 0.0 {
            Some(event_ts_ms)
        } else {
            Some(0.0)
        };
        let prev = CURRENT_MACOS_DISPATCH_TS_MS.with(|c| c.replace(val));
        Self { prev }
    }
}

impl Drop for MacosDispatchScope {
    fn drop(&mut self) {
        CURRENT_MACOS_DISPATCH_TS_MS.with(|c| c.set(self.prev));
    }
}

/// Live monotonic macOS system uptime in milliseconds (`NSProcessInfo.systemUptime * 1000.0`).
pub fn macos_uptime_ms() -> f64 {
    objc2_foundation::NSProcessInfo::processInfo().systemUptime() * 1000.0
}

/// Occurrence-time macOS event clock in milliseconds (`P1-R9-02`, `P2-R10-04`):
/// 1. Inside an active `MacosDispatchScope` (`NSApplication::sendEvent`), prefers `NSApp.currentEvent()`
///    occurrence timestamp clamped `>= scope_ts_ms` (advancing cleanly for inner modal `NSMenu`
///    selection clicks without ever regressing to a stale pre-scope event), falling back to `scope_ts_ms`.
/// 2. Outside `MacosDispatchScope` on the main thread (e.g. Carbon `kEventHotKeyPressed` dispatched
///    directly via `CFRunLoop`), reads Carbon `GetCurrentEvent()` + `GetEventTime()` (`EventTime`,
///    seconds since boot — the exact same clock as `NSEvent.timestamp`).
/// 3. Outside event dispatch (e.g. `cursor_obs_ms` or `NSWorkspace` notifications), falls back to
///    live `macos_uptime_ms()`.
pub fn macos_event_clock_ms() -> f64 {
    if let Some(scope_ts_ms) = CURRENT_MACOS_DISPATCH_TS_MS.with(|c| c.get()) {
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            if let Some(cur_ev) = app.currentEvent() {
                let ts_sec = cur_ev.timestamp();
                if ts_sec.is_finite() && ts_sec > 0.0 {
                    let cur_ms = ts_sec * 1000.0;
                    return if scope_ts_ms.is_finite() && scope_ts_ms > 0.0 {
                        cur_ms.max(scope_ts_ms)
                    } else {
                        cur_ms
                    };
                }
            }
        }
        if scope_ts_ms.is_finite() && scope_ts_ms > 0.0 {
            return scope_ts_ms;
        }
    }
    if MainThreadMarker::new().is_some() {
        let carbon_ev = unsafe { GetCurrentEvent() };
        if !carbon_ev.is_null() {
            let t_sec = unsafe { GetEventTime(carbon_ev) };
            if t_sec.is_finite() && t_sec > 0.0 {
                return t_sec * 1000.0;
            }
        }
    }
    macos_uptime_ms()
}

/// Reads a strictly typed `CFBoolean` from a `CFDictionary` by public key name; returns `None`
/// if the key is absent or malformed (NEVER conflating absent with `false`, `P1-R12-02`).
unsafe fn cf_dict_get_bool(dict: *const c_void, key_name: &str) -> Option<bool> {
    let key = NSString::from_str(key_name);
    let val = CFDictionaryGetValue(dict, (&*key as *const NSString).cast::<c_void>());
    if val.is_null() || CFGetTypeID(val) != CFBooleanGetTypeID() {
        return None;
    }
    Some(CFBooleanGetValue(val))
}

/// 100% public-API macOS session lock query (`P1-R12-02`, `P1-R13-02`, `P1-R14-02`, zero undocumented keys!):
/// 1. Reads ONLY Apple-SDK-documented `CGSession.h` keys (`kCGSessionOnConsoleKey` =
///    `"kCGSSessionOnConsoleKey"` and `kCGSessionLoginDoneKey` = `"kCGSessionLoginDoneKey"`) from
///    `CGSessionCopyCurrentDictionary()`. Known negative flags (`Some(false)`) immediately return
///    `Locked` BEFORE missing-key fallback (`P1-R14-02`).
/// 2. Queries public `CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly, 0)` using ONLY
///    Apple-SDK-documented `kCGWindowOwnerName`, `kCGWindowLayer`, and `CGWindowLevelForKey(kCGScreenSaverWindowLevelKey)`,
///    and delegates full classification to `classify_macos_session_and_windows` so any confirmed
///    `loginwindow`/`ScreenSaverEngine` at `>= kCGScreenSaverWindowLevelKey` returns `Locked` even
///    when session keys are incomplete, while incomplete/malformed metadata never returns `Unlocked`.
pub fn query_macos_session_lock_state() -> OsSessionLockState {
    let dict = unsafe { CGSessionCopyCurrentDictionary() };
    let (on_console, login_done) = if dict.is_null() {
        (None, None)
    } else {
        // Public constants from CoreGraphics/CGSession.h:
        //   #define kCGSessionOnConsoleKey CFSTR("kCGSSessionOnConsoleKey")
        //   #define kCGSessionLoginDoneKey CFSTR("kCGSessionLoginDoneKey")
        let oc = unsafe { cf_dict_get_bool(dict, "kCGSSessionOnConsoleKey") };
        let ld = unsafe { cf_dict_get_bool(dict, "kCGSessionLoginDoneKey") };
        unsafe { CFRelease(dict) };
        (oc, ld)
    };

    // P1-R14-02: Known negative session flags return Locked immediately, even if the sibling key is missing!
    if on_console == Some(false) || login_done == Some(false) {
        return OsSessionLockState::Locked;
    }

    let win_list = unsafe { CGWindowListCopyWindowInfo(K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY, 0) };
    if win_list.is_null() {
        return classify_macos_session_and_windows(on_console, login_done, None, 0, false);
    }
    let lock_layer_floor = unsafe { CGWindowLevelForKey(K_CG_SCREEN_SAVER_WINDOW_LEVEL_KEY) };
    let count = unsafe { CFArrayGetCount(win_list) };
    let mut parsed: Vec<(Option<String>, Option<i32>)> =
        Vec::with_capacity(count.clamp(0, 256) as usize);
    let mut had_malformed_entry = false;
    let dict_tid = unsafe { CFDictionaryGetTypeID() };
    let num_tid = unsafe { CFNumberGetTypeID() };
    let str_tid = unsafe { CFStringGetTypeID() };
    let key_layer = unsafe { kCGWindowLayer };
    let key_owner = unsafe { kCGWindowOwnerName };

    for i in 0..count {
        let entry = unsafe { CFArrayGetValueAtIndex(win_list, i) };
        if entry.is_null() || unsafe { CFGetTypeID(entry) != dict_tid } {
            // P1-R13-02: Preserve uncertainty instead of silently dropping malformed entries!
            had_malformed_entry = true;
            continue;
        }
        let layer_val = unsafe { CFDictionaryGetValue(entry, key_layer) };
        let owner_val = unsafe { CFDictionaryGetValue(entry, key_owner) };
        let mut layer_raw: i32 = 0;
        let layer = if !layer_val.is_null()
            && unsafe { CFGetTypeID(layer_val) == num_tid }
            && unsafe {
                CFNumberGetValue(
                    layer_val,
                    K_CF_NUMBER_SINT32_TYPE,
                    (&mut layer_raw as *mut i32).cast::<c_void>(),
                )
            } {
            Some(layer_raw)
        } else {
            None
        };
        let mut owner_buf = [0 as std::ffi::c_char; 128];
        let owner = if !owner_val.is_null()
            && unsafe { CFGetTypeID(owner_val) == str_tid }
            && unsafe {
                CFStringGetCString(
                    owner_val,
                    owner_buf.as_mut_ptr(),
                    owner_buf.len() as isize,
                    K_CF_STRING_ENCODING_UTF8,
                )
            } {
            let s = unsafe { std::ffi::CStr::from_ptr(owner_buf.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        } else {
            None
        };
        parsed.push((owner, layer));
    }
    unsafe { CFRelease(win_list) };

    let refs: Vec<(Option<&str>, Option<i32>)> = parsed
        .iter()
        .map(|(s, l)| (s.as_deref(), *l))
        .collect();
    classify_macos_session_and_windows(
        on_console,
        login_done,
        Some(&refs),
        lock_layer_floor,
        had_malformed_entry,
    )
}

/// Public CoreGraphics display-power query (`CGGetOnlineDisplayList` + `CGDisplayIsAsleep`,
/// CoreGraphics/CGDirectDisplay.h & CGDisplayConfiguration.h): returns `Some(true)` iff ALL online
/// displays are currently asleep, `Some(false)` if at least one display is awake, or `None` if the
/// display list could not be queried (`P1-R12-01` Counterexample A).
pub fn query_macos_displays_asleep() -> Option<bool> {
    let mut ids = [0u32; 16];
    let mut count: u32 = 0;
    let err = unsafe { CGGetOnlineDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if err != 0 || count == 0 {
        return None;
    }
    let n = (count as usize).min(ids.len());
    let all_asleep = ids[..n]
        .iter()
        .all(|&id| unsafe { CGDisplayIsAsleep(id) != 0 });
    Some(all_asleep)
}

/// Live physical primary (left) mouse button state across the login session (`P1-R9-03` nested
/// AppKit tracking loop release reconciliation).
pub fn is_primary_mouse_button_down() -> bool {
    // kCGEventSourceStateCombinedSessionState = 0, kCGMouseButtonLeft = 0
    unsafe { CGEventSourceButtonState(0, 0) }
}

#[cfg(test)]
mod macos_clock_tests {
    use super::*;

    #[test]
    fn macos_dispatch_scope_reports_occurrence_time_and_restores_nested_and_live_clock() {
        let live_before = crate::monotonic_clock_ms();
        assert!(live_before > 1000.0);
        {
            let _outer = MacosDispatchScope::enter(1010.0);
            assert_eq!(crate::monotonic_clock_ms(), 1010.0);
            {
                let _inner = MacosDispatchScope::enter(1055.0);
                assert_eq!(crate::monotonic_clock_ms(), 1055.0);
            }
            assert_eq!(
                crate::monotonic_clock_ms(),
                1010.0,
                "Inner MacosDispatchScope drop must restore outer occurrence timestamp"
            );
        }
        let live_after = crate::monotonic_clock_ms();
        assert!(
            live_after >= live_before,
            "Outer MacosDispatchScope drop must restore live systemUptime clock"
        );
        // Verify strictly public CoreGraphics session & display-sleep queries execute safely
        let _ = query_macos_session_lock_state();
        let _ = query_macos_displays_asleep();
    }
}

/// Ensures the macOS NSApplication singleton is initialized in Accessory policy (zero dock bounce / no focus steal).
pub fn init_macos_accessory_app(mtm: MainThreadMarker) -> Retained<NSApplication> {
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();
    app
}

fn extract_screen_info(screen: &NSScreen, primary_logical_height: f64, fallback_idx: u32) -> DesktopDisplayInfo {
    let frame = screen.frame();
    let scale = screen.backingScaleFactor().max(1.0);

    // Real CGDirectDisplayID from NSScreen.deviceDescription["NSScreenNumber"] (fixes P0-02 hardcoded 0!)
    let desc = screen.deviceDescription();
    let key_str = NSString::from_str("NSScreenNumber");
    let monitor_id: u32 = desc
        .objectForKey(&key_str)
        .and_then(|obj| obj.downcast::<NSNumber>().ok())
        .map(|num| num.unsignedIntValue())
        .unwrap_or(fallback_idx);

    // Full ICC profile + color model + component count + localizedName hash (fixes P2-11 aliasing!)
    let mut hasher = DefaultHasher::new();
    if let Some(cs) = screen.colorSpace() {
        cs.colorSpaceModel().0.hash(&mut hasher);
        cs.numberOfColorComponents().hash(&mut hasher);
        if let Some(icc) = cs.ICCProfileData() {
            icc.to_vec().hash(&mut hasher);
        }
        if let Some(name) = cs.localizedName() {
            name.to_string().hash(&mut hasher);
        }
    }
    let color_space_id = (hasher.finish() & 0xFFFF_FFFF) as u32;

    // Convert AppKit bottom-left origin to unified top-left Quartz logical bounds
    let quartz_y = primary_logical_height - frame.origin.y - frame.size.height;

    DesktopDisplayInfo {
        key: DisplayKey {
            monitor_id,
            physical_x: (frame.origin.x * scale).round() as i32,
            physical_y: (quartz_y * scale).round() as i32,
            physical_w: (frame.size.width * scale).round() as u32,
            physical_h: (frame.size.height * scale).round() as u32,
            scale_milli: (scale * 1000.0).round() as u32,
            color_space_id,
        },
        logical_bounds: LogicalRect {
            x: frame.origin.x,
            y: quartz_y,
            width: frame.size.width,
            height: frame.size.height,
        },
        primary_logical_height,
    }
}

/// Enumerates ALL attached macOS screens using `NSScreen.screens[0]` as primary Y-flip anchor.
pub fn all_displays_info(mtm: MainThreadMarker) -> Vec<DesktopDisplayInfo> {
    let screens = NSScreen::screens(mtm);
    let count = screens.count();
    if count == 0 {
        return vec![DesktopDisplayInfo {
            key: DisplayKey {
                monitor_id: 0,
                physical_x: 0,
                physical_y: 0,
                physical_w: 1440,
                physical_h: 900,
                scale_milli: 1000,
                color_space_id: 0,
            },
            logical_bounds: LogicalRect { x: 0.0, y: 0.0, width: 1440.0, height: 900.0 },
            primary_logical_height: 900.0,
        }];
    }
    let primary_h = screens.objectAtIndex(0).frame().size.height;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let sc = screens.objectAtIndex(i);
        out.push(extract_screen_info(&sc, primary_h, i as u32));
    }
    out
}

pub fn primary_display_info(mtm: MainThreadMarker) -> DesktopDisplayInfo {
    all_displays_info(mtm).into_iter().next().unwrap()
}

/// Converts top-left Quartz logical coordinates into bottom-left AppKit screen coordinates using
/// `NSScreen.screens[0]` primary height (RFC F4).
#[inline]
pub fn quartz_rect_to_appkit(rect: LogicalRect, primary_logical_height: f64) -> NSRect {
    let appkit_y = primary_logical_height - rect.y - rect.height;
    NSRect::new(
        NSPoint::new(rect.x, appkit_y),
        NSSize::new(rect.width, rect.height),
    )
}

#[inline]
pub fn quartz_point_to_appkit(x: f64, y: f64, primary_logical_height: f64) -> NSPoint {
    NSPoint::new(x, primary_logical_height - y)
}

/// Non-blocking capability report for macOS global input (verifies finite non-negative event age!).
pub fn probe_macos_input_capabilities() -> (bool, bool) {
    unsafe {
        let listen_access = CGPreflightListenEventAccess();
        let _btn = CGEventSourceButtonState(1, 0);
        let since_move = CGEventSourceSecondsSinceLastEventType(1, 5); // kCGEventMouseMoved = 5
        let fallback_ok = since_move.is_finite() && since_move >= 0.0;
        (listen_access, fallback_ok)
    }
}

/// Result of live WindowServer hit-test verification with a real underneath receiver `NSWindow` (P0-01!).
#[derive(Debug, Clone, Copy)]
pub struct ClickThroughVerification {
    pub attempted: u64,
    pub hit_underneath_receiver: u64,
    pub intercepted_by_overlay: u64,
    pub other_window_above: u64,
    pub focus_stolen: u64,
    pub overlay_property_failures: u64,
    /// Full tri-state CoreGraphics session observation (`Locked | Unlocked | Unavailable`, `P1-R3-02`)
    /// so unavailable queries never masquerade as affirmative unlocked verification.
    pub session_lock_state: OsSessionLockState,
    /// `true` when public CoreGraphics `query_macos_session_lock_state()` returned `Locked`
    /// during the live probe.
    pub session_screen_locked: bool,
    /// Only populated when `session_screen_locked == true`: hits reaching `receiver` strictly below
    /// a sentinel ceiling `NSWindow` at `BASE_OVERLAY_LEVEL + 10` (above all 4 live overlays).
    pub below_lock_ceiling_hit_underneath: u64,
    /// Only populated when `session_screen_locked == true`: clicks intercepted by any of our 4 live
    /// overlays below the sentinel ceiling window (must be 0).
    pub below_lock_ceiling_intercepted: u64,
}

impl Default for ClickThroughVerification {
    fn default() -> Self {
        Self {
            attempted: 0,
            hit_underneath_receiver: 0,
            intercepted_by_overlay: 0,
            other_window_above: 0,
            focus_stolen: 0,
            overlay_property_failures: 0,
            session_lock_state: OsSessionLockState::Unavailable,
            session_screen_locked: false,
            below_lock_ceiling_hit_underneath: 0,
            below_lock_ceiling_intercepted: 0,
        }
    }
}

/// Verifies real WindowServer hit-testing across all 3 overlay layers (WorldFxBackground, PetBody,
/// WorldHitForeground) placed directly on top of a real opaque receiver `NSWindow` at `NSNormalWindowLevel`.
pub fn verify_live_windowserver_click_through(
    mtm: MainThreadMarker,
    overlays: &[&MacOverlayWindow],
    test_center_x: f64,
    test_center_y: f64,
    primary_logical_height: f64,
) -> ClickThroughVerification {
    let recv_rect = LogicalRect::centered(test_center_x, test_center_y, 260.0, 260.0);
    let frame = quartz_rect_to_appkit(recv_rect, primary_logical_height);
    let alloc = mtm.alloc::<NSWindow>();
    let receiver: Retained<NSWindow> = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            alloc,
            frame,
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe {
        receiver.setReleasedWhenClosed(false);
    }
    receiver.setOpaque(true);
    receiver.setBackgroundColor(Some(&NSColor::grayColor()));
    receiver.setIgnoresMouseEvents(false);
    // Position just below our overlay panels (`BASE_OVERLAY_LEVEL - 1`) so no unrelated desktop window
    // sits between receiver and overlays while remaining strictly underneath ALL 3 overlay layers!
    receiver.setLevel(BASE_OVERLAY_LEVEL - 1);
    receiver.orderFrontRegardless();

    let recv_num = receiver.windowNumber();
    let overlay_nums: Vec<isize> = overlays.iter().map(|o| o.panel.windowNumber()).collect();

    // Flush CoreAnimation & runloop so WindowServer updates its live hit-test tree
    use objc2_foundation::{NSDate, NSRunLoop};
    NSRunLoop::mainRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.05));

    let mut report = ClickThroughVerification::default();

    for o in overlays {
        if !o.verify_click_through_properties() {
            report.overlay_property_failures += 1;
        }
        if o.panel.isKeyWindow() {
            report.focus_stolen += 1;
        }
    }

    // Probe a 5x5 grid (25 points) across the overlapping area of all 3 overlay layers
    for gx in -2..=2 {
        for gy in -2..=2 {
            let px = test_center_x + (gx as f64) * 32.0;
            let py = test_center_y + (gy as f64) * 32.0;
            let appkit_pt = quartz_point_to_appkit(px, py, primary_logical_height);
            let hit_num = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(appkit_pt, 0, mtm);
            report.attempted += 1;
            if overlay_nums.contains(&hit_num) {
                report.intercepted_by_overlay += 1;
            } else if hit_num == recv_num {
                report.hit_underneath_receiver += 1;
            } else {
                report.other_window_above += 1;
            }
        }
    }

    receiver.orderOut(None);
    receiver.close();
    report
}

/// Strict 4-window overlap WindowServer click-through verification (`P1-R2-09`):
/// Computes the exact common geometric intersection of ALL supplied visible overlay windows and
/// probes a 5×5 grid (25 points) strictly INSIDE that common intersection — proving every single
/// point passes simultaneously through all 4 visible overlays and hits the underneath receiver!
pub fn verify_live_windowserver_click_through_in_overlap(
    mtm: MainThreadMarker,
    overlays: &[&MacOverlayWindow],
    primary_logical_height: f64,
) -> ClickThroughVerification {
    let mut inter: Option<(f64, f64, f64, f64)> = None;
    for o in overlays {
        if !o.visible {
            return ClickThroughVerification {
                overlay_property_failures: 1,
                ..Default::default()
            };
        }
        let Some(r) = o.applied_rect else {
            return ClickThroughVerification {
                overlay_property_failures: 1,
                ..Default::default()
            };
        };
        let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.width, r.y + r.height);
        inter = Some(match inter {
            None => (x0, y0, x1, y1),
            Some((ax0, ay0, ax1, ay1)) => (ax0.max(x0), ay0.max(y0), ax1.min(x1), ay1.min(y1)),
        });
    }
    let Some((ix0, iy0, ix1, iy1)) = inter else {
        return ClickThroughVerification {
            overlay_property_failures: 1,
            ..Default::default()
        };
    };
    let iw = ix1 - ix0;
    let ih = iy1 - iy0;
    if iw < 6.0 || ih < 6.0 {
        return ClickThroughVerification {
            overlay_property_failures: 1,
            ..Default::default()
        };
    }

    let cx = (ix0 + ix1) * 0.5;
    let cy = (iy0 + iy1) * 0.5;
    let recv_rect = LogicalRect::centered(cx, cy, iw.max(120.0), ih.max(120.0));
    let frame = quartz_rect_to_appkit(recv_rect, primary_logical_height);
    let alloc = mtm.alloc::<NSWindow>();
    let receiver: Retained<NSWindow> = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            alloc,
            frame,
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe {
        receiver.setReleasedWhenClosed(false);
    }
    receiver.setOpaque(true);
    receiver.setBackgroundColor(Some(&NSColor::grayColor()));
    receiver.setIgnoresMouseEvents(false);
    receiver.setLevel(BASE_OVERLAY_LEVEL - 1);
    receiver.orderFrontRegardless();

    let recv_num = receiver.windowNumber();
    let overlay_nums: Vec<isize> = overlays.iter().map(|o| o.panel.windowNumber()).collect();
    let session_lock_state = query_macos_session_lock_state();
    let session_screen_locked = session_lock_state == OsSessionLockState::Locked;

    // When public CoreGraphics APIs confirm the host macOS session is locked (on-screen
    // `loginwindow` / `ScreenSaverEngine` at >= `kCGScreenSaverWindowLevelKey`), place a sentinel
    // ceiling window strictly ABOVE our 4 live overlays (`BASE_OVERLAY_LEVEL + 10 = 35`) so we ALSO
    // verify live WindowServer click-through across all 4 live overlays (`25, 25, 26, 27`) -> `receiver` (`24`),
    // while transparently reporting BOTH raw `belowWindow = 0` and below-ceiling counts!
    let ceiling_win: Option<Retained<NSWindow>> = if session_screen_locked {
        let c_alloc = mtm.alloc::<NSWindow>();
        let cw: Retained<NSWindow> = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                c_alloc,
                frame,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe {
            cw.setReleasedWhenClosed(false);
        }
        cw.setOpaque(false);
        cw.setBackgroundColor(Some(&NSColor::clearColor()));
        cw.setIgnoresMouseEvents(true);
        cw.setLevel(BASE_OVERLAY_LEVEL + 10);
        cw.orderFrontRegardless();
        Some(cw)
    } else {
        None
    };

    use objc2_foundation::{NSDate, NSRunLoop};
    NSRunLoop::mainRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.05));

    let mut report = ClickThroughVerification {
        session_lock_state,
        session_screen_locked,
        ..Default::default()
    };

    for o in overlays {
        if !o.verify_click_through_properties() {
            report.overlay_property_failures += 1;
        }
        if o.panel.isKeyWindow() {
            report.focus_stolen += 1;
        }
    }

    let margin_x = (iw * 0.15).max(1.0);
    let margin_y = (ih * 0.15).max(1.0);
    let x_start = ix0 + margin_x;
    let x_span = (ix1 - margin_x - x_start).max(1.0);
    let y_start = iy0 + margin_y;
    let y_span = (iy1 - margin_y - y_start).max(1.0);
    let ceiling_num = ceiling_win.as_ref().map(|w| w.windowNumber());

    for gx in 0..5 {
        for gy in 0..5 {
            let px = x_start + x_span * ((gx as f64) / 4.0);
            let py = y_start + y_span * ((gy as f64) / 4.0);
            let appkit_pt = quartz_point_to_appkit(px, py, primary_logical_height);
            let hit_num = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(appkit_pt, 0, mtm);
            report.attempted += 1;
            if overlay_nums.contains(&hit_num) {
                report.intercepted_by_overlay += 1;
            } else if hit_num == recv_num {
                report.hit_underneath_receiver += 1;
            } else {
                report.other_window_above += 1;
            }
            if let Some(cnum) = ceiling_num {
                let hit_below =
                    NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(appkit_pt, cnum, mtm);
                if overlay_nums.contains(&hit_below) {
                    report.below_lock_ceiling_intercepted += 1;
                } else if hit_below == recv_num {
                    report.below_lock_ceiling_hit_underneath += 1;
                }
            }
        }
    }

    if let Some(cw) = ceiling_win {
        cw.orderOut(None);
        cw.close();
    }
    receiver.orderOut(None);
    receiver.close();
    report
}

enum MacPresenterImpl {
    CgImage(CgImagePresenter),
    IoSurface(IoSurfacePresenter),
}

enum PreparedFrame {
    CgImage(PreparedCgImage),
    IoSurface(PreparedIoSurface),
}

// One small pet width of travel per side without moving the NSPanel.
// Only the transparent host grows. The backing pool and CGImage are
// sized from the original content rectangle and its visible pixels.
const PET_HOST_SIDE: f64 = 576.;

fn host_rect(role: SurfaceLayerRole, content: LogicalRect, current: Option<LogicalRect>) -> LogicalRect {
    if role != SurfaceLayerRole::PetBody
        || content.width >= PET_HOST_SIDE
        || content.height >= PET_HOST_SIDE
    {
        return content;
    }
    if let Some(host) = current {
        if host.width == PET_HOST_SIDE && host.height == PET_HOST_SIDE && host.contains_rect(content, 0.) {
            return host;
        }
    }
    LogicalRect::centered(
        content.x + content.width * 0.5,
        content.y + content.height * 0.5,
        PET_HOST_SIDE,
        PET_HOST_SIDE,
    )
}

fn cropped_rect(rect: LogicalRect, crop: Option<LogicalRect>) -> LogicalRect {
    match crop {
        None => rect,
        Some(local) => LogicalRect { x: rect.x + local.x, y: rect.y + local.y, ..local },
    }
}

fn layer_frame(host: LogicalRect, content: LogicalRect) -> CGRect {
    // The layer-hosting NSView is unflipped. Quartz desktop Y grows down.
    CGRect::new(
        CGPoint::new(content.x - host.x, host.bottom() - content.bottom()),
        CGSize::new(content.width, content.height),
    )
}

/// Independent controlled Nonactivating transparent click-through `NSPanel` (NEVER uses `addChildWindow`).
pub struct MacOverlayWindow {
    panel: Retained<NSPanel>,
    content_layer: Retained<CALayer>,
    presenter: MacPresenterImpl,
    role: SurfaceLayerRole,
    epoch: DisplayEpoch,
    primary_logical_height: f64,
    host: LogicalRect,
    crop: Option<LogicalRect>,
    applied_rect: Option<LogicalRect>,
    applied_scale: f64,
    visible: bool,
    needs_full_frame: bool,
    last_commit_times_us: (f64, f64, f64, f64),
    move_only_count: u64,
    rejected_stale_epoch_count: u64,
}

impl MacOverlayWindow {
    pub fn new(
        mtm: MainThreadMarker,
        role: SurfaceLayerRole,
        kind: MacPresenterKind,
        initial_rect: LogicalRect,
        scale_factor: f64,
        primary_logical_height: f64,
    ) -> Result<Self, String> {
        let host = host_rect(role, initial_rect, None);
        let frame = quartz_rect_to_appkit(host, primary_logical_height);
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;

        let alloc = mtm.alloc::<NSPanel>();
        let panel: Retained<NSPanel> = NSPanel::initWithContentRect_styleMask_backing_defer(
            alloc,
            frame,
            style,
            NSBackingStoreType::Buffered,
            false,
        );

        unsafe {
            panel.setReleasedWhenClosed(false);
        }
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setIgnoresMouseEvents(true);
        panel.setHidesOnDeactivate(false);
        panel.setFloatingPanel(true);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setLevel(BASE_OVERLAY_LEVEL + (role as isize));
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );

        let view = panel
            .contentView()
            .ok_or_else(|| "NSPanel missing contentView".to_string())?;

        // Exact Apple layer-hosting sequence (RFC F2): setLayer BEFORE setWantsLayer(true)!
        let root_layer = CALayer::layer();
        root_layer.setOpaque(false);
        root_layer.setFrame(CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(host.width, host.height),
        ));
        view.setLayer(Some(&root_layer));
        view.setWantsLayer(true);

        let content_layer = CALayer::layer();
        content_layer.setOpaque(false);
        content_layer.setContentsScale(scale_factor.max(1.0));
        content_layer.setFrame(layer_frame(host, initial_rect));
        root_layer.addSublayer(&content_layer);

        let presenter = match kind {
            MacPresenterKind::CgImage => MacPresenterImpl::CgImage(CgImagePresenter::new()),
            MacPresenterKind::IoSurface => MacPresenterImpl::IoSurface(IoSurfacePresenter::new()),
        };

        Ok(Self {
            panel,
            content_layer,
            presenter,
            role,
            epoch: DisplayEpoch(1),
            primary_logical_height,
            host,
            crop: None,
            applied_rect: Some(initial_rect),
            applied_scale: scale_factor.max(1.0),
            visible: false,
            needs_full_frame: true,
            last_commit_times_us: (0., 0., 0., 0.),
            move_only_count: 0,
            rejected_stale_epoch_count: 0,
        })
    }

    pub fn set_primary_logical_height(&mut self, height: f64) {
        self.primary_logical_height = height;
    }

    /// Forces a fresh backing pool rebuild even at the exact same physical dimensions (for L3 576 dual-pool peak test!).
    pub fn force_pool_rebuild(&mut self, width: u32, height: u32) -> Result<(), String> {
        match &mut self.presenter {
            MacPresenterImpl::IoSurface(p) => p.force_rebuild_pool(width, height)?,
            MacPresenterImpl::CgImage(p) => p.release_idle_buffers(),
        }
        self.needs_full_frame = true;
        Ok(())
    }

    /// Preallocates the backing presentation pool for `(width, height)` on tier/DPI resize
    /// so backing allocations occur upfront during resize rather than lazily mid-frame.
    pub fn preallocate_backing(&mut self, width: u32, height: u32) -> Result<(), String> {
        match &mut self.presenter {
            MacPresenterImpl::IoSurface(p) => p.force_rebuild_pool(width, height)?,
            MacPresenterImpl::CgImage(p) => p.preallocate_pool(width, height)?,
        }
        self.needs_full_frame = true;
        Ok(())
    }

    /// Geometry, layer assignment, transaction commit and flush in microseconds.
    pub fn last_commit_times_us(&self) -> (f64, f64, f64, f64) {
        self.last_commit_times_us
    }

    fn place_content(&mut self, rect: LogicalRect, scale: f64, crop: Option<LogicalRect>) {
        let host = host_rect(self.role, rect, self.applied_rect.map(|_| self.host));
        let frame = quartz_rect_to_appkit(host, self.primary_logical_height);
        if self.applied_rect.is_none() || host.width != self.host.width || host.height != self.host.height {
            self.panel.setFrame_display(frame, false);
        } else if host != self.host {
            self.panel.setFrameOrigin(frame.origin);
        }
        if self.applied_scale != scale {
            self.content_layer.setContentsScale(scale);
        }
        let frame = layer_frame(host, cropped_rect(rect, crop));
        if self.applied_rect.map(|old| layer_frame(self.host, cropped_rect(old, self.crop))) != Some(frame) {
            self.content_layer.setFrame(frame);
        }
        self.crop = crop;
        self.host = host;
        self.applied_rect = Some(rect);
        self.applied_scale = scale;
    }

    /// Top-left pixel placement within the transparent host, for diagnostic
    /// matching against the single-window compositor output.
    pub fn content_placement_px(&self) -> (u32, u32, u32, u32) {
        let rect = self.applied_rect.unwrap_or(self.host);
        let px = |v: f64| (v * self.applied_scale).round() as u32;
        (px(rect.x - self.host.x), px(rect.y - self.host.y),
         px(self.host.width), px(self.host.height))
    }

    /// Identify this specific panel to an optional single-window timing probe.
    pub fn window_number(&self) -> isize {
        self.panel.windowNumber()
    }

    pub fn presenter_kind(&self) -> MacPresenterKind {
        match &self.presenter {
            MacPresenterImpl::CgImage(_) => MacPresenterKind::CgImage,
            MacPresenterImpl::IoSurface(_) => MacPresenterKind::IoSurface,
        }
    }

    pub fn order_front_nonactivating(&mut self) {
        self.panel.setIgnoresMouseEvents(true);
        if self.verify_click_through_properties() {
            self.panel.orderFrontRegardless();
            self.visible = true;
        }
    }

    fn clear_layer_contents_immediate(&mut self) {
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        match &mut self.presenter {
            MacPresenterImpl::CgImage(p) => p.clear_in_tx(&self.content_layer),
            MacPresenterImpl::IoSurface(p) => p.clear_in_tx(&self.content_layer),
        }
        CATransaction::commit();
        CATransaction::flush();
        self.needs_full_frame = true;
    }

    pub fn order_out(&mut self) {
        // Clear CALayer contents & flush BEFORE ordering panel out so WindowServer immediately
        // drops its IOSurface retain instead of pinning the hidden window's last surface!
        self.clear_layer_contents_immediate();
        self.panel.orderOut(None);
        self.visible = false;
    }

    pub fn close_and_release(mut self) {
        self.order_out();
        self.release_idle_buffers();
        self.panel.close();
    }
}

impl NativeOverlayWindow for MacOverlayWindow {
    fn layer_role(&self) -> SurfaceLayerRole {
        self.role
    }

    fn display_epoch(&self) -> DisplayEpoch {
        self.epoch
    }

    fn set_display_epoch(&mut self, epoch: DisplayEpoch) {
        if epoch != self.epoch {
            self.epoch = epoch;
            self.applied_rect = None;
            // P1-5: Immediately clear stale old-epoch layer contents to transparent without incurring
            // WindowServer orderOut/orderFront tear-down stalls on active panels!
            self.clear_layer_contents_immediate();
        }
    }

    fn set_visible(&mut self, visible: bool) {
        if visible && !self.visible {
            self.order_front_nonactivating();
        } else if !visible && self.visible {
            self.order_out();
        }
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn verify_click_through_properties(&self) -> bool {
        self.panel.ignoresMouseEvents() && !self.panel.isOpaque()
    }

    fn present(
        &mut self,
        frame_epoch: DisplayEpoch,
        rect: LogicalRect,
        scale_factor: f64,
        plan: SubmissionPlan,
        frame: Option<&CpuFrameBuffer>,
    ) -> Result<(PresentOutcome, PresentTimingUs), String> {
        self.last_commit_times_us = (0., 0., 0., 0.);
        // Strict DisplayEpoch enforcement (P1-07!)
        if frame_epoch < self.epoch {
            self.rejected_stale_epoch_count += 1;
            return Ok((PresentOutcome::RejectedStaleEpoch, PresentTimingUs::default()));
        }
        if frame_epoch > self.epoch {
            self.epoch = frame_epoch;
            self.clear_layer_contents_immediate();
        }

        if matches!(plan, SubmissionPlan::Skip) {
            return Ok((PresentOutcome::SkippedUnchanged, PresentTimingUs::default()));
        }

        let scale = scale_factor.max(1.0);
        let size_changed = self.applied_rect.map_or(true, |r| {
            (r.width - rect.width).abs() > 0.25 || (r.height - rect.height).abs() > 0.25
        });
        let pos_changed = self.applied_rect.map_or(true, |r| {
            (r.x - rect.x).abs() > 0.25 || (r.y - rect.y).abs() > 0.25
        });
        let scale_changed = (self.applied_scale - scale).abs() > 0.001;

        let effective_plan = if self.needs_full_frame || size_changed || scale_changed {
            if matches!(plan, SubmissionPlan::MoveOnly) && frame.is_none() {
                return Err("MoveOnly rejected while window requires a full pixel frame (after hide or epoch/size change)".to_string());
            }
            SubmissionPlan::Full
        } else {
            plan
        };

        // Pure MoveOnly path (only allowed when valid content is already presented!)
        if matches!(effective_plan, SubmissionPlan::MoveOnly) {
            let tp = Instant::now();
            if pos_changed {
                CATransaction::begin();
                CATransaction::setDisableActions(true);
                self.place_content(rect, scale, self.crop);
                CATransaction::commit();
            }
            if !self.visible {
                self.order_front_nonactivating();
            }
            let api_us = tp.elapsed().as_secs_f64() * 1e6;
            self.move_only_count += 1;
            return Ok((
                PresentOutcome::MovedOnly,
                PresentTimingUs {
                    pixel_export_us: 0.0,
                    present_api_us: api_us,
                },
            ));
        }

        let fb = frame.ok_or_else(|| "Frame buffer required for pixel submission".to_string())?;

        // Phase 1 (P1-05): Prepare/acquire bounded slot BEFORE touching window geometry!
        // If all 3 slots are busy, abort WITHOUT moving the window so content and position stay locked!
        let trim = self.role == SurfaceLayerRole::PetBody
            && fb.scale_factor() == scale
            && scale.fract() == 0.
            && rect.width == f64::from(fb.logical_width())
            && rect.height == f64::from(fb.logical_height());
        let prepared = match &mut self.presenter {
            MacPresenterImpl::CgImage(p) => match p.prepare(fb, trim)? {
                Some(img) => PreparedFrame::CgImage(img),
                None => return Ok((PresentOutcome::SkippedAllSlotsBusy, PresentTimingUs::default())),
            },
            MacPresenterImpl::IoSurface(p) => match p.prepare_frame(fb)? {
                Some(surf) => PreparedFrame::IoSurface(surf),
                None => return Ok((PresentOutcome::SkippedAllSlotsBusy, PresentTimingUs::default())),
            },
        };

        // Phase 2: Commit geometry + layer contents in ONE atomic CATransaction!
        let t_api = Instant::now();
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        let crop = match &prepared {
            PreparedFrame::CgImage(img) => img.crop,
            PreparedFrame::IoSurface(_) => None,
        };
        if size_changed || scale_changed || pos_changed || crop != self.crop {
            self.place_content(rect, scale, crop);
        }

        let geometry_us = t_api.elapsed().as_secs_f64() * 1e6;
        let (outcome, mut timing) = match (&mut self.presenter, prepared) {
            (MacPresenterImpl::CgImage(p), PreparedFrame::CgImage(img)) => {
                p.commit_prepared_in_tx(&self.content_layer, img)
            }
            (MacPresenterImpl::IoSurface(p), PreparedFrame::IoSurface(surf)) => {
                p.commit_prepared_in_tx(&self.content_layer, surf)
            }
            _ => unreachable!(),
        };
        let commit_start = Instant::now();
        let assignment_us = commit_start.duration_since(t_api).as_secs_f64() * 1e6 - geometry_us;
        CATransaction::commit();
        let commit_us = commit_start.elapsed().as_secs_f64() * 1e6;
        if outcome == PresentOutcome::Submitted {
            self.needs_full_frame = false;
            if !self.visible {
                self.order_front_nonactivating();
            }
        }
        let flush_start = Instant::now();
        CATransaction::flush();
        self.last_commit_times_us = (
            geometry_us, assignment_us, commit_us, flush_start.elapsed().as_secs_f64() * 1e6,
        );
        timing.present_api_us = t_api.elapsed().as_secs_f64() * 1e6;
        Ok((outcome, timing))
    }

    fn release_idle_buffers(&mut self) {
        match &mut self.presenter {
            MacPresenterImpl::CgImage(p) => p.release_idle_buffers(),
            MacPresenterImpl::IoSurface(p) => p.release_idle_buffers(),
        }
        self.needs_full_frame = true;
    }

    fn poll_reclaim(&mut self) {
        if let MacPresenterImpl::IoSurface(p) = &mut self.presenter {
            p.poll_reclaim();
        }
    }

    fn reset_telemetry_counters(&mut self) {
        self.move_only_count = 0;
        self.rejected_stale_epoch_count = 0;
        match &mut self.presenter {
            MacPresenterImpl::CgImage(p) => p.reset_telemetry_counters(),
            MacPresenterImpl::IoSurface(p) => p.reset_telemetry_counters(),
        }
    }

    fn telemetry(&self) -> PresenterTelemetry {
        let mut t = match &self.presenter {
            MacPresenterImpl::CgImage(p) => p.telemetry(),
            MacPresenterImpl::IoSurface(p) => p.telemetry(),
        };
        t.move_only_frames = self.move_only_count;
        t.rejected_stale_epoch_frames = self.rejected_stale_epoch_count;
        t
    }
}

#[cfg(test)]
mod host_tests {
    use super::*;

    #[test]
    fn small_pet_can_cross_the_old_host_edge_without_moving_the_panel() {
        let role = SurfaceLayerRole::PetBody;
        let rect = LogicalRect::centered(0., 0., 192., 192.);
        let host = host_rect(role, rect, None);
        for x in [-192., -160., 160., 192.] {
            let next = LogicalRect::centered(x, -90., 192., 192.);
            assert_eq!(host_rect(role, next, Some(host)), host);
        }
        let outside = LogicalRect::centered(193., 0., 192., 192.);
        let moved = host_rect(role, outside, Some(host));
        assert_ne!(moved, host);
        assert!(moved.contains_rect(outside, 0.));
    }

    #[test]
    fn retina_crop_preserves_world_position() {
        let rect = LogicalRect::centered(40., -80., 192., 192.);
        let host = host_rect(SurfaceLayerRole::PetBody, rect, None);
        let crop = LogicalRect { x: 16., y: 24., width: 96., height: 104. };
        let full = layer_frame(host, rect);
        let trimmed = layer_frame(host, cropped_rect(rect, Some(crop)));
        assert_eq!(trimmed.origin.x, full.origin.x + crop.x);
        assert_eq!(trimmed.origin.y + trimmed.size.height, full.origin.y + full.size.height - crop.y);
    }

    #[test]
    fn effect_panels_keep_their_exact_footprint() {
        let dot = LogicalRect::centered(320., 240., 28., 28.);
        for role in [SurfaceLayerRole::WorldFxBackground, SurfaceLayerRole::WorldHitForeground] {
            assert_eq!(host_rect(role, dot, None), dot);
        }
    }

    #[test]
    fn moving_pet_keeps_world_pixels_across_host_edges_and_negative_displays() {
        let pet = SurfaceLayerRole::PetBody;
        let mut current = None;
        for (x, y, side) in [
            (-610., -310., 192.), (-514., -214., 192.), (-513., -215., 192.),
            (-520., -315., 256.), (40., 16., 320.), (12., 10., 576.),
        ] {
            let content = LogicalRect { x, y, width: side, height: side };
            let host = host_rect(pet, content, current);
            assert!(host.contains_rect(content, 0.));
            let frame = layer_frame(host, content);
            let window = quartz_rect_to_appkit(host, 1080.);
            let expected = quartz_rect_to_appkit(content, 1080.);
            assert_eq!(frame.origin.x + window.origin.x, expected.origin.x);
            assert_eq!(frame.origin.y + window.origin.y, expected.origin.y);
            assert_eq!(frame.size, expected.size);
            if let Some(prev) = current {
                if prev.contains_rect(content, 0.) && prev.width == PET_HOST_SIDE {
                    assert_eq!(host, prev);
                }
            }
            current = Some(host);
        }
    }
}
