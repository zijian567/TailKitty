//! Use an oversized DPR-2 backing to catch pixels falling outside the real desktop windows.
use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
use paw_core::controller::ClickRipple;
use paw_core::rig3d::{PawImpactVfx, PawSide, SpeechBubbleVfx};
use paw_core::species::{BLACK_CAT, RENDER_SCALE};
use paw_core::types::{ClipId, Direction8};
use paw_core::LogicalRect;
use paw_render::layout::{BgSlotPlan, OverlayLayoutEngine};
use paw_render::sticker::{
    render_click_ripples, render_paw_impact_ticks_in_window, RenderPetOptions, StickerRenderer,
};
use paw_render::CpuFrameBuffer;

fn assert_fits(rect: LogicalRect, draw: impl FnOnce(&mut CpuFrameBuffer, f64, f64)) {
    const PAD: u32 = 48;
    let mut buf = CpuFrameBuffer::new(
        rect.width as u32 + PAD * 2,
        rect.height as u32 + PAD * 2,
        2.0,
    );
    draw(&mut buf, rect.x - PAD as f64, rect.y - PAD as f64);
    let border = (2 * PAD) as usize;
    let w = buf.physical_width() as usize;
    let h = buf.physical_height() as usize;
    let mut visible = false;
    for (y, row) in buf.rgba_bytes().chunks_exact(4 * w).enumerate() {
        for (x, pixel) in row.chunks_exact(4).enumerate() {
            if pixel[3] != 0 {
                visible = true;
                assert!(
                    (border..w - border).contains(&x) && (border..h - border).contains(&y),
                    "Pixel {x},{y} outside {rect:?}"
                );
            }
        }
    }
    assert!(visible, "Expected visible content in {rect:?}");
}

#[test]
fn black_cat_and_effects_fit_their_native_windows_at_default_and_maximum_size() {
    let cat = &BLACK_CAT;
    let mut renderer = StickerRenderer::new();
    let (x, y) = (701.375, 500.625);
    let angle = Direction8::Left.angle_rad();
    let ripple = ClickRipple {
        x: x + 720.0,
        y: y + 15.0,
        started_at: 1000.0,
        duration: 0.5,
        scale_mult: 1.4,
    };
    for size in [1.0, 2.5] {
        let scale = size * RENDER_SCALE;
        let mut layout = OverlayLayoutEngine::new_with_render_scale(x, y, 192, scale);
        for clip in [ClipId::Idle, ClipId::Run, ClipId::BothPaws, ClipId::Sleep] {
            let mut pose = evaluate_clip_pose(
                clip,
                0.594,
                cat,
                &ClipEvalDynamics {
                    run_overdrive: Some(1.0),
                    stride_scale: Some(1.8),
                    ..Default::default()
                },
            );
            if clip == ClipId::Run {
                // The fully extended leftward gallop and loud bubble give the widest footprint.
                pose.head.y += 2.0;
                pose.vfx.speech_bubble = Some(SpeechBubbleVfx {
                    progress: 1.0,
                    loud: true,
                    custom_text: None,
                });
            }
            if clip == ClipId::BothPaws {
                pose.vfx.paw_impact = Some(PawImpactVfx {
                    side: PawSide::Both,
                    progress: 0.99,
                    world_hit: Some((ripple.x, ripple.y)),
                });
            }
            let plan = layout.plan_frame(
                &pose,
                angle,
                cat,
                x,
                y,
                scale,
                scale,
                2.0,
                1.0 / 120.0,
                true,
                false,
                &[ripple],
                None,
            );
            assert!(plan.pet_tier <= 576);
            assert_fits(plan.pet_rect, |buf, ox, oy| {
                let mut opts = RenderPetOptions::new(&pose, angle, cat, x - ox, y - oy, scale);
                opts.surface_origin = (ox, oy);
                opts.render_world_hit_ticks = plan.render_world_hit_local;
                renderer.render(buf, &opts);
            });
            if clip == ClipId::BothPaws {
                let hit = plan
                    .remote_hit
                    .expect("Remote strike must keep its own surface");
                assert_fits(hit.rect, |buf, ox, oy| {
                    render_paw_impact_ticks_in_window(
                        buf,
                        hit.world_pt,
                        hit.progress,
                        scale,
                        (ox, oy),
                        angle,
                    );
                });
                let slot = plan
                    .bg_slots
                    .iter()
                    .find_map(|slot| match slot {
                        BgSlotPlan::ClickRipples(rp) => Some(rp),
                        _ => None,
                    })
                    .expect("Remote ripple must keep its own surface");
                assert_eq!(slot.slice(), &[ripple]);
                assert_fits(slot.rect, |buf, ox, oy| {
                    render_click_ripples(buf, slot.slice(), 1480.0, scale, ox, oy);
                });
            }
        }
    }
}
