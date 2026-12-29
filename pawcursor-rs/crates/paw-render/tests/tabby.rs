use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
use paw_core::rig3d::project_rig_pose;
use paw_core::species::{CoatPattern, SpeciesProfile, ORANGE_CAT};
use paw_core::types::{ClipId, Direction8, CLIP_LIST};
use paw_render::sticker::{RenderPetOptions, StickerRenderer};
use tiny_skia::Pixmap;

fn render(renderer: &mut StickerRenderer, opts: &RenderPetOptions<'_>) -> Pixmap {
    let mut pix = Pixmap::new(280, 240).unwrap();
    renderer.render_to_pixmap(&mut pix, 1., opts);
    pix
}

#[test]
fn tabby_preserves_silhouette_paper_and_plain_coat_after_switching() {
    // Same palette on the plain coat isolates changes to the pattern and pupils.
    let plain = SpeciesProfile {
        coat: CoatPattern::Solid,
        ..ORANGE_CAT
    };
    let mut renderer = StickerRenderer::new();
    for (i, clip) in CLIP_LIST.iter().enumerate() {
        let dir = Direction8::ALL[i % Direction8::ALL.len()];
        let pose = evaluate_clip_pose(clip.id, 0.62, &ORANGE_CAT, &ClipEvalDynamics::default());
        let mut opts = RenderPetOptions::new(&pose, dir.angle_rad(), &plain, 140., 175., 3.);
        let before = render(&mut renderer, &opts);
        opts.species = &ORANGE_CAT;
        let striped = render(&mut renderer, &opts);
        let mut changed = 0;
        for (a, b) in before
            .data()
            .chunks_exact(4)
            .zip(striped.data().chunks_exact(4))
        {
            if a != b {
                changed += 1;
                assert_eq!(a[3], b[3], "silhouette changed for {:?}", clip.id);
                assert_ne!(a, [246, 246, 243, 255], "paper changed for {:?}", clip.id);
            }
        }
        assert!(changed > 100, "missing stripes on {:?}", clip.id);
        opts.species = &plain;
        assert_eq!(before.data(), render(&mut renderer, &opts).data());
    }
}

#[test]
fn head_markings_face_forward_and_follow_custom_colors() {
    let pose = evaluate_clip_pose(ClipId::Idle, 0.2, &ORANGE_CAT, &ClipEvalDynamics::default());
    let mut renderer = StickerRenderer::new();
    let mut opts = RenderPetOptions::new(
        &pose,
        Direction8::Down.angle_rad(),
        &ORANGE_CAT,
        140.,
        120.,
        5.,
    );
    opts.head_only = true;
    let count =
        |pix: &Pixmap, rgb: [u8; 3]| pix.data().chunks_exact(4).filter(|p| p[..3] == rgb).count();
    let front = render(&mut renderer, &opts);
    assert!(count(&front, [189, 91, 28]) > 160);
    assert!(count(&front, [255, 230, 180]) > 120);
    assert!(count(&front, [37, 32, 28]) > 90);
    opts.custom_primary_color = Some("#739DBB");
    opts.custom_eye_color = Some("#CC2244");
    let custom = render(&mut renderer, &opts);
    assert!(count(&custom, [115, 157, 187]) > 300);
    assert!(count(&custom, [204, 34, 68]) > 50);
    assert_eq!(count(&custom, [243, 151, 57]), 0);
    opts.facing_angle_rad = Direction8::Up.angle_rad();
    let rear = render(&mut renderer, &opts);
    assert_eq!(count(&rear, [255, 230, 180]), 0);
    assert_eq!(count(&rear, [37, 32, 28]), 0);
}

#[test]
fn tail_rings_survive_lateral_mirroring() {
    let pose = evaluate_clip_pose(ClipId::Idle, 0.2, &ORANGE_CAT, &ClipEvalDynamics::default());
    let mut renderer = StickerRenderer::new();
    for dir in [Direction8::Left, Direction8::Right] {
        let opts = RenderPetOptions::new(&pose, dir.angle_rad(), &ORANGE_CAT, 140., 190., 4.);
        let rig = project_rig_pose(
            &pose,
            opts.facing_angle_rad,
            opts.center_x,
            opts.ground_y,
            opts.scale,
        );
        let pix = render(&mut renderer, &opts);
        for (i, color) in [
            (7, [189, 91, 28]),
            (8, [243, 151, 57]),
            (9, [189, 91, 28]),
            (10, [243, 151, 57]),
        ] {
            let p = rig.tail[i];
            let off = (p.sy as usize * 280 + p.sx as usize) * 4;
            assert_eq!(pix.data()[off..off + 3], color, "joint {i} in {dir:?}");
        }
    }
}
