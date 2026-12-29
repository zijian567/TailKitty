//! High precision coverage for narrow, closed limb ribbons.
mod stance;

use super::{MultiPartSdfCompositor, ProjectedRig};
use paw_core::rig3d::Vec3;
use tiny_skia::{Color, Mask, Path, Pixmap, Point, Transform};

impl MultiPartSdfCompositor {
    /// Pinch the back of the ankle above the planted pad. A projected
    /// parabola keeps the rounded pad and the leg's inner fold separate.
    pub(crate) fn refine_heel(&self, rig: &ProjectedRig, tf: Transform, mask: &mut Mask) {
        let support = super::smoothstep(0.8, 1., self.leg_overlap) as f32;
        if support == 0. || tf.sx <= 0. || tf.sy <= 0. {
            return;
        }
        let paw = if rig.leg_bl.paw.depth > rig.leg_br.paw.depth {
            rig.leg_bl.paw
        } else {
            rig.leg_br.paw
        };
        let mut joint = Point::from_xy(paw.sx as f32, paw.sy as f32 - 4.05);
        tf.map_point(&mut joint);
        let outward = paw.sx.signum() as f32;
        let center = joint.x + 2.90 * outward * tf.sx;
        let stride = mask.width() as usize;
        let x0 = (center - tf.sx).floor() as usize;
        let x1 = ((center + tf.sx).ceil() as usize).min(stride);
        let y0 = (joint.y - 1.4 * tf.sy).floor() as usize;
        let y1 = ((joint.y + 1.4 * tf.sy).ceil() as usize).min(mask.height() as usize);
        for y in y0..y1 {
            let v = (y as f32 + 0.5 - joint.y) / tf.sy;
            let weight = support * (1. - super::smoothstep(0.7, 1.4, v.abs() as f64) as f32);
            for x in x0..x1 {
                let distance = (center - x as f32 - 0.5) * outward + 0.18 * v * v * tf.sx;
                let clip = (0.5 + distance).clamp(0., 1.) * 255.;
                let a = &mut mask.data_mut()[y * stride + x];
                *a = (*a as f32 + weight * (clip - *a as f32).min(0.)).round() as u8;
            }
        }
    }

    /// Integrate both sides of a crease before compositing. The ordinary
    /// path rasterizer has too few coverage levels near the thin ends.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_creases(
        &mut self,
        pix: &mut Pixmap,
        path: &Path,
        tf: Transform,
        mask: &Mask,
        shade: Color,
        rig: &ProjectedRig,
        exposure: [f64; 4],
        scratch: &mut Mask,
    ) {
        let Some(bounds) = path.bounds().transform(tf) else {
            return;
        };
        let stride = pix.width() as usize;
        let mut x0 = bounds.left().floor() as usize;
        let mut x1 = (bounds.right().ceil() as usize).min(stride);
        let mut y0 = bounds.top().floor() as usize;
        let mut y1 = (bounds.bottom().ceil() as usize).min(pix.height() as usize);

        // A continuous fold forms when the same-side fore and hind
        // paws both carry weight. Project the two contours from their
        // respective joints, blending out the moving depth ribbons.
        let [fl, fr, bl, br] = exposure;
        let left = fl.min(bl);
        let right = fr.min(br);
        let planted = left.max(right) as f32;
        if planted > 0. {
            let pair = if left > right {
                [
                    (rig.leg_fl.paw, stance::FORE_LEFT),
                    (rig.leg_bl.paw, stance::HIND_LEFT),
                ]
            } else {
                [
                    (rig.leg_fr.paw, stance::FORE_RIGHT),
                    (rig.leg_br.paw, stance::HIND_RIGHT),
                ]
            };
            let origin = rig.project_local(Vec3::default());
            for (paw, knots) in pair {
                let points = knots.iter().map(|&(forward, up)| {
                    let p = rig.project_local(Vec3::new(0., up, forward));
                    let x = paw.sx + p.sx - origin.sx;
                    let y = paw.sy + p.sy - origin.sy;
                    (
                        x * tf.sx as f64 + y * tf.kx as f64 + tf.tx as f64,
                        y * tf.sy as f64 + x * tf.ky as f64 + tf.ty as f64,
                    )
                });
                let mut x_lo = stride;
                let mut y_lo = pix.height() as usize;
                let (mut x_hi, mut y_hi) = (0, 0);
                for (x, y) in points.clone() {
                    x_lo = x_lo.min(x.floor() as usize);
                    y_lo = y_lo.min(y.floor() as usize);
                    x_hi = x_hi.max(x.ceil() as usize).min(stride);
                    y_hi = y_hi.max(y.ceil() as usize).min(pix.height() as usize);
                }
                x0 = x0.min(x_lo);
                x1 = x1.max(x_hi);
                y0 = y0.min(y_lo);
                y1 = y1.max(y_hi);
                self.integrate_spline(points, (x_lo, y_lo, x_hi, y_hi), true, |x, y, c| {
                    scratch.data_mut()[y * stride + x] = super::quantize_area(c, 7);
                });
            }
        }
        let to_pixel = |mut p: Point| {
            tf.map_point(&mut p);
            // Keep the horizontal origin on the 26.6 raster grid while
            // retaining continuous coverage between scanline crossings.
            p.x = (p.x * 64.).floor() / 64.;
            p
        };
        let rgb = [
            shade.red() * 255.,
            shade.green() * 255.,
            shade.blue() * 255.,
            255.,
        ];
        let dst = pix.data_mut();
        self.for_each_coverage(path, to_pixel, (x0, y0, x1, y1), |x, y, coverage| {
            let i = y * stride + x;
            let clip = shade.alpha() * (mask.data()[i] as f32 / 255.);
            let moving = coverage * clip;
            let settled = if planted > 0. {
                std::mem::take(&mut scratch.data_mut()[i]) as f32 * clip
            } else {
                0.
            };
            if moving > 0. || settled > 0. {
                // Interpolate the two shaded results, not the two opacities
                // in succession, so overlapping strokes keep their tone.
                let a = settled.round() as u8;
                for (out, src) in dst[i * 4..i * 4 + 4].iter_mut().zip(rgb) {
                    let base = *out as f32;
                    let moving_color = base + (src - base) * moving;
                    let solid_color = super::blend_coverage(src.round() as u8, *out, a);
                    *out = (moving_color + planted * (solid_color as f32 - moving_color)).round()
                        as u8;
                }
            }
        });
    }
}
