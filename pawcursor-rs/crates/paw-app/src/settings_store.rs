//! Lossless v1-compatible 14-field `paw-settings.json` persistence (RFC v2.1 Clause F4).
//!
//! - Exact v1 path compatibility (`space.aimouse.pawcursor/paw-settings.json` under macOS
//!   `~/Library/Application Support` or Windows `%APPDATA%`).
//! - Atomic write (`temp file -> sync_all -> atomic replace`) preventing partial/corrupted files on crash.
//! - Preserves ALL 14 camelCase v1 fields including `showBones` (not exposed in v2 UI) and `showPointerDot`.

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
    fn lossless_14_field_v1_json_roundtrip_preserves_show_bones_and_custom_colors() {
        let dir = temp_test_dir("roundtrip");
        let path = dir.join("paw-settings.json");

        // Exact v1 camelCase JSON payload (all 14 fields including showBones=true!)
        let v1_json = r##"{
            "speciesId": "orange-tabby",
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
        assert_eq!(loaded.species_id, "orange-tabby");
        assert_eq!(loaded.custom_primary_color.as_deref(), Some("#E67E22"));
        assert_eq!(loaded.custom_secondary_color.as_deref(), Some("#9C4A12"));
        assert_eq!(loaded.custom_eye_color.as_deref(), Some("#1A1A1A"));
        assert_eq!(loaded.size, 1.35);
        assert_eq!(loaded.follow_speed, 1.8);
        assert_eq!(loaded.follow_distance, 32.0);
        assert!(!loaded.sound_enabled);
        assert_eq!(loaded.volume, 0.45);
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
        assert_eq!(loaded.species_id, "black-cat");
        assert_eq!(loaded.size, 2.5);
        assert_eq!(loaded.volume, 0.0);
        assert_eq!(loaded.custom_primary_color, None);
        assert_eq!(loaded.language, "en");
        assert_eq!(loaded.idle_sleep_seconds, 1.6);

        let _ = fs::remove_dir_all(&dir);
    }
}
