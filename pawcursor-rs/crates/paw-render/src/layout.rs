//! Shared production overlay window layout & immutable effect-ownership engine (RFC F3 / P1-R5-01).
//!
//! Used identically by BOTH the native `paw-app` presenter (macOS & Windows) AND the
//! `paw-render` zero-clipping oversized-reference verification suite so production layout and
//! test layout can never drift!
//!
//! Key guarantees:
//! 1. **Immutable `PetWindow` vs `WorldFx` Lifetime Ownership (RFC F3)**:
//!    - At spawn time, each `ClickRipple` and `paw_impact.world_hit` is checked against `PetWindow`
//!      using its maximum attainable lifetime bounds (`max_render_scale`).
//!    - Nearby ripples whose lifetime bounds leave room for motion inside `PetWindow` are immutably owned by
//!      `PetWindow` (`plan.local_ripples`, drawn underneath the pet body/shadow in a single surface —
//!      never consuming or evicting background `WorldFx` slots even when `TargetDot` is active!).
//!    - Far ripples are immutably assigned to the bounded background `WorldFx` slots (`MAX_BG_FX_SLOTS = 2`).
//!    - Effects NEVER migrate between `PetWindow` and `WorldFx` (or between slots) mid-flight!
//! 2. **Strict Aggregate 3-Window WorldFx Pool Budget (RFC F3)**:
//!    - `MAX_BG_FX_SLOTS = 2` (`WorldFxBackground`, Slots 0 & 1) + `1` `WorldHitForeground` (Slot 2)
//!      = strictly `<= 3` aggregate WorldFx windows total (`4` OS windows total incl. `PetWindow`).
//! 3. **Evicted Ripple Tombstones (ZERO slot thrashing / ZERO resurrection)**.
//! 4. **Maximum Attainable Lifetime Scale (`max_render_scale`)** preventing hover-shrink release clipping.
//! 5. **Per-Axis Subpixel-Exact `TargetDot` Placement (`<= 0.5` physical px per axis / `<= √0.5 px` Euclidean)**.
//! 6. **Zero heap allocations per frame** (`[_; N]` fixed stack arrays throughout).

use crate::sticker::{
    click_ripple_max_bounds, estimate_pet_world_bounds, world_hit_max_bounds, RenderPetOptions,
};
use paw_core::controller::{ClickRipple, TargetRipple};
use paw_core::rig3d::RigPose3D;
use paw_core::species::{SpeciesProfile, RENDER_SCALE};
use paw_core::{EffectOwner, LogicalRect, TierHysteresis};

/// Strictly bounded background WorldFx window count (`2 bg + 1 fg remote_hit = 3 total`, RFC F3!).
pub const MAX_BG_FX_SLOTS: usize = 2;
/// Aggregate WorldFx window cap mandated by RFC Clause F3 (`2 bg + 1 fg = 3`).
pub const MAX_TOTAL_WORLD_FX_WINDOWS: usize = 3;
/// Max simultaneous ripples owned by `PetWindow` or one shared background slot (matches `PetController` cap of 16, P2-R6-01).
pub const MAX_RIPPLES_PER_SLOT: usize = 16;
/// Max tombstoned evicted ripples tracked concurrently (matches `PetController` click_ripples cap).
const MAX_EVICTED_TOMBSTONES: usize = 16;
/// Hard upper bound of `TierHysteresis` (`576` logical px) minus `4px` floor/AA safety margin (P1-R6-01).
const MAX_PET_CONTENT_SPAN: f64 = 572.0;

/// Stable identity for an active `ClickRipple` instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RippleKey {
    pub started_at_bits: u64,
    pub x_bits: u64,
    pub y_bits: u64,
}

impl RippleKey {
    #[inline]
    pub fn from_ripple(r: &ClickRipple) -> Self {
        Self {
            started_at_bits: r.started_at.to_bits(),
            x_bits: r.x.to_bits(),
            y_bits: r.y.to_bits(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BgSlotRole {
    Idle,
    TargetDot,
    ClickRipples,
}

#[derive(Debug, Clone, Copy)]
struct BgSlotState {
    role: BgSlotRole,
    rect: LogicalRect,
    assigned_seq: u64,
    member_count: usize,
    members: [RippleKey; MAX_RIPPLES_PER_SLOT],
}

impl BgSlotState {
    fn empty() -> Self {
        Self {
            role: BgSlotRole::Idle,
            rect: LogicalRect {
                x: 0.0,
                y: 0.0,
                width: 28.0,
                height: 28.0,
            },
            assigned_seq: 0,
            member_count: 0,
            members: [RippleKey {
                started_at_bits: 0,
                x_bits: 0,
                y_bits: 0,
            }; MAX_RIPPLES_PER_SLOT],
        }
    }

    fn contains_key(&self, key: RippleKey) -> bool {
        self.role == BgSlotRole::ClickRipples && self.members[..self.member_count].contains(&key)
    }

    fn push_key(&mut self, key: RippleKey) -> bool {
        if self.contains_key(key) {
            return true;
        }
        if self.member_count >= MAX_RIPPLES_PER_SLOT {
            return false;
        }
        self.members[self.member_count] = key;
        self.member_count += 1;
        true
    }
}

/// Per-frame draw plan for a surface hosting one or more `ClickRipple`s (zero heap alloc).
#[derive(Debug, Clone, Copy)]
pub struct RippleSlotPlan {
    pub rect: LogicalRect,
    pub count: usize,
    pub ripples: [ClickRipple; MAX_RIPPLES_PER_SLOT],
}

impl RippleSlotPlan {
    fn empty(rect: LogicalRect) -> Self {
        Self {
            rect,
            count: 0,
            ripples: [ClickRipple {
                x: 0.0,
                y: 0.0,
                started_at: 0.0,
                duration: 0.5,
                scale_mult: 1.0,
            }; MAX_RIPPLES_PER_SLOT],
        }
    }

    #[inline]
    pub fn slice(&self) -> &[ClickRipple] {
        &self.ripples[..self.count]
    }
}

/// Per-frame per-axis subpixel-exact `TargetDot` plan (`<= 0.5` physical px per axis / `<= √0.5 px` Euclidean).
#[derive(Debug, Clone, Copy)]
pub struct TargetDotPlan {
    pub rect: LogicalRect,
    pub alpha_bits: u64,
    pub local_dot: TargetRipple,
}

/// Discriminated per-frame payload for one of the 2 `WorldFxBackground` slots.
#[derive(Debug, Clone, Copy)]
pub enum BgSlotPlan {
    Idle,
    TargetDot(TargetDotPlan),
    ClickRipples(RippleSlotPlan),
}

/// Per-frame remote foreground `WorldHit` plan (Slot 2 = `WorldHitForeground`).
#[derive(Debug, Clone, Copy)]
pub struct RemoteHitPlan {
    pub rect: LogicalRect,
    pub world_pt: (f64, f64),
    pub progress: f64,
}

/// Complete zero-allocation per-frame layout plan for the `PetWindow` + strictly `<= 3` WorldFx windows.
#[derive(Debug, Clone, Copy)]
pub struct OverlayFramePlan {
    pub pet_rect: LogicalRect,
    pub pet_tier: u32,
    pub pet_tier_changed: bool,
    pub render_world_hit_local: bool,
    /// Click ripples immutably owned by `PetWindow` (drawn underneath pet shadow & fur in `pet_buf`, RFC F3!).
    pub local_ripples: RippleSlotPlan,
    /// Strictly 2 `WorldFxBackground` slots (Slots 0 & 1).
    pub bg_slots: [BgSlotPlan; MAX_BG_FX_SLOTS],
    /// Strictly 1 `WorldHitForeground` slot (Slot 2).
    pub remote_hit: Option<RemoteHitPlan>,
}

/// Platform-independent production overlay layout & immutable effect-ownership engine.
pub struct OverlayLayoutEngine {
    base_tier: u32,
    tier_hyst: TierHysteresis,
    pet_rect: LogicalRect,
    ripple_buf_w: u32,
    ripple_buf_h: u32,
    remote_hit_buf_w: u32,
    remote_hit_buf_h: u32,
    local_ripple_count: usize,
    local_ripples: [RippleKey; MAX_RIPPLES_PER_SLOT],
    bg_slots: [BgSlotState; MAX_BG_FX_SLOTS],
    evicted_count: usize,
    evicted_ripples: [RippleKey; MAX_EVICTED_TOMBSTONES],
    next_slot_seq: u64,
    active_hit_owner: Option<EffectOwner>,
    active_hit_anchor: Option<(f64, f64)>,
}

impl OverlayLayoutEngine {
    /// Create a layout from the size multiplier in pet settings.
    pub fn new(cx0: f64, cy0: f64, base_tier: u32, pet_scale: f64) -> Self {
        Self::new_with_render_scale(cx0, cy0, base_tier, pet_scale * RENDER_SCALE)
    }

    /// Allocate effects with the same unshrunk logical points per rig unit as the presenter.
    pub fn new_with_render_scale(cx0: f64, cy0: f64, base_tier: u32, render_scale: f64) -> Self {
        let pet_rect = LogicalRect {
            x: (cx0 - (base_tier as f64) * 0.5).floor(),
            y: (cy0 - (base_tier as f64) * 0.5).floor(),
            width: base_tier as f64,
            height: base_tier as f64,
        };

        let mut layout = Self {
            base_tier,
            tier_hyst: TierHysteresis::new(base_tier, 3.0),
            pet_rect,
            ripple_buf_w: 0,
            ripple_buf_h: 0,
            remote_hit_buf_w: 0,
            remote_hit_buf_h: 0,
            local_ripple_count: 0,
            local_ripples: [RippleKey {
                started_at_bits: 0,
                x_bits: 0,
                y_bits: 0,
            }; MAX_RIPPLES_PER_SLOT],
            bg_slots: [BgSlotState::empty(); MAX_BG_FX_SLOTS],
            evicted_count: 0,
            evicted_ripples: [RippleKey {
                started_at_bits: 0,
                x_bits: 0,
                y_bits: 0,
            }; MAX_EVICTED_TOMBSTONES],
            next_slot_seq: 1,
            active_hit_owner: None,
            active_hit_anchor: None,
        };
        layout.update_render_scale(render_scale);
        layout
    }

    pub fn ripple_surface_size(&self) -> (u32, u32) {
        (self.ripple_buf_w, self.ripple_buf_h)
    }

    pub fn remote_hit_surface_size(&self) -> (u32, u32) {
        (self.remote_hit_buf_w, self.remote_hit_buf_h)
    }

    /// Update effect sizes on size changes, retaining the owners of in-flight ripples.
    pub fn update_render_scale(&mut self, render_scale: f64) {
        let worst_rip = click_ripple_max_bounds(
            &ClickRipple {
                x: 0.0,
                y: 0.0,
                started_at: 0.0,
                duration: 0.5,
                scale_mult: 1.45,
            },
            render_scale,
        );
        self.ripple_buf_w = (worst_rip.width.ceil() as u32).max(140);
        self.ripple_buf_h = (worst_rip.height.ceil() as u32).max(80);
        let worst_hit = world_hit_max_bounds(0.0, 0.0, render_scale);
        self.remote_hit_buf_w = ((worst_hit.width.ceil() as u32) + 8).max(96);
        self.remote_hit_buf_h = ((worst_hit.height.ceil() as u32) + 8).max(96);

        let min_w = self.ripple_buf_w as f64;
        let min_h = self.ripple_buf_h as f64;
        for slot in &mut self.bg_slots {
            if slot.role == BgSlotRole::ClickRipples
                && (slot.rect.width < min_w || slot.rect.height < min_h)
            {
                let cx = slot.rect.x + slot.rect.width * 0.5;
                let cy = slot.rect.y + slot.rect.height * 0.5;
                let nw = slot.rect.width.max(min_w);
                let nh = slot.rect.height.max(min_h);
                slot.rect = LogicalRect {
                    x: (cx - nw * 0.5).floor(),
                    y: (cy - nh * 0.5).floor(),
                    width: nw,
                    height: nh,
                };
            }
        }
    }

    pub fn current_pet_tier(&self) -> u32 {
        self.tier_hyst.current().max(self.base_tier)
    }

    pub fn current_pet_rect(&self) -> LogicalRect {
        self.pet_rect
    }

    /// Resets transient effect slot assignments (e.g., on display epoch change or pause).
    pub fn reset_transient_effects(&mut self) {
        self.local_ripple_count = 0;
        self.bg_slots = [BgSlotState::empty(); MAX_BG_FX_SLOTS];
        self.evicted_count = 0;
        self.active_hit_owner = None;
        self.active_hit_anchor = None;
    }

    fn is_local_ripple(&self, key: RippleKey) -> bool {
        self.local_ripples[..self.local_ripple_count].contains(&key)
    }

    fn is_evicted(&self, key: RippleKey) -> bool {
        self.evicted_ripples[..self.evicted_count].contains(&key)
    }

    fn mark_evicted(&mut self, key: RippleKey) {
        if self.is_evicted(key) {
            return;
        }
        if self.evicted_count < MAX_EVICTED_TOMBSTONES {
            self.evicted_ripples[self.evicted_count] = key;
            self.evicted_count += 1;
        } else {
            self.evicted_ripples.copy_within(1..MAX_EVICTED_TOMBSTONES, 0);
            self.evicted_ripples[MAX_EVICTED_TOMBSTONES - 1] = key;
        }
    }

    fn evict_slot_members(&mut self, slot_idx: usize) {
        let count = self.bg_slots[slot_idx].member_count;
        let members = self.bg_slots[slot_idx].members;
        for &k in &members[..count] {
            self.mark_evicted(k);
        }
        self.bg_slots[slot_idx].member_count = 0;
    }

    /// Computes the complete zero-clipping, immutable-ownership layout plan for this frame.
    /// `max_render_scale` MUST be the maximum attainable render scale over an effect's lifetime
    /// (e.g. `settings.size * RENDER_SCALE`, always `>= render_scale`) so hover-shrink release never clips!
    #[allow(clippy::too_many_arguments)]
    pub fn plan_frame(
        &mut self,
        pose: &RigPose3D,
        facing_angle: f64,
        species: &SpeciesProfile,
        pet_x: f64,
        ground_world_y: f64,
        render_scale: f64,
        max_render_scale: f64,
        scale_factor: f64,
        dt_sec: f64,
        show_ground_shadow: bool,
        show_bones: bool,
        click_ripples: &[ClickRipple],
        target_dot: Option<TargetRipple>,
    ) -> OverlayFramePlan {
        let lifetime_scale = if max_render_scale.is_finite() {
            max_render_scale.max(render_scale)
        } else {
            render_scale
        };

        // 0. Prune expired local ripples, evicted tombstones, and background ripple members FIRST!
        {
            let mut keep_loc = 0usize;
            for idx in 0..self.local_ripple_count {
                let key = self.local_ripples[idx];
                if click_ripples.iter().any(|r| RippleKey::from_ripple(r) == key) {
                    self.local_ripples[keep_loc] = key;
                    keep_loc += 1;
                }
            }
            self.local_ripple_count = keep_loc;
        }
        {
            let mut keep_ev = 0usize;
            for idx in 0..self.evicted_count {
                let key = self.evicted_ripples[idx];
                if click_ripples.iter().any(|r| RippleKey::from_ripple(r) == key) {
                    self.evicted_ripples[keep_ev] = key;
                    keep_ev += 1;
                }
            }
            self.evicted_count = keep_ev;
        }
        for slot in &mut self.bg_slots {
            if slot.role != BgSlotRole::ClickRipples {
                continue;
            }
            let mut keep = 0usize;
            for idx in 0..slot.member_count {
                let key = slot.members[idx];
                if click_ripples.iter().any(|r| RippleKey::from_ripple(r) == key) {
                    slot.members[keep] = key;
                    keep += 1;
                }
            }
            slot.member_count = keep;
            if keep == 0 {
                slot.role = BgSlotRole::Idle;
            }
        }

        // 1. PetWindow zero-clipping bounds & tier hysteresis (enclosing pet + surviving local ripples <= 576px max tier, P1-R6-01!)
        //    Pet visibility ALWAYS has top priority. Live local ripples are folded in newest-first while
        //    the union remains within `MAX_PET_CONTENT_SPAN` (572px <= 576px tier with floor margin). Any
        //    local ripple outrun past 576px is tombstoned in `evicted_ripples` so it NEVER clips the pet,
        //    NEVER migrates to WorldFx, and NEVER resurrects!
        let outline_width =
            RenderPetOptions::new(pose, facing_angle, species, pet_x, ground_world_y, render_scale)
                .outline_width;
        let pet_bounds = estimate_pet_world_bounds(
            pose,
            facing_angle,
            species,
            pet_x,
            ground_world_y,
            render_scale,
            outline_width,
            show_ground_shadow,
            show_bones,
        );
        let mut required_pet_box = pet_bounds;
        let mut keep_flags = [false; MAX_RIPPLES_PER_SLOT];
        for idx in (0..self.local_ripple_count).rev() {
            let key = self.local_ripples[idx];
            if let Some(rip) = click_ripples.iter().find(|r| RippleKey::from_ripple(r) == key) {
                let cand = required_pet_box.union(click_ripple_max_bounds(rip, lifetime_scale));
                if cand.width <= MAX_PET_CONTENT_SPAN && cand.height <= MAX_PET_CONTENT_SPAN {
                    required_pet_box = cand;
                    keep_flags[idx] = true;
                } else {
                    self.mark_evicted(key);
                }
            }
        }
        {
            let mut keep_loc = 0usize;
            for idx in 0..self.local_ripple_count {
                if keep_flags[idx] {
                    self.local_ripples[keep_loc] = self.local_ripples[idx];
                    keep_loc += 1;
                }
            }
            self.local_ripple_count = keep_loc;
        }
        let req_span = required_pet_box
            .width
            .max(required_pet_box.height)
            .ceil()
            .max(self.base_tier as f64) as u32;
        let mut tier_changed = self.tier_hyst.update(req_span, dt_sec);
        let mut cur_tier = self.tier_hyst.current().max(self.base_tier);
        let pad_margin = if required_pet_box.width.max(required_pet_box.height) + 28.0 <= cur_tier as f64 {
            14.0
        } else {
            2.0
        };
        if tier_changed || !self.pet_rect.contains_rect(required_pet_box, pad_margin) {
            let bcx = required_pet_box.x + required_pet_box.width * 0.5;
            let bcy = required_pet_box.y + required_pet_box.height * 0.5;
            self.pet_rect = LogicalRect {
                x: (bcx - (cur_tier as f64) * 0.5).floor(),
                y: (bcy - (cur_tier as f64) * 0.5).floor(),
                width: cur_tier as f64,
                height: cur_tier as f64,
            };
        }

        // 2. Immutable lifetime ownership for `paw_impact.world_hit` (RFC F3, Slot 2 = WorldHitForeground)
        let mut render_world_hit_local = false;
        let mut remote_hit: Option<RemoteHitPlan> = None;
        if let Some(impact) = pose.vfx.paw_impact {
            if let Some((wx, wy)) = impact.world_hit {
                let is_same_hit = self
                    .active_hit_anchor
                    .map(|(ax, ay)| (ax - wx).abs() < 0.5 && (ay - wy).abs() < 0.5)
                    .unwrap_or(false);
                let hit_b = world_hit_max_bounds(wx, wy, lifetime_scale);
                if !is_same_hit {
                    let combined = required_pet_box.union(hit_b);
                    let owner = if combined.width <= MAX_PET_CONTENT_SPAN
                        && combined.height <= MAX_PET_CONTENT_SPAN
                        && self.pet_rect.contains_rect(combined, 12.0)
                    {
                        EffectOwner::PetWindow
                    } else {
                        EffectOwner::WorldFxSlot(2)
                    };
                    self.active_hit_owner = Some(owner);
                    self.active_hit_anchor = Some((wx, wy));
                }
                match self.active_hit_owner {
                    Some(EffectOwner::PetWindow) => {
                        if self.pet_rect.contains_rect(hit_b, 2.0) {
                            render_world_hit_local = true;
                        } else {
                            let combined = required_pet_box.union(hit_b);
                            if combined.width <= MAX_PET_CONTENT_SPAN
                                && combined.height <= MAX_PET_CONTENT_SPAN
                            {
                                // The renderer pads the hit bounds by two points on each side.
                                // Reserve that margin before snapping the window origin to pixels.
                                let span = (combined.width.max(combined.height) + 4.0)
                                    .ceil()
                                    .max(cur_tier as f64) as u32;
                                if self.tier_hyst.update(span, dt_sec) {
                                    tier_changed = true;
                                }
                                cur_tier = self.tier_hyst.current().max(cur_tier);
                                let cx_u = combined.x + combined.width * 0.5;
                                let cy_u = combined.y + combined.height * 0.5;
                                self.pet_rect = LogicalRect {
                                    x: (cx_u - (cur_tier as f64) * 0.5).floor(),
                                    y: (cy_u - (cur_tier as f64) * 0.5).floor(),
                                    width: cur_tier as f64,
                                    height: cur_tier as f64,
                                };
                                required_pet_box = combined;
                                render_world_hit_local = true;
                            }
                            // Else: pet outran local world_hit past 576px max tier -> suppress local hit without migrating or clipping pet!
                        }
                    }
                    Some(EffectOwner::WorldFxSlot(_)) => {
                        let hw = (hit_b.width.ceil() as u32 + 8).max(self.remote_hit_buf_w) as f64;
                        let hh = (hit_b.height.ceil() as u32 + 8).max(self.remote_hit_buf_h) as f64;
                        let hr = LogicalRect {
                            x: (wx - hw * 0.5).floor(),
                            y: (wy - hh * 0.5).floor(),
                            width: hw,
                            height: hh,
                        };
                        remote_hit = Some(RemoteHitPlan {
                            rect: hr,
                            world_pt: (wx, wy),
                            progress: impact.progress,
                        });
                    }
                    None => {}
                }
            } else {
                self.active_hit_owner = None;
                self.active_hit_anchor = None;
            }
        } else {
            self.active_hit_owner = None;
            self.active_hit_anchor = None;
        }

        // 3. Allocate/update TargetDot in background slots (RFC P2-01: TargetDot protected from ripple eviction!)
        let dpr = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        let target_plan_opt = target_dot.map(|dot| {
            let snapped_x = ((dot.x - 14.0) * dpr).round() / dpr;
            let snapped_y = ((dot.y - 14.0) * dpr).round() / dpr;
            let clamped_alpha = dot.alpha.clamp(0.0, 1.0);
            TargetDotPlan {
                rect: LogicalRect {
                    x: snapped_x,
                    y: snapped_y,
                    width: 28.0,
                    height: 28.0,
                },
                alpha_bits: clamped_alpha.to_bits(),
                local_dot: TargetRipple {
                    x: 14.0,
                    y: 14.0,
                    alpha: clamped_alpha,
                },
            }
        });

        let mut target_slot_idx: Option<usize> = None;
        if let Some(td) = target_plan_opt {
            if let Some(existing) = self
                .bg_slots
                .iter()
                .position(|s| s.role == BgSlotRole::TargetDot)
            {
                self.bg_slots[existing].rect = td.rect;
                target_slot_idx = Some(existing);
            } else {
                let chosen = if self.bg_slots[0].role == BgSlotRole::Idle {
                    0
                } else if let Some(idle_idx) =
                    self.bg_slots.iter().position(|s| s.role == BgSlotRole::Idle)
                {
                    idle_idx
                } else {
                    let mut oldest_idx = 0usize;
                    let mut oldest_seq = u64::MAX;
                    for (i, s) in self.bg_slots.iter().enumerate() {
                        if s.assigned_seq < oldest_seq {
                            oldest_seq = s.assigned_seq;
                            oldest_idx = i;
                        }
                    }
                    self.evict_slot_members(oldest_idx);
                    oldest_idx
                };
                self.bg_slots[chosen].role = BgSlotRole::TargetDot;
                self.bg_slots[chosen].rect = td.rect;
                self.bg_slots[chosen].assigned_seq = self.next_slot_seq;
                self.next_slot_seq = self.next_slot_seq.wrapping_add(1);
                target_slot_idx = Some(chosen);
            }
        } else {
            for slot in &mut self.bg_slots {
                if slot.role == BgSlotRole::TargetDot {
                    slot.role = BgSlotRole::Idle;
                }
            }
        }

        // 4. Assign newly spawned ClickRipples:
        //    - First check immutable `PetWindow` ownership (RFC F3 / P1-R5-01): if lifetime bounds leave
        //      room for motion and fit inside `pet_rect` with margin `4.0` (and `local_ripple_count < MAX_RIPPLES_PER_SLOT`),
        //      bind immutably to `PetWindow` (zero WorldFx slots consumed or evicted!).
        //    - Otherwise assign to bounded `bg_slots` (sharing eligible slot via `lifetime_scale`,
        //      then idle slot 1 -> idle slot 0 -> evict oldest non-TargetDot slot with tombstone).
        for rip in click_ripples {
            let key = RippleKey::from_ripple(rip);
            if self.is_local_ripple(key)
                || self.is_evicted(key)
                || self.bg_slots.iter().any(|s| s.contains_key(key))
            {
                continue;
            }
            let rb = click_ripple_max_bounds(rip, lifetime_scale);

            // A large ripple can fill nearly the entire maximum tier. Leave
            // room for the cat to move half a body past the wave before
            // committing it to a window it cannot leave during its lifetime.
            let cand_local = required_pet_box.union(rb);
            if self.local_ripple_count < MAX_RIPPLES_PER_SLOT
                && rb.width + pet_bounds.width * 0.5 <= MAX_PET_CONTENT_SPAN
                && rb.height + pet_bounds.height * 0.5 <= MAX_PET_CONTENT_SPAN
                && cand_local.width <= MAX_PET_CONTENT_SPAN
                && cand_local.height <= MAX_PET_CONTENT_SPAN
                && self.pet_rect.contains_rect(rb, 4.0)
            {
                self.local_ripples[self.local_ripple_count] = key;
                self.local_ripple_count += 1;
                required_pet_box = cand_local;
                continue;
            }

            let mut shared = false;
            for slot in &mut self.bg_slots {
                if slot.role == BgSlotRole::ClickRipples
                    && slot.rect.contains_rect(rb, 0.0)
                    && slot.member_count < MAX_RIPPLES_PER_SLOT
                {
                    let _ = slot.push_key(key);
                    shared = true;
                    break;
                }
            }
            if shared {
                continue;
            }

            let chosen = if self.bg_slots[1].role == BgSlotRole::Idle {
                Some(1)
            } else if self.bg_slots[0].role == BgSlotRole::Idle {
                Some(0)
            } else {
                let mut oldest_idx = None;
                let mut oldest_seq = u64::MAX;
                for (i, s) in self.bg_slots.iter().enumerate() {
                    if s.role == BgSlotRole::ClickRipples && s.assigned_seq < oldest_seq {
                        oldest_seq = s.assigned_seq;
                        oldest_idx = Some(i);
                    }
                }
                if let Some(ev_idx) = oldest_idx {
                    self.evict_slot_members(ev_idx);
                }
                oldest_idx
            };

            if let Some(idx) = chosen {
                let w = (rb.width.ceil() as u32).max(self.ripple_buf_w) as f64;
                let h = (rb.height.ceil() as u32).max(self.ripple_buf_h) as f64;
                let slot = &mut self.bg_slots[idx];
                slot.role = BgSlotRole::ClickRipples;
                slot.rect = LogicalRect {
                    x: (rip.x - w * 0.5).floor(),
                    y: (rip.y - h * 0.5).floor(),
                    width: w,
                    height: h,
                };
                slot.assigned_seq = self.next_slot_seq;
                self.next_slot_seq = self.next_slot_seq.wrapping_add(1);
                slot.member_count = 0;
                let _ = slot.push_key(key);
            } else {
                self.mark_evicted(key);
            }
        }

        // 5. Materialize zero-alloc `local_ripples` & `bg_slots` plans!
        let mut local_rip_plan = RippleSlotPlan::empty(self.pet_rect);
        for rip in click_ripples {
            let key = RippleKey::from_ripple(rip);
            if self.is_local_ripple(key) && local_rip_plan.count < MAX_RIPPLES_PER_SLOT {
                local_rip_plan.ripples[local_rip_plan.count] = *rip;
                local_rip_plan.count += 1;
            }
        }

        let mut bg_plans = [BgSlotPlan::Idle; MAX_BG_FX_SLOTS];
        for (i, slot) in self.bg_slots.iter_mut().enumerate() {
            match slot.role {
                BgSlotRole::Idle => {}
                BgSlotRole::TargetDot => {
                    if target_slot_idx == Some(i) {
                        if let Some(td) = target_plan_opt {
                            bg_plans[i] = BgSlotPlan::TargetDot(td);
                        }
                    }
                }
                BgSlotRole::ClickRipples => {
                    // P1-R2-07: Recompute enclosing rect for occupied ripple slots whenever active
                    // ripples grow (e.g. live settings.size increase 1.0 -> 2.5) while strictly
                    // preserving RFC F3 slot ownership and avoiding any mid-flight clipping!
                    let mut member_union: Option<LogicalRect> = None;
                    let mut rp = RippleSlotPlan::empty(slot.rect);
                    for rip in click_ripples {
                        let key = RippleKey::from_ripple(rip);
                        if slot.contains_key(key) && rp.count < MAX_RIPPLES_PER_SLOT {
                            let rb = click_ripple_max_bounds(rip, lifetime_scale);
                            member_union = Some(match member_union {
                                Some(u) => u.union(rb),
                                None => rb,
                            });
                            rp.ripples[rp.count] = *rip;
                            rp.count += 1;
                        }
                    }
                    if let Some(u) = member_union {
                        if !slot.rect.contains_rect(u, 0.0) {
                            let cx = u.x + u.width * 0.5;
                            let cy = u.y + u.height * 0.5;
                            let nw = (u.width.ceil() as u32).max(self.ripple_buf_w) as f64;
                            let nh = (u.height.ceil() as u32).max(self.ripple_buf_h) as f64;
                            slot.rect = LogicalRect {
                                x: (cx - nw * 0.5).floor(),
                                y: (cy - nh * 0.5).floor(),
                                width: nw,
                                height: nh,
                            };
                            rp.rect = slot.rect;
                        }
                    }
                    if rp.count > 0 {
                        bg_plans[i] = BgSlotPlan::ClickRipples(rp);
                    }
                }
            }
        }

        OverlayFramePlan {
            pet_rect: self.pet_rect,
            pet_tier: cur_tier,
            pet_tier_changed: tier_changed,
            render_world_hit_local,
            local_ripples: local_rip_plan,
            bg_slots: bg_plans,
            remote_hit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paw_core::controller::PetController;
    use paw_core::species::BLACK_CAT;
    use paw_core::types::{ClipId, PetSettings};

    #[test]
    fn occupied_ripple_slot_expands_on_live_pet_scale_growth_without_losing_ownership() {
        let mut ctrl = PetController::new(400.0, 300.0, 42);
        let scale = RENDER_SCALE;
        let mut layout = OverlayLayoutEngine::new_with_render_scale(400.0, 300.0, 192, scale);
        let species = &BLACK_CAT;

        // In reach, with lifetime bounds extending outside the pet window.
        ctrl.on_mouse_down(1, 455.0, 300.0, 100.0);
        assert_eq!(ctrl.get_active_clip(), ClipId::BothPaws);
        let mut pose1 = ctrl.step(0.016, 116.0, None);
        let mut now = 116.0;
        assert!(ctrl.click_ripples.is_empty());
        for _ in 0..10 {
            now += 16.0;
            pose1 = ctrl.step(0.016, now, None);
        }
        assert_eq!(ctrl.click_ripples.len(), 1);
        let plan1 = layout.plan_frame(
            &pose1,
            ctrl.facing_angle,
            species,
            ctrl.x,
            ctrl.y,
            scale,
            scale,
            1.0,
            0.016,
            true,
            false,
            &ctrl.click_ripples,
            None,
        );
        let initial_slot = plan1
            .bg_slots
            .iter()
            .enumerate()
            .find_map(|(idx, s)| match s {
                BgSlotPlan::ClickRipples(rp) => Some((idx, rp.rect)),
                _ => None,
            })
            .expect("far ripple must occupy a ClickRipples slot");
        assert_eq!(initial_slot.1.width, layout.ripple_surface_size().0 as f64);
        assert!(initial_slot.1.width >= 279.0);

        // Live resize to 2.5 while the SAME ripple is still mid-flight!
        let max_scale = 2.5 * scale;
        layout.update_render_scale(max_scale);
        ctrl.update_settings(PetSettings {
            size: 2.5,
            ..ctrl.settings.clone()
        });
        let pose2 = ctrl.step(0.05, now + 50.0, None);
        let plan2 = layout.plan_frame(
            &pose2,
            ctrl.facing_angle,
            species,
            ctrl.x,
            ctrl.y,
            max_scale,
            max_scale,
            1.0,
            0.05,
            true,
            false,
            &ctrl.click_ripples,
            None,
        );
        let grown_slot = plan2
            .bg_slots
            .iter()
            .enumerate()
            .find_map(|(idx, s)| match s {
                BgSlotPlan::ClickRipples(rp) => Some((idx, rp.rect, rp.ripples[0])),
                _ => None,
            })
            .expect("existing ripple must remain in its ClickRipples slot");

        // Ownership preserved (same slot index) AND rect expanded to enclose full 2.5x ripple!
        assert_eq!(grown_slot.0, initial_slot.0, "RFC F3 slot ownership must be preserved");
        let needed = click_ripple_max_bounds(&grown_slot.2, max_scale);
        assert!(
            grown_slot.1.contains_rect(needed, 0.0),
            "Occupied ripple slot {:?} must strictly enclose grown ripple bounds {:?}",
            grown_slot.1,
            needed
        );
        assert!(grown_slot.1.width >= 380.0);
    }
}
