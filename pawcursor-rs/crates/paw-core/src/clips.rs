//! All 16 multi-beat procedural animation clips matching `src/engine/clips.ts` in full `f64`.

use crate::rig3d::{
    lerp_vec3, rotate_head_point, solve_two_bone_ik, EyeExpression, GroundedFlags, PawImpactVfx,
    PawSide, PoseVfx, RigPose3D, SpeechBubbleVfx, Vec3, TAIL_POINTS, TAIL_SEGMENTS,
};
use crate::species::{EarStyle, SpeciesProfile, TailStyle};
use crate::types::{ClipId, SpeciesId, TAU};
use std::f64::consts::PI;
use std::sync::Arc;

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
fn build_12_seg_tail(
    rump: Vec3,
    species: &SpeciesProfile,
    sway_phase: f64,
    sway_amp: f64,
    lift_factor: f64,
    wrap_around_body: f64,
    inertia_side: f64,
    ground_lay: f64,
    tail_tip_flick: f64,
    tail_tip_shiver: f64,
) -> [Vec3; TAIL_POINTS] {
    let len = species.proportions.tail_length;
    let mut pts = [Vec3::default(); TAIL_POINTS];
    pts[0] = rump;

    for i in 1..=TAIL_SEGMENTS {
        let f = (i as f64) / (TAIL_SEGMENTS as f64);
        let (dx, dy, dz) = match species.tail_style {
            TailStyle::Donut => {
                let curl = f * PI * 1.48;
                (
                    1.6 * f + (sway_phase * 1.8).sin() * sway_amp * f * 1.6 + inertia_side * f * 3.0,
                    (curl * 0.85).sin() * len * 0.55 + 2.2 * f,
                    -(curl * 0.5).sin() * len * 0.35,
                )
            }
            TailStyle::Puff | TailStyle::Stub => (
                sway_phase.sin() * sway_amp * f * 1.4 + inertia_side * f * 2.2,
                f * len * 0.5 * lift_factor,
                -f * len * 0.65,
            ),
            TailStyle::DogWag => {
                let wag = (sway_phase * 2.0 - f * 1.1).sin() * (sway_amp * 1.4 + 0.35);
                (
                    wag * 6.0 * f + inertia_side * f * f * 6.5,
                    (f * len * 0.72 + (f * 1.4).sin() * 2.4) * lift_factor,
                    -f * len * 0.62,
                )
            }
            TailStyle::Feline => {
                let wave = (sway_phase - f * 2.0).sin() * sway_amp * (0.2 + f * 0.72);
                let upright_side_arch = -((f * PI * 0.62).sin() * 4.2 + f * f * 7.2);
                let laid_side_sweep = -(f * 13.5 + (f * PI).sin() * 2.2);
                let natural_side_arch = lerp(upright_side_arch, laid_side_sweep, ground_lay);
                let shiver_x = f * f * tail_tip_shiver * 2.4;
                let dx = wave * (3.0 * (1.0 - ground_lay * 0.65))
                    + natural_side_arch
                    + shiver_x
                    + inertia_side * f * f * 8.0;
                let upright = (f.powf(0.92) * len * 0.94) * lift_factor;
                let laid = (f * PI * 0.85).sin() * 0.65 + f * f * tail_tip_flick * 3.8;
                let dy = lerp(upright, laid, ground_lay) + f * f * tail_tip_flick * 1.4;
                let j_curve_back = (f * PI * 0.78).sin() * len * 0.44 + f * 3.2;
                let laid_back = f * len * 0.52 - f * f * 4.5;
                let dz = -lerp(j_curve_back, laid_back, ground_lay);
                (dx, dy, dz)
            }
        };

        let normal_pt = Vec3::new(
            rump.x + dx,
            1.2_f64.max(lerp(rump.y + dy, 2.0 + dy, ground_lay)),
            rump.z + dz,
        );

        if wrap_around_body > 0.001 {
            let wrap_angle = f * PI * 1.05;
            let r_x = species.proportions.hip_radius + 2.1;
            let r_z = species.proportions.torso_length * 0.6;
            let wrapped_pt = Vec3::new(
                wrap_angle.sin() * r_x,
                2.3 + (1.0 - f) * 1.4,
                -r_z * wrap_angle.cos(),
            );
            pts[i] = lerp_vec3(normal_pt, wrapped_pt, wrap_around_body);
        } else {
            pts[i] = normal_pt;
        }
    }

    pts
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
) -> (Vec3, Vec3, Vec3, Vec3) {
    let rx = species.proportions.head_radius_x;
    let ry = species.proportions.head_radius_y;
    let eh = species.proportions.ear_height;

    let mut base_x = rx * 0.54;
    let mut base_y = ry * 0.52;
    let base_z = -rx * 0.02;
    let mut tip_x = rx * 0.6;
    let mut tip_y = ry * 0.56 + eh * ear_perk;
    let mut tip_z = -rx * 0.02;

    match species.ear_style {
        EarStyle::Bunny => {
            base_x = rx * 0.34;
            base_y = ry * 0.72;
            tip_x = rx * 0.48;
            tip_y = ry * 0.72 + eh * ear_perk;
            tip_z = -rx * 0.14 - ear_lag.abs() * 2.2;
        }
        EarStyle::FloppyDrop => {
            base_x = rx * 0.66;
            base_y = ry * 0.4;
            tip_x = rx * 0.94;
            tip_y = -ry * 0.42 + ear_lag.abs() * 1.6;
            tip_z = rx * 0.14;
        }
        EarStyle::PugFold => {
            base_x = rx * 0.64;
            base_y = ry * 0.52;
            tip_x = rx * 0.92;
            tip_y = -ry * 0.05;
            tip_z = rx * 0.22;
        }
        EarStyle::Round => {
            base_x = rx * 0.58;
            base_y = ry * 0.6;
            tip_x = rx * 0.86;
            tip_y = ry * 0.6 + eh * 0.82;
        }
        EarStyle::Cat => {}
    }

    let apply_head = |lx: f64, ly: f64, lz: f64| -> Vec3 {
        let r = rotate_head_point(Vec3::new(lx, ly, lz), head_pitch, head_yaw, head_roll);
        Vec3::new(head.x + r.x, head.y + r.y, head.z + r.z)
    };

    (
        apply_head(-base_x, base_y, base_z),
        apply_head(
            -tip_x - ear_flick_l * 2.4 + ear_lag * 2.0,
            tip_y - ear_flick_l.abs() * 1.5,
            tip_z,
        ),
        apply_head(base_x, base_y, base_z),
        apply_head(
            tip_x + ear_flick_r * 2.4 + ear_lag * 2.0,
            tip_y - ear_flick_r.abs() * 1.5,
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
    let stance_x = p.chest_radius * 0.7;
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
    let mut ear_flick_l = dyn_opts.ear_swivel_l.unwrap_or(0.0);
    let mut ear_flick_r = dyn_opts.ear_swivel_r.unwrap_or(0.0);

    let mut paw_fl = Vec3::new(-stance_x, 0.0, half_len + 0.5);
    let mut paw_fr = Vec3::new(stance_x, 0.0, half_len + 0.5);
    let mut paw_bl = Vec3::new(-stance_x * 1.02, 0.0, -half_len - 0.3);
    let mut paw_br = Vec3::new(stance_x * 1.02, 0.0, -half_len - 0.3);
    let mut grounded = GroundedFlags::default();

    let mut tail_phase = u * TAU;
    let mut tail_amp = 0.52;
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
            tail_amp = if species.is_canine { 0.98 } else { 0.62 };
            tail_lift = 1.04 + (u * TAU * 2.0).sin() * 0.06;
            let idle_blink = bell_pulse(u, 0.3, 0.042);
            eye_open = clamp01(1.0 - idle_blink) * (1.0 + glance * 0.05);
            pupil_scale = 1.0 + glance * 0.08;
            ear_flick_l +=
                bell_pulse(u, 0.545, 0.038) * 1.15 + bell_pulse(u, 0.6, 0.032) * 0.78;
        }

        ClipId::Walk => {
            let phase = u * TAU;
            if species.id == SpeciesId::GreyRabbit {
                let hop = phase.sin().max(0.0);
                jump_elevation = hop * 5.2;
                squash_y *= 1.0 + (hop - 0.35) * 0.14;
                let reach = phase.cos() * 5.8 * stride_mult;
                paw_fl = Vec3::new(-stance_x * 0.85, hop * 3.8, half_len + 0.8 + reach);
                paw_fr = Vec3::new(stance_x * 0.85, hop * 3.8, half_len + 0.8 + reach);
                paw_bl = Vec3::new(-stance_x * 1.1, hop * 4.8, -half_len - 0.2 - reach * 1.1);
                paw_br = Vec3::new(stance_x * 1.1, hop * 4.8, -half_len - 0.2 - reach * 1.1);
                let bunny_on_ground = hop < 0.08;
                grounded = GroundedFlags {
                    fl: bunny_on_ground,
                    fr: bunny_on_ground,
                    bl: bunny_on_ground,
                    br: bunny_on_ground,
                };
                ear_perk = 1.0 + hop * 0.14;
            } else {
                let stride_z = (if species.id == SpeciesId::GoldenHamster {
                    3.8
                } else {
                    4.8
                }) * stride_mult.min(1.28);
                let lift_y = (if species.id == SpeciesId::GoldenHamster {
                    3.0
                } else {
                    4.2
                }) * stride_mult.min(1.25);
                let duty = 0.62;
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
            }
            tail_phase = phase;
            tail_amp = if species.is_canine { 1.1 } else { 0.72 };
            tail_lift = 1.08;
        }

        ClipId::Run => {
            let phase = u * TAU;
            let stretch = stride_mult.max(1.0).min(1.65);
            let overdrive = clamp01(dyn_opts.run_overdrive.unwrap_or(0.0));
            let duty = 0.27;

            let stride_front = 7.4 * stretch;
            let stride_back = 7.8 * stretch;
            let lift_front = 6.2 + overdrive * 2.2;
            let lift_back = 6.0 + overdrive * 2.2;

            let bl = eval_linear_stance_foot(u + 0.0, duty, stride_back, lift_back);
            let br = eval_linear_stance_foot(u + 0.07, duty, stride_back * 0.96, lift_back * 0.95);
            let fr = eval_linear_stance_foot(u + 0.43, duty, stride_front * 0.96, lift_front * 0.95);
            let fl = eval_linear_stance_foot(u + 0.51, duty, stride_front, lift_front);

            grounded = GroundedFlags {
                fl: fl.grounded,
                fr: fr.grounded,
                bl: bl.grounded,
                br: br.grounded,
            };

            let min_foot_lift = fl.dy.min(fr.dy).min(bl.dy).min(br.dy);
            let airborne_smooth = smoothstep(0.0, 2.2, min_foot_lift);
            let bound_wave = (phase - 0.35).sin();
            let base_air = (phase - 0.55).sin().max(0.0)
                * if species.id == SpeciesId::GreyRabbit {
                    6.8
                } else {
                    5.2
                };
            let leap_boost = (phase - 0.45).sin().max(0.0) * 9.0 * overdrive;

            jump_elevation = base_air + leap_boost + airborne_smooth * 1.4;
            let flight_weight = smoothstep(0.5, 4.2, jump_elevation);
            squash_y *= 1.0 + lerp(-0.055, 0.09 + overdrive * 0.05, flight_weight);

            let spine_extend = -(phase - 0.3).cos() * (2.5 + overdrive * 1.4);
            chest.y += bound_wave * 2.0;
            hip.y -= bound_wave * 1.7;
            chest.z += spine_extend;
            hip.z -= spine_extend * 0.92;
            spine_arch = -spine_extend * 1.25;

            head_offset.z += 2.4 + overdrive * 1.2;
            head_pitch += 0.12 - phase.cos() * 0.09;
            ear_perk = 0.74 - overdrive * 0.08;

            paw_fl = Vec3::new(-stance_x, fl.dy, half_len + 1.4 + fl.dz);
            paw_fr = Vec3::new(stance_x, fr.dy, half_len + 0.6 + fr.dz);
            paw_bl = Vec3::new(-stance_x, bl.dy, -half_len - 0.8 + bl.dz);
            paw_br = Vec3::new(stance_x, br.dy, -half_len - 0.2 + br.dz);

            tail_lift = 0.44 + phase.sin() * 0.14 - overdrive * 0.12;
            tail_amp = 0.48;
            eye_open = 1.08 + overdrive * 0.05;
            pupil_scale = 1.2 + overdrive * 0.1;
        }

        ClipId::Sit => {
            let breath = (u * TAU * 2.0).sin() * 0.46;
            let sway = (u * TAU).sin();
            hip = Vec3::new(0.0, 4.3, -half_len * 0.66);
            chest = Vec3::new(0.0, leg_h + 3.4 + breath, half_len * 0.44);
            head_offset = Vec3::new(sway * 0.35, p.head_radius_y * 0.92 + 2.0 + breath * 0.65, 1.5);
            head_yaw += -0.22 + sway * 0.04;
            head_roll += 0.08 + sway * 0.045;
            paw_fl = Vec3::new(-stance_x * 0.78, 0.0, half_len * 0.56);
            paw_fr = Vec3::new(stance_x * 0.78, 0.0, half_len * 0.56);
            paw_bl = Vec3::new(-stance_x * 1.12, 0.0, -half_len * 0.2);
            paw_br = Vec3::new(stance_x * 1.12, 0.0, -half_len * 0.2);
            tail_ground_lay = if species.is_canine { 0.15 } else { 0.92 };
            tail_amp = if species.is_canine { 1.1 } else { 0.48 };
            tail_phase = u * TAU;
            tail_tip_flick = bell_pulse(u, 0.55, 0.13);
            eye_open = clamp01(0.96 - bell_pulse(u, 0.4, 0.042));
            ear_flick_r += bell_pulse(u, 0.7, 0.036) * 1.15;
        }

        ClipId::Loading => {
            let breath = (u * TAU * 2.0).sin() * 0.4;
            let tilt1 = bell_pulse(u, 0.29, 0.17);
            let tilt2 = bell_pulse(u, 0.75, 0.17);
            hip = Vec3::new(0.0, 4.3, -half_len * 0.66);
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
            paw_fl = Vec3::new(-stance_x * 0.72, 0.0, half_len * 0.52);
            paw_fr = Vec3::new(stance_x * 0.72, 0.0, half_len * 0.52);
            paw_bl = Vec3::new(-stance_x * 1.08, 0.0, -half_len * 0.24);
            paw_br = Vec3::new(stance_x * 1.08, 0.0, -half_len * 0.24);
            tail_ground_lay = 0.96;
            tail_amp = 0.28;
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
            let recoil = bell_pulse(u, 0.76, 0.12);
            let sign = if is_left { -1.0 } else { 1.0 };

            hip = Vec3::new(-sign * 0.9, lerp(leg_h + 1.4, 5.2, windup * 0.95), -half_len * 0.72);
            chest.y += windup * 5.2 - strike * 2.2;
            chest.z += strike * 1.8;
            head_offset.y += windup * 0.8 - strike * 0.6;
            head_pitch = windup * 0.14 - strike * 0.2;
            head_yaw = sign * (0.24 * windup + 0.14 * strike);
            head_roll = -sign * 0.24 * windup;
            ear_perk = 1.0 + strike * 0.16;
            squash_y *= 1.0 - slam_squash * 0.07;

            eye_open = 1.0 + windup * 0.1 - slam_squash * 0.18;
            pupil_scale = 1.0 + (windup + strike) * 0.22;

            let active_paw = if is_left {
                Vec3::new(
                    -(stance_x + 3.8 + windup * 15.8 + strike * 4.5),
                    (chest.y + windup * 7.2 - strike * (chest.y - 0.6) + recoil * 4.2).max(0.0),
                    chest.z + 2.6 + strike * 9.8,
                )
            } else {
                Vec3::new(
                    stance_x + 3.8 + windup * 16.0 + strike * 4.2,
                    (chest.y + windup * 8.4 - strike * (chest.y - 0.6) + recoil * 4.2).max(0.0),
                    chest.z + 2.6 + strike * 9.2,
                )
            };

            if is_left {
                paw_fl = active_paw;
            } else {
                paw_fr = active_paw;
            }

            tail_amp = 0.95;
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
            hip = Vec3::new(0.0, lerp(leg_h + 1.4, 4.6, rear_up * 0.96), -half_len * 0.72);
            chest.y += -pre_crouch * 1.8 + rear_up * 8.2 - slam * 2.6;
            chest.z += slam * 2.2 - rear_up * 1.4;
            head_pitch = rear_up * 0.24 - slam * 0.22;
            ear_perk = 1.0 + slam * 0.2;

            eye_open = 1.0 + rear_up * 0.16 - slam_squash * 0.22;
            pupil_scale = 1.0 + (rear_up + slam) * 0.28;

            let paw_y = (chest.y + rear_up * 8.6 - slam * (chest.y - 0.4)).max(0.0);
            let paw_spread = stance_x + 2.4 + rear_up * 14.5 + slam * 2.6;
            let paw_z = chest.z + 1.4 + slam * 7.2;
            paw_fl = Vec3::new(-paw_spread, paw_y, paw_z);
            paw_fr = Vec3::new(paw_spread, paw_y, paw_z);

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
            dizzy_phase = u * TAU * 4.5;
            eye_dizzy = smoothstep(0.04, 0.13, u) * (1.0 - smoothstep(0.87, 0.94, u));

            let crouch_env = smoothstep(0.0, 0.045, u) * (1.0 - smoothstep(0.05, 0.1, u));
            chest.y -= crouch_env * 1.6;
            squash_y *= 1.0 - crouch_env * 0.08;

            if u < 0.05 {
                let cr = smoothstep(0.0, 0.05, u);
                spin_yaw_offset = -0.45 * cr;
                eye_open = 1.0 - cr * 0.15;
            } else if u < 0.4 {
                let st = (u - 0.05) / 0.35;
                let spin_ease = smoothstep(0.0, 0.08, st) * (1.0 - smoothstep(0.92, 1.0, st));
                spin_yaw_offset = -0.45 + st * (TAU * 3.0 + 0.45);
                let hop_wave = (st * TAU * 3.0).sin().abs() * spin_ease;
                jump_elevation = hop_wave * 4.2;
                head_roll = (st * TAU * 4.0).sin() * 0.18 * spin_ease;
                ear_flick_l += 0.55 * spin_ease;
                ear_flick_r += 0.55 * spin_ease;
                let kick_l = (st * TAU * 6.0).sin().max(0.0) * 3.4 * spin_ease;
                let kick_r = (-(st * TAU * 6.0).sin()).max(0.0) * 3.4 * spin_ease;
                paw_fl.y = kick_l;
                paw_br.y = kick_l;
                paw_fr.y = kick_r;
                paw_bl.y = kick_r;
                grounded = GroundedFlags {
                    fl: kick_l < 0.2,
                    fr: kick_r < 0.2,
                    bl: kick_r < 0.2,
                    br: kick_l < 0.2,
                };
                tail_lift = lerp(1.04, 0.72, spin_ease);
            } else if u < 0.52 {
                let sw = (u - 0.4) / 0.12;
                let sw_env = (sw * PI).sin();
                let sway_roll = (sw * TAU).sin() * 0.24 * sw_env;
                head_roll = sway_roll;
                chest.x += sway_roll * 4.8;
                hip.x += sway_roll * 2.2;
                ear_flick_l += 0.45 * sw_env;
                ear_flick_r += 0.45 * sw_env;
            } else {
                let ft = smoothstep(0.52, 0.6, u) * (1.0 - smoothstep(0.88, 0.96, u));
                belly_up = ft * 0.98;
                spin_yaw_offset = 0.08 * ft;

                hip = Vec3::new(
                    lerp(hip.x, 0.0, ft),
                    lerp(leg_h + 1.4, 5.2, ft),
                    lerp(-half_len, -half_len * 1.05, ft),
                );
                chest = Vec3::new(
                    lerp(chest.x, 0.0, ft),
                    lerp(leg_h + 2.2, 5.0, ft),
                    lerp(half_len, half_len * 1.05, ft),
                );
                head_offset = Vec3::new(
                    lerp(head_offset.x, 0.6, ft),
                    lerp(p.head_radius_y * 0.88 + 1.8, 3.8, ft),
                    lerp(3.0, 5.2, ft),
                );
                head_pitch = -0.24 * ft;
                head_roll = (0.18 + (u * TAU * 5.0).sin() * 0.09) * ft;

                let kick_env = smoothstep(0.62, 0.66, u) * (1.0 - smoothstep(0.83, 0.87, u));
                let kick = (u * TAU * 8.0).sin() * 2.2 * (0.45 + 0.55 * kick_env);
                paw_fl = Vec3::new(
                    lerp(-stance_x, -stance_x * 1.15, ft),
                    lerp(0.0, -1.8 + kick, ft),
                    lerp(half_len + 0.5, half_len + 1.8, ft),
                );
                paw_fr = Vec3::new(
                    lerp(stance_x, stance_x * 1.15, ft),
                    lerp(0.0, -1.8 - kick, ft),
                    lerp(half_len + 0.5, half_len + 1.4, ft),
                );
                paw_bl = Vec3::new(
                    lerp(-stance_x * 1.02, -stance_x * 1.1, ft),
                    lerp(0.0, -2.6 - kick, ft),
                    lerp(-half_len - 0.3, -half_len - 1.8, ft),
                );
                paw_br = Vec3::new(
                    lerp(stance_x * 1.02, stance_x * 1.1, ft),
                    lerp(0.0, -2.6 + kick, ft),
                    lerp(-half_len - 0.3, -half_len - 1.4, ft),
                );
                grounded = GroundedFlags {
                    fl: ft < 0.15,
                    fr: ft < 0.15,
                    bl: ft < 0.15,
                    br: ft < 0.15,
                };
                tail_ground_lay = ft;
                tail_tip_flick = bell_pulse(u, 0.745, 0.06);

                if u < 0.88 {
                    vfx.dizzy_stars = Some((u - 0.52) / 0.36);
                } else {
                    let rt = smoothstep(0.88, 0.96, u);
                    jump_elevation = (rt * PI).sin() * 2.8;
                    let sh_env = smoothstep(0.9, 0.93, u) * (1.0 - smoothstep(0.97, 1.0, u));
                    let sh_p = (u - 0.9) * TAU * 28.0;
                    head_roll += sh_p.sin() * 0.24 * sh_env;
                    head_yaw += sh_p.cos() * 0.18 * sh_env;
                    ear_flick_l += sh_env * 0.9;
                    ear_flick_r += sh_env * 0.9;
                    eye_open = clamp01(1.0 - sh_env * 0.88);
                    eye_squint = sh_env * 0.7;
                }
            }
        }

        ClipId::PurrAndTurn => {
            let dip = bell_pulse(u, 0.04, 0.05);
            let puff = smoothstep(0.06, 0.17, u) * (1.0 - smoothstep(0.88, 0.98, u));
            let turn = smoothstep(0.09, 0.89, u);
            spin_yaw_offset = turn * TAU;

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

            tail_lift = 1.24;
            tail_phase = u * TAU * 17.0;
            tail_amp = 0.72;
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
            paw_fl = Vec3::new(-front_spread, gh, half_len + 15.8);
            paw_fr = Vec3::new(front_spread, gh, half_len + 15.8);
            paw_bl = Vec3::new(-stance_x * 0.96, 0.0, -half_len - 2.4);
            paw_br = Vec3::new(stance_x * 0.96, 0.0, -half_len - 2.4);

            tail_phase = u * TAU;
            tail_lift = 1.2;
            tail_amp = 0.62;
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
            tail_lift = 1.18 + active * 0.12;
            tail_amp = 0.85;
            if u > 0.06 && u < 0.95 {
                vfx.speech_bubble = Some(SpeechBubbleVfx {
                    progress: (clamp01((u - 0.06) / 0.89) * PI).sin(),
                    loud: dyn_opts.loud_vocal.unwrap_or(true),
                    custom_text: dyn_opts.custom_bubble_text.clone(),
                });
            }
        }

        ClipId::Roll => {
            let tuck = smoothstep(0.0, 0.16, u) * (1.0 - smoothstep(0.84, 1.0, u));
            let roll_progress = smoothstep(0.14, 0.86, u);
            ball_curl = tuck;
            roll_pitch = roll_progress * TAU;
            let upside_down = (-roll_pitch.cos()).max(0.0);
            jump_elevation = (roll_progress * TAU * 2.0).sin() * 0.8 + upside_down * 1.4;
            hip = Vec3::new(0.0, 8.6, -half_len * (1.0 - tuck * 0.58));
            chest = Vec3::new(0.0, 9.2, half_len * (1.0 - tuck * 0.58));
            spine_arch = 3.2 * tuck;
            head_offset = Vec3::new(0.0, lerp(p.head_radius_y * 0.88 + 1.8, 3.0, tuck), lerp(3.0, 1.8, tuck));
            head_pitch = -tuck * 0.32;
            ear_perk = 1.0 - upside_down * 0.58;
            paw_fl = Vec3::new(-stance_x * 0.68, tuck * 5.6, half_len * (1.0 - tuck * 0.52));
            paw_fr = Vec3::new(stance_x * 0.68, tuck * 5.6, half_len * (1.0 - tuck * 0.52));
            paw_bl = Vec3::new(-stance_x * 0.68, tuck * 5.6, -half_len * (1.0 - tuck * 0.52));
            paw_br = Vec3::new(stance_x * 0.68, tuck * 5.6, -half_len * (1.0 - tuck * 0.52));
            tail_wrap = tuck;
            eye_open = 1.12;
            pupil_scale = 1.16;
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
    );

    let is_stretch = clip_id == ClipId::Stretch;
    let is_paw_swipe = matches!(clip_id, ClipId::LeftPaw | ClipId::RightPaw | ClipId::BothPaws);
    let is_loco = matches!(clip_id, ClipId::Walk | ClipId::Run);

    let front_upper_l = leg_h
        * if is_stretch {
            0.82
        } else if is_paw_swipe {
            0.7
        } else if is_loco {
            0.64
        } else {
            0.56
        };
    let front_lower_l = leg_h
        * if is_stretch {
            0.84
        } else if is_paw_swipe {
            0.72
        } else if is_loco {
            0.66
        } else {
            0.58
        };
    let upper_l = leg_h * if is_loco { 0.64 } else { 0.56 };
    let lower_l = leg_h * if is_loco { 0.66 } else { 0.58 };

    let left_pad = matches!(clip_id, ClipId::LeftPaw | ClipId::BothPaws);
    let right_pad = matches!(clip_id, ClipId::RightPaw | ClipId::BothPaws);

    let leg_fl = solve_two_bone_ik(
        Vec3::new(
            chest.x - stance_x - if left_pad { 2.6 } else { 0.0 },
            chest.y - 1.4 + if left_pad { 2.2 } else { 0.0 },
            chest.z + if is_stretch { 0.6 } else { -0.3 },
        ),
        paw_fl,
        front_upper_l,
        front_lower_l,
        -1.0,
    );
    let leg_fr = solve_two_bone_ik(
        Vec3::new(
            chest.x + stance_x + if right_pad { 2.6 } else { 0.0 },
            chest.y - 1.4 + if right_pad { 2.2 } else { 0.0 },
            chest.z + if is_stretch { 0.6 } else { -0.3 },
        ),
        paw_fr,
        front_upper_l,
        front_lower_l,
        -1.0,
    );
    let leg_bl = solve_two_bone_ik(
        Vec3::new(hip.x - stance_x, hip.y - 1.0, hip.z + 0.3),
        paw_bl,
        upper_l,
        lower_l,
        1.0,
    );
    let leg_br = solve_two_bone_ik(
        Vec3::new(hip.x + stance_x, hip.y - 1.0, hip.z + 0.3),
        paw_br,
        upper_l,
        lower_l,
        1.0,
    );

    let tail = build_12_seg_tail(
        Vec3::new(hip.x, hip.y + 1.2, hip.z - 1.2),
        species,
        tail_phase,
        tail_amp,
        tail_lift,
        tail_wrap,
        tail_inertia,
        tail_ground_lay,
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
        spin_yaw_offset,
        jump_elevation,
        squash_y,
        spinner_alpha,
        spinner_phase,
        vfx,
    }
}
