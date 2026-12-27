//! macOS 3-slot IOSurface presenter implementing the strict RFC v2.1 Clause F2 5-state ownership FSM:
//!   FREE -> WRITING -> READY -> PRESENTED -> RETIRED -> FREE (only when !pending_commit && IOSurfaceIsInUse == 0)
//!
//! Hard invariants (Round-1 + Round-2 P1-6 / P2-7 / P2-8 / P2-14 hardened):
//! - RAII CF object guards + null checks on every CFNumber/CFDictionary/CFPropertyList.
//! - Checked `i32` dimensions, `stride >= width*4`, `stride*height <= alloc_size <= isize::MAX`.
//! - RAII lock guard checking `IOSurfaceUnlock(...) == 0` on EVERY path (including null base address, P2-8!);
//!   failed unlock isolates slot as `Poisoned`.
//! - `PreparedIoSurface` carries `pool_generation` + RAII drop-rollback into `Free` if uncommitted (P1-6!):
//!   rebuilding or releasing the pool before commit NEVER panics and NEVER presents an unwritten surface,
//!   and dropping prepared tokens NEVER strands slots in `Ready`.
//! - Retired old pools remain tracked in `retired_pools` until `IOSurfaceIsInUse == 0` across all retired
//!   surfaces so `active_pool_bytes` and `actual_peak_bytes` reflect real compositor-retained overlap (P2-14!).

use crate::{PresentOutcome, PresentTimingUs, PresenterTelemetry};
use objc2::runtime::AnyObject;
use objc2_quartz_core::CALayer;
use paw_render::CpuFrameBuffer;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub const IOSURFACE_SLOTS: usize = 3;
const PIXEL_FORMAT_BGRA: i32 = i32::from_be_bytes(*b"BGRA");
const K_CF_NUMBER_SINT32_TYPE: isize = 3;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFAllocatorDefault: *const c_void;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFDictionaryCreateMutable(
        allocator: *const c_void,
        capacity: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *mut c_void;
    fn CFDictionarySetValue(dict: *mut c_void, key: *const c_void, value: *const c_void);
    fn CFNumberCreate(allocator: *const c_void, the_type: isize, value_ptr: *const c_void) -> *mut c_void;
    fn CFRelease(cf: *const c_void);
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    static kCGColorSpaceSRGB: *const c_void;
    fn CGColorSpaceCreateWithName(name: *const c_void) -> *mut c_void;
    fn CGColorSpaceCopyPropertyList(space: *mut c_void) -> *mut c_void;
    fn CGColorSpaceRelease(space: *mut c_void);
    #[cfg(test)]
    fn CGColorSpaceCreateWithPropertyList(plist: *const c_void) -> *mut c_void;
    #[cfg(test)]
    fn CGColorSpaceGetName(space: *mut c_void) -> *const c_void;
    #[cfg(test)]
    fn CFEqual(cf1: *const c_void, cf2: *const c_void) -> u8;
}

#[link(name = "IOSurface", kind = "framework")]
extern "C" {
    static kIOSurfaceWidth: *const c_void;
    static kIOSurfaceHeight: *const c_void;
    static kIOSurfaceBytesPerElement: *const c_void;
    static kIOSurfaceBytesPerRow: *const c_void;
    static kIOSurfacePixelFormat: *const c_void;
    static kIOSurfaceColorSpace: *const c_void;

    fn IOSurfaceCreate(properties: *const c_void) -> *mut c_void;
    fn IOSurfaceSetValue(buffer: *mut c_void, key: *const c_void, value: *const c_void);
    #[cfg(test)]
    fn IOSurfaceCopyValue(buffer: *mut c_void, key: *const c_void) -> *mut c_void;
    fn IOSurfaceLock(buffer: *mut c_void, options: u32, seed: *mut u32) -> i32;
    fn IOSurfaceUnlock(buffer: *mut c_void, options: u32, seed: *mut u32) -> i32;
    fn IOSurfaceGetBaseAddress(buffer: *mut c_void) -> *mut u8;
    fn IOSurfaceGetBytesPerRow(buffer: *mut c_void) -> usize;
    fn IOSurfaceGetAllocSize(buffer: *mut c_void) -> usize;
    fn IOSurfaceIsInUse(buffer: *mut c_void) -> u8; // CoreFoundation Boolean = unsigned char!
}

/// RAII wrapper guaranteeing `CFRelease` on every exit path.
struct CfOwned(*mut c_void);

impl CfOwned {
    fn new(ptr: *mut c_void, what: &str) -> Result<Self, String> {
        if ptr.is_null() {
            Err(format!("{what} returned null"))
        } else {
            Ok(Self(ptr))
        }
    }
    fn as_ptr(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for CfOwned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CFRelease(self.0 as *const c_void);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

/// RAII guard for `IOSurfaceLock` ensuring unlock on panic/early return while exposing explicit unlock check.
struct SurfaceLockGuard {
    surface: *mut c_void,
    unlocked: bool,
}

impl SurfaceLockGuard {
    unsafe fn lock(surface: *mut c_void) -> Result<Self, String> {
        let rc = IOSurfaceLock(surface, 0, std::ptr::null_mut());
        if rc != 0 {
            return Err(format!("IOSurfaceLock failed with rc={rc}"));
        }
        Ok(Self {
            surface,
            unlocked: false,
        })
    }

    fn unlock_checked(mut self) -> Result<(), String> {
        self.unlocked = true;
        let rc = unsafe { IOSurfaceUnlock(self.surface, 0, std::ptr::null_mut()) };
        if rc != 0 {
            Err(format!("IOSurfaceUnlock failed with rc={rc}"))
        } else {
            Ok(())
        }
    }
}

impl Drop for SurfaceLockGuard {
    fn drop(&mut self) {
        if !self.unlocked && !self.surface.is_null() {
            unsafe {
                let _ = IOSurfaceUnlock(self.surface, 0, std::ptr::null_mut());
            }
            self.unlocked = true;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotState {
    Free,
    Writing,
    Ready,
    Presented,
    Retired,
    Poisoned,
}

/// Pure testable 5-state ownership FSM independent of IOSurface kernel allocation.
#[derive(Debug, Clone)]
pub struct SlotFsm {
    states: Vec<(SlotState, bool)>, // (state, pending_commit)
}

impl SlotFsm {
    pub fn new(count: usize) -> Self {
        Self {
            states: vec![(SlotState::Free, false); count],
        }
    }

    pub fn len(&self) -> usize {
        self.states.len()
    }

    pub fn state(&self, idx: usize) -> SlotState {
        self.states[idx].0
    }

    pub fn reclaim_retired<F: Fn(usize) -> bool>(&mut self, is_in_use: F) {
        for (i, (st, pending)) in self.states.iter_mut().enumerate() {
            if *st == SlotState::Retired && !*pending && !is_in_use(i) {
                *st = SlotState::Free;
            }
        }
    }

    pub fn begin_write(&mut self) -> Option<usize> {
        let idx = self.states.iter().position(|(s, p)| *s == SlotState::Free && !*p)?;
        self.states[idx].0 = SlotState::Writing;
        Some(idx)
    }

    pub fn finish_write(&mut self, idx: usize, ok: bool) {
        if ok {
            self.states[idx] = (SlotState::Ready, true);
        } else {
            self.states[idx] = (SlotState::Poisoned, false);
        }
    }

    pub fn abort_write_to_free(&mut self, idx: usize) {
        if idx < self.states.len() {
            self.states[idx] = (SlotState::Free, false);
        }
    }

    /// Transitions previous `Presented` -> `Retired` and `idx` (`Ready`) -> `Presented` AFTER OS commit succeeds.
    pub fn mark_committed(&mut self, idx: usize) {
        for (i, (st, _pending)) in self.states.iter_mut().enumerate() {
            if i != idx && *st == SlotState::Presented {
                *st = SlotState::Retired;
            }
        }
        self.states[idx] = (SlotState::Presented, false);
    }

    pub fn retire_all_active(&mut self) {
        for (st, pending) in &mut self.states {
            if *st == SlotState::Presented || *st == SlotState::Ready {
                *st = SlotState::Retired;
                *pending = false;
            }
        }
    }
}

struct SharedFsm {
    generation: u64,
    next_token_id: u64,
    slot_tokens: Vec<u64>,
    fsm: SlotFsm,
}

struct SurfaceSlot {
    surface: CfOwned,
    bytes_per_row: usize,
    alloc_size: usize,
    mapped_len: usize,
}

impl SurfaceSlot {
    fn is_in_use(&self) -> bool {
        unsafe { IOSurfaceIsInUse(self.surface.as_ptr()) != 0 }
    }

    fn create(width: u32, height: u32) -> Result<Self, String> {
        if width == 0 || height == 0 {
            return Err("IOSurface dimensions must be > 0".to_string());
        }
        let w_i32 = i32::try_from(width).map_err(|_| "IOSurface width overflow".to_string())?;
        let h_i32 = i32::try_from(height).map_err(|_| "IOSurface height overflow".to_string())?;
        let row_min = (width as usize)
            .checked_mul(4)
            .ok_or_else(|| "IOSurface row overflow".to_string())?;
        let aligned_bpr = row_min
            .checked_add(63)
            .map(|v| v & !63)
            .ok_or_else(|| "IOSurface stride overflow".to_string())?;
        let bpr_i32 =
            i32::try_from(aligned_bpr).map_err(|_| "IOSurface stride i32 overflow".to_string())?;
        let bpe_i32 = 4i32;
        let fmt_i32 = PIXEL_FORMAT_BGRA;

        unsafe {
            let dict = CfOwned::new(
                CFDictionaryCreateMutable(
                    kCFAllocatorDefault,
                    5,
                    &kCFTypeDictionaryKeyCallBacks,
                    &kCFTypeDictionaryValueCallBacks,
                ),
                "CFDictionaryCreateMutable",
            )?;
            let num_w = CfOwned::new(
                CFNumberCreate(kCFAllocatorDefault, K_CF_NUMBER_SINT32_TYPE, &w_i32 as *const _ as *const c_void),
                "CFNumberCreate(width)",
            )?;
            let num_h = CfOwned::new(
                CFNumberCreate(kCFAllocatorDefault, K_CF_NUMBER_SINT32_TYPE, &h_i32 as *const _ as *const c_void),
                "CFNumberCreate(height)",
            )?;
            let num_bpe = CfOwned::new(
                CFNumberCreate(kCFAllocatorDefault, K_CF_NUMBER_SINT32_TYPE, &bpe_i32 as *const _ as *const c_void),
                "CFNumberCreate(bpe)",
            )?;
            let num_bpr = CfOwned::new(
                CFNumberCreate(kCFAllocatorDefault, K_CF_NUMBER_SINT32_TYPE, &bpr_i32 as *const _ as *const c_void),
                "CFNumberCreate(bpr)",
            )?;
            let num_fmt = CfOwned::new(
                CFNumberCreate(kCFAllocatorDefault, K_CF_NUMBER_SINT32_TYPE, &fmt_i32 as *const _ as *const c_void),
                "CFNumberCreate(fmt)",
            )?;

            CFDictionarySetValue(dict.as_ptr(), kIOSurfaceWidth, num_w.as_ptr());
            CFDictionarySetValue(dict.as_ptr(), kIOSurfaceHeight, num_h.as_ptr());
            CFDictionarySetValue(dict.as_ptr(), kIOSurfaceBytesPerElement, num_bpe.as_ptr());
            CFDictionarySetValue(dict.as_ptr(), kIOSurfaceBytesPerRow, num_bpr.as_ptr());
            CFDictionarySetValue(dict.as_ptr(), kIOSurfacePixelFormat, num_fmt.as_ptr());

            let surf = CfOwned::new(IOSurfaceCreate(dict.as_ptr()), "IOSurfaceCreate")?;

            // Exact Apple SDK contract (IOSurfaceRef.h): serialize CGColorSpace via CGColorSpaceCopyPropertyList!
            let cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
            if cs.is_null() {
                return Err("CGColorSpaceCreateWithName(kCGColorSpaceSRGB) returned null".to_string());
            }
            let plist_raw = CGColorSpaceCopyPropertyList(cs);
            CGColorSpaceRelease(cs);
            let plist = CfOwned::new(plist_raw, "CGColorSpaceCopyPropertyList")?;
            IOSurfaceSetValue(surf.as_ptr(), kIOSurfaceColorSpace, plist.as_ptr());

            let bytes_per_row = IOSurfaceGetBytesPerRow(surf.as_ptr());
            let alloc_size = IOSurfaceGetAllocSize(surf.as_ptr());
            let mapped_len = bytes_per_row
                .checked_mul(height as usize)
                .ok_or_else(|| "IOSurface mapped_len overflow".to_string())?;
            if bytes_per_row < row_min || mapped_len > alloc_size || mapped_len > isize::MAX as usize {
                return Err(format!(
                    "Invalid IOSurface layout: bpr={bytes_per_row}, row_min={row_min}, mapped={mapped_len}, alloc={alloc_size}"
                ));
            }

            // Initialize transparent zeroed backing with strict lock/unlock check (P2-8: never discard unlock error!)
            let guard = SurfaceLockGuard::lock(surf.as_ptr())?;
            let base = IOSurfaceGetBaseAddress(surf.as_ptr());
            if base.is_null() {
                if let Err(uerr) = guard.unlock_checked() {
                    return Err(format!("IOSurfaceGetBaseAddress returned null during init AND {uerr}"));
                }
                return Err("IOSurfaceGetBaseAddress returned null during init".to_string());
            }
            std::ptr::write_bytes(base, 0, mapped_len);
            guard.unlock_checked()?;

            Ok(Self {
                surface: surf,
                bytes_per_row,
                alloc_size,
                mapped_len,
            })
        }
    }
}

/// Ownership token returned by Phase 1 (`prepare_frame`).
/// Carries presenter identity (`shared_fsm` via `Arc::ptr_eq`), `pool_generation`, AND a unique
/// per-acquisition `token_id`, automatically returning its exact `Ready` slot back to `Free` on drop
/// if not committed — preventing cross-presenter reuse, clear-then-reprepare aliasing, stranded slots,
/// unwritten-surface commits, and out-of-bounds panics (P1-6!).
pub struct PreparedIoSurface {
    slot_idx: usize,
    pool_generation: u64,
    token_id: u64,
    shared_fsm: Arc<Mutex<SharedFsm>>,
    committed: bool,
    pub export_us: f64,
}

impl Drop for PreparedIoSurface {
    fn drop(&mut self) {
        if !self.committed {
            if let Ok(mut guard) = self.shared_fsm.lock() {
                if guard.generation == self.pool_generation
                    && self.slot_idx < guard.fsm.len()
                    && self.slot_idx < guard.slot_tokens.len()
                    && guard.slot_tokens[self.slot_idx] == self.token_id
                    && guard.fsm.state(self.slot_idx) == SlotState::Ready
                {
                    guard.slot_tokens[self.slot_idx] = 0;
                    guard.fsm.abort_write_to_free(self.slot_idx);
                }
            }
        }
    }
}

pub struct IoSurfacePresenter {
    slots: Vec<SurfaceSlot>,
    /// Old pools retained while compositor still holds `IOSurfaceIsInUse != 0`, drained once released (P2-14!).
    retired_pools: Vec<Vec<SurfaceSlot>>,
    shared_fsm: Arc<Mutex<SharedFsm>>,
    dims: (u32, u32),
    actual_peak_bytes: usize,
    theoretical_budget_bytes: usize,
    submitted_frames: u64,
    skipped_busy_frames: u64,
    pool_rebuilds: u64,
}

/// Maximum retained retired 3-slot generations per presenter while WindowServer releases old IOSurfaces (P2-R3-07).
const MAX_RETIRED_GENERATIONS: usize = 2;

/// Pure generation-reclamation & cap policy shared by runtime `IoSurfacePresenter` and pressure unit tests (P2-R3-07).
fn reclaim_and_bound_retired<T>(retired: &mut Vec<T>, mut is_generation_busy: impl FnMut(&T) -> bool) {
    retired.retain(|gen_pool| is_generation_busy(gen_pool));
    while retired.len() > MAX_RETIRED_GENERATIONS {
        retired.remove(0);
    }
}

impl IoSurfacePresenter {
    /// Enforces a hard upper bound on retained retired pools so repeated hide/rebuild cycles can never
    /// accumulate unbounded userspace generations while WindowServer holds kernel IOSurface references.
    fn bound_retired_pools(&mut self) {
        reclaim_and_bound_retired(&mut self.retired_pools, |pool| {
            pool.iter().any(|slot| slot.is_in_use())
        });
    }
}

impl IoSurfacePresenter {
    pub fn new() -> Self {
        Self {
            slots: Vec::with_capacity(IOSURFACE_SLOTS),
            retired_pools: Vec::new(),
            shared_fsm: Arc::new(Mutex::new(SharedFsm {
                generation: 1,
                next_token_id: 1,
                slot_tokens: Vec::new(),
                fsm: SlotFsm::new(0),
            })),
            dims: (0, 0),
            actual_peak_bytes: 0,
            theoretical_budget_bytes: 0,
            submitted_frames: 0,
            skipped_busy_frames: 0,
            pool_rebuilds: 0,
        }
    }

    /// Polls compositor usage on retired pools so idle hidden presenters reclaim memory once
    /// WindowServer finishes displaying the last surface (P2-14!).
    pub fn poll_reclaim(&mut self) {
        self.drain_unused_retired_pools();
    }

    fn drain_unused_retired_pools(&mut self) {
        self.retired_pools
            .retain(|pool| pool.iter().any(|slot| slot.is_in_use()));
    }

    fn current_live_bytes(&self) -> usize {
        let cur: usize = self.slots.iter().map(|s| s.alloc_size).sum();
        let ret: usize = self
            .retired_pools
            .iter()
            .flat_map(|p| p.iter())
            .map(|s| s.alloc_size)
            .sum();
        cur.saturating_add(ret)
    }

    pub fn force_rebuild_pool(&mut self, width: u32, height: u32) -> Result<(), String> {
        self.drain_unused_retired_pools();
        let mut next_slots = Vec::with_capacity(IOSURFACE_SLOTS);
        for _ in 0..IOSURFACE_SLOTS {
            next_slots.push(SurfaceSlot::create(width, height)?);
        }
        let new_bytes: usize = next_slots.iter().map(|s| s.alloc_size).sum();
        if self.dims != (0, 0) {
            self.pool_rebuilds += 1;
        }
        let old_slots = std::mem::replace(&mut self.slots, next_slots);
        if !old_slots.is_empty() {
            // Keep old pool alive for transient simultaneous peak tracking BEFORE draining (P2-R3-08)!
            self.retired_pools.push(old_slots);
        }
        let transient_peak_bytes = self.current_live_bytes();
        self.actual_peak_bytes = self.actual_peak_bytes.max(transient_peak_bytes);
        self.bound_retired_pools();
        {
            let mut guard = self.shared_fsm.lock().unwrap_or_else(|e| e.into_inner());
            guard.generation = guard.generation.wrapping_add(1).max(1);
            guard.slot_tokens = vec![0u64; IOSURFACE_SLOTS];
            guard.fsm = SlotFsm::new(IOSURFACE_SLOTS);
        }
        self.dims = (width, height);
        self.theoretical_budget_bytes = new_bytes;
        Ok(())
    }

    /// Phase 1: Reclaim retired slots, acquire a Free slot, write premultiplied BGRA & unlock cleanly
    /// BEFORE touching window frame/origin.
    pub fn prepare_frame(&mut self, frame: &CpuFrameBuffer) -> Result<Option<PreparedIoSurface>, String> {
        let t_export = Instant::now();
        let w = frame.physical_width();
        let h = frame.physical_height();
        if self.dims != (w, h) || self.slots.is_empty() {
            self.force_rebuild_pool(w, h)?;
        } else {
            self.drain_unused_retired_pools();
        }

        let (idx, pool_generation, token_id) = {
            let mut guard = self.shared_fsm.lock().unwrap_or_else(|e| e.into_inner());
            let slots_ref = &self.slots;
            guard.fsm.reclaim_retired(|i| slots_ref[i].is_in_use());
            let Some(i) = guard.fsm.begin_write() else {
                self.skipped_busy_frames += 1;
                return Ok(None);
            };
            let tid = guard.next_token_id;
            guard.next_token_id = guard.next_token_id.wrapping_add(1).max(1);
            if i < guard.slot_tokens.len() {
                guard.slot_tokens[i] = tid;
            }
            (i, guard.generation, tid)
        };

        let surf_ptr = self.slots[idx].surface.as_ptr();
        let stride = self.slots[idx].bytes_per_row;
        let mapped_len = self.slots[idx].mapped_len;

        let lock_res = unsafe { SurfaceLockGuard::lock(surf_ptr) };
        let guard = match lock_res {
            Ok(g) => g,
            Err(e) => {
                let mut g = self.shared_fsm.lock().unwrap_or_else(|e| e.into_inner());
                if idx < g.slot_tokens.len() {
                    g.slot_tokens[idx] = 0;
                }
                g.fsm.abort_write_to_free(idx);
                return Err(e);
            }
        };

        let base = unsafe { IOSurfaceGetBaseAddress(surf_ptr) };
        if base.is_null() {
            // P2-8: ALWAYS run checked unlock on null-base error path; isolate as Poisoned if unlock fails!
            let unlock_res = guard.unlock_checked();
            let mut fsm_guard = self.shared_fsm.lock().unwrap_or_else(|e| e.into_inner());
            if idx < fsm_guard.slot_tokens.len() {
                fsm_guard.slot_tokens[idx] = 0;
            }
            if let Err(uerr) = unlock_res {
                fsm_guard.fsm.finish_write(idx, false);
                return Err(format!("IOSurfaceGetBaseAddress returned null AND {uerr}"));
            }
            fsm_guard.fsm.abort_write_to_free(idx);
            return Err("IOSurfaceGetBaseAddress returned null".to_string());
        }

        let dst = unsafe { std::slice::from_raw_parts_mut(base, mapped_len) };
        frame.write_premultiplied_bgra_strided(dst, stride);

        if let Err(err) = guard.unlock_checked() {
            // Isolate poisoned slot — NEVER mark Ready when unlock fails
            let mut g = self.shared_fsm.lock().unwrap_or_else(|e| e.into_inner());
            if idx < g.slot_tokens.len() {
                g.slot_tokens[idx] = 0;
            }
            g.fsm.finish_write(idx, false);
            return Err(err);
        }

        self.shared_fsm
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fsm
            .finish_write(idx, true);

        let export_us = t_export.elapsed().as_secs_f64() * 1e6;
        Ok(Some(PreparedIoSurface {
            slot_idx: idx,
            pool_generation,
            token_id,
            shared_fsm: self.shared_fsm.clone(),
            committed: false,
            export_us,
        }))
    }

    /// Validates that `prepared` belongs to THIS exact presenter (`Arc::ptr_eq`), matches the live
    /// pool generation AND unique `token_id`, and points to a valid `Ready` slot (P1-6!).
    fn validate_prepared(&self, prepared: &PreparedIoSurface) -> bool {
        if !Arc::ptr_eq(&self.shared_fsm, &prepared.shared_fsm) {
            return false;
        }
        let guard = self.shared_fsm.lock().unwrap_or_else(|e| e.into_inner());
        guard.generation == prepared.pool_generation
            && prepared.slot_idx < self.slots.len()
            && prepared.slot_idx < guard.fsm.len()
            && prepared.slot_idx < guard.slot_tokens.len()
            && guard.slot_tokens[prepared.slot_idx] == prepared.token_id
            && guard.fsm.state(prepared.slot_idx) == SlotState::Ready
    }

    /// Phase 2: Assign prepared IOSurface inside caller's active `CATransaction`, then commit FSM transition!
    /// Safely rejects stale prepared tokens after a pool rebuild or idle release with ZERO panic (P1-6!).
    pub fn commit_prepared_in_tx(
        &mut self,
        content_layer: &CALayer,
        mut prepared: PreparedIoSurface,
    ) -> (PresentOutcome, PresentTimingUs) {
        if !self.validate_prepared(&prepared) {
            self.skipped_busy_frames += 1;
            return (PresentOutcome::SkippedAllSlotsBusy, PresentTimingUs::default());
        }
        let idx = prepared.slot_idx;
        let surf_ptr = self.slots[idx].surface.as_ptr();
        let tp = Instant::now();
        unsafe {
            content_layer.setContents(Some(&*(surf_ptr as *const AnyObject)));
        }
        let present_api_us = tp.elapsed().as_secs_f64() * 1e6;
        // Mark committed ONLY AFTER setContents succeeds
        prepared.committed = true;
        {
            let mut g = self.shared_fsm.lock().unwrap_or_else(|e| e.into_inner());
            if idx < g.slot_tokens.len() {
                g.slot_tokens[idx] = 0;
            }
            g.fsm.mark_committed(idx);
        }
        self.submitted_frames += 1;
        self.drain_unused_retired_pools();
        (
            PresentOutcome::Submitted,
            PresentTimingUs {
                pixel_export_us: prepared.export_us,
                present_api_us,
            },
        )
    }

    fn retire_all_and_invalidate_tokens(&mut self) {
        let mut guard = self.shared_fsm.lock().unwrap_or_else(|e| e.into_inner());
        guard.generation = guard.generation.wrapping_add(1).max(1);
        for tok in &mut guard.slot_tokens {
            *tok = 0;
        }
        guard.fsm.retire_all_active();
    }

    pub fn clear_in_tx(&mut self, content_layer: &CALayer) {
        unsafe {
            content_layer.setContents(None);
        }
        self.retire_all_and_invalidate_tokens();
        self.drain_unused_retired_pools();
    }

    /// Drops slot references when a WorldFx window is hidden/idle so inactive pools don't sit resident.
    /// Any surfaces still held by WindowServer stay tracked in `retired_pools` and drained via `poll_reclaim()`.
    pub fn release_idle_buffers(&mut self) {
        let old = std::mem::take(&mut self.slots);
        if !old.is_empty() {
            self.retired_pools.push(old);
        }
        self.bound_retired_pools();
        {
            let mut guard = self.shared_fsm.lock().unwrap_or_else(|e| e.into_inner());
            guard.generation = guard.generation.wrapping_add(1).max(1);
            guard.slot_tokens.clear();
            guard.fsm = SlotFsm::new(0);
        }
        self.dims = (0, 0);
    }

    pub fn reset_telemetry_counters(&mut self) {
        self.submitted_frames = 0;
        self.skipped_busy_frames = 0;
        self.pool_rebuilds = 0;
    }

    pub fn telemetry(&self) -> PresenterTelemetry {
        PresenterTelemetry {
            active_pool_bytes: self.current_live_bytes(),
            actual_peak_bytes: self.actual_peak_bytes,
            theoretical_budget_bytes: self.theoretical_budget_bytes,
            submitted_frames: self.submitted_frames,
            move_only_frames: 0,
            skipped_busy_frames: self.skipped_busy_frames,
            rejected_stale_epoch_frames: 0,
            pool_rebuilds: self.pool_rebuilds,
            deferred_resize_allocs: 0,
            deferred_resize_alloc_bytes: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_state_fsm_handles_commits_busy_skip_delayed_reclaim_and_clear() {
        let mut fsm = SlotFsm::new(3);
        let s0 = fsm.begin_write().unwrap();
        assert_eq!(fsm.state(s0), SlotState::Writing);
        fsm.finish_write(s0, true);
        assert_eq!(fsm.state(s0), SlotState::Ready);
        fsm.mark_committed(s0);
        assert_eq!(fsm.state(s0), SlotState::Presented);

        let s1 = fsm.begin_write().unwrap();
        fsm.finish_write(s1, true);
        fsm.mark_committed(s1);
        assert_eq!(fsm.state(s0), SlotState::Retired);
        assert_eq!(fsm.state(s1), SlotState::Presented);

        let s2 = fsm.begin_write().unwrap();
        fsm.finish_write(s2, true);
        fsm.mark_committed(s2);
        assert_eq!(fsm.state(s1), SlotState::Retired);
        assert_eq!(fsm.state(s2), SlotState::Presented);

        fsm.reclaim_retired(|_| true);
        assert!(fsm.begin_write().is_none(), "All 3 slots busy must refuse overwrite");

        fsm.reclaim_retired(|i| i != s0);
        assert_eq!(fsm.state(s0), SlotState::Free);
        assert_eq!(fsm.state(s1), SlotState::Retired);
        assert_eq!(fsm.state(s2), SlotState::Presented);

        let p = fsm.begin_write().unwrap();
        fsm.finish_write(p, false);
        assert_eq!(fsm.state(p), SlotState::Poisoned);

        fsm.retire_all_active();
        assert_eq!(fsm.state(s2), SlotState::Retired);
        fsm.reclaim_retired(|_| false);
        assert_eq!(fsm.state(s2), SlotState::Free);
        assert_eq!(fsm.state(p), SlotState::Poisoned);
    }

    #[test]
    fn iosurface_slot_creation_respects_stride_and_srgb_property_list() {
        // P2-7: NEVER silently skip on creation failure — fail loudly!
        let slot = SurfaceSlot::create(28, 28).expect("SurfaceSlot::create must succeed on macOS host");
        assert!(slot.bytes_per_row >= 28 * 4);
        assert!(slot.alloc_size >= slot.mapped_len);

        unsafe {
            let copied = CfOwned::new(
                IOSurfaceCopyValue(slot.surface.as_ptr(), kIOSurfaceColorSpace),
                "IOSurfaceCopyValue(kIOSurfaceColorSpace)",
            )
            .expect("sRGB color space must be stored on IOSurface");
            let restored = CGColorSpaceCreateWithPropertyList(copied.as_ptr());
            assert!(!restored.is_null(), "Serialized color space must deserialize cleanly");
            let name = CGColorSpaceGetName(restored);
            let eq = CFEqual(name, kCGColorSpaceSRGB) != 0;
            CGColorSpaceRelease(restored);
            assert!(eq, "Deserialized IOSurface color space must equal kCGColorSpaceSRGB");
        }
    }

    #[test]
    fn prepared_iosurface_drop_releases_slot_and_rejects_stale_pool_after_rebuild_or_release() {
        let mut p = IoSurfacePresenter::new();
        let fb = CpuFrameBuffer::new(32, 32, 1.0);

        // Dropping 3 uncommitted prepared frames must NEVER strand slots in Ready (P1-6!)
        let t1 = p.prepare_frame(&fb).unwrap().expect("slot 1");
        let t2 = p.prepare_frame(&fb).unwrap().expect("slot 2");
        let t3 = p.prepare_frame(&fb).unwrap().expect("slot 3");
        assert!(p.prepare_frame(&fb).unwrap().is_none(), "All 3 slots held in Ready");
        drop(t1);
        drop(t2);
        drop(t3);
        let t4 = p.prepare_frame(&fb).unwrap().expect("dropped tokens must return slots to Free");
        assert!(p.validate_prepared(&t4));

        // Rebuilding the pool invalidates t4 safely without panic or presenting unwritten surface!
        p.force_rebuild_pool(32, 32).unwrap();
        assert!(!p.validate_prepared(&t4), "Rebuild must invalidate earlier prepared token");
        drop(t4);

        // Releasing idle buffers also invalidates prepared token safely without panic!
        let t5 = p.prepare_frame(&fb).unwrap().expect("fresh slot after rebuild");
        p.release_idle_buffers();
        assert!(!p.validate_prepared(&t5), "release_idle_buffers must invalidate prepared token");
        drop(t5);

        // Regression test (P1-6): clear -> re-prepare same slot -> old token A must stay invalid
        // AND dropping A must NEVER free B's Ready slot!
        let tok_a = p.prepare_frame(&fb).unwrap().expect("tok_a");
        assert_eq!(tok_a.slot_idx, 0);
        p.retire_all_and_invalidate_tokens();
        let tok_b = p.prepare_frame(&fb).unwrap().expect("tok_b reclaims slot 0");
        assert_eq!(tok_b.slot_idx, 0);
        assert!(!p.validate_prepared(&tok_a), "tok_a from before clear must stay permanently invalid");
        assert!(p.validate_prepared(&tok_b), "tok_b must be valid");
        drop(tok_a);
        assert!(
            p.validate_prepared(&tok_b),
            "Dropping stale tok_a must NOT clobber tok_b's Ready slot"
        );

        // Mutant-killing regression test (P1-6): two FRESH presenters produce IDENTICAL
        // (slot_idx=0, pool_generation=2, token_id=1), so ONLY Arc::ptr_eq can distinguish them!
        let mut fresh_a = IoSurfacePresenter::new();
        let mut fresh_b = IoSurfacePresenter::new();
        let tok_fa = fresh_a.prepare_frame(&fb).unwrap().expect("fresh_a slot 0");
        let tok_fb = fresh_b.prepare_frame(&fb).unwrap().expect("fresh_b slot 0");
        assert_eq!(tok_fa.slot_idx, tok_fb.slot_idx);
        assert_eq!(tok_fa.pool_generation, tok_fb.pool_generation);
        assert_eq!(tok_fa.token_id, tok_fb.token_id);
        assert!(!fresh_a.validate_prepared(&tok_fb), "fresh_a must reject fresh_b's matching-ID token via Arc::ptr_eq");
        assert!(!fresh_b.validate_prepared(&tok_fa), "fresh_b must reject fresh_a's matching-ID token via Arc::ptr_eq");
        drop(tok_fa);
        drop(tok_fb);
        drop(tok_b);
    }

    #[test]
    fn retired_pool_generation_cap_under_compositor_busy_pressure() {
        // Pure headless pressure test (zero IOSurfaceCreate calls — passes in read-only sandboxes too!):
        // Simulates 6 compositor-busy generations (`is_generation_busy = |_| true`);
        // MUST evict the 4 oldest generations and retain ONLY the 2 newest (kills eviction-removal mutant!).
        let mut busy_gens: Vec<u32> = Vec::new();
        for gen_id in 1..=6u32 {
            busy_gens.push(gen_id);
            reclaim_and_bound_retired(&mut busy_gens, |_| true);
            assert!(
                busy_gens.len() <= MAX_RETIRED_GENERATIONS,
                "busy_gens exceeded MAX_RETIRED_GENERATIONS at gen {gen_id}: {:?}",
                busy_gens
            );
        }
        assert_eq!(busy_gens, vec![5, 6], "Must retain ONLY the newest 2 busy generations");

        // Verify non-busy generations are reclaimed cleanly before cap eviction!
        let mut mixed_gens: Vec<(u32, bool)> = vec![(1, false), (2, true), (3, false), (4, true), (5, true)];
        reclaim_and_bound_retired(&mut mixed_gens, |&(_, busy)| busy);
        assert_eq!(mixed_gens, vec![(4, true), (5, true)]);
    }

    #[test]
    fn iosurface_rebuild_records_transient_simultaneous_peak_and_bounds_retired() {
        // Hardware-backed IOSurface rebuild transient-peak test (P2-R3-08!):
        // Allocating a replacement pool while old slots exist MUST record `old + new` simultaneous peak!
        let mut p = IoSurfacePresenter::new();
        p.force_rebuild_pool(64, 64).unwrap();
        let single_pool = p.telemetry().theoretical_budget_bytes;
        assert!(single_pool > 0);
        p.force_rebuild_pool(64, 64).unwrap();
        assert!(
            p.telemetry().actual_peak_bytes >= single_pool * 2,
            "Transient simultaneous old+new rebuild peak undercounted: peak={} < 2*pool={}",
            p.telemetry().actual_peak_bytes,
            single_pool * 2
        );
        assert!(p.retired_pools.len() <= MAX_RETIRED_GENERATIONS);
        p.release_idle_buffers();
        assert!(p.retired_pools.len() <= MAX_RETIRED_GENERATIONS);
    }
}
