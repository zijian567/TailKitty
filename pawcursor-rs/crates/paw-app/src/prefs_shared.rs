//! Shared U2 Preferences data model, bilingual labels, coat/eye swatch presets, and `tiny-skia`
//! live pet preview & swatch tile rasterization (shared cleanly across macOS AppKit & Windows Win32).

use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
use paw_core::controller::{SoundEvent, SoundGroup};
pub use paw_core::controller::SoundKind as SoundSample;
use paw_core::species::{CoatPattern, COW_CAT_ID, ORANGE_CAT_ID, RENDER_SCALE};
#[cfg(test)]
use paw_core::species::BLACK_CAT;
use paw_core::types::{ClipId, Direction8, PetSettings};
use paw_render::sticker::{RenderPetOptions, StickerRenderer};
use paw_render::CpuFrameBuffer;
use std::time::{Duration, Instant};

pub fn preferences_title(zh: bool) -> &'static str {
    if zh { "TailKitty 偏好设置" } else { "TailKitty Preferences" }
}

pub const PREFS_WIDTH_LOGICAL: f64 = 480.0;
pub const PREFS_HEIGHT_LOGICAL: f64 = 666.0;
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

    let max_fit_h = (avail_client_h / (PREFS_HEIGHT_LOGICAL * dpi)).min(2.0);
    let max_fit_w = (avail_client_w / (PREFS_WIDTH_LOGICAL * dpi)).min(1.35);
    let req = requested_text_scale.clamp(1.0, 2.0);
    let text_scale = req.min(max_fit_h);
    // Short screens can still use the available width for the two sound columns.
    let horiz_scale = req.min(1.35).min(max_fit_w);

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
    pub eye: Option<&'static str>,
    pub preview_primary_rgb: [u8; 3],
    pub preview_eye_rgb: [u8; 3],
}

impl CoatSwatchPreset {
    pub fn matches(&self, settings: &PetSettings) -> bool {
        settings.custom_primary_color.as_deref() == self.primary
            && settings.custom_eye_color.as_deref() == self.eye
    }
}

pub const COAT_SWATCHES: [CoatSwatchPreset; 5] = [
    CoatSwatchPreset {
        name_en: "Black Cat Default",
        name_zh: "黑猫默认配色",
        primary: None,
        eye: None,
        preview_primary_rgb: [0x05, 0x05, 0x05],
        preview_eye_rgb: [0xEA, 0xB7, 0x3C],
    },
    CoatSwatchPreset {
        name_en: "Midnight Obsidian",
        name_zh: "暗夜黑曜",
        primary: Some("#17171B"),
        eye: Some("#F6C445"),
        preview_primary_rgb: [0x17, 0x17, 0x1B],
        preview_eye_rgb: [0xF6, 0xC4, 0x45],
    },
    CoatSwatchPreset {
        name_en: "Cream Milk",
        name_zh: "奶油雪团",
        primary: Some("#F2E6D8"),
        eye: Some("#3B78A6"),
        preview_primary_rgb: [0xF2, 0xE6, 0xD8],
        preview_eye_rgb: [0x3B, 0x78, 0xA6],
    },
    CoatSwatchPreset {
        name_en: "Smoky Blue",
        name_zh: "雾灰蓝",
        primary: Some("#667385"),
        eye: Some("#E9B949"),
        preview_primary_rgb: [0x66, 0x73, 0x85],
        preview_eye_rgb: [0xE9, 0xB9, 0x49],
    },
    CoatSwatchPreset {
        name_en: "Sakura Mochi",
        name_zh: "樱花团子",
        primary: Some("#E9A8B8"),
        eye: Some("#2F2430"),
        preview_primary_rgb: [0xE9, 0xA8, 0xB8],
        preview_eye_rgb: [0x2F, 0x24, 0x30],
    },
];

const ORANGE_SWATCHES: [CoatSwatchPreset; 5] = [
    CoatSwatchPreset {
        name_en: "Orange Cat Default",
        name_zh: "橘猫默认配色",
        primary: None,
        eye: None,
        preview_primary_rgb: [0xF3, 0x97, 0x39],
        preview_eye_rgb: [0x23, 0x66, 0x53],
    },
    CoatSwatchPreset {
        name_en: "Honey",
        name_zh: "蜂蜜金",
        primary: Some("#F7BA56"),
        eye: Some("#385C75"),
        preview_primary_rgb: [0xF7, 0xBA, 0x56],
        preview_eye_rgb: [0x38, 0x5C, 0x75],
    },
    CoatSwatchPreset {
        name_en: "Apricot",
        name_zh: "杏仁奶",
        primary: Some("#FFDBAD"),
        eye: Some("#327882"),
        preview_primary_rgb: [0xFF, 0xDB, 0xAD],
        preview_eye_rgb: [0x32, 0x78, 0x82],
    },
    CoatSwatchPreset {
        name_en: "Cinnamon",
        name_zh: "肉桂棕",
        primary: Some("#C77241"),
        eye: Some("#F9D17C"),
        preview_primary_rgb: [0xC7, 0x72, 0x41],
        preview_eye_rgb: [0xF9, 0xD1, 0x7C],
    },
    CoatSwatchPreset {
        name_en: "Peach",
        name_zh: "蜜桃橘",
        primary: Some("#FAAF89"),
        eye: Some("#684638"),
        preview_primary_rgb: [0xFA, 0xAF, 0x89],
        preview_eye_rgb: [0x68, 0x46, 0x38],
    },
];

const COW_SWATCHES: [CoatSwatchPreset; 5] = [
    CoatSwatchPreset {
        name_en: "Cow Cat Default",
        name_zh: "奶牛猫默认配色",
        primary: None,
        eye: None,
        preview_primary_rgb: [0x19, 0x19, 0x1F],
        preview_eye_rgb: [0xDC, 0xA0, 0x33],
    },
    CoatSwatchPreset {
        name_en: "Ink",
        name_zh: "墨黑",
        primary: Some("#0F1217"),
        eye: Some("#8CC792"),
        preview_primary_rgb: [0x0F, 0x12, 0x17],
        preview_eye_rgb: [0x8C, 0xC7, 0x92],
    },
    CoatSwatchPreset {
        name_en: "Slate",
        name_zh: "岩灰",
        primary: Some("#404653"),
        eye: Some("#8ABFDE"),
        preview_primary_rgb: [0x40, 0x46, 0x53],
        preview_eye_rgb: [0x8A, 0xBF, 0xDE],
    },
    CoatSwatchPreset {
        name_en: "Cocoa",
        name_zh: "可可",
        primary: Some("#553B36"),
        eye: Some("#DDB872"),
        preview_primary_rgb: [0x55, 0x3B, 0x36],
        preview_eye_rgb: [0xDD, 0xB8, 0x72],
    },
    CoatSwatchPreset {
        name_en: "Blueberry",
        name_zh: "蓝莓",
        primary: Some("#363455"),
        eye: Some("#CBACE7"),
        preview_primary_rgb: [0x36, 0x34, 0x55],
        preview_eye_rgb: [0xCB, 0xAC, 0xE7],
    },
];

pub fn coat_swatches(settings: &PetSettings) -> &'static [CoatSwatchPreset; COAT_SWATCHES.len()] {
    match settings.species().coat {
        CoatPattern::Tabby => &ORANGE_SWATCHES,
        CoatPattern::Piebald => &COW_SWATCHES,
        CoatPattern::Solid => &COAT_SWATCHES,
    }
}

/// Applies a coat/eye swatch preset while preserving all other fields (including hidden `show_bones`!).
pub fn apply_swatch_preset(settings: &mut PetSettings, preset_idx: usize) {
    let p = coat_swatches(settings)[preset_idx.min(COAT_SWATCHES.len() - 1)];
    settings.custom_primary_color = p.primary.map(|s| s.to_string());
    settings.custom_eye_color = p.eye.map(|s| s.to_string());
    settings.sanitize();
}

/// Resets visible preferences to defaults while faithfully preserving BOTH v1 compatibility flags
/// (`show_bones` and `show_pointer_dot`) and current UI `language` (RFC F4 / P1-05!).
pub fn reset_defaults_preserving_hidden(settings: &mut PetSettings) {
    // Reset the visible shared controls and current pet only. Hidden profiles
    // are never overwritten by a reset while looking at a different cat.
    *settings = PetSettings {
        species_id: std::mem::take(&mut settings.species_id),
        species_settings: std::mem::take(&mut settings.species_settings),
        show_bones: settings.show_bones,
        show_pointer_dot: settings.show_pointer_dot,
        language: std::mem::take(&mut settings.language),
        ..PetSettings::default()
    };
    settings.sanitize();
}

/// Renders the selected pet with the selected coat and eye colors.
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

    let species = settings.species();
    let pose = evaluate_clip_pose(ClipId::Idle, phase % 1.0, species, &ClipEvalDynamics::default());
    let lw = buf.logical_width() as f64;
    let lh = buf.logical_height() as f64;
    // Keep the feet on a fixed baseline while the head and tail move. The preview
    // compresses the size range to fit the whole pet in its 136-point square.
    let preview_scale = RENDER_SCALE * (0.68 + (settings.size - 1.0) * 0.10);
    let baseline = lh * 0.5 + 17.0 * preview_scale;
    // Turn the piebald slightly toward the viewer so the blaze and both eyes are visible.
    let angle = if species.coat == CoatPattern::Piebald {
        Direction8::Down.angle_rad() + std::f64::consts::FRAC_PI_8
    } else {
        Direction8::DownLeft.angle_rad()
    };
    let mut opts = RenderPetOptions::new(
        &pose,
        angle,
        species,
        lw * 0.5,
        baseline,
        preview_scale,
    );
    opts.custom_primary_color = settings.custom_primary_color.as_deref();
    opts.custom_eye_color = settings.custom_eye_color.as_deref();
    opts.show_bones = false; // RFC F4: showBones not exposed in v2 UI
    opts.show_ground_shadow = true;
    let _ = renderer.render(buf, &opts);
}

/// Draws the coat color and eye accent for the accessible native swatch buttons.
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
                let eye_d = (dx - inner_r * 0.28).hypot(dy + inner_r * 0.22);
                if eye_d < inner_r * 0.24 {
                    preset.preview_eye_rgb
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

/// Use the same fixed labels and percentage rounding in both native windows.
pub fn character_sound_label(settings: &PetSettings, menu: bool) -> &'static str {
    match (settings.species().id, settings.language.as_str(), menu) {
        (COW_CAT_ID, "zh", _) => "奶牛猫声音",
        (COW_CAT_ID, _, true) => "Cow Cat Sounds",
        (COW_CAT_ID, _, false) => "Cow Cat sounds",
        (ORANGE_CAT_ID, "zh", _) => "橘猫声音",
        (ORANGE_CAT_ID, _, true) => "Orange Cat Sounds",
        (ORANGE_CAT_ID, _, false) => "Orange Cat sounds",
        (_, "zh", _) => "黑猫声音",
        (_, _, true) => "Cat Sounds",
        _ => "Cat sounds",
    }
}

pub fn sound_group_titles(settings: &PetSettings) -> [String; 2] {
    let zh = settings.language == "zh";
    let interaction = if zh { "操作音效" } else { "Interaction sounds" };
    let character = character_sound_label(settings, false);
    let percent = |value: f64| (value * 100.0).round() as u32;
    [
        format!("{interaction} {}%", percent(settings.interaction_volume)),
        format!("{character} {}%", percent(settings.character_volume)),
    ]
}

/// Field-specific U2 Preferences patch (`P1-R8-02`): ensures an unrelated control change (e.g.,
/// dragging the volume slider) NEVER overwrites `paused` set by an earlier same-pump Hotkey/Tray
/// action! Full reset is represented explicitly by `PrefsDelta::ResetDefaults`.
#[derive(Debug, Clone, PartialEq)]
pub enum PrefsDelta {
    SetSpecies(&'static str),
    SetSize(f64),
    SetSoundEnabled(bool),
    SetInteractionSoundEnabled(bool),
    SetCharacterSoundEnabled(bool),
    SetVolume(f64),
    SetInteractionVolume(f64),
    SetCharacterVolume(f64),
    SetSoundItemEnabled(SoundSample, bool),
    SetSoundItemVolume(SoundSample, f64),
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
        PrefsDelta::SetSpecies(id) => settings.switch_species(id),
        PrefsDelta::SetSize(v) => settings.size = v,
        PrefsDelta::SetSoundEnabled(v) => settings.sound_enabled = v,
        PrefsDelta::SetInteractionSoundEnabled(v) => settings.interaction_sound_enabled = v,
        PrefsDelta::SetCharacterSoundEnabled(v) => settings.character_sound_enabled = v,
        PrefsDelta::SetVolume(v) => settings.volume = v,
        PrefsDelta::SetInteractionVolume(v) => settings.interaction_volume = v,
        PrefsDelta::SetCharacterVolume(v) => settings.character_volume = v,
        PrefsDelta::SetSoundItemEnabled(item, enabled) => settings.sound_mut(item).enabled = enabled,
        PrefsDelta::SetSoundItemVolume(item, level) => settings.sound_mut(item).volume = level,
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

/// Shared presentation of the six live sounds in the two native windows.
pub trait SoundLabel {
    fn label(self, zh: bool) -> &'static str;
    fn repeat_after(self) -> Duration;
}

impl SoundLabel for SoundSample {
    fn label(self, zh: bool) -> &'static str {
        let (chinese, english) = match self {
            Self::Click => ("点击", "Click"),
            Self::Scroll => ("滚轮", "Scroll"),
            Self::Drag => ("拖拽", "Drag"),
            Self::Meow => ("猫叫", "Meow"),
            Self::Purr => ("呼噜", "Purr"),
            Self::Dizzy => ("转晕", "Dizzy"),
        };
        if zh { chinese } else { english }
    }

    // Let the whole envelope finish before repeating it during a drag.
    fn repeat_after(self) -> Duration {
        Duration::from_millis(match self {
            Self::Click => 155,
            Self::Scroll => 350,
            Self::Drag => 220,
            Self::Meow => 500,
            Self::Purr => 1_400,
            Self::Dizzy => 650,
        })
    }
}

type PreviewSink = Box<dyn FnMut(&PetSettings, Option<SoundEvent>)>;

/// Only explicit preferences actions send previews. Remember the chosen sound
/// per group for this window, separately from the user's persisted switches.
#[derive(Default)]
pub struct SoundPreview {
    sink: Option<PreviewSink>,
    choices: [Option<SoundSample>; 2],
    selected: Option<SoundSample>,
    last_started: Option<Instant>,
    last_species: Option<&'static str>,
}

impl SoundPreview {
    pub fn new(sink: impl FnMut(&PetSettings, Option<SoundEvent>) + 'static) -> Self {
        Self { sink: Some(Box::new(sink)), ..Self::default() }
    }

    // A status menu can stay open after a checkbox action. Immediately stop
    // any active sound which just became muted, without starting a sample.
    pub fn update_switches(&mut self, settings: &PetSettings) {
        if let Some(sink) = &mut self.sink {
            sink(settings, None);
        }
    }

    pub fn can_preview(settings: &PetSettings, sample: SoundSample) -> bool {
        !settings.paused && settings.volume > 0.0 && settings.sound_volume(sample) > 0.0
    }

    pub fn press(&mut self, settings: &PetSettings, sample: SoundSample) {
        if Self::can_preview(settings, sample) {
            self.last_started = None;
            self.play_sample(settings, sample, Instant::now());
        }
    }

    /// An item slider must never substitute a sibling, even when dragged to zero.
    pub fn play_item(&mut self, settings: &PetSettings, sample: SoundSample) {
        self.play_sample(settings, sample, Instant::now());
    }

    pub fn play(&mut self, settings: &PetSettings, group: Option<SoundGroup>) {
        self.play_at(settings, group, Instant::now());
    }

    fn play_at(&mut self, settings: &PetSettings, group: Option<SoundGroup>, now: Instant) {
        let choose = |group: SoundGroup| {
            let samples = SoundSample::ALL.into_iter().filter(|s| s.group() == group);
            self.choices[group as usize]
                .filter(|s| settings.sound_volume(*s) > 0.0)
                .or_else(|| samples.clone().find(|s| settings.sound_is_enabled(*s)))
                .or_else(|| samples.clone().find(|s| settings.sound_volume(*s) > 0.0))
        };
        // Keep the chosen preview even if the corresponding live sound is muted.
        // On first use, the master prefers a normally audible group.
        let sample = if let Some(group) = group {
            choose(group)
        } else {
            let groups = [SoundGroup::Character, SoundGroup::Interaction];
            self.selected
                .filter(|s| settings.sound_volume(*s) > 0.0)
                .or_else(|| groups.into_iter().filter_map(choose).find(|s| settings.sound_is_enabled(*s)))
                .or_else(|| groups.into_iter().find_map(choose))
        };
        if let Some(sample) = sample {
            self.play_sample(settings, sample, now);
        } else {
            self.last_started = None;
            if let Some(sink) = &mut self.sink {
                sink(settings, None);
            }
        }
    }

    fn play_sample(&mut self, settings: &PetSettings, sample: SoundSample, now: Instant) {
        let Some(sink) = &mut self.sink else { return };
        let event = if !Self::can_preview(settings, sample) {
            self.last_started = None;
            None
        } else if self.selected == Some(sample)
            && (sample.group() == SoundGroup::Interaction || self.last_species == Some(settings.species().id))
            && self.last_started.is_some_and(|at| {
            now.saturating_duration_since(at) < sample.repeat_after()
        }) {
            None
        } else {
            self.selected = Some(sample);
            self.choices[sample.group() as usize] = Some(sample);
            self.last_started = Some(now);
            self.last_species = Some(settings.species().id);
            Some(sample.event_for(settings.species()))
        };
        // Publish every gain change, even during the gap between repeated samples.
        sink(settings, event);
    }
}

#[derive(Debug, Clone)]
pub enum PrefsEvent {
    Delta(PrefsDelta),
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
    fn each_item_previews_under_three_muted_switches_and_never_changes_a_sibling() {
        let mut s = PetSettings {
            sound_enabled: false,
            character_sound_enabled: false,
            interaction_sound_enabled: false,
            ..PetSettings::default()
        };
        let last = std::rc::Rc::new(std::cell::Cell::new(None));
        let out = last.clone();
        let mut preview = SoundPreview::new(move |settings, event| {
            if let Some(ev) = event {
                assert!(!settings.sound_is_enabled(ev.kind()));
            }
            out.set(event);
        });
        for kind in SoundSample::ALL {
            let before = s.clone();
            apply_prefs_delta(&mut s, PrefsDelta::SetSoundItemEnabled(kind, false));
            apply_prefs_delta(&mut s, PrefsDelta::SetSoundItemVolume(kind, 0.37));
            preview.play_item(&s, kind);
            assert_eq!(last.take(), Some(kind.event()));
            preview.press(&s, kind);
            assert_eq!(last.take(), Some(kind.event()));
            preview.play_at(&s, Some(kind.group()), Instant::now() + Duration::from_secs(2));
            assert_eq!(last.take(), Some(kind.event()));
            apply_prefs_delta(&mut s, PrefsDelta::SetSoundItemVolume(kind, 0.));
            preview.play_item(&s, kind);
            assert_eq!(last.take(), None);
            assert!(!SoundPreview::can_preview(&s, kind));
            *s.sound_mut(kind) = *before.sound(kind);
            assert_eq!(s, before);
        }
    }

    #[test]
    fn zero_item_does_not_silence_group_and_master_previews_of_other_items() {
        let mut settings = PetSettings::default();
        let last = std::rc::Rc::new(std::cell::Cell::new(None));
        let out = last.clone();
        let mut preview = SoundPreview::new(move |_, event| out.set(event));
        preview.press(&settings, SoundSample::Click);
        settings.sound_mut(SoundSample::Click).volume = 0.;
        preview.play_item(&settings, SoundSample::Click);
        assert_eq!(last.take(), None);
        preview.play(&settings, Some(SoundGroup::Interaction));
        assert_eq!(last.take(), Some(SoundEvent::Roll));
        preview.play_at(&settings, None, Instant::now() + Duration::from_secs(1));
        assert_eq!(last.take(), Some(SoundEvent::Roll));
    }

    #[test]
    fn continuous_drag_updates_gain_on_every_step_without_stacking_samples() {
        for (group, expected) in [(SoundGroup::Interaction, 7), (SoundGroup::Character, 2)] {
            let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let saved = log.clone();
            let mut preview = SoundPreview::new(move |s, event| {
                saved.borrow_mut().push((s.sound_group_volume(group), event));
            });
            let mut settings = PetSettings::default();
            let start = Instant::now();
            for i in 0..=100 {
                let level = 1.0 - i as f64 / 100.0;
                match group {
                    SoundGroup::Interaction => settings.interaction_volume = level,
                    SoundGroup::Character => settings.character_volume = level,
                }
                preview.play_at(&settings, Some(group), start + Duration::from_millis(i * 10));
            }
            let calls = log.borrow();
            assert_eq!(calls.len(), 101);
            assert_eq!(calls.last(), Some(&(0., None)));
            let sounds: Vec<_> = calls.iter().filter_map(|x| x.1).collect();
            assert_eq!(sounds.len(), expected);
            assert!(sounds.iter().all(|event| event.group() == group));
        }
    }

    #[test]
    fn six_samples_do_not_change_any_mute_combination() {
        use paw_core::rig3d::PawSide;
        use SoundEvent::*;
        let expected = [
            PawTap { side: PawSide::Left },
            Roll,
            YarnRub,
            Vocal { pitch_factor: BLACK_CAT.vocal_pitch_factor, quiet: false },
            Purr { duration_sec: 1.3 },
            Dizzy,
        ];
        for bits in 0..8 {
            let settings = PetSettings {
                sound_enabled: bits & 1 != 0,
                interaction_sound_enabled: bits & 2 != 0,
                character_sound_enabled: bits & 4 != 0,
                volume: 0.39,
                interaction_volume: 0.64,
                character_volume: 0.33,
                ..PetSettings::default()
            };
            let original = settings.clone();
            let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let saved = log.clone();
            let mut preview = SoundPreview::new(move |s, event| {
                assert_eq!(*s, original);
                saved.borrow_mut().push(event.unwrap());
            });
            for sample in SoundSample::ALL {
                preview.press(&settings, sample);
            }
            assert_eq!(*log.borrow(), expected);
            preview.press(&settings, SoundSample::Dizzy);
            assert_eq!(log.borrow().len(), 7);
        }
    }

    #[test]
    fn master_keeps_the_chosen_sample_across_zero_even_with_all_switches_off() {
        let mut settings = PetSettings {
            sound_enabled: false,
            character_sound_enabled: false,
            interaction_sound_enabled: false,
            ..PetSettings::default()
        };
        let last = std::rc::Rc::new(std::cell::Cell::new(None));
        let out = last.clone();
        let mut preview = SoundPreview::new(move |_, event| out.set(event));
        preview.press(&settings, SoundSample::Drag);
        assert_eq!(last.take(), Some(SoundEvent::YarnRub));
        settings.volume = 0.;
        preview.play(&settings, None);
        assert_eq!(last.take(), None);
        settings.volume = 0.01;
        preview.play(&settings, None);
        assert_eq!(last.take(), Some(SoundEvent::YarnRub));
    }

    #[test]
    fn sliders_follow_each_groups_sample_and_zero_and_pause_remain_silent() {
        use SoundGroup::{Character, Interaction};
        let last = std::rc::Rc::new(std::cell::Cell::new(None));
        let out = last.clone();
        let mut preview = SoundPreview::new(move |_, event| out.set(event));
        let settings = PetSettings {
            sound_enabled: false,
            character_sound_enabled: false,
            interaction_sound_enabled: false,
            ..PetSettings::default()
        };
        preview.press(&settings, SoundSample::Scroll);
        preview.press(&settings, SoundSample::Purr);
        let now = Instant::now();
        preview.play_at(&settings, None, now + Duration::from_secs(2));
        assert_eq!(last.take(), Some(SoundSample::Purr.event()));
        preview.play_at(&settings, Some(Interaction), now + Duration::from_secs(3));
        assert_eq!(last.take(), Some(SoundEvent::Roll));
        preview.play_at(&settings, None, now + Duration::from_secs(4));
        assert_eq!(last.take(), Some(SoundEvent::Roll));
        preview.play_at(&settings, Some(Character), now + Duration::from_secs(5));
        assert_eq!(last.take(), Some(SoundSample::Purr.event()));
        for muted in [
            PetSettings { character_volume: 0., ..settings.clone() },
            PetSettings { volume: 0., ..settings.clone() },
            PetSettings { paused: true, ..settings.clone() },
        ] {
            preview.press(&muted, SoundSample::Meow);
            assert_eq!(last.take(), None);
            preview.play(&muted, Some(Character));
            assert_eq!(last.take(), None);
        }
        preview.play(&settings, Some(Character));
        assert_eq!(last.take(), Some(SoundSample::Purr.event()));
    }

    #[test]
    fn species_switch_refreshes_preview_palette_voice_and_retains_other_profile_on_reset() {
        let mut s = PetSettings { language: "zh".into(), ..PetSettings::default() };
        let mut renderer = StickerRenderer::new();
        let mut buf = CpuFrameBuffer::new(PREVIEW_SIZE_LOGICAL, PREVIEW_SIZE_LOGICAL, 2.);
        let mut pixels = |s: &PetSettings| {
            render_prefs_pet_preview(&mut renderer, &mut buf, s, 0.25);
            buf.rgba_bytes().to_vec()
        };
        let black = pixels(&s);
        let last = std::rc::Rc::new(std::cell::Cell::new(None));
        let out = last.clone();
        let mut preview = SoundPreview::new(move |_, event| out.set(event));
        preview.play_item(&s, SoundSample::Meow);
        let black_voice = last.take().unwrap();
        apply_prefs_delta(&mut s, PrefsDelta::SetSpecies(ORANGE_CAT_ID));
        assert_ne!(black, pixels(&s));
        assert_eq!(sound_group_titles(&s)[1], "橘猫声音 100%");
        preview.play_item(&s, SoundSample::Meow);
        let orange_voice = last.take().unwrap();
        assert_ne!(orange_voice, black_voice);
        assert_eq!(orange_voice, SoundSample::Meow.event_for(s.species()));
        for (idx, swatch) in coat_swatches(&s).iter().enumerate() {
            apply_swatch_preset(&mut s, idx);
            assert!(swatch.matches(&s));
            let hex = |rgb: [u8; 3]| format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
            assert_eq!(hex(swatch.preview_primary_rgb), swatch.primary.unwrap_or(s.species().primary_color));
            assert_eq!(hex(swatch.preview_eye_rgb), swatch.eye.unwrap_or(s.species().eye_ring_color));
        }
        s.size = 1.3;
        s.character_volume = 0.34;
        let orange = pixels(&s);
        apply_prefs_delta(&mut s, PrefsDelta::SetSpecies(COW_CAT_ID));
        let cow = pixels(&s);
        assert_ne!(cow, black);
        assert_ne!(cow, orange);
        assert_eq!(sound_group_titles(&s)[1], "奶牛猫声音 100%");
        preview.play_item(&s, SoundSample::Meow);
        let voice = last.take().unwrap();
        assert_ne!(voice, black_voice);
        assert_ne!(voice, orange_voice);
        assert_eq!(voice, SoundSample::Meow.event_for(s.species()));
        apply_swatch_preset(&mut s, 2);
        let recolored = pixels(&s);
        assert_ne!(cow, recolored);
        apply_prefs_delta(&mut s, PrefsDelta::SetSpecies(BLACK_CAT.id));
        assert_eq!(pixels(&s), black);
        apply_prefs_delta(&mut s, PrefsDelta::ResetDefaults);
        apply_prefs_delta(&mut s, PrefsDelta::SetSpecies(ORANGE_CAT_ID));
        assert_eq!(s.character_volume, 0.34);
        assert_eq!(pixels(&s), orange);
        apply_prefs_delta(&mut s, PrefsDelta::SetSpecies(COW_CAT_ID));
        assert_eq!(pixels(&s), recolored);
        apply_prefs_delta(&mut s, PrefsDelta::SetSpecies(ORANGE_CAT_ID));
        apply_prefs_delta(&mut s, PrefsDelta::ResetDefaults);
        assert_eq!(s.species_id, ORANGE_CAT_ID);
        assert_eq!(s.custom_primary_color, None);
    }

    #[test]
    fn swatches_only_change_the_visible_coat_and_eye_colors() {
        let mut settings = PetSettings {
            custom_secondary_color: Some("#914726".to_owned()),
            ..PetSettings::default()
        };
        for (idx, swatch) in COAT_SWATCHES.iter().enumerate() {
            apply_prefs_delta(&mut settings, PrefsDelta::ApplySwatch(idx));
            assert!(swatch.matches(&settings));
            assert_eq!(settings.custom_secondary_color.as_deref(), Some("#914726"));
            assert_eq!(COAT_SWATCHES.iter().filter(|s| s.matches(&settings)).count(), 1);
            for (color, rgb) in [
                (swatch.primary.unwrap_or(BLACK_CAT.primary_color), swatch.preview_primary_rgb),
                (swatch.eye.unwrap_or(BLACK_CAT.eye_ring_color), swatch.preview_eye_rgb),
            ] {
                let [r, g, b] = rgb;
                assert_eq!(color, format!("#{r:02X}{g:02X}{b:02X}"));
            }
        }
        apply_prefs_delta(&mut settings, PrefsDelta::ApplySwatch(0));
        assert_eq!(settings.custom_primary_color, None);
        assert_eq!(settings.custom_eye_color, None);
    }

    #[test]
    fn swatch_and_reset_preserve_both_compat_flags_and_preview_draws_pixels() {
        // Test BOTH enabled and disabled combinations of show_bones & show_pointer_dot across reset (P1-05!)
        for &(bones, dot) in &[(true, true), (true, false), (false, true), (false, false)] {
            let mut s = PetSettings::default();
            s.show_bones = bones;
            s.show_pointer_dot = dot;
            s.size = 2.0;
            s.language = "zh".to_string();
            apply_swatch_preset(&mut s, 1);
            assert_eq!(s.custom_primary_color.as_deref(), Some("#17171B"));
            assert_eq!(s.custom_eye_color.as_deref(), Some("#F6C445"));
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
    fn black_cat_preview_keeps_the_full_idle_cycle_inside_the_card() {
        let mut renderer = StickerRenderer::new();
        let mut buf = CpuFrameBuffer::new(PREVIEW_SIZE_LOGICAL, PREVIEW_SIZE_LOGICAL, 2.0);
        let w = buf.physical_width() as usize;
        let mut previous_span = 0;
        for size in [0.5, 1.0, 2.5] {
            let settings = PetSettings {
                size,
                ..PetSettings::default()
            };
            let mut widest = 0;
            for frame in 0..16 {
                render_prefs_pet_preview(&mut renderer, &mut buf, &settings, frame as f64 / 16.0);
                let mut left = w;
                let mut right = 0;
                for (i, px) in buf.rgba_bytes().chunks_exact(4).enumerate() {
                    if px[3] > 100 {
                        let (x, y) = (i % w, i / w);
                        assert!(
                            x >= 4 && y >= 4 && x + 4 < w && y + 4 < w,
                            "Clipped preview at {x},{y} size={size} frame={frame}"
                        );
                        left = left.min(x);
                        right = right.max(x);
                    }
                }
                assert!(right > left);
                widest = widest.max(right - left);
            }
            assert!(widest > previous_span);
            previous_span = widest;
        }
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
            // Check the lower-right Reset button in prefs_windows.rs.
            let reset_right_px = (334.0 + 126.0) * dpi_scale * win_fit.horiz_scale;
            let reset_bottom_px = (616.0 + 28.0) * dpi_scale * win_fit.text_scale;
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
