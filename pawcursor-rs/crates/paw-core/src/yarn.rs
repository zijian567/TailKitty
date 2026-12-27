//! 3D Spherical Rotating Yarn Ball (3x3 Rodrigues rotation matrix) +
//! Gravity bounce physics + 15-segment loose trailing string matching `src/engine/yarnPhysics.ts`.

pub const YARN_TAIL_COUNT: usize = 15;
const TAIL_SEG_LEN: f64 = 4.2;

/// JS-identical `Math.max(min, Math.min(max, v))` clamp that never panics on inverted `min > max`.
#[inline]
fn clamp_ts(v: f64, min_v: f64, max_v: f64) -> f64 {
    let hi_clamped = if v < max_v { v } else { max_v };
    if hi_clamped > min_v {
        hi_clamped
    } else {
        min_v
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YarnDragMode {
    Ball,
    Tail,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct YarnTailNode {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YarnHitResult {
    pub hit: bool,
    pub mode: YarnDragMode,
    pub tail_index: usize,
}

#[derive(Debug, Clone)]
pub struct YarnBallPhysics {
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub z: f64,
    pub vz: f64,
    pub radius: f64,
    pub dragging: bool,
    pub drag_mode: YarnDragMode,
    pub drag_tail_index: usize,
    pub rot: [f64; 9],
    pub tail: [YarnTailNode; YARN_TAIL_COUNT],
    wiggle_phase: f64,
}

impl YarnBallPhysics {
    pub fn new(start_x: f64, start_y: f64) -> Self {
        let mut s = Self {
            x: start_x,
            y: start_y,
            vx: 0.0,
            vy: 0.0,
            z: 0.0,
            vz: 0.0,
            radius: 17.0,
            dragging: false,
            drag_mode: YarnDragMode::Ball,
            drag_tail_index: 0,
            rot: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            tail: [YarnTailNode::default(); YARN_TAIL_COUNT],
            wiggle_phase: 0.0,
        };
        s.reset_tail();
        s
    }

    pub fn reset_position(&mut self, x: f64, y: f64) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        self.x = x;
        self.y = y;
        self.vx = 0.0;
        self.vy = 0.0;
        self.z = 0.0;
        self.vz = 0.0;
        self.rot = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        self.reset_tail();
    }

    /// Full-state bit-exact snapshot of all yarn physics fields for determinism testing (P2-R3-01).
    pub fn determinism_state_bits(&self) -> Vec<u64> {
        let mut out = Vec::with_capacity(64);
        out.push(self.x.to_bits());
        out.push(self.y.to_bits());
        out.push(self.vx.to_bits());
        out.push(self.vy.to_bits());
        out.push(self.z.to_bits());
        out.push(self.vz.to_bits());
        out.push(self.radius.to_bits());
        out.push(self.dragging as u64);
        out.push(match self.drag_mode {
            YarnDragMode::Ball => 0,
            YarnDragMode::Tail => 1,
        });
        out.push(self.drag_tail_index as u64);
        out.push(self.wiggle_phase.to_bits());
        for &r in &self.rot {
            out.push(r.to_bits());
        }
        for node in &self.tail {
            out.push(node.x.to_bits());
            out.push(node.y.to_bits());
        }
        out
    }

    fn reset_tail(&mut self) {
        for i in 0..YARN_TAIL_COUNT {
            let f = (i + 1) as f64;
            self.tail[i] = YarnTailNode {
                x: self.x + self.radius * 0.65 + f * TAIL_SEG_LEN,
                y: self.y + self.radius * 0.55 + (f * 0.65).sin() * 3.4,
            };
        }
    }

    pub fn hit_test(&self, px: f64, py: f64) -> YarnHitResult {
        let speed = self.vx.hypot(self.vy);
        let catch_pad = if speed > 25.0 { 42.0 } else { 12.0 };
        if (px - self.x).hypot(py - (self.y - self.z)) <= self.radius + catch_pad {
            return YarnHitResult {
                hit: true,
                mode: YarnDragMode::Ball,
                tail_index: 0,
            };
        }
        for i in 0..YARN_TAIL_COUNT {
            if (px - self.tail[i].x).hypot(py - self.tail[i].y) <= 13.0 {
                return YarnHitResult {
                    hit: true,
                    mode: YarnDragMode::Tail,
                    tail_index: i,
                };
            }
        }
        YarnHitResult {
            hit: false,
            mode: YarnDragMode::Ball,
            tail_index: 0,
        }
    }

    pub fn drag_to(&mut self, nx: f64, ny: f64, min_x: f64, max_x: f64, min_y: f64, max_y: f64) {
        if !nx.is_finite()
            || !ny.is_finite()
            || !min_x.is_finite()
            || !max_x.is_finite()
            || !min_y.is_finite()
            || !max_y.is_finite()
        {
            return;
        }
        let cx = clamp_ts(nx, min_x, max_x);
        let cy = clamp_ts(ny, min_y, max_y);
        let prev_x = self.x;
        let prev_y = self.y;

        if self.drag_mode == YarnDragMode::Tail && self.drag_tail_index < YARN_TAIL_COUNT {
            let idx = self.drag_tail_index;
            self.tail[idx].x = cx;
            self.tail[idx].y = cy;
            for i in (0..idx).rev() {
                let puller = self.tail[i + 1];
                let dx = self.tail[i].x - puller.x;
                let dy = self.tail[i].y - puller.y;
                let d_raw = dx.hypot(dy);
                let d = if d_raw == 0.0 { 0.001 } else { d_raw };
                if d > TAIL_SEG_LEN {
                    let pull = (d - TAIL_SEG_LEN) / d;
                    self.tail[i].x -= dx * pull;
                    self.tail[i].y -= dy * pull;
                }
            }
            let anchor_x = self.x + self.radius * 0.48;
            let anchor_y = self.y + self.radius * 0.52;
            let dx_b = anchor_x - self.tail[0].x;
            let dy_b = anchor_y - self.tail[0].y;
            let d_b_raw = dx_b.hypot(dy_b);
            let d_b = if d_b_raw == 0.0 { 0.001 } else { d_b_raw };
            if d_b > TAIL_SEG_LEN {
                let pull = (d_b - TAIL_SEG_LEN) / d_b;
                self.x = clamp_ts(self.x - dx_b * pull, min_x, max_x);
                self.y = clamp_ts(self.y - dy_b * pull, min_y, max_y);
            }
            for i in (idx + 1)..YARN_TAIL_COUNT {
                let prev = self.tail[i - 1];
                let dx = self.tail[i].x - prev.x;
                let dy = self.tail[i].y - prev.y;
                let d_raw = dx.hypot(dy);
                let d = if d_raw == 0.0 { 0.001 } else { d_raw };
                if d > TAIL_SEG_LEN {
                    let pull = (d - TAIL_SEG_LEN) / d;
                    self.tail[i].x -= dx * pull;
                    self.tail[i].y -= dy * pull;
                }
            }
        } else {
            self.x = cx;
            self.y = cy;
        }

        let dx = self.x - prev_x;
        let dy = self.y - prev_y;
        self.vx = (dx * 20.0).clamp(-1100.0, 1100.0);
        self.vy = (dy * 20.0).clamp(-1100.0, 1100.0);
        self.apply_roll_delta(dx, dy);
    }

    pub fn bat(&mut self, nx: f64, ny: f64, speed: f64, pop_up: f64) {
        if !nx.is_finite() || !ny.is_finite() || !speed.is_finite() || !pop_up.is_finite() {
            return;
        }
        self.vx = nx * speed.min(1450.0);
        self.vy = ny * speed.min(1450.0);
        if self.z < 2.0 {
            self.vz = pop_up;
        }
    }

    pub fn apply_roll_delta(&mut self, dx: f64, dy: f64) {
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        let dist = dx.hypot(dy);
        if !dist.is_finite() || dist < 0.05 {
            return;
        }
        let angle = dist / self.radius.max(8.0);
        let ax = -dy / dist;
        let ay = dx / dist;
        let c = angle.cos();
        let s = angle.sin();
        let t = 1.0 - c;

        let r00 = t * ax * ax + c;
        let r01 = t * ax * ay;
        let r02 = s * ay;
        let r10 = t * ax * ay;
        let r11 = t * ay * ay + c;
        let r12 = -s * ax;
        let r20 = -s * ay;
        let r21 = s * ax;
        let r22 = c;

        let m = self.rot;
        self.rot = [
            r00 * m[0] + r01 * m[3] + r02 * m[6],
            r00 * m[1] + r01 * m[4] + r02 * m[7],
            r00 * m[2] + r01 * m[5] + r02 * m[8],
            r10 * m[0] + r11 * m[3] + r12 * m[6],
            r10 * m[1] + r11 * m[4] + r12 * m[7],
            r10 * m[2] + r11 * m[5] + r12 * m[8],
            r20 * m[0] + r21 * m[3] + r22 * m[6],
            r20 * m[1] + r21 * m[4] + r22 * m[7],
            r20 * m[2] + r21 * m[5] + r22 * m[8],
        ];
    }

    pub fn step(&mut self, dt: f64, min_x: f64, max_x: f64, min_y: f64, max_y: f64) {
        if !dt.is_finite()
            || dt <= 0.0
            || !min_x.is_finite()
            || !max_x.is_finite()
            || !min_y.is_finite()
            || !max_y.is_finite()
        {
            return;
        }
        self.wiggle_phase += dt * 4.2;

        if !self.dragging {
            let prev_x = self.x;
            let prev_y = self.y;

            if self.z > 0.0 || self.vz != 0.0 {
                self.vz -= 1500.0 * dt;
                self.z += self.vz * dt;
                if self.z <= 0.0 {
                    self.z = 0.0;
                    if self.vz.abs() > 45.0 {
                        self.vz = -self.vz * 0.42;
                    } else {
                        self.vz = 0.0;
                    }
                }
            }

            self.x += self.vx * dt;
            self.y += self.vy * dt;

            let drag = (-1.25 * dt).exp();
            self.vx *= drag;
            self.vy *= drag;
            let speed = self.vx.hypot(self.vy);
            if speed > 0.1 {
                let next_speed = (speed - 52.0 * dt).max(0.0);
                let factor = next_speed / speed;
                self.vx *= factor;
                self.vy *= factor;
            }

            if self.x < min_x {
                self.x = min_x;
                self.vx = self.vx.abs() * 0.72;
            } else if self.x > max_x {
                self.x = max_x;
                self.vx = -self.vx.abs() * 0.72;
            }
            if self.y < min_y {
                self.y = min_y;
                self.vy = self.vy.abs() * 0.72;
            } else if self.y > max_y {
                self.y = max_y;
                self.vy = -self.vy.abs() * 0.72;
            }

            self.apply_roll_delta(self.x - prev_x, self.y - prev_y);
        }

        if !(self.dragging && self.drag_mode == YarnDragMode::Tail) {
            let mut ax = self.x + self.radius * 0.48;
            let mut ay = self.y - self.z * 0.5 + self.radius * 0.52;
            let speed = self.vx.hypot(self.vy);
            for i in 0..YARN_TAIL_COUNT {
                let dx = self.tail[i].x - ax;
                let dy = self.tail[i].y - ay;
                let d_raw = dx.hypot(dy);
                let d = if d_raw == 0.0 { 0.001 } else { d_raw };
                if d > TAIL_SEG_LEN {
                    let pull = (d - TAIL_SEG_LEN) / d;
                    self.tail[i].x -= dx * pull;
                    self.tail[i].y -= dy * pull;
                }
                if speed > 18.0 && i > 2 {
                    let perp_x = -dy / d;
                    let perp_y = dx / d;
                    let w = (self.wiggle_phase + (i as f64) * 0.7).sin() * (speed * 0.002).min(0.65);
                    self.tail[i].x += perp_x * w;
                    self.tail[i].y += perp_y * w;
                }
                ax = self.tail[i].x;
                ay = self.tail[i].y;
            }
        }
    }
}
