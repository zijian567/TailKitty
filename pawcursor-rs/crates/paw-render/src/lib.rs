//! CPU rasterizer & pixel-format utilities for PawCursor v2 (`tiny-skia`).
//! Includes:
//! - Strict premultiplied RGBA -> premultiplied BGRA strided export (ZERO double-premultiplication)
//! - 96x96 9-part depth-buffered SDF metaball engine (`sdf`) with RFC F1 f64 occlusion parity
//! - Zero-font-dependency vector glyphs (`glyphs`)
//! - Full flagship `StickerRenderer` (`sticker`) for all 7 species, 16 clips, yarn ball & world FX.

pub mod glyphs;
pub mod layout;
pub mod sdf;
pub mod sticker;

use paw_core::PhysicalDirtyRect;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

/// Reusable premultiplied RGBA8 CPU frame buffer backed by `tiny-skia::Pixmap`.
pub struct CpuFrameBuffer {
    pixmap: Pixmap,
    logical_width: u32,
    logical_height: u32,
    scale_factor: f64,
}

impl CpuFrameBuffer {
    pub fn new(logical_width: u32, logical_height: u32, scale_factor: f64) -> Self {
        let lw = logical_width.max(1);
        let lh = logical_height.max(1);
        let scale = if scale_factor.is_finite() {
            scale_factor.clamp(0.5, 8.0)
        } else {
            1.0
        };
        let pw = ((lw as f64) * scale).round().clamp(1.0, 16384.0) as u32;
        let ph = ((lh as f64) * scale).round().clamp(1.0, 16384.0) as u32;
        let pixmap = Pixmap::new(pw, ph).expect("valid physical dimensions for Pixmap");
        Self {
            pixmap,
            logical_width: lw,
            logical_height: lh,
            scale_factor: scale,
        }
    }

    pub fn resize_if_needed(&mut self, logical_width: u32, logical_height: u32, scale_factor: f64) -> bool {
        let lw = logical_width.max(1);
        let lh = logical_height.max(1);
        let scale = if scale_factor.is_finite() {
            scale_factor.clamp(0.5, 8.0)
        } else {
            1.0
        };
        let pw = ((lw as f64) * scale).round().clamp(1.0, 16384.0) as u32;
        let ph = ((lh as f64) * scale).round().clamp(1.0, 16384.0) as u32;
        if self.pixmap.width() == pw && self.pixmap.height() == ph {
            self.logical_width = lw;
            self.logical_height = lh;
            self.scale_factor = scale;
            return false;
        }
        self.pixmap = Pixmap::new(pw, ph).expect("valid physical dimensions for Pixmap");
        self.logical_width = lw;
        self.logical_height = lh;
        self.scale_factor = scale;
        true
    }

    pub fn physical_width(&self) -> u32 {
        self.pixmap.width()
    }

    pub fn physical_height(&self) -> u32 {
        self.pixmap.height()
    }

    pub fn logical_width(&self) -> u32 {
        self.logical_width
    }

    pub fn logical_height(&self) -> u32 {
        self.logical_height
    }

    pub fn scale_factor(&self) -> f64 {
        self.scale_factor
    }

    pub fn clear_transparent(&mut self) {
        self.pixmap.fill(Color::TRANSPARENT);
    }

    /// Clears only a clamped physical rectangle to transparent black (`0,0,0,0`) for fast partial clears.
    pub fn clear_transparent_rect(&mut self, rect: PhysicalDirtyRect) {
        let w = self.pixmap.width();
        let h = self.pixmap.height();
        let Some(clamped) = rect.clamped(w, h) else {
            return;
        };
        let stride = (w as usize) * 4;
        let x0 = (clamped.x as usize) * 4;
        let span = (clamped.width as usize) * 4;
        let data = self.pixmap.data_mut();
        for y in clamped.y..(clamped.y + clamped.height) {
            let off = (y as usize) * stride + x0;
            data[off..off + span].fill(0);
        }
    }

    pub fn pixmap_mut(&mut self) -> &mut Pixmap {
        &mut self.pixmap
    }

    pub fn rgba_bytes(&self) -> &[u8] {
        self.pixmap.data()
    }

    /// Writes premultiplied RGBA8 from `tiny-skia` into a premultiplied BGRA8 destination buffer
    /// with arbitrary row stride (`dst_stride_bytes >= width * 4`).
    /// Strictly swaps R <-> B ONLY (ZERO double-premultiplication!) and zeroes any trailing row padding.
    pub fn write_premultiplied_bgra_strided(&self, dst: &mut [u8], dst_stride_bytes: usize) {
        let w = self.pixmap.width() as usize;
        let h = self.pixmap.height() as usize;
        let row_bytes = w * 4;
        assert!(
            dst_stride_bytes >= row_bytes,
            "dst_stride_bytes ({dst_stride_bytes}) < row_bytes ({row_bytes})"
        );
        assert!(
            dst.len() >= dst_stride_bytes * h,
            "dst len ({}) < dst_stride_bytes * h ({})",
            dst.len(),
            dst_stride_bytes * h
        );
        let src = self.pixmap.data();
        for y in 0..h {
            let src_row = &src[y * row_bytes..(y + 1) * row_bytes];
            let dst_row = &mut dst[y * dst_stride_bytes..y * dst_stride_bytes + dst_stride_bytes];
            swizzle_rgba_to_bgra_row(src_row, &mut dst_row[..row_bytes]);
            if dst_stride_bytes > row_bytes {
                dst_row[row_bytes..].fill(0);
            }
        }
    }

    /// Writes only a clamped physical dirty rectangle into an already-BGRA destination buffer
    /// (never re-swizzling untouched BGRA regions!).
    pub fn write_premultiplied_bgra_dirty(
        &self,
        dst: &mut [u8],
        dst_stride_bytes: usize,
        dirty: PhysicalDirtyRect,
    ) {
        let w = self.pixmap.width();
        let h = self.pixmap.height();
        let row_bytes = (w as usize) * 4;
        assert!(
            dst_stride_bytes >= row_bytes,
            "dst_stride_bytes ({dst_stride_bytes}) < row_bytes ({row_bytes})"
        );
        assert!(
            dst.len() >= dst_stride_bytes * (h as usize),
            "dst len ({}) < dst_stride_bytes * h ({})",
            dst.len(),
            dst_stride_bytes * (h as usize)
        );
        let Some(rect) = dirty.clamped(w, h) else {
            return;
        };
        let src = self.pixmap.data();
        let src_stride = row_bytes;
        let x0 = (rect.x as usize) * 4;
        let span = (rect.width as usize) * 4;
        for y in rect.y..(rect.y + rect.height) {
            let yu = y as usize;
            let s_off = yu * src_stride + x0;
            let d_off = yu * dst_stride_bytes + x0;
            swizzle_rgba_to_bgra_row(&src[s_off..s_off + span], &mut dst[d_off..d_off + span]);
        }
    }
}

#[inline]
pub fn swizzle_rgba_to_bgra_row(src: &[u8], dst: &mut [u8]) {
    debug_assert_eq!(src.len(), dst.len());
    debug_assert_eq!(src.len() % 4, 0);
    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        d[0] = s[2]; // B
        d[1] = s[1]; // G
        d[2] = s[0]; // R
        d[3] = s[3]; // A (already premultiplied by tiny-skia!)
    }
}

/// Renders a realistic dynamic black-cat sticker frame (white vinyl outline, soft contact shadow,
/// swinging tail, breathing torso, blinking golden eyes, and frame-indexed dynamic tag) so M1
/// benchmarks exercise real anti-aliased `tiny-skia` fills + strokes + changing alpha pixels every frame.
pub fn render_m1_dynamic_pet(
    buf: &mut CpuFrameBuffer,
    frame_idx: u64,
    pet_scale: f32,
    center_offset_x: f32,
    center_offset_y: f32,
) {
    buf.clear_transparent();
    let scale = buf.scale_factor() as f32;
    let cx = buf.logical_width() as f32 * 0.5 + center_offset_x;
    let cy = buf.logical_height() as f32 * 0.54 + center_offset_y;
    let t = (frame_idx as f32) * 0.085;
    let s = pet_scale.clamp(0.5, 2.5);
    let tf = Transform::from_scale(scale, scale);

    let pix = buf.pixmap_mut();

    // 1. Multi-layer soft elliptical contact shadow on floor
    for i in 0..4 {
        let f = i as f32 / 3.0;
        let rx = (22.0 + f * 6.0) * s;
        let ry = (7.0 + f * 2.2) * s;
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba(0.0, 0.0, 0.0, 0.045).unwrap());
        paint.anti_alias = true;
        if let Some(p) = ellipse_path(cx, cy + 16.0 * s, rx, ry) {
            pix.fill_path(&p, &paint, FillRule::Winding, tf, None);
        }
    }

    // Build stylized black cat silhouette (body + ears + animated wagging tail)
    let wag = t.sin() * 7.0 * s;
    let bob = (t * 2.0).sin() * 1.4 * s;
    let mut body = PathBuilder::new();
    // Rounded torso + head merged path
    add_ellipse(&mut body, cx, cy + bob, 19.0 * s, 14.0 * s);
    add_ellipse(&mut body, cx - 8.0 * s, cy - 11.0 * s + bob, 13.5 * s, 11.5 * s);
    // Left & right pointed ears
    body.move_to(cx - 19.0 * s, cy - 14.0 * s + bob);
    body.line_to(cx - 16.0 * s, cy - 28.0 * s + bob);
    body.line_to(cx - 8.0 * s, cy - 19.0 * s + bob);
    body.close();
    body.move_to(cx - 6.0 * s, cy - 19.0 * s + bob);
    body.line_to(cx + 1.0 * s, cy - 28.0 * s + bob);
    body.line_to(cx + 4.0 * s, cy - 14.0 * s + bob);
    body.close();
    // Four cute stub legs
    for dx in [-11.0f32, -3.0, 7.0, 14.0] {
        let step_y = ((t * 2.0 + dx * 0.4).sin().max(0.0)) * 3.5 * s;
        add_ellipse(&mut body, cx + dx * s, cy + 12.0 * s - step_y, 4.2 * s, 6.2 * s);
    }
    let body_path = body.finish().unwrap();

    // Animated curved tail
    let mut tb = PathBuilder::new();
    tb.move_to(cx + 16.0 * s, cy - 2.0 * s + bob);
    tb.quad_to(
        cx + 28.0 * s + wag * 0.4,
        cy - 10.0 * s,
        cx + 24.0 * s + wag,
        cy - 24.0 * s,
    );
    let tail_path = tb.finish().unwrap();

    // 2. Crisp white vinyl die-cut sticker outline (#F6F6F3)
    let mut white_paint = Paint::default();
    white_paint.set_color_rgba8(246, 246, 243, 255);
    white_paint.anti_alias = true;
    let mut white_stroke = Stroke {
        width: 6.4 * s,
        line_cap: tiny_skia::LineCap::Round,
        line_join: tiny_skia::LineJoin::Round,
        ..Stroke::default()
    };
    pix.stroke_path(&body_path, &white_paint, &white_stroke, tf, None);
    white_stroke.width = 11.5 * s;
    pix.stroke_path(&tail_path, &white_paint, &white_stroke, tf, None);

    // 3. Solid black fur fill (#121213)
    let mut fur_paint = Paint::default();
    fur_paint.set_color_rgba8(18, 18, 19, 255);
    fur_paint.anti_alias = true;
    pix.fill_path(&body_path, &fur_paint, FillRule::Winding, tf, None);
    let tail_stroke = Stroke {
        width: 5.5 * s,
        line_cap: tiny_skia::LineCap::Round,
        line_join: tiny_skia::LineJoin::Round,
        ..Stroke::default()
    };
    pix.stroke_path(&tail_path, &fur_paint, &tail_stroke, tf, None);

    // 4. Golden expressive eyes (with periodic blink) + micro dynamic phase indicator so EVERY frame
    // strictly changes visible premultiplied alpha pixels (defeating OS unchanged-content shortcuts in L2!).
    let blink = if (frame_idx % 90) < 4 { 0.25 } else { 1.0 };
    let mut eye_paint = Paint::default();
    eye_paint.set_color_rgba8(244, 185, 59, 255);
    eye_paint.anti_alias = true;
    let eye_stroke = Stroke {
        width: 1.7 * s,
        ..Stroke::default()
    };
    for ex in [-13.5f32, -5.5] {
        if let Some(ep) = ellipse_path(
            cx + ex * s,
            cy - 11.0 * s + bob,
            3.2 * s,
            (3.6 * blink) * s,
        ) {
            pix.stroke_path(&ep, &eye_paint, &eye_stroke, tf, None);
        }
    }

    // Subtle 16-bit frame counter encoding inside the dark torso (invisible at 1x, uniquely identifies every frame 0..65535!)
    let px_w = buf.physical_width() as usize;
    let px_h = buf.physical_height() as usize;
    if px_w >= 32 && px_h >= 32 {
        let row = px_h / 2;
        let col0 = px_w / 2 - 8;
        let data = buf.pixmap_mut().data_mut();
        for bit in 0..16usize {
            let set = ((frame_idx >> bit) & 1) != 0;
            let idx = (row * px_w + col0 + bit) * 4;
            data[idx] = if set { 20 } else { 18 };
            data[idx + 1] = 18;
            data[idx + 2] = 19;
            data[idx + 3] = 255;
        }
    }
}

/// Renders a distinct foreground paw-impact cross-spark (for WorldHitForeground in M1 L4).
pub fn render_m1_hit_spark(buf: &mut CpuFrameBuffer, progress: f32) {
    buf.clear_transparent();
    let scale = buf.scale_factor() as f32;
    let cx = buf.logical_width() as f32 * 0.5;
    let cy = buf.logical_height() as f32 * 0.5;
    let t = progress.clamp(0.0, 1.0);
    let alpha = (1.0 - t).max(0.0);
    let inner_r = 4.0 + t * 8.0;
    let outer_r = 12.0 + t * 14.0;
    let tf = Transform::from_scale(scale, scale);

    let mut pb = PathBuilder::new();
    for k in 0..6 {
        let ang = (k as f32) * (std::f32::consts::TAU / 6.0) + 0.3;
        pb.move_to(cx + ang.cos() * inner_r, cy + ang.sin() * inner_r);
        pb.line_to(cx + ang.cos() * outer_r, cy + ang.sin() * outer_r);
    }
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba(0.957, 0.725, 0.231, 0.95 * alpha).unwrap());
        paint.anti_alias = true;
        let stroke = Stroke {
            width: 2.4,
            line_cap: tiny_skia::LineCap::Round,
            ..Stroke::default()
        };
        buf.pixmap_mut().stroke_path(&path, &paint, &stroke, tf, None);
    }
}

/// Renders an expanding ground click ripple into a WorldFx transparent window (for M1 L4).
pub fn render_m1_click_ripple(buf: &mut CpuFrameBuffer, progress: f32, scale_mult: f32) {
    buf.clear_transparent();
    let scale = buf.scale_factor() as f32;
    let cx = buf.logical_width() as f32 * 0.5;
    let cy = buf.logical_height() as f32 * 0.5;
    let t = progress.clamp(0.0, 1.0);
    let ease = 1.0 - (1.0 - t).powi(3);
    let rx = (8.0 + ease * 34.0) * scale_mult;
    let ry = rx * 0.3746;
    let alpha = (1.0 - t).max(0.0);
    let tf = Transform::from_scale(scale, scale);

    if let Some(path) = ellipse_path(cx, cy, rx, ry) {
        let mut fill = Paint::default();
        fill.set_color(Color::from_rgba(0.0, 0.0, 0.0, 0.08 * alpha).unwrap());
        fill.anti_alias = true;
        buf.pixmap_mut().fill_path(&path, &fill, FillRule::Winding, tf, None);

        let mut stroke_paint = Paint::default();
        stroke_paint.set_color(Color::from_rgba(0.965, 0.965, 0.953, 0.9 * alpha).unwrap());
        stroke_paint.anti_alias = true;
        let stroke = Stroke {
            width: 2.0,
            ..Stroke::default()
        };
        buf.pixmap_mut().stroke_path(&path, &stroke_paint, &stroke, tf, None);
    }
}

/// Renders the 28×28 concentric cursor target dot into a WorldFx transparent window (for M1 L4).
pub fn render_m1_target_dot(buf: &mut CpuFrameBuffer, alpha: f32) {
    buf.clear_transparent();
    let scale = buf.scale_factor() as f32;
    let cx = buf.logical_width() as f32 * 0.5;
    let cy = buf.logical_height() as f32 * 0.5;
    let tf = Transform::from_scale(scale, scale);
    for (r, base_a) in [(7.5f32, 0.10f32), (6.0, 0.18), (4.5, 0.32)] {
        if let Some(p) = ellipse_path(cx, cy, r, r) {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba(0.235, 0.235, 0.227, base_a * alpha).unwrap());
            paint.anti_alias = true;
            buf.pixmap_mut().fill_path(&p, &paint, FillRule::Winding, tf, None);
        }
    }
}

fn ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    add_ellipse(&mut pb, cx, cy, rx, ry);
    pb.finish()
}

fn add_ellipse(pb: &mut PathBuilder, cx: f32, cy: f32, rx: f32, ry: f32) {
    const K: f32 = 0.55228475;
    let kx = rx * K;
    let ky = ry * K;
    pb.move_to(cx + rx, cy);
    pb.cubic_to(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry);
    pb.cubic_to(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy);
    pb.cubic_to(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry);
    pb.cubic_to(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy);
    pb.close();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_swizzle_handles_odd_stride_and_preserves_premultiplied_alpha() {
        // 28x28 at 1x -> row_bytes=112, simulate IOSurface 64-byte aligned stride=128
        let mut buf = CpuFrameBuffer::new(28, 28, 1.0);
        render_m1_target_dot(&mut buf, 0.9);
        let stride = 128usize;
        let mut out = vec![0xAAu8; stride * 28];
        buf.write_premultiplied_bgra_strided(&mut out, stride);

        // Verify padding bytes [112..128) are strictly zeroed on every row
        for y in 0..28 {
            for &b in &out[y * stride + 112..(y + 1) * stride] {
                assert_eq!(b, 0, "Row {y} padding byte was not zeroed");
            }
        }
        // Verify corner pixel is fully transparent (0, 0, 0, 0)
        assert_eq!(&out[0..4], &[0, 0, 0, 0]);
        // Verify center pixel has premultiplied invariant (B,G,R <= A) and R<->B swap matches src
        let src = buf.rgba_bytes();
        let center_idx = (14 * 28 + 14) * 4;
        let dst_idx = 14 * stride + 14 * 4;
        assert_eq!(out[dst_idx], src[center_idx + 2]);
        assert_eq!(out[dst_idx + 1], src[center_idx + 1]);
        assert_eq!(out[dst_idx + 2], src[center_idx]);
        assert_eq!(out[dst_idx + 3], src[center_idx + 3]);
        assert!(out[dst_idx + 3] > 0);
        assert!(out[dst_idx] <= out[dst_idx + 3]);
        assert!(out[dst_idx + 1] <= out[dst_idx + 3]);
        assert!(out[dst_idx + 2] <= out[dst_idx + 3]);
    }

    #[test]
    fn dynamic_pet_changes_pixels_uniquely_across_64_consecutive_frames() {
        use std::collections::HashSet;
        let mut buf = CpuFrameBuffer::new(192, 192, 1.0);
        let mut seen = HashSet::new();
        for f in 0..64u64 {
            render_m1_dynamic_pet(&mut buf, f, 1.0, 0.0, 0.0);
            // Simple FNV-1a 64-bit hash over full RGBA frame
            let mut h: u64 = 0xcbf29ce484222325;
            for &b in buf.rgba_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x100000001b3);
            }
            assert!(seen.insert(h), "Duplicate pixel hash at frame {f}");
        }
    }
}
