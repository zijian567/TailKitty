//! Pure Rust platform-independent core engine for PawCursor v2.
//! Provides display epoch isolation, tiered window hysteresis, immutable effect ownership,
//! presentation geometry contracts, plus full `f64` 3D quadruped rig, 7 species, 16 clips,
//! deterministic `PetController`, and `YarnBallPhysics`.

pub mod clips;
pub mod controller;
pub mod rig3d;
pub mod species;
pub mod types;
pub mod yarn;

use serde::{Deserialize, Serialize};

/// Monotonic display/environment generation counter.
/// Incremented on monitor switch, DPI/scale change, monitor hot-plug, lock-screen or sleep/wake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct DisplayEpoch(pub u64);

impl DisplayEpoch {
    pub fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// Complete display configuration identity including scale factor (milli-units) and color space id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DisplayKey {
    pub monitor_id: u32,
    pub physical_x: i32,
    pub physical_y: i32,
    pub physical_w: u32,
    pub physical_h: u32,
    pub scale_milli: u32,
    pub color_space_id: u32,
}

impl DisplayKey {
    pub fn scale_factor(&self) -> f64 {
        (self.scale_milli as f64 / 1000.0).max(0.5)
    }
}

/// Logical-point rectangle in desktop coordinates (top-left origin).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl LogicalRect {
    pub fn centered(cx: f64, cy: f64, width: f64, height: f64) -> Self {
        Self {
            x: cx - width * 0.5,
            y: cy - height * 0.5,
            width,
            height,
        }
    }

    pub fn right(&self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.height
    }

    pub fn contains_rect(&self, inner: LogicalRect, margin: f64) -> bool {
        inner.x >= self.x + margin
            && inner.y >= self.y + margin
            && inner.right() <= self.right() - margin
            && inner.bottom() <= self.bottom() - margin
    }

    pub fn union(self, other: LogicalRect) -> LogicalRect {
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        LogicalRect {
            x: x0,
            y: y0,
            width: (x1 - x0).max(0.0),
            height: (y1 - y0).max(0.0),
        }
    }
}

/// Integer pixel dirty rectangle within a surface's physical coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalDirtyRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PhysicalDirtyRect {
    pub fn union(self, other: Self) -> Self {
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.x.saturating_add(self.width).max(other.x.saturating_add(other.width));
        let y1 = self.y.saturating_add(self.height).max(other.y.saturating_add(other.height));
        Self {
            x: x0,
            y: y0,
            width: x1.saturating_sub(x0),
            height: y1.saturating_sub(y0),
        }
    }

    pub fn clamped(self, max_w: u32, max_h: u32) -> Option<Self> {
        let x0 = self.x.min(max_w);
        let y0 = self.y.min(max_h);
        let x1 = self.x.saturating_add(self.width).min(max_w);
        let y1 = self.y.saturating_add(self.height).min(max_h);
        let w = x1.saturating_sub(x0);
        let h = y1.saturating_sub(y0);
        if w == 0 || h == 0 {
            None
        } else {
            Some(Self { x: x0, y: y0, width: w, height: h })
        }
    }
}

/// Frozen RFC v2.1 logical size buckets for PetWindow (192..576 logical px).
pub const PET_WINDOW_TIERS: [u32; 6] = [192, 256, 320, 384, 480, 576];

/// Hysteresis controller: expands immediately on demand, shrinks only after sustained small content.
#[derive(Debug, Clone)]
pub struct TierHysteresis {
    current_tier: u32,
    shrink_candidate: Option<u32>,
    shrink_hold_sec: f64,
    shrink_delay_sec: f64,
}

impl TierHysteresis {
    pub fn new(initial_tier: u32, shrink_delay_sec: f64) -> Self {
        Self {
            current_tier: Self::quantize(initial_tier),
            shrink_candidate: None,
            shrink_hold_sec: 0.0,
            shrink_delay_sec: shrink_delay_sec.max(0.5),
        }
    }

    pub fn quantize(required_logical_px: u32) -> u32 {
        for &tier in &PET_WINDOW_TIERS {
            if tier >= required_logical_px {
                return tier;
            }
        }
        *PET_WINDOW_TIERS.last().unwrap()
    }

    pub fn current(&self) -> u32 {
        self.current_tier
    }

    /// Updates tier from required square logical span (including stroke/shadow/bubble margin).
    /// Returns `true` if the active tier changed (requiring surface pool resize).
    pub fn update(&mut self, required_logical_px: u32, dt_sec: f64) -> bool {
        let needed = Self::quantize(required_logical_px);
        if needed > self.current_tier {
            self.current_tier = needed;
            self.shrink_candidate = None;
            self.shrink_hold_sec = 0.0;
            return true;
        }
        if needed < self.current_tier {
            if self.shrink_candidate == Some(needed) {
                self.shrink_hold_sec += dt_sec.max(0.0);
                if self.shrink_hold_sec >= self.shrink_delay_sec {
                    self.current_tier = needed;
                    self.shrink_candidate = None;
                    self.shrink_hold_sec = 0.0;
                    return true;
                }
            } else {
                self.shrink_candidate = Some(needed);
                self.shrink_hold_sec = 0.0;
            }
        } else {
            self.shrink_candidate = None;
            self.shrink_hold_sec = 0.0;
        }
        false
    }

    pub fn force_tier(&mut self, tier: u32) {
        self.current_tier = Self::quantize(tier);
        self.shrink_candidate = None;
        self.shrink_hold_sec = 0.0;
    }
}

/// Three logical drawing layers mandated by RFC F3 (foreground > body > background).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SurfaceLayerRole {
    WorldFxBackground = 0,
    PetBody = 1,
    WorldHitForeground = 2,
}

/// Immutable lifetime ownership of a world-space visual effect (RFC F3: never migrated mid-flight!).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectOwner {
    PetWindow,
    WorldFxSlot(usize),
}

/// Graded per-frame submission decision used by both macOS and Windows presenters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmissionPlan {
    Skip,
    MoveOnly,
    PartialDirty(PhysicalDirtyRect),
    Full,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_hysteresis_expands_immediately_and_delays_shrink() {
        let mut h = TierHysteresis::new(192, 3.0);
        assert_eq!(h.current(), 192);
        // Immediate expansion on 2.5x pet + bubble
        assert!(h.update(440, 0.016));
        assert_eq!(h.current(), 480);
        // Shrink must hold for full 3.0s
        assert!(!h.update(180, 1.5));
        assert_eq!(h.current(), 480);
        assert!(!h.update(180, 1.4));
        assert_eq!(h.current(), 480);
        assert!(h.update(180, 1.65));
        assert_eq!(h.current(), 192);
    }

    #[test]
    fn tier_quantizes_max_bucket_to_576() {
        assert_eq!(TierHysteresis::quantize(120), 192);
        assert_eq!(TierHysteresis::quantize(576), 576);
        assert_eq!(TierHysteresis::quantize(700), 576);
    }

    #[test]
    fn dirty_rect_union_and_clamp_stay_in_bounds() {
        let a = PhysicalDirtyRect { x: 10, y: 20, width: 40, height: 30 };
        let b = PhysicalDirtyRect { x: 35, y: 10, width: 80, height: 50 };
        let u = a.union(b);
        assert_eq!(u, PhysicalDirtyRect { x: 10, y: 10, width: 105, height: 50 });
        assert_eq!(
            u.clamped(100, 55),
            Some(PhysicalDirtyRect { x: 10, y: 10, width: 90, height: 45 })
        );
    }
}
