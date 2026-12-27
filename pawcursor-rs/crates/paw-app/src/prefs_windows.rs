//! Windows Native U2 Preferences Window (M4 Round 2 — P0-01 & P1-12 fully hardened):
//! - **P0-01 (Zero reentrant aliasing UB)**: Stores `Rc<RefCell<WinPrefsInner>>` via `Rc::into_raw`
//!   in `GWLP_USERDATA` with checked `SetWindowLongPtrW`. EVERY Win32 API call capable of
//!   synchronously reentering `prefs_wnd_proc` (`SetWindowTextW`, `BeginPaint`, `EndPaint`,
//!   `MoveWindow`, `SendMessageW`, `DestroyWindow`, `SetWindowPos`, `InvalidateRect`) executes
//!   STRICTLY OUTSIDE any `RefCell` borrow! `WM_NCDESTROY` is the single authoritative teardown.
//! - **P1-12 (Full RFC F4 U2 contract)**:
//!   - Embedded Common Controls v6 + PerMonitorV2 manifest (`build.rs` + `pawcursor.manifest`)
//!   - Full dynamic `WM_DPICHANGED` layout + DPI-scaled `HFONT` reflow across ALL controls & labels
//!   - `tiny-skia` rendered 3-tone swatch `HBITMAP`s (`BS_BITMAP` + `BM_SETIMAGE`) WITH full
//!     bilingual accessible control names (`SetWindowTextW`) & keyboard `WS_TABSTOP` + `IsDialogMessageW`
//!   - Complete ZH/EN bilingual localization of window title, ALL labels, buttons, checkboxes,
//!     swatches, AND `COMBOBOX` 7-species items
//!   - Opaque `GetSysColor(COLOR_WINDOW)` compositing of premultiplied `tiny-skia` preview pixels
//!     before `StretchDIBits(SRCCOPY)` (zero alpha edge artifacts)
//!   - ZERO undocumented `UxTheme` APIs.

use crate::prefs_shared::{
    apply_prefs_delta, compute_fitted_swatch_bitmap_px, compute_workarea_window_fit,
    render_prefs_pet_preview, render_swatch_tile, species_index_for, PrefsDelta, PrefsEvent,
    StampedPrefsEvent, WorkAreaFit, COAT_SWATCHES, PREFS_HEIGHT_LOGICAL, PREFS_WIDTH_LOGICAL,
    PREVIEW_SIZE_LOGICAL, SPECIES_UI_LIST, SWATCH_SIZE_LOGICAL,
};
use paw_core::types::PetSettings;
use paw_render::sticker::StickerRenderer;
use paw_render::CpuFrameBuffer;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::rc::Rc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    GetLastError, SetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateDIBSection, CreateFontW, DeleteObject, EndPaint, GetMonitorInfoW,
    GetSysColor, InvalidateRect, MonitorFromRect, MonitorFromWindow, StretchDIBits, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, COLOR_WINDOW,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, FF_DONTCARE, FW_NORMAL, HBITMAP, HFONT,
    HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_BAR_CLASSES, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
    TBM_SETPOS, TBM_SETRANGE, TRACKBAR_CLASSW,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, MoveWindow, RegisterClassW,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    SystemParametersInfoW, BM_GETCHECK, BM_SETCHECK, BM_SETIMAGE, BN_CLICKED, BS_AUTOCHECKBOX,
    BS_BITMAP, BS_PUSHBUTTON, CBN_SELCHANGE, CB_ADDSTRING, CB_GETCURSEL, CB_RESETCONTENT,
    CB_SETCURSEL, CBS_DROPDOWNLIST, GWLP_USERDATA, HMENU, IMAGE_BITMAP, NONCLIENTMETRICSW,
    SPI_GETNONCLIENTMETRICS, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOW, WINDOW_STYLE,
    WM_CLOSE, WM_COMMAND, WM_DPICHANGED, WM_HSCROLL, WM_NCDESTROY, WM_PAINT, WM_SETFONT, WM_USER,
    WNDCLASSW, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

const TBM_GETPOS: u32 = WM_USER;

const ID_SPECIES: isize = 1001;
const ID_SIZE: isize = 1002;
const ID_SOUND_CHECK: isize = 1003;
const ID_VOLUME: isize = 1004;
const ID_PAUSED_CHECK: isize = 1005;
const ID_SPEED: isize = 1006;
const ID_DIST: isize = 1007;
const ID_SLEEP: isize = 1008;
const ID_DOT_CHECK: isize = 1009;
const ID_LANG_BTN: isize = 1010;
const ID_MEOW_BTN: isize = 1011;
const ID_RESET_BTN: isize = 1012;
const ID_SWATCH_BASE: isize = 1100;

/// Queries Windows accessibility message-font scale factor, exact DPI-aware non-client frame
/// chrome (`AdjustWindowRectExForDpi`), and the destination monitor's actual work area (`rcWork`
/// via `MonitorFromRect` / `MonitorFromWindow` + `GetMonitorInfoW`, falling back to `SPI_GETWORKAREA`),
/// returning `(WorkAreaFit, work_area_rect)` (`P2-R2-03`, `P2-R5-01`).
fn query_windows_workarea_fit(
    dpi: u32,
    hwnd: Option<HWND>,
    anchor_rect: Option<RECT>,
) -> (WorkAreaFit, RECT) {
    let mut requested = 1.0f64;
    let mut wa = RECT {
        left: 0,
        top: 0,
        right: 1280,
        bottom: 720,
    };
    let mut chrome_w = 16.0f64;
    let mut chrome_h = 40.0f64;
    let safe_dpi = dpi.max(96);
    unsafe {
        let mut ncm = NONCLIENTMETRICSW {
            cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        if SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            ncm.cbSize,
            Some(&mut ncm as *mut NONCLIENTMETRICSW as *mut c_void),
            Default::default(),
        )
        .is_ok()
        {
            let h = ncm.lfMessageFont.lfHeight.unsigned_abs() as f64;
            if h >= 8.0 && h <= 64.0 {
                requested = (h / 12.0).clamp(1.0, 2.0);
            }
        }
        let mut got_monitor_work = false;
        let hmon = if let Some(r) = anchor_rect {
            MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST)
        } else if let Some(h) = hwnd.filter(|h| !h.is_invalid()) {
            MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST)
        } else {
            Default::default()
        };
        if !hmon.is_invalid() {
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                wa = mi.rcWork;
                got_monitor_work = true;
            }
        }
        if !got_monitor_work {
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut wa as *mut RECT as *mut c_void),
                Default::default(),
            );
        }
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 400,
            bottom: 400,
        };
        if AdjustWindowRectExForDpi(
            &mut rc,
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            false,
            Default::default(),
            safe_dpi,
        )
        .is_ok()
        {
            chrome_w = ((rc.right - rc.left) - 400).max(0) as f64;
            chrome_h = ((rc.bottom - rc.top) - 400).max(0) as f64;
        }
    }
    let scale = (safe_dpi as f64) / 96.0;
    let fit = compute_workarea_window_fit(
        requested,
        scale,
        wa.left as f64,
        wa.top as f64,
        (wa.right - wa.left) as f64,
        (wa.bottom - wa.top) as f64,
        chrome_w,
        chrome_h,
    );
    (fit, wa)
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[derive(Clone, Copy)]
struct LogicalChild {
    hwnd: HWND,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

struct WinPrefsInner {
    settings: PetSettings,
    events: VecDeque<StampedPrefsEvent>,
    closed: bool,
    dpi: u32,
    last_fit: WorkAreaFit,
    preview_buf: CpuFrameBuffer,
    preview_bgra_opaque: Vec<u8>,
    swatch_buf: CpuFrameBuffer,
    swatch_bitmaps: [HBITMAP; COAT_SWATCHES.len()],
    font: HFONT,
    renderer: StickerRenderer,
    preview_phase: f64,

    // All control & label handles for complete localization & DPI reflow!
    lbl_species: HWND,
    ctrl_species: HWND,
    lbl_swatch: HWND,
    ctrl_swatches: [HWND; COAT_SWATCHES.len()],
    lbl_size: HWND,
    ctrl_size: HWND,
    ctrl_sound: HWND,
    ctrl_meow: HWND,
    lbl_volume: HWND,
    ctrl_volume: HWND,
    ctrl_paused: HWND,
    lbl_behavior: HWND,
    lbl_speed: HWND,
    ctrl_speed: HWND,
    lbl_dist: HWND,
    ctrl_dist: HWND,
    lbl_sleep: HWND,
    ctrl_sleep: HWND,
    ctrl_dot: HWND,
    ctrl_lang: HWND,
    ctrl_reset: HWND,
    layout_items: Vec<LogicalChild>,
}

impl WinPrefsInner {
    fn destroy_gdi_resources(&mut self) {
        unsafe {
            if !self.font.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.font.0));
                self.font = HFONT::default();
            }
            for bmp in &mut self.swatch_bitmaps {
                if !bmp.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(bmp.0));
                    *bmp = HBITMAP::default();
                }
            }
        }
    }

    /// Composites premultiplied RGBA `tiny-skia` pixels onto opaque system window background
    /// color (`GetSysColor(COLOR_WINDOW)`) in BGRA order for clean `StretchDIBits(SRCCOPY)` (P1-12!).
    fn rerender_preview(&mut self) {
        let scale = ((self.dpi as f64) / 96.0).max(1.0);
        self.preview_buf
            .resize_if_needed(PREVIEW_SIZE_LOGICAL, PREVIEW_SIZE_LOGICAL, scale);
        render_prefs_pet_preview(
            &mut self.renderer,
            &mut self.preview_buf,
            &self.settings,
            self.preview_phase,
        );
        let bg_colorref = unsafe { GetSysColor(COLOR_WINDOW) };
        let bg_r = (bg_colorref & 0xFF) as u32;
        let bg_g = ((bg_colorref >> 8) & 0xFF) as u32;
        let bg_b = ((bg_colorref >> 16) & 0xFF) as u32;

        let rgba = self.preview_buf.pixmap_mut().data();
        self.preview_bgra_opaque.resize(rgba.len(), 255);
        for (src, dst) in rgba
            .chunks_exact(4)
            .zip(self.preview_bgra_opaque.chunks_exact_mut(4))
        {
            let a = src[3] as u32;
            let inv_a = 255 - a;
            // Source is premultiplied RGBA -> out = src + bg * (1 - a)
            dst[0] = (src[2] as u32 + ((bg_b * inv_a + 127) / 255)).min(255) as u8;
            dst[1] = (src[1] as u32 + ((bg_g * inv_a + 127) / 255)).min(255) as u8;
            dst[2] = (src[0] as u32 + ((bg_r * inv_a + 127) / 255)).min(255) as u8;
            dst[3] = 255;
        }
    }

    /// Renders `tiny-skia` 3-tone swatch `HBITMAP`s composited over `COLOR_BTNFACE` (P1-12!).
    /// Returns `(new_pairs, old_bitmaps)` so callers install the new `HBITMAP`s via `BM_SETIMAGE`
    /// BEFORE calling `DeleteObject` on the replaced bitmaps (`P2-R2-01` — zero invalid-handle repaint!).
    fn rebuild_swatch_bitmaps(
        &mut self,
    ) -> (
        [(HWND, HBITMAP); COAT_SWATCHES.len()],
        [HBITMAP; COAT_SWATCHES.len()],
    ) {
        let scale = ((self.dpi as f64) / 96.0).max(1.0);
        // P2-R6-01: Size swatch bitmaps using the fitted work-area scale so high-DPI tight displays
        // (1280x680@200%, 600x1024@200%) never produce bitmaps wider/taller than the fitted swatch button!
        let sw_px = compute_fitted_swatch_bitmap_px(scale, self.last_fit);
        self.swatch_buf.resize_if_needed(sw_px, sw_px, 1.0);
        let bg_cr = unsafe { GetSysColor(COLOR_BTNFACE) };
        let bg_r = (bg_cr & 0xFF) as u32;
        let bg_g = ((bg_cr >> 8) & 0xFF) as u32;
        let bg_b = ((bg_cr >> 16) & 0xFF) as u32;

        let mut pairs = [(HWND::default(), HBITMAP::default()); COAT_SWATCHES.len()];
        let mut old_bitmaps = [HBITMAP::default(); COAT_SWATCHES.len()];
        for (i, preset) in COAT_SWATCHES.iter().enumerate() {
            let selected = self.settings.custom_primary_color.as_deref() == preset.primary
                && self.settings.custom_secondary_color.as_deref() == preset.secondary
                && self.settings.custom_eye_color.as_deref() == preset.eye;
            render_swatch_tile(&mut self.swatch_buf, *preset, selected);
            let pw = self.swatch_buf.physical_width() as i32;
            let ph = self.swatch_buf.physical_height() as i32;
            let rgba = self.swatch_buf.pixmap_mut().data();

            let new_bmp = unsafe {
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: pw,
                        biHeight: -ph,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits: *mut c_void = std::ptr::null_mut();
                match CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                    Ok(hbmp) if !bits.is_null() => {
                        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, rgba.len());
                        for (src, dpx) in rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                            let a = src[3] as u32;
                            let inv_a = 255 - a;
                            dpx[0] = (src[2] as u32 + ((bg_b * inv_a + 127) / 255)).min(255) as u8;
                            dpx[1] = (src[1] as u32 + ((bg_g * inv_a + 127) / 255)).min(255) as u8;
                            dpx[2] = (src[0] as u32 + ((bg_r * inv_a + 127) / 255)).min(255) as u8;
                            dpx[3] = 255;
                        }
                        hbmp
                    }
                    _ => HBITMAP::default(),
                }
            };
            // P2-R2-01: Only replace & schedule deletion of the old swatch bitmap if the new
            // `CreateDIBSection` succeeded; never invalidate/delete an installed handle on failure!
            if !new_bmp.is_invalid() {
                old_bitmaps[i] = std::mem::replace(&mut self.swatch_bitmaps[i], new_bmp);
                pairs[i] = (self.ctrl_swatches[i], self.swatch_bitmaps[i]);
            } else {
                old_bitmaps[i] = HBITMAP::default();
                pairs[i] = (self.ctrl_swatches[i], HBITMAP::default());
            }
        }
        (pairs, old_bitmaps)
    }
}

/// Snapshot of UI updates applied strictly OUTSIDE any `RefCell` borrow so synchronous Win32
/// messages (`WM_SETTEXT`, `WM_SETFONT`, `WM_SIZE`) can NEVER alias `WinPrefsInner` (P0-01!).
struct UiSyncPlan {
    title: String,
    texts: Vec<(HWND, String)>,
    species_items: Vec<String>,
    species_ctrl: HWND,
    species_idx: usize,
    swatches: [(HWND, HBITMAP); COAT_SWATCHES.len()],
    old_swatch_bitmaps: [HBITMAP; COAT_SWATCHES.len()],
    checks: [(HWND, bool); 3],
    tracks: [(HWND, isize); 5],
}

fn build_ui_sync_plan(st: &mut WinPrefsInner) -> UiSyncPlan {
    let (swatches, old_swatch_bitmaps) = st.rebuild_swatch_bitmaps();
    let s = &st.settings;
    let zh = s.language == "zh";
    let title = if zh {
        "PawCursor 偏好设置".to_string()
    } else {
        "PawCursor Preferences".to_string()
    };
    let mut texts = vec![
        (st.lbl_species, if zh { "① 选择宠物物种" } else { "1. Pet Species" }.to_string()),
        (st.lbl_swatch, if zh { "② 毛色与眼色色板" } else { "2. Coat & Eye Swatches" }.to_string()),
        (
            st.lbl_size,
            if zh {
                format!("③ 体型大小：{:.2}x", s.size)
            } else {
                format!("3. Pet Size: {:.2}x", s.size)
            },
        ),
        (st.ctrl_sound, if zh { "④ 开启离线音效" } else { "4. Enable Offline Sound" }.to_string()),
        (st.ctrl_meow, if zh { "试听叫声" } else { "Test Meow" }.to_string()),
        (
            st.lbl_volume,
            if zh {
                format!("音量：{}%", (s.volume * 100.0).round() as u32)
            } else {
                format!("Volume: {}%", (s.volume * 100.0).round() as u32)
            },
        ),
        (
            st.ctrl_paused,
            if zh {
                "⑤ 暂停桌面宠物（0 Hz 休眠）"
            } else {
                "5. Pause Desktop Pet (0 Hz)"
            }
            .to_string(),
        ),
        (st.lbl_behavior, if zh { "⑥ 行为微调" } else { "6. Behavior Tuning" }.to_string()),
        (
            st.lbl_speed,
            if zh {
                format!("跟随速度：{:.2}x", s.follow_speed)
            } else {
                format!("Follow Speed: {:.2}x", s.follow_speed)
            },
        ),
        (
            st.lbl_dist,
            if zh {
                format!("跟随距离：{:.0} px", s.follow_distance)
            } else {
                format!("Follow Distance: {:.0} px", s.follow_distance)
            },
        ),
        (
            st.lbl_sleep,
            if zh {
                format!("静置入睡：{:.1} 秒", s.idle_sleep_seconds)
            } else {
                format!("Idle Sleep: {:.1} s", s.idle_sleep_seconds)
            },
        ),
        (
            st.ctrl_dot,
            if zh { "显示指针目标环" } else { "Show Pointer Target Dot" }.to_string(),
        ),
        (st.ctrl_lang, if zh { "EN" } else { "中文" }.to_string()),
        (st.ctrl_reset, if zh { "恢复默认" } else { "Reset Defaults" }.to_string()),
    ];
    // Full accessible names on every swatch button (read by Windows Narrator / UIA, P1-12!)
    for (i, preset) in COAT_SWATCHES.iter().enumerate() {
        texts.push((
            st.ctrl_swatches[i],
            if zh { preset.name_zh } else { preset.name_en }.to_string(),
        ));
    }
    let species_items: Vec<String> = SPECIES_UI_LIST
        .iter()
        .map(|(_, en, z)| if zh { (*z).to_string() } else { (*en).to_string() })
        .collect();

    UiSyncPlan {
        title,
        texts,
        species_items,
        species_ctrl: st.ctrl_species,
        species_idx: species_index_for(&s.species_id),
        swatches,
        old_swatch_bitmaps,
        checks: [
            (st.ctrl_sound, s.sound_enabled),
            (st.ctrl_paused, s.paused),
            (st.ctrl_dot, s.show_pointer_dot),
        ],
        tracks: [
            (st.ctrl_size, (s.size * 100.0).round() as isize),
            (st.ctrl_volume, (s.volume * 100.0).round() as isize),
            (st.ctrl_speed, (s.follow_speed * 100.0).round() as isize),
            (st.ctrl_dist, s.follow_distance.round() as isize),
            (st.ctrl_sleep, (s.idle_sleep_seconds * 10.0).round() as isize),
        ],
    }
}

/// Applies `UiSyncPlan` via Win32 APIs strictly OUTSIDE any `RefCell` borrow (zero aliasing UB!).
fn apply_ui_sync_plan(hwnd: HWND, plan: &UiSyncPlan) {
    unsafe {
        let title_w = to_wide(&plan.title);
        let _ = SetWindowTextW(hwnd, PCWSTR(title_w.as_ptr()));
        for (h, txt) in &plan.texts {
            let tw = to_wide(txt);
            let _ = SetWindowTextW(*h, PCWSTR(tw.as_ptr()));
        }
        let _ = SendMessageW(plan.species_ctrl, CB_RESETCONTENT, Some(WPARAM(0)), Some(LPARAM(0)));
        for item in &plan.species_items {
            let iw = to_wide(item);
            let _ = SendMessageW(
                plan.species_ctrl,
                CB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(iw.as_ptr() as isize)),
            );
        }
        let _ = SendMessageW(
            plan.species_ctrl,
            CB_SETCURSEL,
            Some(WPARAM(plan.species_idx)),
            Some(LPARAM(0)),
        );
        for &(sh, bmp) in &plan.swatches {
            if !bmp.is_invalid() {
                let _ = SendMessageW(
                    sh,
                    BM_SETIMAGE,
                    Some(WPARAM(IMAGE_BITMAP.0 as usize)),
                    Some(LPARAM(bmp.0 as isize)),
                );
            }
        }
        // P2-R2-01: Delete replaced swatch HBITMAPs strictly AFTER BM_SETIMAGE installs replacements!
        for &old_bmp in &plan.old_swatch_bitmaps {
            if !old_bmp.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(old_bmp.0));
            }
        }
        for &(ch, checked) in &plan.checks {
            let _ = SendMessageW(
                ch,
                BM_SETCHECK,
                Some(WPARAM(usize::from(checked))),
                Some(LPARAM(0)),
            );
        }
        for &(th, pos) in &plan.tracks {
            let _ = SendMessageW(th, TBM_SETPOS, Some(WPARAM(1)), Some(LPARAM(pos)));
        }
    }
}

/// Reflows ALL child controls & DPI+accessibility-scaled `HFONT` strictly OUTSIDE any `RefCell` borrow (P1-12, P2-R2-03!).
fn relayout_for_dpi(
    state_rc: &Rc<RefCell<WinPrefsInner>>,
    hwnd: HWND,
    dpi: u32,
    anchor_rect: Option<RECT>,
) {
    let scale = ((dpi.max(96) as f64) / 96.0).max(1.0);
    let (fit, _wa) = query_windows_workarea_fit(dpi, Some(hwnd), anchor_rect);
    let text_scale = fit.text_scale;
    let horiz_scale = fit.horiz_scale;
    let font_height = -((14.0 * scale * text_scale).round() as i32);
    let face_w = to_wide("Segoe UI");
    let new_font = unsafe {
        CreateFontW(
            font_height,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face_w.as_ptr()),
        )
    };

    // Preserve installed HFONT if CreateFontW fails (same ownership rule as swatches!)
    let (items, old_font, swatches, old_swatches) = {
        let mut st = state_rc.borrow_mut();
        st.dpi = dpi.max(96);
        st.last_fit = fit;
        let prev = if !new_font.is_invalid() {
            std::mem::replace(&mut st.font, new_font)
        } else {
            HFONT::default()
        };
        st.rerender_preview();
        let (sw, old_sw) = st.rebuild_swatch_bitmaps();
        (st.layout_items.clone(), prev, sw, old_sw)
    };

    unsafe {
        for item in &items {
            let _ = MoveWindow(
                item.hwnd,
                (item.x * scale * horiz_scale).round() as i32,
                (item.y * scale * text_scale).round() as i32,
                (item.w * scale * horiz_scale).round() as i32,
                (item.h * scale * text_scale).round() as i32,
                true,
            );
            if !new_font.is_invalid() {
                let _ = SendMessageW(
                    item.hwnd,
                    WM_SETFONT,
                    Some(WPARAM(new_font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
        for &(sh, bmp) in &swatches {
            if !bmp.is_invalid() {
                let _ = SendMessageW(
                    sh,
                    BM_SETIMAGE,
                    Some(WPARAM(IMAGE_BITMAP.0 as usize)),
                    Some(LPARAM(bmp.0 as isize)),
                );
            }
        }
        for &old_bmp in &old_swatches {
            if !old_bmp.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(old_bmp.0));
            }
        }
        if !old_font.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(old_font.0));
        }
    }
}

unsafe extern "system" fn prefs_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<WinPrefsInner>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    if msg == WM_NCDESTROY {
        // Authoritative destruction notification (P0-01): detach pointer, free GDI resources,
        // mark closed, and reclaim the Rc owned by GWLP_USERDATA!
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let state_rc = Rc::from_raw(ptr);
        {
            let mut st = state_rc.borrow_mut();
            st.destroy_gdi_resources();
            if !st.closed {
                st.closed = true;
                st.events.push_back(StampedPrefsEvent::now(PrefsEvent::Closed));
            }
        }
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    // Hold a temporary strong Rc clone across message processing; borrow ONLY inside tight scopes!
    Rc::increment_strong_count(ptr);
    let state_rc = Rc::from_raw(ptr);

    match msg {
        WM_CLOSE => {
            // Do NOT set closed=true until WM_NCDESTROY actually runs (P0-01)!
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            let new_dpi = ((wparam.0 & 0xFFFF) as u32).max(96);
            let suggested = *(lparam.0 as *const RECT);
            let (fit, dest_wa) = query_windows_workarea_fit(new_dpi, Some(hwnd), Some(suggested));
            let w = fit.outer_w.round() as i32;
            let h = fit.outer_h.round() as i32;
            let clamped_x = suggested
                .left
                .clamp(dest_wa.left, (dest_wa.right - w).max(dest_wa.left));
            let clamped_y = suggested
                .top
                .clamp(dest_wa.top, (dest_wa.bottom - h).max(dest_wa.top));
            let _ = SetWindowPos(
                hwnd,
                None,
                clamped_x,
                clamped_y,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            relayout_for_dpi(&state_rc, hwnd, new_dpi, Some(suggested));
            let _ = InvalidateRect(Some(hwnd), None, true);
            return LRESULT(0);
        }
        WM_PAINT => {
            // Snapshot preview metadata & pixels BEFORE BeginPaint so synchronous WM_ERASEBKGND
            // can NEVER conflict with an open RefCell borrow (P0-01!)
            let (dpi, pw, ph, pixels_copy) = {
                let st = state_rc.borrow();
                (
                    st.dpi,
                    st.preview_buf.physical_width() as i32,
                    st.preview_buf.physical_height() as i32,
                    st.preview_bgra_opaque.clone(),
                )
            };
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let scale = ((dpi as f64) / 96.0).max(1.0);
            let (fit, _) = query_windows_workarea_fit(dpi, Some(hwnd), None);
            let dst_x = (18.0 * scale * fit.horiz_scale).round() as i32;
            let dst_y = (18.0 * scale * fit.text_scale).round() as i32;
            let dst_sz = ((PREVIEW_SIZE_LOGICAL as f64) * scale * fit.text_scale.min(fit.horiz_scale))
                .round() as i32;
            if pw > 0 && ph > 0 && pixels_copy.len() == (pw * ph * 4) as usize {
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: pw,
                        biHeight: -ph,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let _ = StretchDIBits(
                    hdc,
                    dst_x,
                    dst_y,
                    dst_sz,
                    dst_sz,
                    0,
                    0,
                    pw,
                    ph,
                    Some(pixels_copy.as_ptr() as *const c_void),
                    &bmi,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
            }
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_HSCROLL => {
            let ctrl = HWND(lparam.0 as *mut c_void);
            // Query trackbar position BEFORE borrowing RefCell!
            let pos = SendMessageW(ctrl, TBM_GETPOS, Some(WPARAM(0)), Some(LPARAM(0))).0;
            let sync_plan = {
                let mut st = state_rc.borrow_mut();
                let delta = if ctrl == st.ctrl_size {
                    Some(PrefsDelta::SetSize((pos as f64) / 100.0))
                } else if ctrl == st.ctrl_volume {
                    Some(PrefsDelta::SetVolume((pos as f64) / 100.0))
                } else if ctrl == st.ctrl_speed {
                    Some(PrefsDelta::SetFollowSpeed((pos as f64) / 100.0))
                } else if ctrl == st.ctrl_dist {
                    Some(PrefsDelta::SetFollowDistance(pos as f64))
                } else if ctrl == st.ctrl_sleep {
                    Some(PrefsDelta::SetIdleSleepSeconds((pos as f64) / 10.0))
                } else {
                    None
                };
                if let Some(d) = delta {
                    apply_prefs_delta(&mut st.settings, d.clone());
                    st.rerender_preview();
                    st.events
                        .push_back(StampedPrefsEvent::now(PrefsEvent::Delta(d)));
                    Some(build_ui_sync_plan(&mut st))
                } else {
                    None
                }
            };
            if let Some(plan) = sync_plan {
                apply_ui_sync_plan(hwnd, &plan);
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let notify_code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            // P2-R2-02: Filter COMBOBOX notifications strictly to CBN_SELCHANGE and button/checkbox
            // notifications to BN_CLICKED so focus/dropdown messages never emit spurious snapshots!
            if id == ID_SPECIES && notify_code != CBN_SELCHANGE {
                return LRESULT(0);
            }
            if id != ID_SPECIES && notify_code != BN_CLICKED {
                return LRESULT(0);
            }
            // Read Win32 control values strictly BEFORE borrowing RefCell!
            let (h_species, h_sound, h_paused, h_dot) = {
                let st = state_rc.borrow();
                (st.ctrl_species, st.ctrl_sound, st.ctrl_paused, st.ctrl_dot)
            };
            let sel_species = if id == ID_SPECIES {
                Some(SendMessageW(h_species, CB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))).0)
            } else {
                None
            };
            let chk_sound = if id == ID_SOUND_CHECK {
                Some(SendMessageW(h_sound, BM_GETCHECK, Some(WPARAM(0)), Some(LPARAM(0))).0 != 0)
            } else {
                None
            };
            let chk_paused = if id == ID_PAUSED_CHECK {
                Some(SendMessageW(h_paused, BM_GETCHECK, Some(WPARAM(0)), Some(LPARAM(0))).0 != 0)
            } else {
                None
            };
            let chk_dot = if id == ID_DOT_CHECK {
                Some(SendMessageW(h_dot, BM_GETCHECK, Some(WPARAM(0)), Some(LPARAM(0))).0 != 0)
            } else {
                None
            };

            let sync_plan = {
                let mut st = state_rc.borrow_mut();
                let mut delta: Option<PrefsDelta> = None;
                match id {
                    ID_SPECIES => {
                        if let Some(sel) = sel_species {
                            if let Some((sp, _, _)) = SPECIES_UI_LIST.get(sel.max(0) as usize) {
                                delta = Some(PrefsDelta::SetSpecies(sp.as_str().to_string()));
                            }
                        }
                    }
                    ID_SOUND_CHECK => {
                        if let Some(v) = chk_sound {
                            delta = Some(PrefsDelta::SetSoundEnabled(v));
                        }
                    }
                    ID_PAUSED_CHECK => {
                        if let Some(v) = chk_paused {
                            delta = Some(PrefsDelta::SetPaused(v));
                        }
                    }
                    ID_DOT_CHECK => {
                        if let Some(v) = chk_dot {
                            delta = Some(PrefsDelta::SetShowPointerDot(v));
                        }
                    }
                    ID_LANG_BTN => {
                        let next_lang = if st.settings.language == "zh" {
                            "en".to_string()
                        } else {
                            "zh".to_string()
                        };
                        delta = Some(PrefsDelta::SetLanguage(next_lang));
                    }
                    ID_MEOW_BTN => {
                        st.events
                            .push_back(StampedPrefsEvent::now(PrefsEvent::TestMeow));
                    }
                    ID_RESET_BTN => {
                        delta = Some(PrefsDelta::ResetDefaults);
                    }
                    t if (ID_SWATCH_BASE..ID_SWATCH_BASE + COAT_SWATCHES.len() as isize)
                        .contains(&t) =>
                    {
                        delta = Some(PrefsDelta::ApplySwatch((t - ID_SWATCH_BASE) as usize));
                    }
                    _ => {}
                }
                if let Some(d) = delta {
                    apply_prefs_delta(&mut st.settings, d.clone());
                    st.rerender_preview();
                    // P1-R8-02: Emit field-specific PrefsDelta so unrelated U2 edits never clobber
                    // a same-pump Hotkey/Tray Pause state!
                    st.events
                        .push_back(StampedPrefsEvent::now(PrefsEvent::Delta(d)));
                    Some(build_ui_sync_plan(&mut st))
                } else {
                    None
                }
            };
            // Apply all SetWindowTextW / SendMessageW / InvalidateRect strictly AFTER dropping RefMut!
            if let Some(plan) = sync_plan {
                apply_ui_sync_plan(hwnd, &plan);
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            return LRESULT(0);
        }
        _ => {}
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Lazy-created, aliasing-safe Windows native Win32 Common Controls v6 U2 Preferences Window.
pub struct WinPrefsWindow {
    hwnd: HWND,
    state: Rc<RefCell<WinPrefsInner>>,
}

impl WinPrefsWindow {
    pub fn open(initial: &PetSettings) -> Result<Self, String> {
        unsafe {
            let icc = INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_STANDARD_CLASSES | ICC_BAR_CLASSES,
            };
            let _ = InitCommonControlsEx(&icc);

            let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            let class_w = to_wide("PawCursorU2PrefsWin32");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(prefs_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_w.as_ptr()),
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 {
                let err = GetLastError();
                if err != ERROR_CLASS_ALREADY_EXISTS {
                    return Err(format!("RegisterClassW(U2Prefs) failed: {}", err.0));
                }
            }

            let title_w = to_wide("PawCursor Preferences");
            let hwnd = CreateWindowExW(
                Default::default(),
                PCWSTR(class_w.as_ptr()),
                PCWSTR(title_w.as_ptr()),
                WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                160,
                120,
                PREFS_WIDTH_LOGICAL as i32,
                PREFS_HEIGHT_LOGICAL as i32,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(|e| format!("CreateWindowExW(U2Prefs) failed: {e}"))?;

            let dpi = GetDpiForWindow(hwnd).max(96);
            let scale = (dpi as f64) / 96.0;
            let (fit, _) = query_windows_workarea_fit(dpi, Some(hwnd), None);
            let sc = |v: f64| (v * scale).round() as i32;
            let _ = SetWindowPos(
                hwnd,
                None,
                fit.origin_x.round() as i32,
                fit.origin_y.round() as i32,
                fit.outer_w.round() as i32,
                fit.outer_h.round() as i32,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );

            let combo_cls = to_wide("COMBOBOX");
            let btn_cls = to_wide("BUTTON");
            let stat_cls = to_wide("STATIC");
            let mut layout_items = Vec::with_capacity(28);

            let mut add_child = |cls: PCWSTR,
                                 txt: &str,
                                 style: WINDOW_STYLE,
                                 id: Option<isize>,
                                 x: f64,
                                 y: f64,
                                 w: f64,
                                 h: f64|
             -> HWND {
                let tw = to_wide(txt);
                let hmenu = id.map(|v| HMENU(v as *mut c_void));
                let child = CreateWindowExW(
                    Default::default(),
                    cls,
                    PCWSTR(tw.as_ptr()),
                    style,
                    sc(x),
                    sc(y),
                    sc(w),
                    sc(h),
                    Some(hwnd),
                    hmenu,
                    Some(hinst.into()),
                    None,
                )
                .unwrap_or_default();
                layout_items.push(LogicalChild { hwnd: child, x, y, w, h });
                child
            };

            let lbl_species = add_child(PCWSTR(stat_cls.as_ptr()), "", WS_CHILD | WS_VISIBLE, None, 168.0, 20.0, 240.0, 18.0);
            let ctrl_species = add_child(
                PCWSTR(combo_cls.as_ptr()),
                "",
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
                Some(ID_SPECIES),
                168.0,
                42.0,
                244.0,
                180.0,
            );

            let lbl_swatch = add_child(PCWSTR(stat_cls.as_ptr()), "", WS_CHILD | WS_VISIBLE, None, 168.0, 78.0, 244.0, 18.0);
            let mut ctrl_swatches = [HWND::default(); COAT_SWATCHES.len()];
            for i in 0..COAT_SWATCHES.len() {
                ctrl_swatches[i] = add_child(
                    PCWSTR(btn_cls.as_ptr()),
                    COAT_SWATCHES[i].name_en,
                    WS_CHILD
                        | WS_VISIBLE
                        | WS_TABSTOP
                        | WINDOW_STYLE((BS_PUSHBUTTON | BS_BITMAP) as u32),
                    Some(ID_SWATCH_BASE + i as isize),
                    168.0 + (i as f64) * 38.0,
                    102.0,
                    34.0,
                    34.0,
                );
            }

            let set_track_range = |tr: HWND, min: u16, max: u16| {
                let range = ((max as usize) << 16) | (min as usize);
                let _ = SendMessageW(tr, TBM_SETRANGE, Some(WPARAM(1)), Some(LPARAM(range as isize)));
            };

            let lbl_size = add_child(PCWSTR(stat_cls.as_ptr()), "", WS_CHILD | WS_VISIBLE, None, 20.0, 168.0, 392.0, 18.0);
            let ctrl_size = add_child(TRACKBAR_CLASSW, "", WS_CHILD | WS_VISIBLE | WS_TABSTOP, Some(ID_SIZE), 20.0, 188.0, 392.0, 26.0);
            set_track_range(ctrl_size, 50, 250);

            let ctrl_sound = add_child(
                PCWSTR(btn_cls.as_ptr()),
                "",
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
                Some(ID_SOUND_CHECK),
                20.0,
                222.0,
                230.0,
                22.0,
            );
            let ctrl_meow = add_child(
                PCWSTR(btn_cls.as_ptr()),
                "",
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
                Some(ID_MEOW_BTN),
                312.0,
                220.0,
                100.0,
                26.0,
            );
            let lbl_volume = add_child(PCWSTR(stat_cls.as_ptr()), "", WS_CHILD | WS_VISIBLE, None, 20.0, 252.0, 392.0, 18.0);
            let ctrl_volume = add_child(TRACKBAR_CLASSW, "", WS_CHILD | WS_VISIBLE | WS_TABSTOP, Some(ID_VOLUME), 20.0, 272.0, 392.0, 26.0);
            set_track_range(ctrl_volume, 0, 100);

            let ctrl_paused = add_child(
                PCWSTR(btn_cls.as_ptr()),
                "",
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
                Some(ID_PAUSED_CHECK),
                20.0,
                306.0,
                340.0,
                22.0,
            );

            let lbl_behavior = add_child(PCWSTR(stat_cls.as_ptr()), "", WS_CHILD | WS_VISIBLE, None, 20.0, 336.0, 392.0, 18.0);
            let lbl_speed = add_child(PCWSTR(stat_cls.as_ptr()), "", WS_CHILD | WS_VISIBLE, None, 20.0, 360.0, 180.0, 18.0);
            let ctrl_speed = add_child(TRACKBAR_CLASSW, "", WS_CHILD | WS_VISIBLE | WS_TABSTOP, Some(ID_SPEED), 206.0, 356.0, 206.0, 26.0);
            set_track_range(ctrl_speed, 35, 250);
            let lbl_dist = add_child(PCWSTR(stat_cls.as_ptr()), "", WS_CHILD | WS_VISIBLE, None, 20.0, 390.0, 180.0, 18.0);
            let ctrl_dist = add_child(TRACKBAR_CLASSW, "", WS_CHILD | WS_VISIBLE | WS_TABSTOP, Some(ID_DIST), 206.0, 386.0, 206.0, 26.0);
            set_track_range(ctrl_dist, 0, 120);
            let lbl_sleep = add_child(PCWSTR(stat_cls.as_ptr()), "", WS_CHILD | WS_VISIBLE, None, 20.0, 420.0, 180.0, 18.0);
            let ctrl_sleep = add_child(TRACKBAR_CLASSW, "", WS_CHILD | WS_VISIBLE | WS_TABSTOP, Some(ID_SLEEP), 206.0, 416.0, 206.0, 26.0);
            set_track_range(ctrl_sleep, 5, 600);

            let ctrl_dot = add_child(
                PCWSTR(btn_cls.as_ptr()),
                "",
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
                Some(ID_DOT_CHECK),
                20.0,
                454.0,
                200.0,
                22.0,
            );
            let ctrl_lang = add_child(
                PCWSTR(btn_cls.as_ptr()),
                "",
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
                Some(ID_LANG_BTN),
                230.0,
                450.0,
                76.0,
                28.0,
            );
            let ctrl_reset = add_child(
                PCWSTR(btn_cls.as_ptr()),
                "",
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
                Some(ID_RESET_BTN),
                314.0,
                450.0,
                98.0,
                28.0,
            );

            let inner = Rc::new(RefCell::new(WinPrefsInner {
                settings: initial.clone(),
                events: VecDeque::new(),
                closed: false,
                dpi,
                last_fit: fit,
                preview_buf: CpuFrameBuffer::new(PREVIEW_SIZE_LOGICAL, PREVIEW_SIZE_LOGICAL, scale.max(1.0)),
                preview_bgra_opaque: Vec::new(),
                swatch_buf: CpuFrameBuffer::new(SWATCH_SIZE_LOGICAL, SWATCH_SIZE_LOGICAL, scale.max(1.0)),
                swatch_bitmaps: [HBITMAP::default(); COAT_SWATCHES.len()],
                font: HFONT::default(),
                renderer: StickerRenderer::new(),
                preview_phase: 0.0,
                lbl_species,
                ctrl_species,
                lbl_swatch,
                ctrl_swatches,
                lbl_size,
                ctrl_size,
                ctrl_sound,
                ctrl_meow,
                lbl_volume,
                ctrl_volume,
                ctrl_paused,
                lbl_behavior,
                lbl_speed,
                ctrl_speed,
                lbl_dist,
                ctrl_dist,
                lbl_sleep,
                ctrl_sleep,
                ctrl_dot,
                ctrl_lang,
                ctrl_reset,
                layout_items,
            }));

            let raw = Rc::into_raw(inner.clone());
            SetLastError(Default::default());
            let prev = SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
            if prev == 0 && GetLastError().0 != 0 {
                let _ = Rc::from_raw(raw);
                let _ = DestroyWindow(hwnd);
                return Err("SetWindowLongPtrW(U2Prefs) failed".to_string());
            }

            relayout_for_dpi(&inner, hwnd, dpi, None);
            let plan = {
                let mut st = inner.borrow_mut();
                st.rerender_preview();
                build_ui_sync_plan(&mut st)
            };
            apply_ui_sync_plan(hwnd, &plan);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            Ok(Self { hwnd, state: inner })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn focus(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn is_closed(&self) -> bool {
        self.state.borrow().closed
    }

    pub fn sync_external_settings(&mut self, settings: &PetSettings) {
        let plan = {
            let mut st = self.state.borrow_mut();
            st.settings = settings.clone();
            st.rerender_preview();
            build_ui_sync_plan(&mut st)
        };
        apply_ui_sync_plan(self.hwnd, &plan);
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub fn poll_events(&mut self, dt_sec: f64, suspended: bool) -> Vec<StampedPrefsEvent> {
        let (events, should_repaint) = {
            let mut st = self.state.borrow_mut();
            let evs: Vec<StampedPrefsEvent> = st.events.drain(..).collect();
            let repaint = if !suspended && dt_sec > 0.0 {
                st.preview_phase = (st.preview_phase + dt_sec * 0.25) % 1.0;
                st.rerender_preview();
                true
            } else {
                false
            };
            (evs, repaint)
        };
        if should_repaint {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
        events
    }
}

impl Drop for WinPrefsWindow {
    fn drop(&mut self) {
        let still_open = !self.state.borrow().closed;
        if still_open && !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}
