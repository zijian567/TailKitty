//! Opt-in follow diagnostics. Only timings and alpha-mask moments leave
//! the app. No cursor coordinates, pixel buffers or input contents are logged.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FollowInput {
    Synthetic,
    SyntheticDisplay,
    Mouse,
}

impl FollowInput {
    pub(super) fn event(
        self,
        center: (f64, f64),
        angle: f64,
        ts_ms: f64,
        display: DisplayKey,
    ) -> Option<Vec<TimestampedPointerEvent>> {
        if self == Self::Mouse {
            // None selects the same monitor queue and live position polling
            // as the desktop, including on the very first warm-up tick.
            return None;
        }
        let x = center.0 + angle.cos() * 160.0;
        let y = center.1 + angle.sin() * 90.0;
        Some(vec![TimestampedPointerEvent {
            ts_ms,
            capture_seq: 0,
            display_key: Some(display),
            capture_pos: Some((x, y)),
            kind: PointerInputKind::Move { x, y },
        }])
    }
}

#[derive(Serialize, Default)]
pub(super) struct Observation {
    pub first_sample_ms: Option<f64>,
    pub last_sample_ms: Option<f64>,
    pub submit_start_ms: f64,
    pub submit_done_ms: f64,
    pub pet_moved: bool,
    pub width: u32,
    pub height: u32,
    pub count: u64,
    pub sum_x: u64,
    pub sum_y: u64,
}

impl Observation {
    pub(super) fn sample(&mut self, events: &[TimestampedPointerEvent]) {
        for e in events {
            if matches!(
                e.kind,
                PointerInputKind::Move { .. } | PointerInputKind::MoveReleased { .. }
            ) {
                self.first_sample_ms =
                    Some(self.first_sample_ms.map_or(e.ts_ms, |t| t.min(e.ts_ms)));
                self.last_sample_ms = Some(self.last_sample_ms.map_or(e.ts_ms, |t| t.max(e.ts_ms)));
            }
        }
    }

    /// After present(), fingerprint exactly the submitted CPU image. Match a
    /// WindowServer frame by geometry and content, never just by clock proximity.
    pub(super) fn finish(
        &mut self,
        buf: &CpuFrameBuffer,
        end: f64,
        moved: bool,
        placement: (u32, u32, u32, u32),
    ) {
        self.submit_done_ms = end;
        self.pet_moved = moved;
        let (x_offset, y_offset, width, height) = placement;
        self.width = width;
        self.height = height;
        for (y, row) in buf
            .rgba_bytes()
            .chunks_exact(buf.physical_width() as usize * 4)
            .enumerate()
        {
            let mut n = 0_u64;
            let mut sx = 0_u64;
            for (x, px) in row.chunks_exact(4).enumerate() {
                let foreground = u64::from(px[3] >= 128);
                n += foreground;
                sx += foreground * x as u64;
            }
            self.count += n;
            self.sum_x += sx + n * u64::from(x_offset);
            self.sum_y += n * (y as u64 + u64::from(y_offset));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_input_never_substitutes_a_recorded_path() {
        let display = DisplayKey {
            monitor_id: 1,
            physical_x: 0,
            physical_y: 0,
            physical_w: 2400,
            physical_h: 1400,
            scale_milli: 2000,
            color_space_id: 1,
        };
        assert!(FollowInput::Mouse
            .event((20., 20.), 0., 345., display)
            .is_none());
        let synthetic = FollowInput::Synthetic
            .event((20., 20.), 0., 345., display)
            .unwrap();
        let mut observation = Observation::default();
        observation.sample(&synthetic);
        assert_eq!(observation.last_sample_ms, Some(345.));
        assert_eq!(synthetic[0].capture_pos, Some((180., 20.)));
    }
}
