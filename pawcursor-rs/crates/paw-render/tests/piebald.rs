use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
use paw_core::rig3d::{project_rig_pose, ProjectedPoint};
use paw_core::species::{CoatPattern, SpeciesProfile, COW_CAT};
use paw_core::types::{ClipId, Direction8, CLIP_LIST};
use paw_render::sticker::{RenderPetOptions, StickerRenderer};
use tiny_skia::Pixmap;

const WHITE: [u8; 3] = [238, 239, 242];
const DARK: [u8; 3] = [25, 25, 31];

fn draw(r: &mut StickerRenderer, opts: &RenderPetOptions<'_>) -> Pixmap {
    let mut image = Pixmap::new(300, 244).unwrap();
    r.render_to_pixmap(&mut image, 1., opts);
    image
}

fn sample(pix: &Pixmap, p: ProjectedPoint) -> [u8; 3] {
    let i = (p.sy as usize * pix.width() as usize + p.sx as usize) * 4;
    pix.data()[i..i + 3].try_into().unwrap()
}

#[test]
fn blaze_and_mask_follow_the_same_cheeks_through_a_turn() {
    let mut renderer = StickerRenderer::new();
    let p = COW_CAT.proportions;
    let pose = evaluate_clip_pose(ClipId::Idle, 0.2, &COW_CAT, &ClipEvalDynamics::default());
    for offset in -5..=5 {
        let angle = Direction8::Down.angle_rad() + f64::from(offset) * 0.09;
        let mut opts = RenderPetOptions::new(&pose, angle, &COW_CAT, 150., 124., 6.);
        opts.head_only = true;
        opts.custom_primary_color = Some("#405080");
        let pix = draw(&mut renderer, &opts);
        let center = project_rig_pose(&pose, angle, 0., 0., opts.scale).head;
        let rig = project_rig_pose(
            &pose,
            angle,
            opts.center_x - center.sx,
            opts.ground_y - center.sy,
            opts.scale,
        );
        // Locate each sample on the skull, independent of its 2D position.
        for (x, y, rgb) in [
            (-0.4_f64, 0.455_f64, [64, 80, 128]),
            (0.4, 0.455, WHITE),
            (0., 0.54, WHITE),
        ] {
            let z = (1. - x * x - y * y).sqrt();
            let mark = rig.project_head_local(
                x * p.head_radius_x,
                y * p.head_radius_y,
                z * p.head_radius_z,
            );
            assert_eq!(sample(&pix, mark.pt), rgb, "offset {offset}, x={x}");
        }
    }
}

#[test]
fn white_tip_follows_the_tail_and_paws_stay_white_in_profile() {
    let mut renderer = StickerRenderer::new();
    for dir in [Direction8::Left, Direction8::Right] {
        for phase in [0.1, 0.35, 0.65, 0.85] {
            let pose =
                evaluate_clip_pose(ClipId::Run, phase, &COW_CAT, &ClipEvalDynamics::default());
            let angle = dir.angle_rad();
            let mut opts = RenderPetOptions::new(&pose, angle, &COW_CAT, 150., 176., 3.65);
            let rig = project_rig_pose(&pose, angle, opts.center_x, opts.ground_y, opts.scale);
            let pix = draw(&mut renderer, &opts);
            for (joint, rgb) in [(8, DARK), (11, WHITE)] {
                assert_eq!(
                    sample(&pix, rig.tail[joint]),
                    rgb,
                    "joint {joint} in {dir:?} at {phase}"
                );
            }
            // A grey depth crease may cross the pad. Compare with the
            // identical pose shaded entirely white, including that crease.
            opts.custom_primary_color = Some("#EEEFF2");
            let white = draw(&mut renderer, &opts);
            // The far hind paw can tuck fully behind the rump.
            let near = |l: paw_core::rig3d::ProjectedLimb, r: paw_core::rig3d::ProjectedLimb| {
                if l.paw.depth > r.paw.depth {
                    l
                } else {
                    r
                }
            };
            if dir == Direction8::Right && phase == 0.65 {
                // In this tucked stride the far pad projects inside the
                // dark rump. Painting the paw last would erase the patch.
                let hidden = ProjectedPoint {
                    sy: rig.leg_bl.paw.sy - 1.8 * opts.scale,
                    ..rig.leg_bl.paw
                };
                assert_ne!(sample(&pix, hidden), sample(&white, hidden));
            }
            for leg in [near(rig.leg_fl, rig.leg_fr), near(rig.leg_bl, rig.leg_br)] {
                let pad = ProjectedPoint {
                    sy: leg.paw.sy - 1.8 * opts.scale,
                    ..leg.paw
                };
                assert_eq!(
                    sample(&pix, pad),
                    sample(&white, pad),
                    "pad in {dir:?} at {phase}"
                );
            }
        }
    }
}

#[test]
fn markings_do_not_change_sticker_edges_or_alpha_in_any_clip() {
    let mut renderer = StickerRenderer::new();
    let plain = SpeciesProfile {
        coat: CoatPattern::Solid,
        ..COW_CAT
    };
    for (i, clip) in CLIP_LIST.iter().enumerate() {
        let dir = Direction8::ALL[i % 8];
        let pose = evaluate_clip_pose(clip.id, 0.62, &COW_CAT, &ClipEvalDynamics::default());
        let mut opts = RenderPetOptions::new(&pose, dir.angle_rad(), &plain, 150., 176., 3.);
        let before = draw(&mut renderer, &opts);
        opts.species = &COW_CAT;
        let after = draw(&mut renderer, &opts);
        let mut dark = 0;
        let mut light = 0;
        for (a, b) in before
            .data()
            .chunks_exact(4)
            .zip(after.data().chunks_exact(4))
        {
            assert_eq!(a[3], b[3], "{:?}", clip.id);
            if a == [246, 246, 243, 255] {
                assert_eq!(a, b, "{:?}", clip.id);
            }
            dark += usize::from(b[..3] == DARK);
            light += usize::from(b[..3] == WHITE);
        }
        assert!(
            dark > 100 && light > 100,
            "missing marking on {:?}",
            clip.id
        );
    }
}
