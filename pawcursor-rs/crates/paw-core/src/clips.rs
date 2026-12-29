//! The black cat’s 16 procedural animation clips, evaluated in model coordinates.

mod black_cat;

use crate::rig3d::{
    rotate_head_point, solve_two_bone_ik, EyeExpression, GroundedFlags, PawImpactVfx,
    PawSide, PoseVfx, RigPose3D, SpeechBubbleVfx, Vec3, TAIL_POINTS, TAIL_SEGMENTS,
};
use crate::species::SpeciesProfile;
use crate::types::{ClipId, TAU};
use std::f64::consts::PI;
use std::sync::Arc;

/// Model units covered in one black cat gallop, before stride scaling.
/// Limit extension so cadence takes over before the legs run out of reach.
pub(crate) const GALLOP_STRIDE: f64 = 50.0;
pub(crate) const MAX_GALLOP_SCALE: f64 = 1.35;

/// Allow scapula/ankle extension in the gallop so a long reach does not
/// pull a planted paw back up. Apply the same reach after world pinning.
pub(crate) fn gallop_leg(hip: Vec3, paw: Vec3, bend: f64) -> crate::rig3d::LimbChain3D {
    let distance = crate::rig3d::hypot3(hip.x - paw.x, hip.y - paw.y, hip.z - paw.z);
    let length = (distance * 0.515).clamp(7.6, 12.0);
    solve_two_bone_ik(hip, paw, length, length, bend)
}

#[inline]
fn clamp01(v: f64) -> f64 {
    if v < 0.0 {
        0.0
    } else if v > 1.0 {
        1.0
    } else {
        v
    }
}

#[inline]
fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let denom = b - a;
    let t = clamp01((x - a) / if denom == 0.0 { 1.0 } else { denom });
    t * t * (3.0 - 2.0 * t)
}

/// The hotkey overlay and the standalone vocal clip share the same rise and release.
pub(crate) fn vocal_bubble_progress(u: f64) -> Option<f64> {
    if u <= 0.06 || u >= 0.95 {
        return None;
    }
    Some(smoothstep(0.0, 0.18, u) * (1.0 - smoothstep(0.71, 0.955, u)))
}

#[inline]
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[inline]
fn wrap01(v: f64) -> f64 {
    ((v % 1.0) + 1.0) % 1.0
}

#[inline]
fn bell_pulse(u: f64, center: f64, half_width: f64) -> f64 {
    let d = (u - center).abs();
    if d >= half_width {
        return 0.0;
    }
    let x = 1.0 - d / half_width;
    x * x * (3.0 - 2.0 * x)
}

struct FootStepEval {
    dz: f64,
    dy: f64,
    grounded: bool,
}

fn eval_linear_stance_foot(phase01: f64, duty: f64, stride_z: f64, lift_y: f64) -> FootStepEval {
    let p = wrap01(phase01);
    if p < duty {
        let s = p / duty;
        return FootStepEval {
            dz: lerp(stride_z, -stride_z, s),
            dy: 0.0,
            grounded: true,
        };
    }
    let s = (p - duty) / (1.0 - duty);
    let eased = s * s * (3.0 - 2.0 * s);
    FootStepEval {
        dz: lerp(-stride_z, stride_z, eased),
        dy: (s * PI).sin() * lift_y,
        grounded: false,
    }
}

#[derive(Debug, Clone, Default)]
pub struct ClipEvalDynamics {
    pub stride_scale: Option<f64>,
    pub run_overdrive: Option<f64>,
    pub spine_bend: Option<f64>,
    pub tail_inertia_side: Option<f64>,
    pub head_look_yaw: Option<f64>,
    pub head_look_pitch: Option<f64>,
    pub gaze_x: Option<f64>,
    pub gaze_y: Option<f64>,
    pub ear_lag: Option<f64>,
    pub ear_swivel_l: Option<f64>,
    pub ear_swivel_r: Option<f64>,
    pub squash_y: Option<f64>,
    pub grab_height: Option<f64>,
    pub loud_vocal: Option<bool>,
    pub custom_bubble_text: Option<Arc<str>>,
    pub loading_spinner_alpha: Option<f64>,
    pub loading_spinner_phase: Option<f64>,
}

#[allow(clippy::too_many_arguments)]
fn build_ears(
    head: Vec3,
    species: &SpeciesProfile,
    head_pitch: f64,
    head_yaw: f64,
    head_roll: f64,
    ear_perk: f64,
    ear_flick_l: f64,
    ear_flick_r: f64,
    ear_lag: f64,
    fold: f64,
) -> (Vec3, Vec3, Vec3, Vec3) {
    let rx = species.proportions.head_radius_x;
    let ry = species.proportions.head_radius_y;
    let eh = species.proportions.ear_height;

    let mut base_x = rx * 0.50;
    let mut base_y = ry * 0.46;
    let base_z = -rx * 0.02;
    let mut tip_x = rx * 0.62;
    let mut tip_y = base_y + eh * (0.46 + 0.54 * ear_perk);
    let mut tip_z = -0.5 - 12.0 * (1.0 - ear_perk).clamp(0.0, 0.36);

    // During a tumble the ears fold back. A swivel pivots around the
    // ear root so that the extended tip traces an arc as the cat gets up.
    let base_z = lerp(base_z, -0.36, fold);
    base_x = lerp(base_x, 5.94, fold);
    base_y = lerp(base_y, 6.42, fold);
    tip_x = lerp(tip_x, 6.2, fold);
    tip_y = lerp(tip_y, 16.42, fold);
    tip_z = lerp(tip_z, -0.90, fold);
    let droop = |f: f64| lerp(f.abs() * 1.5, 0.29 * f * f, fold);

    let apply_head = |lx: f64, ly: f64, lz: f64| -> Vec3 {
        let r = rotate_head_point(Vec3::new(lx, ly, lz), head_pitch, head_yaw, head_roll);
        Vec3::new(head.x + r.x, head.y + r.y, head.z + r.z)
    };

    (
        apply_head(-base_x, base_y, base_z),
        apply_head(
            -tip_x - ear_flick_l * 2.4 + ear_lag * 2.0,
            tip_y - droop(ear_flick_l),
            tip_z,
        ),
        apply_head(base_x, base_y, base_z),
        apply_head(
            tip_x + ear_flick_r * 2.4 + ear_lag * 2.0,
            tip_y - droop(ear_flick_r),
            tip_z,
        ),
    )
}

pub fn evaluate_clip_pose(
    clip_id: ClipId,
    u_raw: f64,
    species: &SpeciesProfile,
    dyn_opts: &ClipEvalDynamics,
) -> RigPose3D {
    let u = clamp01(u_raw);
    let p = species.proportions;
    let half_len = p.torso_length * 0.48;
    let leg_h = p.leg_length;
    let stance_x = 5.0;
    let stride_mult = dyn_opts.stride_scale.unwrap_or(1.0);
    let spine_bend = dyn_opts.spine_bend.unwrap_or(0.0);
    let tail_inertia = dyn_opts.tail_inertia_side.unwrap_or(0.0);

    let mut hip = Vec3::new(-spine_bend * 1.8, leg_h + 1.4, -half_len);
    let mut chest = Vec3::new(spine_bend * 1.6, leg_h + 2.2, half_len);
    let mut spine_arch = 0.45;
    let mut head_offset = Vec3::new(spine_bend * 2.0, p.head_radius_y * 0.88 + 1.8, 3.0);
    let mut head_pitch = dyn_opts.head_look_pitch.unwrap_or(0.0);
    let mut head_yaw = dyn_opts.head_look_yaw.unwrap_or(0.0) + spine_bend * 0.45;
    let mut head_roll = -spine_bend * 0.16;
    let mut ear_perk = 1.0;
    let mut ear_fold = 0.0;
    let mut ear_flick_l = dyn_opts.ear_swivel_l.unwrap_or(0.0);
    let mut ear_flick_r = dyn_opts.ear_swivel_r.unwrap_or(0.0);

    let mut paw_fl = Vec3::new(-stance_x, 0.0, half_len + 0.5);
    let mut paw_fr = Vec3::new(stance_x, 0.0, half_len + 0.5);
    let mut paw_bl = Vec3::new(-stance_x * 1.02, 0.0, -half_len - 0.3);
    let mut paw_br = Vec3::new(stance_x * 1.02, 0.0, -half_len - 0.3);
    let mut grounded = GroundedFlags::default();

    let mut tail_phase = u * TAU;
    let mut tail_lift = 1.04;
    let mut tail_wrap = 0.0;
    let mut tail_ground_lay = 0.0;
    let mut tail_tip_flick = 0.0;
    let mut tail_tip_shiver = 0.0;

    let mut eye_open = 1.0;
    let mut eye_happy = 0.0;
    let mut eye_dizzy = 0.0;
    let mut eye_squint = 0.0;
    let mut pupil_scale = 1.0;
    let mut dizzy_phase = 0.0;
    let mut mouth_open = 0.0;
    let mut ball_curl = 0.0;
    let mut roll_pitch = 0.0;
    let mut belly_up = 0.0;
    let mut tumble_brace = 0.0;
    let mut tumble_rebound = 0.0;
    let mut tumble_recovery = 0.0;
    let mut spin_yaw_offset = 0.0;
    let mut jump_elevation = 0.0;
    let mut squash_y = dyn_opts.squash_y.unwrap_or(1.0);
    let mut spinner_alpha = dyn_opts.loading_spinner_alpha.unwrap_or(0.0);
    let mut spinner_phase = dyn_opts.loading_spinner_phase.unwrap_or(u * TAU * 4.0);
    let mut vfx = PoseVfx::default();

    match clip_id {
        ClipId::Idle => {
            let breath = (u * TAU * 2.0).sin() * 0.58;
            let head_breath = ((u - 0.08) * TAU * 2.0).sin() * 0.75;
            let sway = (u * TAU).sin();
            chest.y += breath;
            hip.y += breath * 0.45;
            chest.x += sway * 0.42;
            hip.x += sway * 0.36;
            head_offset.x += sway * 0.55;
            head_offset.y += head_breath;
            let glance = bell_pulse(u, 0.62, 0.2);
            head_yaw += glance * 0.14 + sway * 0.04;
            head_roll += glance * 0.08 + sway * 0.03;
            tail_phase = (u - 0.14) * TAU;
            tail_lift = 1.04 + (u * TAU * 2.0).sin() * 0.06;
            let idle_blink = bell_pulse(u, 0.3, 0.042);
            eye_open = clamp01(1.0 - idle_blink) * (1.0 + glance * 0.05);
            pupil_scale = 1.0 + glance * 0.08;
            ear_flick_l +=
                bell_pulse(u, 0.545, 0.038) * 1.15 + bell_pulse(u, 0.6, 0.032) * 0.78;
        }

        ClipId::Walk => {
            let phase = u * TAU;
            let stride_z = 6.45 * stride_mult.min(1.28);
            let lift_y = 4.2 * stride_mult.min(1.25);
            let duty = 0.64;
            let u = u + 0.5;
            let bl = eval_linear_stance_foot(u + 0.0, duty, stride_z, lift_y);
            let fl = eval_linear_stance_foot(u + 0.25, duty, stride_z, lift_y);
            let br = eval_linear_stance_foot(u + 0.5, duty, stride_z, lift_y);
            let fr = eval_linear_stance_foot(u + 0.75, duty, stride_z, lift_y);

            grounded = GroundedFlags {
                fl: fl.grounded,
                fr: fr.grounded,
                bl: bl.grounded,
                br: br.grounded,
            };

            paw_fl = Vec3::new(
                -(stance_x - if fl.grounded { 0.0 } else { 0.7 }),
                fl.dy,
                half_len + 0.2 + fl.dz,
            );
            paw_fr = Vec3::new(
                stance_x - if fr.grounded { 0.0 } else { 0.7 },
                fr.dy,
                half_len + 0.2 + fr.dz,
            );
            paw_bl = Vec3::new(
                -(stance_x * 1.02 - if bl.grounded { 0.0 } else { 0.6 }),
                bl.dy,
                -half_len - 0.2 + bl.dz,
            );
            paw_br = Vec3::new(
                stance_x * 1.02 - if br.grounded { 0.0 } else { 0.6 },
                br.dy,
                -half_len - 0.2 + br.dz,
            );

            let bob = phase.sin().abs() * 1.0;
            let sway = phase.sin();
            chest.y += bob - 0.85;
            hip.y += phase.cos().abs() * 0.85 - 0.65;
            chest.x += sway * 0.55;
            hip.x -= sway * 0.45;
            head_offset.y += bob * 0.6;
            head_pitch += 0.04 + (phase * 2.0).cos() * 0.04;
            head_roll -= sway * 0.045;
            ear_perk = 1.0 + (phase * 2.0).sin() * 0.04;
            tail_phase = phase;
        }

        ClipId::Run => {
            let effort = clamp01(dyn_opts.run_overdrive.unwrap_or(0.0));
            let (pelvis, shoulders, paws) =
                black_cat::gallop(u, effort, stride_mult.clamp(0.8, MAX_GALLOP_SCALE));
            hip = pelvis;
            chest = shoulders;
            [paw_fl, paw_fr, paw_bl, paw_br] = paws;
            grounded = GroundedFlags {
                fl: paw_fl.y < 1e-8,
                fr: paw_fr.y < 1e-8,
                bl: paw_bl.y < 1e-8,
                br: paw_br.y < 1e-8,
            };
            let phase = u * TAU;
            spine_arch = 0.12 + 0.74 * (phase + 0.88).cos();
            ear_perk = 0.74 + 0.03 * phase.cos() - effort * 0.06;
            ear_flick_l += 0.34;
            ear_flick_r += 0.34;
            eye_open = 1.08 + effort * 0.05;
            pupil_scale = 1.24 + effort * 0.08;
            head_offset.y = 8.82 + 0.79 * (phase + 1.80).cos();
            head_offset.z = 6.32 + effort * 0.45;
            head_pitch = -0.137 - 0.088 * phase.cos() + 0.045 * phase.sin();
        }

        ClipId::Sit => {
            let breath = (u * TAU * 2.0).sin() * 0.46;
            let sway = (u * TAU).sin();
            hip = Vec3::new(0.0, 7.6, -6.4);
            chest = Vec3::new(0.0, leg_h + 3.4 + breath, half_len * 0.44);
            head_offset = Vec3::new(sway * 0.35, p.head_radius_y * 0.92 + 2.0 + breath * 0.65, 1.5);
            head_yaw += -0.22 + sway * 0.04;
            head_roll += 0.08 + sway * 0.045;
            tail_tip_flick = bell_pulse(u, 0.55, 0.13);
            eye_open = clamp01(0.96 - bell_pulse(u, 0.4, 0.042));
            ear_flick_r += bell_pulse(u, 0.7, 0.036) * 1.15;
        }

        ClipId::Loading => {
            let breath = (u * TAU * 2.0).sin() * 0.4;
            let tilt1 = bell_pulse(u, 0.29, 0.17);
            let tilt2 = bell_pulse(u, 0.75, 0.17);
            hip = Vec3::new(0.0, 7.6, -6.4);
            chest = Vec3::new(0.0, leg_h + 4.4 + breath, half_len * 0.34);
            head_offset = Vec3::new(
                tilt1 * 1.2 - tilt2 * 1.05,
                p.head_radius_y * 0.94 + 2.4 + breath * 0.5,
                1.4,
            );
            head_pitch = -0.04;
            head_roll = tilt1 * 0.16 - tilt2 * 0.145;
            ear_flick_l += tilt1 * 0.38;
            ear_flick_r += tilt2 * 0.38;
            spinner_alpha = spinner_alpha.max(1.0);
            spinner_phase = dyn_opts.loading_spinner_phase.unwrap_or(u * TAU * 4.0);
            eye_open = clamp01(1.0 + (tilt1 + tilt2) * 0.06 - bell_pulse(u, 0.53, 0.042));
            pupil_scale = 1.0 + (tilt1 + tilt2) * 0.1;
        }

        ClipId::LieDown => {
            let to_sit = smoothstep(0.0, 0.28, u);
            let to_sphinx = smoothstep(0.34, 0.6, u);
            let to_curl = smoothstep(0.6, 0.84, u);
            let settle_squash = bell_pulse(u, 0.9, 0.09);

            hip = Vec3::new(
                lerp(0.0, -0.4, to_curl),
                lerp(lerp(leg_h + 1.4, 4.3, to_sit), 4.5, to_sphinx),
                lerp(lerp(-half_len, -half_len * 0.66, to_sit), -half_len * 0.98, to_sphinx),
            );
            chest = Vec3::new(
                lerp(0.0, 0.3, to_curl),
                lerp(lerp(leg_h + 2.2, leg_h + 3.4, to_sit), 4.6, to_sphinx),
                lerp(lerp(half_len, half_len * 0.44, to_sit), half_len * 0.84, to_sphinx),
            );
            spine_arch = lerp(0.45, 2.0, to_sphinx);
            head_offset = Vec3::new(
                lerp(0.0, 0.4, to_curl),
                lerp(
                    lerp(p.head_radius_y * 0.88 + 1.8, p.head_radius_y * 0.92 + 2.0, to_sit),
                    p.head_radius_y * 0.46 + 0.5,
                    to_sphinx,
                ),
                lerp(lerp(3.0, 1.5, to_sit), 2.8, to_sphinx),
            );
            head_pitch = lerp(0.0, -0.14, to_sphinx);
            head_yaw = lerp(lerp(0.0, -0.22, to_sit), -0.36, to_curl);
            head_roll = lerp(lerp(0.0, 0.08, to_sit), 0.04, to_curl);
            squash_y *= 1.0 - settle_squash * 0.055;

            let lift_bl = bell_pulse(u, 0.12, 0.07) * 2.8;
            let lift_br = bell_pulse(u, 0.19, 0.07) * 2.8;
            let lift_fl = bell_pulse(u, 0.43, 0.07) * 2.4;
            let lift_fr = bell_pulse(u, 0.5, 0.07) * 2.4;

            paw_fl = Vec3::new(
                -stance_x * lerp(0.95, 0.58, to_sphinx),
                lift_fl + to_curl * 0.3,
                lerp(half_len + 0.5, half_len * 0.94, to_sphinx),
            );
            paw_fr = Vec3::new(
                stance_x * lerp(0.95, 0.58, to_sphinx),
                lift_fr + to_curl * 0.3,
                lerp(half_len + 0.5, half_len * 0.94, to_sphinx),
            );
            paw_bl = Vec3::new(
                -stance_x * lerp(1.02, 0.78, to_sphinx),
                lift_bl + to_curl * 0.3,
                lerp(-half_len, -half_len * 0.62, to_sphinx),
            );
            paw_br = Vec3::new(
                stance_x * lerp(1.02, 0.78, to_sphinx),
                lift_br + to_curl * 0.3,
                lerp(-half_len, -half_len * 0.62, to_sphinx),
            );

            tail_ground_lay = to_sit * (1.0 - to_curl);
            tail_wrap = to_curl;
            let drowsy_blink = bell_pulse(u, 0.33, 0.055);
            let base_drowsy =
                lerp(lerp(1.0, 0.88, to_sit), 0.56, to_sphinx) * (1.0 - smoothstep(0.62, 0.8, u));
            eye_open = clamp01(base_drowsy * (1.0 - drowsy_blink * 0.85));
            eye_squint = smoothstep(0.42, 0.82, u);
            if u > 0.92 {
                vfx.sleep_zzz = Some(((u - 0.92) / 0.08) * 0.15);
            }
        }

        ClipId::Sleep => {
            let breath_wave = ((u * TAU - PI * 0.5).sin() + 1.0) * 0.5;
            let breath = (breath_wave - 0.5) * 1.05;
            hip = Vec3::new(-0.4, 4.5 + breath * 0.52, -half_len * 0.98);
            chest = Vec3::new(0.3, 4.6 + breath * 0.68, half_len * 0.84);
            spine_arch = 2.0 + breath * 0.42;
            head_offset = Vec3::new(0.4, p.head_radius_y * 0.46 + 0.5 + breath * 0.35, 2.8);
            head_pitch = -0.14;
            head_yaw = -0.36;
            head_roll = 0.04;
            ear_perk = 0.95;
            squash_y *= 1.0 + breath_wave * 0.035;
            ear_flick_l +=
                bell_pulse(u, 0.72, 0.035) * 0.85 + bell_pulse(u, 0.79, 0.03) * 0.52;
            paw_fl = Vec3::new(-stance_x * 0.58, 0.3, half_len * 0.94);
            paw_fr = Vec3::new(stance_x * 0.58, 0.3, half_len * 0.94);
            paw_bl = Vec3::new(-stance_x * 0.78, 0.3, -half_len * 0.62);
            paw_br = Vec3::new(stance_x * 0.78, 0.3, -half_len * 0.62);
            tail_wrap = 1.0;
            eye_open = 0.0;
            eye_squint = 1.0;
            vfx.sleep_zzz = Some(u);
        }

        ClipId::WakeUp => {
            let drowsy = smoothstep(0.08, 0.24, u);
            let half_rise = smoothstep(0.24, 0.4, u);
            let bow_in = smoothstep(0.4, 0.5, u);
            let bow_out = 1.0 - smoothstep(0.58, 0.72, u);
            let bow = bow_in * bow_out;
            let stood = smoothstep(0.64, 0.76, u);

            let step_bl = bell_pulse(u, 0.27, 0.04) * 2.5;
            let step_br = bell_pulse(u, 0.31, 0.04) * 2.5;
            let step_fl = (bell_pulse(u, 0.4, 0.04) + bell_pulse(u, 0.66, 0.04)) * 2.6;
            let step_fr = (bell_pulse(u, 0.43, 0.04) + bell_pulse(u, 0.7, 0.04)) * 2.6;

            hip = Vec3::new(
                lerp(-0.4, 0.0, half_rise),
                lerp(4.5, leg_h + 1.4, half_rise) + bow * 4.4,
                lerp(-half_len * 0.98, -half_len, half_rise) - bow * 1.8,
            );
            chest = Vec3::new(
                lerp(0.3, 0.0, half_rise),
                lerp(4.6, leg_h + 2.2, half_rise) - bow * 5.2,
                lerp(half_len * 0.84, half_len, half_rise) + bow * 2.8,
            );
            spine_arch = lerp(2.0, 0.45, half_rise) - bow * 2.4;
            head_offset = Vec3::new(
                lerp(0.4, 0.0, half_rise),
                lerp(p.head_radius_y * 0.46 + 0.5, p.head_radius_y * 0.88 + 1.8, half_rise)
                    - bow * 1.6,
                lerp(2.8, 3.0, half_rise) + bow * 1.8,
            );
            head_yaw = lerp(-0.36, 0.0, drowsy);
            head_pitch = lerp(-0.14, 0.0, drowsy) - bow * 0.18;
            mouth_open = bow * 0.88;

            tail_wrap = 1.0 - half_rise;
            tail_lift = lerp(0.9, 1.32, bow);
            tail_tip_shiver = bow * (u * 230.0).sin();

            let shake_env = smoothstep(0.75, 0.79, u) * (1.0 - smoothstep(0.9, 0.96, u));
            if shake_env > 0.01 {
                let sh_phase = (u - 0.76) * TAU * 20.0;
                head_roll += sh_phase.sin() * 0.27 * shake_env;
                head_yaw += sh_phase.cos() * 0.21 * shake_env;
                ear_flick_l += shake_env * (0.95 + sh_phase.sin() * 0.4);
                ear_flick_r += shake_env * (0.95 - sh_phase.sin() * 0.4);
            }

            paw_fl = Vec3::new(
                -stance_x * lerp(0.65, 0.9, stood),
                step_fl,
                half_len + 0.5 + bow * 7.8,
            );
            paw_fr = Vec3::new(
                stance_x * lerp(0.65, 0.9, stood),
                step_fr,
                half_len + 0.5 + bow * 7.8,
            );
            paw_bl = Vec3::new(-stance_x * 0.96, step_bl, -half_len - 0.3 - bow * 1.6);
            paw_br = Vec3::new(stance_x * 0.96, step_br, -half_len - 0.3 - bow * 1.6);

            if u < 0.09 {
                vfx.sleep_zzz = Some((1.0 - u / 0.09) * 0.3);
            }
            let wake_lift = smoothstep(0.1, 0.34, u) * (1.0 - bell_pulse(u, 0.19, 0.04) * 0.75);
            eye_open = clamp01(
                wake_lift
                    * (1.0 - bow * 0.82)
                    * (1.0 - shake_env * 0.94)
                    * (1.0 + smoothstep(0.92, 1.0, u) * 0.04),
            );
            eye_happy = bow * 0.92;
            eye_squint = (1.0 - smoothstep(0.1, 0.3, u)).max(shake_env * 0.85);
        }

        ClipId::LeftPaw | ClipId::RightPaw => {
            let is_left = clip_id == ClipId::LeftPaw;
            let windup = smoothstep(0.0, 0.24, u) * (1.0 - smoothstep(0.24, 0.4, u));
            let strike = smoothstep(0.24, 0.4, u) * (1.0 - smoothstep(0.62, 0.96, u));
            let slam_squash = bell_pulse(u, 0.44, 0.12);
            let sign = if is_left { -1.0 } else { 1.0 };

            hip.x = -sign * 0.9;
            head_pitch = windup * 0.14 - strike * 0.2;
            head_yaw = sign * (0.24 * windup + 0.14 * strike);
            head_roll = -sign * 0.24 * windup;
            ear_perk = 1.0 + strike * 0.16;
            squash_y *= 1.0 - slam_squash * 0.07;

            eye_open = 1.0 + windup * 0.1 - slam_squash * 0.18;
            pupil_scale = 1.0 + (windup + strike) * 0.22;

            tail_lift = 1.12 + strike * 0.16;
            if (0.4..=0.84).contains(&u) {
                vfx.paw_impact = Some(PawImpactVfx {
                    side: if is_left { PawSide::Left } else { PawSide::Right },
                    progress: (u - 0.4) / 0.44,
                    world_hit: None,
                });
            }
        }

        ClipId::BothPaws => {
            let pre_crouch = bell_pulse(u, 0.05, 0.06);
            let rear_up = smoothstep(0.06, 0.27, u) * (1.0 - smoothstep(0.27, 0.4, u));
            let slam = smoothstep(0.27, 0.4, u) * (1.0 - smoothstep(0.62, 0.96, u));
            let slam_squash = bell_pulse(u, 0.44, 0.13);

            jump_elevation = rear_up * 3.4;
            squash_y *= 1.0 - pre_crouch * 0.07 + rear_up * 0.08 - slam_squash * 0.09;
            hip.x = 0.0;
            head_pitch = rear_up * 0.24 - slam * 0.22;
            ear_perk = 1.0 + slam * 0.2;

            eye_open = 1.0 + rear_up * 0.16 - slam_squash * 0.22;
            pupil_scale = 1.0 + (rear_up + slam) * 0.28;

            tail_lift = 1.08 + slam * 0.24;
            if (0.4..=0.88).contains(&u) {
                vfx.paw_impact = Some(PawImpactVfx {
                    side: PawSide::Both,
                    progress: (u - 0.4) / 0.48,
                    world_hit: None,
                });
            }
        }

        ClipId::SpinAndFall => {
            let tumble = black_cat::spin::pose(u);
            hip = tumble.hip;
            chest = tumble.chest;
            head_offset = tumble.head_offset;
            head_roll += tumble.roll;
            head_yaw += tumble.yaw;
            head_pitch += tumble.pitch;
            spin_yaw_offset = tumble.turn;
            belly_up = tumble.belly;
            // Relax the torso with the controller's recovery crossfade.
            // Releasing it here widens the waist while the hips still rise.
            tumble_brace = smoothstep(0., 0.1, u);
            tumble_rebound = smoothstep(0.62, 0.638, u) * (1. - smoothstep(0.66, 0.68, u));
            tumble_recovery = smoothstep(0.91, 0.98, u);
            spine_arch = tumble.spine_arch;
            ear_fold = smoothstep(0.36, 0.385, u);
            // Alternating flicks lag the shake, then decay as the cat stands.
            ear_flick_l += tumble.flick + 2.0 * bell_pulse(u, 0.915, 0.021)
                + 0.72 * bell_pulse(u, 0.963, 0.031);
            ear_flick_r += tumble.flick + 0.37 * bell_pulse(u, 0.894, 0.019)
                + 2.1 * bell_pulse(u, 0.939, 0.028);
            [paw_fl, paw_fr, paw_bl, paw_br] = tumble.paws;
            grounded = GroundedFlags {
                fl: tumble.contact[0],
                fr: tumble.contact[1],
                bl: tumble.contact[2],
                br: tumble.contact[3],
            };

            dizzy_phase = u * TAU * 4.5;
            eye_dizzy = smoothstep(0.148, 0.18, u) * (1.0 - smoothstep(0.865, 0.895, u));
            vfx.dizzy_stars = (0.52..=0.90).contains(&u).then_some((u - 0.52) / 0.38);
            let shiver = smoothstep(0.87, 0.914, u) * (1.0 - smoothstep(0.96, 0.984, u));
            eye_open = 1.0 - shiver * 0.61 - 0.15 * bell_pulse(u, 0.045, 0.045);
        }

        ClipId::PurrAndTurn => {
            let dip = bell_pulse(u, 0.04, 0.05);
            let puff = smoothstep(0.06, 0.17, u) * (1.0 - smoothstep(0.88, 0.98, u));
            let turn = smoothstep(0.09, 0.89, u);

            let prance_phase = turn * TAU * 6.0;
            let bounce = prance_phase.sin().abs() * 2.2 * puff;
            let purr_vib = (u * TAU * 22.0).sin() * 0.42 * puff;
            chest.x += purr_vib;
            chest.y += -dip * 1.4 + puff * 2.0 + bounce;
            hip.y += prance_phase.cos().abs() * 1.7 * puff;
            head_offset.y += puff * 1.1;
            head_pitch = 0.14 * puff;
            head_yaw += 0.18 * puff;
            head_roll = (prance_phase * 0.5).sin() * 0.13 * puff;
            eye_happy = smoothstep(0.05, 0.14, u) * (1.0 - smoothstep(0.88, 0.97, u));

            let step_l = prance_phase.sin().max(0.0) * 3.8 * puff;
            let step_r = (-prance_phase.sin()).max(0.0) * 3.8 * puff;
            paw_fl.y = step_l;
            paw_br.y = step_l;
            paw_fr.y = step_r;
            paw_bl.y = step_r;

            if (0.09..=0.96).contains(&u) {
                vfx.purr_hearts = Some(u);
            }
        }

        ClipId::Stretch => {
            let gh = dyn_opts.grab_height.unwrap_or(1.8);
            let lift_frac = clamp01(gh / 24.0);
            let breath = (u * TAU * 2.0).sin() * 0.4;
            let sway = (u * TAU).sin();

            hip.y = leg_h + 4.4 + breath * 0.35;
            hip.z = -half_len - 2.0;
            chest.y = lerp(6.8, leg_h + 2.0, lift_frac) + breath * 0.45;
            chest.z = half_len + 2.2;
            spine_arch = -1.6 * (1.0 - lift_frac) + 0.5 * lift_frac;

            head_offset.y = lerp(
                p.head_radius_y * 0.86 + 0.6,
                p.head_radius_y * 0.96 + 2.2,
                lift_frac,
            ) + breath * 0.35;
            head_offset.z = lerp(2.0, 0.5, lift_frac);
            head_pitch = lerp(0.08, 0.02, lift_frac);
            head_roll += sway * 0.05;

            let front_spread = 3.6_f64.max(stance_x * 0.68 - lift_frac * 0.9);
            paw_fl = Vec3::new(-front_spread, gh, 19.8);
            paw_fr = Vec3::new(front_spread, gh, 19.8);
            paw_bl = Vec3::new(-stance_x * 0.96, 0.0, -half_len - 2.4);
            paw_br = Vec3::new(stance_x * 0.96, 0.0, -half_len - 2.4);

            eye_open = clamp01(1.04 - bell_pulse(u, 0.5, 0.042));
            pupil_scale = 1.12;
        }

        ClipId::Meow => {
            let dip = bell_pulse(u, 0.03, 0.035);
            let active = smoothstep(0.04, 0.17, u) * (1.0 - smoothstep(0.72, 0.95, u));
            let tremble = active * (u * 41.0).sin() * 0.32;
            let mouth_tremble = active * (u * 67.0).sin() * 0.12;

            let sit_blend = 0.42;
            hip.y = lerp(hip.y, 5.4, sit_blend) - active * 0.6;
            chest.y = lerp(chest.y, leg_h + 2.8, sit_blend) - dip * 1.4 + active * 2.0;
            chest.z += active * 0.9;
            head_offset.y += -dip * 1.0 + active * 2.4 + tremble;
            head_offset.z += active * 1.2;
            head_pitch = -dip * 0.12 + active * 0.32 + tremble * 0.15;
            mouth_open = clamp01(active * 0.92 + mouth_tremble);
            eye_happy = smoothstep(0.16, 0.28, u) * (1.0 - smoothstep(0.66, 0.8, u));
            ear_perk = 1.0 + active * 0.16;
            ear_flick_l += active * 0.25;
            ear_flick_r += active * 0.25;
            if let Some(progress) = vocal_bubble_progress(u) {
                vfx.speech_bubble = Some(SpeechBubbleVfx {
                    progress,
                    loud: dyn_opts.loud_vocal.unwrap_or(true),
                    custom_text: dyn_opts.custom_bubble_text.clone(),
                });
            }
        }

        ClipId::Roll => {
            // Stay tucked across the loop seam. The controller blends in and out.
            ball_curl = 1.0;
            roll_pitch = u * TAU;
            hip = Vec3::new(0.0, 8.65, -half_len * 0.42 - 1.25);
            chest = Vec3::new(0.0, 8.65, half_len * 0.42 - 1.25);
            spine_arch = 3.2;
            head_offset = Vec3::new(0.0, 0.65, 2.45);
            ear_perk = 0.23;
            head_pitch = -0.87;
            let tuck =
                |side: f64, end: f64| Vec3::new(side * stance_x * 0.68, 4.25, end * half_len * 0.48 - 1.25);
            paw_fl = tuck(-1., 1.);
            paw_fr = tuck(1., 1.);
            paw_bl = tuck(-1., -1.);
            paw_br = tuck(1., -1.);
            tail_wrap = 1.0;
            eye_open = 1.12;
            pupil_scale = 1.16;
            jump_elevation = 2.12 + (roll_pitch - 0.16).sin() * 0.55 - (2. * roll_pitch).cos() * 0.5;
        }
    }

    // Finish the skeleton before building ears, solving limbs and attaching the tail.
    match clip_id {
        ClipId::Idle | ClipId::Walk => {
            head_offset.y += 2.8;
            head_offset.z += 0.55;
            if clip_id == ClipId::Walk {
                head_offset.y -= 0.45;
                head_pitch += 0.035;
                tail_lift = 1.12;
            }
        }
        ClipId::Run | ClipId::Roll => {} // Authored separately above.
        ClipId::Sit | ClipId::Loading => {
            chest.y += if clip_id == ClipId::Sit { 1.6 } else { 0.6 };
            head_offset.y += if clip_id == ClipId::Sit { 3.2 } else { 2.1 };
            head_offset.z = if clip_id == ClipId::Sit { 2.75 } else { 3.4 };
            head_pitch += 0.1;
            head_roll = (head_roll - 0.15) * 0.75;
            head_yaw -= if clip_id == ClipId::Sit { 0.07 } else { 0.24 };
            paw_fl = Vec3::new(-3.4, 0.0, 9.1);
            paw_fr = Vec3::new(3.4, 0.0, 9.1);
            paw_bl = Vec3::new(-7.35, 0.0, -4.0);
            paw_br = Vec3::new(7.35, 0.0, -4.0);
            tail_ground_lay = 1.0;
        }
        ClipId::LieDown | ClipId::Sleep | ClipId::WakeUp => {
            let crouch = match clip_id {
                ClipId::LieDown => smoothstep(0.34, 0.62, u),
                ClipId::WakeUp => 1.0 - smoothstep(0.24, 0.41, u),
                _ => 1.0,
            };
            let sit = if clip_id == ClipId::LieDown {
                smoothstep(0.0, 0.28, u) * (1.0 - crouch)
            } else {
                0.0
            };
            let bow = if clip_id == ClipId::WakeUp {
                smoothstep(0.35, 0.47, u) * (1.0 - smoothstep(0.61, 0.75, u))
            } else {
                0.0
            };
            let curl = if clip_id == ClipId::LieDown {
                smoothstep(0.5, 0.81, u)
            } else {
                crouch
            };
            hip.y += 3.1 * sit + 2.0 * crouch;
            hip.z -= 1.3 * sit;
            let lower = crouch - curl;
            chest.y += 1.6 * sit + 1.9 * crouch - 2.0 * bow;
            head_offset.y += 2.8 * (1.0 - crouch) + 0.4 * sit - 2.1 * crouch - 4.2 * bow;
            head_offset.z += 1.36 * crouch + 1.25 * sit;
            head_offset.y += 3.7 * lower;
            head_offset.x -= 2.6 * curl;
            head_pitch += 0.15 * crouch + 0.13 * bow;
            head_yaw -= 0.07 * sit + 0.49 * curl;
            head_roll -= 0.19 * curl + 0.14 * sit;
            ear_perk -= 0.14 * crouch;
            tail_lift += (1.04 - tail_lift) * smoothstep(0.72, 1.0, u) + 0.12 * bow;
            paw_fl.z += sit + 5.1 * bow;
            paw_fr.z += sit + 5.1 * bow;
        }
        ClipId::LeftPaw | ClipId::RightPaw | ClipId::BothPaws => {
            let both = clip_id == ClipId::BothPaws;
            let hit = smoothstep(0.24, 0.4, u) * (1.0 - smoothstep(0.6, 0.96, u));
            let lift = smoothstep(0.0, 0.24, u) * (1.0 - smoothstep(0.24, 0.4, u));
            let rear = if both { 1.0 } else { 0.67 };
            chest.y = 13.3 + lift * rear * 4.0 - hit * 3.0;
            chest.z = half_len + hit * 2.7 - lift * 1.2;
            hip.y = 12.5 - lift * rear * 4.8 + hit * 1.8;
            hip.z = -half_len;
            head_pitch *= 0.4;
            squash_y = 1.0 + (squash_y - 1.) * 0.42;
            head_offset.y = 11.7 - 0.95 * hit - 0.58 * lift;
            head_offset.z = 3.35 - 1.25 * lift;
            tail_lift -= lift * if both { 0.29 } else { 0.12 };
            jump_elevation *= 0.21;
            let rest = |s: f64| Vec3::new(s * stance_x, 0.0, half_len + 0.5);
            paw_fl = if clip_id == ClipId::RightPaw {
                rest(-1.)
            } else {
                black_cat::strike(u, -1., both, rest(-1.))
            };
            paw_fr = if clip_id == ClipId::LeftPaw {
                rest(1.)
            } else {
                black_cat::strike(u, 1., both, rest(1.))
            };
            grounded.fl = paw_fl.y < 0.05;
            grounded.fr = paw_fr.y < 0.05;
        }
        ClipId::SpinAndFall => {} // Authored separately above.
        ClipId::PurrAndTurn => {
            let turn = ((u - 0.138) / 0.723).clamp(0., 1.);
            spin_yaw_offset = -turn * TAU + 0.11 * (TAU * turn).sin();
            chest.y -= 1.1 * smoothstep(0.06, 0.15, u) * (1. - smoothstep(0.88, 0.97, u));
            head_offset.y += 2.55;
            tail_lift = 1.225;
            hip.y -= 0.52;
            tail_phase = u * TAU * 3.0;
        }
        ClipId::Stretch => {
            head_offset.y -= 1.75;
            head_offset.z += 1.0;
            chest.y += 0.7;
            head_pitch += 0.155;
            tail_lift = 1.41;
        }
        ClipId::Meow => {
            head_offset.y += 1.25;
            head_pitch *= 1.28;
            head_yaw -= 0.12;
            hip.y += 2.45;
            tail_lift = 1.075;
        }
    }

    let spine = Vec3::new(
        (hip.x + chest.x) * 0.5 + spine_bend * 1.1,
        (hip.y + chest.y) * 0.5 + spine_arch,
        (hip.z + chest.z) * 0.5,
    );
    let neck = Vec3::new(
        chest.x * 0.7 + (chest.x + head_offset.x) * 0.3,
        chest.y + 2.6,
        chest.z + 1.2,
    );
    let head = Vec3::new(
        chest.x + head_offset.x,
        chest.y + head_offset.y,
        chest.z + head_offset.z,
    );

    let (ear_l_base, ear_l_tip, ear_r_base, ear_r_tip) = build_ears(
        head,
        species,
        head_pitch,
        head_yaw,
        head_roll,
        ear_perk,
        ear_flick_l,
        ear_flick_r,
        dyn_opts.ear_lag.unwrap_or(0.0),
        ear_fold,
    );

    let is_stretch = clip_id == ClipId::Stretch;
    let is_loco = matches!(clip_id, ClipId::Walk | ClipId::Run);

    // Keep the contact point fixed as weight moves through the shoulder.
    let reach = match clip_id {
        ClipId::Stretch | ClipId::WakeUp => 9.0,
        ClipId::LeftPaw | ClipId::RightPaw | ClipId::BothPaws => 9.8,
        ClipId::Walk => 7.85,
        ClipId::Sit | ClipId::Loading => 8.1,
        ClipId::SpinAndFall => black_cat::spin::reach(u),
        _ => 7.2,
    };
    let rear = if clip_id == ClipId::SpinAndFall {
        reach
    } else if is_loco {
        8.3
    } else {
        7.05
    };

    let left_pad = matches!(clip_id, ClipId::LeftPaw | ClipId::BothPaws);
    let right_pad = matches!(clip_id, ClipId::RightPaw | ClipId::BothPaws);

    let solve_leg = |root, paw, upper, lower, bend| {
        if clip_id == ClipId::Run {
            gallop_leg(root, paw, bend)
        } else {
            solve_two_bone_ik(root, paw, upper, lower, bend)
        }
    };
    let leg_fl = solve_leg(
        Vec3::new(
            chest.x - stance_x - if left_pad { 2.6 } else { 0.0 },
            chest.y - 1.4 + if left_pad { 2.2 } else { 0.0 },
            chest.z + if is_stretch { 0.6 } else { -0.3 },
        ),
        paw_fl,
        reach,
        reach,
        -1.0,
    );
    let leg_fr = solve_leg(
        Vec3::new(
            chest.x + stance_x + if right_pad { 2.6 } else { 0.0 },
            chest.y - 1.4 + if right_pad { 2.2 } else { 0.0 },
            chest.z + if is_stretch { 0.6 } else { -0.3 },
        ),
        paw_fr,
        reach,
        reach,
        -1.0,
    );
    let leg_bl = solve_leg(
        Vec3::new(hip.x - stance_x, hip.y - 1.0, hip.z + 0.3),
        paw_bl,
        rear,
        rear + 0.1,
        1.0,
    );
    let leg_br = solve_leg(
        Vec3::new(hip.x + stance_x, hip.y - 1.0, hip.z + 0.3),
        paw_br,
        rear,
        rear + 0.1,
        1.0,
    );

    let tail = black_cat::tail(
        hip,
        p.tail_length,
        clip_id,
        u,
        tail_phase,
        tail_lift,
        tail_ground_lay,
        tail_wrap,
        tail_inertia,
        tail_tip_flick,
        tail_tip_shiver,
    );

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
        hip,
        spine,
        chest,
        neck,
        head,
        head_pitch,
        head_yaw,
        head_roll,
        gaze_x: dyn_opts.gaze_x.unwrap_or(0.0),
        gaze_y: dyn_opts.gaze_y.unwrap_or(0.0),
        ear_l_base,
        ear_l_tip,
        ear_r_base,
        ear_r_tip,
        tail,
        leg_fl,
        leg_fr,
        leg_bl,
        leg_br,
        grounded,
        eye_state,
        eye_open,
        eye_happy,
        eye_dizzy,
        eye_squint,
        pupil_scale,
        dizzy_phase,
        mouth_open,
        ball_curl,
        roll_pitch,
        belly_up,
        tumble_brace,
        tumble_rebound,
        tumble_recovery,
        spin_yaw_offset,
        jump_elevation,
        squash_y,
        spinner_alpha,
        spinner_phase,
        vfx,
    }
}
