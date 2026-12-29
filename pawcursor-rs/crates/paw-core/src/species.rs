//! Static character catalog. Runtime animation, preview, and audio resolve the same stable ID.

pub const BLACK_CAT_ID: &str = "black-cat";
pub const ORANGE_CAT_ID: &str = "orange-cat";
pub const COW_CAT_ID: &str = "cow-cat";

/// Logical points per rig unit at the default pet size.
pub const RENDER_SCALE: f64 = 2.32;

#[derive(Debug, Clone, Copy)]
pub struct SpeciesProportions {
    pub head_radius_x: f64,
    pub head_radius_y: f64,
    pub head_radius_z: f64,
    pub torso_length: f64,
    pub chest_radius: f64,
    pub hip_radius: f64,
    pub leg_length: f64,
    pub limb_radius: f64,
    pub ear_height: f64,
    pub ear_base_width: f64,
    pub tail_length: f64,
    pub tail_base_radius: f64,
    pub eye_radius: f64,
    pub snout_protrusion: f64,
}

/// Marking geometry is independent of the saved ID and the selected colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoatPattern {
    Solid,
    Tabby,
    Piebald,
}

#[derive(Debug, Clone, Copy)]
pub struct SpeciesProfile {
    pub id: &'static str,
    pub name_zh: &'static str,
    pub name_en: &'static str,
    pub coat: CoatPattern,
    pub primary_color: &'static str,
    pub rim_shade_color: &'static str,
    pub eye_ring_color: &'static str,
    pub lid_color: &'static str,
    pub mouth_interior: &'static str,
    pub spinner_base_rgb: [u8; 3],
    pub vocal_text: &'static str,
    pub vocal_pitch_factor: f64,
    pub proportions: SpeciesProportions,
}

impl SpeciesProfile {
    pub fn label(&self, zh: bool) -> &'static str {
        if zh { self.name_zh } else { self.name_en }
    }
}

pub const BLACK_CAT: SpeciesProfile = SpeciesProfile {
    id: BLACK_CAT_ID,
    name_zh: "黑猫",
    name_en: "Black Cat",
    coat: CoatPattern::Solid,
    primary_color: "#050505",
    rim_shade_color: "#414141",
    eye_ring_color: "#EAB73C",
    lid_color: "#EAB73C",
    mouth_interior: "#A32A38",
    spinner_base_rgb: [62, 62, 62],
    vocal_text: "MEOW",
    vocal_pitch_factor: 1.06,
    proportions: SpeciesProportions {
        head_radius_x: 10.15,
        head_radius_y: 8.25,
        head_radius_z: 8.7,
        torso_length: 15.6,
        chest_radius: 7.95,
        hip_radius: 8.2,
        leg_length: 11.1,
        limb_radius: 3.35,
        ear_height: 13.65,
        ear_base_width: 6.0,
        tail_length: 26.0,
        tail_base_radius: 2.25,
        eye_radius: 2.15,
        snout_protrusion: 0.04,
    },
};

/// All cats share a skeleton and clips. The coat, markings and voice change
/// without restarting the controller, allocating another renderer, or moving the pet.
pub const ORANGE_CAT: SpeciesProfile = SpeciesProfile {
    id: ORANGE_CAT_ID,
    name_zh: "橘猫",
    name_en: "Orange Cat",
    coat: CoatPattern::Tabby,
    primary_color: "#F39739",
    rim_shade_color: "#BD5B1C",
    eye_ring_color: "#236653",
    lid_color: "#236653",
    mouth_interior: "#8E3240",
    spinner_base_rgb: [180, 84, 24],
    vocal_pitch_factor: 0.91,
    ..BLACK_CAT
};

/// The primary color controls the pigmented islands. The blaze, bib and
/// socks keep their white coat when the user chooses a different swatch.
pub const COW_CAT: SpeciesProfile = SpeciesProfile {
    id: COW_CAT_ID,
    name_zh: "奶牛猫",
    name_en: "Cow Cat",
    coat: CoatPattern::Piebald,
    primary_color: "#19191F",
    rim_shade_color: "#777680",
    eye_ring_color: "#DCA033",
    lid_color: "#AF7624",
    mouth_interior: "#973946",
    spinner_base_rgb: [115, 110, 126],
    vocal_pitch_factor: 1.17,
    ..BLACK_CAT
};

/// Order is for presentation only. Persist IDs, never list positions.
pub const SPECIES: [&SpeciesProfile; 3] = [&BLACK_CAT, &ORANGE_CAT, &COW_CAT];

pub fn species_by_id(id: &str) -> Option<&'static SpeciesProfile> {
    SPECIES.into_iter().find(|s| s.id == id)
}
