//! Shared surface projection for patterned coats. Evaluate markings on the exposed surface, in the same
//! pass as the solid fur. No extra textures, outline masks or path allocations.

mod piebald;

use super::{parse_hex_color, ProjectedPoint, ProjectedRig, RenderPetOptions, Vec3};
use crate::sdf::{
    MultiPartSdfCompositor, PART_BODY, PART_EAR_L, PART_EAR_R, PART_SKULL, PART_TAIL,
};
use tiny_skia::{Color, Mask, Pixmap, Transform};

type Rgb = [u8; 3];
type Axis = [f64; 3];

fn dot(a: Axis, b: Axis) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(v: Axis) -> Axis {
    let length = dot(v, v).sqrt().max(1e-6);
    v.map(|x| x / length)
}

fn offset(p: ProjectedPoint, q: ProjectedPoint) -> Axis {
    [p.sx - q.sx, p.sy - q.sy, p.depth - q.depth]
}

fn cross(u: Axis, v: Axis) -> Axis {
    [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ]
}

// Orthographic projection of three ellipsoid radii gives a 2x3 matrix.
// Its right inverse maps a screen point to a chord of the unit sphere.
// The positive root along the null vector is always on the visible side.
struct Surface {
    dx: Axis,
    dy: Axis,
    toward_camera: Axis,
}

impl Surface {
    fn new(axes: [Axis; 3]) -> Self {
        let u = axes.map(|p| p[0]);
        let v = axes.map(|p| p[1]);
        let (uu, uv, vv) = (dot(u, u), dot(u, v), dot(v, v));
        let det = (uu * vv - uv * uv).max(1e-6);
        Self {
            dx: std::array::from_fn(|i| (vv * u[i] - uv * v[i]) / det),
            dy: std::array::from_fn(|i| (uu * v[i] - uv * u[i]) / det),
            toward_camera: unit(cross(u, v)),
        }
    }

    fn surface(&self, dx: f64, dy: f64) -> Axis {
        let p = std::array::from_fn(|i| self.dx[i] * dx + self.dy[i] * dy);
        let z = (1. - dot(p, p)).max(0.).sqrt();
        std::array::from_fn(|i| p[i] + z * self.toward_camera[i])
    }
}

pub(super) struct Coat<'a> {
    rig: &'a ProjectedRig,
    sdf: &'a MultiPartSdfCompositor,
    tf: Transform,
    head: Surface,
    body: Surface,
    trunk_axes: [Axis; 3],
    stripe: Rgb,
    light: Rgb,
    nose: Rgb,
    ear: Rgb,
}

impl<'a> Coat<'a> {
    pub(super) fn new(
        rig: &'a ProjectedRig,
        sdf: &'a MultiPartSdfCompositor,
        opts: &RenderPetOptions<'_>,
        tf: Transform,
        color: Color,
    ) -> Self {
        let p = opts.species.proportions;
        let head = Surface::new(
            [
                rig.project_head_local(p.head_radius_x, 0., 0.).pt,
                rig.project_head_local(0., p.head_radius_y, 0.).pt,
                rig.project_head_local(0., 0., p.head_radius_z + 0.17 * opts.pose.tumble_recovery)
                    .pt,
            ]
            .map(|p| offset(p, rig.head)),
        );
        let axis = offset(rig.chest, rig.hip);
        let along = unit(axis);
        let s = opts.pose.spine;
        let top = rig.project_local(Vec3::new(s.x, s.y + 1., s.z));
        let v = offset(top, rig.spine);
        let up = unit(std::array::from_fn(|i| v[i] - along[i] * dot(v, along)));
        let radius = p.hip_radius + 1.4 * opts.pose.ball_curl;
        let axes = [
            cross(up, along).map(|v| v * radius),
            up.map(|v| v * radius),
            along.map(|v| v * (radius + dot(axis, axis).sqrt() * 0.5)),
        ];
        let body = Surface::new(axes);
        let trunk_axes = axes.map(|axis| axis.map(|v| v / dot(axis, axis).max(1e-6)));
        // Use the catalog shade for the stock coat. Keep custom coats tonal,
        // lifting the bands instead of darkening near-black fur.
        let rgb = |c: Color| {
            let b = c.to_color_u8();
            [b.red(), b.green(), b.blue()]
        };
        let base = rgb(color);
        let stripe = if base == rgb(parse_hex_color(opts.species.primary_color, None)) {
            rgb(parse_hex_color(opts.species.rim_shade_color, None))
        } else if base.iter().all(|&c| c < 85) {
            base.map(|c| c + 50)
        } else {
            base.map(|c| (c as f32 * 0.65) as u8)
        };
        let premul = |c: Rgb| c.map(|v| (v as f32 * color.alpha()).round() as u8);
        let piebald = opts.species.coat == paw_core::species::CoatPattern::Piebald;
        Self {
            rig,
            sdf,
            tf,
            head,
            body,
            trunk_axes,
            stripe: premul(stripe),
            light: premul(if piebald {
                [238, 239, 242]
            } else {
                [255, 230, 180]
            }),
            nose: premul(if piebald {
                [207, 108, 124]
            } else {
                [112, 54, 38]
            }),
            ear: premul(if piebald {
                [233, 152, 157]
            } else {
                [252, 181, 139]
            }),
        }
    }

    // Signed distance in rig units, positive inside the marking.
    fn ink(&self, base: Rgb, pigment: Rgb, distance: f64) -> Rgb {
        let a = 0.5 + distance * self.tf.sx as f64;
        if a <= 0. {
            base
        } else if a >= 1. {
            pigment
        } else {
            std::array::from_fn(|i| {
                (base[i] as f64 + (pigment[i] as f64 - base[i] as f64) * a).round() as u8
            })
        }
    }

    fn face(&self, base: Rgb, dx: f64, dy: f64) -> Rgb {
        let [x, y, z] = self.head.surface(dx, dy);
        let x = x.abs();
        // Three tapered strokes sweep over the crown, spreading at the nape.
        let center = (0.20 * (y - 0.25)).min(0.126) - x;
        let outer = (0.20 * (y - 0.43)).min(0.105) - (x - 0.34 + 0.08 * z).abs();
        let brow = center.max(outer);
        // Mirrored cheek flicks meet the ears but stop short of the eyes.
        let cheek = (0.115 - 0.38 * z.powi(2) - (y + 0.025 + 0.12 * z).abs())
            .max(0.098 - 0.46 * z.powi(2) - (y + 0.30 + 0.06 * z).abs())
            .min(x - 0.72);
        let coat = self.ink(base, self.stripe, 9. * brow.max(cheek));
        if z < 0.55 {
            return coat;
        }
        // Paired cream whisker pads and a small inverted chestnut nose.
        let muzzle = 0.285 - ((x - 0.135).powi(2) + (y + 0.52).powi(2)).sqrt();
        let cream = self.ink(coat, self.light, 8.5 * muzzle);
        let nose = (-0.235 - y).min(0.37 + y - 1.18 * x);
        self.ink(cream, self.nose, 9. * nose)
    }

    fn torso(&self, base: Rgb, point: ProjectedPoint) -> Rgb {
        let [_, height, length] = self
            .body
            .surface(point.sx - self.rig.spine.sx, point.sy - self.rig.spine.sy);
        let z = 16. * length;
        let y = 8. * height;
        // Hook the tips slightly back toward the haunches.
        let tip = (7.5 - y).max(0.);
        let center = 0.16 * (y + 2.).min(9.) - (z + 0.021 * tip * tip).abs();
        let sides = 0.19 * (y + 0.3).min(6.) - ((z + 0.13 * tip).abs() - 5.3).abs();
        self.ink(base, self.stripe, center.max(sides))
    }

    fn ear(
        &self,
        base: Rgb,
        point: ProjectedPoint,
        root: ProjectedPoint,
        tip: ProjectedPoint,
    ) -> Rgb {
        let facing = (self.head.toward_camera[2] - 0.20) * 1.25;
        if facing <= 0. {
            return base;
        }
        let dx = tip.sx - root.sx;
        let dy = tip.sy - root.sy;
        let length = dx.hypot(dy).max(0.1);
        let x = point.sx - root.sx;
        let y = point.sy - root.sy;
        let offset = (x * dy - y * dx).abs() / length;
        let along = (x * dx + y * dy) / length;
        let sides = (0.83 * length - along) * 0.37 * facing - offset;
        let bottom = along - 0.27 * length - 0.26 * offset * offset;
        self.ink(base, self.ear, sides.min(bottom).min((facing - 0.12) * 4.))
    }

    fn tail_fraction(&self, point: ProjectedPoint) -> f64 {
        // Closest point on the posed 3D chain, including depth at self-crossings.
        let mut best = f64::INFINITY;
        let mut t = 0.;
        for (i, segment) in self.rig.tail.windows(2).enumerate() {
            let v = offset(segment[1], segment[0]);
            let p = offset(point, segment[0]);
            let u = (dot(v, p) / dot(v, v).max(1e-6)).clamp(0., 1.);
            let d = std::array::from_fn(|j| p[j] - u * v[j]);
            let dist = dot(d, d);
            if dist < best {
                best = dist;
                t = i as f64 + u;
            }
        }
        t / (self.rig.tail.len() - 1) as f64
    }

    fn tail(&self, base: Rgb, point: ProjectedPoint) -> Rgb {
        let t = self.tail_fraction(point);
        let ring = (0.054 - (t - 0.37).abs())
            .max(0.050 - (t - 0.58).abs())
            .max(0.044 - (t - 0.765).abs());
        self.ink(base, self.stripe, 26. * ring.max(t - 0.915))
    }

    pub(super) fn sample_tabby(&self, x: usize, y: usize, base: Rgb) -> Rgb {
        let x = (x as f64 + 0.5 - self.tf.tx as f64) / self.tf.sx as f64;
        let y = (y as f64 + 0.5 - self.tf.ty as f64) / self.tf.sy as f64;
        let Some((part, depth)) = self.sdf.fur_surface(x, y) else {
            return base;
        };
        let point = ProjectedPoint {
            sx: x,
            sy: y,
            depth,
        };
        match part {
            PART_SKULL => self.face(base, x - self.rig.head.sx, y - self.rig.head.sy),
            PART_BODY => self.torso(base, point),
            PART_TAIL => self.tail(base, point),
            PART_EAR_L => self.ear(base, point, self.rig.ear_l_base, self.rig.ear_l_tip),
            PART_EAR_R => self.ear(base, point, self.rig.ear_r_base, self.rig.ear_r_tip),
            _ => base,
        }
    }
}

/// Fill the inside of the existing eye ring in a single, bounded pass. Using
/// its projected axes avoids two temporary raster paths per eye. The highlight
/// contracts with the eyelid and stays clear of the curved ring.
pub(super) fn pupil(
    pix: &mut Pixmap,
    tf: Transform,
    mask: &Mask,
    (cx, cy): (f32, f32),
    (rx, ry): (f32, f32),
    tilt: f32,
) {
    let (cx, cy) = (cx * tf.sx + tf.tx, cy * tf.sy + tf.ty);
    let (rx, ry) = (rx * tf.sx, ry * tf.sy);
    let radius = rx.max(ry) + 1.;
    let (width, height) = (pix.width() as usize, pix.height() as usize);
    let (sn, cs) = tilt.sin_cos();
    let pixels = pix.data_mut();
    for y in (cy - radius) as usize..height.min((cy + radius) as usize) {
        for x in (cx - radius) as usize..width.min((cx + radius) as usize) {
            let i = y * width + x;
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let u = (dx * cs + dy * sn) / rx;
            let v = (dy * cs - dx * sn) / ry;
            let opacity = (0.5 + (1. - u * u - v * v) * 0.5 * rx.min(ry)).clamp(0., 1.)
                * (mask.data()[i] as f32 / 255.);
            if opacity <= 0. {
                continue;
            }
            let glint = (0.5
                + (0.27 - ((u + 0.24).powi(2) + (v + 0.28).powi(2)).sqrt()) * rx.min(ry))
            .clamp(0., 1.);
            let pixel = &mut pixels[i * 4..i * 4 + 4];
            for (channel, dark) in pixel.iter_mut().zip([37., 32., 28., 255.]) {
                let src = dark + glint * (255. - dark);
                *channel = (*channel as f32 * (1. - opacity) + src * opacity).round() as u8;
            }
        }
    }
}
