//! macOS CGImage baseline presenter (RFC v2.1 Clause F2 — Round-2 P1-1 & P2-9 hardened):
//! - Hard bounded total buffers ACROSS ALL GENERATIONS (`free.len() + in_flight_total <= MAX_TOTAL_BUFFERS = 3`).
//! - Generation-tagged pool so delayed callbacks from older tiers/DPIs or pre-idle frames drop instead
//!   of refilling the current/idle pool.
//! - Tracks BOTH `actual_peak_bytes` (live observed free + in-flight across generations) and `theoretical_budget_bytes`.
//! - Two-phase `prepare_frame` + `commit_prepared_in_tx` so `SkippedAllSlotsBusy` NEVER moves the window!

use crate::{PresentOutcome, PresentTimingUs, PresenterTelemetry};
use objc2::runtime::AnyObject;
use objc2_quartz_core::CALayer;
use paw_core::LogicalRect;
use paw_render::{swizzle_rgba_to_bgra_row, CpuFrameBuffer};
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub const MAX_TOTAL_BUFFERS: usize = 3;
// kCGBitmapByteOrder32Little (2 << 12 = 8192) | kCGImageAlphaPremultipliedFirst (2)
const BGRA_PREMUL_BITMAP_INFO: u32 = (2 << 12) | 2;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    static kCGColorSpaceSRGB: *const c_void;
    fn CGColorSpaceCreateWithName(name: *const c_void) -> *mut c_void;
    fn CGColorSpaceRelease(space: *mut c_void);
    fn CGDataProviderCreateWithData(
        info: *mut c_void,
        data: *const c_void,
        size: usize,
        release_data: extern "C" fn(*mut c_void, *const c_void, usize),
    ) -> *mut c_void;
    fn CGDataProviderRelease(provider: *mut c_void);
    fn CGImageCreate(
        width: usize,
        height: usize,
        bits_per_component: usize,
        bits_per_pixel: usize,
        bytes_per_row: usize,
        space: *mut c_void,
        bitmap_info: u32,
        provider: *mut c_void,
        decode: *const f64,
        should_interpolate: bool,
        intent: i32,
    ) -> *mut c_void;
    fn CGImageRelease(image: *mut c_void);
}

struct PoolState {
    generation: u64,
    expected_len: usize,
    free: Vec<Vec<u8>>,
    /// Global count of ALL live in-flight buffers across ALL generations (enforces strict <= 3 cap, P1-1!).
    in_flight_total: usize,
    in_flight_total_bytes: usize,
    actual_peak_bytes: usize,
    /// Remaining new-generation slots deferred after an actual `preallocate_pool` resize due to retained
    /// old-generation frames (`0` on first use and reset to `0` on `release_idle_buffers`, P2-R6-02).
    pending_resize_replenish: usize,
    deferred_resize_allocs: u64,
    deferred_resize_alloc_bytes: usize,
}

impl PoolState {
    fn free_bytes(&self) -> usize {
        self.free.iter().map(|b| b.capacity()).sum()
    }

    fn live_bytes(&self) -> usize {
        self.free_bytes().saturating_add(self.in_flight_total_bytes)
    }

    fn record_peak(&mut self) {
        let cur = self.live_bytes();
        if cur > self.actual_peak_bytes {
            self.actual_peak_bytes = cur;
        }
    }
}

struct RecycledBufferPacket {
    buf: Vec<u8>,
    generation: u64,
    byte_len: usize,
    pool: Arc<Mutex<PoolState>>,
}

extern "C" fn release_cg_buffer(info: *mut c_void, _data: *const c_void, _size: usize) {
    if info.is_null() {
        return;
    }
    unsafe {
        let packet = Box::from_raw(info as *mut RecycledBufferPacket);
        if let Ok(mut guard) = packet.pool.lock() {
            guard.in_flight_total = guard.in_flight_total.saturating_sub(1);
            guard.in_flight_total_bytes = guard.in_flight_total_bytes.saturating_sub(packet.byte_len);
            if packet.generation == guard.generation
                && guard.expected_len > 0
                && packet.buf.len() == guard.expected_len
                && guard.free.len() + guard.in_flight_total < MAX_TOTAL_BUFFERS
            {
                guard.free.push(packet.buf);
            }
            // Old-generation and pre-idle buffers are dropped cleanly without refilling the pool!
        };
    }
}

pub struct PreparedCgImage {
    image: *mut c_void,
    pub(super) crop: Option<LogicalRect>,
    pub export_us: f64,
}

impl Drop for PreparedCgImage {
    fn drop(&mut self) {
        if !self.image.is_null() {
            unsafe {
                CGImageRelease(self.image);
            }
            self.image = std::ptr::null_mut();
        }
    }
}

pub struct CgImagePresenter {
    color_space: *mut c_void,
    pool: Arc<Mutex<PoolState>>,
    last_dims: (u32, u32),
    submitted_frames: u64,
    skipped_busy_frames: u64,
    pool_rebuilds: u64,
    theoretical_budget_bytes: usize,
}

impl CgImagePresenter {
    pub fn new() -> Self {
        let color_space = unsafe { CGColorSpaceCreateWithName(kCGColorSpaceSRGB) };
        assert!(!color_space.is_null(), "Failed to create sRGB CGColorSpace");
        Self {
            color_space,
            pool: Arc::new(Mutex::new(PoolState {
                generation: 1,
                expected_len: 0,
                free: Vec::with_capacity(MAX_TOTAL_BUFFERS),
                in_flight_total: 0,
                in_flight_total_bytes: 0,
                actual_peak_bytes: 0,
                pending_resize_replenish: 0,
                deferred_resize_allocs: 0,
                deferred_resize_alloc_bytes: 0,
            })),
            last_dims: (0, 0),
            submitted_frames: 0,
            skipped_busy_frames: 0,
            pool_rebuilds: 0,
            theoretical_budget_bytes: 0,
        }
    }

    /// Preallocates the bounded backing buffer pool for `(width, height)` on tier/DPI resize
    /// so backing allocations occur upfront during resize rather than lazily on steady-state frames.
    pub fn preallocate_pool(&mut self, width: u32, height: u32) -> Result<(), String> {
        let row_bytes = (width as usize)
            .checked_mul(4)
            .ok_or_else(|| "CGImage row overflow".to_string())?;
        let byte_len = row_bytes
            .checked_mul(height as usize)
            .ok_or_else(|| "CGImage byte_len overflow".to_string())?;
        let mut guard = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        if self.last_dims != (width, height) || guard.expected_len != byte_len {
            if self.last_dims != (0, 0) {
                self.pool_rebuilds += 1;
            }
            guard.generation = guard.generation.wrapping_add(1).max(1);
            guard.expected_len = byte_len;
            guard.free.clear();
            self.last_dims = (width, height);
            self.theoretical_budget_bytes = byte_len.saturating_mul(MAX_TOTAL_BUFFERS);
        }
        let target_free = MAX_TOTAL_BUFFERS.saturating_sub(guard.in_flight_total);
        while guard.free.len() < target_free {
            guard.free.push(vec![0u8; byte_len]);
        }
        // Only slots that could NOT be preallocated upfront due to retained old-generation frames
        // qualify as deferred resize replenishment on subsequent frames (P2-R6-02).
        guard.pending_resize_replenish = MAX_TOTAL_BUFFERS.saturating_sub(guard.free.len());
        guard.record_peak();
        Ok(())
    }

    /// Phase 1: Acquire a bounded buffer (strictly `in_flight_total < MAX_TOTAL_BUFFERS` across ALL generations!),
    /// swizzle premultiplied RGBA -> BGRA, and wrap in an sRGB `CGImage` BEFORE touching window geometry.
    pub fn prepare_frame(&mut self, frame: &CpuFrameBuffer) -> Result<Option<PreparedCgImage>, String> {
        self.prepare(frame, false)
    }

    pub(super) fn prepare(
        &mut self,
        frame: &CpuFrameBuffer,
        trim: bool,
    ) -> Result<Option<PreparedCgImage>, String> {
        let t_export = Instant::now();
        let w = frame.physical_width();
        let h = frame.physical_height();
        let row_bytes = (w as usize)
            .checked_mul(4)
            .ok_or_else(|| "CGImage row overflow".to_string())?;
        let byte_len = row_bytes
            .checked_mul(h as usize)
            .ok_or_else(|| "CGImage byte_len overflow".to_string())?;

        let (mut buf, generation) = {
            let mut guard = self.pool.lock().unwrap_or_else(|e| e.into_inner());
            if self.last_dims != (w, h) || guard.expected_len != byte_len {
                if self.last_dims != (0, 0) {
                    self.pool_rebuilds += 1;
                }
                guard.generation = guard.generation.wrapping_add(1).max(1);
                guard.expected_len = byte_len;
                guard.free.clear();
                guard.pending_resize_replenish = 0;
                self.last_dims = (w, h);
                self.theoretical_budget_bytes = byte_len.saturating_mul(MAX_TOTAL_BUFFERS);
            }

            // Hard global cap across ALL generations (fixes P1-1 unbounded growth across resizes!)
            if guard.in_flight_total >= MAX_TOTAL_BUFFERS {
                self.skipped_busy_frames += 1;
                return Ok(None);
            }

            let b = match guard.free.pop().filter(|v| v.len() == byte_len) {
                Some(reused) => reused,
                None => {
                    if guard.pending_resize_replenish > 0 {
                        guard.pending_resize_replenish -= 1;
                        guard.deferred_resize_allocs += 1;
                        guard.deferred_resize_alloc_bytes =
                            guard.deferred_resize_alloc_bytes.saturating_add(byte_len);
                    }
                    vec![0u8; byte_len]
                }
            };
            guard.in_flight_total += 1;
            guard.in_flight_total_bytes = guard.in_flight_total_bytes.saturating_add(byte_len);
            guard.record_peak();
            (b, guard.generation)
        };

        // Keep pool capacity and generation keyed to the full raster tier.
        // Only the provider's readable extent varies with the pose.
        let full = (0, 0, w as usize, h as usize);
        let (x, y, width, height) = if trim {
            super::visible_pixels::visible_pixels(frame.rgba_bytes(), w as usize, h as usize)
        } else {
            full
        };
        let stride = width * 4;
        let image_len = stride * height;
        let crop = if (x, y, width, height) == full {
            frame.write_premultiplied_bgra_strided(&mut buf, row_bytes);
            None
        } else {
            let src = frame.rgba_bytes();
            for (i, dst) in buf[..image_len].chunks_exact_mut(stride).enumerate() {
                let start = (y + i) * row_bytes + x * 4;
                swizzle_rgba_to_bgra_row(&src[start..start + stride], dst);
            }
            let scale = frame.scale_factor();
            Some(LogicalRect {
                x: x as f64 / scale,
                y: y as f64 / scale,
                width: width as f64 / scale,
                height: height as f64 / scale,
            })
        };

        let data_ptr = buf.as_ptr() as *const c_void;
        let packet = Box::new(RecycledBufferPacket {
            buf,
            generation,
            byte_len,
            pool: self.pool.clone(),
        });
        let info_ptr = Box::into_raw(packet) as *mut c_void;

        unsafe {
            let provider =
                CGDataProviderCreateWithData(info_ptr, data_ptr, image_len, release_cg_buffer);
            if provider.is_null() {
                release_cg_buffer(info_ptr, data_ptr, byte_len);
                return Err("CGDataProviderCreateWithData returned null".to_string());
            }

            let image = CGImageCreate(
                width,
                height,
                8,
                32,
                stride,
                self.color_space,
                BGRA_PREMUL_BITMAP_INFO,
                provider,
                std::ptr::null(),
                true,
                0,
            );
            CGDataProviderRelease(provider);

            if image.is_null() {
                return Err("CGImageCreate returned null".to_string());
            }

            let export_us = t_export.elapsed().as_secs_f64() * 1e6;
            Ok(Some(PreparedCgImage { image, crop, export_us }))
        }
    }

    /// Phase 2: Assign prepared `CGImage` to `content_layer` inside caller's active `CATransaction`.
    pub fn commit_prepared_in_tx(
        &mut self,
        content_layer: &CALayer,
        prepared: PreparedCgImage,
    ) -> (PresentOutcome, PresentTimingUs) {
        let tp = Instant::now();
        unsafe {
            content_layer.setContents(Some(&*(prepared.image as *const AnyObject)));
        }
        let present_api_us = tp.elapsed().as_secs_f64() * 1e6;
        let export_us = prepared.export_us;
        drop(prepared); // Releases creation ref; CALayer holds its own retain
        self.submitted_frames += 1;
        (
            PresentOutcome::Submitted,
            PresentTimingUs {
                pixel_export_us: export_us,
                present_api_us,
            },
        )
    }

    pub fn clear_in_tx(&mut self, content_layer: &CALayer) {
        unsafe {
            content_layer.setContents(None);
        }
    }

    /// Releases cached free buffers AND bumps generation (P2-9!) so delayed callbacks from
    /// pre-idle frames drop cleanly instead of refilling an idle pool.
    pub fn release_idle_buffers(&mut self) {
        if let Ok(mut guard) = self.pool.lock() {
            guard.generation = guard.generation.wrapping_add(1).max(1);
            guard.expected_len = 0;
            guard.free.clear();
            guard.pending_resize_replenish = 0;
        }
    }

    pub fn reset_telemetry_counters(&mut self) {
        self.submitted_frames = 0;
        self.skipped_busy_frames = 0;
        self.pool_rebuilds = 0;
        if let Ok(mut guard) = self.pool.lock() {
            guard.deferred_resize_allocs = 0;
            guard.deferred_resize_alloc_bytes = 0;
        }
    }

    pub fn telemetry(&self) -> PresenterTelemetry {
        let guard = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        PresenterTelemetry {
            active_pool_bytes: guard.live_bytes(),
            actual_peak_bytes: guard.actual_peak_bytes,
            theoretical_budget_bytes: self.theoretical_budget_bytes,
            submitted_frames: self.submitted_frames,
            move_only_frames: 0,
            skipped_busy_frames: self.skipped_busy_frames,
            rejected_stale_epoch_frames: 0,
            pool_rebuilds: self.pool_rebuilds,
            deferred_resize_allocs: guard.deferred_resize_allocs,
            deferred_resize_alloc_bytes: guard.deferred_resize_alloc_bytes,
        }
    }
}

impl Drop for CgImagePresenter {
    fn drop(&mut self) {
        if !self.color_space.is_null() {
            unsafe {
                CGColorSpaceRelease(self.color_space);
            }
            self.color_space = std::ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cgimage_pool_bounds_in_flight_globally_across_resizes_and_idle_release() {
        let mut p = CgImagePresenter::new();
        let fb = CpuFrameBuffer::new(32, 32, 1.0);
        let img1 = p.prepare_frame(&fb).unwrap().expect("slot 1");
        let img2 = p.prepare_frame(&fb).unwrap().expect("slot 2");
        let img3 = p.prepare_frame(&fb).unwrap().expect("slot 3");
        // 4th concurrent in-flight frame MUST be bounded & skipped!
        assert!(p.prepare_frame(&fb).unwrap().is_none());
        assert_eq!(p.telemetry().skipped_busy_frames, 1);

        // Even after resizing to 64x64, 3 old-gen buffers are STILL in-flight, so 4th MUST be skipped (P1-1)!
        let fb2 = CpuFrameBuffer::new(64, 64, 1.0);
        assert!(
            p.prepare_frame(&fb2).unwrap().is_none(),
            "Must NOT exceed global 3-buffer cap across generations while old buffers are in-flight"
        );
        assert_eq!(p.telemetry().skipped_busy_frames, 2);

        // Drop 1 old-gen buffer -> now total in-flight drops to 2 -> 64x64 can allocate 1 new buffer!
        drop(img1);
        let img_new = p.prepare_frame(&fb2).unwrap().expect("new generation slot after release");
        drop(img2);
        drop(img3);
        {
            let guard = p.pool.lock().unwrap();
            assert!(guard.free.is_empty(), "Old-generation 32x32 buffers must NOT enter 64x64 free pool");
            assert_eq!(guard.in_flight_total, 1);
        }

        // Release idle buffers while img_new is still in-flight -> delayed release must NOT refill idle pool (P2-9)!
        p.release_idle_buffers();
        drop(img_new);
        let guard = p.pool.lock().unwrap();
        assert!(guard.free.is_empty(), "Delayed callback after release_idle_buffers must NOT refill free pool");
        assert_eq!(guard.in_flight_total, 0);
        assert_eq!(guard.live_bytes(), 0);
    }

    #[test]
    fn cgimage_deferred_pool_replenishment_after_retained_resize_tracks_allocs_and_preserves_cap() {
        // P2-R6-02 regression:
        // 1) Ordinary first-use allocations MUST NOT be classified as deferred resize allocations.
        // 2) Retain 3 old-generation images, resize to 256px@2x (512x512 = 1024 KiB/slot), call
        //    preallocate_pool (0 free slots allowed while 3 old images in flight), release 1 old image,
        //    and verify deferred replenishment in prepare_frame IS accounted in deferred_resize_alloc_*
        //    while strictly preserving the global 3-buffer cap!
        // 3) Reusing a freed new-gen slot adds 0 deferred resize allocs.
        // 4) Ordinary post-idle reactivation after release_idle_buffers() MUST NOT count as deferred resize!
        let mut p = CgImagePresenter::new();
        let fb_old = CpuFrameBuffer::new(32, 32, 1.0);
        let old1 = p.prepare_frame(&fb_old).unwrap().expect("old 1");
        let old2 = p.prepare_frame(&fb_old).unwrap().expect("old 2");
        let old3 = p.prepare_frame(&fb_old).unwrap().expect("old 3");
        assert_eq!(
            p.telemetry().deferred_resize_allocs,
            0,
            "Ordinary first-use allocations must stay in steady-frame accounting"
        );
        assert_eq!(p.telemetry().deferred_resize_alloc_bytes, 0);

        // Resize to 512x512 while all 3 old-generation images are still retained!
        p.preallocate_pool(512, 512).unwrap();
        {
            let guard = p.pool.lock().unwrap();
            assert_eq!(guard.free.len(), 0, "Global 3-buffer cap must block prealloc while 3 old frames are in-flight");
            assert_eq!(guard.in_flight_total, 3);
            assert_eq!(guard.pending_resize_replenish, MAX_TOTAL_BUFFERS);
        }
        assert_eq!(p.telemetry().deferred_resize_allocs, 0);
        assert_eq!(p.telemetry().deferred_resize_alloc_bytes, 0);

        let fb_new = CpuFrameBuffer::new(256, 256, 2.0);
        assert!(p.prepare_frame(&fb_new).unwrap().is_none(), "Must stay capped at 3 in-flight");

        // Release 1 old-generation image -> stale 32x32 buffer discarded, leaving room for 1 deferred 512x512 slot!
        drop(old1);
        let new1 = p.prepare_frame(&fb_new).unwrap().expect("deferred new-gen slot 1");
        assert_eq!(p.telemetry().deferred_resize_allocs, 1, "Deferred resize replenishment must increment deferred_resize_allocs");
        assert_eq!(
            p.telemetry().deferred_resize_alloc_bytes,
            512 * 512 * 4,
            "Deferred resize replenishment must record exact 1024 KiB buffer allocation"
        );
        assert!(p.prepare_frame(&fb_new).unwrap().is_none(), "2 old + 1 new == 3 global cap!");

        // Release new1 -> enters free pool -> next prepare_frame reuses it with ZERO new deferred resize allocs!
        drop(new1);
        let new1_reused = p.prepare_frame(&fb_new).unwrap().expect("reused new-gen slot");
        assert_eq!(p.telemetry().deferred_resize_allocs, 1, "Reused free slot must not count as deferred resize alloc");
        assert_eq!(p.telemetry().deferred_resize_alloc_bytes, 512 * 512 * 4);

        drop(new1_reused);
        drop(old2);
        drop(old3);

        // Idle release clears pending_resize_replenish -> subsequent reactivation stays in steady-frame accounting!
        p.release_idle_buffers();
        p.reset_telemetry_counters();
        let reactivated = p.prepare_frame(&fb_old).unwrap().expect("post-idle reactivation");
        assert_eq!(
            p.telemetry().deferred_resize_allocs,
            0,
            "Post-idle reactivation must NOT be misclassified as deferred resize"
        );
        assert_eq!(p.telemetry().deferred_resize_alloc_bytes, 0);
        drop(reactivated);
    }
}
