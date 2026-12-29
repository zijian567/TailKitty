//! Core enums, 16-clip metadata, v1-compatible `PetSettings`,
//! and bit-exact Mulberry32 PRNG matching `src/engine/types.ts` & `src/engine/controller.ts`.

use crate::controller::{SoundGroup, SoundKind};
use crate::species::{species_by_id, SpeciesProfile, BLACK_CAT, BLACK_CAT_ID};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::f64::consts::PI;

pub const TAU: f64 = PI * 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Direction8 {
    #[serde(rename = "up-left")]
    UpLeft,
    #[serde(rename = "up")]
    Up,
    #[serde(rename = "up-right")]
    UpRight,
    #[serde(rename = "left")]
    Left,
    #[serde(rename = "right")]
    Right,
    #[serde(rename = "down-left")]
    DownLeft,
    #[serde(rename = "down")]
    Down,
    #[serde(rename = "down-right")]
    DownRight,
}

impl Direction8 {
    pub const ALL: [Direction8; 8] = [
        Direction8::UpLeft,
        Direction8::Up,
        Direction8::UpRight,
        Direction8::Left,
        Direction8::Right,
        Direction8::DownLeft,
        Direction8::Down,
        Direction8::DownRight,
    ];

    pub fn angle_rad(self) -> f64 {
        match self {
            Direction8::Right => 0.0,
            Direction8::DownRight => PI / 4.0,
            Direction8::Down => PI / 2.0,
            Direction8::DownLeft => (3.0 * PI) / 4.0,
            Direction8::Left => PI,
            Direction8::UpLeft => -(3.0 * PI) / 4.0,
            Direction8::Up => -PI / 2.0,
            Direction8::UpRight => -PI / 4.0,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Direction8::UpLeft => "up-left",
            Direction8::Up => "up",
            Direction8::UpRight => "up-right",
            Direction8::Left => "left",
            Direction8::Right => "right",
            Direction8::DownLeft => "down-left",
            Direction8::Down => "down",
            Direction8::DownRight => "down-right",
        }
    }
}

/// Exact ECMAScript `Math.round(x)` semantics for all IEEE-754 `f64` values:
/// - `0.49999999999999994` -> `+0.0` (NOT `1.0`!)
/// - `-0.5` -> `-0.0`
/// - Ties round toward `+Infinity`, non-finite values preserved.
#[inline]
pub fn js_round(x: f64) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    if (-0.5..0.0).contains(&x) {
        return -0.0;
    }
    if (0.0..0.5).contains(&x) {
        return 0.0;
    }
    let f = x.floor();
    if x - f >= 0.5 {
        f + 1.0
    } else {
        f
    }
}

pub fn angle_to_direction8(angle_rad: f64) -> Direction8 {
    if !angle_rad.is_finite() {
        return Direction8::DownRight;
    }
    let mut a = ((angle_rad % TAU) + TAU) % TAU;
    if a > PI {
        a -= TAU;
    }
    let octant = js_round(a / (PI / 4.0)) as i32;
    match octant {
        0 => Direction8::Right,
        1 => Direction8::DownRight,
        2 => Direction8::Down,
        3 => Direction8::DownLeft,
        4 | -4 => Direction8::Left,
        -3 => Direction8::UpLeft,
        -2 => Direction8::Up,
        -1 => Direction8::UpRight,
        _ => Direction8::DownRight,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ClipId {
    #[serde(rename = "idle")]
    Idle,
    #[serde(rename = "walk")]
    Walk,
    #[serde(rename = "run")]
    Run,
    #[serde(rename = "sit")]
    Sit,
    #[serde(rename = "loading")]
    Loading,
    #[serde(rename = "lie-down")]
    LieDown,
    #[serde(rename = "sleep")]
    Sleep,
    #[serde(rename = "wake-up")]
    WakeUp,
    #[serde(rename = "left-paw")]
    LeftPaw,
    #[serde(rename = "right-paw")]
    RightPaw,
    #[serde(rename = "both-paws")]
    BothPaws,
    #[serde(rename = "spin-and-fall")]
    SpinAndFall,
    #[serde(rename = "purr-and-turn")]
    PurrAndTurn,
    #[serde(rename = "stretch")]
    Stretch,
    #[serde(rename = "meow")]
    Meow,
    #[serde(rename = "roll")]
    Roll,
}

#[derive(Debug, Clone, Copy)]
pub struct ClipMeta {
    pub id: ClipId,
    pub name: &'static str,
    pub name_zh: &'static str,
    pub total_frames: u32,
    pub strip_frames: u32,
    pub duration: f64,
    pub is_loop: bool,
}

pub const CLIP_LIST: [ClipMeta; 16] = [
    ClipMeta { id: ClipId::Idle, name: "Idle", name_zh: "待机", total_frames: 32, strip_frames: 16, duration: 4.0, is_loop: true },
    ClipMeta { id: ClipId::Walk, name: "Walk", name_zh: "漫步", total_frames: 16, strip_frames: 16, duration: 0.72, is_loop: true },
    ClipMeta { id: ClipId::Run, name: "Run", name_zh: "飞奔", total_frames: 12, strip_frames: 12, duration: 0.44, is_loop: true },
    ClipMeta { id: ClipId::Sit, name: "Sit", name_zh: "端坐", total_frames: 32, strip_frames: 16, duration: 4.0, is_loop: true },
    ClipMeta { id: ClipId::Loading, name: "Loading", name_zh: "等待", total_frames: 32, strip_frames: 16, duration: 3.2, is_loop: true },
    ClipMeta { id: ClipId::LieDown, name: "Lie down", name_zh: "趴下", total_frames: 32, strip_frames: 16, duration: 2.1, is_loop: false },
    ClipMeta { id: ClipId::Sleep, name: "Sleep", name_zh: "睡觉", total_frames: 32, strip_frames: 16, duration: 3.6, is_loop: true },
    ClipMeta { id: ClipId::WakeUp, name: "Wake up", name_zh: "伸懒腰", total_frames: 42, strip_frames: 16, duration: 2.8, is_loop: false },
    ClipMeta { id: ClipId::LeftPaw, name: "Left paw", name_zh: "左爪", total_frames: 16, strip_frames: 16, duration: 0.42, is_loop: false },
    ClipMeta { id: ClipId::RightPaw, name: "Right paw", name_zh: "右爪", total_frames: 16, strip_frames: 16, duration: 0.42, is_loop: false },
    ClipMeta { id: ClipId::BothPaws, name: "Both paws", name_zh: "双爪", total_frames: 20, strip_frames: 16, duration: 0.52, is_loop: false },
    ClipMeta { id: ClipId::SpinAndFall, name: "Spin and fall", name_zh: "转晕", total_frames: 48, strip_frames: 16, duration: 3.6, is_loop: false },
    ClipMeta { id: ClipId::PurrAndTurn, name: "Purr and turn", name_zh: "呼噜", total_frames: 40, strip_frames: 16, duration: 2.6, is_loop: false },
    ClipMeta { id: ClipId::Stretch, name: "Stretch", name_zh: "伸展", total_frames: 24, strip_frames: 16, duration: 2.8, is_loop: true },
    ClipMeta { id: ClipId::Meow, name: "Meow", name_zh: "喵叫", total_frames: 28, strip_frames: 16, duration: 1.1, is_loop: false },
    ClipMeta { id: ClipId::Roll, name: "Roll", name_zh: "翻滚", total_frames: 24, strip_frames: 16, duration: 0.64, is_loop: false },
];

impl ClipId {
    pub fn meta(self) -> &'static ClipMeta {
        &CLIP_LIST[self as usize]
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ClipId::Idle => "idle",
            ClipId::Walk => "walk",
            ClipId::Run => "run",
            ClipId::Sit => "sit",
            ClipId::Loading => "loading",
            ClipId::LieDown => "lie-down",
            ClipId::Sleep => "sleep",
            ClipId::WakeUp => "wake-up",
            ClipId::LeftPaw => "left-paw",
            ClipId::RightPaw => "right-paw",
            ClipId::BothPaws => "both-paws",
            ClipId::SpinAndFall => "spin-and-fall",
            ClipId::PurrAndTurn => "purr-and-turn",
            ClipId::Stretch => "stretch",
            ClipId::Meow => "meow",
            ClipId::Roll => "roll",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "idle" => Some(ClipId::Idle),
            "walk" => Some(ClipId::Walk),
            "run" => Some(ClipId::Run),
            "sit" => Some(ClipId::Sit),
            "loading" => Some(ClipId::Loading),
            "lie-down" => Some(ClipId::LieDown),
            "sleep" => Some(ClipId::Sleep),
            "wake-up" => Some(ClipId::WakeUp),
            "left-paw" => Some(ClipId::LeftPaw),
            "right-paw" => Some(ClipId::RightPaw),
            "both-paws" => Some(ClipId::BothPaws),
            "spin-and-fall" => Some(ClipId::SpinAndFall),
            "purr-and-turn" => Some(ClipId::PurrAndTurn),
            "stretch" => Some(ClipId::Stretch),
            "meow" => Some(ClipId::Meow),
            "roll" => Some(ClipId::Roll),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ActionTriggerId {
    #[serde(rename = "move")]
    Move,
    #[serde(rename = "left-click")]
    LeftClick,
    #[serde(rename = "right-click")]
    RightClick,
    #[serde(rename = "middle-click")]
    MiddleClick,
    #[serde(rename = "drag-yarn")]
    DragYarn,
    #[serde(rename = "load")]
    Load,
    #[serde(rename = "scroll")]
    Scroll,
    #[serde(rename = "volume")]
    Volume,
    #[serde(rename = "shake-gently")]
    ShakeGently,
    #[serde(rename = "shake-hard")]
    ShakeHard,
    #[serde(rename = "rest")]
    Rest,
}

impl ActionTriggerId {
    pub fn as_str(self) -> &'static str {
        match self {
            ActionTriggerId::Move => "move",
            ActionTriggerId::LeftClick => "left-click",
            ActionTriggerId::RightClick => "right-click",
            ActionTriggerId::MiddleClick => "middle-click",
            ActionTriggerId::DragYarn => "drag-yarn",
            ActionTriggerId::Load => "load",
            ActionTriggerId::Scroll => "scroll",
            ActionTriggerId::Volume => "volume",
            ActionTriggerId::ShakeGently => "shake-gently",
            ActionTriggerId::ShakeHard => "shake-hard",
            ActionTriggerId::Rest => "rest",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "move" => Some(ActionTriggerId::Move),
            "left-click" => Some(ActionTriggerId::LeftClick),
            "right-click" => Some(ActionTriggerId::RightClick),
            "middle-click" => Some(ActionTriggerId::MiddleClick),
            "drag-yarn" => Some(ActionTriggerId::DragYarn),
            "load" => Some(ActionTriggerId::Load),
            "scroll" => Some(ActionTriggerId::Scroll),
            "volume" => Some(ActionTriggerId::Volume),
            "shake-gently" => Some(ActionTriggerId::ShakeGently),
            "shake-hard" => Some(ActionTriggerId::ShakeHard),
            "rest" => Some(ActionTriggerId::Rest),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundLevel {
    #[serde(skip_serializing_if = "is_enabled")]
    pub enabled: bool,
    #[serde(skip_serializing_if = "is_full_volume")]
    pub volume: f64,
}

impl Default for SoundLevel {
    fn default() -> Self {
        Self { enabled: true, volume: 1.0 }
    }
}

impl SoundLevel {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Named keys keep settings stable if the order of the UI controls changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundLevels {
    #[serde(skip_serializing_if = "SoundLevel::is_default")]
    click: SoundLevel,
    #[serde(skip_serializing_if = "SoundLevel::is_default")]
    scroll: SoundLevel,
    #[serde(skip_serializing_if = "SoundLevel::is_default")]
    drag: SoundLevel,
    #[serde(skip_serializing_if = "SoundLevel::is_default")]
    meow: SoundLevel,
    #[serde(skip_serializing_if = "SoundLevel::is_default")]
    purr: SoundLevel,
    #[serde(skip_serializing_if = "SoundLevel::is_default")]
    dizzy: SoundLevel,
}

impl SoundLevels {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Only the character voices travel with a pet. Click, scroll and drag stay
/// in the active, top-level sound settings across every switch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
struct CharacterSounds {
    #[serde(skip_serializing_if = "SoundLevel::is_default")]
    meow: SoundLevel,
    #[serde(skip_serializing_if = "SoundLevel::is_default")]
    purr: SoundLevel,
    #[serde(skip_serializing_if = "SoundLevel::is_default")]
    dizzy: SoundLevel,
}

impl CharacterSounds {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeciesSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    custom_primary_color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    custom_secondary_color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    custom_eye_color: Option<String>,
    size: f64,
    #[serde(skip_serializing_if = "is_enabled")]
    character_sound_enabled: bool,
    #[serde(skip_serializing_if = "is_full_volume")]
    character_volume: f64,
    #[serde(skip_serializing_if = "CharacterSounds::is_default")]
    sounds: CharacterSounds,
}

impl Default for SpeciesSettings {
    fn default() -> Self {
        Self {
            custom_primary_color: None,
            custom_secondary_color: None,
            custom_eye_color: None,
            size: 1.0,
            character_sound_enabled: true,
            character_volume: 1.0,
            sounds: CharacterSounds::default(),
        }
    }
}

impl SpeciesSettings {
    /// One list for both saving and restoring, without cloning the color strings.
    fn swap_active(&mut self, active: &mut PetSettings) {
        use std::mem::swap;
        swap(&mut self.custom_primary_color, &mut active.custom_primary_color);
        swap(&mut self.custom_secondary_color, &mut active.custom_secondary_color);
        swap(&mut self.custom_eye_color, &mut active.custom_eye_color);
        swap(&mut self.size, &mut active.size);
        swap(&mut self.character_sound_enabled, &mut active.character_sound_enabled);
        swap(&mut self.character_volume, &mut active.character_volume);
        swap(&mut self.sounds.meow, &mut active.sounds.meow);
        swap(&mut self.sounds.purr, &mut active.sounds.purr);
        swap(&mut self.sounds.dizzy, &mut active.sounds.dizzy);
    }

    fn sanitize(&mut self) {
        sanitize_hex_color(&mut self.custom_primary_color);
        sanitize_hex_color(&mut self.custom_secondary_color);
        sanitize_hex_color(&mut self.custom_eye_color);
        self.size = clamp_finite(self.size, 0.5, 2.5, 1.0);
        self.character_volume = clamp_finite(self.character_volume, 0.0, 1.0, 1.0);
        for level in [&mut self.sounds.meow, &mut self.sounds.purr, &mut self.sounds.dizzy] {
            level.volume = clamp_finite(level.volume, 0.0, 1.0, 1.0);
        }
    }
}

fn read_species_id<'de, D: Deserializer<'de>>(de: D) -> Result<String, D::Error> {
    let value = serde_json::Value::deserialize(de)?;
    Ok(value.as_str().filter(|id| species_by_id(id).is_some()).unwrap_or(BLACK_CAT_ID).to_owned())
}

/// Recover valid fields independently. A damaged inactive profile must never
/// discard the active pet, global preferences or the other archived profiles.
fn read_species_settings<'de, D: Deserializer<'de>>(
    de: D,
) -> Result<BTreeMap<String, SpeciesSettings>, D::Error> {
    let mut archive = BTreeMap::new();
    let serde_json::Value::Object(entries) = serde_json::Value::deserialize(de)? else {
        return Ok(archive);
    };
    for (id, value) in entries {
        if species_by_id(&id).is_none() || !value.is_object() {
            continue;
        }
        let sound = |key: &str| {
            let level = &value["sounds"][key];
            SoundLevel {
                enabled: level["enabled"].as_bool().unwrap_or(true),
                volume: level["volume"].as_f64().unwrap_or(1.0),
            }
        };
        let mut profile = SpeciesSettings {
            custom_primary_color: value["customPrimaryColor"].as_str().map(str::to_owned),
            custom_secondary_color: value["customSecondaryColor"].as_str().map(str::to_owned),
            custom_eye_color: value["customEyeColor"].as_str().map(str::to_owned),
            size: value["size"].as_f64().unwrap_or(1.0),
            character_sound_enabled: value["characterSoundEnabled"].as_bool().unwrap_or(true),
            character_volume: value["characterVolume"].as_f64().unwrap_or(1.0),
            sounds: CharacterSounds { meow: sound("meow"), purr: sound("purr"), dizzy: sound("dizzy") },
        };
        profile.sanitize();
        if profile != SpeciesSettings::default() {
            archive.insert(id, profile);
        }
    }
    Ok(archive)
}

/// Keep the active pet in the original flat fields for compatibility.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PetSettings {
    #[serde(deserialize_with = "read_species_id")]
    pub species_id: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "read_species_settings")]
    pub species_settings: BTreeMap<String, SpeciesSettings>,
    pub custom_primary_color: Option<String>,
    pub custom_secondary_color: Option<String>,
    pub custom_eye_color: Option<String>,
    pub size: f64,
    pub follow_speed: f64,
    pub follow_distance: f64,
    pub sound_enabled: bool,
    #[serde(skip_serializing_if = "is_enabled")]
    pub interaction_sound_enabled: bool,
    #[serde(skip_serializing_if = "is_enabled")]
    pub character_sound_enabled: bool,
    pub volume: f64,
    #[serde(skip_serializing_if = "is_full_volume")]
    pub interaction_volume: f64,
    #[serde(skip_serializing_if = "is_full_volume")]
    pub character_volume: f64,
    #[serde(skip_serializing_if = "SoundLevels::is_default")]
    pub sounds: SoundLevels,
    pub paused: bool,
    pub show_pointer_dot: bool,
    pub show_bones: bool,
    pub idle_sleep_seconds: f64,
    pub language: String,
}

impl Default for PetSettings {
    fn default() -> Self {
        Self {
            species_id: BLACK_CAT_ID.to_owned(),
            species_settings: BTreeMap::new(),
            custom_primary_color: None,
            custom_secondary_color: None,
            custom_eye_color: None,
            size: 1.0,
            follow_speed: 1.0,
            follow_distance: 18.0,
            sound_enabled: true,
            interaction_sound_enabled: true,
            character_sound_enabled: true,
            volume: 0.72,
            interaction_volume: 1.0,
            character_volume: 1.0,
            sounds: SoundLevels::default(),
            paused: false,
            show_pointer_dot: false,
            show_bones: false,
            idle_sleep_seconds: 1.6,
            language: "en".to_string(),
        }
    }
}

fn is_enabled(enabled: &bool) -> bool {
    *enabled
}

fn is_full_volume(volume: &f64) -> bool {
    *volume == 1.0
}

fn sanitize_hex_color(input: &mut Option<String>) {
    if let Some(val) = input.as_ref() {
        let trimmed = val.trim();
        // Match exact v1 `src-tauri/src/settings.rs` acceptance range (`4..=9`, closes P2-06)
        let valid = trimmed.is_ascii()
            && trimmed.starts_with('#')
            && (4..=9).contains(&trimmed.len())
            && trimmed[1..].bytes().all(|b| b.is_ascii_hexdigit());
        if valid {
            if trimmed.len() != val.len() {
                *input = Some(trimmed.to_string());
            }
        } else {
            *input = None;
        }
    }
}

fn clamp_finite(value: f64, min: f64, max: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

impl PetSettings {
    pub fn species(&self) -> &'static SpeciesProfile {
        species_by_id(&self.species_id).unwrap_or(&BLACK_CAT)
    }

    pub fn switch_species(&mut self, id: &str) {
        if self.species_id == id || species_by_id(id).is_none() {
            return;
        }
        self.sanitize();
        if self.species_id == id {
            return;
        }
        let mut profile = self.species_settings.remove(id).unwrap_or_default();
        profile.swap_active(self);
        let previous_id = std::mem::replace(&mut self.species_id, id.to_owned());
        if profile != SpeciesSettings::default() {
            self.species_settings.insert(previous_id, profile);
        }
    }

    pub fn reset_active_species(&mut self) {
        self.species_settings.remove(&self.species_id);
        SpeciesSettings::default().swap_active(self);
    }

    pub fn sound(&self, kind: SoundKind) -> &SoundLevel {
        match kind {
            SoundKind::Click => &self.sounds.click,
            SoundKind::Scroll => &self.sounds.scroll,
            SoundKind::Drag => &self.sounds.drag,
            SoundKind::Meow => &self.sounds.meow,
            SoundKind::Purr => &self.sounds.purr,
            SoundKind::Dizzy => &self.sounds.dizzy,
        }
    }

    pub fn sound_mut(&mut self, kind: SoundKind) -> &mut SoundLevel {
        match kind {
            SoundKind::Click => &mut self.sounds.click,
            SoundKind::Scroll => &mut self.sounds.scroll,
            SoundKind::Drag => &mut self.sounds.drag,
            SoundKind::Meow => &mut self.sounds.meow,
            SoundKind::Purr => &mut self.sounds.purr,
            SoundKind::Dizzy => &mut self.sounds.dizzy,
        }
    }

    /// Group × item gain, leaving master gain to the audio engine. A preview
    /// reads this same value regardless of the three switch positions.
    pub fn sound_volume(&self, kind: SoundKind) -> f64 {
        self.sound_group_volume(kind.group()) * clamp_finite(self.sound(kind).volume, 0.0, 1.0, 1.0)
    }

    pub fn sound_is_enabled(&self, kind: SoundKind) -> bool {
        self.sound_group_enabled(kind.group())
            && self.volume > 0.0
            && self.sound(kind).enabled
            && self.sound_volume(kind) > 0.0
    }

    /// Independent gain saved for the group, including while it is muted.
    pub fn sound_group_volume(&self, group: SoundGroup) -> f64 {
        let volume = match group {
            SoundGroup::Interaction => self.interaction_volume,
            SoundGroup::Character => self.character_volume,
        };
        clamp_finite(volume, 0.0, 1.0, 1.0)
    }

    pub fn sound_group_enabled(&self, group: SoundGroup) -> bool {
        self.sound_enabled
            && self.sound_group_volume(group) > 0.0
            && match group {
                SoundGroup::Interaction => self.interaction_sound_enabled,
                SoundGroup::Character => self.character_sound_enabled,
            }
    }

    pub fn sanitize(&mut self) {
        if species_by_id(&self.species_id).is_none() {
            BLACK_CAT_ID.clone_into(&mut self.species_id);
        }
        self.species_settings.retain(|id, profile| {
            if id == &self.species_id || species_by_id(id).is_none() {
                return false;
            }
            profile.sanitize();
            *profile != SpeciesSettings::default()
        });
        sanitize_hex_color(&mut self.custom_primary_color);
        sanitize_hex_color(&mut self.custom_secondary_color);
        sanitize_hex_color(&mut self.custom_eye_color);
        self.size = clamp_finite(self.size, 0.5, 2.5, 1.0);
        self.follow_speed = clamp_finite(self.follow_speed, 0.35, 2.5, 1.0);
        self.follow_distance = clamp_finite(self.follow_distance, 0.0, 120.0, 18.0);
        self.volume = clamp_finite(self.volume, 0.0, 1.0, 0.72);
        self.interaction_volume = self.sound_group_volume(SoundGroup::Interaction);
        self.character_volume = self.sound_group_volume(SoundGroup::Character);
        for kind in SoundKind::ALL {
            let level = self.sound_mut(kind);
            level.volume = clamp_finite(level.volume, 0.0, 1.0, 1.0);
        }
        self.idle_sleep_seconds = clamp_finite(self.idle_sleep_seconds, 0.5, 60.0, 1.6);
        if self.language != "zh" && self.language != "en" {
            self.language = "en".to_string();
        }
    }
}

/// Exact bit-for-bit 32-bit Mulberry32 PRNG matching `createMulberry32` in `src/engine/controller.ts`.
#[derive(Debug, Clone)]
pub struct Mulberry32 {
    state: u32,
}

impl Mulberry32 {
    pub fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    pub fn state_bits(&self) -> u32 {
        self.state
    }

    pub fn next_f64(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x6d2b_79f5);
        let a = self.state;
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t = (t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t))) ^ t;
        ((t ^ (t >> 14)) as f64) / 4_294_967_296.0
    }
}
