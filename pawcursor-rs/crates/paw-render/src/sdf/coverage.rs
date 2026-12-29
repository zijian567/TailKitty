//! Local subpixel coverage for the fur silhouette, paw and narrow leg creases.
use super::{smoothstep, MultiPartSdfCompositor, ProjectedRig, PLANE_SCRATCH_A};
use tiny_skia::{Path, PathSegment, Point};

const SAMPLES: usize = 16;
type Bounds = (usize, usize, usize, usize);

/// Quantize a covered area, snapping the ends of the ramp where the
/// rasterizer treats very small slivers as empty or completely filled.
pub(crate) fn quantize_area(area: f32, cutoff: u8) -> u8 {
    let a = (area * 255.).round() as u8;
    if a <= cutoff {
        0
    } else if a >= 255 - cutoff {
        255
    } else {
        a
    }
}

/// Premultiplied source-over for an opaque paint and an 8-bit area.
/// The two fixed-point products must be truncated independently.
pub(crate) fn blend_coverage(src: u8, dst: u8, coverage: u8) -> u8 {
    let c = u16::from(coverage);
    let ink = (u16::from(src) * (c + 1)) >> 8;
    let background = (u16::from(dst) * (256 - c)) >> 8;
    (ink + background) as u8
}

impl MultiPartSdfCompositor {
    /// The vertical edges of a raised tail or curled pad need finer coverage
    /// than the main mask. Keep both refinements within the fur bounds.
    pub(crate) fn refine_fur_coverage(
        &mut self,
        rig: &ProjectedRig,
        pad_curl: f64,
        path: &Path,
        tf: tiny_skia::Transform,
        mask: &mut tiny_skia::Mask,
        bounds: Bounds,
    ) -> Bounds {
        let mut tail = (0, 0, 0, 0);
        if tf.kx != 0. || tf.ky != 0. || tf.sy <= 0. || tf.sx == 0. {
            return tail;
        }
        let profile = smoothstep(0.68, 1., self.leg_overlap) as f32;
        if profile > 0. {
            let root = rig.tail[0];
            let tip = rig.tail[rig.tail.len() - 1];
            let outward = tip.sx.signum();
            let area = [
                (root.sx - 5.6 * outward, tip.sy - 2.),
                (tip.sx + 3.5 * outward, root.sy - 2.3),
            ];
            let window = self.refine_coverage(path, tf, mask, bounds, area, |x, y| {
                // Blend back into the unmodified haunch at the root.
                profile
                    * smoothstep(2.4, 3.4, root.sy - y) as f32
                    * (1. - smoothstep(4., 5.6, (root.sx - x) * outward) as f32)
            });
            self.refine_heel(rig, tf, mask);
            if let Some(clip) = self.finish_upright_tail(rig, tf, mask, window) {
                tail = clip;
            }
        }
        if pad_curl > 0. {
            let paw = rig.leg_bl.paw;
            let roll = super::pad_roll(rig) * pad_curl;
            if roll > 0. {
                let area = [(paw.sx - 5.5, paw.sy - 5.5), (paw.sx, paw.sy + 5.5)];
                let profile = (1.25 * roll).min(1.) as f32;
                self.refine_coverage(path, tf, mask, bounds, area, |x, y| {
                    let radius = (x - paw.sx).hypot(y - paw.sy);
                    let edge = smoothstep(0.5, 2., paw.sx - x);
                    profile * (edge * (1. - smoothstep(4., 5.5, radius))) as f32
                });
            }
        }
        tail
    }

    /// Integrate horizontally between crossings and supersample vertically,
    /// reusing SDF scratch. The area and blend use model coordinates.
    fn refine_coverage(
        &mut self,
        path: &Path,
        tf: tiny_skia::Transform,
        mask: &mut tiny_skia::Mask,
        bounds: (usize, usize, usize, usize),
        area: [(f64, f64); 2],
        weight: impl Fn(f64, f64) -> f32,
    ) -> Bounds {
        let to_pixel = |p: Point| Point::from_xy(p.x * tf.sx + tf.tx, p.y * tf.sy + tf.ty);
        let [a, b] = area.map(|(x, y)| to_pixel(Point::from_xy(x as f32, y as f32)));
        let stride = mask.width() as usize;
        let x0 = (a.x.min(b.x).floor() as usize).max(bounds.0);
        let x1 = (a.x.max(b.x).ceil() as usize).min(bounds.2);
        let y0 = (a.y.floor() as usize).max(bounds.1);
        let y1 = (b.y.ceil() as usize).min(bounds.3);
        let data = mask.data_mut();
        self.for_each_coverage(path, to_pixel, (x0, y0, x1, y1), |px, py, coverage| {
            let x = (px as f32 + 0.5 - tf.tx) / tf.sx;
            let y = (py as f32 + 0.5 - tf.ty) / tf.sy;
            let blend = weight(x as f64, y as f64);
            let c = &mut data[py * stride + px];
            *c = (*c as f32 + (coverage * 255. - *c as f32) * blend).round() as u8;
        });
        (x0, y0, x1, y1)
    }

    /// Visit every pixel in a clipped window, including zero-coverage
    /// pixels so an earlier coarse fill can be removed. The two SDF work
    /// planes are free after contour extraction. Reuse them in strips.
    pub(super) fn for_each_coverage(
        &mut self,
        path: &Path,
        to_pixel: impl Fn(Point) -> Point + Copy,
        (x0, y0, x1, y1): (usize, usize, usize, usize),
        mut visit: impl FnMut(usize, usize, f32),
    ) {
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let width = x1 - x0;
        let work = &mut self.grid_buf[PLANE_SCRATCH_A * self.plane_len..];
        let rows = work.len() / width;
        if rows == 0 {
            return;
        }
        for top in (y0..y1).step_by(rows) {
            let height = rows.min(y1 - top);
            let buf = &mut work[..width * height];
            buf.fill(0.);
            accumulate_edges(path, to_pixel, top, x0, width, buf);
            for (dy, line) in buf.chunks_exact(width).enumerate() {
                let mut sum = 0.0f32;
                for (dx, delta) in line.iter().enumerate() {
                    sum += delta;
                    visit(x0 + dx, top + dy, (sum.abs() / SAMPLES as f32).min(1.));
                }
            }
        }
    }
}

/// Cover closed quadratic contours, including the straight caps of ribbons.
fn accumulate_edges(
    path: &Path,
    to_pixel: impl Fn(Point) -> Point,
    top: usize,
    x0: usize,
    w: usize,
    buf: &mut [f32],
) {
    let h = buf.len() / w;
    let mut prev = Point::from_xy(0., 0.);
    let mut segments = path.segments();
    segments.set_auto_close(true);
    for seg in segments {
        let (p, q) = match seg {
            PathSegment::MoveTo(p) => {
                prev = to_pixel(p);
                continue;
            }
            PathSegment::QuadTo(p, q) => (to_pixel(p), to_pixel(q)),
            PathSegment::LineTo(q) => {
                let q = to_pixel(q);
                (
                    Point::from_xy((prev.x + q.x) * 0.5, (prev.y + q.y) * 0.5),
                    q,
                )
            }
            PathSegment::Close => continue,
            _ => unreachable!("closed quadratic contour"),
        };
        let from = prev;
        prev = q;
        if from.y.max(p.y).max(q.y) < top as f32 || from.y.min(p.y).min(q.y) >= (top + h) as f32 {
            continue;
        }
        const STEPS: usize = 8;
        let mut lo = from;
        for i in 1..=STEPS {
            let t = i as f32 / STEPS as f32;
            let coord = |a, b, c| a * (1. - t) * (1. - t) + 2. * b * (1. - t) * t + c * t * t;
            let hi = Point::from_xy(coord(from.x, p.x, q.x), coord(from.y, p.y, q.y));
            let edge = |y: f32| {
                (((y - top as f32) * SAMPLES as f32 - 0.5).ceil() as usize).min(h * SAMPLES)
            };
            let j = edge(lo.y);
            let k = edge(hi.y);
            let dy = hi.y - lo.y;
            if j != k {
                let dir = dy.signum();
                let slope = (hi.x - lo.x) / dy;
                for row in j.min(k)..j.max(k) {
                    let yy = (row as f32 + 0.5) / SAMPLES as f32 + top as f32;
                    let x = (lo.x - x0 as f32 + slope * (yy - lo.y)).max(0.);
                    let col = x as usize;
                    if col >= w {
                        continue;
                    }
                    // Split a signed crossing between adjacent columns. The
                    // prefix sum gives the covered fraction of each pixel.
                    let ix = (row / SAMPLES) * w + col;
                    let frac = x - col as f32;
                    buf[ix] += dir * (1. - frac);
                    if col + 1 < w {
                        buf[ix + 1] += dir * frac;
                    }
                }
            }
            lo = hi;
        }
    }
}

impl MultiPartSdfCompositor {
    /// Integrate a quadratic midpoint spline in device coordinates. Visit every
    /// pixel of the half-open window in row order, with coverage in [0, 1].
    /// Use a cheap, restartable iterator (e.g. a mapped slice iterator).
    pub(crate) fn integrate_spline(
        &mut self,
        points: impl Iterator<Item = (f64, f64)> + Clone,
        (x0, y0, x1, y1): (usize, usize, usize, usize),
        closed: bool,
        mut visit: impl FnMut(usize, usize, f32),
    ) {
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        // Normally the whole window fits. If a single row is wider than
        // both scratch planes, split it horizontally as well.
        let work = &mut self.grid_buf[PLANE_SCRATCH_A * self.plane_len..];
        let cols = (x1 - x0).min(work.len());
        let rows = work.len() / cols;
        for top in (y0..y1).step_by(rows) {
            let h = rows.min(y1 - top);
            for left in (x0..x1).step_by(cols) {
                let w = cols.min(x1 - left);
                let buf = &mut work[..w * h];
                buf.fill(0.);
                accumulate_spline(points.clone(), closed, left, top, w, buf);
                for (dy, line) in buf.chunks_exact(w).enumerate() {
                    let mut sum = 0.0_f64;
                    for (dx, &delta) in line.iter().enumerate() {
                        sum += f64::from(delta);
                        visit(left + dx, top + dy, sum.abs().min(1.) as f32);
                    }
                }
            }
        }
    }
}

fn accumulate_spline(
    mut points: impl Iterator<Item = (f64, f64)>,
    closed: bool,
    left: usize,
    top: usize,
    width: usize,
    buf: &mut [f32],
) {
    let (Some(first), Some(second)) = (points.next(), points.next()) else {
        return;
    };
    let (mut a, mut b) = (first, second);
    let start = ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
    let mut prev = start;
    let wrap = [first, second].into_iter().take(if closed { 2 } else { 0 });
    for c in points.chain(wrap) {
        // Each span includes t=0; the next span supplies its t=1 sample.
        // An open path stops at the final t=5/6 sample.
        for j in 0..6 {
            let t = f64::from(j) / 6.;
            let u = 1. - t;
            let coord = |x, y, z| (0.5 * u * u) * x + (0.5 + t * u) * y + (0.5 * t * t) * z;
            let next = (coord(a.0, b.0, c.0), coord(a.1, b.1, c.1));
            integrate_chord(prev, next, left, top, width, buf);
            prev = next;
        }
        (a, b) = (b, c);
    }
    if closed {
        integrate_chord(prev, start, left, top, width, buf);
    }
}

/// Split at every grid line. Within a cell x is linear in y, so the
/// midpoint gives the exact area of the partial column. The remainder
/// enters the next column and the row prefix sum fills to the right.
fn integrate_chord(
    a: (f64, f64),
    b: (f64, f64),
    left: usize,
    top: usize,
    width: usize,
    buf: &mut [f32],
) {
    let (lo, hi, sign) = if a.1 < b.1 { (a, b, 1.) } else { (b, a, -1.) };
    let y0 = lo.1.max(top as f64);
    let y1 = hi.1.min((top + buf.len() / width) as f64);
    if y0 >= y1 {
        return;
    }
    let slope = (hi.0 - lo.0) / (hi.1 - lo.1);
    let x_at = |y: f64| (lo.0 - left as f64) + slope * (y - lo.1);
    for row in y0.floor() as usize..y1.ceil() as usize {
        let low = y0.max(row as f64);
        let high = y1.min((row + 1) as f64);
        let dy = sign * (high - low);
        let (a, b) = (x_at(low), x_at(high));
        let (x0, x1) = (a.min(b), a.max(b));
        if x0 >= width as f64 {
            continue;
        }
        let offset = (row - top) * width;
        let line = &mut buf[offset..offset + width];
        // A crossing to the left of the clip still affects winding.
        if x1 <= 0. {
            line[0] += dy as f32;
            continue;
        }
        let dx = x1 - x0;
        if x0 < 0. {
            line[0] += (dy * (-x0 / dx)) as f32;
        }
        for col in x0 as usize..=(x1 as usize).min(width - 1) {
            let l = (x0 - col as f64).max(0.);
            let r = (x1 - col as f64).min(1.);
            let area = if dx == 0. { dy } else { dy * ((r - l) / dx) };
            let frac = (l + r) * 0.5;
            line[col] += (area * (1. - frac)) as f32;
            if col + 1 < width {
                line[col + 1] += (area * frac) as f32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::PathBuilder;

    #[test]
    fn partial_coverage_preserves_opaque_alpha_and_intermediate_tones() {
        for c in 0..=255 {
            assert_eq!(blend_coverage(255, 255, c), 255);
        }
        assert_eq!(blend_coverage(5, 246, 0), 246);
        assert_eq!(blend_coverage(5, 246, 255), 5);
        assert_eq!(blend_coverage(5, 246, 128), 125);
        assert_eq!(blend_coverage(5, 243, 128), 123);
        assert_eq!(quantize_area(7. / 255., 7), 0);
        assert_eq!(quantize_area(8. / 255., 7), 8);
        assert_eq!(quantize_area(247. / 255., 7), 247);
        assert_eq!(quantize_area(248. / 255., 7), 255);
    }

    #[test]
    fn clipped_ribbon_preserves_fractional_coverage_across_strips() {
        // Include a closing line crossing the left edge of the window.
        let mut pb = PathBuilder::new();
        pb.move_to(0.25, 0.25);
        pb.line_to(2.25, 0.25);
        pb.line_to(2.25, 1.5);
        pb.line_to(0.25, 1.5);
        pb.close();
        let path = pb.finish().unwrap();
        for (row, expected) in [[0.75, 0.1875, 0.], [0.5, 0.125, 0.]]
            .into_iter()
            .enumerate()
        {
            let mut buf = [0.; 3];
            accumulate_edges(&path, |p| p, row, 1, 3, &mut buf);
            let mut winding = 0.0f32;
            for (delta, fraction) in buf.into_iter().zip(expected) {
                winding += delta;
                assert_eq!(winding.abs() / SAMPLES as f32, fraction);
            }
        }
    }
}

#[cfg(test)]
mod spline_tests {
    use super::*;

    #[test]
    fn open_spline_stops_at_the_last_sample() {
        let mut sdf = MultiPartSdfCompositor::new(4, 4);
        let controls = [(1.25, 0.), (1.25, 2.), (1.25, 4.)];
        let mut pixels = [[0.; 4]; 4];
        sdf.integrate_spline(
            controls.into_iter(),
            (0, 0, 4, 4),
            false,
            |x, y, coverage| {
                pixels[y][x] = coverage;
            },
        );
        // The samples go from y = 1 through y = 2 + 2/3.
        assert_eq!(pixels[0], [0.; 4]);
        assert_eq!(pixels[1], [0., 0.75, 1., 1.]);
        for (&actual, expected) in pixels[2].iter().zip([0., 0.5, 2. / 3., 2. / 3.]) {
            assert!((actual - expected).abs() < 1e-6);
        }
        assert_eq!(pixels[3], [0.; 4]);
    }

    #[test]
    fn six_chord_quadratic_preserves_fractional_area() {
        let mut sdf = MultiPartSdfCompositor::new(4, 4);
        // x(t) = 1 + t² / 2, y(t) = 1/4 + 3t / 2. Each chord
        // spans 1/4 of a row. Integrate the five trapezoids up to t=5/6.
        let controls = [(1., -0.5), (1., 1.), (2., 2.5)];
        let mut out = [[0.; 2]; 2];
        sdf.integrate_spline(controls.into_iter(), (1, 0, 3, 2), false, |x, y, c| {
            out[y][x - 1] = c;
        });
        assert!((out[0][0] - 413. / 576.).abs() < 1e-6);
        assert!((out[1][0] - 37. / 96.).abs() < 1e-6);
        assert!((out[0][1] - 0.75).abs() < 1e-6);
        assert!((out[1][1] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn closed_spline_clips_long_edges_and_preserves_winding_across_tiles() {
        // Repeated corners give a triangle with hypotenuse x + 2y = 40.
        let controls = [(0., 0.), (40., 0.), (0., 20.)];
        let pts = controls.into_iter().flat_map(|p| [p, p]);
        let mut sdf = MultiPartSdfCompositor::new(4, 4);
        for (x0, y0, x1, y1) in [(0, 0, 44, 22), (5, 3, 12, 19)] {
            for reverse in [false, true] {
                let mut count = 0;
                let mut check = |x: usize, y: usize, coverage: f32| {
                    let k = (40. - x as f64 - 2. * y as f64).clamp(0., 3.);
                    let expected = [0., 0.25, 0.75, 1.][k as usize];
                    assert!((coverage - expected).abs() < 1e-6, "at ({x}, {y})");
                    assert_eq!(count, (y - y0) * (x1 - x0) + x - x0);
                    count += 1;
                };
                let bounds = (x0, y0, x1, y1);
                if reverse {
                    sdf.integrate_spline(pts.clone().rev(), bounds, true, &mut check);
                } else {
                    sdf.integrate_spline(pts.clone(), bounds, true, &mut check);
                }
                assert_eq!(count, (y1 - y0) * (x1 - x0));
            }
        }
    }
}
