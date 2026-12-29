//! V1-compatible `paw-settings.json` persistence (RFC v2.1 Clause F4).
//!
//! - Exact v1 path compatibility (`space.aimouse.pawcursor/paw-settings.json` under macOS
//!   `~/Library/Application Support` or Windows `%APPDATA%`).
//! - Atomic write (`temp file -> sync_all -> atomic replace`) preventing partial/corrupted files on crash.
//! - Preserves ALL 14 camelCase v1 fields including `showBones` (not exposed in v2 UI) and `showPointerDot`.
//! - Stores non-default switches and levels for each group and named sound.
//! - Keeps the active pet flat and stores inactive pets by stable species ID.

use paw_core::types::PetSettings;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const APP_IDENTIFIER: &str = "space.aimouse.pawcursor";
const SETTINGS_FILENAME: &str = "paw-settings.json";
static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Returns the canonical v1-compatible application data directory:
/// - macOS: `~/Library/Application Support/space.aimouse.pawcursor`
/// - Windows: `%APPDATA%\space.aimouse.pawcursor`
pub fn app_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")?;
        return Some(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(APP_IDENTIFIER),
        );
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return Some(PathBuf::from(appdata).join(APP_IDENTIFIER));
        }
        let profile = std::env::var_os("USERPROFILE")?;
        return Some(
            PathBuf::from(profile)
                .join("AppData")
                .join("Roaming")
                .join(APP_IDENTIFIER),
        );
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join(".config").join(APP_IDENTIFIER))
    }
}

pub fn default_settings_path() -> Option<PathBuf> {
    Some(app_data_dir()?.join(SETTINGS_FILENAME))
}

/// Loads and sanitizes `PetSettings` from `path`. Missing or corrupted files fall back cleanly
/// to `PetSettings::default()` without panicking or overwriting the user's file.
pub fn load_settings_from_path(path: &Path) -> PetSettings {
    if let Ok(raw) = fs::read_to_string(path) {
        if let Ok(mut parsed) = serde_json::from_str::<PetSettings>(&raw) {
            parsed.sanitize();
            return parsed;
        }
    }
    PetSettings::default()
}

pub fn load_settings() -> PetSettings {
    match default_settings_path() {
        Some(path) => load_settings_from_path(&path),
        None => PetSettings::default(),
    }
}

/// Atomically writes sanitized `PetSettings` to `path` using temp-file + `sync_all` + atomic replace.
pub fn save_settings_to_path(path: &Path, settings: &PetSettings) -> Result<(), String> {
    let mut sanitized = settings.clone();
    sanitized.sanitize();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all({parent:?}): {e}"))?;
    }
    let json = serde_json::to_string_pretty(&sanitized).map_err(|e| e.to_string())?;
    let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(
        "paw-settings.{}.{}.tmp",
        std::process::id(),
        seq
    ));

    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Failed to write temporary settings file: {err}"));
    }

    if let Err(err) = atomic_replace_file(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

pub fn save_settings(settings: &PetSettings) -> Result<(), String> {
    let path = default_settings_path()
        .ok_or_else(|| "Unable to resolve application config directory".to_string())?;
    save_settings_to_path(&path, settings)
}

#[cfg(target_os = "windows")]
fn atomic_replace_file(src: &Path, dst: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let src_w: Vec<u16> = src.as_os_str().encode_wide().chain(Some(0)).collect();
    let dst_w: Vec<u16> = dst.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        MoveFileExW(
            PCWSTR(src_w.as_ptr()),
            PCWSTR(dst_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
        .map_err(|e| format!("MoveFileExW atomic replace failed: {e}"))
    }
}

#[cfg(not(target_os = "windows"))]
fn atomic_replace_file(src: &Path, dst: &Path) -> Result<(), String> {
    fs::rename(src, dst).map_err(|e| format!("Atomic rename failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use paw_core::controller::SoundKind;
    use paw_core::species::{BLACK_CAT_ID, COW_CAT_ID, ORANGE_CAT_ID};
    use paw_core::types::SoundLevel;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pawcursor_m4_settings_{tag}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn switching_and_restarting_preserves_each_cats_appearance_and_voice_only() {
        let dir = temp_test_dir("species_roundtrip");
        let path = dir.join("paw-settings.json");
        let mut settings = PetSettings {
            follow_speed: 1.75,
            follow_distance: 30.,
            idle_sleep_seconds: 12.,
            volume: 0.44,
            sound_enabled: false,
            interaction_sound_enabled: false,
            interaction_volume: 0.26,
            paused: true,
            show_bones: true,
            show_pointer_dot: true,
            language: "zh".into(),
            ..PetSettings::default()
        };
        *settings.sound_mut(SoundKind::Click) = SoundLevel { enabled: false, volume: 0.41 };
        settings.sound_mut(SoundKind::Scroll).volume = 0.75;
        settings.sound_mut(SoundKind::Drag).enabled = false;
        let global = settings.clone();
        settings.custom_primary_color = Some("#123456".into());
        settings.custom_secondary_color = Some("#654321".into());
        settings.custom_eye_color = Some("#abc".into());
        settings.size = 1.7;
        settings.character_sound_enabled = false;
        settings.character_volume = 0.27;
        *settings.sound_mut(SoundKind::Meow) = SoundLevel { enabled: false, volume: 0.73 };
        settings.sound_mut(SoundKind::Purr).volume = 0.;
        settings.sound_mut(SoundKind::Dizzy).enabled = false;
        let black = settings.clone();
        settings.switch_species(ORANGE_CAT_ID);
        assert_eq!(settings.species().id, ORANGE_CAT_ID);
        assert_eq!(settings.custom_primary_color, None);
        assert_eq!(settings.custom_secondary_color, None);
        assert_eq!(settings.custom_eye_color, None);
        assert_eq!(settings.size, 1.);
        assert_eq!(settings.character_volume, 1.);
        assert!(settings.character_sound_enabled);
        for kind in [SoundKind::Meow, SoundKind::Purr, SoundKind::Dizzy] {
            assert_eq!(*settings.sound(kind), SoundLevel::default());
        }
        let orange_default = settings.clone();
        settings.custom_primary_color = Some("#DC8032".into());
        settings.custom_secondary_color = Some("#784236".into());
        settings.custom_eye_color = Some("#443322".into());
        settings.size = 0.8;
        settings.character_volume = 0.;
        settings.sound_mut(SoundKind::Meow).volume = 0.45;
        settings.sound_mut(SoundKind::Purr).enabled = false;
        settings.sound_mut(SoundKind::Dizzy).volume = 0.13;
        let orange = settings.clone();
        settings.switch_species(ORANGE_CAT_ID);
        settings.switch_species("unknown");
        assert_eq!(settings, orange);

        save_settings_to_path(&path, &settings).unwrap();
        let saved = fs::read(&path).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&saved).unwrap();
        assert_eq!(json["speciesId"], ORANGE_CAT_ID);
        assert_eq!(json["speciesSettings"].as_object().unwrap().len(), 1);
        let inactive = &json["speciesSettings"][BLACK_CAT_ID];
        assert_eq!(inactive["sounds"]["meow"]["volume"], 0.73);
        assert!(inactive["sounds"].get("click").is_none());
        assert!(inactive.get("interactionVolume").is_none());
        assert!(inactive.get("volume").is_none());
        let mut settings = load_settings_from_path(&path);
        assert_eq!(settings, orange);
        settings.switch_species(BLACK_CAT_ID);
        assert_eq!(settings.species().id, BLACK_CAT_ID);
        let mut expected = black.clone();
        expected.species_settings = settings.species_settings.clone();
        assert_eq!(settings, expected);
        save_settings_to_path(&path, &settings).unwrap();
        let mut settings = load_settings_from_path(&path);
        settings.switch_species(ORANGE_CAT_ID);
        assert_eq!(settings, orange);
        save_settings_to_path(&path, &settings).unwrap();
        assert_eq!(fs::read(&path).unwrap(), saved);
        settings.reset_active_species();
        assert_eq!(settings, orange_default);
        settings.switch_species(BLACK_CAT_ID);
        assert_eq!(settings, black);
        settings.reset_active_species();
        assert_eq!(settings, global);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn two_cat_settings_gain_a_third_profile_without_overwriting_either_archive() {
        let dir = temp_test_dir("three_species");
        let path = dir.join("paw-settings.json");
        // A file written by the previous release, before the third cat existed.
        fs::write(&path, r##"{
            "speciesId":"orange-cat","language":"zh","interactionVolume":0.34,
            "size":0.8,"customPrimaryColor":"#E88133","customSecondaryColor":"#993C10",
            "customEyeColor":"#123456","characterVolume":0.25,
            "sounds":{"meow":{"volume":0.4},"purr":{"enabled":false},"dizzy":{"volume":0.1}},
            "speciesSettings":{"black-cat":{
                "size":1.5,"customPrimaryColor":"#171717","customSecondaryColor":"#434343",
                "customEyeColor":"#EAB73C","characterSoundEnabled":false,"characterVolume":0.75,
                "sounds":{"meow":{"enabled":false},"purr":{"volume":0.9},"dizzy":{"volume":0.8}}
            }}
        }"##).unwrap();
        let mut s = load_settings_from_path(&path);
        assert_eq!(s.species().id, ORANGE_CAT_ID);
        assert_eq!(s.species_settings.len(), 1);
        s.switch_species(COW_CAT_ID);
        assert_eq!(s.species().id, COW_CAT_ID);
        assert_eq!(s.species_settings.len(), 2);
        assert_eq!(s.size, 1.);
        assert_eq!(s.custom_primary_color, None);
        assert_eq!(s.custom_secondary_color, None);
        assert_eq!(s.custom_eye_color, None);
        assert!(s.character_sound_enabled);
        assert_eq!(s.character_volume, 1.);
        for kind in [SoundKind::Meow, SoundKind::Purr, SoundKind::Dizzy] {
            assert_eq!(*s.sound(kind), SoundLevel::default());
        }

        // Change all shared effects while both older profiles are archived.
        let shared = [
            (SoundKind::Click, SoundLevel { enabled: false, volume: 0.12 }),
            (SoundKind::Scroll, SoundLevel { enabled: true, volume: 0.56 }),
            (SoundKind::Drag, SoundLevel { enabled: false, volume: 0.89 }),
        ];
        for (kind, level) in shared {
            *s.sound_mut(kind) = level;
        }
        let cow_defaults = s.clone();
        s.size = 2.1;
        s.custom_primary_color = Some("#F4F4F4".into());
        s.custom_secondary_color = Some("#202020".into());
        s.custom_eye_color = Some("#88AA11".into());
        s.character_volume = 0.;
        s.sound_mut(SoundKind::Meow).volume = 0.63;
        s.sound_mut(SoundKind::Purr).volume = 0.37;
        s.sound_mut(SoundKind::Dizzy).enabled = false;

        let restart = |s: &PetSettings| {
            save_settings_to_path(&path, s).unwrap();
            let restored = load_settings_from_path(&path);
            assert_eq!(&restored, s);
            assert_eq!(restored.language, "zh");
            assert_eq!(restored.interaction_volume, 0.34);
            for (kind, level) in shared {
                assert_eq!(*restored.sound(kind), level);
            }
            restored
        };
        let cow = restart(&s);
        let initial_file = fs::read(&path).unwrap();
        let initial: serde_json::Value = serde_json::from_slice(&initial_file).unwrap();
        for id in [BLACK_CAT_ID, ORANGE_CAT_ID, COW_CAT_ID, ORANGE_CAT_ID, BLACK_CAT_ID, COW_CAT_ID] {
            s.switch_species(id);
            s = restart(&s);
            assert_eq!(s.species().id, id);
            let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            let archive = saved["speciesSettings"].as_object().unwrap();
            assert_eq!(archive.len(), 2);
            assert!(!archive.contains_key(id));
            // Compare each profile both when flat and when stored under its ID.
            for cat in [BLACK_CAT_ID, ORANGE_CAT_ID, COW_CAT_ID] {
                let expected = if cat == COW_CAT_ID { &initial } else { &initial["speciesSettings"][cat] };
                let current = if cat == id { &saved } else { &archive[cat] };
                for key in ["size", "customPrimaryColor", "customSecondaryColor", "customEyeColor",
                            "characterSoundEnabled", "characterVolume"] {
                    assert_eq!(current[key], expected[key], "{cat} {key}");
                }
                for key in ["meow", "purr", "dizzy"] {
                    assert_eq!(current["sounds"][key], expected["sounds"][key], "{cat} {key}");
                }
            }
            for profile in archive.values() {
                for key in ["click", "scroll", "drag"] {
                    assert!(profile["sounds"].get(key).is_none());
                }
                assert!(profile.get("interactionVolume").is_none());
            }
        }
        assert_eq!(s, cow);
        assert_eq!(fs::read(&path).unwrap(), initial_file);
        s.reset_active_species();
        s = restart(&s);
        assert_eq!(s, cow_defaults);
        s.switch_species(ORANGE_CAT_ID);
        s = restart(&s);
        assert_eq!(s.species_settings.len(), 1);
        assert!(s.species_settings.contains_key(BLACK_CAT_ID));
        assert_eq!(s.custom_primary_color.as_deref(), Some("#E88133"));
        assert_eq!(s.sound(SoundKind::Meow).volume, 0.4);
        s.switch_species(BLACK_CAT_ID);
        s = restart(&s);
        assert_eq!(s.custom_eye_color.as_deref(), Some("#EAB73C"));
        assert_eq!(s.character_volume, 0.75);
        s.switch_species(COW_CAT_ID);
        assert_eq!(restart(&s), cow_defaults);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn malformed_ids_or_archives_do_not_reset_shared_or_active_settings() {
        let dir = temp_test_dir("species_recovery");
        let path = dir.join("paw-settings.json");
        for id in ["null", "7", "false", "[]", "{}", r#""retired-pet""#] {
            let raw = format!(r#"{{"speciesId":{id},"size":1.5,"language":"zh","speciesSettings":[]}}"#);
            fs::write(&path, &raw).unwrap();
            let decoded: PetSettings = serde_json::from_str(&raw).unwrap();
            assert_eq!(decoded.species_id, BLACK_CAT_ID);
            assert_eq!(decoded.size, 1.5);
            assert_eq!(decoded.language, "zh");
            assert_eq!(load_settings_from_path(&path), decoded);
        }
        fs::write(&path, r##"{
            "speciesId":"orange-cat","size":1.2,"volume":0.37,"language":"zh",
            "speciesSettings":{
                "orange-cat":{"size":2.4},
                "unknown":{"size":1.9},
                "black-cat":{
                    "customPrimaryColor":" #fac ","customSecondaryColor":77,
                    "customEyeColor":"invalid","size":7,"characterVolume":-1,
                    "characterSoundEnabled":"false","language":"en","volume":0.81,
                    "sounds":{"drag":{"enabled":false},"purr":null,
                              "meow":{"enabled":false,"volume":"bad"},"dizzy":{"volume":0.6}}
                }
            }
        }"##).unwrap();
        let mut settings = load_settings_from_path(&path);
        assert_eq!(settings.size, 1.2);
        assert_eq!(settings.species_settings.len(), 1);
        assert!(settings.species_settings.contains_key(BLACK_CAT_ID));
        settings.switch_species(BLACK_CAT_ID);
        assert_eq!(settings.custom_primary_color.as_deref(), Some("#fac"));
        assert_eq!(settings.custom_secondary_color, None);
        assert_eq!(settings.custom_eye_color, None);
        assert_eq!(settings.size, 2.5);
        assert_eq!(settings.character_volume, 0.);
        assert!(settings.character_sound_enabled);
        assert_eq!(*settings.sound(SoundKind::Meow), SoundLevel { enabled: false, volume: 1. });
        assert_eq!(*settings.sound(SoundKind::Purr), SoundLevel::default());
        assert_eq!(settings.sound(SoundKind::Dizzy).volume, 0.6);
        assert_eq!(*settings.sound(SoundKind::Drag), SoundLevel::default());
        assert_eq!(settings.language, "zh");
        assert_eq!(settings.volume, 0.37);
        settings.switch_species(ORANGE_CAT_ID);
        assert_eq!(settings.size, 1.2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn untouched_profiles_leave_the_legacy_black_cat_json_unchanged() {
        let mut settings = PetSettings::default();
        let original = serde_json::to_value(&settings).unwrap();
        assert_eq!(original.as_object().unwrap().len(), 14);
        assert!(original.get("speciesSettings").is_none());
        settings.switch_species(ORANGE_CAT_ID);
        settings.switch_species(COW_CAT_ID);
        settings.switch_species(BLACK_CAT_ID);
        assert_eq!(serde_json::to_value(settings).unwrap(), original);
    }

    #[test]
    fn item_switches_and_gains_round_trip_by_name_and_old_files_keep_their_mix() {
        let dir = temp_test_dir("sound_levels");
        let path = dir.join("paw-settings.json");
        fs::write(&path, r#"{"volume":0.39,"interactionVolume":0.62,"characterSoundEnabled":false,"language":"zh"}"#).unwrap();
        let mut s = load_settings_from_path(&path);
        for kind in SoundKind::ALL {
            assert_eq!(s.sound(kind), &Default::default());
            assert_eq!(s.sound_volume(kind), s.sound_group_volume(kind.group()));
        }
        save_settings_to_path(&path, &s).unwrap();
        let original: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(original.get("sounds").is_none());
        for (i, kind) in SoundKind::ALL.into_iter().enumerate() {
            let item = s.sound_mut(kind);
            item.enabled = i % 2 == 1;
            item.volume = [0., 0.13, 0.42, 0.55, 0.76, 0.99][i];
        }
        s.sound_enabled = false;
        save_settings_to_path(&path, &s).unwrap();
        assert_eq!(load_settings_from_path(&path), s);
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for (kind, key) in SoundKind::ALL.into_iter().zip(["click", "scroll", "drag", "meow", "purr", "dizzy"]) {
            let item = &saved["sounds"][key];
            assert_eq!(item["volume"], s.sound(kind).volume);
            assert_eq!(item["enabled"].as_bool().unwrap_or(true), s.sound(kind).enabled);
        }
        fs::write(&path, r#"{"sounds":{"drag":{"enabled":false},"purr":{"volume":-1.0},"scroll":{"volume":4.0}}}"#).unwrap();
        let partial = load_settings_from_path(&path);
        assert_eq!(partial.sound(SoundKind::Purr).volume, 0.);
        assert_eq!(partial.sound(SoundKind::Scroll).volume, 1.);
        assert!(!partial.sound(SoundKind::Drag).enabled);
        assert_eq!(partial.sound(SoundKind::Drag).volume, 1.);
        assert_eq!(partial.sound(SoundKind::Click), &Default::default());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn v1_migration_preserves_show_bones_and_custom_colors() {
        let dir = temp_test_dir("roundtrip");
        let path = dir.join("paw-settings.json");

        // Exact v1 camelCase JSON payload (all 14 fields including showBones=true!)
        let v1_json = r##"{
            "speciesId": "retired-pet",
            "customPrimaryColor": "#E67E22",
            "customSecondaryColor": "#9C4A12",
            "customEyeColor": "#1A1A1A",
            "size": 1.35,
            "followSpeed": 1.8,
            "followDistance": 32.0,
            "soundEnabled": false,
            "volume": 0.45,
            "paused": true,
            "showPointerDot": true,
            "showBones": true,
            "idleSleepSeconds": 12.5,
            "language": "zh"
        }"##;
        fs::write(&path, v1_json).unwrap();

        let mut loaded = load_settings_from_path(&path);
        assert_eq!(loaded.species_id, paw_core::species::BLACK_CAT_ID);
        assert_eq!(loaded.custom_primary_color.as_deref(), Some("#E67E22"));
        assert_eq!(loaded.custom_secondary_color.as_deref(), Some("#9C4A12"));
        assert_eq!(loaded.custom_eye_color.as_deref(), Some("#1A1A1A"));
        assert_eq!(loaded.size, 1.35);
        assert_eq!(loaded.follow_speed, 1.8);
        assert_eq!(loaded.follow_distance, 32.0);
        assert!(!loaded.sound_enabled);
        assert!(loaded.interaction_sound_enabled);
        assert!(loaded.character_sound_enabled);
        assert_eq!(loaded.volume, 0.45);
        assert_eq!(loaded.interaction_volume, 1.0);
        assert_eq!(loaded.character_volume, 1.0);
        assert!(loaded.paused);
        assert!(loaded.show_pointer_dot);
        assert!(loaded.show_bones, "RFC F4: showBones MUST be preserved on load");
        assert_eq!(loaded.idle_sleep_seconds, 12.5);
        assert_eq!(loaded.language, "zh");

        // Simulate editing UI field `size` and saving back -> showBones MUST NOT be dropped!
        loaded.size = 1.6;
        save_settings_to_path(&path, &loaded).unwrap();

        let reloaded = load_settings_from_path(&path);
        assert_eq!(reloaded, loaded);
        assert!(reloaded.show_bones, "RFC F4: showBones MUST survive save roundtrip untouched!");

        // Verify no leftover .tmp files remain after atomic replace
        let leftover_tmp = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().ends_with(".tmp"));
        assert!(!leftover_tmp, "Atomic save left temporary file behind");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sound_group_overrides_survive_reload_and_only_disabled_groups_add_keys() {
        let dir = temp_test_dir("sound_groups");
        let path = dir.join("paw-settings.json");
        for (interaction, character) in [(false, true), (true, false), (false, false), (true, true)] {
            let settings = PetSettings {
                sound_enabled: false,
                interaction_sound_enabled: interaction,
                character_sound_enabled: character,
                volume: 0.38,
                ..PetSettings::default()
            };
            save_settings_to_path(&path, &settings).unwrap();
            let saved: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert!(saved.get("interactionVolume").is_none());
            assert!(saved.get("characterVolume").is_none());
            for (key, enabled) in [
                ("interactionSoundEnabled", interaction),
                ("characterSoundEnabled", character),
            ] {
                if enabled {
                    assert!(saved.get(key).is_none());
                } else {
                    assert_eq!(saved[key], false);
                }
            }
            assert_eq!(load_settings_from_path(&path), settings);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn group_volumes_survive_restart_independently_of_language_and_mute() {
        let dir = temp_test_dir("group_volumes");
        let path = dir.join("paw-settings.json");
        for language in ["zh", "en"] {
            // The previous release saved group switches without group volumes.
            let previous = serde_json::json!({
                "language": language,
                "volume": 0.38,
                "interactionSoundEnabled": false,
                "characterSoundEnabled": false
            });
            fs::write(&path, previous.to_string()).unwrap();
            let mut settings = load_settings_from_path(&path);
            assert_eq!(settings.language, language);
            assert_eq!(settings.volume, 0.38);
            assert!(!settings.interaction_sound_enabled && !settings.character_sound_enabled);
            assert_eq!(
                (settings.interaction_volume, settings.character_volume),
                (1.0, 1.0)
            );

            settings.sound_enabled = false;
            settings.interaction_volume = 0.25;
            settings.character_volume = 0.8;
            save_settings_to_path(&path, &settings).unwrap();
            let mut reopened = load_settings_from_path(&path);
            assert_eq!(reopened, settings);

            reopened.sound_enabled = true;
            reopened.interaction_sound_enabled = true;
            reopened.character_sound_enabled = true;
            for (interaction, character) in [(0.0, 1.0), (1.0, 0.0), (0.0, 0.0), (1.0, 1.0)] {
                reopened.interaction_volume = interaction;
                reopened.character_volume = character;
                save_settings_to_path(&path, &reopened).unwrap();
                assert_eq!(load_settings_from_path(&path), reopened);
                let saved: serde_json::Value =
                    serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                assert_eq!(saved["volume"], 0.38);
                assert_eq!(saved["language"], language);
                for (key, volume) in [
                    ("interactionVolume", interaction),
                    ("characterVolume", character),
                ] {
                    if volume == 1.0 {
                        assert!(saved.get(key).is_none());
                    } else {
                        assert_eq!(saved[key], volume);
                    }
                }
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn corrupted_and_partial_json_fallback_and_sanitize_safely() {
        let dir = temp_test_dir("corrupt");
        let path = dir.join("paw-settings.json");

        // Corrupted JSON -> safe defaults without panic
        fs::write(&path, "{not valid json!!!").unwrap();
        assert_eq!(load_settings_from_path(&path), PetSettings::default());

        // Partial + out-of-range + invalid species/hex -> clamped & defaulted
        fs::write(
            &path,
            r##"{"speciesId":"dragon","size":99.0,"volume":-5.0,"customPrimaryColor":"javascript:alert(1)","language":"jp"}"##,
        )
        .unwrap();
        let loaded = load_settings_from_path(&path);
        assert_eq!(loaded.species_id, paw_core::species::BLACK_CAT_ID);
        assert_eq!(loaded.size, 2.5);
        assert_eq!(loaded.volume, 0.0);
        assert_eq!(loaded.custom_primary_color, None);
        assert_eq!(loaded.language, "en");
        assert_eq!(loaded.idle_sleep_seconds, 1.6);

        let _ = fs::remove_dir_all(&dir);
    }
}
