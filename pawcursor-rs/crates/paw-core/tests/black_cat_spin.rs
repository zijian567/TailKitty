//! Regression checks for the spin in projected space, independent of the golden poses.
use paw_core::{
    clips::{evaluate_clip_pose, ClipEvalDynamics},
    controller::PetController,
    rig3d::{project_rig_pose, RigPose3D, TAIL_SEGMENTS},
    species::BLACK_CAT,
    types::ClipId,
};
use std::f64::consts::FRAC_PI_4;

fn pose(u: f64) -> RigPose3D {
    evaluate_clip_pose(
        ClipId::SpinAndFall,
        u,
        &BLACK_CAT,
        &ClipEvalDynamics::default(),
    )
}

#[test]
fn spin_brakes_then_rolls_onto_the_back_and_recovers() {
    // The tail sweeps out on the spin and reverses as the cat brakes.
    assert!(pose(0.2).tail[TAIL_SEGMENTS].x > 8.);
    assert!(pose(0.45).tail[TAIL_SEGMENTS].x < -8.);

    for direction in 0..8 {
        let angle = direction as f64 * FRAC_PI_4;
        let height = |u| {
            let p = pose(u);
            let rig = project_rig_pose(&p, angle, 0., 0., 1.);
            let above_floor = |point| rig.project_ground(point).sy - rig.project_local(point).sy;
            (
                above_floor(p.head),
                above_floor(p.leg_fl.paw),
                above_floor(p.tail[TAIL_SEGMENTS]),
            )
        };
        // A brief rebound precedes the supine hold. The tail stays down
        // and the upper forepaw is clearly higher than the head.
        assert!(height(0.614).0 > height(0.56).0 + 1.);
        for u in [0.65, 0.72, 0.80] {
            let (head, paw, tail) = height(u);
            assert!(paw > head + 8. && tail > 0. && tail < head);
        }
        let (head, paw, tail) = height(1.);
        assert!(tail > head && head > 20. && paw.abs() < 1e-6);
    }
}

#[test]
fn supine_paws_have_distinct_heights_and_reverse_depth_across_views() {
    for u in [0.62, 0.68, 0.72, 0.8] {
        let p = pose(u);
        let front = project_rig_pose(&p, FRAC_PI_4, 0., 0., 1.);
        let back = project_rig_pose(&p, 5. * FRAC_PI_4, 0., 0., 1.);
        let height = |point| front.project_ground(point).sy - front.project_local(point).sy;
        let [fl, fr, bl, br] = [p.leg_fl.paw, p.leg_fr.paw, p.leg_bl.paw, p.leg_br.paw];
        assert!(height(fl) > height(fr) + 6.);
        assert!(height(bl) > height(br) + 4.);
        for (fore, hind) in [(fl, bl), (fr, br)] {
            assert!(front.project_local(fore).depth > front.project_local(hind).depth);
            assert!(back.project_local(fore).depth < back.project_local(hind).depth);
        }
    }
}

#[test]
fn spin_transfers_weight_to_one_side_before_the_tail_springs_up() {
    let contact = |u| {
        let g = pose(u).grounded;
        [g.fl, g.fr, g.bl, g.br]
    };
    assert_eq!(contact(0.425), [true, false, true, false]);
    assert_eq!(contact(0.53), [false, true, false, true]);
    assert_eq!(contact(0.72), [false; 4]);
    assert_eq!(contact(0.88), [false, true, false, true]);
    assert_eq!(contact(0.92), [true; 4]);

    let tip_height = |u| {
        let p = pose(u);
        let rig = project_rig_pose(&p, FRAC_PI_4, 0., 0., 1.);
        let tip = p.tail[TAIL_SEGMENTS];
        rig.project_ground(tip).sy - rig.project_local(tip).sy
    };
    assert!(tip_height(0.85) < 6.);
    assert!(tip_height(0.9) > 22.);
}

#[test]
fn skull_rebounds_then_unrolls_before_the_ears_shake() {
    // Track the skull centre in facing coordinates, independently of body rotation.
    for (frame, x, height, z, pitch) in [
        (27, 15.6, 11.8, 8.1, -0.38),
        (30, 8.44, 14.8, 14.6, -0.98),
        (35, 10.8, 13.2, 12.94, -1.12),
        (41, 15.7, 13.7, 7.13, -0.75),
        (42, 11.0, 13.3, 7.5, -0.37),
        (43, 4.0, 18.0, 9.5, -0.18),
    ] {
        let p = pose((frame - 1) as f64 / 47.);
        let right = project_rig_pose(&p, 0., 0., 0., 1.);
        let down = project_rig_pose(&p, FRAC_PI_4 * 2., 0., 0., 1.);
        let h = (right.project_ground(p.head).sy - right.head.sy) / paw_core::rig3d::cos_pitch();
        assert!((down.head.sx + x).abs() < 0.25, "x at {frame}");
        assert!((h - height).abs() < 0.25, "height at {frame}");
        assert!((right.head.sx - z).abs() < 0.25, "z at {frame}");
        assert!((p.head_pitch - pitch).abs() < 0.04, "pitch at {frame}");
    }
    let down = pose(0.7);
    let up = pose(1.);
    assert!(down.tumble_brace > 0.99 && up.tumble_brace > 0.99);
    assert!(up.head_pitch.abs() + up.head_yaw.abs() + up.head_roll.abs() < 1e-6);
    assert!(pose(0.916).head_roll > 0.1 && pose(0.958).head_roll < -0.1);
}

#[test]
fn hind_pad_curls_once_during_the_first_rebound() {
    let start = pose(0.62);
    let peak = pose(0.65);
    assert_eq!(start.tumble_rebound, 0.);
    assert_eq!(peak.tumble_rebound, 1.);
    assert!((paw_core::rig3d::blend_poses(&start, &peak, 0.5).tumble_rebound - 0.5).abs() < 1e-6);
    let mut last = 0.;
    for n in 0..=1000 {
        let u = n as f64 / 1000.;
        let curl = pose(u).tumble_rebound;
        assert!((0.0..=1.0).contains(&curl));
        if !(0.62..0.68).contains(&u) {
            assert_eq!(curl, 0.);
        }
        assert!(if u <= 0.65 {
            curl >= last
        } else {
            curl <= last
        });
        assert!((curl - last).abs() < 0.09);
        last = curl;
    }
}

#[test]
fn hips_and_shoulders_rise_together_over_planted_feet() {
    let mut previous = pose(0.92);
    for n in 1..=16 {
        let p = pose(0.92 + 0.08 * n as f64 / 16.);
        assert!(p.hip.y > previous.hip.y && p.chest.y > previous.chest.y);
        assert!((0.6..1.2).contains(&(p.chest.y - p.hip.y)));
        for leg in [p.leg_fl, p.leg_fr, p.leg_bl, p.leg_br] {
            assert!(leg.paw.y.abs() < 1e-6);
        }
        previous = p;
    }
    assert!((previous.hip.y - 14.).abs() < 0.3);
    assert!((previous.chest.y - 14.8).abs() < 0.3);
}

#[test]
fn torso_relaxes_during_the_crossfade_to_idle() {
    for hz in [60, 120] {
        let mut cat = PetController::new(300., 400., 10);
        cat.set_cursor_target(300., 400., 1000.);
        cat.trigger_direct_drag_spin(1000.);
        let dt = 1. / hz as f64;
        let duration = ClipId::SpinAndFall.meta().duration;
        let mut previous = None::<RigPose3D>;
        for frame in 1..=((duration + 0.25) / dt).ceil() as usize {
            let t = frame as f64 * dt;
            let p = cat.step(dt, 1000. + 1000. * t, None);
            if t < duration - 0.1 {
                continue;
            }
            let brace = p.tumble_brace;
            if cat.get_active_clip() == ClipId::SpinAndFall {
                assert!(brace > 0.99);
                if t > duration - 0.06 {
                    assert!(p.tumble_recovery > 0.99);
                }
            }
            if let Some(prev) = previous {
                // The 200 ms ease-out peaks near 9.4 units/s. Include
                // rounding at the endpoint of the quintic blend.
                let release = prev.tumble_brace - brace;
                assert!((-1e-9..=10. * dt).contains(&release));
                assert!((p.tumble_recovery - prev.tumble_recovery).abs() < 10. * dt);
                assert!((p.hip.y - prev.hip.y).abs() < 16. * dt);
                assert!((p.chest.y - prev.chest.y).abs() < 16. * dt);
            }
            previous = Some(p);
        }
        assert_eq!(cat.get_active_clip(), ClipId::Idle);
        assert_eq!(previous.as_ref().unwrap().tumble_recovery, 0.);
        assert_eq!(previous.unwrap().tumble_brace, 0.);
    }
}

#[test]
fn tail_sweeps_past_rest_then_curls_back_over_the_haunch() {
    let rest = pose(1.);
    let root = rest.tail[0];
    let tip = rest.tail[TAIL_SEGMENTS];
    assert!(root.y > rest.hip.y + 1.5 && root.z < rest.hip.z - 6.5);
    // From either side the tail should round towards the body at the top.
    let bend = rest.tail[3 * TAIL_SEGMENTS / 4];
    assert!(rest.tail.windows(2).all(|pair| pair[1].y > pair[0].y));
    assert!(tip.z > bend.z + 0.5);
    // The sideways flick crosses the resting position before settling.
    assert!(pose(0.936).tail[TAIL_SEGMENTS].x > tip.x + 2.);
    assert!(pose(0.957).tail[TAIL_SEGMENTS].x < tip.x - 1.);
}
