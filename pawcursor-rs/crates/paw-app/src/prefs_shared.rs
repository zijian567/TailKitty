//! Shared U2 Preferences data model, bilingual labels, coat/eye swatch presets, and `tiny-skia`
//! live pet preview & swatch tile rasterization (shared cleanly across macOS AppKit & Windows Win32).

use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
use paw_core::species::{resolve_species_str, SpeciesProfile};
use paw_core::types::{ClipId, Direction8, PetSettings, SpeciesId};
use paw_render::sticker::{RenderPetOptions, StickerRenderer};
use paw_render::CpuFrameBuffer;

pub const PREFS_WIDTH_LOGICAL: f64 = 440.0;
pub const PREFS_HEIGHT_LOGICAL: f64 = 540.0;
pub const PREVIEW_SIZE_LOGICAL: u32 = 136;
#[allow(dead_code)]
pub const SWATCH_SIZE_LOGICAL: u32 = 28;

/// Computes the fitted physical pixel dimension for a coat/eye swatch bitmap (`P2-R6-01`),
/// ensuring the rendered swatch bitmap never exceeds the fitted swatch button client dimensions
/// even on high-DPI tight displays (`1280×680 @ 200%`, `600×1024 @ 200%`).
#[allow(dead_code)]
pub fn compute_fitted_swatch_bitmap_px(dpi_scale: f64, fit: WorkAreaFit) -> u32 {
    let min_scale = fit.text_scale.min(fit.horiz_scale);
    ((SWATCH_SIZE_LOGICAL as f64) * dpi_scale.max(1.0) * min_scale)
        .round()
        .clamp(12.0, 96.0) as u32
}

/// Clamped work-area scaling & centered placement result shared between macOS AppKit and Windows
/// Win32 U2 Preferences windows (`P2-R2-03`).
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct WorkAreaFit {
    pub text_scale: f64,
    pub horiz_scale: f64,
    pub client_w: f64,
    pub client_h: f64,
    pub outer_w: f64,
    pub outer_h: f64,
    pub origin_x: f64,
    pub origin_y: f64,
}

/// Computes work-area-safe vertical (`text_scale`) & horizontal (`horiz_scale`) scale factors plus
/// centered, clamped outer window placement inside `(wa_x, wa_y, wa_w, wa_h)` while accounting for
/// exact OS non-client chrome (`chrome_w`, `chrome_h` — e.g. titlebar + borders).
pub fn compute_workarea_window_fit(
    requested_text_scale: f64,
    dpi_scale: f64,
    wa_x: f64,
    wa_y: f64,
    wa_w: f64,
    wa_h: f64,
    chrome_w: f64,
    chrome_h: f64,
) -> WorkAreaFit {
    let dpi = dpi_scale.max(1.0);
    let safe_wa_w = wa_w.max(320.0);
    let safe_wa_h = wa_h.max(320.0);
    let safe_chrome_w = chrome_w.max(0.0).min(safe_wa_w * 0.25);
    let safe_chrome_h = chrome_h.max(0.0).min(safe_wa_h * 0.25);
    let avail_client_w = (safe_wa_w - safe_chrome_w).max(240.0);
    let avail_client_h = (safe_wa_h - safe_chrome_h).max(240.0);

    let max_fit_h = (avail_client_h / (PREFS_HEIGHT_LOGICAL * dpi)).clamp(0.25, 2.0);
    let max_fit_w = (avail_client_w / (PREFS_WIDTH_LOGICAL * dpi)).clamp(0.25, 1.35);
    let req = requested_text_scale.clamp(1.0, 2.0);
    let text_scale = req.min(max_fit_h);
    let horiz_scale = text_scale.min(1.35).min(max_fit_w);

    let client_w = (PREFS_WIDTH_LOGICAL * dpi * horiz_scale)
        .round()
        .min(avail_client_w);
    let client_h = (PREFS_HEIGHT_LOGICAL * dpi * text_scale)
        .round()
        .min(avail_client_h);
    let outer_w = (client_w + safe_chrome_w).round().min(safe_wa_w);
    let outer_h = (client_h + safe_chrome_h).round().min(safe_wa_h);
    let origin_x = (wa_x + ((safe_wa_w - outer_w) * 0.5).floor())
        .clamp(wa_x, (wa_x + safe_wa_w - outer_w).max(wa_x));
    let origin_y = (wa_y + ((safe_wa_h - outer_h) * 0.5).floor())
        .clamp(wa_y, (wa_y + safe_wa_h - outer_h).max(wa_y));

    WorkAreaFit {
        text_scale,
        horiz_scale,
        client_w,
        client_h,
        outer_w,
        outer_h,
        origin_x,
        origin_y,
    }
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct CoatSwatchPreset {
    pub name_en: &'static str,
    pub name_zh: &'static str,
    pub primary: Option<&'static str>,
    pub secondary: Option<&'static str>,
    pub eye: Option<&'static str>,
    pub preview_primary_rgb: [u8; 3],
    pub preview_secondary_rgb: [u8; 3],
    pub preview_eye_rgb: [u8; 3],
}

pub const COAT_SWATCHES: [CoatSwatchPreset; 6] = [
    CoatSwatchPreset {
        name_en: "Species Default Coat",
        name_zh: "物种默认毛色",
        primary: None,
        secondary: None,
        eye: None,
        preview_primary_rgb: [0x22, 0x22, 0x26],
        preview_secondary_rgb: [0xE6, 0x91, 0x38],
        preview_eye_rgb: [0xF5, 0xC5, 0x42],
    },
    CoatSwatchPreset {
        name_en: "Midnight Obsidian",
        name_zh: "暗夜黑曜",
        primary: Some("#17171B"),
        secondary: Some("#2D2D35"),
        eye: Some("#F6C445"),
        preview_primary_rgb: [0x17, 0x17, 0x1B],
        preview_secondary_rgb: [0x2D, 0x2D, 0x35],
        preview_eye_rgb: [0xF6, 0xC4, 0x45],
    },
    CoatSwatchPreset {
        name_en: "Warm Ginger",
        name_zh: "暖阳橘猫",
        primary: Some("#E38231"),
        secondary: Some("#A44A16"),
        eye: Some("#261B12"),
        preview_primary_rgb: [0xE3, 0x82, 0x31],
        preview_secondary_rgb: [0xA4, 0x4A, 0x16],
        preview_eye_rgb: [0x26, 0x1B, 0x12],
    },
    CoatSwatchPreset {
        name_en: "Cream Milk",
        name_zh: "奶油雪团",
        primary: Some("#F2E6D8"),
        secondary: Some("#CBB7A1"),
        eye: Some("#3B78A6"),
        preview_primary_rgb: [0xF2, 0xE6, 0xD8],
        preview_secondary_rgb: [0xCB, 0xB7, 0xA1],
        preview_eye_rgb: [0x3B, 0x78, 0xA6],
    },
    CoatSwatchPreset {
        name_en: "Smoky Blue",
        name_zh: "蓝猫雾灰",
        primary: Some("#667385"),
        secondary: Some("#444E5C"),
        eye: Some("#E9B949"),
        preview_primary_rgb: [0x66, 0x73, 0x85],
        preview_secondary_rgb: [0x44, 0x4E, 0x5C],
        preview_eye_rgb: [0xE9, 0xB9, 0x49],
    },
    CoatSwatchPreset {
        name_en: "Sakura Mochi",
        name_zh: "樱花团子",
        primary: Some("#E9A8B8"),
        secondary: Some("#C5758B"),
        eye: Some("#2F2430"),
        preview_primary_rgb: [0xE9, 0xA8, 0xB8],
        preview_secondary_rgb: [0xC5, 0x75, 0x8B],
        preview_eye_rgb: [0x2F, 0x24, 0x30],
    },
];

pub const SPECIES_UI_LIST: [(SpeciesId, &str, &str); 7] = [
    (SpeciesId::BlackCat, "Black Cat", "黑猫 Black cat"),
    (SpeciesId::OrangeTabby, "Orange Striped Cat", "橘虎斑 Orange striped cat"),
    (SpeciesId::BrownDog, "Brown Dog", "棕小狗 Brown dog"),
    (SpeciesId::PugDog, "Pug", "巴哥犬 Pug"),
    (SpeciesId::Dachshund, "Dachshund", "腊肠犬 Dachshund"),
    (SpeciesId::GoldenHamster, "Golden Hamster", "金丝熊 Golden hamster"),
    (SpeciesId::GreyRabbit, "Grey Rabbit", "灰灰兔 Grey rabbit"),
];

pub fn species_index_for(species_id: &str) -> usize {
    let sp = SpeciesId::from_str(species_id).unwrap_or(SpeciesId::BlackCat);
    SPECIES_UI_LIST
        .iter()
        .position(|(id, _, _)| *id == sp)
        .unwrap_or(0)
}

/// Applies a coat/eye swatch preset while preserving all other fields (including hidden `show_bones`!).
pub fn apply_swatch_preset(settings: &mut PetSettings, preset_idx: usize) {
    let p = COAT_SWATCHES[preset_idx.min(COAT_SWATCHES.len() - 1)];
    settings.custom_primary_color = p.primary.map(|s| s.to_string());
    settings.custom_secondary_color = p.secondary.map(|s| s.to_string());
    settings.custom_eye_color = p.eye.map(|s| s.to_string());
    settings.sanitize();
}

/// Resets visible preferences to defaults while faithfully preserving BOTH v1 compatibility flags
/// (`show_bones` and `show_pointer_dot`) and current UI `language` (RFC F4 / P1-05!).
pub fn reset_defaults_preserving_hidden(settings: &mut PetSettings) {
    let keep_bones = settings.show_bones;
    let keep_dot = settings.show_pointer_dot;
    let keep_lang = settings.language.clone();
    *settings = PetSettings::default();
    settings.show_bones = keep_bones;
    settings.show_pointer_dot = keep_dot;
    settings.language = keep_lang;
    settings.sanitize();
}

/// Renders the live 3D SDF pet sticker preview into `buf` using the user's selected species,
/// custom coat/secondary/eye colors, and gentle idle breathing phase (zero external images).
pub fn render_prefs_pet_preview(
    renderer: &mut StickerRenderer,
    buf: &mut CpuFrameBuffer,
    settings: &PetSettings,
    phase: f64,
) {
    buf.clear_transparent();
    // Subtle rounded card backdrop drawn directly in premultiplied RGBA
    let pw = buf.physical_width() as i32;
    let ph = buf.physical_height() as i32;
    let radius = ((pw.min(ph) as f32) * 0.16).max(8.0);
    let data = buf.pixmap_mut().data_mut();
    for y in 0..ph {
        for x in 0..pw {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let cx = fx.clamp(radius, pw as f32 - radius);
            let cy = fy.clamp(radius, ph as f32 - radius);
            let dist = ((fx - cx).hypot(fy - cy) - radius).max(0.0);
            if dist < 1.2 {
                let cov = (1.0 - (dist / 1.2)).clamp(0.0, 1.0);
                // Soft warm neutral preview surface
                let a = (cov * 0.14 * 255.0).round() as u8;
                let rgb = ((cov * 0.14 * 128.0).round()) as u8;
                let idx = ((y * pw + x) * 4) as usize;
                data[idx] = rgb;
                data[idx + 1] = rgb;
                data[idx + 2] = rgb;
                data[idx + 3] = a;
            }
        }
    }

    let species: &SpeciesProfile = resolve_species_str(&settings.species_id);
    let pose = evaluate_clip_pose(ClipId::Idle, phase % 1.0, species, &ClipEvalDynamics::default());
    let lw = buf.logical_width() as f64;
    let lh = buf.logical_height() as f64;
    let preview_scale = (0.82 + (settings.size - 1.0) * 0.16).clamp(0.68, 1.12);
    let mut opts = RenderPetOptions::new(
        &pose,
        Direction8::DownRight.angle_rad(),
        species,
        lw * 0.5,
        lh * 0.62,
        preview_scale,
    );
    opts.custom_primary_color = settings.custom_primary_color.as_deref();
    opts.custom_secondary_color = settings.custom_secondary_color.as_deref();
    opts.custom_eye_color = settings.custom_eye_color.as_deref();
    opts.show_bones = false; // RFC F4: showBones not exposed in v2 UI
    opts.show_ground_shadow = true;
    let _ = renderer.render(buf, &opts);
}

/// Renders a crisp 3-tone circular swatch badge (`primary` coat, `secondary` accent wedge, `eye` dot)
/// via `tiny-skia` CPU pixels for accessible native U2 swatch buttons.
#[allow(dead_code)]
pub fn render_swatch_tile(buf: &mut CpuFrameBuffer, preset: CoatSwatchPreset, selected: bool) {
    buf.clear_transparent();
    let pw = buf.physical_width() as i32;
    let ph = buf.physical_height() as i32;
    let cx = (pw as f32) * 0.5;
    let cy = (ph as f32) * 0.5;
    let outer_r = (pw.min(ph) as f32) * 0.46;
    let inner_r = outer_r - if selected { 2.8 } else { 1.6 };
    let data = buf.pixmap_mut().data_mut();

    for y in 0..ph {
        for x in 0..pw {
            let dx = (x as f32 + 0.5) - cx;
            let dy = (y as f32 + 0.5) - cy;
            let d = dx.hypot(dy);
            if d > outer_r + 1.0 {
                continue;
            }
            let cov = (outer_r + 0.8 - d).clamp(0.0, 1.0);
            let rgb = if d > inner_r {
                if selected {
                    [0x0A, 0x84, 0xFF] // Native accent highlight ring
                } else {
                    [0x9A, 0x9A, 0xA2]
                }
            } else {
                // Eye accent dot at upper-right; secondary band at lower-right; primary coat elsewhere
                let eye_d = (dx - inner_r * 0.28).hypot(dy + inner_r * 0.22);
                if eye_d < inner_r * 0.24 {
                    preset.preview_eye_rgb
                } else if dx + dy > inner_r * 0.25 {
                    preset.preview_secondary_rgb
                } else {
                    preset.preview_primary_rgb
                }
            };
            let idx = ((y * pw + x) * 4) as usize;
            data[idx] = ((rgb[0] as f32) * cov).round() as u8;
            data[idx + 1] = ((rgb[1] as f32) * cov).round() as u8;
            data[idx + 2] = ((rgb[2] as f32) * cov).round() as u8;
            data[idx + 3] = (255.0 * cov).round() as u8;
        }
    }
}

/// Field-specific U2 Preferences patch (`P1-R8-02`): ensures an unrelated control change (e.g.,
/// dragging the volume slider) NEVER overwrites `paused` set by an earlier same-pump Hotkey/Tray
/// action! Full reset is represented explicitly by `PrefsDelta::ResetDefaults`.
#[derive(Debug, Clone, PartialEq)]
pub enum PrefsDelta {
    SetSpecies(String),
    SetSize(f64),
    SetSoundEnabled(bool),
    SetVolume(f64),
    SetPaused(bool),
    SetFollowSpeed(f64),
    SetFollowDistance(f64),
    SetIdleSleepSeconds(f64),
    SetShowPointerDot(bool),
    SetLanguage(String),
    ApplySwatch(usize),
    ResetDefaults,
}

pub fn apply_prefs_delta(settings: &mut PetSettings, delta: PrefsDelta) {
    match delta {
        PrefsDelta::SetSpecies(sp) => {
            settings.species_id = sp;
            settings.custom_primary_color = None;
            settings.custom_secondary_color = None;
            settings.custom_eye_color = None;
        }
        PrefsDelta::SetSize(v) => settings.size = v,
        PrefsDelta::SetSoundEnabled(v) => settings.sound_enabled = v,
        PrefsDelta::SetVolume(v) => settings.volume = v,
        PrefsDelta::SetPaused(v) => settings.paused = v,
        PrefsDelta::SetFollowSpeed(v) => settings.follow_speed = v,
        PrefsDelta::SetFollowDistance(v) => settings.follow_distance = v,
        PrefsDelta::SetIdleSleepSeconds(v) => settings.idle_sleep_seconds = v,
        PrefsDelta::SetShowPointerDot(v) => settings.show_pointer_dot = v,
        PrefsDelta::SetLanguage(lang) => settings.language = lang,
        PrefsDelta::ApplySwatch(idx) => apply_swatch_preset(settings, idx),
        PrefsDelta::ResetDefaults => reset_defaults_preserving_hidden(settings),
    }
    settings.sanitize();
}

#[derive(Debug, Clone)]
pub enum PrefsEvent {
    Delta(PrefsDelta),
    TestMeow,
    Closed,
}

/// Capture-time sequenced U2 Preferences event (`P1-R7-03`) carrying the shared process-wide
/// capture sequence and unified monotonic timestamp recorded at the exact control interaction instant.
#[derive(Debug, Clone)]
pub struct StampedPrefsEvent {
    pub seq: u64,
    pub ts_ms: f64,
    pub event: PrefsEvent,
}

impl StampedPrefsEvent {
    pub fn now(event: PrefsEvent) -> Self {
        Self {
            seq: paw_platform::next_capture_seq(),
            ts_ms: paw_platform::monotonic_clock_ms(),
            event,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swatch_and_reset_preserve_both_compat_flags_and_preview_draws_pixels() {
        // Test BOTH enabled and disabled combinations of show_bones & show_pointer_dot across reset (P1-05!)
        for &(bones, dot) in &[(true, true), (true, false), (false, true), (false, false)] {
            let mut s = PetSettings::default();
            s.show_bones = bones;
            s.show_pointer_dot = dot;
            s.size = 2.0;
            s.language = "zh".to_string();
            apply_swatch_preset(&mut s, 2);
            assert_eq!(s.custom_primary_color.as_deref(), Some("#E38231"));
            assert_eq!(s.show_bones, bones);
            assert_eq!(s.show_pointer_dot, dot);

            reset_defaults_preserving_hidden(&mut s);
            assert_eq!(s.custom_primary_color, None);
            assert_eq!(s.size, 1.0);
            assert_eq!(s.show_bones, bones, "Reset defaults must preserve showBones={bones}");
            assert_eq!(s.show_pointer_dot, dot, "Reset defaults must preserve showPointerDot={dot}");
            assert_eq!(s.language, "zh");
        }

        let s = PetSettings::default();
        let mut renderer = StickerRenderer::new();
        let mut buf = CpuFrameBuffer::new(PREVIEW_SIZE_LOGICAL, PREVIEW_SIZE_LOGICAL, 2.0);
        render_prefs_pet_preview(&mut renderer, &mut buf, &s, 0.25);
        let non_empty = buf
            .pixmap_mut()
            .data()
            .chunks_exact(4)
            .filter(|px| px[3] > 200)
            .count();
        assert!(non_empty > 500, "Live tiny-skia preview must render visible pet pixels ({non_empty})");
    }

    #[test]
    fn workarea_window_fit_clamps_size_controls_and_placement_inside_tight_displays() {
        // Verify ALL tight/high-DPI work-area scenarios from Round 4 & Round 5 (`P2-R5-01`):
        // - 1280x680 @ 125% DPI
        // - 1280x680 @ 200% DPI (previously 29px vertical overflow when floored at 0.70!)
        // - 600x1024 @ 200% DPI (previously 34px horizontal overflow when floored at 0.75!)
        for &(wa_w, wa_h, dpi_scale, req_ts) in &[
            (1280.0, 680.0, 1.25, 1.25),
            (1280.0, 680.0, 2.00, 1.25),
            (600.0, 1024.0, 2.00, 1.25),
        ] {
            let win_fit =
                compute_workarea_window_fit(req_ts, dpi_scale, 0.0, 0.0, wa_w, wa_h, 16.0, 40.0);
            assert!(
                win_fit.outer_w <= wa_w && win_fit.outer_h <= wa_h,
                "outer overflow for {wa_w}x{wa_h}@{dpi_scale}: {win_fit:?}"
            );
            assert!(win_fit.origin_x >= 0.0 && win_fit.origin_x + win_fit.outer_w <= wa_w);
            assert!(win_fit.origin_y >= 0.0 && win_fit.origin_y + win_fit.outer_h <= wa_h);
            // Reset control in prefs_windows.rs sits at x=314, w=98 (right=412), y=450, h=28 (bottom=478).
            let reset_right_px = (314.0 + 98.0) * dpi_scale * win_fit.horiz_scale;
            let reset_bottom_px = (450.0 + 28.0) * dpi_scale * win_fit.text_scale;
            assert!(
                reset_right_px <= win_fit.client_w + 0.5,
                "reset right ({reset_right_px}) overflowed client_w ({}) for {wa_w}x{wa_h}@{dpi_scale}",
                win_fit.client_w
            );
            assert!(
                reset_bottom_px <= win_fit.client_h + 0.5,
                "reset bottom ({reset_bottom_px}) overflowed client_h ({}) for {wa_w}x{wa_h}@{dpi_scale}",
                win_fit.client_h
            );
            // P2-R6-01: Fitted swatch bitmap physical size must never exceed fitted swatch button size (32x32 logical)!
            let btn_w = (32.0 * dpi_scale * win_fit.horiz_scale).round() as u32;
            let btn_h = (32.0 * dpi_scale * win_fit.text_scale).round() as u32;
            let bmp_px = compute_fitted_swatch_bitmap_px(dpi_scale, win_fit);
            assert!(
                bmp_px <= btn_w && bmp_px <= btn_h,
                "swatch bitmap ({bmp_px}px) must fit inside swatch button ({btn_w}x{btn_h}px) for {wa_w}x{wa_h}@{dpi_scale}"
            );
        }

        // Tight secondary display with non-zero origin (e.g. macOS 1024x560 visibleFrame at x=1920, y=40)
        let mac_fit = compute_workarea_window_fit(1.5, 1.0, 1920.0, 40.0, 1024.0, 560.0, 0.0, 28.0);
        assert!(mac_fit.outer_w <= 1024.0 && mac_fit.outer_h <= 560.0);
        assert!(mac_fit.origin_x >= 1920.0 && mac_fit.origin_x + mac_fit.outer_w <= 1920.0 + 1024.0);
        assert!(mac_fit.origin_y >= 40.0 && mac_fit.origin_y + mac_fit.outer_h <= 40.0 + 560.0);
        assert!(mac_fit.client_h <= 532.0);
    }
}
