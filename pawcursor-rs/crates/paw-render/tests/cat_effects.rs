use paw_core::clips::{evaluate_clip_pose, ClipEvalDynamics};
use paw_core::rig3d::{project_rig_pose, PawImpactVfx, PawSide};
use paw_core::species::{BLACK_CAT, RENDER_SCALE};
use paw_core::types::{ClipId, Direction8};
use paw_render::sticker::{
    estimate_pet_world_bounds, render_paw_impact_ticks_in_window, RenderPetOptions,
    StickerRenderer,
};
use paw_render::CpuFrameBuffer;

// sRGB luma after compositing the premultiplied buffer on white. Keep
// coverage separate from the thresholded checks below: brightness can
// drift even when every pixel stays on the same side of a threshold.
fn white_luma(p: &[u8]) -> f64 {
    0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64 + (255 - p[3]) as f64
}

// FNV-1a over reference sample positions and premultiplied RGBA, in row
// order. Include the coordinates so a missing pixel and a new one with
// the same color cannot cancel out. Positions use the mirrored web crop.
fn edge_signature<'a>(
    xs: std::ops::Range<usize>,
    ys: std::ops::Range<usize>,
    selected: impl Fn(usize, usize) -> bool,
    pixel: impl Fn(usize, usize) -> &'a [u8],
) -> (usize, u64) {
    let mut hash = 0xcbf29ce484222325u64;
    let mut count = 0;
    for y in ys {
        for x in xs.clone() {
            if selected(x, y) {
                let position = [x as u8, (x >> 8) as u8, y as u8, (y >> 8) as u8];
                for &byte in position.iter().chain(pixel(x, y)) {
                    hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
                }
                count += 1;
            }
        }
    }
    (count, hash)
}

// Area and first and mixed moments of a reference crop. These distinguish
// a shifted or differently curved line from one with the same pixel count.
fn crop_moments(
    xs: std::ops::Range<usize>,
    ys: std::ops::Range<usize>,
    inside: impl Fn(usize, usize) -> bool,
) -> [usize; 4] {
    let mut m = [0; 4];
    for (dy, y) in ys.enumerate() {
        for (dx, x) in xs.clone().enumerate() {
            if inside(x, y) {
                m[0] += 1;
                m[1] += dx;
                m[2] += dy;
                m[3] += dx * dy;
            }
        }
    }
    m
}

#[test]
fn recovered_profile_preserves_ear_eye_tail_and_planted_toes() {
    let cat = &BLACK_CAT;
    let pose = evaluate_clip_pose(ClipId::SpinAndFall, 1., cat, &ClipEvalDynamics::default());
    let mut renderer = StickerRenderer::new();
    let mut buf = CpuFrameBuffer::new(796, 664, 1.);
    // Same 2x viewport as the frame comparison. Mirror the sample locations
    // so either view can catch a depth-ordering error in the near ear.
    for dir in [Direction8::Left, Direction8::Right] {
        let opts = RenderPetOptions::new(&pose, dir.angle_rad(), cat, 398., 507.6, 880. / 146.);
        buf.clear_transparent();
        renderer.render(&mut buf, &opts);
        let pixel = |x: usize, y: usize| {
            let x = if dir == Direction8::Left { 795 - x } else { x };
            let i = (y * 796 + x) * 4;
            &buf.rgba_bytes()[i..i + 4]
        };
        // At this scale the local renders have 160 px of extra headroom.
        // Compare premultiplied pixels composited over white, excluding paper.
        let ink = |x: usize, y: usize| {
            let p = pixel(x, y + 160);
            p[3].saturating_sub(p[0].max(p[1]).max(p[2])) > 150
        };
        let ear_top = (90..115).find(|&y| (436..480).any(|x| ink(x, y))).unwrap();
        assert!(
            (101..=103).contains(&ear_top),
            "ear tip {dir:?} at {ear_top}"
        );
        let tail_top = (100..150).find(|&y| (238..310).any(|x| ink(x, y))).unwrap();
        let expected = if dir == Direction8::Left { 113 } else { 136 };
        assert_eq!(tail_top, expected, "tail tip in {dir:?}");
        // The two views have different foreshortening. Compare the
        // inside and outside of both arcs, including the paper edge.
        let (fur, paper) = if dir == Direction8::Left {
            (
                [2563, 122825, 217440, 11587515],
                [5396, 247874, 415534, 21366747],
            )
        } else {
            (
                [2197, 107925, 207483, 11046070],
                [4716, 220625, 405092, 20686037],
            )
        };
        assert_eq!(
            crop_moments(238..338, 110..244, ink),
            fur,
            "tail fur {dir:?}"
        );
        assert_eq!(
            crop_moments(238..338, 110..244, |x, y| pixel(x, y + 160)[3] > 127),
            paper,
            "tail paper {dir:?}"
        );
        if dir == Direction8::Left {
            // Height alone would also accept a pointed cap. Check both
            // sides of the arc while it widens into the shaft.
            for (dy, l, r) in [(0, 273, 278), (1, 272, 279), (2, 272, 280), (3, 271, 280)] {
                let row = tail_top + dy;
                assert!((l..=r).all(|x| ink(x, row)), "narrow cap at y={row}");
                assert!(!ink(l - 1, row) && !ink(r + 1, row), "wide cap at y={row}");
            }
        }
        // The edge band contains every pixel whose 3x3 neighborhood
        // includes both paper and ink. Check both sides of the boundary.
        let boundary = |x: usize, y: usize| {
            (y - 1..=y + 1).any(|v| (x - 1..=x + 1).any(|u| ink(u, v) != ink(x, y)))
        };
        let reference = if dir == Direction8::Left {
            (722, 0x56a47c7785a10559)
        } else {
            (630, 0xb4519b6b6a6b65c0)
        };
        assert_eq!(
            edge_signature(238..338, 110..244, boundary, |x, y| pixel(x, y + 160)),
            reference,
            "{dir:?} tail RGBA"
        );
        // Check the paper coverage and fur together. The white outer rim
        // can move a full pixel without affecting the dark silhouette.
        let mut coverage = 0.;
        let mut tail_light = 0.;
        for y in 110..244 {
            for x in 238..338 {
                let p = pixel(x, y + 160);
                coverage += p[3] as f64 / 255.;
                tail_light += white_luma(p);
            }
        }
        let (area, light) = if dir == Direction8::Left {
            (5391.04, 204.705)
        } else {
            (4719.58, 211.752)
        };
        assert!(
            (coverage - area).abs() < 10.,
            "{dir:?} tail paper {coverage}"
        );
        assert!(
            (tail_light / 13400. - light).abs() < 0.025,
            "{dir:?} tail luma"
        );

        let shaft = (238..310).filter(|&x| ink(x, 200)).count();
        assert!((17..=20).contains(&shaft), "tail width {dir:?} is {shaft}");
        // Follow the inner creases from the knee to the ankle. A misplaced
        // interior stroke is invisible to the dark-silhouette comparison.
        let crease = |x: usize, y: usize| {
            let rgba = pixel(x, y + 160);
            (29..105).contains(&rgba[0])
                && rgba[3] == 255
                && (y - 2..=y + 2).all(|v| (x - 2..=x + 2).all(|u| ink(u, v)))
        };
        let expected = if dir == Direction8::Left {
            [110, 12042, 2848, 307286]
        } else {
            [110, 12163, 2841, 310522]
        };
        assert_eq!(
            crop_moments(298..540, 295..379, crease),
            expected,
            "{dir:?}"
        );
        let reference = if dir == Direction8::Left {
            0x70b3488c58082beb
        } else {
            0x65bc2c0e1f3bdd25
        };
        assert_eq!(
            edge_signature(298..540, 295..379, crease, |x, y| pixel(x, y + 160)),
            (110, reference),
            "{dir:?} crease RGBA"
        );
        let mut gray = 0.;
        for y in 295..379 {
            for x in 298..540 {
                if crease(x, y) {
                    gray += white_luma(pixel(x, y + 160));
                }
            }
        }
        let reference = if dir == Direction8::Left {
            52.655
        } else {
            52.600
        };
        assert!(
            (gray / 110. - reference).abs() < 0.5,
            "{dir:?} crease luma {}",
            gray / 110.
        );
        for (xs, top, bottom, samples) in [
            (
                326..346,
                310,
                334,
                [(315, 335.5), (325, 339.5), (330, 337.)],
            ),
            (
                451..472,
                301,
                335,
                [(310, 458.5), (320, 458.5), (330, 461.5)],
            ),
        ] {
            let mut rows = (295usize..345).filter(|&y| xs.clone().any(|x| crease(x, y)));
            assert!(rows.next().unwrap().abs_diff(top) <= 1);
            assert!(rows.next_back().unwrap().abs_diff(bottom) <= 1);
            for (y, expected) in samples {
                let mut line = xs.clone().filter(|&x| crease(x, y));
                let first = line.next().expect("missing leg crease");
                let last = line.next_back().unwrap_or(first);
                let center = (first + last) as f64 * 0.5;
                assert!((center - expected).abs() <= 1., "{dir:?} y={y} x={center}");
            }
        }
        // The back toes reach forward, with the front heel just clear of them.
        let back = (320..398).rfind(|&x| ink(x, 354)).unwrap();
        let front = (398..480).find(|&x| ink(x, 354)).unwrap();
        assert!((367..=369).contains(&back) && (434..=436).contains(&front));
        for y in 370..=374 {
            let gold = |x| {
                let p = pixel(x, y);
                p[0].saturating_sub(p[2]) > 77 && p[3] > 180
            };
            assert!(
                (500..507).any(gold) && !(507..511).any(gold) && (511..518).any(gold),
                "clipped profile eye in {dir:?} at {y}"
            );
        }
        for y in 308..=312 {
            assert!(
                (464..474).any(|x| {
                    let p = pixel(x, y);
                    (25..100).contains(&p[0]) && p[0].abs_diff(p[1]) < 10 && p[3] > 220
                }),
                "missing ear seam in {dir:?} at {y}"
            );
        }
    }
}

#[test]
fn dizzy_stars_and_call_have_distinct_entrances_and_exits() {
    let cat = &BLACK_CAT;
    let dynamics = ClipEvalDynamics::default();
    // Frame numbers here are zero-based, as in the animation scrubber.
    for i in 0..48 {
        let pose = evaluate_clip_pose(ClipId::SpinAndFall, i as f64 / 47., cat, &dynamics);
        assert_eq!(
            pose.vfx.dizzy_stars.is_some(),
            (25..=42).contains(&i),
            "spin {i}"
        );
        if let Some(phase) = pose.vfx.dizzy_stars {
            assert!((0.0..=1.0).contains(&phase));
        }
        // On the last star frame the normal eyes have already returned.
        assert_eq!(pose.eye_dizzy > 0.35, (8..=41).contains(&i), "eyes {i}");
    }
    for i in 0..28 {
        let pose = evaluate_clip_pose(ClipId::Meow, i as f64 / 27., cat, &dynamics);
        let pop = pose.vfx.speech_bubble.map_or(0., |b| b.progress);
        assert_eq!(pop > 0.05, (2..=24).contains(&i), "meow {i}");
        if (5..=19).contains(&i) {
            assert!((pop - 1.).abs() < 0.001, "unstable full-size call at {i}");
        }
    }
}

#[test]
fn five_stars_orbit_the_head_and_fade_at_both_ends() {
    use std::collections::HashSet;

    let cat = &BLACK_CAT;
    let mut renderer = StickerRenderer::new();
    // From this direction all five stars clear the raised paws. Measure rendered
    // gold pixels relative to the moving head, excluding the eyes below them.
    let angle = Direction8::DownLeft.angle_rad();
    let scale = 6.0;
    let mut buf = CpuFrameBuffer::new(580, 510, 1.);
    for i in [25, 26, 28, 32, 35, 40, 41, 42] {
        let pose = evaluate_clip_pose(
            ClipId::SpinAndFall,
            i as f64 / 47.,
            cat,
            &ClipEvalDynamics::default(),
        );
        let head = project_rig_pose(&pose, angle, 290., 424., scale).head;
        let opts = RenderPetOptions::new(&pose, angle, cat, 290., 424., scale);
        buf.clear_transparent();
        renderer.render(&mut buf, &opts);
        let mut gold = HashSet::new();
        let mut peak = 0;
        for (idx, rgba) in buf.rgba_bytes().chunks_exact(4).enumerate() {
            let (x, y) = ((idx % 580) as i32, (idx / 580) as i32);
            let color = rgba[0].saturating_sub(rgba[2]);
            if (y as f64) < head.sy - 11. * scale && color > 7 {
                peak = peak.max(color);
                gold.insert((x, y));
            }
        }
        let mut centers = Vec::new();
        while let Some(&seed) = gold.iter().next() {
            gold.remove(&seed);
            let mut queue = vec![seed];
            let (mut sx, mut sy, mut count) = (0, 0, 0);
            while let Some((x, y)) = queue.pop() {
                sx += x;
                sy += y;
                count += 1;
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        let p = (x + dx, y + dy);
                        if gold.remove(&p) {
                            queue.push(p);
                        }
                    }
                }
            }
            if count > 7 {
                centers.push((
                    (sx as f64 / count as f64 + 0.5 - head.sx) / scale,
                    (sy as f64 / count as f64 + 0.5 - head.sy) / scale,
                ));
            }
        }
        assert_eq!(centers.len(), 5, "frame {i}");
        let cy = centers.iter().map(|p| p.1).sum::<f64>() / 5.;
        assert!((cy + 18.55).abs() < 0.15, "frame {i} center {cy}");
        let rx = (0.4 * centers.iter().map(|p| p.0 * p.0).sum::<f64>()).sqrt();
        match i {
            25 | 42 => assert!(peak < 30 && rx < 9.),
            26 | 41 => assert!((70..165).contains(&peak) && (9.0..11.0).contains(&rx)),
            _ => assert!(peak > 165 && (11.8..12.2).contains(&rx)),
        }
        if i == 32 {
            // The nearest star has swung to the center, in front of the head.
            let near = centers.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
            assert!(near.0.abs() < 0.8 && (-14.5..-13.5).contains(&near.1));
        }
    }
}

#[test]
fn rear_star_peeks_around_the_paw_then_disappears() {
    let cat = &BLACK_CAT;
    let mut renderer = StickerRenderer::new();
    let mut buf = CpuFrameBuffer::new(796, 664, 1.);
    // Zero-based frames, sampled at the comparison scale. The visible gold
    // shrinks from 60 to 45 to zero pixels as the paw crosses the orbit.
    // Looking straight down, only a tiny glint remains behind the ear.
    for (dir, frame, xs, ys, area) in [
        (Direction8::DownRight, 30, 320..356, 342..370, 58..=62),
        (Direction8::DownRight, 31, 328..360, 331..359, 43..=47),
        (Direction8::DownRight, 32, 347..376, 322..353, 0..=0),
        (Direction8::Down, 39, 363..386, 319..343, 1..=7),
    ] {
        let pose = evaluate_clip_pose(
            ClipId::SpinAndFall,
            frame as f64 / 47.,
            cat,
            &ClipEvalDynamics::default(),
        );
        let opts = RenderPetOptions::new(&pose, dir.angle_rad(), cat, 398., 507.6, 880. / 146.);
        buf.clear_transparent();
        renderer.render(&mut buf, &opts);
        let pixel = |x: usize, y: usize| {
            let idx = (y * 796 + x) * 4;
            &buf.rgba_bytes()[idx..idx + 4]
        };
        let is_gold = |x, y| {
            let rgba = pixel(x, y);
            rgba[0].saturating_sub(rgba[2]) >= 40
        };
        let mut gold = 0;
        let mut widths = Vec::new();
        let mut center = (0., 0.);
        for y in ys {
            let Some(left) = xs.clone().find(|&x| is_gold(x, y)) else {
                continue;
            };
            let right = xs.clone().rfind(|&x| is_gold(x, y)).unwrap();
            let width = (left..=right).filter(|&x| is_gold(x, y)).count();
            if dir == Direction8::DownRight {
                // Check both edges on every scanline. Neither a gap in the gold
                // nor a hole in the paper should open up as the paw passes.
                assert_eq!(width, right + 1 - left, "split gold {frame} {y}");
                let white = |x| pixel(x, y)[2] >= 170;
                assert!((left - 2..left).all(white), "outer rim {frame} {y}");
                assert!((right + 1..=right + 5).all(white), "paw rim {frame} {y}");
            }
            widths.push(width);
            gold += width;
            center.0 += (left + right + 1) as f64 * 0.5 * width as f64;
            center.1 += (y as f64 + 0.5) * width as f64;
        }
        assert!(area.contains(&gold), "frame {frame} gold {gold}");
        if frame == 31 {
            assert_eq!(gold, 45);
            assert_eq!(
                crop_moments(328..360, 331..359, is_gold),
                [45, 462, 556, 5786]
            );
            let paw = |x, y| {
                let p = pixel(x, y);
                p[3].saturating_sub(p[0].max(p[1]).max(p[2])) > 150
            };
            assert_eq!(
                crop_moments(328..360, 331..359, paw),
                [306, 7950, 4265, 110224],
                "the curled heel must not leave a two-pixel gap"
            );
            // A partially covered edge on the right still carries gold.
            for y in 339..344 {
                assert!(pixel(340, y)[2] <= 175 && pixel(341, y)[2] > 201);
            }
            // At the paw the white rim widens above the gold point and
            // tapers below it. Count paper on both sides of the glint.
            let is_paper = |x, y| {
                let p = pixel(x, y);
                let a = p[3] as u32;
                a > 127
                    && p[0] as u32 * 255 > 216 * a
                    && p[1] as u32 * 255 > 201 * a
                    && p[2] as u32 * 255 > 175 * a
            };
            assert_eq!(
                crop_moments(328..360, 331..359, is_paper),
                [333, 4437, 4255, 56810]
            );
            assert_eq!(
                edge_signature(
                    328..360,
                    171..199,
                    |x, y| is_paper(x, y + 160),
                    |x, y| pixel(x, y + 160)
                ),
                (333, 0x61b86b265d980562),
                "white edge RGBA including translucent pixels"
            );
            let mut paper_light = 0.;
            let mut total_light = 0.;
            for y in 331..359 {
                for x in 328..360 {
                    let light = white_luma(pixel(x, y));
                    if is_paper(x, y) {
                        paper_light += light;
                    }
                    total_light += light;
                }
            }
            assert!((paper_light / 333. - 245.604).abs() < 0.04);
            assert!((total_light / 896. - 163.142).abs() < 0.05);
            for (y, expected) in [(331, 12usize), (337, 17), (346, 10), (357, 8)] {
                let paper = (328..360).filter(|&x| is_paper(x, y)).count();
                assert!(paper.abs_diff(expected) <= 1, "rim at y={y} is {paper}px");
            }
            // Check antialiasing where the heel rejoins the white rim.
            // A shift in the edge can be invisible in the crop average.
            for (x, y, reference) in [(351, 331, 245.78), (348, 354, 218.78), (348, 355, 245.78)] {
                let actual = white_luma(pixel(x, y));
                assert!(
                    (actual - reference).abs() < 6.,
                    "heel ({x}, {y}) luma {actual}"
                );
            }
            // The broad upper point narrows to a continuous three-pixel stem.
            assert_eq!(widths.len(), 12);
            assert_eq!(widths[1], 7);
            assert!(widths[5..11].iter().all(|&w| w == 3));
            assert!((center.0 / gold as f64 - 338.77).abs() < 0.25);
            assert!((center.1 / gold as f64 - 343.86).abs() < 0.25);
            assert!(pixel(350, 341)[0] < 96 && pixel(350, 341)[3] > 245);
        }
    }
}

#[test]
fn world_hit_uses_identical_pixels_across_surface_ownership_changes() {
    let cat = &BLACK_CAT;
    let origin = (-462.25, 643.75);
    let hit = (origin.0 + 229.5, origin.1 + 105.25);
    let mut pose = evaluate_clip_pose(ClipId::LeftPaw, 0.45, cat, &ClipEvalDynamics::default());
    let mut renderer = StickerRenderer::new();
    let mut local = CpuFrameBuffer::new(300, 200, 2.);
    let mut remote = CpuFrameBuffer::new(300, 200, 2.);
    let scale = RENDER_SCALE;
    for direction in [Direction8::DownRight, Direction8::Left, Direction8::Up] {
        let angle = direction.angle_rad();
        for progress in [0.0, 0.56] {
            pose.vfx.paw_impact = Some(PawImpactVfx {
                side: PawSide::Left,
                progress,
                world_hit: Some(hit),
            });
            let mut opts = RenderPetOptions::new(&pose, angle, cat, 85., 122., scale);
            opts.surface_origin = origin;
            local.clear_transparent();
            remote.clear_transparent();
            renderer.render(&mut local, &opts);
            render_paw_impact_ticks_in_window(
                &mut remote,
                hit,
                progress,
                scale,
                origin,
                angle,
            );
            let width = local.physical_width() as usize;
            let mut covered = 0;
            let mut along = 0.0;
            for (i, px) in remote.rgba_bytes().chunks_exact(4).enumerate() {
                let (x, y) = (i % width, i / width);
                if x >= 376 {
                    assert_eq!(&local.rgba_bytes()[4 * i..4 * i + 4], px, "{x},{y}");
                }
                if px[3] > 0 {
                    covered += 1;
                    along += (x as f64 - 459.) * angle.cos() + (y as f64 - 210.5) * angle.sin();
                }
            }
            assert!(covered > 100 && along > 0.0, "empty or inverted impact fan");
        }
    }
}

#[test]
fn black_cat_effects_fit_the_planned_bounds_on_retina() {
    let cat = &BLACK_CAT;
    let mut renderer = StickerRenderer::new();
    let mut buffer = CpuFrameBuffer::new(340, 260, 2.);
    for (clip, phase, direction) in [
        (ClipId::Sleep, 0.28, Direction8::Left),
        (ClipId::PurrAndTurn, 0.46, Direction8::DownLeft),
        (ClipId::SpinAndFall, 0.67, Direction8::DownRight),
        (ClipId::Meow, 0.5, Direction8::DownRight),
        (ClipId::BothPaws, 0.58, Direction8::Down),
    ] {
        let pose = evaluate_clip_pose(clip, phase, cat, &ClipEvalDynamics::default());
        let angle = direction.angle_rad();
        let scale = RENDER_SCALE;
        let opts = RenderPetOptions::new(&pose, angle, cat, 170., 180., scale);
        let estimated = estimate_pet_world_bounds(
            &pose,
            angle,
            cat,
            170.,
            180.,
            scale,
            opts.outline_width,
            opts.show_ground_shadow,
            false,
        );
        buffer.clear_transparent();
        let tight = renderer.render(&mut buffer, &opts).tight_bounds;
        let width = buffer.physical_width() as usize;
        let mut visible = false;
        for (i, pixel) in buffer.rgba_bytes().chunks_exact(4).enumerate() {
            if pixel[3] == 0 {
                continue;
            }
            visible = true;
            let (x, y) = ((i % width) as f64, (i / width) as f64);
            for b in [estimated, tight] {
                assert!(
                    x >= (b.x * 2.).floor()
                        && x < (b.right() * 2.).ceil()
                        && y >= (b.y * 2.).floor()
                        && y < (b.bottom() * 2.).ceil(),
                    "{clip:?} pixel {x},{y} outside {b:?}"
                );
            }
        }
        assert!(visible);
    }
}

#[test]
fn the_forepaw_covers_only_the_crossed_part_of_the_spiral() {
    let cat = &BLACK_CAT;
    let mut renderer = StickerRenderer::new();
    let mut buf = CpuFrameBuffer::new(320, 260, 2.);
    let angle = Direction8::Left.angle_rad();
    let scale = 3.;
    let mut eye_area = |i| {
        let pose = evaluate_clip_pose(
            ClipId::SpinAndFall,
            i as f64 / 47.,
            cat,
            &ClipEvalDynamics::default(),
        );
        let head = project_rig_pose(&pose, angle, 160., 180., scale).head;
        buf.clear_transparent();
        let opts = RenderPetOptions::new(&pose, angle, cat, 160., 180., scale);
        renderer.render(&mut buf, &opts);
        buf.rgba_bytes()
            .chunks_exact(4)
            .enumerate()
            .filter(|(index, px)| {
                let dx = (*index % 640) as f64 + 0.5 - head.sx * 2.;
                let dy = (*index / 640) as f64 + 0.5 - head.sy * 2.;
                dx.hypot(dy) < 64. && px[0].saturating_sub(px[2]) > 110
            })
            .count()
    };
    let before = eye_area(28);
    let covered = eye_area(29);
    let after = eye_area(30);
    assert!(
        covered > 20 && covered < before && before < after,
        "{before}/{covered}/{after}"
    );
    // The scratch mask must be empty again on the next pass.
    assert_eq!(eye_area(29), covered);
}
