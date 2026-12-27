//! Core enums, 16-clip metadata, 7-species IDs, 14-field v1-compatible `PetSettings`,
//! and bit-exact Mulberry32 PRNG matching `src/engine/types.ts` & `src/engine/controller.ts`.

use serde::{Deserialize, Serialize};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SpeciesId {
    #[serde(rename = "black-cat")]
    BlackCat,
    #[serde(rename = "orange-tabby")]
    OrangeTabby,
    #[serde(rename = "brown-dog")]
    BrownDog,
    #[serde(rename = "pug-dog")]
    PugDog,
    #[serde(rename = "dachshund")]
    Dachshund,
    #[serde(rename = "golden-hamster")]
    GoldenHamster,
    #[serde(rename = "grey-rabbit")]
    GreyRabbit,
}

impl SpeciesId {
    pub const ALL: [SpeciesId; 7] = [
        SpeciesId::BlackCat,
        SpeciesId::OrangeTabby,
        SpeciesId::BrownDog,
        SpeciesId::PugDog,
        SpeciesId::Dachshund,
        SpeciesId::GoldenHamster,
        SpeciesId::GreyRabbit,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SpeciesId::BlackCat => "black-cat",
            SpeciesId::OrangeTabby => "orange-tabby",
            SpeciesId::BrownDog => "brown-dog",
            SpeciesId::PugDog => "pug-dog",
            SpeciesId::Dachshund => "dachshund",
            SpeciesId::GoldenHamster => "golden-hamster",
            SpeciesId::GreyRabbit => "grey-rabbit",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "black-cat" => Some(SpeciesId::BlackCat),
            "orange-tabby" => Some(SpeciesId::OrangeTabby),
            "brown-dog" => Some(SpeciesId::BrownDog),
            "pug-dog" => Some(SpeciesId::PugDog),
            "dachshund" => Some(SpeciesId::Dachshund),
            "golden-hamster" => Some(SpeciesId::GoldenHamster),
            "grey-rabbit" => Some(SpeciesId::GreyRabbit),
            _ => None,
        }
    }
}

/// 100% lossless v1-compatible 14-field `paw-settings.json` schema (RFC Clause F4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PetSettings {
    pub species_id: String,
    pub custom_primary_color: Option<String>,
    pub custom_secondary_color: Option<String>,
    pub custom_eye_color: Option<String>,
    pub size: f64,
    pub follow_speed: f64,
    pub follow_distance: f64,
    pub sound_enabled: bool,
    pub volume: f64,
    pub paused: bool,
    pub show_pointer_dot: bool,
    pub show_bones: bool,
    pub idle_sleep_seconds: f64,
    pub language: String,
}

impl Default for PetSettings {
    fn default() -> Self {
        Self {
            species_id: "black-cat".to_string(),
            custom_primary_color: None,
            custom_secondary_color: None,
            custom_eye_color: None,
            size: 1.0,
            follow_speed: 1.0,
            follow_distance: 18.0,
            sound_enabled: true,
            volume: 0.72,
            paused: false,
            show_pointer_dot: false,
            show_bones: false,
            idle_sleep_seconds: 1.6,
            language: "en".to_string(),
        }
    }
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
    pub fn resolved_species_id(&self) -> SpeciesId {
        SpeciesId::from_str(&self.species_id).unwrap_or(SpeciesId::BlackCat)
    }

    pub fn sanitize(&mut self) {
        if SpeciesId::from_str(&self.species_id).is_none() {
            self.species_id = "black-cat".to_string();
        }
        sanitize_hex_color(&mut self.custom_primary_color);
        sanitize_hex_color(&mut self.custom_secondary_color);
        sanitize_hex_color(&mut self.custom_eye_color);
        self.size = clamp_finite(self.size, 0.5, 2.5, 1.0);
        self.follow_speed = clamp_finite(self.follow_speed, 0.35, 2.5, 1.0);
        self.follow_distance = clamp_finite(self.follow_distance, 0.0, 120.0, 18.0);
        self.volume = clamp_finite(self.volume, 0.0, 1.0, 0.72);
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
