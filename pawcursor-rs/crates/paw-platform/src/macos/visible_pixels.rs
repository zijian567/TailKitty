//! Upload only the visible part of the full, premultiplied pet bitmap.
//! Work in physical pixels without re-sampling. A single nonzero byte,
//! including an antialiased pixel with alpha 1, keeps its entire block.
pub(super) fn visible_pixels(
    rgba: &[u8],
    width: usize,
    height: usize,
) -> (usize, usize, usize, usize) {
    const BLOCK: usize = 16;
    let mut left = width;
    let mut top = height;
    let mut right = 0;
    let mut bottom = 0;
    let stride = width * 4;
    let occupied = |block: &[u8]| block != &[0; BLOCK * 4][..block.len()];
    for (y, row) in rgba.chunks_exact(stride).enumerate() {
        let mut blocks = row.chunks(BLOCK * 4);
        if let Some(start) = blocks.position(occupied) {
            let end = blocks.rposition(occupied).map_or(start, |i| start + 1 + i);
            left = left.min(start * BLOCK);
            right = right.max((end + 1) * BLOCK);
            top = top.min(y);
            bottom = y + 1;
        }
    }
    if bottom == 0 {
        return (0, 0, width, height);
    }
    // Keep a transparent guard for the layer's texture filter. Quantizing
    // the crop reduces geometry churn through small changes in the pose.
    let x = left.saturating_sub(BLOCK);
    let y = top.saturating_sub(2) / BLOCK * BLOCK;
    let x1 = (right + BLOCK).min(width);
    let y1 = ((bottom + 2).div_ceil(BLOCK) * BLOCK).min(height);
    (x, y, x1 - x, y1 - y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_preserves_faint_disconnected_pixels_and_partial_last_block() {
        let (w, h) = (157, 125);
        let mut frame = vec![0; w * h * 4];
        let full = (0, 0, w, h);
        assert_eq!(visible_pixels(&frame, w, h), full);
        frame[(55 * w + 67) * 4 + 3] = 1;
        assert_eq!(visible_pixels(&frame, w, h), (48, 48, 48, 16));
        for (x, y) in [(156, 80), (0, 80), (81, 0), (70, 124)] {
            frame[(y * w + x) * 4 + 3] = 1;
        }
        assert_eq!(visible_pixels(&frame, w, h), full);
    }
}
