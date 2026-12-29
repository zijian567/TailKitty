use paw_core::{
    controller::{GrabOptions, PetController, SoundEvent},
    rig3d::{project_rig_pose, sin_pitch},
    species::{BLACK_CAT, RENDER_SCALE},
    types::ClipId,
};

const DT: f64 = 1.0 / 60.0;

/// A 300 ms sweep, followed by a stationary cursor. Feed only changed OS samples.
fn sweep(dx: f64, dy: f64, speed: f64, click: Option<i32>) -> PetController {
    let mut cat = PetController::new(300.0, 400.0, 10);
    cat.settings.follow_speed = speed;
    cat.set_cursor_target(300.0, 400.0, 1000.0);
    for frame in 1..=18 {
        let now = 1000.0 + frame as f64 * DT * 1000.0;
        let x = 300.0 + dx * frame as f64 / 18.0;
        let y = 400.0 + dy * frame as f64 / 18.0;
        cat.set_cursor_target(x, y, now);
        if let (18, Some(button)) = (frame, click) {
            cat.on_mouse_down(button, x, y, now);
        }
        cat.step(DT, now, None);
    }
    cat
}

#[test]
fn pursuit_bounds_lag_then_turns_around_the_pointer() {
    for (distance, gap) in [(240.0, 66.6), (600.0, 88.0), (1200.0, 88.0)] {
        let mut cat = sweep(distance, 0.0, 1.0, None);
        assert!((cat.target_x - cat.x - gap).abs() < 1.0);
        for f in 1..=120 {
            cat.step(DT, 1300.0 + f as f64 * DT * 1000.0, None);
            let dx = cat.target_x - cat.x;
            let dz = (cat.target_y - cat.y) / sin_pitch();
            if f >= 10 {
                assert!((dx.hypot(dz) - 48.5).abs() < 0.5, "lost reach at {f}");
            }
            if f == 14 {
                assert!((dx - 48.5).abs() < 0.5);
            }
        }
        assert!(cat.x > cat.target_x && cat.y < cat.target_y);
    }
    let fast = sweep(600.0, 0.0, 2.0, None);
    assert!(fast.target_x - fast.x < 80.0);
    for dy in [600.0, -600.0] {
        let mut cat = sweep(0.0, dy, 1.0, None);
        for f in 1..=14 {
            cat.step(DT, 1300.0 + f as f64 * DT * 1000.0, None);
        }
        assert!(((cat.target_y - cat.y).abs() - 18.0).abs() < 0.5);
    }
}

#[test]
fn click_starts_now_and_emits_one_tap_at_projected_contact() {
    let scale = RENDER_SCALE;
    for (button, clip) in [
        (0, ClipId::LeftPaw),
        (1, ClipId::BothPaws),
        (2, ClipId::RightPaw),
    ] {
        for (dx, dy) in [
            (1200., 0.),
            (0., -600.),
            (0., 600.),
            (-600., 0.),
            (-480., -240.),
        ] {
            let mut cat = sweep(dx, dy, 1.0, Some(button));
            assert_eq!(cat.get_active_clip(), clip);
            assert!(cat.click_ripples.is_empty());
            assert!(cat.drain_sound_events().next().is_none());
            let mut taps = Vec::new();
            for f in 1..=30 {
                let pose = cat.step(DT, 1300.0 + f as f64 * DT * 1000.0, None);
                for sound in cat.drain_sound_events() {
                    if matches!(sound, SoundEvent::PawTap { .. }) {
                        taps.push(f);
                    }
                }
                if f < 10 {
                    assert!(cat.click_ripples.is_empty());
                    assert!(pose.vfx.paw_impact.is_none());
                } else if f == 10 {
                    assert_eq!(cat.click_ripples.len(), 1);
                    let point = (cat.target_x, cat.target_y);
                    assert_eq!(pose.vfx.paw_impact.unwrap().world_hit, Some(point));
                    let rig = project_rig_pose(&pose, cat.facing_angle, cat.x, cat.y, scale);
                    let left = rig.leg_fl.paw;
                    let right = rig.leg_fr.paw;
                    let (x, y) = match button {
                        0 => (left.sx, left.sy),
                        1 => ((left.sx + right.sx) / 2., (left.sy + right.sy) / 2.),
                        _ => (right.sx, right.sy),
                    };
                    let miss = (x - point.0).hypot(y - point.1);
                    assert!(miss < 1.0, "{clip:?} ({dx}, {dy}) missed by {miss}");
                }
            }
            assert_eq!(taps, [10]);
        }
    }
}

#[test]
fn drag_and_scroll_cancel_pending_impact() {
    for drag in [false, true] {
        let mut cat = sweep(600.0, 0.0, 1.0, Some(0));
        if drag {
            cat.start_grab((910.0, 400.0), GrabOptions::default());
        } else {
            cat.on_scroll(120.0, 1301.0);
        }
        for f in 1..=30 {
            let pose = cat.step(DT, 1300.0 + f as f64 * DT * 1000.0, None);
            assert!(pose.vfx.paw_impact.is_none());
            assert!(cat.click_ripples.is_empty());
            assert!(!cat
                .drain_sound_events()
                .any(|e| matches!(e, SoundEvent::PawTap { .. })));
        }
    }
}

#[test]
fn slow_reversal_then_a_single_sample_after_sleep() {
    let mut cat = sweep(600.0, 0.0, 1.0, None);
    for f in 1..=60 {
        let t = 1300.0 + f as f64 * DT * 1000.0;
        cat.set_cursor_target(900.0 - f as f64 * 4.0, 400.0, t);
        cat.step(DT, t, None);
    }
    assert!(cat.x > cat.target_x && cat.facing_angle.cos() < -0.95);
    for f in 1..=180 {
        cat.step(0.05, 2300.0 + f as f64 * 50.0, None);
    }
    assert_eq!(cat.get_active_clip(), ClipId::Sleep);
    cat.set_cursor_target(1500.0, 400.0, 11301.0);
    cat.step(DT, 11301.0 + 1000.0 * DT, None);
    assert_eq!(cat.get_active_clip(), ClipId::Run);
    assert!((cat.x - cat.target_x).abs() < 90.0);
}

#[test]
fn rest_counts_stationary_pointer_time_including_turns_and_respects_settings() {
    for wait in [0.5, 1.0, 1.6, 4.5] {
        let mut cat = sweep(600.0, 0.0, 1.0, None);
        cat.settings.idle_sleep_seconds = wait;
        let mut lie = None;
        let mut asleep = None;
        for f in 1..=420 {
            let elapsed = f as f64 * DT;
            cat.step(DT, 1300.0 + elapsed * 1000.0, None);
            if cat.get_active_clip() == ClipId::LieDown {
                lie.get_or_insert(elapsed);
            }
            if cat.get_active_clip() == ClipId::Sleep {
                asleep = Some(elapsed);
                break;
            }
        }
        assert!((lie.unwrap() - wait - 0.6).abs() < 0.04);
        assert!((asleep.unwrap() - wait - 2.12).abs() < 0.04);
    }
}

#[test]
fn tail_links_keep_their_length_through_rest_click_and_drag_blends() {
    let mut cat = sweep(600.0, 0.0, 1.0, None);
    let length = BLACK_CAT.proportions.tail_length;
    for f in 1..=360 {
        let t = 1300.0 + f as f64 * DT * 1000.0;
        match f {
            270 => {
                assert_eq!(cat.get_active_clip(), ClipId::Sleep);
                cat.set_cursor_target(880.0, 400.0, t);
                cat.on_mouse_down(0, 880.0, 400.0, t);
                assert_eq!(cat.get_active_clip(), ClipId::LeftPaw);
            }
            280 => assert!(cat.start_grab((860.0, 390.0), GrabOptions::default())),
            298 => cat.end_grab(None),
            _ => {}
        }
        let pose = cat.step(DT, t, None);
        let stride = length / (pose.tail.len() - 1) as f64;
        for link in pose.tail.windows(2) {
            let (a, b) = (link[0], link[1]);
            let actual = (a.x - b.x).hypot(a.y - b.y).hypot(a.z - b.z);
            assert!((actual - stride).abs() < 1e-8, "frame {f} length {actual}");
        }
    }
}

#[test]
fn queued_clicks_keep_distinct_paw_contacts_at_their_own_coordinates() {
    let mut cat = sweep(600.0, 0.0, 1.0, Some(0));
    let mut points = Vec::new();
    for frame in 1..=60 {
        let now = 1300.0 + frame as f64 * DT * 1000.0;
        if frame == 2 {
            cat.on_mouse_down(2, 200.0, 380.0, now);
        }
        let pose = cat.step(DT, now, None);
        for event in cat.drain_sound_events() {
            if let SoundEvent::PawTap { side } = event {
                let hit = pose.vfx.paw_impact.unwrap();
                assert_eq!(hit.side, side);
                points.push(hit.world_hit.unwrap());
            }
        }
    }
    assert_eq!(points, [(900.0, 400.0), (200.0, 380.0)]);
}

#[test]
fn short_strokes_purr_and_forceful_strokes_spin() {
    for (width, duration, expected) in [
        (3.0, 10, None),
        (12.0, 10, Some(ClipId::PurrAndTurn)),
        (80.0, 5, None),
        (100.0, 6, None),
        (100.0, 5, Some(ClipId::SpinAndFall)),
        (100.0, 4, Some(ClipId::SpinAndFall)),
    ] {
        let mut cat = PetController::new(300.0, 400.0, 10);
        cat.set_cursor_target(300.0, 400.0, 1000.0);
        let mut gesture = None;
        for frame in 1..=7 * duration {
            let now = 1350.0 + frame as f64 * DT * 1000.0;
            let offset = (frame % (2 * duration) - duration as i32).abs() as f64;
            let x = 300.0 + width * (1.0 - offset / duration as f64);
            cat.set_cursor_target(x, 400.0, now);
            cat.step(DT, now, None);
            let clip = cat.get_active_clip();
            if matches!(clip, ClipId::PurrAndTurn | ClipId::SpinAndFall) {
                if clip == ClipId::SpinAndFall {
                    // With a 350 ms pause, the first stroke is too slow to count.
                    assert_eq!(frame, 5 * duration + 1);
                }
                gesture = Some(clip);
                break;
            }
        }
        assert_eq!(gesture, expected, "{width} px per {duration} frames");
    }
}

#[test]
fn circling_the_cursor_does_not_trigger_stroke_gestures() {
    for hz in [60, 120, 240] {
        let mut cat = PetController::new(300.0, 400.0, 10);
        for frame in 0..hz * 10 {
            let t = f64::from(frame) / f64::from(hz);
            let now = 2000.0 + 1000.0 * t;
            let (s, c) = (t * 5.0).sin_cos();
            cat.set_cursor_target(300.0 + c * 160.0, 400.0 + s * 90.0, now);
            cat.step(1.0 / f64::from(hz), now, None);
            assert!(
                !matches!(cat.get_active_clip(), ClipId::PurrAndTurn | ClipId::SpinAndFall),
                "false gesture at {hz} Hz, frame {frame}"
            );
        }
    }
}

#[test]
fn a_halt_finishes_the_stride_before_returning_to_idle() {
    // At 60 Hz the reference eases from run to walk at frames 25/27,
    // then to idle at frames 35/37. Frame 18 is the last motion sample.
    for (distance, walk, idle) in [(240., 25, 35), (600., 27, 37)] {
        let mut cat = sweep(distance, 0., 1., None);
        assert_eq!(cat.get_active_clip(), ClipId::Run);
        let mut first_walk = None;
        let mut first_idle = None;
        for frame in 19_i32..=42 {
            cat.step(DT, 1000. + frame as f64 * DT * 1000., None);
            match cat.get_active_clip() {
                ClipId::Walk if first_walk.is_none() => first_walk = Some(frame),
                ClipId::Idle if first_idle.is_none() => first_idle = Some(frame),
                _ => {}
            }
        }
        assert!(first_walk.unwrap().abs_diff(walk) <= 1);
        assert!(first_idle.unwrap().abs_diff(idle) <= 1);
    }
}

#[test]
fn moving_pointer_does_not_pull_the_cat_out_of_its_recovery() {
    for hz in [60, 120] {
        let mut cat = PetController::new(300., 400., 10);
        cat.set_cursor_target(300., 400., 1000.);
        cat.trigger_direct_drag_spin(1000.);
        let anchor = (cat.x, cat.y);
        let dt = 1. / f64::from(hz);
        let duration = ClipId::SpinAndFall.meta().duration;
        let frames = (duration / dt).round() as i32;
        for frame in 1..frames {
            let now = 1000. + frame as f64 * dt * 1000.;
            if frame == hz * 2 {
                cat.set_cursor_target(700., 450., now);
            }
            let p = cat.step(dt, now, None);
            assert_eq!(cat.get_active_clip(), ClipId::SpinAndFall);
            assert!(
                (cat.x - anchor.0).hypot(cat.y - anchor.1) < 0.01,
                "early pursuit at {frame}/{frames}"
            );
            if frame > hz * 3 {
                assert!(p.gaze_x.abs() + p.gaze_y.abs() < 0.001);
            }
        }
        for f in frames..frames + hz / 6 {
            cat.step(dt, 1000. + f as f64 * dt * 1000., None);
        }
        assert_ne!(cat.get_active_clip(), ClipId::SpinAndFall);
        assert!(cat.x > 350., "the last target must survive the recovery");
    }
}
