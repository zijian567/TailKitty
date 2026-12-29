//! Shape the raised tail and the surrounding sticker in model coordinates.
use super::{smoothstep, ContourPool, MultiPartSdfCompositor, ProjectedRig};

mod upright;

/// Interpolate the short and tall projections by apparent tail length.
struct TailProjection(f64);

impl TailProjection {
    fn new(height: f64) -> Self {
        Self(smoothstep(20.5, 24., height))
    }

    fn project(&self, short: f64, tall: f64) -> f64 {
        short + (tall - short) * self.0
    }

    /// Uniform Catmull-Rom, with zero displacement beyond the support.
    fn sample<const N: usize>(&self, short: &[f64; N], tall: &[f64; N], t: f64) -> f64 {
        let i = t.floor() as isize;
        let at = |j: isize| {
            let k = j as usize;
            if k < N {
                self.project(short[k], tall[k])
            } else {
                0.
            }
        };
        let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        let f = t - i as f64;
        b + 0.5 * f * (c - a + f * (2. * a - 5. * b + 4. * c - d + f * (3. * (b - c) + d - a)))
    }
}

impl MultiPartSdfCompositor {
    /// The wider paper iso-contour rounds the narrow tip and bridges
    /// the gap above the haunch. Keep it independent from the fur path.
    pub(crate) fn shape_tail_paper(&self, rig: &ProjectedRig, paper: &mut ContourPool) {
        let profile = smoothstep(0.45, 0.75, self.leg_overlap);
        if profile == 0. {
            return;
        }
        let root = rig.tail[0];
        let tip = rig.tail[rig.tail.len() - 1];
        let rise = root.sy - tip.sy;
        if rise <= 0. {
            return;
        }
        let outward = tip.sx.signum();
        let foreshortening = 1. - smoothstep(20., 24., rise);
        // At rest, account for the different projected lengths of the
        // two sides of the bend. Sample the paper along the same joint
        // spacing as the fur, blending short and tall projections.
        let settled = smoothstep(0.8, 1., self.leg_overlap);
        let projection = TailProjection::new(rise);
        for p in &mut paper.points {
            let radial = (p.x - root.sx) * outward;
            let dy = p.y - tip.sy;
            let v = dy / rise;
            if !(-6.0..10.).contains(&radial) || !(-0.16..1.07).contains(&v) {
                continue;
            }

            let weight = profile
                * smoothstep(-0.16, -0.11, v)
                * smoothstep(-6., -5.2, radial)
                * (1. - smoothstep(9., 10., radial));

            // Taper the two edges separately. The short projection
            // leaves more paper on the inside of the bend.
            let outside = smoothstep(4., 6.5, radial);
            let bend = smoothstep(-0.04, 0.08, v);
            let shaft = bend * (1. - smoothstep(0.13, 0.49, v));
            let base = smoothstep(0.66, 0.95, v) * (1. - smoothstep(1., 1.07, v));
            let lean = 0.09 * (1. - bend) * (1. - foreshortening);
            let middle = smoothstep(0.19, 0.46, v) * (1. - smoothstep(0.46, 0.67, v));
            let outer = (0.16 + 0.02 * foreshortening) * shaft
                + 0.1 * base
                + (0.015 + 0.03 * foreshortening) * middle
                - lean;
            let inner = (0.125
                + 0.035 * foreshortening
                + 0.06 * (1. - smoothstep(0., 0.07, (v - 0.11).abs()))
                - 0.085 * smoothstep(0.45, 0.62, v))
                * smoothstep(-1.9, 1.4, radial)
                * (1. - smoothstep(0.73, 0.85, v));
            p.x += outward * weight * (inner * (1. - outside) - outer * outside);

            // Roll off the cap and open the saddle without shifting the hip.
            let cap = 1. - smoothstep(-2., 0.6, dy);
            let hip = smoothstep(1.1, 2.4, -radial) * (1. - smoothstep(1.8, 5.2, -radial));
            let saddle = (1. - smoothstep(0., 1.89, (radial + 0.73).abs()) + 0.12 * hip)
                * smoothstep(0.57, 0.66, v)
                * (1. - smoothstep(0.75, 0.83, v));
            let crown = (0.17 - 0.05 * (p.x - tip.sx) * outward).clamp(0., 0.19);
            p.y += weight * (cap * crown + 0.61 * saddle);

            if settled == 0. {
                continue;
            }
            let t = 1. + v * (rig.tail.len() - 1) as f64;
            let outer_bias = projection.sample(
                &[
                    0., -0.009, -0.026, 0.014, -0.003, 0.024, -0.007, 0.013, -0.002, -0.019,
                    -0.035, 0.002, -0.034,
                ],
                &[
                    0., 0.002, 0.008, -0.012, 0.001, 0., -0.013, -0.024, 0.011, -0.012, 0., 0.004,
                    0.,
                ],
                t,
            );
            let inner_bias = projection.sample(
                &[
                    0.051, -0.055, -0.005, 0.008, 0.016, 0.014, -0.002, -0.028, 0.008, -0.004, 0.,
                ],
                &[
                    0.035, -0.013, 0., -0.011, -0.018, 0.009, -0.001, 0., 0.009, 0., -0.012,
                ],
                t,
            );
            let root_bias = projection.sample(
                &[-0.061, 0.135, 0.014, 0.035, -0.038, 0.102, -0.099, -0.003],
                &[0.015, -0.067, 0.004, 0., -0.047, 0.104, -0.043, -0.002],
                2. - 1.25 * radial,
            );
            let cap_bias = projection.sample(
                &[0.112, -0.031, 0.021, 0.022, -0.012],
                &[0.097, -0.02, -0.022, 0.027, 0.021],
                2. + (p.x - tip.sx) * outward,
            );
            let root_blend = smoothstep(0.50, 0.63, v) * (1. - smoothstep(0.76, 0.88, v));
            let outside_lift = projection.sample(&[0.], &[0.006], 6. * v - 4.0);
            let inside_lift = projection.sample(&[-0.001], &[0.], 6. * v - 4.0);
            let turn = projection.sample(
                &[0., -0.089, 0.027, 0., -0.011],
                &[0., 0., 0., 0., 0.],
                2. - 2. * radial,
            );
            p.x += weight
                * settled
                * outward
                * (outside * outer_bias + (1. - outside) * inner_bias + root_blend * turn);
            p.y += weight
                * settled
                * (root_blend * root_bias
                    + cap * cap_bias
                    + outside * outside_lift
                    + (1. - outside) * inside_lift);
        }
    }

    /// Finish the upright tail after contour smoothing. Keep the two sides
    /// of the bend independent so the outside can bow without filling the
    /// narrow gap between the tail and the haunch.
    pub(crate) fn shape_recovering_tail(&self, rig: &ProjectedRig, fur: &mut ContourPool) {
        let profile = smoothstep(0.68, 1., self.leg_overlap);
        if profile == 0. {
            return;
        }
        let last = rig.tail.len() - 1;
        let root = rig.tail[0];
        let tip = rig.tail[last];
        let height = root.sy - tip.sy;
        if height <= 0. {
            return;
        }
        let projection = TailProjection::new(height);
        let outward = tip.sx.signum();
        for pt in &mut fur.points {
            let v = (pt.y - tip.sy) / height;
            let radial = (pt.x - root.sx) * outward;
            if (0.0..1.04).contains(&v) && (-8.0..10.).contains(&radial) {
                let t = v * last as f64;
                let i = (t as usize).min(last - 1);
                let a = rig.tail[last - i].sx;
                let b = rig.tail[last - i - 1].sx;
                let axis = a + (b - a) * (t - i as f64);
                let side = (pt.x - axis) * outward;
                let w = profile * smoothstep(0., 0.09, v) * (1. - smoothstep(0.94, 1.04, v));
                let shaft = 1. - smoothstep(2.4, 4., side.abs());
                // Sample both sides at half-joint spacing. The tight bends
                // near the cap and hip fall between the projected joints.
                let bend = if side > 0. {
                    projection.sample(
                        &[
                            -0.01, -0.027, -0.042, -0.014, -0.065, -0.06, -0.059, -0.068, -0.022,
                            0.022, 0.022, 0.04, 0.04, 0.035, 0.007, 0.023, 0.035, 0.004, -0.042,
                            0.005, -0.034, -0.036, -0.073, -0.034, -0.03,
                        ],
                        &[
                            0.006, 0.02, 0.021, 0.01, -0.015, -0.025, -0.02, -0.045, -0.014, 0.026,
                            0.071, 0.058, 0.05, 0.051, 0.062, 0.032, 0.032, 0.034, 0.012, -0.019,
                            -0.022, -0.024, -0.02, -0.044, -0.054,
                        ],
                        2. * t,
                    )
                } else {
                    projection.sample(
                        &[
                            0., 0.059, 0.05, 0.04, 0.02, 0.002, 0.026, 0.034, 0.05, 0.081, 0.101,
                            0.068, 0.05, 0.033, 0.027, -0.055, -0.055, -0.108, -0.177, 0.07, 0.183,
                            0.1, 0., 0., 0.,
                        ],
                        &[
                            -0.032, -0.018, 0.03, -0.027, -0.049, -0.027, -0.036, -0.034, 0.004,
                            0.015, 0.05, 0.066, 0.054, 0.023, 0., 0.003, -0.049, -0.161, -0.308,
                            -0.259, -0.022, -0.062, 0., 0., 0.,
                        ],
                        2. * t,
                    )
                };
                pt.x += outward * w * shaft * bend;
                let join = smoothstep(0.67, 0.75, v)
                    * (1. - smoothstep(0.9, 1., v))
                    * (1. - smoothstep(1., 2., side));
                // At the saddle the contour runs across the hip. Adjust
                // its depth and the spacing on either side of the turn.
                let across = 3. - radial * 1.5;
                let delta = across - 4.;
                let pinch = 1. - smoothstep(0., 2.25, delta.abs());
                let lateral = projection.project(-0.14, 0.089) * delta
                    + projection.project(-0.132, -0.045)
                    + projection.project(0.116, -0.079) * delta.abs();
                pt.x += profile * join * outward * pinch * lateral;
                pt.y += profile
                    * join
                    * projection.sample(
                        &[
                            -0.117, 0.106, -0.017, 0.01, 0.099, 0.033, 0.07, -0.047, -0.012, -0.081,
                        ],
                        &[
                            0.305, 0.269, 0.215, 0.185, 0.059, 0.145, 0.069, -0.029, -0.015, -0.08,
                        ],
                        across,
                    );
            }

            // The cap spans only about two grid cells.
            let x = (pt.x - tip.sx) * outward;
            let y = pt.y - tip.sy;
            if x * x + y * y > 9. {
                continue;
            }
            // Broaden the crown along the tilt of the last joint. Blend
            // into the unmodified shaft within one tail diameter.
            let w = profile * (1. - smoothstep(0., 1.5, y));
            pt.x += outward
                * w
                * (projection.project(0.034, 0.064) * x + projection.project(-0.136, -0.163)
                    - projection.project(0.291, 0.213) * y);
            pt.y -= w
                * (0.177
                    + projection.project(0.804, 0.82) * y
                    + projection.project(0.152, 0.275) * x);
        }
    }
}
