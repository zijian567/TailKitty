//! Full Windows Native Desktop Runtime for TailKitty v2 (M4 Round 2 — P1-07..P1-12, P2-05, P2-07, P2-08):
//! - PerMonitorV2 DPI + single Win32 message loop with `IsDialogMessageW` keyboard traversal
//! - Real display refresh rate (`query_windows_display_refresh_hz`), bounded `<= 0.05s` DeepSleep substeps
//! - Separate `system_asleep` / `display_off` / `screen_locked` suspension reasons + immediate lock epoch bump
//! - Display & `DisplayEpoch` resolution BEFORE applying destination pointer input
//! - Per-packet `WM_INPUT` timestamps + 12-logical-px desktop left-button drag (`start_grab`/`update_grab_target`)
//! - Dynamic `ripple_bufs` & `remote_hit_buf` sizing on live `settings.size` changes (`P1-09`)
//! - Production partial dirty `SubmissionPlan::PartialDirty` (`ULWIndirect`, `P2-07`) + unconditional
//!   `release_idle_buffers()` on Stopped (`P1-08`) + cursor resync on resume (`P2-08`)

use crate::hotkeys::{HotkeyAction, HotkeyController};
use crate::instance::SingleInstanceGuard;
use crate::prefs_shared::{PrefsEvent, SoundPreview};
use crate::prefs_windows::WinPrefsWindow;
use crate::scheduler::{FrameScheduler, FrameTier, SchedulerInput};
use crate::settings_store::{load_settings, save_settings};
use crate::timeline::{
    append_resume_cursor_sync, apply_sequenced_control_actions, reconcile_runtime_lifecycle_tick,
    resolve_authoritative_dest_cursor, resolve_initial_lock_state,
    resolve_reset_anchor_on_cursor_probe, should_fire_post_reset_meow, ControlActionKind,
    PointerInputKind, RuntimeLifecycleFlags, StampedControlAction, TimelineStepper,
    TimestampedPointerEvent,
};
use crate::tray::TrayController;
use paw_audio::AudioEngine;
use paw_core::controller::PetController;
use paw_core::species::RENDER_SCALE;
use paw_core::types::PetSettings;
use paw_core::{
    DisplayEpoch, LogicalRect, PhysicalDirtyRect, SubmissionPlan, SurfaceLayerRole,
};
use paw_platform::windows::{
    drain_lifecycle_state, drain_raw_input_events_with_overflow, enable_per_monitor_v2_dpi,
    enumerate_windows_displays, init_windows_monotonic_clock, is_primary_mouse_button_down,
    next_windows_capture_seq, pump_windows_messages_with_dialog, query_windows_display_refresh_hz,
    query_windows_session_lock_state, windows_monotonic_ms, windows_observation_clock_ms,
    MonitorOrigin, WinLayeredOverlayWindow, WindowsBroadcastCoordinator, WindowsRawInputSink,
};
use paw_platform::{DesktopDisplayInfo, NativeOverlayWindow, PresentOutcome};
use paw_render::layout::{BgSlotPlan, OverlayLayoutEngine, MAX_BG_FX_SLOTS};
use paw_render::sticker::{
    click_ripple_max_bounds, render_click_ripples, render_paw_impact_ticks_in_window,
    render_target_ripple, RenderPetOptions, StickerRenderer,
};
use paw_render::CpuFrameBuffer;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_LEFT_BUTTON_UP,
    RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_UP, RI_MOUSE_RIGHT_BUTTON_DOWN,
    RI_MOUSE_RIGHT_BUTTON_UP, RI_MOUSE_WHEEL,
};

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

fn find_monitor_for_physical_pt(
    displays: &[(DesktopDisplayInfo, MonitorOrigin)],
    px: i32,
    py: i32,
) -> (DesktopDisplayInfo, MonitorOrigin) {
    for &(d, origin) in displays {
        let rx0 = d.key.physical_x;
        let ry0 = d.key.physical_y;
        let rx1 = rx0 + (d.key.physical_w as i32);
        let ry1 = ry0 + (d.key.physical_h as i32);
        if px >= rx0 && px < rx1 && py >= ry0 && py < ry1 {
            return (d, origin);
        }
    }
    displays[0]
}

fn physical_to_logical(px: i32, py: i32, origin: MonitorOrigin) -> (f64, f64) {
    let lx = origin.logical_x + ((px - origin.physical_x) as f64) / origin.scale.max(0.5);
    let ly = origin.logical_y + ((py - origin.physical_y) as f64) / origin.scale.max(0.5);
    (lx, ly)
}

pub fn run_windows_desktop_app(open_prefs_on_start: bool) -> Result<(), String> {
    init_windows_monotonic_clock();
    enable_per_monitor_v2_dpi()?;
    let _instance_lock = SingleInstanceGuard::acquire_default().map_err(|e| format!("{e}"))?;
    let _raw_sink = WindowsRawInputSink::new()?;
    let _broadcast = WindowsBroadcastCoordinator::new()?;

    let mut settings = load_settings();
    let mut tray = TrayController::new(&settings)?;
    let hotkeys = HotkeyController::new()?;
    let mut audio = AudioEngine::new(settings.sound_enabled, settings.volume);
    audio.apply_settings(&settings);

    let mut displays = enumerate_windows_displays()?;
    let mut pt = POINT::default();
    let init_cursor_ok = unsafe { GetCursorPos(&mut pt).is_ok() };
    let (mut cur_disp, mut cur_origin, init_x, init_y, mut pending_cursor_reanchor) =
        if init_cursor_ok {
            let (d, o) = find_monitor_for_physical_pt(&displays, pt.x, pt.y);
            let (lx, ly) = physical_to_logical(pt.x, pt.y, o);
            (d, o, lx, ly, false)
        } else {
            // Startup GetCursorPos failed: anchor cleanly to primary display center & flag pending reanchor!
            let (d, o) = displays[0];
            let cx = d.logical_bounds.x + d.logical_bounds.width * 0.5;
            let cy = d.logical_bounds.y + d.logical_bounds.height * 0.5;
            (d, o, cx, cy, true)
        };
    let mut display_hz = query_windows_display_refresh_hz(Some(&cur_origin.device_name));
    let mut scale = cur_origin.scale;

    let mut ctrl = PetController::new(init_x, init_y, 0x5041_5732);
    ctrl.update_settings(settings.clone());
    let mut renderer = StickerRenderer::new();
    let mut layout = OverlayLayoutEngine::new_with_render_scale(
        init_x,
        init_y,
        192,
        settings.size * RENDER_SCALE,
    );
    let (ripple_w, ripple_h) = layout.ripple_surface_size();
    let (remote_hit_w, remote_hit_h) = layout.remote_hit_surface_size();

    let mut epoch = DisplayEpoch(1);
    let mut pet_buf = CpuFrameBuffer::new(192, 192, scale);
    renderer.preallocate_masks(pet_buf.physical_width(), pet_buf.physical_height());
    let mut pet_win = WinLayeredOverlayWindow::new(
        SurfaceLayerRole::PetBody,
        layout.current_pet_rect(),
        cur_origin,
    )?;

    let mut target_buf = CpuFrameBuffer::new(28, 28, scale);
    let mut ripple_bufs = [
        CpuFrameBuffer::new(ripple_w, ripple_h, scale),
        CpuFrameBuffer::new(ripple_w, ripple_h, scale),
    ];
    let mut bg_wins = [
        WinLayeredOverlayWindow::new(
            SurfaceLayerRole::WorldFxBackground,
            LogicalRect::centered(init_x, init_y, 28.0, 28.0),
            cur_origin,
        )?,
        WinLayeredOverlayWindow::new(
            SurfaceLayerRole::WorldFxBackground,
            LogicalRect::centered(init_x, init_y, ripple_w as f64, ripple_h as f64),
            cur_origin,
        )?,
    ];
    let mut bg_target_alpha_bits: [Option<u64>; MAX_BG_FX_SLOTS] = [None; MAX_BG_FX_SLOTS];
    for w in &mut bg_wins {
        w.set_visible(false);
        w.release_idle_buffers();
    }

    let mut remote_hit_buf = CpuFrameBuffer::new(remote_hit_w, remote_hit_h, scale);
    let mut remote_hit_win = WinLayeredOverlayWindow::new(
        SurfaceLayerRole::WorldHitForeground,
        LogicalRect::centered(init_x, init_y, remote_hit_w as f64, remote_hit_h as f64),
        cur_origin,
    )?;
    remote_hit_win.set_visible(false);
    remote_hit_win.release_idle_buffers();

    let audio = Rc::new(RefCell::new(audio));
    let preview_suspended = Rc::new(Cell::new(false));
    let open_preferences = |settings: &PetSettings| {
        let mut window = WinPrefsWindow::open(settings)?;
        let audio = Rc::clone(&audio);
        let suspended = Rc::clone(&preview_suspended);
        window.set_sound_preview(SoundPreview::new(move |settings, event| {
            if !suspended.get() {
                if let Ok(mut engine) = audio.try_borrow_mut() {
                    engine.apply_settings(settings);
                    if let Some(event) = event {
                        engine.preview(event);
                    }
                }
            }
        }));
        Ok::<_, String>(window)
    };
    let mut prefs_win: Option<WinPrefsWindow> = if open_prefs_on_start {
        open_preferences(&settings).ok()
    } else {
        None
    };

    let mut sched = FrameScheduler::new(display_hz);
    // P1-R11-02 & P1-R12-02: Initialize session lock state from authoritative Windows WTS session
    // status (failing closed when Unavailable!) so locked startup enters Stopped (0 Hz) on tick 0!
    let mut screen_locked = resolve_initial_lock_state(query_windows_session_lock_state());
    if screen_locked {
        pet_win.set_visible(false);
        pet_win.release_idle_buffers();
    }
    let mut session_disconnected = false;
    let mut system_asleep = false;
    let mut display_off = false;
    let mut was_stopped = false;
    let mut buffers_dirty_on_resume = false;
    let mut running = true;
    let start_ms = windows_monotonic_ms();
    ctrl.set_cursor_target(init_x, init_y, start_ms);
    let mut timeline = TimelineStepper::new(start_ms);
    let mut last_tick = Instant::now();
    let mut last_input_at = Instant::now();
    let mut last_cursor = (init_x, init_y);
    let mut prev_pet_dirty: Option<PhysicalDirtyRect> = None;
    let mut prev_pet_rect: Option<LogicalRect> = None;
    let mut prev_pet_pos = (ctrl.x, ctrl.y);
    let mut last_has_speech_bubble = false;
    let mut last_target_dot_alpha_bits: Option<u64> = None;
    let mut next_deadline = Instant::now();

    while running {
        let frame_start = Instant::now();
        let dlg_hwnd = prefs_win.as_ref().map(|p| p.hwnd());
        let _ = pump_windows_messages_with_dialog(dlg_hwnd);

        // 1. Overflow-immune per-channel Broadcast / Power / WTS Session state + authoritative
        // WTS lock reconciliation (`P1-R2-05`, `P1-R5-03`, `P1-R11-02`, `P1-R12-01`, `P1-R12-02`, `P1-R13-01`, `P2-R13-01`)!
        let lc = drain_lifecycle_state();
        let mut lc_flags = RuntimeLifecycleFlags {
            screen_locked,
            session_disconnected,
            system_asleep,
            display_asleep: display_off,
        };
        let lc_out = reconcile_runtime_lifecycle_tick(
            &mut lc_flags,
            lc,
            true,
            query_windows_session_lock_state(),
            None,
            || (windows_observation_clock_ms(), next_windows_capture_seq()),
        );
        screen_locked = lc_flags.screen_locked;
        session_disconnected = lc_flags.session_disconnected;
        system_asleep = lc_flags.system_asleep;
        display_off = lc_flags.display_asleep;
        let mut need_epoch_reset = lc_out.need_epoch_reset;
        let latest_lc_boundary = lc_out.latest_lc_boundary;
        if lc_out.saw_system_wake {
            audio.borrow_mut().notify_device_change();
        }
        let suspended_env = lc_out.suspended_env;
        preview_suspended.set(suspended_env);

        // 2. Tray / Hotkey / Lazy Win32 U2 Preferences events replayed in exact capture-seq order (`P1-R7-03`)!
        let mut merged_controls: Vec<StampedControlAction> = Vec::new();
        merged_controls.extend(tray.poll_actions().into_iter().map(StampedControlAction::from));
        for st_hk in hotkeys.poll_actions() {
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
        if let Some(pw) = prefs_win.as_mut() {
            let dt_p = frame_start.duration_since(last_tick).as_secs_f64().clamp(0.0, 0.1);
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
                prefs_win = None;
            }
        }

        let ctrl_outcome = apply_sequenced_control_actions(&mut settings, merged_controls);
        if ctrl_outcome.quit_req {
            running = false;
        }
        if ctrl_outcome.open_prefs_req {
            if let Some(pw) = &prefs_win {
                pw.focus();
            } else if let Ok(pw) = open_preferences(&settings) {
                prefs_win = Some(pw);
            }
        }
        if ctrl_outcome.settings_dirty {
            settings.sanitize();
            if ctrl.settings.species().id != settings.species().id {
                // The previous partial update belongs to the old coat and silhouette.
                // Clear and submit the whole pet surface on the next visible frame.
                prev_pet_dirty = None;
                prev_pet_rect = None;
            }
            audio.borrow_mut().apply_settings(&settings);
            if let Err(err) = save_settings(&settings) {
                eprintln!("[TailKitty] Failed to save settings: {err}");
            }
            ctrl.update_settings(settings.clone());
            layout.update_render_scale(settings.size * RENDER_SCALE);
            tray.sync_settings(&settings);
            if let Some(pw) = prefs_win.as_mut() {
                pw.sync_external_settings(&settings);
            }
            last_input_at = Instant::now();
        }
        if !running {
            break;
        }

        // 3. Apply resume boundary & silent lifecycle cancellation BEFORE post-resume Meow (`P1-R7-03`, `P2-R8-02`),
        // then resolve monitor & DisplayEpoch adjacent to `GetCursorPos` (`P1-R6-02`, `P1-R8-04`)!
        if ctrl_outcome.saw_pause_transition && !settings.paused {
            if let Some((r_ts, r_seq)) = ctrl_outcome.latest_resume_boundary {
                timeline.record_lifecycle_epoch_boundary(r_ts, Some(r_seq));
            }
            ctrl.cancel_all_transient_interactions_silent();
            layout.reset_transient_effects();
        }
        let mut cursor_phys = POINT::default();
        let cursor_ok = unsafe { GetCursorPos(&mut cursor_phys).is_ok() };
        // P1-R8-04 & P2-R10-01: Sample mapped display-observation clock (ordinary `recent` ring,
        // NEVER evicting `pinned` or `active_boundary_pin`) & capture seq IMMEDIATELY adjacent to GetCursorPos!
        let cursor_obs_ms = windows_observation_clock_ms();
        let cursor_obs_seq = next_windows_capture_seq();
        let now_ms = windows_monotonic_ms().max(cursor_obs_ms);
        if cursor_ok {
            let (next_disp, _) = find_monitor_for_physical_pt(&displays, cursor_phys.x, cursor_phys.y);
            if next_disp.key != cur_disp.key || pending_cursor_reanchor {
                need_epoch_reset = true;
            }
        }
        if need_epoch_reset {
            if let Ok(next_list) = enumerate_windows_displays() {
                displays = next_list;
            }
            let acquired = if cursor_ok {
                let (nd, no) = find_monitor_for_physical_pt(&displays, cursor_phys.x, cursor_phys.y);
                let pt = physical_to_logical(cursor_phys.x, cursor_phys.y, no);
                cur_origin = no;
                Some((nd.key, pt))
            } else {
                if let Some((matched_d, matched_o)) = displays
                    .iter()
                    .find(|(d, _)| d.key.monitor_id == cur_disp.key.monitor_id)
                {
                    cur_disp = *matched_d;
                    cur_origin = *matched_o;
                }
                None
            };
            let (resolved_key, resolved_pt, next_pending) =
                resolve_reset_anchor_on_cursor_probe(acquired, cur_disp.key, last_cursor);
            if let Some((matched_d, matched_o)) = displays
                .iter()
                .find(|(d, _)| d.key == resolved_key)
            {
                cur_disp = *matched_d;
                cur_origin = *matched_o;
            }
            last_cursor = resolved_pt;
            pending_cursor_reanchor = next_pending;
            display_hz = query_windows_display_refresh_hz(Some(&cur_origin.device_name));
            scale = cur_origin.scale;
            if let Some((lc_ts, lc_seq)) = latest_lc_boundary {
                // External OS lifecycle transition (sleep/lock/reconfig): exact notification timestamp & seq!
                timeline.record_lifecycle_epoch_boundary(lc_ts, lc_seq);
                timeline.resync_clock(now_ms.max(lc_ts));
            } else {
                timeline.reset_drag();
            }

            epoch = epoch.next();
            ctrl.reset_for_monitor_change(last_cursor.0, last_cursor.1, Some(epoch.0));
            layout.reset_transient_effects();
            prev_pet_dirty = None;
            prev_pet_rect = None;
            bg_target_alpha_bits = [None; MAX_BG_FX_SLOTS];

            pet_win.set_monitor_origin(cur_origin);
            pet_win.set_display_epoch(epoch);
            pet_win.release_idle_buffers();
            for w in &mut bg_wins {
                w.set_monitor_origin(cur_origin);
                w.set_display_epoch(epoch);
                w.release_idle_buffers();
            }
            remote_hit_win.set_monitor_origin(cur_origin);
            remote_hit_win.set_display_epoch(epoch);
            remote_hit_win.release_idle_buffers();
            buffers_dirty_on_resume = true;
        }

        // 4. Collect Raw Input events tagged with originating display key, capture_seq & capture_pos (`P1-R5-01..04`).
        // Never mutate `last_cursor` from raw unfiltered events (`P1-R5-02`)!
        let active_input = !settings.paused && !suspended_env;
        let live_pt_on_cur_display = if cursor_ok {
            let (d, o) = find_monitor_for_physical_pt(&displays, cursor_phys.x, cursor_phys.y);
            if d.key == cur_disp.key {
                Some(physical_to_logical(cursor_phys.x, cursor_phys.y, o))
            } else {
                None
            }
        } else {
            None
        };
        let mut frame_events: Vec<TimestampedPointerEvent> = Vec::new();
        let (raw_events, pointer_overflow) = drain_raw_input_events_with_overflow();
        let overflow_epoch_reset =
            timeline.apply_pointer_queue_overflow(pointer_overflow, now_ms, &mut ctrl);
        for ev in raw_events {
            let (ev_disp_key, lx, ly) = if ev.cursor_pos_valid {
                let (d, o) = find_monitor_for_physical_pt(&displays, ev.cursor_x, ev.cursor_y);
                let (x, y) = physical_to_logical(ev.cursor_x, ev.cursor_y, o);
                (Some(d.key), x, y)
            } else {
                (Some(cur_disp.key), last_cursor.0, last_cursor.1)
            };
            if !active_input {
                timeline.reset_drag();
                continue;
            }
            last_input_at = Instant::now();
            if ev.delta_x != 0 || ev.delta_y != 0 {
                frame_events.push(TimestampedPointerEvent {
                    ts_ms: ev.timestamp_ms,
                    capture_seq: ev.capture_seq,
                    display_key: ev_disp_key,
                    capture_pos: Some((lx, ly)),
                    kind: PointerInputKind::Move { x: lx, y: ly },
                });
            }
            let bf = ev.button_flags as u32;
            if (bf & RI_MOUSE_LEFT_BUTTON_DOWN) != 0 {
                frame_events.push(TimestampedPointerEvent {
                    ts_ms: ev.timestamp_ms,
                    capture_seq: ev.capture_seq,
                    display_key: ev_disp_key,
                    capture_pos: Some((lx, ly)),
                    kind: PointerInputKind::MouseDown { button: 0, x: lx, y: ly },
                });
            }
            if (bf & RI_MOUSE_RIGHT_BUTTON_DOWN) != 0 {
                frame_events.push(TimestampedPointerEvent {
                    ts_ms: ev.timestamp_ms,
                    capture_seq: ev.capture_seq,
                    display_key: ev_disp_key,
                    capture_pos: Some((lx, ly)),
                    kind: PointerInputKind::MouseDown { button: 2, x: lx, y: ly },
                });
            }
            if (bf & RI_MOUSE_MIDDLE_BUTTON_DOWN) != 0 {
                frame_events.push(TimestampedPointerEvent {
                    ts_ms: ev.timestamp_ms,
                    capture_seq: ev.capture_seq,
                    display_key: ev_disp_key,
                    capture_pos: Some((lx, ly)),
                    kind: PointerInputKind::MouseDown { button: 1, x: lx, y: ly },
                });
            }
            if (bf & RI_MOUSE_LEFT_BUTTON_UP) != 0 {
                frame_events.push(TimestampedPointerEvent {
                    ts_ms: ev.timestamp_ms,
                    capture_seq: ev.capture_seq,
                    display_key: ev_disp_key,
                    capture_pos: Some((lx, ly)),
                    kind: PointerInputKind::MouseUp { button: 0 },
                });
            }
            if (bf & (RI_MOUSE_RIGHT_BUTTON_UP | RI_MOUSE_MIDDLE_BUTTON_UP)) != 0 {
                frame_events.push(TimestampedPointerEvent {
                    ts_ms: ev.timestamp_ms,
                    capture_seq: ev.capture_seq,
                    display_key: ev_disp_key,
                    capture_pos: Some((lx, ly)),
                    kind: PointerInputKind::MouseUp { button: 2 },
                });
            }
            if (bf & RI_MOUSE_WHEEL) != 0 && ev.wheel_delta != 0 {
                frame_events.push(TimestampedPointerEvent {
                    ts_ms: ev.timestamp_ms,
                    capture_seq: ev.capture_seq,
                    display_key: ev_disp_key,
                    capture_pos: Some((lx, ly)),
                    kind: PointerInputKind::Scroll {
                        delta_y: -(ev.wheel_delta as f64),
                    },
                });
            }
        }
        // P1-R7-01 & P1-R8-04: Only pass `Some((cursor_obs_ms, cursor_obs_seq))` sampled adjacent to GetCursorPos!
        let confirmed_obs = if cursor_ok {
            Some((cursor_obs_ms, cursor_obs_seq))
        } else {
            None
        };
        let (mut filtered_events, crossed_foreign) =
            timeline.filter_and_advance_epoch(frame_events, cur_disp.key, confirmed_obs);
        let saw_surviving_move = filtered_events.iter().any(|e| {
            matches!(
                e.kind,
                PointerInputKind::Move { .. }
                    | PointerInputKind::MoveReleased { .. }
                    | PointerInputKind::CursorSync { .. }
            )
        });
        if !saw_surviving_move && !paw_platform::windows::dialog_pointer_active() {
            if let Some((lx, ly)) = live_pt_on_cur_display {
                if (lx - last_cursor.0).abs() > 0.25 || (ly - last_cursor.1).abs() > 0.25 {
                    if active_input {
                        last_input_at = Instant::now();
                        let held = is_primary_mouse_button_down();
                        filtered_events.push(TimestampedPointerEvent {
                            ts_ms: now_ms,
                            capture_seq: next_windows_capture_seq(),
                            display_key: Some(cur_disp.key),
                            capture_pos: Some((lx, ly)),
                            kind: if held {
                                PointerInputKind::Move { x: lx, y: ly }
                            } else {
                                PointerInputKind::MoveReleased { x: lx, y: ly }
                            },
                        });
                    }
                }
            }
        }
        last_cursor =
            resolve_authoritative_dest_cursor(&filtered_events, live_pt_on_cur_display, last_cursor);
        if (crossed_foreign || overflow_epoch_reset) && !need_epoch_reset {
            // Rapid A -> B -> A crossing or evicted queue history: reset strictly on A (`last_cursor`)!
            epoch = epoch.next();
            ctrl.reset_for_monitor_change(last_cursor.0, last_cursor.1, Some(epoch.0));
            layout.reset_transient_effects();
            prev_pet_dirty = None;
            prev_pet_rect = None;
            bg_target_alpha_bits = [None; MAX_BG_FX_SLOTS];
            pet_win.set_display_epoch(epoch);
            pet_win.release_idle_buffers();
            for w in &mut bg_wins {
                w.set_display_epoch(epoch);
                w.release_idle_buffers();
            }
            remote_hit_win.set_display_epoch(epoch);
            remote_hit_win.release_idle_buffers();
            buffers_dirty_on_resume = true;
        }

        // P2-R9-01: Execute surviving post-reset Meow AFTER all lifecycle/epoch resets complete
        // so an earlier `Unlock #8` reset never wipes out a later `Resume #11 -> Meow #12`!
        if should_fire_post_reset_meow(
            ctrl_outcome.trigger_meow_seq,
            latest_lc_boundary.and_then(|(_, s)| s),
            settings.paused,
            suspended_env,
        ) {
            ctrl.trigger_meow(true);
            last_input_at = Instant::now();
        }

        // 5. Tiered frame scheduler (active monitor Hz, stationary TargetDot doesn't pin Active, P1-07/P1-R2-06!)
        let dt_wall = frame_start.duration_since(last_tick).as_secs_f64().clamp(1.0 / 360.0, 0.25);
        last_tick = frame_start;
        let pet_speed = (ctrl.x - prev_pet_pos.0).hypot(ctrl.y - prev_pet_pos.1) / dt_wall.max(1e-4);
        prev_pet_pos = (ctrl.x, ctrl.y);

        let cur_dot_bits = ctrl.get_target_ripple().map(|d| d.alpha.to_bits());
        let target_dot_animating = cur_dot_bits != last_target_dot_alpha_bits;
        last_target_dot_alpha_bits = cur_dot_bits;

        let (tier, _hz, entered_stopped) = sched.evaluate(SchedulerInput {
            paused: settings.paused,
            screen_locked: screen_locked || session_disconnected,
            display_asleep: system_asleep || display_off,
            active_clip: ctrl.get_active_clip(),
            has_active_ripples: !ctrl.click_ripples.is_empty(),
            has_speech_bubble: last_has_speech_bubble,
            has_target_dot: target_dot_animating,
            is_grabbing: ctrl.is_grabbing(),
            pet_speed_px_s: pet_speed,
            recent_input_age_sec: last_input_at.elapsed().as_secs_f64(),
            display_refresh_hz: display_hz,
        });

        if entered_stopped {
            was_stopped = true;
            timeline.reset_drag();
            ctrl.cancel_all_transient_interactions_silent();
            layout.reset_transient_effects();
            pet_win.set_visible(false);
            pet_win.release_idle_buffers();
            for w in &mut bg_wins {
                w.set_visible(false);
                w.release_idle_buffers();
            }
            remote_hit_win.set_visible(false);
            remote_hit_win.release_idle_buffers();
            audio.borrow_mut().release_for_suspend();
            bg_target_alpha_bits = [None; MAX_BG_FX_SLOTS];
            prev_pet_dirty = None;
            prev_pet_rect = None;
            buffers_dirty_on_resume = true;
        }

        audio.borrow_mut().poll_lifecycle();
        if tier != FrameTier::Stopped {
            let mut step_events = filtered_events;
            if was_stopped {
                was_stopped = false;
                timeline.resync_clock(now_ms);
                // P2-08 & P1-R11-01: Cursor-target-only resync on resume (never synthesizes drag!)
                append_resume_cursor_sync(
                    &mut step_events,
                    now_ms,
                    next_windows_capture_seq(),
                    cur_disp.key,
                    last_cursor,
                );
            }
            if buffers_dirty_on_resume {
                buffers_dirty_on_resume = false;
                let (rw, rh) = layout.ripple_surface_size();
                let (hw, hh) = layout.remote_hit_surface_size();
                pet_buf.resize_if_needed(layout.current_pet_tier(), layout.current_pet_tier(), scale);
                renderer.preallocate_masks(pet_buf.physical_width(), pet_buf.physical_height());
                target_buf.resize_if_needed(28, 28, scale);
                for b in &mut ripple_bufs {
                    b.resize_if_needed(rw, rh, scale);
                }
                remote_hit_buf.resize_if_needed(hw, hh, scale);
            }

            // P1-R2-01: Single unified chronological timeline + <= 50ms substeps!
            let (pose, mut sound_events) =
                timeline.step_chronological(&mut ctrl, step_events, now_ms, active_input);
            // P1-R9-03: Reconcile physical primary mouse button state (prevents phantom grab on lost Up).
            if active_input {
                sound_events.extend(
                    timeline.reconcile_physical_left_button(is_primary_mouse_button_down(), &mut ctrl),
                );
            }
            for ev in sound_events {
                audio.borrow_mut().trigger(ev);
            }
            let sim_now_ms = timeline.sim_clock_ms();
            last_has_speech_bubble = pose.vfx.speech_bubble.is_some();

            let species = settings.species();
            let render_scale = ctrl.get_effective_scale() * RENDER_SCALE;
            let ground_world_y = ctrl.y;
            let plan = layout.plan_frame(
                &pose,
                ctrl.facing_angle,
                species,
                ctrl.x,
                ground_world_y,
                render_scale,
                settings.size * RENDER_SCALE,
                scale,
                dt_wall,
                true,
                false,
                &ctrl.click_ripples,
                ctrl.get_target_ripple(),
            );

            let pet_resized = pet_buf.resize_if_needed(plan.pet_tier, plan.pet_tier, scale);
            if pet_resized {
                prev_pet_dirty = None;
                prev_pet_rect = None;
                renderer.preallocate_masks(pet_buf.physical_width(), pet_buf.physical_height());
            }
            if let Some(d) = prev_pet_dirty {
                pet_buf.clear_transparent_rect(d);
            } else {
                pet_buf.clear_transparent();
            }
            if plan.local_ripples.count > 0 {
                render_click_ripples(
                    &mut pet_buf,
                    plan.local_ripples.slice(),
                    sim_now_ms,
                    render_scale,
                    plan.pet_rect.x,
                    plan.pet_rect.y,
                );
            }
            let mut opts = RenderPetOptions::new(
                &pose,
                ctrl.facing_angle,
                species,
                ctrl.x - plan.pet_rect.x,
                ground_world_y - plan.pet_rect.y,
                render_scale,
            );
            opts.surface_origin = (plan.pet_rect.x, plan.pet_rect.y);
            opts.render_world_hit_ticks = plan.render_world_hit_local;
            opts.custom_primary_color = settings.custom_primary_color.as_deref();
            opts.custom_eye_color = settings.custom_eye_color.as_deref();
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
            let cur_pet_dirty = logical_bounds_to_dirty_rect(
                dirty_union,
                scale,
                pet_buf.physical_width(),
                pet_buf.physical_height(),
            );
            // P2-07: Use ULWIndirect `PartialDirty` on steady same-size frames!
            let pet_plan = match (pet_resized, prev_pet_rect, prev_pet_dirty, cur_pet_dirty) {
                (false, Some(pr), Some(pd), Some(cd))
                    if (pr.width - plan.pet_rect.width).abs() < 0.25
                        && (pr.height - plan.pet_rect.height).abs() < 0.25 =>
                {
                    SubmissionPlan::PartialDirty(pd.union(cd))
                }
                _ => SubmissionPlan::Full,
            };
            prev_pet_dirty = cur_pet_dirty;
            prev_pet_rect = Some(plan.pet_rect);

            let mut any_fx_visible = false;
            for s in 0..MAX_BG_FX_SLOTS {
                match plan.bg_slots[s] {
                    BgSlotPlan::Idle => {
                        if bg_wins[s].is_visible() || bg_wins[s].telemetry().active_pool_bytes > 0 {
                            bg_wins[s].set_visible(false);
                            bg_wins[s].release_idle_buffers();
                            bg_target_alpha_bits[s] = None;
                        }
                    }
                    BgSlotPlan::ClickRipples(sp) => {
                        bg_target_alpha_bits[s] = None;
                        // P1-09: Always resize effect buffer to planned logical rect after live size changes!
                        ripple_bufs[s].resize_if_needed(
                            sp.rect.width.ceil().max(16.0) as u32,
                            sp.rect.height.ceil().max(16.0) as u32,
                            scale,
                        );
                        ripple_bufs[s].clear_transparent();
                        render_click_ripples(
                            &mut ripple_bufs[s],
                            sp.slice(),
                            sim_now_ms,
                            render_scale,
                            sp.rect.x,
                            sp.rect.y,
                        );
                        let _ = bg_wins[s].present(
                            epoch,
                            sp.rect,
                            scale,
                            SubmissionPlan::Full,
                            Some(&ripple_bufs[s]),
                        )?;
                        any_fx_visible = true;
                    }
                    BgSlotPlan::TargetDot(td) => {
                        let need_draw = bg_target_alpha_bits[s] != Some(td.alpha_bits);
                        if need_draw {
                            target_buf.resize_if_needed(28, 28, scale);
                            target_buf.clear_transparent();
                            render_target_ripple(&mut target_buf, td.local_dot, 0.0, 0.0);
                            let (oc, _) = bg_wins[s].present(
                                epoch,
                                td.rect,
                                scale,
                                SubmissionPlan::Full,
                                Some(&target_buf),
                            )?;
                            if oc == PresentOutcome::Submitted {
                                bg_target_alpha_bits[s] = Some(td.alpha_bits);
                            }
                        } else {
                            let _ = bg_wins[s].present(
                                epoch,
                                td.rect,
                                scale,
                                SubmissionPlan::MoveOnly,
                                None,
                            )?;
                        }
                        any_fx_visible = true;
                    }
                }
            }
            let _ = pet_win.present(epoch, plan.pet_rect, scale, pet_plan, Some(&pet_buf))?;
            if let Some(rh) = plan.remote_hit {
                // P1-09: Resize remote hit buffer dynamically when settings.size grows!
                remote_hit_buf.resize_if_needed(
                    rh.rect.width.ceil().max(16.0) as u32,
                    rh.rect.height.ceil().max(16.0) as u32,
                    scale,
                );
                remote_hit_buf.clear_transparent();
                render_paw_impact_ticks_in_window(
                    &mut remote_hit_buf,
                    rh.world_pt,
                    rh.progress,
                    render_scale,
                    (rh.rect.x, rh.rect.y),
                    ctrl.facing_angle,
                );
                let _ = remote_hit_win.present(
                    epoch,
                    rh.rect,
                    scale,
                    SubmissionPlan::Full,
                    Some(&remote_hit_buf),
                )?;
                any_fx_visible = true;
            } else if remote_hit_win.is_visible() || remote_hit_win.telemetry().active_pool_bytes > 0 {
                remote_hit_win.set_visible(false);
                remote_hit_win.release_idle_buffers();
            }

            if any_fx_visible {
                WinLayeredOverlayWindow::order_layer_stack_noactivate(&[
                    &bg_wins[0],
                    &bg_wins[1],
                    &pet_win,
                    &remote_hit_win,
                ]);
            }
        }

        match sched.frame_interval() {
            Some(interval) => {
                next_deadline += interval;
                let now = Instant::now();
                if next_deadline > now {
                    std::thread::sleep(next_deadline - now);
                } else if now.duration_since(next_deadline) > interval * 2 {
                    next_deadline = now;
                }
            }
            None => {
                std::thread::sleep(Duration::from_millis(80));
                next_deadline = Instant::now();
            }
        }
    }

    drop(prefs_win);
    Ok(())
}
