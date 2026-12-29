//! Windows native transparent click-through overlay (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`)
//! with top-down 32-bit premultiplied BGRA DIBSection, graded `ULW` / `ULWIndirect` submission,
//! single `HWND_MESSAGE` Raw Input (`RIDEV_INPUTSINK` + `WM_INPUT` + `GetRawInputData` + `GetCursorPos`),
//! top-level broadcast/WTS session coordinator (`WM_DISPLAYCHANGE` / `WM_DPICHANGED` / `WM_POWERBROADCAST` /
//! `WM_WTSSESSION_CHANGE`), and live `WindowFromPoint` underneath-receiver click-through verification
//! (RFC v2.1 Clauses F2, F3, F4 — Round-1 + Round-2 P1-2/P1-3/P1-5/P2-12 hardened).

use crate::{
    BoundedPointerQueue, DesktopDisplayInfo, LifecycleChannelState, LifecycleInbox,
    NativeOverlayWindow, OsSessionLockState, PresentOutcome, PresentTimingUs, PresenterTelemetry,
    QueueOverflowMeta,
};
use paw_core::{DisplayEpoch, DisplayKey, LogicalRect, SubmissionPlan, SurfaceLayerRole};
use paw_render::CpuFrameBuffer;
use std::cell::Cell;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SIZE,
    WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EnumDisplayMonitors,
    EnumDisplaySettingsW, GetMonitorInfoW, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DEVMODEW, DIB_RGB_COLORS, ENUM_CURRENT_SETTINGS,
    HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    RegisterPowerSettingNotification, UnregisterPowerSettingNotification, HPOWERNOTIFY,
    POWERBROADCAST_SETTING,
};
use windows::Win32::System::RemoteDesktop::{
    WTSFreeMemory, WTSQuerySessionInformationW, WTSRegisterSessionNotification,
    WTSSessionInfoEx, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION, WTSINFOEXW,
    WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK,
};
use windows::Win32::UI::HiDpi::{
    AreDpiAwarenessContextsEqual, GetDpiForMonitor, GetThreadDpiAwarenessContext,
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
    RAWINPUTHEADER, RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetForegroundWindow, GetWindowLongPtrW, GetWindowLongW, IsChild, IsDialogMessageW, PeekMessageW,
    RegisterClassW, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    UpdateLayeredWindow, UpdateLayeredWindowIndirect, WindowFromPoint, DEVICE_NOTIFY_WINDOW_HANDLE,
    GWLP_USERDATA, GWL_EXSTYLE, HWND_MESSAGE, HWND_TOPMOST, MSG, PBT_APMRESUMEAUTOMATIC,
    PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE, PM_REMOVE, RI_MOUSE_HWHEEL,
    RI_MOUSE_WHEEL, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA,
    UPDATELAYEREDWINDOWINFO, WINDOW_EX_STYLE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_INPUT,
    WM_NCDESTROY, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    WTS_CONSOLE_CONNECT, WTS_CONSOLE_DISCONNECT, WTS_REMOTE_CONNECT, WTS_REMOTE_DISCONNECT,
    WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::SystemServices::GUID_SESSION_DISPLAY_STATUS;

const OVERLAY_EX_STYLE: u32 = WS_EX_LAYERED.0
    | WS_EX_TRANSPARENT.0
    | WS_EX_TOPMOST.0
    | WS_EX_TOOLWINDOW.0
    | WS_EX_NOACTIVATE.0;

#[derive(Debug, Clone, Copy)]
pub struct WindowsRawMouseEvent {
    pub timestamp_ms: f64,
    /// Shared monotonic capture sequence across Win32 `WM_INPUT` and broadcast lifecycle events (`P1-R5-03`).
    pub capture_seq: u64,
    pub cursor_x: i32,
    pub cursor_y: i32,
    pub cursor_pos_valid: bool,
    pub delta_x: i32,
    pub delta_y: i32,
    pub button_flags: u16,
    pub wheel_delta: i16,
}

static SHARED_WIN_CLOCK: OnceLock<(Instant, u32)> = OnceLock::new();

fn shared_win_msg_clock_mapper() -> &'static Mutex<crate::Win32MsgClockMapper> {
    static M: OnceLock<Mutex<crate::Win32MsgClockMapper>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(crate::Win32MsgClockMapper::new()))
}

/// Allocates the next strictly monotonic process-wide capture sequence shared across Win32 Raw Input,
/// broadcast/WTS/power lifecycle events, tray, hotkeys, and U2 preferences (`P1-R5-03`, `P1-R7-03`).
pub fn next_windows_capture_seq() -> u64 {
    crate::next_capture_seq()
}

thread_local! {
    /// Posting-time `(msg.pt.x, msg.pt.y, msg.time, pump_anchor_now_ms, pump_anchor_tick)` captured
    /// from Win32 `MSG` immediately before `DispatchMessageW` (`P1-R2-01B`, `P1-R5-04`)!
    static CURRENT_DISPATCH_MSG_META: Cell<Option<(i32, i32, u32, f64, u32)>> = const { Cell::new(None) };
    static DIALOG_POINTER: Cell<DialogPointer> = Cell::new(DialogPointer::default());
}

// Each RAWMOUSE button has adjacent down/up bits (0/1 through 8/9).
const BUTTON_DOWNS: u16 = 0x0155;
const DIALOG_ACTIONS: u16 = BUTTON_DOWNS | (RI_MOUSE_WHEEL | RI_MOUSE_HWHEEL) as u16;

#[derive(Default, Clone, Copy)]
struct DialogPointer {
    window: Option<HWND>,
    held: u16,
    filtered: bool,
}

impl DialogPointer {
    fn begin_pump(&mut self, window: Option<HWND>) {
        if self.window != window {
            self.held = 0;
        }
        self.window = window;
        self.filtered = false;
    }

    /// Own drags by their down event, even if a slider leaves the dialog.
    /// Always forward releases, including those packed with a wheel or move.
    fn filter(&mut self, flags: u16, targeted: bool) -> (u16, bool) {
        let downs = flags & BUTTON_DOWNS;
        // A fresh press supersedes a missed release for that button.
        self.held &= !downs;
        if targeted {
            self.held |= downs;
        }
        let suppress_motion = targeted || self.held != 0;
        self.held &= !((flags >> 1) & BUTTON_DOWNS);
        self.filtered |= suppress_motion;
        let forwarded = if targeted {
            flags & !DIALOG_ACTIONS
        } else {
            flags
        };
        (forwarded, suppress_motion)
    }
}

/// Prevent the live cursor fallback from replaying a filtered control drag.
pub fn dialog_pointer_active() -> bool {
    let state = DIALOG_POINTER.get();
    state.held != 0 || state.filtered
}

fn filter_dialog_input(flags: u16, point: Option<POINT>) -> (u16, bool) {
    let Some(dialog) = DIALOG_POINTER.get().window else {
        return (flags, false);
    };
    // Use the receiving control or the topmost window at the message point.
    // The preferences window can be covered, moved, or closed before draining.
    let owns = |hwnd: HWND| {
        !hwnd.is_invalid() && (hwnd == dialog || unsafe { IsChild(dialog, hwnd) }.as_bool())
    };
    let targeted = owns(unsafe { GetCapture() })
        || (flags & DIALOG_ACTIONS != 0
            && point.is_some_and(|pt| owns(unsafe { WindowFromPoint(pt) })));
    let mut state = DIALOG_POINTER.get();
    let result = state.filter(flags, targeted);
    DIALOG_POINTER.set(state);
    result
}

/// Initializes the single shared monotonic Windows clock anchor BEFORE input or simulation starts (P1-R2-01!).
pub fn init_windows_monotonic_clock() {
    let _ = SHARED_WIN_CLOCK.get_or_init(|| (Instant::now(), unsafe { GetTickCount() }));
}

/// Returns monotonic milliseconds since process clock initialization — shared by BOTH Raw Input
/// packet timestamps and the main simulation loop (eliminating clock drift/origin skew, P1-R2-01!).
pub fn windows_monotonic_ms() -> f64 {
    SHARED_WIN_CLOCK
        .get_or_init(|| (Instant::now(), unsafe { GetTickCount() }))
        .0
        .elapsed()
        .as_secs_f64()
        * 1000.0
}

/// Converts a Win32 `MSG.time` posting timestamp (`GetTickCount` ms) onto the unified monotonic clock
/// via the process-wide `Win32MsgClockMapper` WITHOUT touching `pinned` slots (`P1-R9-03`).
pub(crate) fn msg_time_to_monotonic_ms_anchor(
    msg_time: u32,
    anchor_now_ms: f64,
    anchor_tick: u32,
) -> f64 {
    shared_win_msg_clock_mapper()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .map(msg_time, anchor_now_ms, anchor_tick)
}

/// Converts AND pins a button/control/lifecycle/observation `MSG.time` onto the unified monotonic
/// clock so arbitrary subsequent pump anchors can NEVER evict it (`P1-R9-03`).
pub(crate) fn msg_time_to_monotonic_ms_pinned(
    msg_time: u32,
    anchor_now_ms: f64,
    anchor_tick: u32,
) -> f64 {
    shared_win_msg_clock_mapper()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .map_and_pin(msg_time, anchor_now_ms, anchor_tick)
}

/// Converts AND pins an active `MouseDown` / migration boundary tick into the dedicated
/// non-evictable boundary register (`P2-R10-01`).
pub(crate) fn msg_time_to_monotonic_ms_boundary(
    msg_time: u32,
    anchor_now_ms: f64,
    anchor_tick: u32,
) -> f64 {
    shared_win_msg_clock_mapper()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .map_and_pin_boundary(msg_time, anchor_now_ms, anchor_tick)
}

/// RAII stack guard saving/restoring `CURRENT_DISPATCH_MSG_META` across nested Win32 dispatch &
/// modal loops (`P1-R9-01`).
struct WinDispatchMetaGuard {
    prev: Option<(i32, i32, u32, f64, u32)>,
}

impl WinDispatchMetaGuard {
    fn enter(meta: (i32, i32, u32, f64, u32)) -> Self {
        let prev = CURRENT_DISPATCH_MSG_META.with(|c| c.replace(Some(meta)));
        Self { prev }
    }
}

impl Drop for WinDispatchMetaGuard {
    fn drop(&mut self) {
        CURRENT_DISPATCH_MSG_META.with(|c| c.set(self.prev));
    }
}

/// Returns the unified Win32 event timestamp mapped & pinned through the SAME process-wide
/// `Win32MsgClockMapper` used by `WM_INPUT` (`P1-R8-01`, `P1-R8-04`, `P1-R9-01`).
pub fn windows_event_clock_ms() -> f64 {
    if let Some((_, _, mtime, anchor_now, anchor_tick)) = CURRENT_DISPATCH_MSG_META.with(|c| c.get())
    {
        return msg_time_to_monotonic_ms_pinned(mtime, anchor_now, anchor_tick);
    }
    windows_live_event_clock_ms()
}

/// Samples a fresh live `(windows_monotonic_ms(), GetTickCount())` through the shared mapper's
/// ordinary `recent` ring (NEVER evicting `pinned` or `active_boundary_pin`), used for per-frame
/// display observations (`cursor_obs_ms`) (`P2-R10-01`).
pub fn windows_observation_clock_ms() -> f64 {
    let now_ms = windows_monotonic_ms();
    let cur_tick = unsafe { GetTickCount() };
    msg_time_to_monotonic_ms_anchor(cur_tick, now_ms, cur_tick)
}

/// Samples a fresh live `(windows_monotonic_ms(), GetTickCount())` through the shared mapper,
/// bypassing any outer `CURRENT_DISPATCH_MSG_META` (used right after modal `TrackPopupMenuEx`
/// returns so menu selection receives selection time rather than stale menu-open time, `P1-R9-01`).
pub fn windows_live_event_clock_ms() -> f64 {
    let now_ms = windows_monotonic_ms();
    let cur_tick = unsafe { GetTickCount() };
    msg_time_to_monotonic_ms_pinned(cur_tick, now_ms, cur_tick)
}

/// Live physical primary (button 1) mouse button state matching Raw Input `RI_MOUSE_LEFT_BUTTON_DOWN`
/// (`P1-R9-03` lost-release reconciliation).
pub fn is_primary_mouse_button_down() -> bool {
    unsafe { ((GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16) & 0x8000) != 0 }
}

/// Authoritative Windows 10/11 session lock status via `WTSQuerySessionInformationW(WTSSessionInfoEx)`
/// (freeing the WTS buffer via `WTSFreeMemory`), distinguishing `Unavailable` from confirmed `Unlocked`
/// (`P1-R11-02`, `P1-R12-02`).
pub fn query_windows_session_lock_state() -> OsSessionLockState {
    let mut buf = windows::core::PWSTR::null();
    let mut bytes = 0u32;
    let ok = unsafe {
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buf,
            &mut bytes,
        )
        .is_ok()
    };
    if !ok || buf.0.is_null() {
        return OsSessionLockState::Unavailable;
    }
    let result = if (bytes as usize) >= std::mem::size_of::<WTSINFOEXW>() {
        let info = unsafe { &*(buf.0 as *const WTSINFOEXW) };
        if info.Level == 1 {
            let flags = unsafe { info.Data.WTSInfoExLevel1.SessionFlags } as u32;
            if flags == WTS_SESSIONSTATE_LOCK {
                OsSessionLockState::Locked
            } else if flags == WTS_SESSIONSTATE_UNLOCK {
                OsSessionLockState::Unlocked
            } else {
                OsSessionLockState::Unavailable
            }
        } else {
            OsSessionLockState::Unavailable
        }
    } else {
        OsSessionLockState::Unavailable
    };
    unsafe { WTSFreeMemory(buf.0 as *mut c_void) };
    result
}

/// Queries the refresh rate (Hz) of the specified active monitor (`szDevice`), falling back to the
/// primary display if `device_name` is `None` or empty (`P1-R2-06`).
pub fn query_windows_display_refresh_hz(device_name: Option<&[u16]>) -> u32 {
    unsafe {
        let mut dm = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let dev_ptr = match device_name {
            Some(s) if !s.is_empty() && s[0] != 0 => PCWSTR(s.as_ptr()),
            _ => PCWSTR::null(),
        };
        if EnumDisplaySettingsW(dev_ptr, ENUM_CURRENT_SETTINGS, &mut dm).as_bool() {
            let hz = dm.dmDisplayFrequency;
            if (30..=360).contains(&hz) {
                return crate::sanitize_display_refresh_hz(hz);
            }
        }
        // Fallback to primary display if per-monitor query failed
        if !dev_ptr.is_null()
            && EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut dm).as_bool()
        {
            let hz = dm.dmDisplayFrequency;
            if (30..=360).contains(&hz) {
                return crate::sanitize_display_refresh_hz(hz);
            }
        }
    }
    60
}

/// Non-blocking check that `GetCursorPos` succeeds on the active Windows desktop session (P1-3).
pub fn probe_windows_cursor_ok() -> bool {
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt).is_ok() }
}

const MONITORINFOF_PRIMARY_FLAG: u32 = 1;

unsafe extern "system" fn monitor_enum_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let out = &mut *(lparam.0 as *mut Vec<(bool, DesktopDisplayInfo, MonitorOrigin)>);
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hmon, &mut mi.monitorInfo as *mut _).as_bool() {
        let is_primary = (mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY_FLAG) != 0;
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let scale = ((dpi_x.max(96) as f64) / 96.0).max(0.5);
        let rc = mi.monitorInfo.rcMonitor;
        let phys_w = (rc.right - rc.left).max(1) as u32;
        let phys_h = (rc.bottom - rc.top).max(1) as u32;
        let log_x = (rc.left as f64) / scale;
        let log_y = (rc.top as f64) / scale;
        let log_w = (phys_w as f64) / scale;
        let log_h = (phys_h as f64) / scale;
        let mon_id = (hmon.0 as usize & 0xFFFF_FFFF) as u32;
        let disp = DesktopDisplayInfo {
            key: DisplayKey {
                monitor_id: mon_id,
                physical_x: rc.left,
                physical_y: rc.top,
                physical_w: phys_w,
                physical_h: phys_h,
                scale_milli: (scale * 1000.0).round() as u32,
                color_space_id: 1, // sRGB Win32 layered DIB default
            },
            logical_bounds: LogicalRect {
                x: log_x,
                y: log_y,
                width: log_w,
                height: log_h,
            },
            primary_logical_height: log_h,
        };
        let origin = MonitorOrigin {
            physical_x: rc.left,
            physical_y: rc.top,
            logical_x: log_x,
            logical_y: log_y,
            scale,
            device_name: mi.szDevice,
        };
        out.push((is_primary, disp, origin));
    }
    BOOL(1)
}

/// Enumerates all live physical monitors via `EnumDisplayMonitors` + `GetMonitorInfoW` + `GetDpiForMonitor` (P1-2/P1-3!).
/// Explicitly places the `MONITORINFOF_PRIMARY` monitor at index `0` (`P2-R8-01`) regardless of OS enumeration order.
pub fn enumerate_windows_displays() -> Result<Vec<(DesktopDisplayInfo, MonitorOrigin)>, String> {
    let mut raw: Vec<(bool, DesktopDisplayInfo, MonitorOrigin)> = Vec::new();
    let ok = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(monitor_enum_proc),
            LPARAM(&mut raw as *mut _ as isize),
        )
        .as_bool()
    };
    if !ok || raw.is_empty() {
        return Err("EnumDisplayMonitors returned no active monitors".to_string());
    }
    if let Some(pidx) = raw.iter().position(|(is_primary, _, _)| *is_primary) {
        if pidx != 0 {
            let primary = raw.remove(pidx);
            raw.insert(0, primary);
        }
    }
    let primary_h = raw[0].1.logical_bounds.height;
    let mut displays: Vec<(DesktopDisplayInfo, MonitorOrigin)> =
        raw.into_iter().map(|(_, d, o)| (d, o)).collect();
    for (d, _) in &mut displays {
        d.primary_logical_height = primary_h;
    }
    Ok(displays)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsBroadcastEvent {
    DisplayChanged,
    DpiChanged { dpi_x: u16, dpi_y: u16 },
    PowerSuspend,
    PowerResume,
    DisplayOff,
    DisplayOn,
    SessionLocked,
    SessionUnlocked,
    SessionDisconnected,
    SessionConnected,
}

#[derive(Debug, Clone, Copy)]
pub struct WinClickThroughVerification {
    pub attempted: u64,
    pub hit_underneath_receiver: u64,
    pub intercepted_by_overlay: u64,
    pub other_window_above: u64,
    pub focus_stolen: u64,
    pub overlay_property_failures: u64,
}

fn raw_input_queue() -> &'static Mutex<BoundedPointerQueue<WindowsRawMouseEvent>> {
    static Q: OnceLock<Mutex<BoundedPointerQueue<WindowsRawMouseEvent>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(BoundedPointerQueue::with_capacity(512)))
}

fn lifecycle_inbox() -> &'static Mutex<LifecycleInbox> {
    static INBOX: OnceLock<Mutex<LifecycleInbox>> = OnceLock::new();
    INBOX.get_or_init(|| Mutex::new(LifecycleInbox::new()))
}

/// Drains queued Raw Input packets AND returns `QueueOverflowMeta` (`P1-R9-03`, `P1-R10-02`).
pub fn drain_raw_input_events_with_overflow() -> (Vec<WindowsRawMouseEvent>, QueueOverflowMeta) {
    let mut q = raw_input_queue().lock().unwrap_or_else(|e| e.into_inner());
    q.drain()
}

pub fn drain_raw_input_events() -> Vec<WindowsRawMouseEvent> {
    drain_raw_input_events_with_overflow().0
}

/// Drains the overflow-immune per-channel Windows broadcast/power/WTS lifecycle state (`P1-R12-01`).
pub fn drain_lifecycle_state() -> LifecycleChannelState {
    let mut inbox = lifecycle_inbox().lock().unwrap_or_else(|e| e.into_inner());
    inbox.take()
}

/// Pumps pending Win32 messages non-blockingly, forwarding dialog keyboard navigation
/// (`Tab`, `Shift+Tab`, `Space`, arrows) via `IsDialogMessageW` when a modeless dialog is open (P1-12!).
/// - Installs RAII `WinDispatchMetaGuard` BEFORE `IsDialogMessageW` so dialog keyboard Resume
///   stamps exact `MSG.time` instead of post-sleep current tick (`P1-R9-01` Counterexample A).
/// - Refreshes `(anchor_now_ms, anchor_tick)` whenever `msg.time` advances past `anchor_tick` so
///   pump overruns preserve distinct posting chronology (`P1-R9-01` Counterexample B).
pub fn pump_windows_messages_with_dialog(dialog_hwnd: Option<HWND>) -> u64 {
    let mut pointer = DIALOG_POINTER.get();
    pointer.begin_pump(dialog_hwnd.filter(|h| !h.is_invalid()));
    DIALOG_POINTER.set(pointer);
    let mut pumped = 0u64;
    let mut anchor_now_ms = windows_monotonic_ms();
    let mut anchor_tick = unsafe { GetTickCount() };
    let _ = msg_time_to_monotonic_ms_anchor(anchor_tick, anchor_now_ms, anchor_tick);
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            // P1-R10-03: Refresh anchor on EVERY unambiguously forward tick within the unsigned
            // wrapping half-range (< 0x8000_0000, ~24.86 days), eliminating >60s modal collapse!
            let ahead = msg.time.wrapping_sub(anchor_tick);
            if ahead > 0 && ahead < 0x8000_0000 {
                anchor_now_ms = windows_monotonic_ms();
                anchor_tick = GetTickCount();
                let _ = msg_time_to_monotonic_ms_anchor(anchor_tick, anchor_now_ms, anchor_tick);
            }
            let _meta_guard =
                WinDispatchMetaGuard::enter((msg.pt.x, msg.pt.y, msg.time, anchor_now_ms, anchor_tick));
            let handled = dialog_hwnd
                .filter(|h| !h.is_invalid())
                .map(|h| IsDialogMessageW(h, &msg).as_bool())
                .unwrap_or(false);
            if !handled {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            pumped += 1;
        }
    }
    // Reconcile missed releases only after replaying all historical packets.
    let mut pointer = DIALOG_POINTER.get();
    if pointer.held != 0 {
        for (i, key) in [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
            .into_iter()
            .enumerate()
        {
            let down = 1u16 << (2 * i);
            if pointer.held & down != 0 && unsafe { GetAsyncKeyState(key.0 as i32) } >= 0 {
                pointer.held &= !down;
                pointer.filtered = true;
            }
        }
        DIALOG_POINTER.set(pointer);
    }
    pumped
}

pub fn pump_windows_messages() -> u64 {
    pump_windows_messages_with_dialog(None)
}

#[derive(Debug, Clone, Copy)]
pub struct MonitorOrigin {
    pub physical_x: i32,
    pub physical_y: i32,
    pub logical_x: f64,
    pub logical_y: f64,
    pub scale: f64,
    pub device_name: [u16; 32],
}

impl Default for MonitorOrigin {
    fn default() -> Self {
        Self {
            physical_x: 0,
            physical_y: 0,
            logical_x: 0.0,
            logical_y: 0.0,
            scale: 1.0,
            device_name: [0u16; 32],
        }
    }
}

impl MonitorOrigin {
    pub fn logical_to_physical_pt(&self, lx: f64, ly: f64) -> POINT {
        POINT {
            x: self.physical_x + ((lx - self.logical_x) * self.scale).round() as i32,
            y: self.physical_y + ((ly - self.logical_y) * self.scale).round() as i32,
        }
    }
}

/// Ensures PerMonitorV2 DPI awareness (`P0-R2-01`):
/// Checks existing process/thread DPI awareness FIRST because Microsoft specifies that
/// `SetProcessDpiAwarenessContext` returns `ERROR_ACCESS_DENIED` when `PerMonitorV2` is already
/// established via the embedded application manifest (`pawcursor.manifest`).
pub fn enable_per_monitor_v2_dpi() -> Result<(), String> {
    unsafe {
        let current = GetThreadDpiAwarenessContext();
        if AreDpiAwarenessContextsEqual(current, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
            .as_bool()
        {
            return Ok(());
        }
        match SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) {
            Ok(()) => Ok(()),
            Err(e) => {
                // Re-verify: if manifest or prior initialization already locked PMv2, accept cleanly!
                let after = GetThreadDpiAwarenessContext();
                if AreDpiAwarenessContextsEqual(after, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
                    .as_bool()
                {
                    Ok(())
                } else {
                    Err(format!("SetProcessDpiAwarenessContext(PMv2) failed: {e}"))
                }
            }
        }
    }
}

fn register_window_class(
    class_name: &[u16],
    wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) -> Result<(), String> {
    unsafe {
        let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let atom = RegisterClassW(&wc);
        if atom == 0 {
            let err = GetLastError();
            if err != ERROR_CLASS_ALREADY_EXISTS {
                return Err(format!("RegisterClassW failed with Win32 error {}", err.0));
            }
        }
        Ok(())
    }
}

unsafe extern "system" fn raw_input_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_INPUT {
        let mut size = std::mem::size_of::<RAWINPUT>() as u32;
        let mut raw = RAWINPUT::default();
        let read = GetRawInputData(
            HRAWINPUT(lparam.0 as *mut c_void),
            RID_INPUT,
            Some(&mut raw as *mut RAWINPUT as *mut c_void),
            &mut size,
            std::mem::size_of::<RAWINPUTHEADER>() as u32,
        );
        if read != u32::MAX && raw.header.dwType == RIM_TYPEMOUSE.0 {
            let mouse = raw.data.mouse;
            let meta = CURRENT_DISPATCH_MSG_META.get();
            let point = match meta {
                Some((x, y, ..)) => Some(POINT { x, y }),
                None => {
                    let mut pt = POINT::default();
                    GetCursorPos(&mut pt).ok().map(|_| pt)
                }
            };
            let (btn_flags, suppress_motion) =
                filter_dialog_input(mouse.Anonymous.Anonymous.usButtonFlags, point);
            if suppress_motion && btn_flags == 0 {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            let wheel_delta = if (btn_flags as u32 & RI_MOUSE_WHEEL) != 0 {
                mouse.Anonymous.Anonymous.usButtonData as i16
            } else {
                0
            };
            // Button transition bitmask: bits 0..9 cover L/R/M/X1/X2 down & up (`RI_MOUSE_*_DOWN/UP`).
            // P2-R11-01: ONLY primary left-button Down (`RI_MOUSE_LEFT_BUTTON_DOWN = 0x0001`) writes
            // to the dedicated non-evictable boundary register so secondary RightDown/MiddleDown can
            // NEVER overwrite an active left-button Down boundary pin!
            let is_button_transition = (btn_flags & 0x03FF) != 0;
            let is_primary_button_down = (btn_flags & 0x0001) != 0;
            // P1-R2-01B, P1-R5-04, P1-R9-03, P2-R10-01, P2-R11-01: Preserve exact Win32 MSG posting-time
            // coordinates & mapped timestamp; pin primary `LeftDown` into the non-evictable boundary slot!
            let timestamp_ms = match meta {
                Some((_, _, mtime, anchor_now, anchor_tick)) => {
                    if is_primary_button_down {
                        msg_time_to_monotonic_ms_boundary(mtime, anchor_now, anchor_tick)
                    } else if is_button_transition {
                        msg_time_to_monotonic_ms_pinned(mtime, anchor_now, anchor_tick)
                    } else {
                        msg_time_to_monotonic_ms_anchor(mtime, anchor_now, anchor_tick)
                    }
                }
                None => windows_event_clock_ms(),
            };
            let cursor = point.unwrap_or_default();
            let capture_seq = next_windows_capture_seq();
            if let Ok(mut q) = raw_input_queue().lock() {
                q.push(
                    WindowsRawMouseEvent {
                        timestamp_ms,
                        capture_seq,
                        cursor_x: cursor.x,
                        cursor_y: cursor.y,
                        cursor_pos_valid: point.is_some(),
                        delta_x: if suppress_motion { 0 } else { mouse.lLastX },
                        delta_y: if suppress_motion { 0 } else { mouse.lLastY },
                        button_flags: btn_flags,
                        wheel_delta,
                    },
                    is_button_transition,
                    timestamp_ms,
                    capture_seq,
                );
            }
        }
        // Per Microsoft WM_INPUT contract, always pass WM_INPUT through DefWindowProcW so the OS
        // performs required cleanup for foreground RIM_INPUT messages (P1-3!).
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn broadcast_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ev = match msg {
        WM_DISPLAYCHANGE => Some(WindowsBroadcastEvent::DisplayChanged),
        WM_DPICHANGED => Some(WindowsBroadcastEvent::DpiChanged {
            dpi_x: (wparam.0 & 0xFFFF) as u16,
            dpi_y: ((wparam.0 >> 16) & 0xFFFF) as u16,
        }),
        WM_POWERBROADCAST => match wparam.0 as u32 {
            PBT_APMSUSPEND => Some(WindowsBroadcastEvent::PowerSuspend),
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => Some(WindowsBroadcastEvent::PowerResume),
            PBT_POWERSETTINGCHANGE => {
                let pbs = lparam.0 as *const POWERBROADCAST_SETTING;
                if !pbs.is_null() {
                    let setting = &*pbs;
                    // Microsoft recommended GUID_SESSION_DISPLAY_STATUS for interactive user-session
                    // desktop apps (0 = off, 1 = on, 2 = dimmed; also delivers initial state on register!).
                    if setting.PowerSetting == GUID_SESSION_DISPLAY_STATUS && setting.DataLength >= 4 {
                        let state = *(setting.Data.as_ptr() as *const u32);
                        if state == 0 {
                            Some(WindowsBroadcastEvent::DisplayOff)
                        } else {
                            Some(WindowsBroadcastEvent::DisplayOn)
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            _ => None,
        },
        WM_WTSSESSION_CHANGE => match wparam.0 as u32 {
            WTS_SESSION_LOCK => Some(WindowsBroadcastEvent::SessionLocked),
            WTS_SESSION_UNLOCK => Some(WindowsBroadcastEvent::SessionUnlocked),
            WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => {
                Some(WindowsBroadcastEvent::SessionDisconnected)
            }
            WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => {
                Some(WindowsBroadcastEvent::SessionConnected)
            }
            _ => None,
        },
        _ => None,
    };
    if let Some(event) = ev {
        let ts_ms = windows_event_clock_ms();
        let seq = next_windows_capture_seq();
        if let Ok(mut inbox) = lifecycle_inbox().lock() {
            match event {
                WindowsBroadcastEvent::DisplayChanged | WindowsBroadcastEvent::DpiChanged { .. } => {
                    inbox.record_display_or_dpi_change(ts_ms, seq);
                }
                WindowsBroadcastEvent::PowerSuspend => inbox.record_system_asleep(true, ts_ms, seq),
                WindowsBroadcastEvent::PowerResume => inbox.record_system_asleep(false, ts_ms, seq),
                WindowsBroadcastEvent::DisplayOff => inbox.record_display_asleep(true, ts_ms, seq),
                WindowsBroadcastEvent::DisplayOn => inbox.record_display_asleep(false, ts_ms, seq),
                WindowsBroadcastEvent::SessionLocked => inbox.record_screen_locked(true, ts_ms, seq),
                WindowsBroadcastEvent::SessionUnlocked => inbox.record_screen_locked(false, ts_ms, seq),
                WindowsBroadcastEvent::SessionDisconnected => {
                    inbox.record_session_disconnected(true, ts_ms, seq);
                }
                WindowsBroadcastEvent::SessionConnected => {
                    inbox.record_session_disconnected(false, ts_ms, seq);
                }
            }
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// RAII single process-wide Raw Input mouse sink on a hidden `HWND_MESSAGE` window (RFC F4, P1-3!).
pub struct WindowsRawInputSink {
    hwnd: HWND,
    registered: bool,
}

impl WindowsRawInputSink {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            let class_name: Vec<u16> = "PawCursorRawInputSink\0".encode_utf16().collect();
            register_window_class(&class_name, raw_input_wnd_proc)?;
            let hwnd = CreateWindowExW(
                Default::default(),
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(|e| format!("CreateWindowExW(HWND_MESSAGE) failed: {e}"))?;

            let rid = RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x02,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            };
            if let Err(err) =
                RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32)
            {
                let _ = DestroyWindow(hwnd);
                return Err(format!("RegisterRawInputDevices failed: {err}"));
            }
            Ok(Self {
                hwnd,
                registered: true,
            })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }
}

impl Drop for WindowsRawInputSink {
    fn drop(&mut self) {
        unsafe {
            if self.registered {
                let rid = RAWINPUTDEVICE {
                    usUsagePage: 0x01,
                    usUsage: 0x02,
                    dwFlags: RIDEV_REMOVE,
                    hwndTarget: HWND::default(),
                };
                let _ = RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32);
                self.registered = false;
            }
            if !self.hwnd.is_invalid() {
                let _ = DestroyWindow(self.hwnd);
                self.hwnd = HWND::default();
            }
        }
    }
}

/// Real top-level coordinator HWND receiving system broadcasts (`WM_DISPLAYCHANGE`, `WM_POWERBROADCAST`,
/// `WM_DPICHANGED`) and `WTSRegisterSessionNotification` (strictly surfaces registration errors, P1-3!).
pub struct WindowsBroadcastCoordinator {
    hwnd: HWND,
    wts_subscribed: bool,
    display_power_notify: Option<HPOWERNOTIFY>,
}

impl WindowsBroadcastCoordinator {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            let class_name: Vec<u16> = "PawCursorBroadcastHost\0".encode_utf16().collect();
            register_window_class(&class_name, broadcast_wnd_proc)?;
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0),
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(|e| format!("CreateWindowExW(broadcast host) failed: {e}"))?;
            if let Err(err) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
                let _ = DestroyWindow(hwnd);
                return Err(format!("WTSRegisterSessionNotification failed: {err}"));
            }
            // P1-R12-01: Register Microsoft-recommended GUID_SESSION_DISPLAY_STATUS and surface
            // registration failure explicitly (never discard with `.ok()`!).
            let display_power_notify = match RegisterPowerSettingNotification(
                windows::Win32::Foundation::HANDLE(hwnd.0),
                &GUID_SESSION_DISPLAY_STATUS,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            ) {
                Ok(hpn) => Some(hpn),
                Err(err) => {
                    let _ = WTSUnRegisterSessionNotification(hwnd);
                    let _ = DestroyWindow(hwnd);
                    return Err(format!(
                        "RegisterPowerSettingNotification(GUID_SESSION_DISPLAY_STATUS) failed: {err}"
                    ));
                }
            };
            Ok(Self {
                hwnd,
                wts_subscribed: true,
                display_power_notify,
            })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }
}

impl Drop for WindowsBroadcastCoordinator {
    fn drop(&mut self) {
        unsafe {
            if let Some(hpn) = self.display_power_notify.take() {
                let _ = UnregisterPowerSettingNotification(hpn);
            }
            if self.wts_subscribed && !self.hwnd.is_invalid() {
                let _ = WTSUnRegisterSessionNotification(self.hwnd);
            }
            if !self.hwnd.is_invalid() {
                let _ = DestroyWindow(self.hwnd);
                self.hwnd = HWND::default();
            }
        }
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_DPICHANGED {
        let ts_ms = windows_event_clock_ms();
        let seq = next_windows_capture_seq();
        if let Ok(mut inbox) = lifecycle_inbox().lock() {
            inbox.record_display_or_dpi_change(ts_ms, seq);
        }
    } else if msg == WM_NCDESTROY {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut bool;
        if !ptr.is_null() {
            *ptr = false;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Live Windows underneath-receiver click-through verification via `WindowFromPoint` (P1-2!).
pub fn verify_live_windows_click_through(
    overlays_bottom_to_top: &[&WinLayeredOverlayWindow],
    center_phys_x: i32,
    center_phys_y: i32,
) -> Result<WinClickThroughVerification, String> {
    unsafe {
        let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class_name: Vec<u16> = "PawCursorClickReceiver\0".encode_utf16().collect();
        register_window_class(&class_name, overlay_wnd_proc)?;

        let recv = CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            center_phys_x - 130,
            center_phys_y - 130,
            260,
            260,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .map_err(|e| format!("CreateWindowExW(receiver) failed: {e}"))?;

        let _ = ShowWindow(recv, SW_SHOWNOACTIVATE);
        // Place our 3 overlays strictly above the receiver without stealing focus!
        WinLayeredOverlayWindow::order_layer_stack_noactivate(overlays_bottom_to_top);
        pump_windows_messages();

        let fg = GetForegroundWindow();
        let mut report = WinClickThroughVerification {
            attempted: 0,
            hit_underneath_receiver: 0,
            intercepted_by_overlay: 0,
            other_window_above: 0,
            focus_stolen: 0,
            overlay_property_failures: 0,
        };

        for o in overlays_bottom_to_top {
            if !o.verify_click_through_properties() {
                report.overlay_property_failures += 1;
            }
            if fg == o.hwnd {
                report.focus_stolen += 1;
            }
        }

        for gx in -2..=2 {
            for gy in -2..=2 {
                let pt = POINT {
                    x: center_phys_x + gx * 32,
                    y: center_phys_y + gy * 32,
                };
                let hit = WindowFromPoint(pt);
                report.attempted += 1;
                if overlays_bottom_to_top.iter().any(|o| o.hwnd == hit) {
                    report.intercepted_by_overlay += 1;
                } else if hit == recv {
                    report.hit_underneath_receiver += 1;
                } else {
                    report.other_window_above += 1;
                }
            }
        }

        let _ = DestroyWindow(recv);
        Ok(report)
    }
}

/// RAII guards preventing GDI HDC / HBITMAP leaks on partial creation failures.
struct OwnedDc(HDC);
impl Drop for OwnedDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct OwnedBitmap(HBITMAP);
impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0 .0));
            }
        }
    }
}

struct DibSurface {
    mem_dc: OwnedDc,
    #[allow(dead_code)] // Held alive to keep the DIBSection selected in mem_dc until Drop
    bitmap: OwnedBitmap,
    old_obj: HGDIOBJ,
    bits: *mut u8,
    width: u32,
    height: u32,
    len_bytes: usize,
}

impl DibSurface {
    fn create(width: u32, height: u32) -> Result<Self, String> {
        if width == 0 || height == 0 {
            return Err("DIB dimensions must be > 0".to_string());
        }
        let w_i32 = i32::try_from(width).map_err(|_| "DIB width i32 overflow".to_string())?;
        let h_i32 = i32::try_from(height).map_err(|_| "DIB height i32 overflow".to_string())?;
        let neg_h = h_i32
            .checked_neg()
            .ok_or_else(|| "DIB negative height overflow".to_string())?;
        let len_bytes = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| "DIB byte length overflow".to_string())?;
        if len_bytes > isize::MAX as usize {
            return Err("DIB byte length exceeds isize::MAX".to_string());
        }

        unsafe {
            let raw_dc = CreateCompatibleDC(None);
            if raw_dc.is_invalid() {
                return Err("CreateCompatibleDC failed".to_string());
            }
            let mem_dc = OwnedDc(raw_dc);

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w_i32,
                    biHeight: neg_h, // Top-down 32-bit premultiplied BGRA DIB!
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let raw_bmp = CreateDIBSection(Some(mem_dc.0), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
                .map_err(|e| format!("CreateDIBSection failed: {e}"))?;
            let bitmap = OwnedBitmap(raw_bmp);
            if bits.is_null() {
                return Err("CreateDIBSection returned null pixel buffer".to_string());
            }
            let old_obj = SelectObject(mem_dc.0, HGDIOBJ(bitmap.0 .0));
            if old_obj.is_invalid() {
                return Err("SelectObject(DIB) failed".to_string());
            }
            std::ptr::write_bytes(bits as *mut u8, 0, len_bytes);
            Ok(Self {
                mem_dc,
                bitmap,
                old_obj,
                bits: bits as *mut u8,
                width,
                height,
                len_bytes,
            })
        }
    }

    fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.len_bytes) }
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem_dc.0, self.old_obj);
        }
    }
}

pub struct WinLayeredOverlayWindow {
    hwnd: HWND,
    alive_flag: Box<bool>,
    dib: Option<DibSurface>,
    role: SurfaceLayerRole,
    epoch: DisplayEpoch,
    monitor: MonitorOrigin,
    last_phys_pos: Option<POINT>,
    last_phys_size: Option<(u32, u32)>,
    last_scale: f64,
    needs_full_frame: bool,
    visible: bool,
    telemetry: PresenterTelemetry,
}

impl WinLayeredOverlayWindow {
    pub fn new(
        role: SurfaceLayerRole,
        initial_rect: LogicalRect,
        monitor: MonitorOrigin,
    ) -> Result<Self, String> {
        unsafe {
            let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            let class_name: Vec<u16> = "PawCursorLayeredOverlay\0".encode_utf16().collect();
            register_window_class(&class_name, overlay_wnd_proc)?;

            let pt = monitor.logical_to_physical_pt(initial_rect.x, initial_rect.y);
            let pw = (initial_rect.width * monitor.scale).round().max(1.0) as i32;
            let ph = (initial_rect.height * monitor.scale).round().max(1.0) as i32;

            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(OVERLAY_EX_STYLE),
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                pt.x,
                pt.y,
                pw,
                ph,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

            let mut alive_flag = Box::new(true);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *alive_flag as *mut bool) as isize);

            Ok(Self {
                hwnd,
                alive_flag,
                dib: None,
                role,
                epoch: DisplayEpoch(1),
                monitor,
                last_phys_pos: None,
                last_phys_size: None,
                last_scale: monitor.scale,
                needs_full_frame: true,
                visible: false,
                telemetry: PresenterTelemetry::default(),
            })
        }
    }

    pub fn set_monitor_origin(&mut self, monitor: MonitorOrigin) {
        if (self.monitor.scale - monitor.scale).abs() > 0.001
            || self.monitor.physical_x != monitor.physical_x
            || self.monitor.physical_y != monitor.physical_y
        {
            self.monitor = monitor;
            self.needs_full_frame = true;
        }
    }

    /// Reorders independent controlled top-level windows without activation in strict role order
    /// (`WorldFxBackground` < `PetBody` < `WorldHitForeground`) without Owned-Window inversion!
    pub fn order_layer_stack_noactivate(windows_bottom_to_top: &[&WinLayeredOverlayWindow]) {
        unsafe {
            for win in windows_bottom_to_top {
                if *win.alive_flag && win.visible {
                    let _ = SetWindowPos(
                        win.hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }
}

impl Drop for WinLayeredOverlayWindow {
    fn drop(&mut self) {
        unsafe {
            if *self.alive_flag && !self.hwnd.is_invalid() {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl NativeOverlayWindow for WinLayeredOverlayWindow {
    fn layer_role(&self) -> SurfaceLayerRole {
        self.role
    }

    fn display_epoch(&self) -> DisplayEpoch {
        self.epoch
    }

    fn set_display_epoch(&mut self, epoch: DisplayEpoch) {
        if epoch != self.epoch {
            self.epoch = epoch;
            // P1-5: Immediately hide stale old-epoch window before new epoch frames arrive!
            if self.visible {
                self.set_visible(false);
            } else {
                self.needs_full_frame = true;
            }
        }
    }

    fn set_visible(&mut self, visible: bool) {
        if !*self.alive_flag {
            return;
        }
        unsafe {
            if visible && !self.visible {
                if self.verify_click_through_properties() {
                    let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    self.visible = true;
                }
            } else if !visible && self.visible {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                self.visible = false;
                self.needs_full_frame = true;
            }
        }
    }

    fn is_visible(&self) -> bool {
        self.visible && *self.alive_flag
    }

    fn verify_click_through_properties(&self) -> bool {
        if !*self.alive_flag {
            return false;
        }
        unsafe {
            let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
            (ex & WS_EX_LAYERED.0) != 0
                && (ex & WS_EX_TRANSPARENT.0) != 0
                && (ex & WS_EX_NOACTIVATE.0) != 0
        }
    }

    fn present(
        &mut self,
        frame_epoch: DisplayEpoch,
        rect: LogicalRect,
        scale_factor: f64,
        plan: SubmissionPlan,
        frame: Option<&CpuFrameBuffer>,
    ) -> Result<(PresentOutcome, PresentTimingUs), String> {
        if !*self.alive_flag {
            return Err("Overlay HWND already destroyed".to_string());
        }
        if frame_epoch < self.epoch {
            self.telemetry.rejected_stale_epoch_frames += 1;
            return Ok((PresentOutcome::RejectedStaleEpoch, PresentTimingUs::default()));
        }
        if frame_epoch > self.epoch {
            self.epoch = frame_epoch;
            if self.visible {
                self.set_visible(false);
            } else {
                self.needs_full_frame = true;
            }
        }
        if matches!(plan, SubmissionPlan::Skip) {
            return Ok((PresentOutcome::SkippedUnchanged, PresentTimingUs::default()));
        }

        let scale = scale_factor.max(0.5);
        self.monitor.scale = scale;
        let dst_pt = self.monitor.logical_to_physical_pt(rect.x, rect.y);
        let pos_changed = self
            .last_phys_pos
            .map_or(true, |p| p.x != dst_pt.x || p.y != dst_pt.y);
        let scale_changed = (self.last_scale - scale).abs() > 0.001;

        let force_full = self.needs_full_frame || scale_changed || self.dib.is_none();

        if !force_full && matches!(plan, SubmissionPlan::MoveOnly) {
            let tp = Instant::now();
            if pos_changed {
                unsafe {
                    UpdateLayeredWindow(
                        self.hwnd,
                        None,
                        Some(&dst_pt),
                        None,
                        None,
                        None,
                        COLORREF(0),
                        None,
                        Default::default(),
                    )
                    .map_err(|e| format!("UpdateLayeredWindow(move-only) failed: {e}"))?;
                }
                self.last_phys_pos = Some(dst_pt);
            }
            self.telemetry.move_only_frames += 1;
            self.set_visible(true);
            return Ok((
                PresentOutcome::MovedOnly,
                PresentTimingUs {
                    pixel_export_us: 0.0,
                    present_api_us: tp.elapsed().as_secs_f64() * 1e6,
                },
            ));
        }

        let fb = frame.ok_or_else(|| "Frame buffer required for ULW pixel submit".to_string())?;
        let w = fb.physical_width();
        let h = fb.physical_height();
        let stride = (w as usize) * 4;
        let size_changed = self.last_phys_size != Some((w, h));
        let need_rebuild = self.dib.as_ref().map_or(true, |d| d.width != w || d.height != h);

        if need_rebuild {
            let old_bytes = self.dib.as_ref().map_or(0, |d| d.len_bytes);
            let next_dib = DibSurface::create(w, h)?;
            let new_bytes = next_dib.len_bytes;
            if self.dib.is_some() {
                self.telemetry.pool_rebuilds += 1;
            }
            self.telemetry.active_pool_bytes = new_bytes;
            self.telemetry.theoretical_budget_bytes = new_bytes;
            self.telemetry.actual_peak_bytes =
                self.telemetry.actual_peak_bytes.max(old_bytes.saturating_add(new_bytes));
            self.dib = Some(next_dib);
        }

        let dib = self.dib.as_mut().unwrap();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let src_pt = POINT { x: 0, y: 0 };
        let size = SIZE {
            cx: w as i32,
            cy: h as i32,
        };

        if !force_full && !need_rebuild && !size_changed {
            if let SubmissionPlan::PartialDirty(dirty) = plan {
                match dirty.clamped(w, h) {
                    None => {
                        if !pos_changed {
                            return Ok((PresentOutcome::SkippedUnchanged, PresentTimingUs::default()));
                        }
                        let tp = Instant::now();
                        unsafe {
                            UpdateLayeredWindow(
                                self.hwnd,
                                None,
                                Some(&dst_pt),
                                None,
                                None,
                                None,
                                COLORREF(0),
                                None,
                                Default::default(),
                            )
                            .map_err(|e| format!("UpdateLayeredWindow(empty-dirty move) failed: {e}"))?;
                        }
                        self.last_phys_pos = Some(dst_pt);
                        self.telemetry.move_only_frames += 1;
                        return Ok((
                            PresentOutcome::MovedOnly,
                            PresentTimingUs {
                                pixel_export_us: 0.0,
                                present_api_us: tp.elapsed().as_secs_f64() * 1e6,
                            },
                        ));
                    }
                    Some(clamped) => {
                        let te = Instant::now();
                        fb.write_premultiplied_bgra_dirty(dib.as_mut_slice(), stride, clamped);
                        let export_us = te.elapsed().as_secs_f64() * 1e6;
                        let dirty_rc = RECT {
                            left: clamped.x as i32,
                            top: clamped.y as i32,
                            right: (clamped.x + clamped.width) as i32,
                            bottom: (clamped.y + clamped.height) as i32,
                        };
                        let info = UPDATELAYEREDWINDOWINFO {
                            cbSize: std::mem::size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                            hdcDst: HDC::default(),
                            pptDst: &dst_pt,
                            psize: &size,
                            hdcSrc: dib.mem_dc.0,
                            pptSrc: &src_pt,
                            crKey: COLORREF(0),
                            pblend: &blend,
                            dwFlags: ULW_ALPHA,
                            prcDirty: &dirty_rc,
                        };
                        let tp = Instant::now();
                        unsafe {
                            UpdateLayeredWindowIndirect(self.hwnd, &info)
                                .ok()
                                .map_err(|e| {
                                    // P2-12: Force full submit next frame so modified DIB dirty region is never left stale!
                                    self.needs_full_frame = true;
                                    format!("UpdateLayeredWindowIndirect failed: {e}")
                                })?;
                        }
                        let api_us = tp.elapsed().as_secs_f64() * 1e6;
                        self.last_phys_pos = Some(dst_pt);
                        self.telemetry.submitted_frames += 1;
                        self.set_visible(true);
                        return Ok((
                            PresentOutcome::Submitted,
                            PresentTimingUs {
                                pixel_export_us: export_us,
                                present_api_us: api_us,
                            },
                        ));
                    }
                }
            }
        }

        // Full premultiplied BGRA submit
        let te = Instant::now();
        fb.write_premultiplied_bgra_strided(dib.as_mut_slice(), stride);
        let export_us = te.elapsed().as_secs_f64() * 1e6;
        let tp = Instant::now();
        unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&dst_pt),
                Some(&size),
                Some(dib.mem_dc.0),
                Some(&src_pt),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .map_err(|e| {
                self.needs_full_frame = true;
                format!("UpdateLayeredWindow(full) failed: {e}")
            })?;
        }
        let api_us = tp.elapsed().as_secs_f64() * 1e6;
        self.last_phys_pos = Some(dst_pt);
        self.last_phys_size = Some((w, h));
        self.last_scale = scale;
        self.needs_full_frame = false;
        self.telemetry.submitted_frames += 1;
        self.set_visible(true);
        Ok((
            PresentOutcome::Submitted,
            PresentTimingUs {
                pixel_export_us: export_us,
                present_api_us: api_us,
            },
        ))
    }

    fn release_idle_buffers(&mut self) {
        self.dib = None;
        self.telemetry.active_pool_bytes = 0;
        self.needs_full_frame = true;
    }

    fn reset_telemetry_counters(&mut self) {
        self.telemetry.submitted_frames = 0;
        self.telemetry.move_only_frames = 0;
        self.telemetry.skipped_busy_frames = 0;
        self.telemetry.rejected_stale_epoch_frames = 0;
        self.telemetry.pool_rebuilds = 0;
    }

    fn telemetry(&self) -> PresenterTelemetry {
        self.telemetry
    }
}

#[cfg(test)]
mod dialog_pointer_tests {
    use super::*;

    #[test]
    fn slider_drag_suppresses_motion_outside_dialog_through_release() {
        let mut pointer = DialogPointer::default();
        pointer.begin_pump(Some(HWND_MESSAGE));
        assert_eq!(pointer.filter(1, true), (0, true));
        pointer.begin_pump(Some(HWND_MESSAGE));
        assert_eq!(pointer.filter(0, false), (0, true));
        assert_eq!(pointer.filter(2, false), (2, true));
        assert!(pointer.filtered);
        pointer.begin_pump(Some(HWND_MESSAGE));
        assert_eq!(pointer.filter(0, false), (0, false));
        assert!(!pointer.filtered);
    }

    #[test]
    fn dialog_wheel_packets_keep_all_button_releases() {
        let mut pointer = DialogPointer::default();
        let wheels = (RI_MOUSE_WHEEL | RI_MOUSE_HWHEEL) as u16;
        for i in 0..5 {
            let down = 1u16 << (2 * i);
            let up = down << 1;
            assert_eq!(pointer.filter(down | wheels, true), (0, true));
            assert_eq!(pointer.filter(up | wheels, true), (up, true));
            assert_eq!(pointer.held, 0);
        }
        let ups = BUTTON_DOWNS << 1;
        assert_eq!(pointer.filter(DIALOG_ACTIONS | ups, true), (ups, true));
        assert_eq!(pointer.held, 0);
    }

    #[test]
    fn desktop_clicks_and_wheels_survive_a_lost_dialog_release_or_close() {
        let mut pointer = DialogPointer::default();
        pointer.begin_pump(Some(HWND_MESSAGE));
        assert_eq!(pointer.filter(1, true), (0, true));
        assert_eq!(pointer.filter(1, false), (1, false));
        assert_eq!(pointer.filter(2, false), (2, false));
        let wheel = RI_MOUSE_WHEEL as u16;
        assert_eq!(pointer.filter(wheel, false), (wheel, false));
        assert_eq!(pointer.filter(1, true), (0, true));
        pointer.begin_pump(None);
        assert_eq!(pointer.filter(0, false), (0, false));
    }
}
