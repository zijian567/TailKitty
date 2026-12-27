//! Native OS system tray & menu controller (zero extra event loops, ZERO undocumented `uxtheme.dll`!):
//! - macOS: `tray-icon 0.27` + `muda 0.22` (pure Cocoa `NSStatusItem` / `NSMenu`, zero Win32 UxTheme)
//! - Windows: Pure official Win32 `Shell_NotifyIconW` + `CreatePopupMenu` + `AppendMenuW` +
//!   `TrackPopupMenuEx` + `CreateIconIndirect` (ZERO `muda`, ZERO `tray-icon`, ZERO undocumented
//!   `uxtheme.dll` ordinals 132/137 per RFC §1.2 / P1-13!).

const TRAY_PNG_BYTES: &[u8] = include_bytes!("../../../../assets/icons/tray.png");

#[derive(Debug, Clone, PartialEq)]
pub enum TrayAction {
    TogglePause,
    TriggerMeow,
    SetSpecies(String),
    SetSize(f64),
    ToggleSound,
    SetVolume(f64),
    OpenPreferences,
    Quit,
}

/// Exact rounded-percentage match for native tray Volume preset checkmarks (`P2-M5-07`):
/// prevents arbitrary slider values like `65%` from checking `72%` or `95%` from checking `100%`.
pub fn tray_volume_preset_checked(sound_enabled: bool, volume: f64, preset: f64) -> bool {
    if !sound_enabled || !volume.is_finite() || !preset.is_finite() {
        return false;
    }
    let cur_pct = (volume.clamp(0.0, 1.0) * 100.0).round() as u32;
    let preset_pct = (preset.clamp(0.0, 1.0) * 100.0).round() as u32;
    cur_pct == preset_pct
}

/// Capture-time sequenced tray action (`P1-R7-03`) carrying the shared process-wide capture
/// sequence and unified monotonic timestamp recorded at the exact menu selection instant.
#[derive(Debug, Clone, PartialEq)]
pub struct StampedTrayAction {
    pub seq: u64,
    pub ts_ms: f64,
    pub action: TrayAction,
}

fn decode_png_rgba(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("tray.png decode header failed: {e}"))?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("tray.png decode frame failed: {e}"))?;
    let raw = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for c in raw.chunks_exact(3) {
                out.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for c in raw.chunks_exact(2) {
                out.extend_from_slice(&[c[0], c[0], c[0], c[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for &g in raw {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        other => return Err(format!("Unsupported tray.png color type: {other:?}")),
    };
    Ok((rgba, info.width, info.height))
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{decode_png_rgba, StampedTrayAction, TrayAction, TRAY_PNG_BYTES};
    use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
    use paw_core::types::PetSettings;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex, OnceLock};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

    fn map_menu_id(id: &str) -> Option<TrayAction> {
        match id {
            "toggle_pause" => Some(TrayAction::TogglePause),
            "meow_now" => Some(TrayAction::TriggerMeow),
            "toggle_sound" => Some(TrayAction::ToggleSound),
            "open_prefs" => Some(TrayAction::OpenPreferences),
            "quit" => Some(TrayAction::Quit),
            other if other.starts_with("species:") => Some(TrayAction::SetSpecies(
                other.trim_start_matches("species:").to_string(),
            )),
            other if other.starts_with("size:") => other
                .trim_start_matches("size:")
                .parse::<f64>()
                .ok()
                .map(TrayAction::SetSize),
            other if other.starts_with("vol:") => other
                .trim_start_matches("vol:")
                .parse::<f64>()
                .ok()
                .map(TrayAction::SetVolume),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn map_menu_id_for_test(id: &str) -> Option<TrayAction> {
        map_menu_id(id)
    }

    fn stamped_menu_queue() -> &'static Mutex<VecDeque<StampedTrayAction>> {
        static Q: OnceLock<Mutex<VecDeque<StampedTrayAction>>> = OnceLock::new();
        Q.get_or_init(|| {
            let q = Mutex::new(VecDeque::with_capacity(32));
            MenuEvent::set_event_handler(Some(Arc::new(move |ev: MenuEvent| {
                let seq = paw_platform::next_capture_seq();
                let ts_ms = paw_platform::monotonic_clock_ms();
                if let Some(action) = map_menu_id(ev.id.0.as_str()) {
                    if let Ok(mut guard) = stamped_menu_queue().lock() {
                        if guard.len() >= 64 {
                            guard.pop_front();
                        }
                        guard.push_back(StampedTrayAction { seq, ts_ms, action });
                    }
                }
            })));
            q
        })
    }

    fn build_tray_menu(settings: &PetSettings) -> Result<Menu, String> {
        let zh = settings.language == "zh";
        let sc = "⌘⇧";
        let pause_lbl = if settings.paused {
            if zh { format!("恢复桌面宠物 ({sc}P)") } else { format!("Resume Pet ({sc}P)") }
        } else if zh {
            format!("暂停桌面宠物 ({sc}P)")
        } else {
            format!("Pause Pet ({sc}P)")
        };
        let meow_lbl = if zh { format!("叫一声 Meow! ({sc}M)") } else { format!("Meow! ({sc}M)") };
        let sound_lbl = if settings.sound_enabled {
            if zh { "静音音效" } else { "Mute Sound" }
        } else if zh {
            "开启音效"
        } else {
            "Enable Sound"
        };
        let prefs_lbl = if zh { format!("偏好设置… ({sc}O)") } else { format!("Preferences… ({sc}O)") };
        let quit_lbl = if zh { "退出 PawCursor" } else { "Quit PawCursor" };

        let toggle_pause = MenuItem::with_id("toggle_pause", pause_lbl, true, None);
        let meow_now = MenuItem::with_id("meow_now", meow_lbl, true, None);
        let sep1 = PredefinedMenuItem::separator();

        let species_entries: [(&str, &str, &str); 7] = [
            ("black-cat", "黑猫 Black cat", "Black Cat"),
            ("orange-tabby", "橘虎斑 Orange striped cat", "Orange Striped Cat"),
            ("brown-dog", "棕小狗 Brown dog", "Brown Dog"),
            ("pug-dog", "巴哥犬 Pug", "Pug"),
            ("dachshund", "腊肠犬 Dachshund", "Dachshund"),
            ("golden-hamster", "金丝熊 Golden hamster", "Golden Hamster"),
            ("grey-rabbit", "灰灰兔 Grey rabbit", "Grey Rabbit"),
        ];
        let species_items: Vec<MenuItem> = species_entries
            .iter()
            .map(|(id, z, e)| {
                let prefix = if settings.species_id == *id { "✓ " } else { "   " };
                let text = if zh { *z } else { *e };
                MenuItem::with_id(format!("species:{id}"), format!("{prefix}{text}"), true, None)
            })
            .collect();
        let species_refs: Vec<&dyn muda::IsMenuItem> = species_items
            .iter()
            .map(|i| i as &dyn muda::IsMenuItem)
            .collect();
        let species_menu = Submenu::with_items(
            if zh { "切换动物" } else { "Switch Pet" },
            true,
            &species_refs,
        )
        .map_err(|e| e.to_string())?;

        let size_entries: [(f64, &str, &str); 4] = [
            (0.75, "小巧 (0.75x)", "Small (0.75x)"),
            (1.0, "标准 (1.0x)", "Normal (1.0x)"),
            (1.3, "偏大 (1.3x)", "Large (1.3x)"),
            (1.6, "超大 (1.6x)", "Extra Large (1.6x)"),
        ];
        let size_items: Vec<MenuItem> = size_entries
            .iter()
            .map(|(sz, z, e)| {
                let prefix = if (settings.size - sz).abs() < 0.08 { "✓ " } else { "   " };
                let text = if zh { *z } else { *e };
                MenuItem::with_id(format!("size:{sz}"), format!("{prefix}{text}"), true, None)
            })
            .collect();
        let size_refs: Vec<&dyn muda::IsMenuItem> = size_items
            .iter()
            .map(|i| i as &dyn muda::IsMenuItem)
            .collect();
        let size_menu = Submenu::with_items(
            if zh { "体型大小" } else { "Pet Size" },
            true,
            &size_refs,
        )
        .map_err(|e| e.to_string())?;

        let toggle_sound = MenuItem::with_id("toggle_sound", sound_lbl, true, None);
        let vol_entries: [(f64, &str); 4] = [
            (0.25, "25%"),
            (0.50, "50%"),
            (0.72, "72%"),
            (1.00, "100%"),
        ];
        let vol_items: Vec<MenuItem> = vol_entries
            .iter()
            .map(|(v, label)| {
                let prefix = if super::tray_volume_preset_checked(
                    settings.sound_enabled,
                    settings.volume,
                    *v,
                ) {
                    "✓ "
                } else {
                    "   "
                };
                MenuItem::with_id(format!("vol:{v}"), format!("{prefix}{label}"), true, None)
            })
            .collect();
        let vol_refs: Vec<&dyn muda::IsMenuItem> = vol_items
            .iter()
            .map(|i| i as &dyn muda::IsMenuItem)
            .collect();
        let vol_menu = Submenu::with_items(
            if zh { "音效音量" } else { "Sound Volume" },
            true,
            &vol_refs,
        )
        .map_err(|e| e.to_string())?;
        let sep2 = PredefinedMenuItem::separator();
        let open_prefs = MenuItem::with_id("open_prefs", prefs_lbl, true, None);
        let sep3 = PredefinedMenuItem::separator();
        let quit = MenuItem::with_id("quit", quit_lbl, true, None);

        let menu = Menu::new();
        menu.append_items(&[
            &toggle_pause,
            &meow_now,
            &sep1,
            &species_menu,
            &size_menu,
            &toggle_sound,
            &vol_menu,
            &sep2,
            &open_prefs,
            &sep3,
            &quit,
        ])
        .map_err(|e| e.to_string())?;
        Ok(menu)
    }

    pub struct TrayController {
        tray: TrayIcon,
        _menu: Menu,
    }

    impl TrayController {
        pub fn new(settings: &PetSettings) -> Result<Self, String> {
            // Ensure capture-time MenuEvent handler is installed BEFORE building the tray (`P1-R7-03`)!
            let _ = stamped_menu_queue();
            let (rgba, w, h) = decode_png_rgba(TRAY_PNG_BYTES)?;
            let icon = Icon::from_rgba(rgba, w, h).map_err(|e| format!("Tray icon failed: {e}"))?;
            let menu = build_tray_menu(settings)?;
            let tray = TrayIconBuilder::new()
                .with_icon_templated(icon)
                .with_tooltip("PawCursor")
                .with_menu(Box::new(menu.clone()))
                .with_menu_on_left_click(true)
                .build()
                .map_err(|e| format!("TrayIconBuilder failed: {e}"))?;
            Ok(Self { tray, _menu: menu })
        }

        pub fn sync_settings(&mut self, settings: &PetSettings) {
            if let Ok(next_menu) = build_tray_menu(settings) {
                self.tray.set_menu(Some(Box::new(next_menu.clone())));
                self._menu = next_menu;
            }
        }

        pub fn poll_actions(&self) -> Vec<StampedTrayAction> {
            let out: Vec<StampedTrayAction> = stamped_menu_queue()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .drain(..)
                .collect();
            while TrayIconEvent::receiver().try_recv().is_ok() {}
            out
        }
    }
}

/// Shared Win32 tray menu command IDs & mapper compiled on Windows AND under `cfg(test)` so
/// `P2-R2-07` verifies all Win32 command mappings (`400..=403` volume presets, species, sizes, actions)
/// across both macOS and Windows test runs!
#[cfg(any(target_os = "windows", test))]
mod win32_menu_map {
    use super::TrayAction;

    pub const CMD_PAUSE: usize = 101;
    pub const CMD_MEOW: usize = 102;
    pub const CMD_SOUND: usize = 103;
    pub const CMD_PREFS: usize = 104;
    pub const CMD_QUIT: usize = 105;
    pub const CMD_SPECIES_BASE: usize = 200;
    pub const CMD_SIZE_BASE: usize = 300;
    pub const CMD_VOL_BASE: usize = 400;

    pub const SPECIES_IDS: [&str; 7] = [
        "black-cat",
        "orange-tabby",
        "brown-dog",
        "pug-dog",
        "dachshund",
        "golden-hamster",
        "grey-rabbit",
    ];
    pub const SIZES: [f64; 4] = [0.75, 1.0, 1.3, 1.6];
    pub const VOLUMES: [f64; 4] = [0.25, 0.50, 0.72, 1.00];

    pub fn map_win32_menu_command(cmd: usize) -> Option<TrayAction> {
        match cmd {
            CMD_PAUSE => Some(TrayAction::TogglePause),
            CMD_MEOW => Some(TrayAction::TriggerMeow),
            CMD_SOUND => Some(TrayAction::ToggleSound),
            CMD_PREFS => Some(TrayAction::OpenPreferences),
            CMD_QUIT => Some(TrayAction::Quit),
            c if (CMD_SPECIES_BASE..CMD_SPECIES_BASE + SPECIES_IDS.len()).contains(&c) => {
                Some(TrayAction::SetSpecies(
                    SPECIES_IDS[c - CMD_SPECIES_BASE].to_string(),
                ))
            }
            c if (CMD_SIZE_BASE..CMD_SIZE_BASE + SIZES.len()).contains(&c) => {
                Some(TrayAction::SetSize(SIZES[c - CMD_SIZE_BASE]))
            }
            c if (CMD_VOL_BASE..CMD_VOL_BASE + VOLUMES.len()).contains(&c) => {
                Some(TrayAction::SetVolume(VOLUMES[c - CMD_VOL_BASE]))
            }
            _ => None,
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    //! Pure official Win32 `Shell_NotifyIconW` + `CreatePopupMenu` tray implementation.
    //! Eliminates `tray-icon`/`muda` and ALL undocumented `uxtheme.dll` ordinal calls on Windows (P1-13)!

    use super::win32_menu_map::{
        map_win32_menu_command, CMD_MEOW, CMD_PAUSE, CMD_PREFS, CMD_QUIT, CMD_SIZE_BASE, CMD_SOUND,
        CMD_SPECIES_BASE, CMD_VOL_BASE, SIZES, SPECIES_IDS, VOLUMES,
    };
    use super::{decode_png_rgba, StampedTrayAction, TrayAction, TRAY_PNG_BYTES};
    use paw_core::types::PetSettings;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::rc::Rc;
    use std::time::{Duration, Instant};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        GetLastError, SetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT,
        WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyIcon, DestroyMenu, DestroyWindow, GetCursorPos, GetWindowLongPtrW, PostMessageW,
        RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, SetWindowLongPtrW,
        TrackPopupMenuEx, GWLP_USERDATA, HICON, HMENU, ICONINFO, MF_CHECKED, MF_POPUP,
        MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
        TPM_RIGHTBUTTON, WM_LBUTTONUP, WM_NCDESTROY, WM_NULL, WM_RBUTTONUP, WM_USER, WNDCLASSW,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    };

    const WM_TRAY_CALLBACK: u32 = WM_USER + 77;
    const TRAY_UID: u32 = 1;

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    struct WinTrayState {
        settings: PetSettings,
        actions: VecDeque<StampedTrayAction>,
        hicon: HICON,
        taskbar_created_msg: u32,
        icon_installed: bool,
        last_install_attempt: Instant,
    }

    fn build_notify_icon_data(hwnd: HWND, hicon: HICON) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_UID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: hicon,
            ..Default::default()
        };
        let tip: Vec<u16> = "PawCursor".encode_utf16().collect();
        let copy_len = tip.len().min(nid.szTip.len() - 1);
        nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
        nid
    }

    fn try_install_tray_icon(hwnd: HWND, hicon: HICON) -> bool {
        unsafe {
            let nid = build_notify_icon_data(hwnd, hicon);
            Shell_NotifyIconW(NIM_ADD, &nid).as_bool()
        }
    }

    fn create_hicon_from_rgba(rgba: &[u8], w: u32, h: u32) -> Result<HICON, String> {
        unsafe {
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let color_bmp: HBITMAP =
                CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
                    .map_err(|e| format!("CreateDIBSection(tray icon) failed: {e}"))?;
            if bits.is_null() {
                let _ = DeleteObject(HGDIOBJ(color_bmp.0));
                return Err("CreateDIBSection returned null bits".to_string());
            }
            let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
            for (src_px, dst_px) in rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                dst_px[0] = src_px[2]; // B
                dst_px[1] = src_px[1]; // G
                dst_px[2] = src_px[0]; // R
                dst_px[3] = src_px[3]; // A
            }
            let mask_bmp = CreateBitmap(w as i32, h as i32, 1, 1, None);
            let ii = ICONINFO {
                fIcon: true.into(),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask_bmp,
                hbmColor: color_bmp,
            };
            let icon_res = CreateIconIndirect(&ii);
            let _ = DeleteObject(HGDIOBJ(color_bmp.0));
            let _ = DeleteObject(HGDIOBJ(mask_bmp.0));
            icon_res.map_err(|e| format!("CreateIconIndirect failed: {e}"))
        }
    }

    fn show_context_menu(hwnd: HWND, settings: &PetSettings) -> Option<TrayAction> {
        unsafe {
            let menu: HMENU = CreatePopupMenu().ok()?;
            let sp_menu: HMENU = CreatePopupMenu().ok()?;
            let sz_menu: HMENU = CreatePopupMenu().ok()?;
            let vol_menu: HMENU = CreatePopupMenu().ok()?;

            let zh = settings.language == "zh";
            let pause_w = to_wide(if settings.paused {
                if zh { "恢复桌面宠物 (Ctrl+Shift+P)" } else { "Resume Pet (Ctrl+Shift+P)" }
            } else if zh {
                "暂停桌面宠物 (Ctrl+Shift+P)"
            } else {
                "Pause Pet (Ctrl+Shift+P)"
            });
            let meow_w = to_wide(if zh { "叫一声 Meow! (Ctrl+Shift+M)" } else { "Meow! (Ctrl+Shift+M)" });
            let sound_w = to_wide(if settings.sound_enabled {
                if zh { "静音音效" } else { "Mute Sound" }
            } else if zh {
                "开启音效"
            } else {
                "Enable Sound"
            });
            let prefs_w = to_wide(if zh { "偏好设置… (Ctrl+Shift+O)" } else { "Preferences… (Ctrl+Shift+O)" });
            let quit_w = to_wide(if zh { "退出 PawCursor" } else { "Quit PawCursor" });

            let sp_labels: [(&str, &str); 7] = [
                ("黑猫 Black cat", "Black Cat"),
                ("橘虎斑 Orange striped cat", "Orange Striped Cat"),
                ("棕小狗 Brown dog", "Brown Dog"),
                ("巴哥犬 Pug", "Pug"),
                ("腊肠犬 Dachshund", "Dachshund"),
                ("金丝熊 Golden hamster", "Golden Hamster"),
                ("灰灰兔 Grey rabbit", "Grey Rabbit"),
            ];
            for (i, (z, e)) in sp_labels.iter().enumerate() {
                let lw = to_wide(if zh { z } else { e });
                let chk = if settings.species_id == SPECIES_IDS[i] { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(sp_menu, MF_STRING | chk, CMD_SPECIES_BASE + i, PCWSTR(lw.as_ptr()));
            }
            let sz_labels: [(&str, &str); 4] = [
                ("小巧 (0.75x)", "Small (0.75x)"),
                ("标准 (1.0x)", "Normal (1.0x)"),
                ("偏大 (1.3x)", "Large (1.3x)"),
                ("超大 (1.6x)", "Extra Large (1.6x)"),
            ];
            for (i, (z, e)) in sz_labels.iter().enumerate() {
                let lw = to_wide(if zh { z } else { e });
                let chk = if (settings.size - SIZES[i]).abs() < 0.08 { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(sz_menu, MF_STRING | chk, CMD_SIZE_BASE + i, PCWSTR(lw.as_ptr()));
            }
            let vol_labels: [&str; 4] = ["25%", "50%", "72%", "100%"];
            for (i, label) in vol_labels.iter().enumerate() {
                let lw = to_wide(label);
                let chk = if super::tray_volume_preset_checked(
                    settings.sound_enabled,
                    settings.volume,
                    VOLUMES[i],
                ) {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
                let _ = AppendMenuW(vol_menu, MF_STRING | chk, CMD_VOL_BASE + i, PCWSTR(lw.as_ptr()));
            }

            let sp_title = to_wide(if zh { "切换动物" } else { "Switch Pet" });
            let sz_title = to_wide(if zh { "体型大小" } else { "Pet Size" });
            let vol_title = to_wide(if zh { "音效音量" } else { "Sound Volume" });

            let _ = AppendMenuW(menu, MF_STRING, CMD_PAUSE, PCWSTR(pause_w.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, CMD_MEOW, PCWSTR(meow_w.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_POPUP, sp_menu.0 as usize, PCWSTR(sp_title.as_ptr()));
            let _ = AppendMenuW(menu, MF_POPUP, sz_menu.0 as usize, PCWSTR(sz_title.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, CMD_SOUND, PCWSTR(sound_w.as_ptr()));
            let _ = AppendMenuW(menu, MF_POPUP, vol_menu.0 as usize, PCWSTR(vol_title.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_PREFS, PCWSTR(prefs_w.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, PCWSTR(quit_w.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenuEx(
                menu,
                (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD).0,
                pt.x,
                pt.y,
                hwnd,
                None,
            )
            .0 as usize;
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            // Destroying the parent popup menu also destroys attached submenus
            let _ = DestroyMenu(menu);

            map_win32_menu_command(cmd)
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<WinTrayState>;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let _ = Rc::from_raw(ptr);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        // P1-R2-08: Restore notification icon automatically whenever Windows Explorer restarts!
        let (taskbar_msg, hicon) = {
            Rc::increment_strong_count(ptr);
            let state_rc = Rc::from_raw(ptr);
            let st = state_rc.borrow();
            (st.taskbar_created_msg, st.hicon)
        };
        if taskbar_msg != 0 && msg == taskbar_msg {
            let ok = try_install_tray_icon(hwnd, hicon);
            Rc::increment_strong_count(ptr);
            let state_rc = Rc::from_raw(ptr);
            let mut st = state_rc.borrow_mut();
            st.icon_installed = ok;
            st.last_install_attempt = Instant::now();
            return LRESULT(0);
        }
        if msg == WM_TRAY_CALLBACK {
            Rc::increment_strong_count(ptr);
            let state_rc = Rc::from_raw(ptr);
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_LBUTTONUP {
                let stamped = StampedTrayAction {
                    seq: paw_platform::next_capture_seq(),
                    ts_ms: paw_platform::monotonic_clock_ms(),
                    action: TrayAction::OpenPreferences,
                };
                state_rc.borrow_mut().actions.push_back(stamped);
            } else if event == WM_RBUTTONUP {
                // Clone settings and drop RefCell borrow BEFORE synchronous TrackPopupMenuEx!
                let settings_snap = state_rc.borrow().settings.clone();
                if let Some(act) = show_context_menu(hwnd, &settings_snap) {
                    // P1-R9-01: Sample fresh live mapped clock AFTER modal TrackPopupMenuEx returns
                    // so menu selection receives selection time rather than stale menu-open WM_RBUTTONUP time!
                    let stamped = StampedTrayAction {
                        seq: paw_platform::next_capture_seq(),
                        ts_ms: paw_platform::windows::windows_live_event_clock_ms(),
                        action: act,
                    };
                    state_rc.borrow_mut().actions.push_back(stamped);
                }
            }
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    pub struct TrayController {
        hwnd: HWND,
        hicon: HICON,
        state: Rc<RefCell<WinTrayState>>,
    }

    impl TrayController {
        pub fn new(settings: &PetSettings) -> Result<Self, String> {
            let (rgba, w, h) = decode_png_rgba(TRAY_PNG_BYTES)?;
            let hicon = create_hicon_from_rgba(&rgba, w, h)?;
            let taskbar_w = to_wide("TaskbarCreated");
            let taskbar_created_msg = unsafe { RegisterWindowMessageW(PCWSTR(taskbar_w.as_ptr())) };
            let state = Rc::new(RefCell::new(WinTrayState {
                settings: settings.clone(),
                actions: VecDeque::new(),
                hicon,
                taskbar_created_msg,
                icon_installed: false,
                last_install_attempt: Instant::now(),
            }));

            unsafe {
                let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
                let cls_w = to_wide("PawCursorNativeWin32Tray");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(tray_wnd_proc),
                    hInstance: hinst.into(),
                    lpszClassName: PCWSTR(cls_w.as_ptr()),
                    ..Default::default()
                };
                if RegisterClassW(&wc) == 0 {
                    let err = GetLastError();
                    if err != ERROR_CLASS_ALREADY_EXISTS {
                        let _ = DestroyIcon(hicon);
                        return Err(format!("RegisterClassW(tray) failed: {}", err.0));
                    }
                }
                // Top-level hidden message receiver (NOT HWND_MESSAGE) so broadcast `TaskbarCreated` arrives!
                let hwnd = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    PCWSTR(cls_w.as_ptr()),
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
                .map_err(|e| {
                    let _ = DestroyIcon(hicon);
                    format!("CreateWindowExW(tray) failed: {e}")
                })?;

                let raw = Rc::into_raw(state.clone());
                SetLastError(Default::default());
                let prev = SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
                if prev == 0 && GetLastError().0 != 0 {
                    let _ = Rc::from_raw(raw);
                    let _ = DestroyWindow(hwnd);
                    let _ = DestroyIcon(hicon);
                    return Err("SetWindowLongPtrW(tray) failed".to_string());
                }

                // P1-R2-08: Tolerate temporary Explorer/shell unavailability at login — keep the
                // receiver HWND alive and retry automatically on `TaskbarCreated` or throttled poll!
                let installed = try_install_tray_icon(hwnd, hicon);
                state.borrow_mut().icon_installed = installed;
                if !installed {
                    eprintln!("[paw-app] Windows shell tray unavailable at startup; will auto-register on TaskbarCreated");
                }

                Ok(Self { hwnd, hicon, state })
            }
        }

        pub fn sync_settings(&mut self, settings: &PetSettings) {
            self.state.borrow_mut().settings = settings.clone();
        }

        pub fn poll_actions(&self) -> Vec<StampedTrayAction> {
            let should_retry = {
                let st = self.state.borrow();
                !st.icon_installed && st.last_install_attempt.elapsed() >= Duration::from_secs(2)
            };
            if should_retry {
                let ok = try_install_tray_icon(self.hwnd, self.hicon);
                let mut st = self.state.borrow_mut();
                st.icon_installed = ok;
                st.last_install_attempt = Instant::now();
            }
            self.state.borrow_mut().actions.drain(..).collect()
        }
    }

    impl Drop for TrayController {
        fn drop(&mut self) {
            unsafe {
                let nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: self.hwnd,
                    uID: TRAY_UID,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                if !self.hwnd.is_invalid() {
                    let _ = DestroyWindow(self.hwnd);
                }
                if !self.hicon.is_invalid() {
                    let _ = DestroyIcon(self.hicon);
                }
            }
        }
    }
}

pub use imp::TrayController;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_tray_png_decodes_to_valid_rgba() {
        let (rgba, w, h) = decode_png_rgba(TRAY_PNG_BYTES).expect("decode embedded tray.png");
        assert!(w >= 16 && h >= 16);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        assert!(rgba.chunks_exact(4).any(|px| px[3] > 0), "tray icon has no visible pixels");
    }

    #[test]
    fn tray_volume_presets_apply_cleanly_through_control_sequencer() {
        use crate::timeline::{
            apply_sequenced_control_actions, ControlActionKind, StampedControlAction,
        };
        let mut settings = paw_core::types::PetSettings::default();
        settings.sound_enabled = false;
        let out = apply_sequenced_control_actions(
            &mut settings,
            vec![
                StampedControlAction {
                    seq: 1,
                    ts_ms: 10.0,
                    kind: ControlActionKind::SetVolume(0.50),
                },
                StampedControlAction {
                    seq: 2,
                    ts_ms: 20.0,
                    kind: ControlActionKind::SetVolume(1.5), // clamped to 1.0
                },
            ],
        );
        assert!(out.settings_dirty);
        assert!(settings.sound_enabled);
        assert!((settings.volume - 1.0).abs() < 1e-9);

        let _ = apply_sequenced_control_actions(
            &mut settings,
            vec![StampedControlAction {
                seq: 3,
                ts_ms: 30.0,
                kind: ControlActionKind::SetVolume(0.0),
            }],
        );
        assert!(!settings.sound_enabled);
        assert!((settings.volume - 0.0).abs() < 1e-9);

        // P2-M5-07: Exact rounded percentage matching (65% must NOT check 72%; 95% must NOT check 100%!)
        assert!(tray_volume_preset_checked(true, 0.72, 0.72));
        assert!(tray_volume_preset_checked(true, 0.724, 0.72));
        assert!(!tray_volume_preset_checked(true, 0.65, 0.72));
        assert!(!tray_volume_preset_checked(true, 0.95, 1.00));
        assert!(tray_volume_preset_checked(true, 1.00, 1.00));
        assert!(!tray_volume_preset_checked(false, 0.72, 0.72));
        #[cfg(target_os = "macos")]
        {
            assert_eq!(imp::map_menu_id_for_test("vol:0.25"), Some(TrayAction::SetVolume(0.25)));
            assert_eq!(imp::map_menu_id_for_test("vol:0.5"), Some(TrayAction::SetVolume(0.5)));
            assert_eq!(imp::map_menu_id_for_test("vol:0.72"), Some(TrayAction::SetVolume(0.72)));
            assert_eq!(imp::map_menu_id_for_test("vol:1"), Some(TrayAction::SetVolume(1.0)));
        }

        // P2-R2-07: Cross-platform regression coverage for Win32 command IDs `400..=403` + core actions
        assert_eq!(win32_menu_map::map_win32_menu_command(400), Some(TrayAction::SetVolume(0.25)));
        assert_eq!(win32_menu_map::map_win32_menu_command(401), Some(TrayAction::SetVolume(0.50)));
        assert_eq!(win32_menu_map::map_win32_menu_command(402), Some(TrayAction::SetVolume(0.72)));
        assert_eq!(win32_menu_map::map_win32_menu_command(403), Some(TrayAction::SetVolume(1.00)));
        assert_eq!(win32_menu_map::map_win32_menu_command(404), None);
        assert_eq!(win32_menu_map::map_win32_menu_command(101), Some(TrayAction::TogglePause));
        assert_eq!(win32_menu_map::map_win32_menu_command(200), Some(TrayAction::SetSpecies("black-cat".to_string())));
        assert_eq!(win32_menu_map::map_win32_menu_command(301), Some(TrayAction::SetSize(1.0)));
    }
}
