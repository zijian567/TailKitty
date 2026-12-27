//! 3D quadruped skeletal math, 2-bone IK, Quintic C2 pose blending, and isometric 22° projection
//! matching `src/engine/rig3d.ts` in full `f64` precision.

use crate::types::TAU;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;
use std::sync::Arc;

pub const TAIL_SEGMENTS: usize = 12;
pub const TAIL_POINTS: usize = TAIL_SEGMENTS + 1;

const CAMERA_PITCH: f64 = (22.0 * PI) / 180.0;

#[inline]
pub fn cos_pitch() -> f64 {
    CAMERA_PITCH.cos()
}

#[inline]
pub fn sin_pitch() -> f64 {
    CAMERA_PITCH.sin()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    #[inline]
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ProjectedPoint {
    pub sx: f64,
    pub sy: f64,
    pub depth: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ProjectedNormal {
    pub depth: f64,
    pub sx: f64,
    pub sy: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ProjectedHeadPoint {
    pub pt: ProjectedPoint,
    pub normal_depth: f64,
    pub normal_screen_x: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct LimbChain3D {
    pub hip: Vec3,
    pub knee: Vec3,
    pub paw: Vec3,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ProjectedLimb {
    pub hip: ProjectedPoint,
    pub knee: ProjectedPoint,
    pub paw: ProjectedPoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EyeExpression {
    Open,
    Blink,
    Happy,
    Sleep,
    Dizzy,
}

impl EyeExpression {
    pub fn as_str(self) -> &'static str {
        match self {
            EyeExpression::Open => "open",
            EyeExpression::Blink => "blink",
            EyeExpression::Happy => "happy",
            EyeExpression::Sleep => "sleep",
            EyeExpression::Dizzy => "dizzy",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PawSide {
    Left,
    Right,
    Both,
}

impl PawSide {
    pub fn as_str(self) -> &'static str {
        match self {
            PawSide::Left => "left",
            PawSide::Right => "right",
            PawSide::Both => "both",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PawImpactVfx {
    pub side: PawSide,
    pub progress: f64,
    pub world_hit: Option<(f64, f64)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpeechBubbleVfx {
    pub progress: f64,
    pub loud: bool,
    pub custom_text: Option<Arc<str>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PoseVfx {
    pub paw_impact: Option<PawImpactVfx>,
    pub dizzy_stars: Option<f64>,
    pub purr_hearts: Option<f64>,
    pub sleep_zzz: Option<f64>,
    pub speech_bubble: Option<SpeechBubbleVfx>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroundedFlags {
    pub fl: bool,
    pub fr: bool,
    pub bl: bool,
    pub br: bool,
}

impl Default for GroundedFlags {
    fn default() -> Self {
        Self { fl: true, fr: true, bl: true, br: true }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RigPose3D {
    pub hip: Vec3,
    pub spine: Vec3,
    pub chest: Vec3,
    pub neck: Vec3,
    pub head: Vec3,
    pub head_pitch: f64,
    pub head_yaw: f64,
    pub head_roll: f64,
    pub gaze_x: f64,
    pub gaze_y: f64,
    pub ear_l_base: Vec3,
    pub ear_l_tip: Vec3,
    pub ear_r_base: Vec3,
    pub ear_r_tip: Vec3,
    pub tail: [Vec3; TAIL_POINTS],
    pub leg_fl: LimbChain3D,
    pub leg_fr: LimbChain3D,
    pub leg_bl: LimbChain3D,
    pub leg_br: LimbChain3D,
    pub grounded: GroundedFlags,
    pub eye_state: EyeExpression,
    pub eye_open: f64,
    pub eye_happy: f64,
    pub eye_dizzy: f64,
    pub eye_squint: f64,
    pub pupil_scale: f64,
    pub dizzy_phase: f64,
    pub mouth_open: f64,
    pub ball_curl: f64,
    pub roll_pitch: f64,
    pub belly_up: f64,
    pub spin_yaw_offset: f64,
    pub jump_elevation: f64,
    pub squash_y: f64,
    pub spinner_alpha: f64,
    pub spinner_phase: f64,
    pub vfx: PoseVfx,
}

#[derive(Debug, Clone)]
pub struct ProjectedRig {
    pub hip: ProjectedPoint,
    pub spine: ProjectedPoint,
    pub chest: ProjectedPoint,
    pub neck: ProjectedPoint,
    pub head: ProjectedPoint,
    pub ear_l_base: ProjectedPoint,
    pub ear_l_tip: ProjectedPoint,
    pub ear_r_base: ProjectedPoint,
    pub ear_r_tip: ProjectedPoint,
    pub tail: [ProjectedPoint; TAIL_POINTS],
    pub leg_fl: ProjectedLimb,
    pub leg_fr: ProjectedLimb,
    pub leg_bl: ProjectedLimb,
    pub leg_br: ProjectedLimb,
    // Projection transform parameters for `project_local`, `project_ground`, `project_normal`, `project_head_local`
    cos_a: f64,
    sin_a: f64,
    cos_roll_p: f64,
    sin_roll_p: f64,
    roll_angle: f64,
    belly_up: f64,
    cos_belly: f64,
    sin_belly: f64,
    sy_factor: f64,
    s_xz_factor: f64,
    jump_elevation: f64,
    head_pos: Vec3,
    head_pitch: f64,
    head_yaw: f64,
    head_roll: f64,
    center_x: f64,
    ground_y: f64,
    scale: f64,
}

impl ProjectedRig {
    #[inline]
    fn transform_body_vec(&self, p: Vec3) -> Vec3 {
        let pivot_y = 10.0;
        let mut x = p.x * self.s_xz_factor;
        let mut y = p.y * self.sy_factor - pivot_y;
        let mut z = p.z * self.s_xz_factor;

        if self.belly_up > 0.001 {
            let rx = x * self.cos_belly - y * self.sin_belly;
            let ry = x * self.sin_belly + y * self.cos_belly;
            x = rx;
            y = ry;
        }

        if self.roll_angle.abs() > 0.001 {
            let ry = y * self.cos_roll_p - z * self.sin_roll_p;
            let rz = y * self.sin_roll_p + z * self.cos_roll_p;
            y = ry;
            z = rz;
        }

        Vec3::new(x, y + pivot_y + self.jump_elevation, z)
    }

    #[inline]
    fn project_raw(&self, tp: Vec3) -> ProjectedPoint {
        let cp = cos_pitch();
        let sp = sin_pitch();
        let wx = tp.z * self.cos_a - tp.x * self.sin_a;
        let wz = tp.z * self.sin_a + tp.x * self.cos_a;
        let wy = tp.y;
        ProjectedPoint {
            sx: self.center_x + wx * self.scale,
            sy: self.ground_y + (wz * sp - wy * cp) * self.scale,
            depth: wz * cp + wy * sp,
        }
    }

    #[inline]
    pub fn project_local(&self, p: Vec3) -> ProjectedPoint {
        self.project_raw(self.transform_body_vec(p))
    }

    #[inline]
    pub fn project_ground(&self, p: Vec3) -> ProjectedPoint {
        let tv = self.transform_body_vec(p);
        self.project_raw(Vec3::new(tv.x, 0.0, tv.z))
    }

    pub fn project_normal(&self, n: Vec3) -> ProjectedNormal {
        let mut x = n.x;
        let mut y = n.y;
        let mut z = n.z;
        if self.belly_up > 0.001 {
            let rx = x * self.cos_belly - y * self.sin_belly;
            let ry = x * self.sin_belly + y * self.cos_belly;
            x = rx;
            y = ry;
        }
        if self.roll_angle.abs() > 0.001 {
            let ry = y * self.cos_roll_p - z * self.sin_roll_p;
            let rz = y * self.sin_roll_p + z * self.cos_roll_p;
            y = ry;
            z = rz;
        }
        let len_raw = hypot3(x, y, z);
        let len = if len_raw == 0.0 { 1.0 } else { len_raw };
        let wx = (z / len) * self.cos_a - (x / len) * self.sin_a;
        let wz = (z / len) * self.sin_a + (x / len) * self.cos_a;
        let wy = y / len;
        let cp = cos_pitch();
        let sp = sin_pitch();
        ProjectedNormal {
            depth: wz * cp + wy * sp,
            sx: wx,
            sy: wz * sp - wy * cp,
        }
    }

    pub fn project_head_local(&self, hx: f64, hy: f64, hz: f64) -> ProjectedHeadPoint {
        let rotated = rotate_head_point(
            Vec3::new(hx, hy, hz),
            self.head_pitch,
            self.head_yaw,
            self.head_roll,
        );
        let world_local = Vec3::new(
            self.head_pos.x + rotated.x,
            self.head_pos.y + rotated.y,
            self.head_pos.z + rotated.z,
        );
        let transformed = self.transform_body_vec(world_local);
        let head_center_t = self.transform_body_vec(self.head_pos);
        let nx = transformed.x - head_center_t.x;
        let ny = transformed.y - head_center_t.y;
        let nz = transformed.z - head_center_t.z;
        let len_raw = hypot3(nx, ny, nz);
        let len = if len_raw == 0.0 { 1.0 } else { len_raw };
        let nwx = (nz / len) * self.cos_a - (nx / len) * self.sin_a;
        let nwz = (nz / len) * self.sin_a + (nx / len) * self.cos_a;
        let nwy = ny / len;
        let normal_depth = nwz * cos_pitch() + nwy * sin_pitch();
        ProjectedHeadPoint {
            pt: self.project_raw(transformed),
            normal_depth,
            normal_screen_x: nwx,
        }
    }
}

#[inline]
pub fn hypot3(x: f64, y: f64, z: f64) -> f64 {
    let ax = x.abs();
    let ay = y.abs();
    let az = z.abs();
    let m = ax.max(ay).max(az);
    if !m.is_finite() || m == 0.0 {
        return m;
    }
    let rx = ax / m;
    let ry = ay / m;
    let rz = az / m;
    m * (rx * rx + ry * ry + rz * rz).sqrt()
}

pub fn unproject_screen_to_local(
    sx: f64,
    sy: f64,
    center_x: f64,
    ground_y: f64,
    facing_angle_rad: f64,
    render_scale: f64,
    local_y: f64,
) -> (f64, f64) {
    let inv_scale = 1.0 / render_scale.max(0.3);
    let wx = (sx - center_x) * inv_scale;
    let wz = ((sy - ground_y) * inv_scale + local_y * cos_pitch()) / sin_pitch();
    let cos_a = facing_angle_rad.cos();
    let sin_a = facing_angle_rad.sin();
    (-wx * sin_a + wz * cos_a, wx * cos_a + wz * sin_a)
}

#[inline]
pub fn lerp_vec3(a: Vec3, b: Vec3, t: f64) -> Vec3 {
    Vec3::new(
        a.x + (b.x - a.x) * t,
        a.y + (b.y - a.y) * t,
        a.z + (b.z - a.z) * t,
    )
}

#[inline]
pub fn quintic_blend_factor(u_raw: f64) -> f64 {
    let u = u_raw.clamp(0.0, 1.0);
    u * u * u * (10.0 + u * (-15.0 + 6.0 * u))
}

#[inline]
pub fn eval_quad_bezier_3d(a: Vec3, b: Vec3, c: Vec3, t: f64) -> Vec3 {
    let mt = 1.0 - t;
    Vec3::new(
        mt * mt * a.x + 2.0 * mt * t * b.x + t * t * c.x,
        mt * mt * a.y + 2.0 * mt * t * b.y + t * t * c.y,
        mt * mt * a.z + 2.0 * mt * t * b.z + t * t * c.z,
    )
}

pub fn eval_quad_bezier_tangent_3d(a: Vec3, b: Vec3, c: Vec3, t: f64) -> Vec3 {
    let mt = 1.0 - t;
    let tx = 2.0 * mt * (b.x - a.x) + 2.0 * t * (c.x - b.x);
    let ty = 2.0 * mt * (b.y - a.y) + 2.0 * t * (c.y - b.y);
    let tz = 2.0 * mt * (b.z - a.z) + 2.0 * t * (c.z - b.z);
    let len_raw = hypot3(tx, ty, tz);
    let len = if len_raw == 0.0 { 1.0 } else { len_raw };
    Vec3::new(tx / len, ty / len, tz / len)
}

pub fn solve_two_bone_ik(
    hip: Vec3,
    paw_target: Vec3,
    upper_len: f64,
    lower_len: f64,
    bend_forward_sign: f64,
) -> LimbChain3D {
    let dx = paw_target.x - hip.x;
    let dy = paw_target.y - hip.y;
    let dz = paw_target.z - hip.z;
    let max_reach = ((upper_len + lower_len) * 0.99).max(0.001);
    let min_reach = ((upper_len - lower_len).abs() + 0.35).min(max_reach);
    let raw_d = hypot3(dx, dy, dz);
    let raw_dist = if !raw_d.is_finite() || raw_d == 0.0 { 0.001 } else { raw_d };
    let clamped_dist = raw_dist.clamp(min_reach, max_reach);

    let dir_x = dx / raw_dist;
    let dir_y = dy / raw_dist;
    let dir_z = dz / raw_dist;

    let paw = if raw_dist > max_reach {
        Vec3::new(
            hip.x + dir_x * max_reach,
            hip.y + dir_y * max_reach,
            hip.z + dir_z * max_reach,
        )
    } else {
        paw_target
    };

    let denom = 2.0 * upper_len * clamped_dist;
    let cos_angle = if !denom.is_finite() || denom <= 1e-9 {
        0.0
    } else {
        ((upper_len * upper_len + clamped_dist * clamped_dist - lower_len * lower_len) / denom)
            .clamp(-0.98, 0.98)
    };
    let sin_angle = (1.0 - cos_angle * cos_angle).max(0.0).sqrt();
    let along = upper_len * cos_angle;
    let perp = upper_len * sin_angle;

    let is_front_elbow = bend_forward_sign < 0.0;
    let mut px = hip.x * 0.04;
    let mut py = if is_front_elbow { -0.35 } else { 0.22 };
    let mut pz = bend_forward_sign;
    let dot = px * dir_x + py * dir_y + pz * dir_z;
    px -= dot * dir_x;
    py -= dot * dir_y;
    pz -= dot * dir_z;
    let mut p_len = hypot3(px, py, pz);
    if p_len < 0.01 {
        px = 0.0;
        py = -1.0;
        pz = 0.0;
        p_len = 1.0;
    }

    let knee = Vec3::new(
        hip.x + dir_x * along + (px / p_len) * perp,
        hip.y + dir_y * along + (py / p_len) * perp,
        hip.z + dir_z * along + (pz / p_len) * perp,
    );

    LimbChain3D { hip, knee, paw }
}

fn lerp_angle_shortest(a: f64, b: f64, t: f64) -> f64 {
    let mut diff = (((b - a) % TAU) + TAU) % TAU;
    if diff > PI {
        diff -= TAU;
    }
    a + diff * t
}

pub fn blend_poses(a: &RigPose3D, b: &RigPose3D, u_raw: f64) -> RigPose3D {
    let u_clamped = u_raw.clamp(0.0, 1.0);
    let s = quintic_blend_factor(u_clamped);
    let s_tail = quintic_blend_factor(u_clamped.powf(1.32));
    let lerp_n = |x: f64, y: f64| x + (y - x) * s;

    let mut tail = [Vec3::default(); TAIL_POINTS];
    for i in 0..TAIL_POINTS {
        tail[i] = lerp_vec3(a.tail[i], b.tail[i], s_tail);
    }

    let blend_limb = |la: LimbChain3D, lb: LimbChain3D| LimbChain3D {
        hip: lerp_vec3(la.hip, lb.hip, s),
        knee: lerp_vec3(la.knee, lb.knee, s),
        paw: lerp_vec3(la.paw, lb.paw, s),
    };

    let eye_open = lerp_n(a.eye_open, b.eye_open);
    let eye_happy = lerp_n(a.eye_happy, b.eye_happy);
    let eye_dizzy = lerp_n(a.eye_dizzy, b.eye_dizzy);
    let eye_squint = lerp_n(a.eye_squint, b.eye_squint);
    let pupil_scale = lerp_n(a.pupil_scale, b.pupil_scale);
    let eye_state = if eye_dizzy > 0.45 {
        EyeExpression::Dizzy
    } else if eye_happy > 0.45 {
        EyeExpression::Happy
    } else if eye_open < 0.2 {
        if eye_squint > 0.45 {
            EyeExpression::Sleep
        } else {
            EyeExpression::Blink
        }
    } else {
        EyeExpression::Open
    };

    RigPose3D {
        hip: lerp_vec3(a.hip, b.hip, s),
        spine: lerp_vec3(a.spine, b.spine, s),
        chest: lerp_vec3(a.chest, b.chest, s),
        neck: lerp_vec3(a.neck, b.neck, s),
        head: lerp_vec3(a.head, b.head, s),
        head_pitch: lerp_n(a.head_pitch, b.head_pitch),
        head_yaw: lerp_n(a.head_yaw, b.head_yaw),
        head_roll: lerp_n(a.head_roll, b.head_roll),
        gaze_x: lerp_n(a.gaze_x, b.gaze_x),
        gaze_y: lerp_n(a.gaze_y, b.gaze_y),
        ear_l_base: lerp_vec3(a.ear_l_base, b.ear_l_base, s),
        ear_l_tip: lerp_vec3(a.ear_l_tip, b.ear_l_tip, s),
        ear_r_base: lerp_vec3(a.ear_r_base, b.ear_r_base, s),
        ear_r_tip: lerp_vec3(a.ear_r_tip, b.ear_r_tip, s),
        tail,
        leg_fl: blend_limb(a.leg_fl, b.leg_fl),
        leg_fr: blend_limb(a.leg_fr, b.leg_fr),
        leg_bl: blend_limb(a.leg_bl, b.leg_bl),
        leg_br: blend_limb(a.leg_br, b.leg_br),
        grounded: if s < 0.5 { a.grounded } else { b.grounded },
        eye_state,
        eye_open,
        eye_happy,
        eye_dizzy,
        eye_squint,
        pupil_scale,
        dizzy_phase: lerp_n(a.dizzy_phase, b.dizzy_phase),
        mouth_open: lerp_n(a.mouth_open, b.mouth_open),
        ball_curl: lerp_n(a.ball_curl, b.ball_curl),
        roll_pitch: lerp_angle_shortest(a.roll_pitch, b.roll_pitch, s),
        belly_up: lerp_n(a.belly_up, b.belly_up),
        spin_yaw_offset: lerp_angle_shortest(a.spin_yaw_offset, b.spin_yaw_offset, s),
        jump_elevation: lerp_n(a.jump_elevation, b.jump_elevation),
        squash_y: lerp_n(a.squash_y, b.squash_y),
        spinner_alpha: lerp_n(a.spinner_alpha, b.spinner_alpha),
        spinner_phase: if b.spinner_alpha > a.spinner_alpha { b.spinner_phase } else { a.spinner_phase },
        vfx: if s < 0.35 { a.vfx.clone() } else { b.vfx.clone() },
    }
}

pub fn rotate_head_point(offset: Vec3, head_pitch: f64, head_yaw: f64, head_roll: f64) -> Vec3 {
    let cr = head_roll.cos();
    let sr = head_roll.sin();
    let x1 = offset.x * cr - offset.y * sr;
    let y1 = offset.x * sr + offset.y * cr;
    let z1 = offset.z;

    let cp = head_pitch.cos();
    let sp = head_pitch.sin();
    let x2 = x1;
    let y2 = y1 * cp + z1 * sp;
    let z2 = -y1 * sp + z1 * cp;

    let cy = head_yaw.cos();
    let sy = head_yaw.sin();
    Vec3::new(x2 * cy + z2 * sy, y2, -x2 * sy + z2 * cy)
}

pub fn project_rig_pose(
    pose: &RigPose3D,
    facing_angle_rad: f64,
    center_x: f64,
    ground_y: f64,
    scale: f64,
) -> ProjectedRig {
    let alpha = facing_angle_rad + pose.spin_yaw_offset;
    let cos_a = alpha.cos();
    let sin_a = alpha.sin();

    let roll_angle = pose.roll_pitch;
    let cos_roll_p = roll_angle.cos();
    let sin_roll_p = roll_angle.sin();

    let belly_angle = pose.belly_up * PI * 0.84;
    let cos_belly = belly_angle.cos();
    let sin_belly = belly_angle.sin();

    let sy_factor = if !pose.squash_y.is_finite() || pose.squash_y == 0.0 {
        1.0
    } else {
        pose.squash_y
    };
    let s_xz_factor = 1.0 / sy_factor.max(0.75).sqrt();

    let mut rig = ProjectedRig {
        hip: ProjectedPoint::default(),
        spine: ProjectedPoint::default(),
        chest: ProjectedPoint::default(),
        neck: ProjectedPoint::default(),
        head: ProjectedPoint::default(),
        ear_l_base: ProjectedPoint::default(),
        ear_l_tip: ProjectedPoint::default(),
        ear_r_base: ProjectedPoint::default(),
        ear_r_tip: ProjectedPoint::default(),
        tail: [ProjectedPoint::default(); TAIL_POINTS],
        leg_fl: ProjectedLimb::default(),
        leg_fr: ProjectedLimb::default(),
        leg_bl: ProjectedLimb::default(),
        leg_br: ProjectedLimb::default(),
        cos_a,
        sin_a,
        cos_roll_p,
        sin_roll_p,
        roll_angle,
        belly_up: pose.belly_up,
        cos_belly,
        sin_belly,
        sy_factor,
        s_xz_factor,
        jump_elevation: pose.jump_elevation,
        head_pos: pose.head,
        head_pitch: pose.head_pitch,
        head_yaw: pose.head_yaw,
        head_roll: pose.head_roll,
        center_x,
        ground_y,
        scale,
    };

    rig.hip = rig.project_local(pose.hip);
    rig.spine = rig.project_local(pose.spine);
    rig.chest = rig.project_local(pose.chest);
    rig.neck = rig.project_local(pose.neck);
    rig.head = rig.project_local(pose.head);
    rig.ear_l_base = rig.project_local(pose.ear_l_base);
    rig.ear_l_tip = rig.project_local(pose.ear_l_tip);
    rig.ear_r_base = rig.project_local(pose.ear_r_base);
    rig.ear_r_tip = rig.project_local(pose.ear_r_tip);
    for i in 0..TAIL_POINTS {
        rig.tail[i] = rig.project_local(pose.tail[i]);
    }
    let proj_limb = |r: &ProjectedRig, l: LimbChain3D| ProjectedLimb {
        hip: r.project_local(l.hip),
        knee: r.project_local(l.knee),
        paw: r.project_local(l.paw),
    };
    rig.leg_fl = proj_limb(&rig, pose.leg_fl);
    rig.leg_fr = proj_limb(&rig, pose.leg_fr);
    rig.leg_bl = proj_limb(&rig, pose.leg_bl);
    rig.leg_br = proj_limb(&rig, pose.leg_br);
    rig
}
