//! Global hotkeys (`global-hotkey 0.8`) registered independently so a single OS shortcut conflict
//! never prevents the remaining shortcuts from working (exact v1 parity).
//!
//! - `⌘⇧P` (macOS) / `Ctrl+Shift+P` (Windows): Pause / Resume
//! - `⌘⇧M` (macOS) / `Ctrl+Shift+M` (Windows): Meow!
//! - `⌘⇧O` (macOS) / `Ctrl+Shift+O` (Windows): Open U2 Preferences
//! - Uses a process-wide capture-time `GlobalHotKeyEvent::set_event_handler` stamping EVERY keypress
//!   with `(paw_platform::next_capture_seq(), paw_platform::monotonic_clock_ms())` at exact OS arrival
//!   time so mixed-source pause/resume actions replay in true capture order (`P1-R7-03`).

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    TogglePause,
    TriggerMeow,
    OpenPreferences,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StampedHotkeyAction {
    pub seq: u64,
    pub ts_ms: f64,
    pub action: HotkeyAction,
}

fn stamped_hotkey_queue() -> &'static Mutex<VecDeque<(u64, f64, GlobalHotKeyEvent)>> {
    static Q: OnceLock<Mutex<VecDeque<(u64, f64, GlobalHotKeyEvent)>>> = OnceLock::new();
    Q.get_or_init(|| {
        let q = Mutex::new(VecDeque::with_capacity(32));
        GlobalHotKeyEvent::set_event_handler(Some(move |ev: GlobalHotKeyEvent| {
            // Only stamp actual Press events (Windows `global-hotkey` spawns a background thread
            // for `Released` polling, which must not burn capture_seq or pollute the clock mapper).
            if ev.state != HotKeyState::Pressed {
                return;
            }
            let seq = paw_platform::next_capture_seq();
            let ts_ms = paw_platform::monotonic_clock_ms();
            if let Ok(mut guard) = stamped_hotkey_queue().lock() {
                if guard.len() >= 64 {
                    guard.pop_front();
                }
                guard.push_back((seq, ts_ms, ev));
            }
        }));
        q
    })
}

pub struct HotkeyController {
    _manager: GlobalHotKeyManager,
    pause_id: Option<u32>,
    meow_id: Option<u32>,
    prefs_id: Option<u32>,
    registered: Vec<HotKey>,
}

impl HotkeyController {
    pub fn new() -> Result<Self, String> {
        // Ensure capture-time event handler is installed BEFORE registering hotkeys (`P1-R7-03`)!
        let _ = stamped_hotkey_queue();
        let manager =
            GlobalHotKeyManager::new().map_err(|e| format!("GlobalHotKeyManager failed: {e}"))?;
        let mods = if cfg!(target_os = "macos") {
            Modifiers::SUPER | Modifiers::SHIFT
        } else {
            Modifiers::CONTROL | Modifiers::SHIFT
        };

        let pause_hk = HotKey::new(Some(mods), Code::KeyP);
        let meow_hk = HotKey::new(Some(mods), Code::KeyM);
        let prefs_hk = HotKey::new(Some(mods), Code::KeyO);

        let mut registered = Vec::with_capacity(3);
        let pause_id = match manager.register(pause_hk) {
            Ok(()) => {
                registered.push(pause_hk);
                Some(pause_hk.id())
            }
            Err(e) => {
                eprintln!("[PawCursor] Hotkey P registration conflict (continuing): {e}");
                None
            }
        };
        let meow_id = match manager.register(meow_hk) {
            Ok(()) => {
                registered.push(meow_hk);
                Some(meow_hk.id())
            }
            Err(e) => {
                eprintln!("[PawCursor] Hotkey M registration conflict (continuing): {e}");
                None
            }
        };
        let prefs_id = match manager.register(prefs_hk) {
            Ok(()) => {
                registered.push(prefs_hk);
                Some(prefs_hk.id())
            }
            Err(e) => {
                eprintln!("[PawCursor] Hotkey O registration conflict (continuing): {e}");
                None
            }
        };

        Ok(Self {
            _manager: manager,
            pause_id,
            meow_id,
            prefs_id,
            registered,
        })
    }

    #[allow(dead_code)]
    pub fn registered_count(&self) -> usize {
        self.registered.len()
    }

    pub fn poll_actions(&self) -> Vec<StampedHotkeyAction> {
        let raw: Vec<(u64, f64, GlobalHotKeyEvent)> = stamped_hotkey_queue()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        let mut out = Vec::with_capacity(raw.len());
        for (seq, ts_ms, ev) in raw {
            if ev.state != HotKeyState::Pressed {
                continue;
            }
            let action = if Some(ev.id) == self.pause_id {
                Some(HotkeyAction::TogglePause)
            } else if Some(ev.id) == self.meow_id {
                Some(HotkeyAction::TriggerMeow)
            } else if Some(ev.id) == self.prefs_id {
                Some(HotkeyAction::OpenPreferences)
            } else {
                None
            };
            if let Some(action) = action {
                out.push(StampedHotkeyAction { seq, ts_ms, action });
            }
        }
        out
    }
}

impl Drop for HotkeyController {
    fn drop(&mut self) {
        if !self.registered.is_empty() {
            let _ = self._manager.unregister_all(&self.registered);
        }
    }
}
