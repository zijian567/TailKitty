//! Native OS system tray & menu controller (zero extra event loops, ZERO undocumented `uxtheme.dll`!):
//! - macOS: `tray-icon 0.27` + `muda 0.22` (pure Cocoa `NSStatusItem` / `NSMenu`, zero Win32 UxTheme)
//! - Windows: Pure official Win32 `Shell_NotifyIconW` + `CreatePopupMenu` + `AppendMenuW` +
//!   `TrackPopupMenuEx` + `LoadImageW` (ZERO `muda`, ZERO `tray-icon`, ZERO undocumented
//!   `uxtheme.dll` ordinals 132/137 per RFC §1.2 / P1-13!).

use paw_core::controller::SoundKind;
use paw_core::species::SPECIES;

#[cfg(target_os = "macos")]
pub(crate) mod sound_menu;

const APP_NAME: &str = "TailKitty";

fn quit_label(zh: bool) -> &'static str {
    if zh { "退出 TailKitty" } else { "Quit TailKitty" }
}

#[cfg(any(target_os = "macos", test))]
const TRAY_PNG_BYTES: &[u8] = include_bytes!("../../../../assets/icons/tray.png");

#[derive(Debug, Clone, PartialEq)]
pub enum TrayAction {
    TogglePause,
    TriggerMeow,
    SetSize(f64),
    SetSpecies(&'static str),
    ToggleSound,
    ToggleInteractionSound,
    ToggleCharacterSound,
    ToggleSoundItem(SoundKind),
    SetSoundItemVolume(SoundKind, f64),
    SetVolume(f64),
    SetInteractionVolume(f64),
    SetCharacterVolume(f64),
    SetLanguage(&'static str),
    OpenPreferences,
    Quit,
}

const LANGUAGE_TITLE: &str = "中文 / English";
const LANGUAGES: [(&str, &str); 2] = [("zh", "中文"), ("en", "English")];
const MASTER_VOLUMES: [f64; 4] = [0.25, 0.50, 0.72, 1.00];
const CHANNEL_VOLUMES: [f64; 5] = [0.0, 0.25, 0.50, 0.75, 1.00];

fn language_items(language: &str) -> [(&'static str, &'static str, bool); 2] {
    let selected = if language == "zh" { "zh" } else { "en" };
    LANGUAGES.map(|(code, label)| (code, label, code == selected))
}

/// Keep each channel's saved checkmark visible even while the master sound is muted.
fn sound_channel_items(settings: &paw_core::types::PetSettings) -> [(&'static str, bool); 2] {
    let zh = settings.language == "zh";
    [
        (
            if zh { "操作音效" } else { "Interaction Sounds" },
            settings.interaction_sound_enabled,
        ),
        (
            crate::prefs_shared::character_sound_label(settings, true),
            settings.character_sound_enabled,
        ),
    ]
}

struct VolumeMenu {
    title: String,
    presets: &'static [f64],
    checked_volume: Option<f64>,
}

impl VolumeMenu {
    fn items(&self) -> impl Iterator<Item = (f64, String, bool)> + '_ {
        self.presets.iter().map(move |&value| {
            let checked = self.checked_volume.is_some_and(|volume| {
                tray_volume_preset_checked(true, volume, value)
            });
            (value, format!("{:.0}%", value * 100.0), checked)
        })
    }
}

fn volume_menus(settings: &paw_core::types::PetSettings) -> [VolumeMenu; 3] {
    use paw_core::controller::SoundGroup;

    let [(interaction, _), (character, _)] = sound_channel_items(settings);
    let channel = |label: &str, group| {
        let value = settings.sound_group_volume(group);
        VolumeMenu {
            title: format!("{label} {}%", (value * 100.0).round() as u32),
            presets: &CHANNEL_VOLUMES,
            // A preset adjusts gain only. Preserve each channel's separate on/off state.
            checked_volume: Some(value),
        }
    };
    [
        VolumeMenu {
            title: if settings.language == "zh" { "总音量" } else { "Master Volume" }.into(),
            presets: &MASTER_VOLUMES,
            checked_volume: settings.sound_enabled.then_some(settings.volume),
        },
        channel(interaction, SoundGroup::Interaction),
        channel(character, SoundGroup::Character),
    ]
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

#[cfg(any(target_os = "macos", test))]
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
    use super::sound_menu::SoundMenu;
    use super::{decode_png_rgba, StampedTrayAction, TrayAction, TRAY_PNG_BYTES};
    use muda::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
    use paw_core::types::PetSettings;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex, OnceLock};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

    fn map_menu_id(id: &str) -> Option<TrayAction> {
        match id {
            other if other.starts_with("species:") => {
                let profile = paw_core::species::species_by_id(other.strip_prefix("species:")?)?;
                Some(TrayAction::SetSpecies(profile.id))
            }
            "toggle_pause" => Some(TrayAction::TogglePause),
            "meow_now" => Some(TrayAction::TriggerMeow),
            "toggle_sound" => Some(TrayAction::ToggleSound),
            "toggle_interaction_sound" => Some(TrayAction::ToggleInteractionSound),
            "toggle_character_sound" => Some(TrayAction::ToggleCharacterSound),
            "lang:zh" => Some(TrayAction::SetLanguage("zh")),
            "lang:en" => Some(TrayAction::SetLanguage("en")),
            "open_prefs" => Some(TrayAction::OpenPreferences),
            "quit" => Some(TrayAction::Quit),
            other if other.starts_with("size:") => other
                .trim_start_matches("size:")
                .parse::<f64>()
                .ok()
                .map(TrayAction::SetSize),
            _ => {
                let (prefix, raw) = id.split_once(':')?;
                let value = raw.parse::<f64>().ok()?;
                match prefix {
                    "vol" if super::MASTER_VOLUMES.contains(&value) => Some(TrayAction::SetVolume(value)),
                    "interaction_vol" if super::CHANNEL_VOLUMES.contains(&value) => {
                        Some(TrayAction::SetInteractionVolume(value))
                    }
                    "character_vol" if super::CHANNEL_VOLUMES.contains(&value) => {
                        Some(TrayAction::SetCharacterVolume(value))
                    }
                    _ => None,
                }
            }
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
                if let Some(action) = map_menu_id(ev.id.0.as_str()) {
                    enqueue_menu_action(action);
                }
            })));
            q
        })
    }

    pub(super) fn enqueue_menu_action(action: TrayAction) {
        let seq = paw_platform::next_capture_seq();
        let ts_ms = paw_platform::monotonic_clock_ms();
        let mut queue = stamped_menu_queue().lock().unwrap_or_else(|e| e.into_inner());
        // AppKit tracks a continuous slider before the outer event pump can drain.
        // Keep the last position and never coalesce across a toggle or another row.
        if let TrayAction::SetSoundItemVolume(kind, _) = &action {
            if matches!(queue.back().map(|e| &e.action),
                Some(TrayAction::SetSoundItemVolume(previous, _)) if previous == kind)
            {
                queue.pop_back();
            }
        }
        if queue.len() >= 64 {
            queue.pop_front();
        }
        queue.push_back(StampedTrayAction { seq, ts_ms, action });
    }

    fn choice_menu(
        title: &str,
        choices: impl IntoIterator<Item = (String, String, bool)>,
    ) -> Result<Submenu, String> {
        let menu = Submenu::new(title, true);
        for (id, label, checked) in choices {
            let mark = if checked { "✓ " } else { "   " };
            menu.append(&MenuItem::with_id(id, format!("{mark}{label}"), true, None))
                .map_err(|e| e.to_string())?;
        }
        Ok(menu)
    }

    fn volume_menu(prefix: &str, volume: &super::VolumeMenu) -> Result<Submenu, String> {
        choice_menu(
            &volume.title,
            volume.items().map(|(value, label, checked)| {
                (format!("{prefix}:{value}"), label, checked)
            }),
        )
    }

    fn build_tray_menu(settings: &PetSettings, sounds: &SoundMenu) -> Result<Menu, String> {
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
            if zh { "全部静音" } else { "Mute All Sounds" }
        } else if zh {
            "解除静音"
        } else {
            "Unmute"
        };
        let prefs_lbl = if zh { format!("偏好设置… ({sc}O)") } else { format!("Preferences… ({sc}O)") };
        let quit_lbl = super::quit_label(zh);

        let toggle_pause = MenuItem::with_id("toggle_pause", pause_lbl, true, None);
        let meow_now = MenuItem::with_id("meow_now", meow_lbl, true, None);
        let sep1 = PredefinedMenuItem::separator();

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
        let [(interaction_lbl, interaction_on), (character_lbl, character_on)] =
            super::sound_channel_items(settings);
        let interaction_sound = CheckMenuItem::with_id(
            "toggle_interaction_sound", interaction_lbl, true, interaction_on, None,
        );
        let character_sound = CheckMenuItem::with_id(
            "toggle_character_sound", character_lbl, true, character_on, None,
        );
        let sep_volumes = PredefinedMenuItem::separator();
        let [master, interaction, character] = super::volume_menus(settings);
        let vol_menu = volume_menu("vol", &master)?;
        let interaction_volume = volume_menu("interaction_vol", &interaction)?;
        let character_volume = volume_menu("character_vol", &character)?;
        sounds.add_slots(&interaction_volume, &character_volume, zh)?;
        let language = choice_menu(
            super::LANGUAGE_TITLE,
            super::language_items(&settings.language).map(|(code, label, checked)| {
                (format!("lang:{code}"), label.to_string(), checked)
            }),
        )?;
        let sep2 = PredefinedMenuItem::separator();
        let open_prefs = MenuItem::with_id("open_prefs", prefs_lbl, true, None);
        let sep3 = PredefinedMenuItem::separator();
        let quit = MenuItem::with_id("quit", quit_lbl, true, None);

        let menu = Menu::new();
        // Direct choices avoid opening another submenu to switch characters.
        for profile in super::SPECIES {
            let active = profile.id == settings.species_id;
            let choice = CheckMenuItem::with_id(
                format!("species:{}", profile.id), profile.label(zh), !active, active, None,
            );
            menu.append(&choice).map_err(|e| e.to_string())?;
        }
        menu.append_items(&[
            &PredefinedMenuItem::separator(),
            &toggle_pause,
            &meow_now,
            &sep1,
            &size_menu,
            &toggle_sound,
            &interaction_sound,
            &character_sound,
            &sep_volumes,
            &vol_menu,
            &interaction_volume,
            &character_volume,
            &sep2,
            &language,
            &open_prefs,
            &sep3,
            &quit,
        ])
        .map_err(|e| e.to_string())?;
        sounds.mount(&menu, [&interaction.title, &character.title])?;
        Ok(menu)
    }

    pub struct TrayController {
        tray: TrayIcon,
        _menu: Menu,
        sounds: SoundMenu,
        last: PetSettings,
    }

    impl TrayController {
        pub fn new(settings: &PetSettings) -> Result<Self, String> {
            // Ensure capture-time MenuEvent handler is installed BEFORE building the tray (`P1-R7-03`)!
            let _ = stamped_menu_queue();
            let (rgba, w, h) = decode_png_rgba(TRAY_PNG_BYTES)?;
            let icon = Icon::from_rgba(rgba, w, h).map_err(|e| format!("Tray icon failed: {e}"))?;
            let sounds = SoundMenu::new(settings)?;
            let menu = build_tray_menu(settings, &sounds)?;
            let tray = TrayIconBuilder::new()
                .with_icon_templated(icon)
                .with_tooltip(super::APP_NAME)
                .with_menu(Box::new(menu.clone()))
                .with_menu_on_left_click(true)
                .build()
                .map_err(|e| format!("TrayIconBuilder failed: {e}"))?;
            Ok(Self { tray, _menu: menu, sounds, last: settings.clone() })
        }

        pub(crate) fn item_controls(&self) -> &SoundMenu {
            &self.sounds
        }

        pub fn sync_settings(&mut self, settings: &PetSettings) {
            self.sounds.sync(settings);
            // Individual changes only update the existing controls. Do not rebuild
            // the entire status menu for each step of a slider drag.
            let old = &self.last;
            if old.species_id == settings.species_id && old.language == settings.language
                && old.paused == settings.paused
                && old.size == settings.size && old.sound_enabled == settings.sound_enabled
                && old.interaction_sound_enabled == settings.interaction_sound_enabled
                && old.character_sound_enabled == settings.character_sound_enabled
                && old.volume == settings.volume && old.interaction_volume == settings.interaction_volume
                && old.character_volume == settings.character_volume
            {
                return;
            }
            if let Ok(next_menu) = build_tray_menu(settings, &self.sounds) {
                self.last = settings.clone();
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

    #[test]
    fn continuous_item_drags_keep_last_position_without_losing_switches_or_other_rows() {
        use paw_core::controller::SoundKind::{Click, Purr};
        use TrayAction::{SetSoundItemVolume, ToggleSoundItem};

        enqueue_menu_action(ToggleSoundItem(Click));
        for pct in 0..=100 {
            enqueue_menu_action(SetSoundItemVolume(Click, f64::from(pct) / 100.0));
        }
        enqueue_menu_action(SetSoundItemVolume(Purr, 0.37));
        enqueue_menu_action(SetSoundItemVolume(Click, 0.28));
        enqueue_menu_action(ToggleSoundItem(Click));
        enqueue_menu_action(SetSoundItemVolume(Click, 0.0));

        let edits: Vec<_> = stamped_menu_queue().lock().unwrap().drain(..).collect();
        assert!(edits.windows(2).all(|pair| pair[0].seq < pair[1].seq));
        assert_eq!(
            edits.into_iter().map(|event| event.action).collect::<Vec<_>>(),
            [
                ToggleSoundItem(Click),
                SetSoundItemVolume(Click, 1.0),
                SetSoundItemVolume(Purr, 0.37),
                SetSoundItemVolume(Click, 0.28),
                ToggleSoundItem(Click),
                SetSoundItemVolume(Click, 0.0),
            ]
        );
    }
}

/// Shared Win32 tray menu command IDs & mapper compiled on Windows AND under `cfg(test)` so
/// `P2-R2-07` verifies all Win32 command mappings (`400..=403` volume presets, sizes, actions)
/// across both macOS and Windows test runs!
#[cfg(any(target_os = "windows", test))]
mod win32_menu_map {
    use super::{TrayAction, CHANNEL_VOLUMES, LANGUAGES, MASTER_VOLUMES};
    use crate::prefs_shared::SoundLabel;
    use paw_core::controller::{SoundGroup, SoundKind};
    use paw_core::types::PetSettings;

    pub const CMD_PAUSE: usize = 101;
    pub const CMD_MEOW: usize = 102;
    pub const CMD_SOUND: usize = 103;
    pub const CMD_PREFS: usize = 104;
    pub const CMD_QUIT: usize = 105;
    pub const CMD_INTERACTION_SOUND: usize = 106;
    pub const CMD_CHARACTER_SOUND: usize = 107;
    pub const CMD_SIZE_BASE: usize = 300;
    pub const CMD_VOL_BASE: usize = 400;
    pub const CMD_INTERACTION_VOL_BASE: usize = 410;
    pub const CMD_CHARACTER_VOL_BASE: usize = 420;
    pub const CMD_LANG_BASE: usize = 500;
    pub const CMD_SPECIES_BASE: usize = 510;

    pub const SIZES: [f64; 4] = [0.75, 1.0, 1.3, 1.6];

    // Each sound owns offset 0 for its switch and 1..=101 for 0..=100%.
    // A step uses the menu's displayed percentage, so dispatch needs no mutable settings.
    const CMD_ITEM_BASE: usize = 600;
    const ITEM_STRIDE: usize = 128;

    pub struct SoundItem {
        pub label: &'static str,
        pub enabled: bool,
        pub percent: u8,
        pub toggle_cmd: usize,
    }

    impl SoundItem {
        pub fn volume_cmd(&self, percent: u8) -> usize {
            self.toggle_cmd + 1 + usize::from(percent)
        }

        pub fn step_cmd(&self, delta: i8) -> Option<usize> {
            self.percent
                .checked_add_signed(delta)
                .filter(|&value| value <= 100)
                .map(|value| self.volume_cmd(value))
        }
    }

    pub fn sound_items(settings: &PetSettings, group: SoundGroup) -> impl Iterator<Item = SoundItem> + '_ {
        SoundKind::ALL
            .into_iter()
            .enumerate()
            .filter(move |(_, kind)| kind.group() == group)
            .map(move |(index, kind)| {
                // Show the stored values even if the group or master is muted.
                let item = settings.sound(kind);
                SoundItem {
                    label: kind.label(settings.language == "zh"),
                    enabled: item.enabled,
                    percent: (item.volume.clamp(0.0, 1.0) * 100.0).round() as u8,
                    toggle_cmd: CMD_ITEM_BASE + index * ITEM_STRIDE,
                }
            })
    }

    pub fn map_win32_menu_command(cmd: usize) -> Option<TrayAction> {
        match cmd {
            CMD_PAUSE => Some(TrayAction::TogglePause),
            CMD_MEOW => Some(TrayAction::TriggerMeow),
            CMD_SOUND => Some(TrayAction::ToggleSound),
            CMD_INTERACTION_SOUND => Some(TrayAction::ToggleInteractionSound),
            CMD_CHARACTER_SOUND => Some(TrayAction::ToggleCharacterSound),
            CMD_PREFS => Some(TrayAction::OpenPreferences),
            CMD_QUIT => Some(TrayAction::Quit),
            c if (CMD_SIZE_BASE..CMD_SIZE_BASE + SIZES.len()).contains(&c) => {
                Some(TrayAction::SetSize(SIZES[c - CMD_SIZE_BASE]))
            }
            c if (CMD_VOL_BASE..CMD_VOL_BASE + MASTER_VOLUMES.len()).contains(&c) => {
                Some(TrayAction::SetVolume(MASTER_VOLUMES[c - CMD_VOL_BASE]))
            }
            c if (CMD_INTERACTION_VOL_BASE..CMD_INTERACTION_VOL_BASE + CHANNEL_VOLUMES.len()).contains(&c) => {
                Some(TrayAction::SetInteractionVolume(CHANNEL_VOLUMES[c - CMD_INTERACTION_VOL_BASE]))
            }
            c if (CMD_CHARACTER_VOL_BASE..CMD_CHARACTER_VOL_BASE + CHANNEL_VOLUMES.len()).contains(&c) => {
                Some(TrayAction::SetCharacterVolume(CHANNEL_VOLUMES[c - CMD_CHARACTER_VOL_BASE]))
            }
            c if (CMD_LANG_BASE..CMD_LANG_BASE + LANGUAGES.len()).contains(&c) => {
                Some(TrayAction::SetLanguage(LANGUAGES[c - CMD_LANG_BASE].0))
            }
            c if (CMD_SPECIES_BASE..CMD_SPECIES_BASE + super::SPECIES.len()).contains(&c) => {
                Some(TrayAction::SetSpecies(super::SPECIES[c - CMD_SPECIES_BASE].id))
            }
            c if c >= CMD_ITEM_BASE => {
                let offset = c - CMD_ITEM_BASE;
                let kind = *SoundKind::ALL.get(offset / ITEM_STRIDE)?;
                match offset % ITEM_STRIDE {
                    0 => Some(TrayAction::ToggleSoundItem(kind)),
                    n @ 1..=101 => Some(TrayAction::SetSoundItemVolume(kind, (n - 1) as f64 / 100.0)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn win32_sound_commands_keep_their_item_and_reject_unused_ids() {
            for (index, kind) in SoundKind::ALL.into_iter().enumerate() {
                let base = 600 + index * 128;
                assert_eq!(map_win32_menu_command(base), Some(TrayAction::ToggleSoundItem(kind)));
                for pct in 0..=100 {
                    assert_eq!(
                        map_win32_menu_command(base + 1 + pct),
                        Some(TrayAction::SetSoundItemVolume(kind, pct as f64 / 100.0))
                    );
                }
                for offset in 102..128 {
                    assert_eq!(map_win32_menu_command(base + offset), None);
                }
            }
            for cmd in [599, 600 + 6 * 128, usize::MAX] {
                assert_eq!(map_win32_menu_command(cmd), None);
            }
        }

        #[test]
        fn win32_sound_menus_read_fresh_levels_and_step_without_toggling() {
            let mut settings = PetSettings {
                language: "zh".into(),
                sound_enabled: false,
                interaction_sound_enabled: false,
                character_sound_enabled: false,
                ..Default::default()
            };
            for (index, kind) in SoundKind::ALL.into_iter().enumerate() {
                settings.sound_mut(kind).enabled = index % 2 == 0;
                settings.sound_mut(kind).volume = [0., 0.01, 0.37, 0.624, 0.99, 1.][index];
            }
            for group in [SoundGroup::Interaction, SoundGroup::Character] {
                let items = sound_items(&settings, group).collect::<Vec<_>>();
                assert_eq!(items.len(), 3);
                for (item, kind) in items.iter().zip(SoundKind::ALL.into_iter().filter(|k| k.group() == group)) {
                    assert_eq!(item.label, kind.label(true));
                    assert_eq!(item.enabled, settings.sound(kind).enabled);
                    assert_eq!(map_win32_menu_command(item.toggle_cmd), Some(TrayAction::ToggleSoundItem(kind)));
                    let pct = (settings.sound(kind).volume * 100.0).round() as i32;
                    assert_eq!(i32::from(item.percent), pct);
                    for delta in [-1, 1] {
                        let next = pct + i32::from(delta);
                        let expected = (0..=100).contains(&next).then_some(
                            TrayAction::SetSoundItemVolume(kind, f64::from(next) / 100.0),
                        );
                        assert_eq!(item.step_cmd(delta).and_then(map_win32_menu_command), expected);
                    }
                }
            }
            settings.language = "en".into();
            settings.sound_mut(SoundKind::Click).volume = 0.73;
            settings.sound_mut(SoundKind::Click).enabled = false;
            let click = sound_items(&settings, SoundGroup::Interaction).next().unwrap();
            assert_eq!((click.label, click.percent, click.enabled), ("Click", 73, false));
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    //! Pure official Win32 `Shell_NotifyIconW` + `CreatePopupMenu` tray implementation.
    //! Eliminates `tray-icon`/`muda` and ALL undocumented `uxtheme.dll` ordinal calls on Windows (P1-13)!

    use super::win32_menu_map::{
        map_win32_menu_command, sound_items, SoundItem, CMD_CHARACTER_SOUND, CMD_CHARACTER_VOL_BASE, CMD_INTERACTION_SOUND,
        CMD_INTERACTION_VOL_BASE, CMD_LANG_BASE, CMD_MEOW, CMD_PAUSE, CMD_PREFS, CMD_QUIT,
        CMD_SIZE_BASE, CMD_SOUND, CMD_SPECIES_BASE, CMD_VOL_BASE, SIZES,
    };
    use super::{StampedTrayAction, TrayAction};
    use paw_core::controller::SoundGroup;
    use paw_core::types::PetSettings;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::time::{Duration, Instant};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        GetLastError, SetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT,
        WPARAM,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyIcon, DestroyMenu, DestroyWindow, GetCursorPos, GetWindowLongPtrW, PostMessageW,
        GetSystemMetrics, LoadImageW, IMAGE_ICON, LR_DEFAULTCOLOR, SM_CXSMICON, SM_CYSMICON,
        RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, SetWindowLongPtrW,
        TrackPopupMenuEx, GWLP_USERDATA, HICON, HMENU, MF_CHECKED, MF_ENABLED, MF_GRAYED, MF_POPUP,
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
        let tip: Vec<u16> = super::APP_NAME.encode_utf16().collect();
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

    // The parent owns a successfully appended submenu until DestroyMenu.
    fn append_submenu(parent: HMENU, title: &str, checked: bool) -> Option<HMENU> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let title = to_wide(title);
            let flag = if checked { MF_CHECKED } else { MF_UNCHECKED };
            if AppendMenuW(parent, MF_POPUP | flag, menu.0 as usize, PCWSTR(title.as_ptr())).is_err() {
                let _ = DestroyMenu(menu);
                return None;
            }
            Some(menu)
        }
    }

    fn append_choice_menu(
        parent: HMENU,
        title: &str,
        base: usize,
        choices: impl IntoIterator<Item = (String, bool)>,
    ) -> Option<HMENU> {
        let menu = append_submenu(parent, title, false)?;
        unsafe {
            for (index, (label, checked)) in choices.into_iter().enumerate() {
                let text = to_wide(&label);
                let flag = if checked { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(menu, MF_STRING | flag, base + index, PCWSTR(text.as_ptr()));
            }
        }
        Some(menu)
    }

    fn append_sound_item(parent: HMENU, item: SoundItem) {
        let title = format!("{} {}%", item.label, item.percent);
        let Some(menu) = append_submenu(parent, &title, item.enabled) else { return };
        unsafe {
            let label = to_wide(item.label);
            let check = if item.enabled { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, MF_STRING | check, item.toggle_cmd, PCWSTR(label.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            for (label, delta) in [("−1%", -1), ("+1%", 1)] {
                let text = to_wide(label);
                let command = item.step_cmd(delta);
                let flag = if command.is_some() { MF_ENABLED } else { MF_GRAYED };
                let _ = AppendMenuW(menu, MF_STRING | flag, command.unwrap_or(0), PCWSTR(text.as_ptr()));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            for preset in super::CHANNEL_VOLUMES {
                let percent = (preset * 100.0).round() as u8;
                let text = to_wide(&format!("{percent}%"));
                let check = if item.percent == percent { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(menu, MF_STRING | check, item.volume_cmd(percent), PCWSTR(text.as_ptr()));
            }
        }
    }

    fn show_context_menu(hwnd: HWND, settings: &PetSettings) -> Option<TrayAction> {
        unsafe {
            let menu: HMENU = CreatePopupMenu().ok()?;
            let sz_menu: HMENU = CreatePopupMenu().ok()?;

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
                if zh { "全部静音" } else { "Mute All Sounds" }
            } else if zh {
                "解除静音"
            } else {
                "Unmute"
            });
            let prefs_w = to_wide(if zh { "偏好设置… (Ctrl+Shift+O)" } else { "Preferences… (Ctrl+Shift+O)" });
            let quit_w = to_wide(super::quit_label(zh));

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
            let sz_title = to_wide(if zh { "体型大小" } else { "Pet Size" });

            for (index, profile) in super::SPECIES.iter().enumerate() {
                let name = to_wide(profile.label(zh));
                let mark = if profile.id == settings.species_id { MF_CHECKED | MF_GRAYED } else { MF_UNCHECKED };
                let _ = AppendMenuW(menu, MF_STRING | mark, CMD_SPECIES_BASE + index, PCWSTR(name.as_ptr()));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_PAUSE, PCWSTR(pause_w.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, CMD_MEOW, PCWSTR(meow_w.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_POPUP, sz_menu.0 as usize, PCWSTR(sz_title.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, CMD_SOUND, PCWSTR(sound_w.as_ptr()));
            for (cmd, (label, checked)) in [CMD_INTERACTION_SOUND, CMD_CHARACTER_SOUND]
                .into_iter()
                .zip(super::sound_channel_items(settings))
            {
                let text = to_wide(label);
                let chk = if checked { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(menu, MF_STRING | chk, cmd, PCWSTR(text.as_ptr()));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            for ((base, group), volume) in [
                (CMD_VOL_BASE, None),
                (CMD_INTERACTION_VOL_BASE, Some(SoundGroup::Interaction)),
                (CMD_CHARACTER_VOL_BASE, Some(SoundGroup::Character)),
            ]
            .into_iter()
            .zip(super::volume_menus(settings))
            {
                let submenu = append_choice_menu(
                    menu,
                    &volume.title,
                    base,
                    volume.items().map(|(_, label, checked)| (label, checked)),
                );
                if let (Some(parent), Some(group)) = (submenu, group) {
                    let _ = AppendMenuW(parent, MF_SEPARATOR, 0, PCWSTR::null());
                    for item in sound_items(settings, group) {
                        append_sound_item(parent, item);
                    }
                }
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = append_choice_menu(
                menu,
                super::LANGUAGE_TITLE,
                CMD_LANG_BASE,
                super::language_items(&settings.language).map(|(_, label, checked)| {
                    (label.to_string(), checked)
                }),
            );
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
            // Request an owned, DPI-sized icon from the same group Explorer uses.
            let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| e.to_string())?;
            let hicon = unsafe {
                LoadImageW(
                    Some(hinst.into()), crate::APP_ICON_RESOURCE, IMAGE_ICON,
                    GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR,
                ).map(|handle| HICON(handle.0)).map_err(|e| format!("LoadImageW(tray) failed: {e}"))?
            };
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
    fn tray_sound_channels_keep_independent_checks_when_muted() {
        let mut settings = paw_core::types::PetSettings {
            language: "zh".into(),
            sound_enabled: false,
            interaction_sound_enabled: true,
            character_sound_enabled: false,
            ..Default::default()
        };
        assert_eq!(sound_channel_items(&settings), [("操作音效", true), ("黑猫声音", false)]);
        settings.language = "en".into();
        settings.interaction_sound_enabled = false;
        settings.character_sound_enabled = true;
        assert_eq!(
            sound_channel_items(&settings),
            [("Interaction Sounds", false), ("Cat Sounds", true)]
        );
    }

    #[test]
    fn tray_species_commands_use_the_shared_catalog_and_reject_unknown_ids() {
        for (index, profile) in SPECIES.iter().enumerate() {
            let expected = Some(TrayAction::SetSpecies(profile.id));
            let command = win32_menu_map::CMD_SPECIES_BASE + index;
            assert_eq!(win32_menu_map::map_win32_menu_command(command), expected);
            #[cfg(target_os = "macos")]
            assert_eq!(imp::map_menu_id_for_test(&format!("species:{}", profile.id)), expected);
        }
        #[cfg(target_os = "macos")]
        assert!(imp::map_menu_id_for_test("species:unknown").is_none());
        let mut settings = paw_core::types::PetSettings { language: "zh".into(), ..Default::default() };
        settings.switch_species(paw_core::species::ORANGE_CAT_ID);
        assert_eq!(sound_channel_items(&settings)[1], ("橘猫声音", true));
    }

    #[test]
    fn tray_sound_commands_dispatch_distinct_actions() {
        for (cmd, id, action) in [
            (103, "toggle_sound", TrayAction::ToggleSound),
            (106, "toggle_interaction_sound", TrayAction::ToggleInteractionSound),
            (107, "toggle_character_sound", TrayAction::ToggleCharacterSound),
        ] {
            assert_eq!(win32_menu_map::map_win32_menu_command(cmd), Some(action.clone()), "{id}");
            #[cfg(target_os = "macos")]
            assert_eq!(imp::map_menu_id_for_test(id), Some(action));
        }
    }

    #[test]
    fn tray_language_choices_keep_one_check_and_select_an_explicit_language() {
        assert_eq!(LANGUAGE_TITLE, "中文 / English");
        assert_eq!(language_items("zh"), [("zh", "中文", true), ("en", "English", false)]);
        assert_eq!(language_items("en"), [("zh", "中文", false), ("en", "English", true)]);
        for (cmd, code) in [(500, "zh"), (501, "en")] {
            let expected = Some(TrayAction::SetLanguage(code));
            assert_eq!(win32_menu_map::map_win32_menu_command(cmd), expected);
            #[cfg(target_os = "macos")]
            assert_eq!(imp::map_menu_id_for_test(&format!("lang:{code}")), expected);
        }
        assert_eq!(win32_menu_map::map_win32_menu_command(502), None);
        #[cfg(target_os = "macos")]
        assert_eq!(imp::map_menu_id_for_test("lang:unknown"), None);
    }

    #[test]
    fn tray_channel_volume_presets_are_independent_of_mute_and_channel_checks() {
        let mut settings = paw_core::types::PetSettings {
            language: "zh".into(),
            sound_enabled: false,
            interaction_sound_enabled: true,
            character_sound_enabled: false,
            interaction_volume: 0.0,
            character_volume: 0.75,
            ..Default::default()
        };
        let selected = |menu: &VolumeMenu| {
            menu.items().filter_map(|(_, label, checked)| checked.then_some(label)).collect::<Vec<_>>()
        };
        let [master, interaction, character] = volume_menus(&settings);
        assert_eq!(master.title, "总音量");
        assert!(selected(&master).is_empty());
        assert_eq!(interaction.title, "操作音效 0%");
        assert_eq!(character.title, "黑猫声音 75%");
        assert_eq!(selected(&interaction), ["0%"]);
        assert_eq!(selected(&character), ["75%"]);
        assert_eq!(sound_channel_items(&settings), [("操作音效", true), ("黑猫声音", false)]);

        settings.language = "en".into();
        settings.sound_enabled = true;
        settings.interaction_volume = 0.65;
        settings.character_volume = 1.0;
        let [master, interaction, character] = volume_menus(&settings);
        assert_eq!(master.title, "Master Volume");
        assert_eq!(selected(&master), ["72%"]);
        assert_eq!(interaction.title, "Interaction Sounds 65%");
        assert!(selected(&interaction).is_empty());
        assert_eq!(character.title, "Cat Sounds 100%");
        assert_eq!(selected(&character), ["100%"]);
        assert_eq!(sound_channel_items(&settings), [("Interaction Sounds", true), ("Cat Sounds", false)]);
    }

    #[test]
    fn tray_channel_presets_dispatch_volume_only_commands() {
        let [_, interaction, character] = volume_menus(&paw_core::types::PetSettings::default());
        for menu in [interaction, character] {
            let labels: Vec<_> = menu.items().map(|(_, label, _)| label).collect();
            assert_eq!(labels, ["0%", "25%", "50%", "75%", "100%"]);
        }
        for (i, value) in [0.0, 0.25, 0.5, 0.75, 1.0].into_iter().enumerate() {
            let interaction = Some(TrayAction::SetInteractionVolume(value));
            let character = Some(TrayAction::SetCharacterVolume(value));
            assert_eq!(win32_menu_map::map_win32_menu_command(410 + i), interaction);
            assert_eq!(win32_menu_map::map_win32_menu_command(420 + i), character);
            #[cfg(target_os = "macos")]
            {
                assert_eq!(imp::map_menu_id_for_test(&format!("interaction_vol:{value}")), interaction);
                assert_eq!(imp::map_menu_id_for_test(&format!("character_vol:{value}")), character);
            }
        }
        for cmd in [409, 415, 419, 425] {
            assert_eq!(win32_menu_map::map_win32_menu_command(cmd), None);
        }
        #[cfg(target_os = "macos")]
        for id in ["interaction_vol:0.72", "character_vol:NaN", "interaction_vol:"] {
            assert_eq!(imp::map_menu_id_for_test(id), None);
        }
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
        // Commands from a retired submenu must not dispatch a different action.
        for cmd in 200..=206 {
            assert_eq!(win32_menu_map::map_win32_menu_command(cmd), None);
        }
        assert_eq!(win32_menu_map::map_win32_menu_command(301), Some(TrayAction::SetSize(1.0)));
    }
}
