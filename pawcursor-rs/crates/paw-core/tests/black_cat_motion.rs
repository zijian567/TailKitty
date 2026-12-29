//! Independent invariants for the authored black-cat poses. These do not
//! depend on the sampled regression fixtures or the rasterizer.
use paw_core::{
    clips::{evaluate_clip_pose, ClipEvalDynamics},
    rig3d::{project_rig_pose, RigPose3D, TAIL_SEGMENTS},
    species::BLACK_CAT,
    types::{ClipId, CLIP_LIST},
};
use std::f64::consts::TAU;

fn pose(clip: ClipId, u: f64) -> RigPose3D {
    evaluate_clip_pose(
        clip,
        u,
        &BLACK_CAT,
        &ClipEvalDynamics::default(),
    )
}

#[test]
fn all_clips_keep_the_tail_attached_at_full_length() {
    let cat = &BLACK_CAT;
    let length = cat.proportions.tail_length / TAIL_SEGMENTS as f64;
    for clip in CLIP_LIST {
        for frame in 0..=120 {
            let p = pose(clip.id, frame as f64 / 120.);
            let root = p.tail[0];
            assert!((root.z - p.hip.z).abs() < cat.proportions.hip_radius);
            for link in p.tail.windows(2) {
                let [a, b] = [link[0], link[1]];
                let actual = (b.x - a.x).hypot(b.y - a.y).hypot(b.z - a.z);
                assert!(
                    (actual - length).abs() < 1e-9,
                    "{:?} frame {frame}, link {actual}",
                    clip.id
                );
            }
        }
    }
}

#[test]
fn a_roll_has_no_standing_frame_at_the_seam() {
    let start = pose(ClipId::Roll, 0.);
    let end = pose(ClipId::Roll, 1.);
    for angle in [0., TAU / 8., TAU / 4.] {
        let a = project_rig_pose(&start, angle, 0., 0., 1.);
        let b = project_rig_pose(&end, angle, 0., 0., 1.);
        assert!((a.head.sx - b.head.sx).hypot(a.head.sy - b.head.sy) < 1e-6);
        assert!((a.hip.sx - b.hip.sx).hypot(a.hip.sy - b.hip.sy) < 1e-6);
    }
    for i in 0..=24 {
        let p = pose(ClipId::Roll, i as f64 / 24.);
        assert!(p.ball_curl > 0.99 && p.head.y < 12.);
    }
}

#[test]
fn spin_and_purr_preserve_turn_direction_and_recover() {
    for (clip, turns) in [(ClipId::PurrAndTurn, 1.), (ClipId::SpinAndFall, 3.)] {
        let rest = pose(clip, 1.);
        assert!((rest.spin_yaw_offset + turns * TAU).abs() < 1e-8);
        assert!(rest.belly_up.abs() < 1e-8);
    }
    assert!(pose(ClipId::SpinAndFall, 0.72).belly_up < -0.9);
    let mid = pose(ClipId::PurrAndTurn, 0.5);
    assert!((mid.spin_yaw_offset + TAU * 0.5).abs() < 0.1);
}

#[test]
fn walk_alternates_front_contact_and_tail_sway() {
    let left = pose(ClipId::Walk, 0.);
    let right = pose(ClipId::Walk, 0.5);
    assert!(left.leg_fl.paw.y > 2. && left.leg_fr.paw.y < 0.1);
    assert!(right.leg_fr.paw.y > 2. && right.leg_fl.paw.y < 0.1);
    assert!(left.tail[TAIL_SEGMENTS].x * right.tail[TAIL_SEGMENTS].x < 0.);
}
