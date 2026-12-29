//! Black cat movement is authored in ground-plane units. The tail is a chain
//! of tangents rather than independent point positions: lowering it must not
//! shorten it. The same chain can turn sideways and settle onto the ground.
use super::{bell_pulse, lerp, smoothstep, ClipId, Vec3, TAIL_POINTS, TAIL_SEGMENTS, TAU};

#[allow(clippy::too_many_arguments)]
pub(super) fn tail(
    hip: Vec3,
    length: f64,
    clip: ClipId,
    u: f64,
    phase: f64,
    lift: f64,
    lay: f64,
    wrap: f64,
    inertia: f64,
    flick: f64,
    shiver: f64,
) -> [Vec3; TAIL_POINTS] {
    let mut pts = [Vec3::default(); TAIL_POINTS];
    let run = clip == ClipId::Run;
    let curl = wrap.clamp(0.0, 1.0);
    if clip == ClipId::SpinAndFall {
        return spin::tail(hip, length, u);
    }
    let flat = lay.max(curl).clamp(0.0, 1.0);
    let low = (lay + curl).clamp(0.0, 1.0);
    let arc = if run {
        0.36
    } else {
        1.25 + (lift - 1.04) * 0.85
    };
    let stride = length / TAIL_SEGMENTS as f64;
    pts[0] = Vec3::new(
        hip.x,
        hip.y + lerp(3.2, -2.0, low),
        hip.z - lerp(5.1, 3.6, low) - curl * 0.9,
    );
    if run {
        let tuck = (u * TAU + 1.06).cos();
        pts[0] = Vec3::new(hip.x, hip.y + 1.42 + 1.34 * tuck, hip.z - 6.65 + 0.68 * tuck);
    }
    for i in 1..TAIL_POINTS {
        let f = (i as f64 - 0.5) / TAIL_SEGMENTS as f64;
        let wave = (phase - 2.2 * f).sin();
        let sway = match clip {
            ClipId::Run => (0.06 + 0.24 * f) * (u * TAU + 1.0).cos(),
            ClipId::Idle => 0.31 * (u * TAU + 1.82 - 2.0 * f).cos(),
            ClipId::Walk => 0.22 * (phase + 1.82 - 2.0 * f).sin(),
            ClipId::Stretch => 0.245 * (phase + 1.55 - 2.0 * f).cos(),
            ClipId::LeftPaw | ClipId::RightPaw | ClipId::BothPaws => {
                0.19 + 0.19 * (u * TAU).sin() + 0.08 * (2. * u * TAU).sin()
                    - 0.17 * bell_pulse(u, 0.48, 0.15)
            }
            ClipId::PurrAndTurn => 0.19 + wave * 0.12,
            _ => 0.16 + wave * 0.17,
        };
        let standing = if run {
            // Momentum travels from the pelvis to the tip with a phase delay.
            let lag = 1.12 + f * (1.95 - 0.8 * f);
            arc + 0.222 * f + (0.245 + 0.34 * f * f) * (u * TAU - lag).cos()
        } else {
            arc + (f - 0.5) * 0.85 + 0.055 * wave
        };
        let tip = f * f * (flick * 0.51 + 0.075 * shiver);
        let resting_pitch = -0.7 + 0.98 * f;
        let pitch = lerp(standing, resting_pitch, low) + tip;
        let laid_angle = lerp(-1.63 + 1.22 * f, -1.45 - 3.19 * f, curl);
        let yaw = lerp(0.0, laid_angle, flat);
        let bank = (1.0 - low) * sway + inertia.clamp(-1.0, 1.0) * f * 0.46;
        let (sn, cs) = yaw.sin_cos();
        let (rise, back) = pitch.sin_cos();
        let x = cs * bank + sn * back;
        let z = sn * bank - cs * back;
        let prev = pts[i - 1];
        let dy = stride * rise / (1.0 + bank * bank).sqrt();
        // Redistribute the blocked vertical component in the tangent plane.
        let floor = 2.25 - f * 1.4;
        let dy = dy.max(floor - prev.y).min(stride);
        let h = ((stride * stride - dy * dy).max(0.0)).sqrt() / x.hypot(z).max(1e-9);
        pts[i] = Vec3::new(prev.x + x * h, prev.y + dy, prev.z + z * h);
    }
    pts
}

/// The pelvis pushes off before the shoulders take the weight. Two small
/// vertical rebounds per stride keep the body mobile without lifting the
/// ground plane (which would lift the planted feet with it).
pub(super) fn gallop(u: f64, effort: f64, stride: f64) -> (Vec3, Vec3, [Vec3; 4]) {
    let phase = u * TAU;
    let tuck = (phase + 0.88).cos();
    let rebound = -(2.0 * phase + 0.06).sin() * (1.0 + 0.4 * effort);
    let hip = Vec3::new(0., 14.0 + 2.25 * tuck + rebound, -7.5 + 2.25 * tuck);
    let chest = Vec3::new(0., 14.5 + 2.0 * (phase - 1.88).cos() + rebound, 6.2 - 2.5 * tuck);

    let foot = |offset: f64, front: bool, side: f64| {
        let t = (u + offset).fract();
        let support = 0.275;
        let swing = ((t - support) / (1.0 - support)).max(0.0);
        let rise = (std::f64::consts::PI * swing).sin().powi(2);
        // Fold the front wrist for clearance, then let the hind paw tuck
        // under the hock as the pelvis swings through.
        let s = swing + rise * if front { -0.043 } else { (swing - 0.4) * 0.1 };
        let contact = if front { 17.8 } else { -0.32 };
        // Cubic Hermite recovery with the same backward velocity at both
        // ends as the straight stance. No speed jumps at toe-off or landing.
        let sweep = if t < support {
            -t
        } else {
            -support * (1.0 - smoothstep(0., 1., s))
                - (1.0 - support) * s * (1.0 - s) * (1.0 - 2.0 * s)
        };
        let x = if front {
            4.4 - 0.5 * rise
        } else {
            4.0 - 0.2 * rise
        };
        let lift = rise / (rise + 0.035).sqrt();
        let height = if front {
            4.75 + 1.75 * (0.5 - s)
        } else {
            4.4 - 3.6 * (0.5 - s)
        };
        let y = lift * (height + effort * 0.85);
        let z = contact + (stride - 1.0) * 8.0 + super::GALLOP_STRIDE * stride * sweep;
        Vec3::new(side * x, y, z)
    };
    // The right paw leads at the front, the left paw leads at the rear.
    let paws = [
        foot(0.50, true, -1.),
        foot(0.58, true, 1.),
        foot(0.015, false, -1.),
        foot(0.945, false, 1.),
    ];
    (hip, chest, paws)
}

/// Progressive reach keeps a paw readable against the shoulder during the wind-up.
pub(super) fn strike(u: f64, side: f64, both: bool, rest: Vec3) -> Vec3 {
    let peak = if both { 0.285 } else { 0.24 };
    let lift = smoothstep(0.045, peak, u) * (1. - smoothstep(peak, 0.4, u));
    let tap = smoothstep(peak, 0.4, u) * (1. - smoothstep(0.52, 0.93, u));
    let kick = bell_pulse(u, 0.7, 0.13);
    Vec3::new(
        side * (rest.x.abs() + lift * 13.3 + tap * if both { -2.6 } else { -1.0 }),
        rest.y + lift * 26.5 + kick * 3.5,
        rest.z + 2.8 * lift + (if both { 24.0 } else { 22.4 } - rest.z) * tap,
    )
}

pub(super) mod spin;
