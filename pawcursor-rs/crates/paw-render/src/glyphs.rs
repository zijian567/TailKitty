//! Crisp zero-font-dependency vector glyphs & geometric primitives for `tiny-skia`:
//! - Speech bubble vocal glyphs (`MEOW`, `WOOF`, `ARF`, `YAP`, `PEEP`, `THUMP`, `!`, plus full A-Z & 0-9)
//! - Sleep `Z` / `z` vector glyphs
//! - Hearts, 5-point stars, Archimedean spiral eyes, capsules, rotated ellipses & elliptical arcs.

use std::f32::consts::{FRAC_PI_2, PI, TAU};
use tiny_skia::{Color, Path, PathBuilder};

/// Strictly parses valid ASCII CSS hex colors (`#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`).
/// Returns `None` on empty, malformed, 5/7-digit, or non-ASCII strings (zero UTF-8 slice panics!).
pub fn parse_hex_color_checked(hex: &str, alpha_override: Option<f32>) -> Option<Color> {
    let trimmed = hex.trim();
    if !trimmed.is_ascii() || !trimmed.starts_with('#') {
        return None;
    }
    let s = &trimmed[1..];
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (r, g, b, a) = match s.len() {
        3 => (
            u8::from_str_radix(&s[0..1], 16).ok()? * 17,
            u8::from_str_radix(&s[1..2], 16).ok()? * 17,
            u8::from_str_radix(&s[2..3], 16).ok()? * 17,
            255u8,
        ),
        4 => (
            u8::from_str_radix(&s[0..1], 16).ok()? * 17,
            u8::from_str_radix(&s[1..2], 16).ok()? * 17,
            u8::from_str_radix(&s[2..3], 16).ok()? * 17,
            u8::from_str_radix(&s[3..4], 16).ok()? * 17,
        ),
        6 => (
            u8::from_str_radix(&s[0..2], 16).ok()?,
            u8::from_str_radix(&s[2..4], 16).ok()?,
            u8::from_str_radix(&s[4..6], 16).ok()?,
            255u8,
        ),
        8 => (
            u8::from_str_radix(&s[0..2], 16).ok()?,
            u8::from_str_radix(&s[2..4], 16).ok()?,
            u8::from_str_radix(&s[4..6], 16).ok()?,
            u8::from_str_radix(&s[6..8], 16).ok()?,
        ),
        _ => return None,
    };
    let af = match alpha_override {
        Some(o) if o.is_finite() => ((a as f32 / 255.0) * o).clamp(0.0, 1.0),
        Some(_) => return None,
        None => (a as f32 / 255.0).clamp(0.0, 1.0),
    };
    Color::from_rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, af)
}

/// Convenience helper for trusted static hex constants (falls back to `Color::BLACK` if invalid).
pub fn parse_hex_color(hex: &str, alpha_override: Option<f32>) -> Color {
    parse_hex_color_checked(hex, alpha_override).unwrap_or(Color::BLACK)
}

/// Appends an axis-aligned or rotated ellipse (cubic Bezier approximation) to `pb`.
pub fn add_ellipse_rot(pb: &mut PathBuilder, cx: f32, cy: f32, rx: f32, ry: f32, rot: f32) {
    if rx <= 0.01 || ry <= 0.01 {
        return;
    }
    const K: f32 = 0.552_284_8;
    let kx = rx * K;
    let ky = ry * K;
    let (c, s) = (rot.cos(), rot.sin());
    let pt = |x: f32, y: f32| -> (f32, f32) { (cx + x * c - y * s, cy + x * s + y * c) };

    let p0 = pt(rx, 0.0);
    let c1 = pt(rx, ky);
    let c2 = pt(kx, ry);
    let p1 = pt(0.0, ry);
    let c3 = pt(-kx, ry);
    let c4 = pt(-rx, ky);
    let p2 = pt(-rx, 0.0);
    let c5 = pt(-rx, -ky);
    let c6 = pt(-kx, -ry);
    let p3 = pt(0.0, -ry);
    let c7 = pt(kx, -ry);
    let c8 = pt(rx, -ky);

    pb.move_to(p0.0, p0.1);
    pb.cubic_to(c1.0, c1.1, c2.0, c2.1, p1.0, p1.1);
    pb.cubic_to(c3.0, c3.1, c4.0, c4.1, p2.0, p2.1);
    pb.cubic_to(c5.0, c5.1, c6.0, c6.1, p3.0, p3.1);
    pb.cubic_to(c7.0, c7.1, c8.0, c8.1, p0.0, p0.1);
    pb.close();
}

pub fn build_ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32, rot: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    add_ellipse_rot(&mut pb, cx, cy, rx, ry, rot);
    pb.finish()
}

pub fn build_circle_path(cx: f32, cy: f32, r: f32) -> Option<Path> {
    build_ellipse_path(cx, cy, r, r, 0.0)
}

/// Builds an elliptical clockwise open arc matching Canvas2D `ctx.ellipse(cx, cy, rx, ry, 0, start, end, false)`.
pub fn build_elliptical_arc_path(
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    start_angle: f32,
    end_angle: f32,
) -> Option<Path> {
    if !cx.is_finite()
        || !cy.is_finite()
        || !rx.is_finite()
        || !ry.is_finite()
        || !start_angle.is_finite()
        || !end_angle.is_finite()
        || rx <= 0.01
        || ry <= 0.01
    {
        return None;
    }
    // Bounded O(1) modular reduction in f64 so huge finite angles (e.g. 1e9) never spin in a loop!
    let raw_diff = (end_angle as f64) - (start_angle as f64);
    let sweep64 = if raw_diff >= std::f64::consts::TAU {
        std::f64::consts::TAU
    } else {
        let m = raw_diff.rem_euclid(std::f64::consts::TAU);
        if m == 0.0 && raw_diff != 0.0 {
            std::f64::consts::TAU
        } else {
            m
        }
    };
    let sweep = sweep64 as f32;
    if !sweep.is_finite() || sweep < 1e-4 {
        return None;
    }
    let segs = ((sweep / FRAC_PI_2).ceil() as usize).clamp(1, 8);
    let d_theta = sweep / (segs as f32);
    let alpha = (4.0 / 3.0) * (d_theta * 0.25).tan();

    // Reduce start_angle modulo TAU in f64 before stepping in f32 so huge finite angles (e.g. 1e9)
    // retain full geometric precision instead of suffering f32 ULP collapse (P2-R3-03)!
    let mut a0 = (start_angle as f64).rem_euclid(std::f64::consts::TAU) as f32;
    let mut pb = PathBuilder::new();
    pb.move_to(cx + rx * a0.cos(), cy + ry * a0.sin());
    for _ in 0..segs {
        let a1 = a0 + d_theta;
        let (c0, s0) = (a0.cos(), a0.sin());
        let (c1, s1) = (a1.cos(), a1.sin());
        let cp1x = cx + rx * (c0 - alpha * s0);
        let cp1y = cy + ry * (s0 + alpha * c0);
        let cp2x = cx + rx * (c1 + alpha * s1);
        let cp2y = cy + ry * (s1 - alpha * c1);
        pb.cubic_to(cp1x, cp1y, cp2x, cp2y, cx + rx * c1, cy + ry * s1);
        a0 = a1;
    }
    pb.finish()
}

/// Builds a rounded variable-radius capsule matching `drawCapsulePath` in `stickerRenderer.ts`.
pub fn build_capsule_path(
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    ra: f32,
    rb: f32,
) -> Option<Path> {
    let dx = bx - ax;
    let dy = by - ay;
    let dist = dx.hypot(dy);
    if dist < 0.4 {
        return build_circle_path(ax, ay, ra.max(rb));
    }
    let angle = dy.atan2(dx);
    let sin_diff = ((ra - rb) / dist).clamp(-0.98, 0.98);
    let offset = sin_diff.asin();

    let a_start = angle + FRAC_PI_2 - offset;
    let a_end = angle - FRAC_PI_2 + offset;
    let b_start = angle - FRAC_PI_2 + offset;
    let b_end = angle + FRAC_PI_2 - offset;

    // Normalize clockwise sweeps (`anticlockwise = false` in Canvas2D means increasing angle!)
    let mut a_sweep = a_end - a_start;
    while a_sweep <= 0.0 {
        a_sweep += TAU;
    }
    let mut b_sweep = b_end - b_start;
    while b_sweep <= 0.0 {
        b_sweep += TAU;
    }

    let mut pb = PathBuilder::new();
    let append_arc = |pb: &mut PathBuilder, cx: f32, cy: f32, r: f32, start: f32, sweep: f32, first: bool| {
        let segs = ((sweep / FRAC_PI_2).ceil() as usize).clamp(1, 8);
        let dt = sweep / (segs as f32);
        let k = (4.0 / 3.0) * (dt * 0.25).tan();
        let mut a0 = start;
        if first {
            pb.move_to(cx + r * a0.cos(), cy + r * a0.sin());
        } else {
            pb.line_to(cx + r * a0.cos(), cy + r * a0.sin());
        }
        for _ in 0..segs {
            let a1 = a0 + dt;
            let (c0, s0) = (a0.cos(), a0.sin());
            let (c1, s1) = (a1.cos(), a1.sin());
            pb.cubic_to(
                cx + r * (c0 - k * s0),
                cy + r * (s0 + k * c0),
                cx + r * (c1 + k * s1),
                cy + r * (s1 - k * c1),
                cx + r * c1,
                cy + r * s1,
            );
            a0 = a1;
        }
    };

    append_arc(&mut pb, ax, ay, ra, a_start, a_sweep, true);
    append_arc(&mut pb, bx, by, rb, b_start, b_sweep, false);
    pb.close();
    pb.finish()
}

pub fn build_heart_path(x: f32, y: f32, r: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(x, y + r * 0.72);
    pb.cubic_to(
        x - r * 1.2,
        y - r * 0.2,
        x - r * 0.62,
        y - r * 1.15,
        x,
        y - r * 0.4,
    );
    pb.cubic_to(
        x + r * 0.62,
        y - r * 1.15,
        x + r * 1.2,
        y - r * 0.2,
        x,
        y + r * 0.72,
    );
    pb.close();
    pb.finish()
}

pub fn build_five_point_star_path(x: f32, y: f32, r: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for i in 0..10 {
        let rad = if i % 2 == 0 { r } else { r * 0.44 };
        let a = -FRAC_PI_2 + (i as f32) * (PI / 5.0);
        let px = x + a.cos() * rad;
        let py = y + a.sin() * rad;
        if i == 0 {
            pb.move_to(px, py);
        } else {
            pb.line_to(px, py);
        }
    }
    pb.close();
    pb.finish()
}

pub fn build_spiral_eye_path(
    cx: f32,
    cy: f32,
    max_r: f32,
    phase: f32,
    foreshorten: f32,
) -> Option<Path> {
    let turns = 2.15f32;
    let steps = 28usize;
    let mut pb = PathBuilder::new();
    for i in 0..=steps {
        let t = (i as f32) / (steps as f32);
        let a = phase + t * turns * TAU;
        let r = t * max_r;
        let px = cx + a.cos() * r * foreshorten;
        let py = cy + a.sin() * r;
        if i == 0 {
            pb.move_to(px, py);
        } else {
            pb.line_to(px, py);
        }
    }
    pb.finish()
}

/// Measures width of a crisp geometric stroke label in local units for speech bubble sizing.
pub fn measure_vector_label(text: &str, cap_height: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let mut total = 0.0f32;
    let spacing = cap_height * 0.22;
    for (i, ch) in text.chars().enumerate() {
        if i > 0 {
            total += spacing;
        }
        total += glyph_advance_ratio(ch) * cap_height;
    }
    total
}

fn glyph_advance_ratio(ch: char) -> f32 {
    match ch {
        'M' | 'W' => 0.88,
        'I' | '!' | '.' => 0.32,
        ' ' => 0.42,
        'z' => 0.56,
        _ => 0.66,
    }
}

/// Builds centered geometric vector strokes for speech bubbles (`MEOW!`, `WOOF!`, `ARF!`, `YAP!`,
/// `PEEP!`, `THUMP!`) and floating sleep `Z`/`z` glyphs! Stroke with round caps & joins.
pub fn build_vector_label_path(text: &str, cx: f32, cy: f32, cap_height: f32) -> Option<Path> {
    if text.is_empty() {
        return None;
    }
    let total_w = measure_vector_label(text, cap_height);
    let mut cursor_x = cx - total_w * 0.5;
    let spacing = cap_height * 0.22;
    let top = cy - cap_height * 0.5;
    let bot = cy + cap_height * 0.5;
    let mid = cy;

    let mut pb = PathBuilder::new();
    let mut any = false;

    for ch in text.chars() {
        let w = glyph_advance_ratio(ch) * cap_height;
        let x0 = cursor_x;
        let x1 = cursor_x + w;
        let xm = (x0 + x1) * 0.5;

        match ch {
            'M' | 'm' => {
                pb.move_to(x0, bot);
                pb.line_to(x0, top);
                pb.line_to(xm, mid + cap_height * 0.08);
                pb.line_to(x1, top);
                pb.line_to(x1, bot);
                any = true;
            }
            'E' | 'e' => {
                pb.move_to(x1, top);
                pb.line_to(x0, top);
                pb.line_to(x0, bot);
                pb.line_to(x1, bot);
                pb.move_to(x0, mid);
                pb.line_to(x0 + w * 0.84, mid);
                any = true;
            }
            'O' | 'o' | '0' => {
                add_ellipse_rot(&mut pb, xm, cy, w * 0.48, cap_height * 0.49, 0.0);
                any = true;
            }
            'W' | 'w' => {
                pb.move_to(x0, top);
                pb.line_to(x0 + w * 0.24, bot);
                pb.line_to(xm, mid - cap_height * 0.08);
                pb.line_to(x1 - w * 0.24, bot);
                pb.line_to(x1, top);
                any = true;
            }
            'F' | 'f' => {
                pb.move_to(x0, bot);
                pb.line_to(x0, top);
                pb.line_to(x1, top);
                pb.move_to(x0, mid);
                pb.line_to(x0 + w * 0.82, mid);
                any = true;
            }
            'A' | 'a' => {
                pb.move_to(x0, bot);
                pb.line_to(xm, top);
                pb.line_to(x1, bot);
                pb.move_to(x0 + w * 0.2, mid + cap_height * 0.16);
                pb.line_to(x1 - w * 0.2, mid + cap_height * 0.16);
                any = true;
            }
            'R' | 'r' => {
                pb.move_to(x0, bot);
                pb.line_to(x0, top);
                pb.line_to(x0 + w * 0.68, top);
                pb.quad_to(x1 + w * 0.08, top, x1, top + cap_height * 0.26);
                pb.quad_to(x1, mid + cap_height * 0.04, x0 + w * 0.65, mid + cap_height * 0.04);
                pb.line_to(x0, mid + cap_height * 0.04);
                pb.move_to(x0 + w * 0.56, mid + cap_height * 0.04);
                pb.line_to(x1, bot);
                any = true;
            }
            'Y' | 'y' => {
                pb.move_to(x0, top);
                pb.line_to(xm, mid);
                pb.line_to(x1, top);
                pb.move_to(xm, mid);
                pb.line_to(xm, bot);
                any = true;
            }
            'P' | 'p' => {
                pb.move_to(x0, bot);
                pb.line_to(x0, top);
                pb.line_to(x0 + w * 0.68, top);
                pb.quad_to(x1 + w * 0.08, top, x1, top + cap_height * 0.26);
                pb.quad_to(x1, mid + cap_height * 0.06, x0 + w * 0.65, mid + cap_height * 0.06);
                pb.line_to(x0, mid + cap_height * 0.06);
                any = true;
            }
            'T' | 't' => {
                pb.move_to(x0, top);
                pb.line_to(x1, top);
                pb.move_to(xm, top);
                pb.line_to(xm, bot);
                any = true;
            }
            'H' | 'h' => {
                pb.move_to(x0, top);
                pb.line_to(x0, bot);
                pb.move_to(x1, top);
                pb.line_to(x1, bot);
                pb.move_to(x0, mid);
                pb.line_to(x1, mid);
                any = true;
            }
            'U' | 'u' => {
                pb.move_to(x0, top);
                pb.line_to(x0, bot - cap_height * 0.28);
                pb.quad_to(x0, bot, xm, bot);
                pb.quad_to(x1, bot, x1, bot - cap_height * 0.28);
                pb.line_to(x1, top);
                any = true;
            }
            'Z' => {
                pb.move_to(x0, top);
                pb.line_to(x1, top);
                pb.line_to(x0, bot);
                pb.line_to(x1, bot);
                any = true;
            }
            'z' => {
                let z_top = cy - cap_height * 0.24;
                pb.move_to(x0, z_top);
                pb.line_to(x1, z_top);
                pb.line_to(x0, bot);
                pb.line_to(x1, bot);
                any = true;
            }
            '!' => {
                pb.move_to(xm, top);
                pb.line_to(xm, bot - cap_height * 0.34);
                pb.move_to(xm, bot - cap_height * 0.08);
                pb.line_to(xm, bot);
                any = true;
            }
            'S' | 's' => {
                pb.move_to(x1, top + cap_height * 0.14);
                pb.quad_to(xm, top - cap_height * 0.06, x0, top + cap_height * 0.22);
                pb.quad_to(x0, mid, xm, mid);
                pb.quad_to(x1, mid, x1, bot - cap_height * 0.22);
                pb.quad_to(xm, bot + cap_height * 0.06, x0, bot - cap_height * 0.14);
                any = true;
            }
            'N' | 'n' => {
                pb.move_to(x0, bot);
                pb.line_to(x0, top);
                pb.line_to(x1, bot);
                pb.line_to(x1, top);
                any = true;
            }
            'I' | 'i' => {
                pb.move_to(xm, top);
                pb.line_to(xm, bot);
                any = true;
            }
            'L' | 'l' => {
                pb.move_to(x0, top);
                pb.line_to(x0, bot);
                pb.line_to(x1, bot);
                any = true;
            }
            'C' | 'c' => {
                pb.move_to(x1, top + cap_height * 0.16);
                pb.quad_to(xm, top - cap_height * 0.06, x0, mid);
                pb.quad_to(xm, bot + cap_height * 0.06, x1, bot - cap_height * 0.16);
                any = true;
            }
            'D' | 'd' => {
                pb.move_to(x0, top);
                pb.line_to(x0, bot);
                pb.line_to(x0 + w * 0.52, bot);
                pb.quad_to(x1, bot, x1, mid);
                pb.quad_to(x1, top, x0 + w * 0.52, top);
                pb.close();
                any = true;
            }
            'B' | 'b' => {
                pb.move_to(x0, top);
                pb.line_to(x0, bot);
                pb.line_to(x0 + w * 0.65, bot);
                pb.quad_to(x1, bot, x1, bot - cap_height * 0.24);
                pb.quad_to(x1, mid, x0 + w * 0.6, mid);
                pb.line_to(x0, mid);
                pb.move_to(x0 + w * 0.58, mid);
                pb.quad_to(x1 * 0.98 + x0 * 0.02, mid, x1 * 0.98 + x0 * 0.02, top + cap_height * 0.22);
                pb.quad_to(x1 * 0.98 + x0 * 0.02, top, x0 + w * 0.58, top);
                pb.line_to(x0, top);
                any = true;
            }
            'G' | 'g' => {
                pb.move_to(x1, top + cap_height * 0.16);
                pb.quad_to(xm, top - cap_height * 0.06, x0, mid);
                pb.quad_to(xm, bot + cap_height * 0.06, x1, bot - cap_height * 0.18);
                pb.line_to(x1, mid + cap_height * 0.05);
                pb.line_to(xm, mid + cap_height * 0.05);
                any = true;
            }
            'K' | 'k' => {
                pb.move_to(x0, top);
                pb.line_to(x0, bot);
                pb.move_to(x1, top);
                pb.line_to(x0, mid + cap_height * 0.05);
                pb.line_to(x1, bot);
                any = true;
            }
            'V' | 'v' => {
                pb.move_to(x0, top);
                pb.line_to(xm, bot);
                pb.line_to(x1, top);
                any = true;
            }
            'X' | 'x' => {
                pb.move_to(x0, top);
                pb.line_to(x1, bot);
                pb.move_to(x1, top);
                pb.line_to(x0, bot);
                any = true;
            }
            'J' | 'j' => {
                pb.move_to(x1, top);
                pb.line_to(x1, bot - cap_height * 0.26);
                pb.quad_to(x1, bot, xm, bot);
                pb.quad_to(x0, bot, x0, bot - cap_height * 0.22);
                any = true;
            }
            'Q' | 'q' => {
                add_ellipse_rot(&mut pb, xm, cy, w * 0.48, cap_height * 0.49, 0.0);
                pb.move_to(xm + w * 0.14, mid + cap_height * 0.14);
                pb.line_to(x1 + w * 0.06, bot + cap_height * 0.04);
                any = true;
            }
            '1' => {
                pb.move_to(xm - w * 0.2, top + cap_height * 0.18);
                pb.line_to(xm, top);
                pb.line_to(xm, bot);
                pb.move_to(x0 + w * 0.15, bot);
                pb.line_to(x1 - w * 0.15, bot);
                any = true;
            }
            '2' => {
                pb.move_to(x0, top + cap_height * 0.22);
                pb.quad_to(xm, top - cap_height * 0.06, x1, top + cap_height * 0.24);
                pb.quad_to(x1, mid, x0, bot);
                pb.line_to(x1, bot);
                any = true;
            }
            '3' => {
                pb.move_to(x0, top + cap_height * 0.16);
                pb.quad_to(xm, top - cap_height * 0.06, x1, top + cap_height * 0.22);
                pb.quad_to(x1, mid, xm, mid);
                pb.quad_to(x1, mid, x1, bot - cap_height * 0.22);
                pb.quad_to(xm, bot + cap_height * 0.06, x0, bot - cap_height * 0.16);
                any = true;
            }
            '4' => {
                pb.move_to(x1 - w * 0.18, bot);
                pb.line_to(x1 - w * 0.18, top);
                pb.line_to(x0, mid + cap_height * 0.14);
                pb.line_to(x1, mid + cap_height * 0.14);
                any = true;
            }
            '5' => {
                pb.move_to(x1, top);
                pb.line_to(x0, top);
                pb.line_to(x0, mid - cap_height * 0.04);
                pb.quad_to(x1, mid - cap_height * 0.08, x1, bot - cap_height * 0.22);
                pb.quad_to(xm, bot + cap_height * 0.06, x0, bot - cap_height * 0.14);
                any = true;
            }
            '6' => {
                pb.move_to(x1 - w * 0.1, top + cap_height * 0.12);
                pb.quad_to(x0, top, x0, mid + cap_height * 0.18);
                add_ellipse_rot(&mut pb, xm, mid + cap_height * 0.22, w * 0.46, cap_height * 0.28, 0.0);
                any = true;
            }
            '7' => {
                pb.move_to(x0, top);
                pb.line_to(x1, top);
                pb.line_to(xm - w * 0.1, bot);
                any = true;
            }
            '8' => {
                add_ellipse_rot(&mut pb, xm, top + cap_height * 0.24, w * 0.4, cap_height * 0.24, 0.0);
                add_ellipse_rot(&mut pb, xm, bot - cap_height * 0.26, w * 0.46, cap_height * 0.26, 0.0);
                any = true;
            }
            '9' => {
                add_ellipse_rot(&mut pb, xm, top + cap_height * 0.26, w * 0.46, cap_height * 0.26, 0.0);
                pb.move_to(x1, top + cap_height * 0.26);
                pb.quad_to(x1, bot, x0 + w * 0.12, bot - cap_height * 0.08);
                any = true;
            }
            '?' => {
                pb.move_to(x0 + w * 0.12, top + cap_height * 0.2);
                pb.quad_to(xm, top - cap_height * 0.06, x1 - w * 0.08, top + cap_height * 0.22);
                pb.quad_to(x1 - w * 0.08, mid, xm, mid + cap_height * 0.08);
                pb.line_to(xm, bot - cap_height * 0.32);
                pb.move_to(xm, bot - cap_height * 0.08);
                pb.line_to(xm, bot);
                any = true;
            }
            '.' => {
                pb.move_to(xm, bot - cap_height * 0.08);
                pb.line_to(xm, bot);
                any = true;
            }
            '-' => {
                pb.move_to(x0 + w * 0.12, mid);
                pb.line_to(x1 - w * 0.12, mid);
                any = true;
            }
            ' ' => {}
            _ => {
                // Fallback clean rounded box for unhandled glyphs
                pb.move_to(x0 + w * 0.15, top + cap_height * 0.15);
                pb.line_to(x1 - w * 0.15, top + cap_height * 0.15);
                pb.line_to(x1 - w * 0.15, bot - cap_height * 0.15);
                pb.line_to(x0 + w * 0.15, bot - cap_height * 0.15);
                pb.close();
                any = true;
            }
        }

        cursor_x += w + spacing;
    }

    if any {
        pb.finish()
    } else {
        None
    }
}
