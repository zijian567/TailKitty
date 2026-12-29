//! The spin is around the vertical axis. The fall pivots around a shoulder,
//! so the paws and the tail have to move independently of the torso roll.
use super::{bell_pulse, lerp, smoothstep, Vec3, TAIL_POINTS, TAIL_SEGMENTS, TAU};
use crate::rig3d::lerp_vec3;

// Match the rig's roll about its torso pivot when computing local offsets.
const BACK_ROLL: f64 = 0.42 * TAU;

pub(in crate::clips) struct Tumble {
    pub hip: Vec3,
    pub spine_arch: f64,
    pub chest: Vec3,
    pub head_offset: Vec3,
    pub roll: f64,
    pub pitch: f64,
    pub yaw: f64,
    pub turn: f64,
    pub belly: f64,
    pub flick: f64,
    pub paws: [Vec3; 4],
    pub contact: [bool; 4],
}

// Cubic Hermite curve with zero speed at each end. Use unwrapped angles
// so that the fastest turn can change direction without crossing a seam.
fn curve(u: f64, beats: &[(f64, f64)]) -> f64 {
    sample(u, beats, |v| [v])[0]
}

fn sample<T: Copy, const N: usize>(
    u: f64,
    beats: &[(f64, T)],
    channels: impl Fn(T) -> [f64; N],
) -> [f64; N] {
    let n = beats.len();
    if u <= beats[0].0 {
        return channels(beats[0].1);
    }
    if u >= beats[n - 1].0 {
        return channels(beats[n - 1].1);
    }
    let i = beats.partition_point(|&(t, _)| t <= u);
    let (start, a) = beats[i - 1];
    let (end, b) = beats[i];
    let v = (u - start) / (end - start);
    let slope = |j: usize, k: usize| {
        if j == 0 || j == n - 1 {
            return 0.;
        }
        let (t0, y0) = beats[j - 1];
        let (t1, y1) = beats[j + 1];
        (channels(y1)[k] - channels(y0)[k]) / (t1 - t0)
    };
    std::array::from_fn(|k| {
        let tangent = (1. - v) * slope(i - 1, k) - v * slope(i, k);
        lerp(channels(a)[k], channels(b)[k], v * v * (3. - 2. * v))
            + v * (1. - v) * (end - start) * tangent
    })
}

fn turn(u: f64) -> f64 {
    let spin = curve(
        u,
        &[
            (0., 0.),
            (0.047, 25.),
            (0.069, 3.),
            (0.087, -64.),
            (0.106, -171.),
            (0.134, -333.),
            (0.19, -569.),
            (0.24, -777.),
            (0.28, -895.),
            (0.32, -975.),
            (0.36, -1067.),
            (0.384, -1092.),
            (0.41, -1086.),
            (0.45, -1083.),
            (0.47, -1080.),
        ],
    );
    let tip = smoothstep(0.447, 0.608, u) * (1. - smoothstep(0.826, 0.923, u));
    (spin + 35. * tip).to_radians()
}

fn tilt(u: f64) -> f64 {
    let tip = 0.28 * smoothstep(0.465, 0.556, u) + 0.66 * smoothstep(0.538, 0.614, u);
    let rise = 1. - smoothstep(0.822, 0.91, u);
    0.10 * bell_pulse(u, 0.42, 0.079) - tip * rise
}

// The upper pair reaches straight into the air while the other pair
// folds across the belly. Give the extended limbs enough IK reach.
pub(in crate::clips) fn reach(u: f64) -> f64 {
    7.2 + 1.9 * smoothstep(0.571, 0.61, u) * (1. - smoothstep(0.828, 0.855, u))
}

// Phase, skull centre in the facing plane (x, height, z), then local
// yaw, pitch and roll in radians. All directions share one continuous track.
// The uneven time spacing keeps the short impacts and slow hold distinct.
#[rustfmt::skip]
const HEAD_ARC: &[(f64, [f64; 6])] = &[
    // Brake and sway.
    (0.382, [ -4.73,  20.05,  11.29,  0.298, -0.051,  0.330]),
    (0.414, [ -8.51,  19.54,  10.70,  0.073, -0.092,  0.181]),
    (0.436, [ -8.50,  19.01,  10.83,  0.112, -0.068,  0.265]),
    (0.454, [ -5.55,  20.29,  11.07,  0.044, -0.040,  0.122]),
    (0.496, [  9.07,  20.29,   9.80, -0.010,  0.095, -0.220]),
    // Shoulder impact, head recoil and second contact.
    (0.526, [ 14.97,  17.10,   7.92, -0.072,  0.019, -0.168]),
    (0.554, [ 15.52,  11.78,   8.17, -0.131, -0.379, -0.206]),
    (0.577, [ 12.68,  14.19,  10.47, -0.159, -0.733, -0.081]),
    (0.596, [ 10.78,  14.69,  12.48,  0.035, -0.837, -0.337]),
    (0.617, [  8.44,  14.80,  14.61, -0.020, -0.978, -0.557]),
    (0.643, [ 10.66,  13.43,  13.02,  0.152, -1.114, -0.318]),
    // Supine hold. Only a slight wobble remains.
    (0.656, [ 10.80,  13.29,  12.95,  0.179, -1.118, -0.297]),
    (0.696, [ 10.79,  13.13,  12.94,  0.190, -1.121, -0.412]),
    (0.804, [ 10.84,  13.46,  12.91,  0.175, -1.115, -0.170]),
    // Tuck, stand and shake the ears clear.
    (0.825, [ 10.97,  13.37,  12.66,  0.250, -1.114, -0.169]),
    (0.850, [ 15.68,  13.72,   7.26,  0.269, -0.763,  0.157]),
    (0.872, [ 11.06,  13.29,   7.45,  0.052, -0.372,  0.271]),
    (0.894, [  3.90,  18.07,   9.51, -0.029, -0.175, -0.011]),
    (0.916, [  0.50,  20.70,  10.72,  0.119, -0.112,  0.134]),
    (0.930, [  0.05,  21.75,  10.80,  0.102, -0.077,  0.123]),
    (0.958, [  0.00,  23.48,  10.79, -0.144, -0.028, -0.177]),
    (0.981, [  0.00,  24.48,  10.81,  0.044, -0.003,  0.062]),
    (1.000, [  0.00,  24.78,  10.80,  0.000,  0.000,  0.000]),
];

// Undo the shoulder roll and turn about the same pivot used by the rig.
// A head fixed to the chest would swing through the floor on the rebound.
fn local_head(x: f64, y: f64, z: f64, turn: f64, belly: f64) -> Vec3 {
    let (sn, cs) = (belly * BACK_ROLL).sin_cos();
    let (st, ct) = turn.sin_cos();
    let side = x * ct - z * st;
    Vec3::new(
        side * cs + (y - 10.) * sn,
        10. + (y - 10.) * cs - side * sn,
        x * st + z * ct,
    )
}

pub(in crate::clips) fn pose(u: f64) -> Tumble {
    let pulse = |t, w| bell_pulse(u, t, w);
    let span = |a, b, c, d| smoothstep(a, b, u) * (1. - smoothstep(c, d, u));
    let crouch = span(0., 0.04, 0.06, 0.11);
    let whirl = span(0.055, 0.115, 0.31, 0.408);
    let stagger = pulse(0.424, 0.079);
    let tip = pulse(0.524, 0.072);
    let impact = pulse(0.557, 0.032);
    let bounce = pulse(0.614, 0.028);
    let down = span(0.55, 0.596, 0.823, 0.863);
    let rise = pulse(0.853, 0.037);
    let turn = turn(u);
    let belly = tilt(u);
    let (sn, cs) = (belly * BACK_ROLL).sin_cos();
    let (st, ct) = ((turn + TAU * 3.) * smoothstep(0.365, 0.386, u)).sin_cos();

    // Move the pivot toward the planted shoulder as we tip. Transform
    // its ground-plane displacement back into the local rig coordinates.
    let dip = span(0., 0.04, 0.31, 0.4);
    // The shoulders stop first, leaving the rear feet to skid past them.
    let skid = span(0.365, 0.385, 0.387, 0.424);
    // The hips follow the shoulders up. Keep the feet planted while the
    // spine straightens so the last head shake does not tip the body.
    let stand = smoothstep(0.89, 1., u);
    let hip_x = -1.8 * skid - 3.4 * stagger + 3.15 * tip
        - 1.8 * down
        - 1.45 * pulse(0.572, 0.029)
        - 1.95 * bounce
        + 2.1 * rise
        - 0.165 * pulse(0.874, 0.028)
        - 1.2 * pulse(0.892, 0.025);
    let hip_z = -8.2 + 0.1 * stand + 0.4 * skid - 0.78 * tip
        + 4.9 * down
        + pulse(0.562, 0.031)
        + 1.52 * bounce;
    let height = 12.45 - 1.9 * dip + 0.52 * whirl + 0.56 * pulse(0.286, 0.057)
        - 1.85 * smoothstep(0.32, 0.397, u)
        + 3.35 * stand
        - 0.42 * tip
        - 2.45 * impact
        - 1.18 * pulse(0.576, 0.02)
        - 0.84 * down
        + 1.39 * bounce
        - 2.7 * span(0.823, 0.855, 0.871, 0.914);

    // The pelvis swings wider than the shoulders. Shorten the spine
    // along Z as it bends, and let the ears lag the change of direction.
    let fast = span(0.104, 0.151, 0.32, 0.38);
    let drive = (u - 0.163) * TAU * 8.5;
    let sweep = fast * drive.sin();
    let shorten = 0.5 * sweep * sweep;
    let hip_z = hip_z + shorten;
    let height = height + fast * (1.05 + 0.49 * ((u - 0.18) * TAU * 9.7).cos());
    let lateral = hip_x * ct - hip_z * st + 2.95 * sweep;
    let hip = Vec3::new(
        lateral * cs + (height - 10.) * sn,
        10. + (height - 10.) * cs - lateral * sn,
        hip_x * st + hip_z * ct,
    );
    let chest = Vec3::new(
        hip.x + 3.9 * skid - 2.22 * sweep + 0.6 * pulse(0.493, 0.042),
        hip.y + (1.05 + 0.5 * pulse(0.476, 0.045)) * (1. - span(0.523, 0.555, 0.878, 0.917)),
        hip.z + 15.2 - shorten - 1.45 * span(0.505, 0.576, 0.84, 0.89),
    );

    let brake = smoothstep(0.363, 0.384, u);
    let [x, y, z, yaw, pitch, roll] = sample(u, HEAD_ARC, |v| v);
    let arc = local_head(x, y, z, turn, belly);
    let head_offset = Vec3::new(
        (arc.x - chest.x) * brake,
        lerp(
            11.3 - 3.20 * crouch - 0.92 * fast - 1.38 * whirl - 2.4 * smoothstep(0.325, 0.392, u),
            arc.y - chest.y,
            brake,
        ),
        lerp(3.8, arc.z - chest.z, brake),
    );
    let yaw = yaw * brake;
    let pitch = lerp(0.127 * fast, pitch, brake);
    let roll = lerp(
        0.219 * stagger - 0.25 * (drive - 0.49).sin() * fast + 0.12 * pulse(0.389, 0.035),
        roll,
        brake,
    );
    let flick = 0.42 * whirl + 0.48 * fast + 0.79 * pulse(0.38, 0.05);

    let spread = span(0., 0.071, 0.39, 0.48);
    let splay = span(0.345, 0.405, 0.90, 1.);
    // The stumble shifts the weight from one side to the other. The
    // lower legs fold first as the body rolls over the shoulder.
    let lose_balance = span(0.365, 0.384, 0.881, 0.918);
    let brace_side = smoothstep(0.437, 0.504, u);
    let topple_left = smoothstep(0.518, 0.583, u);
    let topple_right = smoothstep(0.511, 0.583, u);
    let stretch = smoothstep(0.574, 0.599, u);
    let gather = smoothstep(0.82, 0.879, u);
    let recoil = pulse(0.612, 0.037);
    let (hind_kick, fore_kick) = ((u - 0.675) * TAU * 8.7).sin_cos();
    let catch = pulse(0.595, 0.023);
    let roll_back = pulse(0.845, 0.027);
    let plant = pulse(0.895, 0.027);

    // Each pair narrows on extension, then spreads as weight transfers.
    let scissor = ((u - 0.019) * TAU * 18.45).cos() * fast;
    let width =
        5. + 0.6 * fast + 4.05 * scissor + 1.3 * spread + 1.86 * splay + 1.1 * pulse(0.396, 0.042);
    let paw = |front: bool, side: f64| {
        let root = if front { chest } else { hip };
        let kick = (u * TAU * 14. + if front { 0. } else { std::f64::consts::PI }).sin() * side;
        let step = (kick * 0.5 + 0.5) * whirl;
        let upright = Vec3::new(
            side * width + 1.3 * sweep - 2.35 * stagger,
            2.95 * step * (1. - 0.44 * fast) + stagger * if side > 0. { 4.3 } else { 1.2 },
            if front {
                8.3 - 0.1 * stand + 0.72 * spread - 2.6 * scissor + 1.5 * splay
            } else {
                -8.4 + 0.33 * stand - 1.35 * spread + 2.6 * scissor - 0.7 * splay
            },
        );
        let left = side < 0.;
        let brace = match (front, left) {
            (true, true) => Vec3::new(-5.7 - 2.6 * skid, -11.8, 2.6 - 0.95 * skid),
            (true, false) => Vec3::new(9.2 + 2. * skid, -8.2 + 2. * skid, 2.35 - 6.1 * skid),
            (false, true) => Vec3::new(
                -7.25 - 2.15 * skid,
                -10.1 + 1.55 * skid,
                -1.45 + 8.25 * skid,
            ),
            (false, false) => Vec3::new(7.4 + 3.65 * skid, -9.6, -2.05 + 1.7 * skid),
        };
        let lean = match (front, left) {
            (true, true) => Vec3::new(-11.1, -5.1, 3.45),
            (true, false) => Vec3::new(5.9, -11.1, 2.35),
            (false, true) => Vec3::new(-8.95, -7.5, -1.65),
            (false, false) => Vec3::new(6.8, -9.8, -1.45),
        };
        let sideways = Vec3::new(
            if left { -5.9 } else { 3.84 },
            if left { -13.3 } else { -14.4 },
            if front {
                4.7 + side * 1.25
            } else {
                -2.0 - side
            },
        );
        // The legs on the upper side kick out at impact. As the cat lies
        // on its back the paws pedal out of phase along the spine.
        let flail = match (front, left) {
            (true, true) => Vec3::new(
                -13.35 - 4.35 * recoil,
                -14.1 + 3.12 * recoil,
                1.15 + 1.5 * fore_kick + 4.1 * recoil,
            ),
            (true, false) => Vec3::new(
                10.7 - 4.2 * recoil - 2.2 * catch,
                -15.3 - 2.1 * recoil,
                0.92 - 0.88 * fore_kick,
            ),
            (false, true) => Vec3::new(
                -14.0 - 4.2 * recoil,
                -11.5 + 3.1 * recoil,
                -2.36 + 1.4 * hind_kick - 3.25 * recoil,
            ),
            (false, false) => Vec3::new(
                7.52 - 2.7 * recoil - 1.8 * catch,
                -16.8 + 0.95 * fore_kick - 1.55 * recoil,
                -2.15,
            ),
        };
        // Draw the feet in under the shoulders before standing up again.
        let planted = Vec3::new(
            side * 5.8 - 0.5,
            -8.7,
            if front { 1.95 - side } else { -0.9 },
        );
        let weight = lerp_vec3(brace, lean, brace_side);
        let tuck = lerp_vec3(
            weight,
            sideways,
            if left { topple_left } else { topple_right },
        );
        let airborne = lerp_vec3(tuck, flail, stretch);
        let offset = lerp_vec3(airborne, planted, gather);
        let folded = Vec3::new(
            root.x + offset.x + roll_back - 1.4 * plant,
            root.y + offset.y + side * (roll_back - 0.86 * plant),
            root.z + offset.z,
        );
        lerp_vec3(upright, folded, lose_balance)
    };
    let paws = [
        paw(true, -1.),
        paw(true, 1.),
        paw(false, -1.),
        paw(false, 1.),
    ];
    // Ground contact is measured after the roll. A tucked paw may
    // sit below the local origin while still pointing up in world space.
    let contact = paws.map(|p| belly.abs() < 0.4 && 10. + p.x * sn + (p.y - 10.) * cs < 0.25);
    Tumble {
        hip,
        spine_arch: 0.45 - 0.55 * stand,
        chest,
        head_offset,
        yaw,
        pitch,
        roll,
        turn,
        belly,
        flick,
        paws,
        contact,
    }
}

pub(super) fn tail(hip: Vec3, length: f64, u: f64) -> [Vec3; TAIL_POINTS] {
    let pulse = |t, w| bell_pulse(u, t, w);
    let brake = smoothstep(0.365, 0.403, u);
    let flat = smoothstep(0.551, 0.607, u) * (1. - smoothstep(0.823, 0.879, u));
    let upright = smoothstep(0.899, 0.921, u);
    let turnover = pulse(0.893, 0.018);
    let righting = smoothstep(0.847, 0.928, u);
    let whirl = smoothstep(0.065, 0.168, u) * (1. - smoothstep(0.354, 0.435, u));
    let (sn, cs) = (tilt(u) * BACK_ROLL).sin_cos();
    let mut pts = [Vec3::default(); TAIL_POINTS];
    // The tail root settles onto the haunch after the final flick.
    let release = smoothstep(0.96, 1., u);
    let root_y = lerp(2.95 - 1.8 * whirl, 1.25, brake) - 3.65 * flat - 0.78 * pulse(0.866, 0.046)
        + upright * (0.45 + 0.4 * pulse(0.936, 0.032))
        + 0.4 * release * (1. - release);
    let root_x =
        0.58 * flat + 1.15 * pulse(0.569, 0.054) + 1.17 * pulse(0.849, 0.033) + 0.06 * upright;
    // The pelvis carries the tail root up while the tip is still turning.
    pts[0] = Vec3::new(
        hip.x + cs * root_x + sn * root_y + 0.05 * turnover,
        hip.y + cs * root_y - sn * root_x + 0.35 * turnover,
        hip.z - 5.45 - 0.65 * brake - 0.58 * upright,
    );
    // The tip trails the turn, whips past the body on braking and
    // flattens out in the ground plane before flicking on recovery.
    let fling = (TAU * (u - 0.164) * 8.7).sin();
    let surge = (1. - smoothstep(0.32, 0.38, u)) * whirl;
    let unwind = bell_pulse(u, 0.43, 0.068);
    let flail = bell_pulse(u, 0.533, 0.067);
    let flick = 0.5 + 0.5 * (TAU * (u - 0.745) * 8.2).cos();
    let flick_weight = smoothstep(0.604, 0.646, u) * (1. - smoothstep(0.815, 0.851, u));
    let bank = curve(
        u,
        &[
            (0., 0.6),
            (0.066, -1.12),
            (0.104, 0.25),
            (0.161, 1.04),
            (0.33, 1.18),
            (0.381, 0.86),
            (0.4, 0.13),
            (0.456, -1.71),
            (0.49, 0.03),
            (0.519, 1.67),
            (0.553, 1.56),
            (0.602, 0.325),
            (0.637, 0.15),
            (0.81, 0.15),
            (0.85, 0.43),
            (0.89, 1.08),
            (0.919, 0.83),
        ],
    ) + (0.245 + 0.045 * surge) * whirl * fling
        - 0.13 * pulse(0.385, 0.019)
        + 0.33 * flick * flick * flick_weight;
    let settle = (TAU * (u - 0.596) * 21.).cos() * pulse(0.59, 0.046);
    let arc = lerp(
        1.24 - 0.86 * whirl - (0.01 + 0.068 * fling) * surge - 0.43 * unwind,
        0.877 + 0.47 * pulse(0.49, 0.033)
            - 0.095 * pulse(0.449, 0.038)
            - 0.947 * smoothstep(0.503, 0.576, u)
            + 0.047 * settle
            + 1.31 * smoothstep(0.862, 0.912, u),
        brake,
    );
    let curl = lerp(
        0.85 - 2.35 * whirl - 1.45 * unwind,
        0.14 + 0.47 * pulse(0.488, 0.026) - 0.64 * flail + 0.3 * pulse(0.576, 0.031)
            - 0.50 * pulse(0.873, 0.026)
            + 0.35 * righting,
        brake,
    );
    let fan = 1.1 - 0.44 * pulse(0.553, 0.05) + 0.73 * flat - 0.65 * pulse(0.872, 0.047)
        + 0.93 * righting;
    // The base has stopped turning when the tip makes one final sweep
    // and rebounds. Round the lifted tail over its upper third.
    let shake = 1.005 * pulse(0.936, 0.02) - 0.58 * pulse(0.957, 0.021);
    let stride = length / TAIL_SEGMENTS as f64;
    for i in 1..TAIL_POINTS {
        let f = (i as f64 - 0.5) / TAIL_SEGMENTS as f64;
        let yaw = lerp(
            bank * (1. + fan * (f - 0.5)),
            0.014 + 0.015 * shake + f * (0.73 + 1.7 * f + 0.85 * shake * (1. - f)),
            upright,
        );
        let pitch = lerp(
            arc + curl * (f - 0.5),
            0.908 - 0.004 * shake + f * (1.135 - f * (0.86 + 0.27 * shake)),
            upright,
        );
        // The tip trails the base as the horizontal sweep turns upward.
        let yaw = yaw - turnover * (0.02 + 0.17 * (f - 0.5));
        let pitch = pitch - turnover * (0.009 + 0.08 * (f - 0.5));
        let (dy, back) = pitch.sin_cos();
        let (side, along) = yaw.sin_cos();
        let dx = back * side;
        let p = pts[i - 1];
        pts[i] = Vec3::new(
            p.x + stride * (cs * dx + sn * dy),
            p.y + stride * (cs * dy - sn * dx),
            p.z - stride * back * along,
        );
    }
    pts
}
