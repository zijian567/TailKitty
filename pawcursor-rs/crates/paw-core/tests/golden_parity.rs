//! M3 Golden Parity & Complete Historical Regression Suite for `paw-core`.
//! Covers:
//! - Bit-exact `Mulberry32`, 80 clip poses (`< 1e-6`), 40 8-dir projections (`< 1e-6`), 5 blends (`< 1e-6`)
//! - Full 1,000-frame multi-input `PetController` + `YarnBallPhysics` replay (`< 1e-4` across >=380 snapshots)
//! - Non-finite rejection (P1-15), exact ES262 `js_round` (P1-05), F4 velocity `<5%` across 50–2000px/s (P1-09)
//! - Micro-scroll & preemption invariance (P1-10), clock regression across all transients (P1-11)
//! - Pause input isolation (P1-12), NaN/`dt<=0` guards (P1-13), strict hex validation (P1-14)
//! - All historical TS invariants (P0-01/02, P1-02..15, M0-01..04, M2-01 full-state 5,000-frame bit-exact!)

use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
use paw_core::controller::{GrabOptions, GrabSource, PetController};
use paw_core::rig3d::{
    blend_poses, project_rig_pose, solve_two_bone_ik, unproject_screen_to_local, LimbChain3D,
    RigPose3D, Vec3,
};
use paw_core::species::{BLACK_CAT, BLACK_CAT_ID};
use paw_core::types::{
    angle_to_direction8, js_round, ActionTriggerId, ClipId, Direction8, Mulberry32, PetSettings,
};
use paw_core::yarn::{YarnBallPhysics, YarnDragMode};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden")
        .join(name)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackedLimb {
    hip: [f64; 3],
    knee: [f64; 3],
    paw: [f64; 3],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackedGrounded {
    fl: bool,
    fr: bool,
    bl: bool,
    br: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackedVfx {
    has_paw_impact: bool,
    paw_side: Option<String>,
    paw_progress: Option<f64>,
    world_hit: Option<[f64; 2]>,
    dizzy_stars: Option<f64>,
    purr_hearts: Option<f64>,
    sleep_zzz: Option<f64>,
    speech_progress: Option<f64>,
    speech_loud: Option<bool>,
    speech_custom_text: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackedPose {
    hip: [f64; 3],
    spine: [f64; 3],
    chest: [f64; 3],
    neck: [f64; 3],
    head: [f64; 3],
    head_pitch: f64,
    head_yaw: f64,
    head_roll: f64,
    gaze_x: f64,
    gaze_y: f64,
    ear_l_base: [f64; 3],
    ear_l_tip: [f64; 3],
    ear_r_base: [f64; 3],
    ear_r_tip: [f64; 3],
    tail: Vec<[f64; 3]>,
    #[serde(rename = "legFL")]
    leg_fl: PackedLimb,
    #[serde(rename = "legFR")]
    leg_fr: PackedLimb,
    #[serde(rename = "legBL")]
    leg_bl: PackedLimb,
    #[serde(rename = "legBR")]
    leg_br: PackedLimb,
    grounded: PackedGrounded,
    eye_state: String,
    eye_open: f64,
    eye_happy: f64,
    eye_dizzy: f64,
    eye_squint: f64,
    pupil_scale: f64,
    dizzy_phase: f64,
    mouth_open: f64,
    ball_curl: f64,
    roll_pitch: f64,
    belly_up: f64,
    spin_yaw_offset: f64,
    jump_elevation: f64,
    squash_y: f64,
    spinner_alpha: f64,
    spinner_phase: f64,
    vfx: PackedVfx,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClipPoseRecord {
    species_id: String,
    clip_id: String,
    phase: f64,
    pose: PackedPose,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectionRecord {
    angle_rad: f64,
    clip_id: String,
    phase: f64,
    center_x: f64,
    ground_y: f64,
    scale: f64,
    head: [f64; 3],
    hip: [f64; 3],
    #[serde(rename = "pawFL")]
    paw_fl: [f64; 3],
    tail_tip: [f64; 3],
    ground_head: [f64; 3],
    #[serde(rename = "groundPawFL")]
    ground_paw_fl: [f64; 3],
    #[serde(rename = "unprojectPawFL")]
    unproject_paw_fl: [f64; 2],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlendRecord {
    from_clip: String,
    from_phase: f64,
    to_clip: String,
    to_phase: f64,
    u: f64,
    pose: PackedPose,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClipsSpeciesGolden {
    mulberry32_check: Vec<f64>,
    clip_poses: Vec<ClipPoseRecord>,
    projections: Vec<ProjectionRecord>,
    blends: Vec<BlendRecord>,
}

/// Strictly asserts finiteness BEFORE error aggregation (P1-15: NaN can NEVER be hidden by `f64::max`!).
fn check_scalar(got: f64, want: f64, tol: f64, ctx: &str) -> f64 {
    assert!(got.is_finite(), "{ctx}: got non-finite value {got}");
    assert!(want.is_finite(), "{ctx}: reference non-finite value {want}");
    let e = (got - want).abs();
    assert!(
        e <= tol,
        "{ctx}: got={got:.9} want={want:.9} err={e:.3e} > tol={tol:.1e}"
    );
    e
}

fn check_vec3(got: Vec3, want: [f64; 3], tol: f64, ctx: &str) -> f64 {
    let ex = check_scalar(got.x, want[0], tol, &format!("{ctx}.x"));
    let ey = check_scalar(got.y, want[1], tol, &format!("{ctx}.y"));
    let ez = check_scalar(got.z, want[2], tol, &format!("{ctx}.z"));
    ex.max(ey).max(ez)
}

fn check_limb(got: LimbChain3D, want: &PackedLimb, tol: f64, ctx: &str) -> f64 {
    let e1 = check_vec3(got.hip, want.hip, tol, &format!("{ctx}.hip"));
    let e2 = check_vec3(got.knee, want.knee, tol, &format!("{ctx}.knee"));
    let e3 = check_vec3(got.paw, want.paw, tol, &format!("{ctx}.paw"));
    e1.max(e2).max(e3)
}

fn check_opt_scalar(got: Option<f64>, want: Option<f64>, tol: f64, ctx: &str) -> f64 {
    match (got, want) {
        (None, None) => 0.0,
        (Some(g), Some(w)) => check_scalar(g, w, tol, ctx),
        _ => panic!("{ctx}: option mismatch got={got:?} want={want:?}"),
    }
}

fn check_pose(got: &RigPose3D, want: &PackedPose, tol: f64, ctx: &str) -> f64 {
    let mut max_e = 0.0f64;
    max_e = max_e.max(check_vec3(got.hip, want.hip, tol, &format!("{ctx}.hip")));
    max_e = max_e.max(check_vec3(got.spine, want.spine, tol, &format!("{ctx}.spine")));
    max_e = max_e.max(check_vec3(got.chest, want.chest, tol, &format!("{ctx}.chest")));
    max_e = max_e.max(check_vec3(got.neck, want.neck, tol, &format!("{ctx}.neck")));
    max_e = max_e.max(check_vec3(got.head, want.head, tol, &format!("{ctx}.head")));
    max_e = max_e.max(check_scalar(got.head_pitch, want.head_pitch, tol, &format!("{ctx}.headPitch")));
    max_e = max_e.max(check_scalar(got.head_yaw, want.head_yaw, tol, &format!("{ctx}.headYaw")));
    max_e = max_e.max(check_scalar(got.head_roll, want.head_roll, tol, &format!("{ctx}.headRoll")));
    max_e = max_e.max(check_scalar(got.gaze_x, want.gaze_x, tol, &format!("{ctx}.gazeX")));
    max_e = max_e.max(check_scalar(got.gaze_y, want.gaze_y, tol, &format!("{ctx}.gazeY")));
    max_e = max_e.max(check_vec3(got.ear_l_base, want.ear_l_base, tol, &format!("{ctx}.earLBase")));
    max_e = max_e.max(check_vec3(got.ear_l_tip, want.ear_l_tip, tol, &format!("{ctx}.earLTip")));
    max_e = max_e.max(check_vec3(got.ear_r_base, want.ear_r_base, tol, &format!("{ctx}.earRBase")));
    max_e = max_e.max(check_vec3(got.ear_r_tip, want.ear_r_tip, tol, &format!("{ctx}.earRTip")));
    assert_eq!(got.tail.len(), want.tail.len(), "{ctx}.tail.len");
    for (i, w) in want.tail.iter().enumerate() {
        max_e = max_e.max(check_vec3(got.tail[i], *w, tol, &format!("{ctx}.tail[{i}]")));
    }
    max_e = max_e.max(check_limb(got.leg_fl, &want.leg_fl, tol, &format!("{ctx}.legFL")));
    max_e = max_e.max(check_limb(got.leg_fr, &want.leg_fr, tol, &format!("{ctx}.legFR")));
    max_e = max_e.max(check_limb(got.leg_bl, &want.leg_bl, tol, &format!("{ctx}.legBL")));
    max_e = max_e.max(check_limb(got.leg_br, &want.leg_br, tol, &format!("{ctx}.legBR")));
    assert_eq!(got.grounded.fl, want.grounded.fl, "{ctx}.grounded.fl");
    assert_eq!(got.grounded.fr, want.grounded.fr, "{ctx}.grounded.fr");
    assert_eq!(got.grounded.bl, want.grounded.bl, "{ctx}.grounded.bl");
    assert_eq!(got.grounded.br, want.grounded.br, "{ctx}.grounded.br");
    assert_eq!(got.eye_state.as_str(), want.eye_state, "{ctx}.eyeState");
    max_e = max_e.max(check_scalar(got.eye_open, want.eye_open, tol, &format!("{ctx}.eyeOpen")));
    max_e = max_e.max(check_scalar(got.eye_happy, want.eye_happy, tol, &format!("{ctx}.eyeHappy")));
    max_e = max_e.max(check_scalar(got.eye_dizzy, want.eye_dizzy, tol, &format!("{ctx}.eyeDizzy")));
    max_e = max_e.max(check_scalar(got.eye_squint, want.eye_squint, tol, &format!("{ctx}.eyeSquint")));
    max_e = max_e.max(check_scalar(got.pupil_scale, want.pupil_scale, tol, &format!("{ctx}.pupilScale")));
    max_e = max_e.max(check_scalar(got.dizzy_phase, want.dizzy_phase, tol, &format!("{ctx}.dizzyPhase")));
    max_e = max_e.max(check_scalar(got.mouth_open, want.mouth_open, tol, &format!("{ctx}.mouthOpen")));
    max_e = max_e.max(check_scalar(got.ball_curl, want.ball_curl, tol, &format!("{ctx}.ballCurl")));
    max_e = max_e.max(check_scalar(got.roll_pitch, want.roll_pitch, tol, &format!("{ctx}.rollPitch")));
    max_e = max_e.max(check_scalar(got.belly_up, want.belly_up, tol, &format!("{ctx}.bellyUp")));
    max_e = max_e.max(check_scalar(got.spin_yaw_offset, want.spin_yaw_offset, tol, &format!("{ctx}.spinYawOffset")));
    max_e = max_e.max(check_scalar(got.jump_elevation, want.jump_elevation, tol, &format!("{ctx}.jumpElevation")));
    max_e = max_e.max(check_scalar(got.squash_y, want.squash_y, tol, &format!("{ctx}.squashY")));
    max_e = max_e.max(check_scalar(got.spinner_alpha, want.spinner_alpha, tol, &format!("{ctx}.spinnerAlpha")));
    max_e = max_e.max(check_scalar(got.spinner_phase, want.spinner_phase, tol, &format!("{ctx}.spinnerPhase")));

    assert_eq!(got.vfx.paw_impact.is_some(), want.vfx.has_paw_impact, "{ctx}.vfx.hasPawImpact");
    if let Some(pi) = got.vfx.paw_impact {
        assert_eq!(Some(pi.side.as_str()), want.vfx.paw_side.as_deref(), "{ctx}.vfx.pawSide");
        max_e = max_e.max(check_opt_scalar(Some(pi.progress), want.vfx.paw_progress, tol, &format!("{ctx}.vfx.pawProgress")));
        match (pi.world_hit, want.vfx.world_hit) {
            (None, None) => {}
            (Some((gx, gy)), Some([wx, wy])) => {
                max_e = max_e.max(check_scalar(gx, wx, tol, &format!("{ctx}.vfx.worldHit.x")));
                max_e = max_e.max(check_scalar(gy, wy, tol, &format!("{ctx}.vfx.worldHit.y")));
            }
            _ => panic!("{ctx}.vfx.worldHit mismatch"),
        }
    }
    max_e = max_e.max(check_opt_scalar(got.vfx.dizzy_stars, want.vfx.dizzy_stars, tol, &format!("{ctx}.vfx.dizzyStars")));
    max_e = max_e.max(check_opt_scalar(got.vfx.purr_hearts, want.vfx.purr_hearts, tol, &format!("{ctx}.vfx.purrHearts")));
    max_e = max_e.max(check_opt_scalar(got.vfx.sleep_zzz, want.vfx.sleep_zzz, tol, &format!("{ctx}.vfx.sleepZzz")));
    max_e = max_e.max(check_opt_scalar(
        got.vfx.speech_bubble.as_ref().map(|s| s.progress),
        want.vfx.speech_progress,
        tol,
        &format!("{ctx}.vfx.speechProgress"),
    ));
    assert_eq!(
        got.vfx.speech_bubble.as_ref().map(|s| s.loud),
        want.vfx.speech_loud,
        "{ctx}.vfx.speechLoud"
    );
    assert_eq!(
        got.vfx.speech_bubble.as_ref().and_then(|s| s.custom_text.as_deref()),
        want.vfx.speech_custom_text.as_deref(),
        "{ctx}.vfx.speechCustomText"
    );

    max_e
}

fn dist3(a: Vec3, b: Vec3) -> f64 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    let dz = a.z - b.z;
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn assert_pose_finite(pose: &RigPose3D, ctx: &str) {
    let vecs = [
        pose.hip, pose.spine, pose.chest, pose.neck, pose.head,
        pose.ear_l_base, pose.ear_l_tip, pose.ear_r_base, pose.ear_r_tip,
        pose.leg_fl.hip, pose.leg_fl.knee, pose.leg_fl.paw,
        pose.leg_fr.hip, pose.leg_fr.knee, pose.leg_fr.paw,
        pose.leg_bl.hip, pose.leg_bl.knee, pose.leg_bl.paw,
        pose.leg_br.hip, pose.leg_br.knee, pose.leg_br.paw,
    ];
    for v in vecs.iter().chain(pose.tail.iter()) {
        assert!(v.x.is_finite() && v.y.is_finite() && v.z.is_finite(), "{ctx}: non-finite vec {v:?}");
    }
    for s in [
        pose.head_yaw, pose.head_pitch, pose.head_roll, pose.jump_elevation,
        pose.squash_y, pose.eye_open, pose.eye_happy, pose.eye_dizzy,
        pose.eye_squint, pose.pupil_scale,
    ] {
        assert!(s.is_finite(), "{ctx}: non-finite scalar {s}");
    }
}

#[test]
fn golden_clips_species_projections_and_blends_match_within_1e6() {
    let raw = std::fs::read_to_string(golden_path("clips_species_golden.json"))
        .expect("read clips_species_golden.json");
    let golden: ClipsSpeciesGolden = serde_json::from_str(&raw).expect("parse clips_species_golden.json");

    assert_eq!(golden.mulberry32_check.len(), 8);
    let mut rng = Mulberry32::new(0x5041_5732);
    for (i, &want) in golden.mulberry32_check.iter().enumerate() {
        let got = rng.next_f64();
        let got_u32 = (got * 4_294_967_296.0).round() as u32;
        let want_u32 = (want * 4_294_967_296.0).round() as u32;
        assert_eq!(got_u32, want_u32, "Mulberry32 u32 mismatch at index {i}");
        assert!((got - want).abs() <= 1e-15);
    }

    assert_eq!(golden.clip_poses.len(), 80);
    let dyn_default = ClipEvalDynamics::default();
    let mut max_pose_err = 0.0f64;
    for rec in &golden.clip_poses {
        assert_eq!(rec.species_id, BLACK_CAT_ID);
        let clip = ClipId::from_str(&rec.clip_id).expect("valid clip");
        let pose = evaluate_clip_pose(clip, rec.phase, &BLACK_CAT, &dyn_default);
        let err = check_pose(&pose, &rec.pose, 1e-6, &format!("{}:{}:{}", rec.species_id, rec.clip_id, rec.phase));
        max_pose_err = max_pose_err.max(err);
    }

    assert_eq!(golden.projections.len(), 40);
    let mut max_proj_err = 0.0f64;
    for rec in &golden.projections {
        let clip = ClipId::from_str(&rec.clip_id).expect("valid clip");
        let pose = evaluate_clip_pose(clip, rec.phase, &BLACK_CAT, &dyn_default);
        let pr = project_rig_pose(&pose, rec.angle_rad, rec.center_x, rec.ground_y, rec.scale);
        let g_head = pr.project_ground(pose.head);
        let g_paw_fl = pr.project_ground(pose.leg_fl.paw);
        let (inv_lx, inv_lz) = unproject_screen_to_local(
            pr.leg_fl.paw.sx, pr.leg_fl.paw.sy, rec.center_x, rec.ground_y, rec.angle_rad, rec.scale, pose.leg_fl.paw.y,
        );
        let check_pt = |p: paw_core::rig3d::ProjectedPoint, w: [f64; 3], lbl: &str| {
            check_scalar(p.sx, w[0], 1e-6, &format!("{lbl}.sx"))
                .max(check_scalar(p.sy, w[1], 1e-6, &format!("{lbl}.sy")))
                .max(check_scalar(p.depth, w[2], 1e-6, &format!("{lbl}.depth")))
        };
        max_proj_err = max_proj_err
            .max(check_pt(pr.head, rec.head, "proj.head"))
            .max(check_pt(pr.hip, rec.hip, "proj.hip"))
            .max(check_pt(pr.leg_fl.paw, rec.paw_fl, "proj.pawFL"))
            .max(check_pt(*pr.tail.last().unwrap(), rec.tail_tip, "proj.tailTip"))
            .max(check_pt(g_head, rec.ground_head, "proj.groundHead"))
            .max(check_pt(g_paw_fl, rec.ground_paw_fl, "proj.groundPawFL"))
            .max(check_scalar(inv_lx, rec.unproject_paw_fl[0], 1e-6, "proj.invLx"))
            .max(check_scalar(inv_lz, rec.unproject_paw_fl[1], 1e-6, "proj.invLz"));
    }

    assert_eq!(golden.blends.len(), 5);
    let mut max_blend_err = 0.0f64;
    for rec in &golden.blends {
        let a = evaluate_clip_pose(ClipId::from_str(&rec.from_clip).unwrap(), rec.from_phase, &BLACK_CAT, &dyn_default);
        let b = evaluate_clip_pose(ClipId::from_str(&rec.to_clip).unwrap(), rec.to_phase, &BLACK_CAT, &dyn_default);
        let blended = blend_poses(&a, &b, rec.u);
        max_blend_err = max_blend_err.max(check_pose(&blended, &rec.pose, 1e-6, &format!("blend:{}", rec.u)));
    }

    eprintln!(
        "[M3 paw-core] clips_species_golden PASS: max_pose_err={max_pose_err:.3e}, max_proj_err={max_proj_err:.3e}, max_blend_err={max_blend_err:.3e}"
    );
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum ReplayEvent {
    #[serde(rename = "cursor")]
    Cursor { x: f64, y: f64, #[serde(rename = "tMs")] t_ms: f64 },
    #[serde(rename = "mousedown")]
    MouseDown { button: i32, x: f64, y: f64, #[serde(rename = "tMs")] t_ms: f64 },
    #[serde(rename = "scroll")]
    Scroll { #[serde(rename = "deltaY")] delta_y: f64, #[serde(rename = "tMs")] t_ms: f64 },
    #[serde(rename = "meow")]
    Meow { loud: bool },
    #[serde(rename = "toggleLoading")]
    ToggleLoading { #[serde(rename = "durationMs")] duration_ms: f64, #[serde(rename = "tMs")] t_ms: f64 },
    #[serde(rename = "action")]
    Action { action: String, #[serde(rename = "stageW")] stage_w: f64, #[serde(rename = "stageH")] stage_h: f64, #[serde(rename = "tMs")] t_ms: f64 },
    #[serde(rename = "yarnTailPullAndBat")]
    YarnTailPullAndBat {
        #[serde(rename = "tailIndex")] tail_index: usize,
        #[serde(rename = "dragX")] drag_x: f64,
        #[serde(rename = "dragY")] drag_y: f64,
        #[serde(rename = "batNx")] bat_nx: f64,
        #[serde(rename = "batNy")] bat_ny: f64,
        #[serde(rename = "batSpeed")] bat_speed: f64,
        #[serde(rename = "batPopUp")] bat_pop_up: f64,
    },
    #[serde(rename = "cancelTransient")]
    CancelTransient {},
    #[serde(rename = "pause")]
    Pause { paused: bool },
    #[serde(rename = "resetMonitor")]
    ResetMonitor { x: f64, y: f64, epoch: u64 },
}

#[derive(Deserialize)]
struct EventFrame {
    frame: usize,
    events: Vec<ReplayEvent>,
}

#[derive(Deserialize)]
struct PackedYarn {
    x: f64, y: f64, vx: f64, vy: f64, z: f64, vz: f64,
    rot: [f64; 9],
    tail: Vec<[f64; 2]>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplaySnapshot {
    frame: usize,
    x: f64, y: f64, vx: f64, vy: f64,
    target_x: f64, target_y: f64,
    facing_angle: f64,
    direction: String,
    current_clip: String,
    clip_phase: f64,
    idle_elapsed: f64,
    active_clip: String,
    live_action_id: String,
    roll_vel: f64,
    cursor_vx: f64, cursor_vy: f64,
    click_ripples_count: usize,
    yarn: PackedYarn,
    pose: PackedPose,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ControllerReplayGolden {
    seed: u32,
    start_now_ms: f64,
    total_frames: usize,
    dt_plan: Vec<f64>,
    events: Vec<EventFrame>,
    snapshots: Vec<ReplaySnapshot>,
}

#[test]
fn golden_controller_1000_frame_replay_matches_within_1e4() {
    let raw = std::fs::read_to_string(golden_path("controller_replay_1000.json"))
        .expect("read controller_replay_1000.json");
    let golden: ControllerReplayGolden =
        serde_json::from_str(&raw).expect("parse controller_replay_1000.json");

    // Explicit fixture cardinality assertions (P1-16)
    assert_eq!(golden.total_frames, 1000);
    assert_eq!(golden.dt_plan.len(), 1000);
    assert!(golden.snapshots.len() >= 380, "expected >=380 snapshots, got {}", golden.snapshots.len());

    let mut now_ms = golden.start_now_ms;
    let mut ctrl = PetController::new(420.0, 300.0, golden.seed);
    ctrl.update_settings(PetSettings {
        sound_enabled: false,
        idle_sleep_seconds: 1.6,
        ..PetSettings::default()
    });
    let mut yarn = YarnBallPhysics::new(620.0, 360.0);

    let events_by_frame: HashMap<usize, &Vec<ReplayEvent>> =
        golden.events.iter().map(|ef| (ef.frame, &ef.events)).collect();
    let snaps_by_frame: HashMap<usize, &ReplaySnapshot> =
        golden.snapshots.iter().map(|s| (s.frame, s)).collect();

    let tol = 1e-4;
    let mut max_err = 0.0f64;
    let mut checked = 0usize;

    for frame in 0..golden.total_frames {
        let dt_sec = golden.dt_plan[frame];
        if let Some(ev_list) = events_by_frame.get(&frame) {
            for ev in *ev_list {
                match ev {
                    ReplayEvent::Cursor { x, y, t_ms } => ctrl.set_cursor_target(*x, *y, *t_ms),
                    ReplayEvent::MouseDown { button, x, y, t_ms } => ctrl.on_mouse_down(*button, *x, *y, *t_ms),
                    ReplayEvent::Scroll { delta_y, t_ms } => ctrl.on_scroll(*delta_y, *t_ms),
                    ReplayEvent::Meow { loud } => ctrl.trigger_meow(*loud),
                    ReplayEvent::ToggleLoading { duration_ms, t_ms } => {
                        ctrl.toggle_loading(*duration_ms, *t_ms);
                    }
                    ReplayEvent::Action { action, stage_w, stage_h, t_ms } => {
                        let act = ActionTriggerId::from_str(action).expect("valid action");
                        ctrl.trigger_action(act, Some((*stage_w, *stage_h)), Some(&yarn), *t_ms);
                    }
                    ReplayEvent::YarnTailPullAndBat { tail_index, drag_x, drag_y, bat_nx, bat_ny, bat_speed, bat_pop_up } => {
                        yarn.dragging = true;
                        yarn.drag_mode = YarnDragMode::Tail;
                        yarn.drag_tail_index = *tail_index;
                        yarn.drag_to(*drag_x, *drag_y, 40.0, 1160.0, 40.0, 760.0);
                        yarn.dragging = false;
                        yarn.bat(*bat_nx, *bat_ny, *bat_speed, *bat_pop_up);
                    }
                    ReplayEvent::CancelTransient {} => {
                        ctrl.end_grab(Some(GrabSource::GuidedYarn));
                        ctrl.cancel_all_transient_interactions();
                    }
                    ReplayEvent::Pause { paused } => {
                        ctrl.update_settings(PetSettings {
                            sound_enabled: false,
                            paused: *paused,
                            idle_sleep_seconds: 1.6,
                            ..PetSettings::default()
                        });
                    }
                    ReplayEvent::ResetMonitor { x, y, epoch } => {
                        ctrl.reset_for_monitor_change(*x, *y, Some(*epoch));
                    }
                }
            }
        }

        yarn.step(dt_sec, 40.0, 1160.0, 40.0, 760.0);
        now_ms += dt_sec * 1000.0;
        let pose = ctrl.step(dt_sec, now_ms, Some(&mut yarn));

        if let Some(exp) = snaps_by_frame.get(&frame) {
            checked += 1;
            let ctx = format!("frame={frame}");
            let (cvx, cvy, _) = ctrl.get_cursor_velocity();
            let roll_vel = ctrl.get_roll_velocity(now_ms);
            max_err = max_err
                .max(check_scalar(ctrl.x, exp.x, tol, &format!("{ctx}.x")))
                .max(check_scalar(ctrl.y, exp.y, tol, &format!("{ctx}.y")))
                .max(check_scalar(ctrl.vx, exp.vx, tol, &format!("{ctx}.vx")))
                .max(check_scalar(ctrl.vy, exp.vy, tol, &format!("{ctx}.vy")))
                .max(check_scalar(ctrl.target_x, exp.target_x, tol, &format!("{ctx}.targetX")))
                .max(check_scalar(ctrl.target_y, exp.target_y, tol, &format!("{ctx}.targetY")))
                .max(check_scalar(ctrl.facing_angle, exp.facing_angle, tol, &format!("{ctx}.facingAngle")))
                .max(check_scalar(ctrl.clip_phase, exp.clip_phase, tol, &format!("{ctx}.clipPhase")))
                .max(check_scalar(ctrl.idle_elapsed, exp.idle_elapsed, tol, &format!("{ctx}.idleElapsed")))
                .max(check_scalar(roll_vel, exp.roll_vel, tol, &format!("{ctx}.rollVel")))
                .max(check_scalar(cvx, exp.cursor_vx, tol, &format!("{ctx}.cursorVx")))
                .max(check_scalar(cvy, exp.cursor_vy, tol, &format!("{ctx}.cursorVy")));

            assert_eq!(ctrl.direction.as_str(), exp.direction, "{ctx}.direction");
            assert_eq!(ctrl.current_clip.as_str(), exp.current_clip, "{ctx}.currentClip");
            assert_eq!(ctrl.get_active_clip().as_str(), exp.active_clip, "{ctx}.activeClip");
            assert_eq!(ctrl.get_live_action_id(now_ms).as_str(), exp.live_action_id, "{ctx}.liveActionId");
            assert_eq!(ctrl.click_ripples.len(), exp.click_ripples_count, "{ctx}.clickRipplesCount");

            max_err = max_err
                .max(check_scalar(yarn.x, exp.yarn.x, tol, &format!("{ctx}.yarn.x")))
                .max(check_scalar(yarn.y, exp.yarn.y, tol, &format!("{ctx}.yarn.y")))
                .max(check_scalar(yarn.vx, exp.yarn.vx, tol, &format!("{ctx}.yarn.vx")))
                .max(check_scalar(yarn.vy, exp.yarn.vy, tol, &format!("{ctx}.yarn.vy")))
                .max(check_scalar(yarn.z, exp.yarn.z, tol, &format!("{ctx}.yarn.z")))
                .max(check_scalar(yarn.vz, exp.yarn.vz, tol, &format!("{ctx}.yarn.vz")));
            for i in 0..9 {
                max_err = max_err.max(check_scalar(yarn.rot[i], exp.yarn.rot[i], tol, &format!("{ctx}.yarn.rot[{i}]")));
            }
            for i in 0..yarn.tail.len() {
                max_err = max_err
                    .max(check_scalar(yarn.tail[i].x, exp.yarn.tail[i][0], tol, &format!("{ctx}.yarn.tail[{i}].x")))
                    .max(check_scalar(yarn.tail[i].y, exp.yarn.tail[i][1], tol, &format!("{ctx}.yarn.tail[{i}].y")));
            }
            max_err = max_err.max(check_pose(&pose, &exp.pose, tol, &format!("{ctx}.pose")));
        }
    }

    assert_eq!(checked, golden.snapshots.len());
    eprintln!(
        "[M3 paw-core] controller_replay_1000 PASS: checked={checked} snapshots, max_err={max_err:.3e}"
    );
}

#[test]
fn js_round_matches_es262_half_boundaries_and_direction_nan() {
    // P1-05: representable predecessor of 0.5 MUST round to 0.0 (NOT 1.0!)
    let pred_half = f64::from_bits(0.5f64.to_bits() - 1);
    assert_eq!(pred_half, 0.49999999999999994);
    assert_eq!(js_round(pred_half), 0.0);
    assert_eq!(js_round(0.5), 1.0);
    // -0.5 rounds to -0.0 in ES262!
    let neg_half = js_round(-0.5);
    assert_eq!(neg_half, 0.0);
    assert!(neg_half.is_sign_negative(), "-0.5 must preserve negative zero sign");
    let below_neg_half = f64::from_bits((-0.5f64).to_bits() + 1);
    assert_eq!(js_round(below_neg_half), -1.0);
    assert_eq!(js_round(-1.5), -1.0);
    assert_eq!(js_round(1.5), 2.0);
    assert_eq!(js_round(4503599627370495.5), 4503599627370496.0);
    assert!(js_round(f64::NAN).is_nan());
    assert_eq!(js_round(f64::INFINITY), f64::INFINITY);
    // P2-13: NaN angle falls back to DownRight matching TS switch default
    assert_eq!(angle_to_direction8(f64::NAN), Direction8::DownRight);
}

#[test]
fn historical_kinematics_continuity_grounding_and_yarn_invariants() {
    let black_cat = &BLACK_CAT;
    let dyn_default = ClipEvalDynamics::default();

    // P1-03 & P1-04: spin-and-fall boundaries & Run jump/squash C0/C1 continuity
    for boundary in [0.05, 0.52, 0.88, 0.96] {
        let a = evaluate_clip_pose(ClipId::SpinAndFall, boundary - 0.002, black_cat, &dyn_default);
        let b = evaluate_clip_pose(ClipId::SpinAndFall, boundary + 0.002, black_cat, &dyn_default);
        assert!(dist3(a.head, b.head) < 1.8);
        assert!(dist3(a.chest, b.chest) < 1.8);
        assert!(dist3(a.leg_fl.paw, b.leg_fl.paw) < 2.2);
    }
    let mut prev = evaluate_clip_pose(ClipId::Run, 0.0, black_cat, &dyn_default);
    for i in 1..=200 {
        let cur = evaluate_clip_pose(ClipId::Run, (i as f64) / 200.0, black_cat, &dyn_default);
        assert!((cur.jump_elevation - prev.jump_elevation).abs() < 0.45);
        assert!((cur.squash_y - prev.squash_y).abs() < 0.035);
        prev = cur;
    }

    // P1-05 & P1-06: blend_poses tail converges at u=1 & idle tail loops seamlessly
    let pose_a = evaluate_clip_pose(ClipId::Idle, 0.1, black_cat, &dyn_default);
    let pose_b = evaluate_clip_pose(ClipId::Meow, 0.5, black_cat, &dyn_default);
    let blended = blend_poses(&pose_a, &pose_b, 1.0);
    for i in 0..blended.tail.len() {
        assert!(dist3(blended.tail[i], pose_b.tail[i]) < 1e-6);
    }
    let t0 = evaluate_clip_pose(ClipId::Idle, 0.0, black_cat, &dyn_default);
    let t1 = evaluate_clip_pose(ClipId::Idle, 1.0, black_cat, &dyn_default);
    assert!(dist3(*t0.tail.last().unwrap(), *t1.tail.last().unwrap()) < 0.01);

    // P1-07: project_ground keeps shadow glued to floor regardless of jump_elevation
    let base_pose = evaluate_clip_pose(ClipId::Idle, 0.25, black_cat, &dyn_default);
    let mut jump_pose = base_pose.clone();
    jump_pose.jump_elevation = 11.5;
    let proj_base = project_rig_pose(&base_pose, 1.2, 200.0, 300.0, 1.3);
    let proj_jump = project_rig_pose(&jump_pose, 1.2, 200.0, 300.0, 1.3);
    assert!((proj_base.project_ground(base_pose.chest).sy - proj_jump.project_ground(jump_pose.chest).sy).abs() < 1e-6);
    assert!((proj_base.chest.sy - proj_jump.chest.sy).abs() > 10.0);

    // P1-02: Walk stance paws marked grounded stay planted on y <= 0.15
    let mut grounded_samples = 0usize;
    let mut at_least_two = 0usize;
    for i in 0..100 {
        let p = evaluate_clip_pose(ClipId::Walk, (i as f64) / 100.0, black_cat, &dyn_default);
        let mut cnt = 0usize;
        for (g, paw) in [
            (p.grounded.fl, p.leg_fl.paw),
            (p.grounded.fr, p.leg_fr.paw),
            (p.grounded.bl, p.leg_bl.paw),
            (p.grounded.br, p.leg_br.paw),
        ] {
            if g {
                cnt += 1;
                grounded_samples += 1;
                assert!(paw.y <= 0.15);
            }
        }
        if cnt >= 2 {
            at_least_two += 1;
        }
    }
    assert!(grounded_samples > 200 && at_least_two >= 85);

    // P2-12: Degenerate tiny bones & NaN squash must not panic or produce NaN
    let tiny_ik = solve_two_bone_ik(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, -5.0, 0.0), 0.1, 0.1, -1.0);
    assert!(tiny_ik.knee.x.is_finite() && tiny_ik.paw.y.is_finite());
    let mut nan_sq = base_pose.clone();
    nan_sq.squash_y = f64::NAN;
    let pr_nan = project_rig_pose(&nan_sq, 0.5, 100.0, 100.0, 1.0);
    assert!(pr_nan.head.sx.is_finite() && pr_nan.head.sy.is_finite());

    // P1-15 & P1-13 & P2-11: Yarn tail pull + zero/negative dt & inverted clamp safety
    let mut yarn = YarnBallPhysics::new(300.0, 300.0);
    let tn = yarn.tail[10];
    let hit = yarn.hit_test(tn.x, tn.y);
    assert!(hit.hit && hit.mode == YarnDragMode::Tail);
    yarn.dragging = true;
    yarn.drag_mode = hit.mode;
    yarn.drag_tail_index = hit.tail_index;
    let start_x = yarn.x;
    for i in 1..=15 {
        yarn.drag_to(tn.x + (i as f64) * 14.0, tn.y + (i as f64) * 4.0, 20.0, 900.0, 20.0, 600.0);
    }
    assert!(yarn.x > start_x + 70.0);
    assert!((yarn.rot[0] - 1.0).abs() + (yarn.rot[8] - 1.0).abs() > 0.05);
    // Inverted bounds must not panic (P2-11)
    yarn.drag_to(500.0, 500.0, 400.0, 100.0, 400.0, 100.0);
    assert!(yarn.x.is_finite() && yarn.y.is_finite());
    // Zero and negative dt must NOT flip vertical bounce velocity or amplify motion (P1-13)
    yarn.dragging = false;
    yarn.z = 0.0;
    yarn.vz = 185.0;
    yarn.vx = 100.0;
    yarn.step(0.0, 20.0, 900.0, 20.0, 600.0);
    assert_eq!(yarn.vz, 185.0);
    yarn.step(-0.05, 20.0, 900.0, 20.0, 600.0);
    assert_eq!(yarn.vx, 100.0);
    yarn.step(f64::NAN, 20.0, 900.0, 20.0, 600.0);
    assert!(yarn.x.is_finite() && yarn.vx.is_finite());

    // P2: Yarn apply_roll_delta(NaN, 1.0) must not corrupt rot, and reset_position restores identity!
    yarn.apply_roll_delta(14.0, -7.0);
    let rot_before = yarn.rot;
    yarn.apply_roll_delta(f64::NAN, 1.0);
    assert_eq!(yarn.rot, rot_before, "NaN apply_roll_delta corrupted rotation matrix");
    yarn.reset_position(200.0, 200.0);
    assert_eq!(yarn.rot, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);

    // P2: Degenerate IK with bone lengths 0.0 and 0.001 must remain 100% finite (no 0/0 NaN!)
    let deg_ik = paw_core::rig3d::solve_two_bone_ik(
        Vec3::new(0.0, 5.0, 0.0),
        Vec3::new(1.0, 0.0, 2.0),
        0.0,
        0.001,
        -1.0,
    );
    assert!(
        deg_ik.hip.x.is_finite()
            && deg_ik.knee.x.is_finite()
            && deg_ik.knee.y.is_finite()
            && deg_ik.knee.z.is_finite()
            && deg_ik.paw.x.is_finite()
            && deg_ik.paw.y.is_finite()
            && deg_ik.paw.z.is_finite(),
        "degenerate IK produced non-finite output: {deg_ik:?}"
    );

    // Historical P0-02: Jittered 5,000-frame finite stress at 50ms & irregular dt
    let mut jitter_c = PetController::new(400.0, 300.0, 0xCAFE_BABE);
    let mut j_now = 1000.0;
    for i in 0..5000usize {
        let dt = if i % 7 == 0 { 0.05 } else if i % 3 == 0 { 0.004 } else { 0.017 };
        if i % 11 == 0 {
            jitter_c.set_cursor_target(
                400.0 + ((i as f64) * 0.23).sin() * 260.0,
                300.0 + ((i as f64) * 0.17).cos() * 180.0,
                j_now,
            );
        }
        if i % 97 == 10 { jitter_c.on_mouse_down((i % 3) as i32, jitter_c.x + 15.0, jitter_c.y + 4.0, j_now); }
        if i % 131 == 20 { jitter_c.on_scroll(if i % 2 == 0 { 90.0 } else { -90.0 }, j_now); }
        j_now += dt * 1000.0;
        let jp = jitter_c.step(dt, j_now, None);
        assert_pose_finite(&jp, "jittered-5000f");
        assert!(jitter_c.x.is_finite() && jitter_c.y.is_finite());
    }
}

fn push_v3_bits(out: &mut Vec<u64>, v: Vec3) {
    out.push(v.x.to_bits());
    out.push(v.y.to_bits());
    out.push(v.z.to_bits());
}

fn pose_to_exact_bits(p: &RigPose3D) -> Vec<u64> {
    let mut b = Vec::with_capacity(112);
    for v in [
        p.hip, p.spine, p.chest, p.neck, p.head,
        p.ear_l_base, p.ear_l_tip, p.ear_r_base, p.ear_r_tip,
        p.leg_fl.hip, p.leg_fl.knee, p.leg_fl.paw,
        p.leg_fr.hip, p.leg_fr.knee, p.leg_fr.paw,
        p.leg_bl.hip, p.leg_bl.knee, p.leg_bl.paw,
        p.leg_br.hip, p.leg_br.knee, p.leg_br.paw,
    ] {
        push_v3_bits(&mut b, v);
    }
    for t in &p.tail {
        push_v3_bits(&mut b, *t);
    }
    for s in [
        p.head_pitch, p.head_yaw, p.head_roll, p.gaze_x, p.gaze_y,
        p.eye_open, p.eye_happy, p.eye_dizzy, p.eye_squint, p.pupil_scale,
        p.dizzy_phase, p.mouth_open, p.ball_curl, p.roll_pitch, p.belly_up,
        p.spin_yaw_offset, p.jump_elevation, p.squash_y, p.spinner_alpha, p.spinner_phase,
    ] {
        b.push(s.to_bits());
    }
    b.push(p.grounded.fl as u64 | ((p.grounded.fr as u64) << 1) | ((p.grounded.bl as u64) << 2) | ((p.grounded.br as u64) << 3));
    b.push(p.vfx.dizzy_stars.map_or(u64::MAX, f64::to_bits));
    b.push(p.vfx.purr_hearts.map_or(u64::MAX, f64::to_bits));
    b.push(p.vfx.sleep_zzz.map_or(u64::MAX, f64::to_bits));
    if let Some(imp) = p.vfx.paw_impact {
        b.push(imp.side as u64);
        b.push(imp.progress.to_bits());
        b.push(imp.world_hit.map_or(u64::MAX, |(x, _)| x.to_bits()));
        b.push(imp.world_hit.map_or(u64::MAX, |(_, y)| y.to_bits()));
    } else {
        b.push(u64::MAX);
    }
    if let Some(ref sb) = p.vfx.speech_bubble {
        b.push(sb.progress.to_bits());
        b.push(sb.loud as u64);
        if let Some(ref txt) = sb.custom_text {
            b.push(txt.len() as u64);
            for byte in txt.as_bytes() {
                b.push(*byte as u64);
            }
        } else {
            b.push(u64::MAX);
        }
    } else {
        b.push(u64::MAX);
    }
    b.push(p.eye_state as u64);
    b
}

#[test]
fn full_state_5000_frame_bit_exact_determinism_and_f4_rate_invariance() {
    // 1. M2-01 / P1-16 / P2-R3-01: TRUE bit-exact FULL internal state across 5,000 frames:
    //    captures EVERY controller field (via `determinism_state_bits()` incl. RNG state, display_epoch,
    //    queued/rapid clicks, pending scroll, cached poses, eye_expression, impact side, custom speech text,
    //    grab & guided demo state, strokes, resampler grid), EVERY RigPose3D float, AND EVERY Yarn field!
    #[derive(Debug, PartialEq, Eq)]
    struct FullFrameSnap {
        ctrl_bits: Vec<u64>,
        pose_bits: Vec<u64>,
        yarn_bits: Vec<u64>,
    }
    let run_once = || {
        let mut now_ms = 1000.0;
        let mut ctrl = PetController::new(420.0, 300.0, 0x5041_5732);
        let mut yarn = YarnBallPhysics::new(600.0, 360.0);
        let mut out = Vec::with_capacity(5000);
        for i in 0..5000usize {
            let dt = if i % 200 < 150 { 1.0 / 120.0 } else { 1.0 / 60.0 };
            if i < 120 {
                ctrl.set_cursor_target(420.0 + (i as f64) * 3.2, 300.0 + ((i as f64) * 0.1).sin() * 40.0, now_ms);
            }
            if i == 140 { ctrl.on_mouse_down(0, ctrl.x + 12.0, ctrl.y + 4.0, now_ms); }
            if i == 145 { ctrl.on_mouse_down(2, ctrl.x + 10.0, ctrl.y - 4.0, now_ms); }
            if i == 210 { ctrl.on_scroll(120.0, now_ms); }
            if i == 230 { ctrl.on_scroll(-180.0, now_ms); }
            // P2-R3-01: Capture pre-step snapshot on scroll frames so nonzero `pending_scroll_delta`/`ms` is exercised!
            let pre_bits = if i == 210 || i == 230 {
                ctrl.determinism_state_bits()
            } else {
                Vec::new()
            };
            if i == 350 { ctrl.trigger_meow(true); }
            if i == 400 { ctrl.toggle_loading(1200.0, now_ms); }
            if i == 520 { ctrl.trigger_action(ActionTriggerId::DragYarn, Some((1200.0, 800.0)), Some(&yarn), now_ms); }
            if i == 900 { ctrl.reset_for_monitor_change(300.0, 260.0, Some(2)); }
            yarn.step(dt, 40.0, 1160.0, 40.0, 760.0);
            now_ms += dt * 1000.0;
            let pose = ctrl.step(dt, now_ms, Some(&mut yarn));
            assert_pose_finite(&pose, "5000f");
            let mut ctrl_bits = ctrl.determinism_state_bits();
            ctrl_bits.extend_from_slice(&pre_bits);
            out.push(FullFrameSnap {
                ctrl_bits,
                pose_bits: pose_to_exact_bits(&pose),
                yarn_bits: yarn.determinism_state_bits(),
            });
        }
        out
    };
    let a = run_once();
    let b = run_once();
    assert_eq!(a.len(), 5000);
    assert_eq!(a, b, "Full-state 5,000-frame bit-exact replay diverged!");

    // P2-R3-01 mutation sensitivity: modifying `hover_shrink` (or any field) MUST immediately change `determinism_state_bits()`!
    {
        let s1 = PetController::new(400.0, 300.0, 7);
        let mut s2 = PetController::new(400.0, 300.0, 7);
        assert_eq!(s1.determinism_state_bits(), s2.determinism_state_bits());
        s2.set_hover_shrink(true);
        assert_ne!(
            s1.determinism_state_bits(),
            s2.determinism_state_bits(),
            "Exhaustive determinism_state_bits must immediately detect hover_shrink mutation"
        );
        // Isolate `pending_scroll_delta` sensitivity from timestamp changes using the EXACT same timestamp!
        let mut sc_a = PetController::new(400.0, 300.0, 7);
        let mut sc_b = PetController::new(400.0, 300.0, 7);
        sc_a.on_scroll(-0.5, 1200.0);
        sc_b.on_scroll(-0.25, 1200.0);
        assert_ne!(
            sc_a.determinism_state_bits(),
            sc_b.determinism_state_bits(),
            "Exhaustive determinism_state_bits must isolate pending_scroll_delta mutation at identical timestamp"
        );
    }

    // 2. P1-09 & P1-R2-02: F4 Velocity error < 5% across 125/250/500/1000Hz (50..2000px/s,
    //    INCLUDING GPT-6.3 low-speed off-phase counterexamples A=40/T=3000 & A=40/T=3192 at phase offsets 0/3/5/7!)
    let traj_cases: &[(f64, f64, f64)] = &[
        (40.0, 3200.0, 0.0),
        (40.0, 3192.0, 0.0),
        (40.0, 3192.0, 3.0),
        (40.0, 3192.0, 5.0),
        (40.0, 3192.0, 7.0),
        (40.0, 3000.0, 0.0),
        (40.0, 3000.0, 3.0),
        (42.0, 2000.0, 0.0),
        (72.0, 240.0, 0.0),
        (54.0, 232.0, 3.0),
        (40.0, 80.0, 0.0),
    ];
    for &(amp, period_ms, phase_ms) in traj_cases {
        let nominal = (4.0 * amp) / (period_ms / 1000.0);
        let mut traces: Vec<HashMap<usize, f64>> = Vec::new();
        for &step_ms in &[1usize, 2, 4, 8] {
            let mut ctrl = PetController::new(200.0, 200.0, 3);
            let mut map = HashMap::new();
            let mut t = 0usize;
            while (t as f64) <= period_ms + 240.0 {
                let x = 200.0 + amp * (1.0 - 4.0 * ((((t as f64) + phase_ms) % period_ms) / period_ms - 0.5).abs());
                ctrl.set_cursor_target(x, 200.0, 50000.0 + (t as f64));
                if t >= 120 && t % 8 == 0 {
                    map.insert(t, ctrl.get_cursor_velocity().0);
                }
                t += step_ms;
            }
            traces.push(map);
        }
        let mut worst_pct = 0.0f64;
        for (&t, _) in &traces[0] {
            let vals: Vec<f64> = traces.iter().map(|m| m[&t]).collect();
            let hi = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let lo = vals.iter().copied().fold(f64::INFINITY, f64::min);
            worst_pct = worst_pct.max((hi - lo) / nominal * 100.0);
        }
        assert!(
            worst_pct < 5.0,
            "F4 velocity spread {worst_pct:.2}% >= 5% for A={amp} T={period_ms} phase={phase_ms}"
        );
    }

    // 3. Micro-jitter (320 <-> 320.5px) decays to ~0 across 125/500/1000Hz
    for &step_ms in &[1usize, 2, 8] {
        let mut ctrl = PetController::new(0.0, 200.0, 1);
        let mut t = step_ms;
        while t <= 320 {
            ctrl.set_cursor_target(t as f64, 200.0, 50000.0 + (t as f64));
            t += step_ms;
        }
        let n_jit = 500 / step_ms;
        for k in 1..=n_jit {
            let jx = if k % 2 == 0 { 320.0 } else { 320.5 };
            ctrl.set_cursor_target(jx, 200.0, 50320.0 + (k * step_ms) as f64);
        }
        assert!(ctrl.get_cursor_velocity().2 < 15.0);
    }

    // 4. Triangle shake classification across 125/250/500/1000Hz & arbitrary clock phase t0=0/1002/1005
    for &(t0, amp, period, expected) in &[
        (0.0, 72.0, 240.0, ClipId::SpinAndFall),
        (1002.0, 72.0, 240.0, ClipId::SpinAndFall),
        (1005.0, 72.0, 240.0, ClipId::SpinAndFall),
        (1002.0, 54.0, 232.0, ClipId::PurrAndTurn),
    ] {
        for &step_ms in &[1usize, 2, 4, 8] {
            let mut ctrl = PetController::new(200.0, 200.0, 7);
            let mut first = None;
            let mut t = 0usize;
            while t <= 900 {
                let x = 200.0 + amp * (1.0 - 4.0 * (((t as f64) % period) / period - 0.5).abs());
                let now = t0 + (t as f64);
                ctrl.set_cursor_target(x, 200.0, now);
                if t % 8 == 0 {
                    ctrl.step(0.008, now, None);
                    let clip = ctrl.get_active_clip();
                    if matches!(clip, ClipId::SpinAndFall | ClipId::PurrAndTurn) {
                        first = Some(clip);
                        break;
                    }
                }
                t += step_ms;
            }
            assert_eq!(first, Some(expected), "t0={t0} amp={amp} step={step_ms}");
        }
    }
}

#[test]
fn scroll_clock_regression_pause_isolation_and_lifecycle_invariants() {
    // 1. P1-10 & M0-03: Forward, multi-frame reverse zero-crossing, separate micro-scroll flush, AND preemption safety!
    let mut fwd = Vec::new();
    for &(count, delta) in &[(1usize, 120.0f64), (4, 30.0), (10, 12.0), (120, 1.0)] {
        let mut c = PetController::new(400.0, 300.0, 1);
        for _ in 0..count {
            c.on_scroll(delta, 60000.0);
        }
        fwd.push(c.get_roll_velocity(60000.0));
    }
    for &v in &fwd[1..] {
        assert!((v - fwd[0]).abs() < 1e-6);
    }

    // Multi-frame reverse zero-crossing equivalence: +120 then (1x-240 vs 4x-60 across 4 frames of 16ms)
    let mut rev_a = PetController::new(400.0, 300.0, 1);
    rev_a.on_scroll(120.0, 60000.0);
    rev_a.step(0.016, 60016.0, None);
    rev_a.on_scroll(-240.0, 60032.0);
    for f in 1..=4 {
        rev_a.step(0.016, 60016.0 + (f as f64) * 16.0, None);
    }
    let mut rev_b = PetController::new(400.0, 300.0, 1);
    rev_b.on_scroll(120.0, 60000.0);
    rev_b.step(0.016, 60016.0, None);
    for f in 1..=4 {
        let t = 60016.0 + (f as f64) * 16.0;
        rev_b.on_scroll(-60.0, t);
        rev_b.step(0.016, t, None);
    }
    let va = rev_a.get_roll_velocity(60080.0);
    let vb = rev_b.get_roll_velocity(60080.0);
    assert!(va < -1.0 && vb < -1.0 && (va - vb).abs() < 1e-6, "multi-frame reverse scroll mismatch: {va} vs {vb}");

    // Separate micro-scroll flushes: 10 x 0.1 flushed after EVERY event == 1 x 1.0! (P1-10!)
    let mut micro_a = PetController::new(400.0, 300.0, 1);
    micro_a.on_scroll(1.0, 60000.0);
    let mut micro_b = PetController::new(400.0, 300.0, 1);
    for _ in 0..10 {
        micro_b.on_scroll(0.1, 60000.0);
        let _ = micro_b.get_roll_velocity(60000.0);
    }
    assert!((micro_a.get_roll_velocity(60000.0) - micro_b.get_roll_velocity(60000.0)).abs() < 1e-9);
    assert!(micro_b.get_roll_velocity(60000.0) > 0.018);

    // P1-R2-04: Preempted scroll momentum MUST NOT resurrect after grab + end_grab + 9s + small opposite scroll!
    let mut res = PetController::new(400.0, 300.0, 1);
    res.on_scroll(120.0, 1000.0);
    assert!((res.get_roll_velocity(1000.0) - 2.2).abs() < 1e-6);
    assert!(res.start_grab((415.0, 305.0), GrabOptions::default()));
    res.end_grab(None);
    for f in 1..=560 {
        res.step(0.016, 1000.0 + (f as f64) * 16.0, None);
    }
    res.on_scroll(-10.0, 10500.0);
    let rv_after = res.get_roll_velocity(10500.0);
    assert!(
        (rv_after - (-10.0 / 120.0 * 2.2)).abs() < 1e-6,
        "Preempted scroll momentum resurrected! got={rv_after} want={}",
        -10.0 / 120.0 * 2.2
    );

    // Preemption: on_scroll(120) -> ShakeHard -> step() MUST NOT overwrite locked spin-and-fall! (P1-10!)
    let mut pre = PetController::new(400.0, 300.0, 1);
    pre.on_scroll(120.0, 60000.0);
    pre.trigger_action(ActionTriggerId::ShakeHard, None, None, 60005.0);
    pre.step(0.016, 60021.0, None);
    assert_eq!(pre.get_active_clip(), ClipId::SpinAndFall);
    assert_eq!(pre.get_roll_velocity(60021.0), 0.0);

    // P1-R2-03: Active world impact MUST NOT lose world_hit and fall back to local ticks on clock regression OR start_grab!
    for mode in ["clock_rewind", "start_grab"] {
        let mut ic = PetController::new(400.0, 300.0, 1);
        ic.on_mouse_down(1, 415.0, 305.0, 2500.0);
        let mut saw_world = false;
        for f in 1..=15 {
            let p = ic.step(0.016, 2500.0 + (f as f64) * 16.0, None);
            if p.vfx.paw_impact.and_then(|im| im.world_hit).is_some() {
                saw_world = true;
            }
        }
        assert!(saw_world, "{mode}: expected active world_hit before interruption");
        if mode == "clock_rewind" {
            let p_next = ic.step(0.016, 10.0, None);
            assert!(
                p_next.vfx.paw_impact.is_none(),
                "clock_rewind left orphaned paw_impact without world_hit: {:?}",
                p_next.vfx.paw_impact
            );
        } else {
            assert!(ic.start_grab((430.0, 310.0), GrabOptions::default()));
            let p_next = ic.step(0.016, 2756.0, None);
            assert!(
                p_next.vfx.paw_impact.is_none(),
                "start_grab left orphaned paw_impact without world_hit: {:?}",
                p_next.vfx.paw_impact
            );
        }
    }

    // P1-R2-05: Distant clicks & rapid clicks MUST NOT survive replacement actions (Scroll, Move, Rest)!
    for replacement in [ActionTriggerId::Scroll, ActionTriggerId::Move, ActionTriggerId::Rest] {
        let mut qc = PetController::new(400.0, 300.0, 1);
        qc.on_mouse_down(2, 490.0, 300.0, 5000.0);
        qc.trigger_action(replacement, Some((1000.0, 700.0)), None, 5001.0);
        for f in 1..=40 {
            qc.step(0.016, 5001.0 + (f as f64) * 16.0, None);
            assert_ne!(
                qc.get_active_clip(),
                ClipId::RightPaw,
                "Distant right-click survived replacement {replacement:?} at frame {f}"
            );
        }
    }
    // Rapid right-click queued behind left-click -> Move -> fresh left-click must NOT replay stale right-paw!
    let mut rq = PetController::new(400.0, 300.0, 1);
    rq.on_mouse_down(0, 412.0, 302.0, 5000.0);
    rq.on_mouse_down(2, 412.0, 302.0, 5020.0); // queues rapid right-click
    rq.trigger_action(ActionTriggerId::Move, Some((1000.0, 700.0)), None, 5030.0);
    rq.on_mouse_down(0, 412.0, 302.0, 5060.0);
    for f in 1..=50 {
        rq.step(0.016, 5060.0 + (f as f64) * 16.0, None);
        assert_ne!(rq.get_active_clip(), ClipId::RightPaw, "Stale rapid right-click replayed after Move!");
    }

    // P2: Direct-spin clock guard (NaN ignored; huge future timestamp followed by rewind does NOT block future shakes!)
    let mut ds = PetController::new(200.0, 200.0, 1);
    ds.trigger_direct_drag_spin(f64::NAN);
    assert_ne!(ds.get_active_clip(), ClipId::SpinAndFall);
    ds.trigger_direct_drag_spin(9_000_000.0);
    assert_eq!(ds.get_active_clip(), ClipId::SpinAndFall);
    ds.reset_for_monitor_change(200.0, 200.0, Some(2));
    // Rewind clock to 1000ms and shake -> must fire!
    let mut fired = false;
    for t in (0..=640).step_by(8) {
        let x = 200.0 + 72.0 * (1.0 - 4.0 * (((t as f64) % 240.0) / 240.0 - 0.5).abs());
        ds.set_cursor_target(x, 200.0, 1000.0 + (t as f64));
        ds.step(0.008, 1000.0 + (t as f64), None);
        if ds.get_active_clip() == ClipId::SpinAndFall {
            fired = true;
            break;
        }
    }
    assert!(fired, "Clock rewind after direct drag spin must reset shake cooldown!");

    // 2. P1-11: Backwards clock jump clears roll, loading, ripples & clicks so roll decays cleanly!
    let mut clk = PetController::new(400.0, 300.0, 1);
    clk.on_scroll(120.0, 40000.0);
    clk.step(0.016, 40016.0, None);
    assert!(clk.get_roll_velocity(40016.0) > 1.0);
    for i in 0..10 {
        clk.step(0.016, 10.0 + (i as f64) * 16.0, None);
    }
    assert_eq!(clk.get_roll_velocity(200.0), 0.0);

    // 3. P1-12: Pause isolates ALL cursor shakes & grabs during paused interval!
    let mut pctrl = PetController::new(200.0, 200.0, 1);
    pctrl.update_settings(PetSettings { paused: true, ..PetSettings::default() });
    assert!(!pctrl.start_grab((210.0, 210.0), GrabOptions::default()));
    for t in (0..=900).step_by(8) {
        let x = 200.0 + 72.0 * (1.0 - 4.0 * (((t as f64) % 240.0) / 240.0 - 0.5).abs());
        pctrl.set_cursor_target(x, 200.0, 1000.0 + (t as f64));
    }
    pctrl.update_settings(PetSettings { paused: false, ..PetSettings::default() });
    pctrl.step(0.016, 2000.0, None);
    assert_ne!(pctrl.get_active_clip(), ClipId::SpinAndFall, "Paused shake leaked onto resume!");

    // 4. P1-07: world_hit stays immutably anchored through both-paws final frames (u=0.86..0.88)!
    let mut hit_ctrl = PetController::new(400.0, 300.0, 1);
    hit_ctrl.on_mouse_down(1, 415.0, 305.0, 1000.0);
    let mut saw_late_impact = false;
    for f in 1..=35 {
        let t = 1000.0 + (f as f64) * 16.0;
        let p = hit_ctrl.step(0.016, t, None);
        if let Some(imp) = p.vfx.paw_impact {
            assert_eq!(imp.world_hit, Some((415.0, 305.0)), "world_hit drifted/disappeared at progress={}", imp.progress);
            if imp.progress > 0.90 {
                saw_late_impact = true;
            }
        }
    }
    assert!(saw_late_impact, "Expected to observe late both-paws impact frames");

    // 5. Historical M0-01: Monitor reset mid-hit clears active grab, world_hit, rapidClickQueue & never replays right-paw!
    let mut mon = PetController::new(400.0, 300.0, 1);
    mon.on_mouse_down(0, 415.0, 305.0, 1000.0);
    mon.on_mouse_down(2, 415.0, 305.0, 1020.0); // queues rapid right-click
    for f in 1..=12 {
        mon.step(0.016, 1020.0 + (f as f64) * 16.0, None);
    }
    mon.reset_for_monitor_change(120.0, 90.0, Some(2));
    for f in 1..=40 {
        let p = mon.step(0.016, 1220.0 + (f as f64) * 16.0, None);
        assert!(p.vfx.paw_impact.is_none());
        assert_ne!(mon.get_active_clip(), ClipId::RightPaw, "Monitor reset failed to clear rapidClickQueue!");
    }

    // Locked click rejection, desktop drag-yarn finite, Move cancels guided grab, u64::MAX epoch!
    let mut lock_c = PetController::new(400.0, 300.0, 1);
    lock_c.trigger_action(ActionTriggerId::ShakeHard, None, None, 1000.0);
    lock_c.click_ripples.clear();
    lock_c.on_mouse_down(0, 415.0, 305.0, 1010.0);
    assert!(lock_c.click_ripples.is_empty());

    let mut dctrl = PetController::new(400.0, 300.0, 1);
    dctrl.trigger_action(ActionTriggerId::DragYarn, None, None, 1000.0);
    dctrl.step(0.016, 1016.0, None);
    assert_eq!(dctrl.get_active_clip(), ClipId::Stretch);
    for i in 1..=200 {
        dctrl.step(0.016, 1016.0 + (i as f64) * 16.0, None);
    }
    assert_ne!(dctrl.get_active_clip(), ClipId::Stretch);

    let mut mctrl = PetController::new(400.0, 320.0, 1);
    let mut yarn = YarnBallPhysics::new(425.0, 320.0);
    mctrl.trigger_action(ActionTriggerId::DragYarn, Some((1000.0, 700.0)), Some(&yarn), 1000.0);
    for i in 1..=60 {
        mctrl.step(0.016, 1000.0 + (i as f64) * 16.0, Some(&mut yarn));
        if mctrl.is_grabbing() {
            break;
        }
    }
    assert!(mctrl.is_grabbing());
    mctrl.trigger_action(ActionTriggerId::Move, Some((1000.0, 700.0)), None, 2000.0);
    assert!(!mctrl.is_grabbing(), "Move must release GuidedYarn grab!");

    let mut ec = PetController::new(400.0, 300.0, 1);
    ec.display_epoch = u64::MAX;
    ec.start_grab((420.0, 305.0), GrabOptions { height: 2.0, dy: 0.0, source: GrabSource::DesktopPointer });
    ec.reset_for_monitor_change(120.0, 90.0, None);
    assert_eq!(ec.display_epoch, u64::MAX);
    assert_eq!(ec.drain_sound_events().count(), 0, "monitor reset must not emit YarnDrop sound");
    ec.set_cursor_target(f64::NAN, f64::INFINITY, 3000.0);
    let p_nan = ec.step(f64::NAN, 3016.0, None);
    assert_pose_finite(&p_nan, "after-nan");
    assert!(ec.x.is_finite() && ec.y.is_finite());

    // P2-06: v1 `src-tauri/src/settings.rs` hex-length parity (`(4..=9)` ASCII hex, trimmed).
    let mut s = PetSettings {
        species_id: "unknown".to_string(),
        size: f64::NAN,
        custom_primary_color: Some("#12".to_string()),
        custom_secondary_color: Some("#123456789".to_string()),
        custom_eye_color: Some(" #f008 ".to_string()),
        ..PetSettings::default()
    };
    s.sanitize();
    assert_eq!(s.species_id, "black-cat");
    assert_eq!(s.custom_primary_color, None);
    assert_eq!(s.custom_secondary_color, None);
    assert_eq!(s.custom_eye_color.as_deref(), Some("#f008"));

    let mut s_v1_mid = PetSettings {
        custom_primary_color: Some("#12345".to_string()),
        custom_secondary_color: Some("#123456g".to_string()),
        ..PetSettings::default()
    };
    s_v1_mid.sanitize();
    assert_eq!(s_v1_mid.custom_primary_color.as_deref(), Some("#12345"));
    assert_eq!(s_v1_mid.custom_secondary_color, None);

    // P1-R3-01: Guided scroll preemption (explicit cancel, direct opposite wheel, cursor-move cancel, grab/release)
    {
        let mut c1 = PetController::new(400.0, 300.0, 7);
        c1.trigger_action(ActionTriggerId::Scroll, Some((1000.0, 700.0)), None, 1000.0);
        c1.cancel_guided_demo();
        c1.on_scroll(-10.0, 1011.0);
        let rv = c1.get_roll_velocity(1011.0);
        assert!((rv - (-10.0 / 120.0) * 2.2).abs() < 1e-6, "P1-R3-01 explicit cancel stale rollVel={rv}");

        let mut c2 = PetController::new(400.0, 300.0, 7);
        c2.trigger_action(ActionTriggerId::Scroll, Some((1000.0, 700.0)), None, 1000.0);
        c2.on_scroll(-10.0, 1011.0);
        let rv2 = c2.get_roll_velocity(1011.0);
        assert!((rv2 - (-10.0 / 120.0) * 2.2).abs() < 1e-6, "P1-R3-01 direct wheel stale rollVel={rv2}");

        let mut c3 = PetController::new(400.0, 300.0, 7);
        c3.trigger_action(ActionTriggerId::Scroll, Some((1000.0, 700.0)), None, 1000.0);
        c3.set_cursor_target(460.0, 300.0, 1020.0);
        assert_eq!(c3.get_roll_velocity(1020.0), 0.0, "P1-R3-01 cursor-move cancel left stale rollVel");

        let mut c4 = PetController::new(400.0, 300.0, 7);
        c4.trigger_action(ActionTriggerId::Scroll, Some((1000.0, 700.0)), None, 1000.0);
        c4.start_grab((400.0, 300.0), GrabOptions { height: 2.0, dy: 0.0, source: GrabSource::DesktopPointer });
        c4.end_grab(None);
        let x0 = c4.x;
        for i in 0..80 {
            c4.step(0.008, 1010.0 + (i as f64) * 8.0, None);
        }
        assert!((c4.x - x0).abs() < 1e-6, "P1-R3-01 guided scroll survived grab/release: drifted {}", (c4.x - x0).abs());

        // P1-R3-01 expiry-boundary split-wheel packet invariance:
        // One `-1.0` packet at 2549ms vs ten `-0.1` packets every 2ms (2549..2567ms) stepping every 8ms through 2568ms!
        let run_expiry_boundary = |split_micro: bool| -> f64 {
            let mut c = PetController::new(400.0, 300.0, 7);
            c.trigger_action(ActionTriggerId::Scroll, Some((1000.0, 700.0)), None, 1000.0);
            let mut next_micro_t = 2549i32;
            let mut sent_single = false;
            let mut t = 1008i32;
            while t <= 2568 {
                if !split_micro {
                    if !sent_single && t >= 2549 {
                        c.on_scroll(-1.0, 2549.0);
                        sent_single = true;
                    }
                } else {
                    while next_micro_t <= 2567 && next_micro_t <= t {
                        c.on_scroll(-0.1, next_micro_t as f64);
                        next_micro_t += 2;
                    }
                }
                c.step(0.008, t as f64, None);
                t += 8;
            }
            c.get_roll_velocity(2568.0)
        };
        let v_single = run_expiry_boundary(false);
        let v_micro = run_expiry_boundary(true);
        assert!(
            v_single < -0.01 && v_micro < -0.01,
            "P1-R3-01 split wheel reversed sign across expiry boundary: single={v_single} micro={v_micro}"
        );
        assert!(
            (v_single - v_micro).abs() < 0.004,
            "P1-R3-01 split wheel diverged across expiry boundary: single={v_single} micro={v_micro}"
        );
    }

    // P1-R3-02: Exact GPT-6.3 sleep-wake shake classification invariance across 125/250/500/1000Hz!
    for use_now_ms in [false, true] {
        let mut verdicts: Vec<(usize, Option<ClipId>, i32)> = Vec::new();
        for &hz in &[125usize, 250, 500, 1000] {
            let dt_ms = 1000.0 / (hz as f64);
            let mut c = PetController::new(200.0, 200.0, 7);
            c.trigger_action(ActionTriggerId::Rest, Some((1000.0, 700.0)), None, 1001.0);
            let sub_n = (8.0 / dt_ms).round().max(1.0) as usize;
            let mut first_g = None;
            let mut first_t = -1i32;
            let mut step_ms = 0i32;
            while step_ms <= 1200 {
                for s in 0..sub_n {
                    let elapsed = (step_ms as f64) + (s as f64) * dt_ms;
                    let now = 1002.0 + elapsed;
                    let t_val = if use_now_ms { now } else { elapsed };
                    let x = 200.0 + 54.0 * (1.0 - 4.0 * ((((t_val + 59.0) % 232.0) / 232.0) - 0.5).abs());
                    c.set_cursor_target(x, 200.0, now);
                }
                c.step(0.008, 1002.0 + (step_ms as f64) + 8.0, None);
                let act = c.get_active_clip();
                if first_g.is_none() && matches!(act, ClipId::PurrAndTurn | ClipId::SpinAndFall) {
                    first_g = Some(act);
                    first_t = step_ms + 8;
                }
                step_ms += 8;
            }
            verdicts.push((hz, first_g, first_t));
        }
        let want_g = verdicts[0].1;
        let want_t = verdicts[0].2;
        assert!(want_g.is_some(), "P1-R3-02 sleep-wake shake (use_now_ms={use_now_ms}) must trigger gesture");
        for &(hz, g, t) in &verdicts {
            assert_eq!(g, want_g, "P1-R3-02 sleep-wake gesture diverged at {hz}Hz: {:?}", verdicts);
            assert_eq!(t, want_t, "P1-R3-02 sleep-wake timing diverged at {hz}Hz: {:?}", verdicts);
        }
    }
}

#[test]
fn old_settings_keep_every_option_except_the_profile_id() {
    let settings = PetSettings {
        custom_primary_color: Some("#132133".into()),
        custom_secondary_color: Some("#9C4A12".into()),
        custom_eye_color: Some("#FA8333".into()),
        size: 1.8,
        follow_speed: 1.2,
        follow_distance: 25.0,
        sound_enabled: false,
        volume: 0.4,
        paused: true,
        show_pointer_dot: true,
        show_bones: true,
        idle_sleep_seconds: 4.0,
        language: "zh".into(),
        ..PetSettings::default()
    };
    let mut json = serde_json::to_value(&settings).unwrap();
    assert_eq!(json["speciesId"], BLACK_CAT_ID);
    assert_eq!(json.as_object().unwrap().len(), 14);
    json["speciesId"] = "legacy-profile".into();
    let restored: PetSettings = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(restored, settings);
    json.as_object_mut().unwrap().remove("speciesId");
    assert_eq!(serde_json::from_value::<PetSettings>(json).unwrap(), settings);

    let mut controller = PetController::new(420.0, 300.0, 1);
    controller.update_settings(PetSettings {
        species_id: "legacy-profile".into(),
        ..settings.clone()
    });
    assert_eq!(controller.settings, settings);
}
