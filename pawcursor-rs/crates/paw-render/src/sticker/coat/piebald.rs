//! The dark patches live on the head and trunk, never on the screen.
//! White paws and the tail switch depth independently of both surfaces.
use super::*;
use crate::sdf::{FurLayer, PART_LEG_BL, PART_LEG_BR};

// Soft union of two positive-inside fields. Rounding the joins keeps the
// lobes continuous across a profile turn without a texture seam at the back.
fn join(a: f64, b: f64, radius: f64) -> f64 {
    a.max(b) + (radius - (a - b).abs()).max(0.).powi(2) / (4. * radius)
}

fn oval(u: f64, v: f64, width: f64, height: f64) -> f64 {
    (1. - ((u / width).powi(2) + (v / height).powi(2)).sqrt()) * width.min(height)
}

fn cap([x, y, z]: Axis) -> f64 {
    // A white blaze cuts into the brow. Only one eye wears a full patch.
    let blaze = x - 0.14 * z;
    let crown = y - 0.85 + 0.56 * (blaze * blaze + 0.026).sqrt() + 0.05 * x;
    let nape = (-z - 0.24 + 0.12 * x).min(y + 0.15 - 0.19 * x);
    let mask = oval(x + 0.54 + 0.11 * y, y - 0.15, 0.40, 0.55);
    let cheek = oval(x + 0.78, y + 0.03, 0.29, 0.38);
    let temple = oval(x - 0.89, y - 0.41 + 0.14 * z, 0.24, 0.40);
    let sides = join(mask, cheek, 0.17).max(temple).min(z + 0.45);
    join(join(crown, nape, 0.28), sides, 0.22)
}

fn saddle([x, y, z]: Axis) -> f64 {
    // A single saddle wraps over the spine. Signed lateral offsets give
    // each flank a different lower edge. Keep the bib and abdomen white.
    let withers = oval(z - 0.26 + 0.14 * x, y - 0.73, 0.33, 0.65);
    let flank = oval(z - 0.12 + 0.10 * y, y - 0.13 + 0.20 * x, 0.22, 0.46);
    let rump = (-z - 0.60 + 0.17 * y + 0.07 * x).min(y + 0.37 + 0.07 * x);
    let hip = oval(z + 0.53, y - 0.06 + 0.12 * x, 0.28, 0.47);
    join(withers, flank, 0.15).max(join(rump, hip, 0.19))
}

impl Coat<'_> {
    fn patch(&self, base: Rgb, x: f64, y: f64, layer: FurLayer) -> Rgb {
        let point = ProjectedPoint {
            sx: x,
            sy: y,
            depth: layer.depth as f64,
        };
        match layer.part {
            PART_SKULL => {
                let p = self
                    .head
                    .surface(x - self.rig.head.sx, y - self.rig.head.sy);
                let fur = self.ink(self.light, base, 9. * cap(p));
                let [x, y, z] = p;
                let nose = (-0.235 - y).min(0.37 + y - 1.18 * x.abs()).min(z - 0.62);
                self.ink(fur, self.nose, 9. * nose)
            }
            PART_BODY | PART_LEG_BL | PART_LEG_BR => {
                let delta = offset(point, self.rig.spine);
                let p = self.trunk_axes.map(|axis| dot(axis, delta));
                // Let the rump marking cross the hip joint, but never
                // project it onto a raised foot crossing the belly.
                let mut distance = 9. * saddle(p);
                if layer.part != PART_BODY {
                    let leg = if layer.part == PART_LEG_BL {
                        self.rig.leg_bl
                    } else {
                        self.rig.leg_br
                    };
                    let hip = offset(point, leg.hip);
                    let paw = offset(point, leg.paw);
                    let near_hip = 5.1 - dot(hip, hip).sqrt();
                    let above_ankle = dot(paw, paw).sqrt() - 5.0;
                    distance = distance.min(near_hip).min(above_ankle);
                }
                self.ink(self.light, base, distance)
            }
            PART_TAIL => self.ink(base, self.light, 26. * (self.tail_fraction(point) - 0.84)),
            PART_EAR_L => self.ear(base, point, self.rig.ear_l_base, self.rig.ear_l_tip),
            PART_EAR_R => self.ear(base, point, self.rig.ear_r_base, self.rig.ear_r_tip),
            _ => self.light,
        }
    }

    pub(in super::super) fn sample_piebald(&self, x: usize, y: usize, base: Rgb) -> Rgb {
        let x = (x as f64 + 0.5 - self.tf.tx as f64) / self.tf.sx as f64;
        let y = (y as f64 + 0.5 - self.tf.ty as f64) / self.tf.sy as f64;
        let Some((front, behind)) = self.sdf.fur_layers(x, y, self.tf.sx) else {
            return self.light;
        };
        let top = self.patch(base, x, y, front);
        let Some(back) = behind else {
            return top;
        };
        let overlap = (-front.dist).min(front.depth - back.depth);
        if overlap * self.tf.sx >= 0.5 {
            return top;
        }
        self.ink(self.patch(base, x, y, back), top, overlap as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdf::PART_LEG_FL;

    #[test]
    fn crossing_paw_orders_by_depth_and_only_blends_at_contact() {
        let mut sdf = MultiPartSdfCompositor::new(96, 96);
        for (z, front, back) in [
            (12., PART_LEG_FL, PART_SKULL),
            (-12., PART_SKULL, PART_LEG_FL),
        ] {
            sdf.begin(0., 0., 1.);
            sdf.add_ellipse(PART_SKULL, 0., 0., 0., 9., 9., 9., 0., 0.);
            sdf.add_ellipse(PART_LEG_FL, 0., 0., z, 3., 3., 3., 0., 0.);
            let (a, b) = sdf.fur_layers(0., 0., 4.).unwrap();
            assert_eq!((a.part, b.unwrap().part), (front, back));
            // Inside the half-pixel band there are two samples. Beyond it
            // even a higher depth in the paw's rim must not cover the face.
            let (a, b) = sdf.fur_layers(3.05, 0., 4.).unwrap();
            assert_eq!((a.part, b.unwrap().part), (front, back));
            let (a, b) = sdf.fur_layers(3.2, 0., 4.).unwrap();
            assert_eq!(a.part, PART_SKULL);
            assert!(b.is_none());
        }
    }
}
