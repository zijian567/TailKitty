//! Unified Window Coordinator (RFC v2.1 Clause F3):
//! - Manages 3 logical drawing layers: WorldFxBackground < PetBody < WorldHitForeground.
//! - Maintains dynamic tiered hysteresis for PetWindow (192..576 logical px).
//! - Assigns immutable EffectOwner at spawn time (NEVER migrates an effect mid-flight!).
//! - Evicts oldest non-TargetDot effect first when bounded WorldFx pool is full (P2-01).
//! - Increments `display_epoch` and cancels all transient effects on monitor/DPI/lock changes.

use paw_core::{
    DisplayEpoch, DisplayKey, EffectOwner, LogicalRect, SurfaceLayerRole, TierHysteresis,
};

pub const MAX_WORLD_FX_SLOTS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    ClickRipple,
    TargetDot,
    WorldHitSpark,
}

impl EffectKind {
    pub fn layer_role(self) -> SurfaceLayerRole {
        match self {
            EffectKind::ClickRipple | EffectKind::TargetDot => SurfaceLayerRole::WorldFxBackground,
            EffectKind::WorldHitSpark => SurfaceLayerRole::WorldHitForeground,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TrackedEffect {
    pub id: u64,
    pub kind: EffectKind,
    pub owner: EffectOwner,
    pub max_bounds: LogicalRect,
    pub created_epoch: DisplayEpoch,
    pub started_at_sec: f64,
    pub duration_sec: f64,
    pub expires_at_sec: f64,
}

impl TrackedEffect {
    pub fn progress(&self, now_sec: f64) -> f32 {
        (((now_sec - self.started_at_sec) / self.duration_sec.max(0.01)).clamp(0.0, 1.0)) as f32
    }
}

#[derive(Debug, Clone)]
pub struct WorldFxSlot {
    pub slot_index: usize,
    pub role: SurfaceLayerRole,
    pub active: bool,
    pub rect: LogicalRect,
    pub owner_effect_id: Option<u64>,
    pub owner_kind: Option<EffectKind>,
    pub assigned_seq: u64,
}

/// Platform-independent window lifecycle, tiering, and immutable effect ownership coordinator.
pub struct WindowCoordinator {
    epoch: DisplayEpoch,
    active_display: Option<DisplayKey>,
    pet_tier: TierHysteresis,
    pet_rect: LogicalRect,
    world_fx_slots: Vec<WorldFxSlot>,
    effects: Vec<TrackedEffect>,
    next_effect_id: u64,
}

impl WindowCoordinator {
    pub fn new(initial_cx: f64, initial_cy: f64) -> Self {
        let tier = TierHysteresis::new(192, 3.0);
        let size = tier.current() as f64;
        let slots = (0..MAX_WORLD_FX_SLOTS)
            .map(|i| WorldFxSlot {
                slot_index: i,
                role: if i == MAX_WORLD_FX_SLOTS - 1 {
                    SurfaceLayerRole::WorldHitForeground
                } else {
                    SurfaceLayerRole::WorldFxBackground
                },
                active: false,
                rect: LogicalRect { x: 0.0, y: 0.0, width: 28.0, height: 28.0 },
                owner_effect_id: None,
                owner_kind: None,
                assigned_seq: 0,
            })
            .collect();
        Self {
            epoch: DisplayEpoch(1),
            active_display: None,
            pet_tier: tier,
            pet_rect: LogicalRect::centered(initial_cx, initial_cy, size, size),
            world_fx_slots: slots,
            effects: Vec::new(),
            next_effect_id: 1,
        }
    }

    pub fn display_epoch(&self) -> DisplayEpoch {
        self.epoch
    }

    pub fn pet_rect(&self) -> LogicalRect {
        self.pet_rect
    }

    pub fn pet_tier(&self) -> u32 {
        self.pet_tier.current()
    }

    pub fn world_fx_slots(&self) -> &[WorldFxSlot] {
        &self.world_fx_slots
    }

    pub fn active_effects(&self) -> &[TrackedEffect] {
        &self.effects
    }

    pub fn effect_by_id(&self, id: u64) -> Option<&TrackedEffect> {
        self.effects.iter().find(|e| e.id == id)
    }

    /// Updates active display key; returns `Some((new_epoch, freed_slot_indices))` when monitor/DPI/color-space
    /// changed and all transient state & active WorldFx windows were invalidated under a new `DisplayEpoch` (P1-5).
    pub fn sync_display(
        &mut self,
        key: DisplayKey,
        cursor_x: f64,
        cursor_y: f64,
    ) -> Option<(DisplayEpoch, Vec<usize>)> {
        if self.active_display == Some(key) {
            return None;
        }
        let had_prev = self.active_display.is_some();
        self.active_display = Some(key);
        if had_prev {
            Some(self.invalidate_epoch(cursor_x, cursor_y))
        } else {
            let sz = self.pet_tier.current() as f64;
            self.pet_rect = LogicalRect::centered(cursor_x, cursor_y, sz, sz);
            None
        }
    }

    /// Forces a new `DisplayEpoch` (e.g. monitor disconnect, lock-screen, sleep/wake recovery),
    /// cancelling all effects and returning ALL previously active WorldFx slot indices so callers
    /// can hide and release their native windows immediately (P1-5!).
    pub fn invalidate_epoch(&mut self, new_cx: f64, new_cy: f64) -> (DisplayEpoch, Vec<usize>) {
        self.epoch = self.epoch.next();
        self.effects.clear();
        let mut freed = Vec::new();
        for slot in &mut self.world_fx_slots {
            if slot.active || slot.owner_effect_id.is_some() {
                freed.push(slot.slot_index);
            }
            slot.active = false;
            slot.owner_effect_id = None;
            slot.owner_kind = None;
        }
        let sz = self.pet_tier.current() as f64;
        self.pet_rect = LogicalRect::centered(new_cx, new_cy, sz, sz);
        (self.epoch, freed)
    }

    /// Updates PetWindow tier and position with deadzone hysteresis so small local pet moves
    /// happen inside the existing window surface without unnecessary OS window moves.
    /// Returns `(tier_changed, window_moved)`.
    pub fn update_pet_bounds(
        &mut self,
        pet_cx: f64,
        pet_cy: f64,
        required_span_px: u32,
        content_half_span: f64,
        dt_sec: f64,
    ) -> (bool, bool) {
        let tier_changed = self.pet_tier.update(required_span_px, dt_sec);
        let sz = self.pet_tier.current() as f64;
        if tier_changed {
            self.pet_rect = LogicalRect::centered(pet_cx, pet_cy, sz, sz);
            return (true, true);
        }

        let content_box = LogicalRect::centered(
            pet_cx,
            pet_cy,
            content_half_span * 2.0,
            content_half_span * 2.0,
        );
        if !self.pet_rect.contains_rect(content_box, 12.0) {
            self.pet_rect = LogicalRect::centered(pet_cx, pet_cy, sz, sz);
            return (false, true);
        }
        (false, false)
    }

    /// Upserts the cursor TargetDot in-place inside its dedicated background slot so rapid cursor
    /// motion moves the dot without churning effect IDs or evicting active click ripples.
    pub fn upsert_target_dot(&mut self, bounds: LogicalRect, now_sec: f64) -> Option<(u64, EffectOwner)> {
        if let Some(existing) = self.effects.iter_mut().find(|e| e.kind == EffectKind::TargetDot) {
            existing.max_bounds = bounds;
            existing.expires_at_sec = now_sec + 0.5;
            if let EffectOwner::WorldFxSlot(idx) = existing.owner {
                if let Some(slot) = self.world_fx_slots.get_mut(idx) {
                    slot.rect = bounds;
                    slot.active = true;
                }
            }
            return Some((existing.id, existing.owner));
        }
        self.spawn_effect(EffectKind::TargetDot, bounds, now_sec, 0.5)
    }

    /// Spawns a world-space effect and assigns its IMMUTABLE lifetime owner (RFC F3):
    /// - Returns `(effect_id, EffectOwner)` so callers can assert immutable lifetime ownership.
    /// - When recycling a full layer role, evicts the OLDEST non-TargetDot effect by `assigned_seq`
    ///   (falling back to oldest overall only if all slots hold TargetDots).
    pub fn spawn_effect(
        &mut self,
        kind: EffectKind,
        max_bounds: LogicalRect,
        now_sec: f64,
        duration_sec: f64,
    ) -> Option<(u64, EffectOwner)> {
        let id = self.next_effect_id;
        self.next_effect_id = self.next_effect_id.wrapping_add(1).max(1);
        let dur = duration_sec.max(0.01);

        let prefer_pet = kind != EffectKind::TargetDot && self.pet_rect.contains_rect(max_bounds, 4.0);
        let owner = if prefer_pet {
            EffectOwner::PetWindow
        } else {
            let role = kind.layer_role();
            let slot_idx = self
                .world_fx_slots
                .iter()
                .position(|s| !s.active && s.role == role)
                .or_else(|| {
                    // Evict oldest evictable (non-TargetDot) slot in this layer role (P2-01!)
                    self.world_fx_slots
                        .iter()
                        .filter(|s| s.role == role && s.owner_kind != Some(EffectKind::TargetDot))
                        .min_by_key(|s| s.assigned_seq)
                        .map(|s| s.slot_index)
                })
                .or_else(|| {
                    self.world_fx_slots
                        .iter()
                        .filter(|s| s.role == role)
                        .min_by_key(|s| s.assigned_seq)
                        .map(|s| s.slot_index)
                })?;

            if let Some(old_id) = self.world_fx_slots[slot_idx].owner_effect_id {
                self.effects.retain(|e| e.id != old_id);
            }
            let slot = &mut self.world_fx_slots[slot_idx];
            slot.active = true;
            slot.rect = max_bounds;
            slot.owner_effect_id = Some(id);
            slot.owner_kind = Some(kind);
            slot.assigned_seq = id;
            EffectOwner::WorldFxSlot(slot_idx)
        };

        self.effects.push(TrackedEffect {
            id,
            kind,
            owner,
            max_bounds,
            created_epoch: self.epoch,
            started_at_sec: now_sec,
            duration_sec: dur,
            expires_at_sec: now_sec + dur,
        });
        Some((id, owner))
    }

    /// Prunes expired effects and releases any idle WorldFx slots immediately.
    /// Returns the list of slot indices that just transitioned from active -> idle.
    pub fn prune_effects(&mut self, now_sec: f64) -> Vec<usize> {
        let mut expired_slots = Vec::new();
        self.effects.retain(|e| {
            let keep = now_sec < e.expires_at_sec && e.created_epoch == self.epoch;
            if !keep {
                if let EffectOwner::WorldFxSlot(idx) = e.owner {
                    expired_slots.push((idx, e.id));
                }
            }
            keep
        });
        let mut freed = Vec::new();
        for (idx, eid) in expired_slots {
            if let Some(slot) = self.world_fx_slots.get_mut(idx) {
                if slot.owner_effect_id == Some(eid) {
                    slot.active = false;
                    slot.owner_effect_id = None;
                    slot.owner_kind = None;
                    freed.push(idx);
                }
            }
        }
        freed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_ripple_stays_in_pet_window_and_far_ripple_uses_bounded_world_fx() {
        let mut coord = WindowCoordinator::new(400.0, 300.0);
        let (_, near) = coord
            .spawn_effect(
                EffectKind::ClickRipple,
                LogicalRect::centered(410.0, 305.0, 90.0, 40.0),
                1.0,
                0.5,
            )
            .unwrap();
        assert_eq!(near, EffectOwner::PetWindow);

        let (_, far) = coord
            .spawn_effect(
                EffectKind::ClickRipple,
                LogicalRect::centered(624.0, 300.0, 120.0, 60.0),
                1.0,
                0.5,
            )
            .unwrap();
        let (_, dot) = coord
            .spawn_effect(
                EffectKind::TargetDot,
                LogicalRect::centered(1200.0, 300.0, 28.0, 28.0),
                1.0,
                1.0,
            )
            .unwrap();
        assert!(matches!(far, EffectOwner::WorldFxSlot(_)));
        assert!(matches!(dot, EffectOwner::WorldFxSlot(_)));
        assert_ne!(far, dot);

        let (_, spark) = coord
            .spawn_effect(
                EffectKind::WorldHitSpark,
                LogicalRect::centered(700.0, 320.0, 56.0, 56.0),
                1.0,
                0.3,
            )
            .unwrap();
        assert_eq!(spark, EffectOwner::WorldFxSlot(2));
        assert_eq!(
            coord.world_fx_slots()[2].role,
            SurfaceLayerRole::WorldHitForeground
        );
    }

    #[test]
    fn immutable_ownership_holds_when_pet_moves_away_or_crosses_far_ripple_and_evicts_oldest_non_dot() {
        let mut coord = WindowCoordinator::new(400.0, 300.0);

        // Scenario 1: Near ripple stays owned by PetWindow even if pet moves away
        let (near_id, near_owner) = coord
            .spawn_effect(
                EffectKind::ClickRipple,
                LogicalRect::centered(405.0, 300.0, 80.0, 40.0),
                1.0,
                0.5,
            )
            .unwrap();
        assert_eq!(near_owner, EffectOwner::PetWindow);
        coord.update_pet_bounds(700.0, 300.0, 192, 48.0, 0.016);
        assert_eq!(coord.effect_by_id(near_id).unwrap().owner, EffectOwner::PetWindow);

        // Scenario 2: Far ripple stays owned by WorldFxSlot even if pet crosses right over it!
        let (far_id, far_owner) = coord
            .spawn_effect(
                EffectKind::ClickRipple,
                LogicalRect::centered(1000.0, 300.0, 100.0, 50.0),
                1.1,
                0.5,
            )
            .unwrap();
        assert!(matches!(far_owner, EffectOwner::WorldFxSlot(_)));
        coord.update_pet_bounds(1000.0, 300.0, 192, 48.0, 0.016);
        assert_eq!(coord.effect_by_id(far_id).unwrap().owner, far_owner);

        // Scenario 3: TargetDot + rapid ripples + foreground spark -> pool recycles oldest ripple, NEVER TargetDot!
        let (dot_id, dot_owner) = coord
            .upsert_target_dot(LogicalRect::centered(1400.0, 400.0, 28.0, 28.0), 1.2)
            .unwrap();
        let (r2_id, r2_owner) = coord
            .spawn_effect(
                EffectKind::ClickRipple,
                LogicalRect::centered(200.0, 200.0, 100.0, 50.0),
                1.25,
                0.5,
            )
            .unwrap();
        // TargetDot must survive; oldest far_id was evicted instead!
        assert!(coord.effect_by_id(dot_id).is_some(), "TargetDot must not be evicted by rapid ripples");
        assert_eq!(coord.effect_by_id(dot_id).unwrap().owner, dot_owner);
        assert!(coord.effect_by_id(far_id).is_none(), "Oldest ripple should be recycled cleanly");
        assert_eq!(r2_owner, far_owner);
        assert!(coord.effect_by_id(r2_id).is_some());
    }

    #[test]
    fn display_scale_change_bumps_epoch_and_clears_all_world_fx() {
        let mut coord = WindowCoordinator::new(400.0, 300.0);
        let d1 = DisplayKey {
            monitor_id: 1,
            physical_x: 0,
            physical_y: 0,
            physical_w: 3456,
            physical_h: 2234,
            scale_milli: 2000,
            color_space_id: 1,
        };
        assert!(coord.sync_display(d1, 400.0, 300.0).is_none());
        let (_, far_owner) = coord
            .spawn_effect(
                EffectKind::ClickRipple,
                LogicalRect::centered(700.0, 300.0, 100.0, 50.0),
                1.0,
                0.5,
            )
            .unwrap();
        let expected_slot = match far_owner {
            EffectOwner::WorldFxSlot(i) => i,
            _ => panic!("expected WorldFxSlot"),
        };
        assert_eq!(coord.active_effects().len(), 1);

        let d2 = DisplayKey { scale_milli: 1500, ..d1 };
        let (new_ep, freed) = coord.sync_display(d2, 200.0, 150.0).expect("must bump epoch");
        assert_eq!(new_ep, DisplayEpoch(2));
        assert_eq!(freed, vec![expected_slot], "invalidate_epoch must return previously active slot indices");
        assert_eq!(coord.display_epoch(), DisplayEpoch(2));
        assert!(coord.active_effects().is_empty());
        assert!(coord.world_fx_slots().iter().all(|s| !s.active));
    }

    #[test]
    fn pet_window_deadzone_avoids_redundant_os_moves() {
        let mut coord = WindowCoordinator::new(400.0, 300.0);
        let (tier_chg, moved) = coord.update_pet_bounds(410.0, 305.0, 140, 48.0, 0.008);
        assert!(!tier_chg);
        assert!(!moved, "Small move inside deadzone must NOT trigger OS window move");

        let (tier_chg2, moved2) = coord.update_pet_bounds(460.0, 305.0, 140, 48.0, 0.008);
        assert!(!tier_chg2);
        assert!(moved2, "Edge-approaching move must recenter PetWindow");
    }
}
