use paw_core::{
    clips::{evaluate_clip_pose, ClipEvalDynamics},
    controller::PetController,
    rig3d::{project_rig_pose, sin_pitch, RigPose3D, Vec3, TAIL_SEGMENTS},
    species::{BLACK_CAT, RENDER_SCALE},
    types::ClipId,
};
use std::f64::consts::FRAC_PI_4;

fn run(u: f64, stride: f64, effort: f64) -> RigPose3D {
    evaluate_clip_pose(
        ClipId::Run,
        u,
        &BLACK_CAT,
        &ClipEvalDynamics {
            run_overdrive: Some(effort),
            stride_scale: Some(stride),
            ..Default::default()
        },
    )
}

fn feet(pose: &RigPose3D) -> [(Vec3, bool); 4] {
    [
        (pose.leg_fl.paw, pose.grounded.fl),
        (pose.leg_fr.paw, pose.grounded.fr),
        (pose.leg_bl.paw, pose.grounded.bl),
        (pose.leg_br.paw, pose.grounded.br),
    ]
}

#[test]
fn gallop_alternates_leading_feet_and_has_two_airborne_beats() {
    let contacts = |u| feet(&run(u, 1., 0.)).map(|(_, grounded)| grounded);
    assert_eq!(contacts(0.), [false, false, true, false]);
    assert_eq!(contacts(0.3), [false, false, false, true]);
    assert_eq!(contacts(0.38), [false; 4]);
    assert_eq!(contacts(0.45), [false, true, false, false]);
    assert_eq!(contacts(0.74), [true, false, false, false]);
    assert_eq!(contacts(0.88), [false; 4]);
}

#[test]
fn gallop_stance_matches_travel_and_swings_continuously() {
    for (stride, effort) in [(1., 0.), (1.35, 1.)] {
        let mut prev = run(1., stride, effort);
        for sample in 0..=512 {
            let pose = run(sample as f64 / 512., stride, effort);
            for ((paw, down), (last, was_down)) in feet(&pose).into_iter().zip(feet(&prev)) {
                assert!((paw.z - last.z).hypot(paw.y - last.y) < 0.28);
                if down {
                    assert!((paw.y + pose.jump_elevation).abs() < 1e-7);
                    if was_down && sample > 0 {
                        let dz = last.z - paw.z;
                        assert!(
                            (dz - 50. * stride / 512.).abs() < 1e-7,
                            "support drift {dz}"
                        );
                    }
                }
            }
            prev = pose;
        }
    }
}

#[test]
fn gallop_loop_closes_in_all_eight_views() {
    let a = run(0., 1., 0.);
    let b = run(1., 1., 0.);
    for view in 0..8 {
        let project = |pose| project_rig_pose(pose, view as f64 * FRAC_PI_4, 0., 0., 1.);
        let start = project(&a);
        let end = project(&b);
        for (p, q) in [
            (start.head, end.head),
            (start.chest, end.chest),
            (start.hip, end.hip),
            (start.tail[TAIL_SEGMENTS], end.tail[TAIL_SEGMENTS]),
            (start.leg_fl.paw, end.leg_fl.paw),
            (start.leg_br.paw, end.leg_br.paw),
        ] {
            assert!((p.sx - q.sx).hypot(p.sy - q.sy) < 1e-7);
        }
    }
}

#[test]
fn pursuit_keeps_a_planted_paw_in_place() {
    for view in 0..8 {
        let (sin, cos) = (view as f64 * FRAC_PI_4).sin_cos();
        let mut pet = PetController::new(300., 400., 10);
        let mut prev = [None::<(f64, f64)>; 4];
        let mut contacts = 0;
        let scale = RENDER_SCALE;
        for f in 1..=240 {
            let t = f as f64 / 120.;
            let now = 1_000. + t * 1_000.;
            pet.set_cursor_target(
                300. + 500. * t * cos,
                400. + 500. * t * sin * sin_pitch(),
                now,
            );
            let pose = pet.step(1. / 120., now, None);
            if f < 120 {
                continue;
            }
            assert_eq!(pet.get_active_clip(), ClipId::Run);
            let project = project_rig_pose(&pose, pet.facing_angle, pet.x, pet.y, scale);
            for (k, (paw, grounded)) in feet(&pose).into_iter().enumerate() {
                if grounded {
                    assert!(paw.y.abs() < 1e-6, "paw {k} lifted on frame {f}");
                    let screen = project.project_ground(paw);
                    if let Some((x, y)) = prev[k] {
                        let error = (screen.sx - x).hypot(screen.sy - y);
                        assert!(error < 0.1, "frame {f} paw {k} moved {error}");
                        contacts += 1;
                    }
                    prev[k] = Some((screen.sx, screen.sy));
                } else {
                    prev[k] = None;
                }
            }
        }
        assert!(contacts > 80);
    }
}
