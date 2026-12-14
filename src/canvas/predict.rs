//! Predicted ink: the screen shows the pen a few milliseconds late, so the line is drawn a little ahead of
//! the last point, along where the pen is heading. Only the display is ahead: the stroke that is saved is
//! exactly the points the pen reported. Everything here is plain arithmetic on (position, time) samples.

use eframe::egui::{Pos2, Vec2};

/// How far ahead of the pen the line is drawn (seconds): about one display frame plus the touch delay.
pub(crate) const LEAD: f64 = 0.024;
/// Only samples this recent say where the pen is heading (seconds).
const WINDOW: f64 = 0.09;
/// Slower than this (page units per second) the pen is as good as still: nothing is predicted.
const MIN_SPEED: f32 = 60.0;
/// How many points the prediction is drawn with.
const STEPS: usize = 3;
/// A pen that has sent nothing for this long (seconds) has stopped.
const STALE: f64 = 0.05;

/// The most recent (position, time) samples of the stroke being drawn.
#[derive(Clone, Debug, Default)]
pub(crate) struct Trace {
    samples: Vec<(Pos2, f64)>,
}

impl Trace {
    /// Note where the pen is at `time`. Several points in one frame count once, at the latest position.
    pub(crate) fn push(&mut self, at: Pos2, time: f64) {
        match self.samples.last_mut() {
            Some(last) if time - last.1 < 1e-4 => last.0 = at,
            _ => self.samples.push((at, time)),
        }
        let cut = time - WINDOW;
        self.samples.retain(|s| s.1 >= cut);
    }

    pub(crate) fn clear(&mut self) {
        self.samples.clear();
    }

    /// The latest sample is recent enough that the pen is probably still moving (a pen that stopped
    /// has nothing to predict, and no event comes to say so).
    pub(crate) fn fresh(&self, now: f64) -> bool {
        self.samples.last().is_some_and(|s| now - s.1 < STALE)
    }

    fn velocity(a: (Pos2, f64), b: (Pos2, f64)) -> Option<Vec2> {
        let dt = (b.1 - a.1) as f32;
        (dt > 1e-4).then(|| (b.0 - a.0) / dt)
    }

    /// Where the pen is likely to be over the next `lead` seconds, at most `cap` page units from where it is.
    /// Empty when the pen is slow, has too few samples to tell, or is turning sharply.
    pub(crate) fn predict(&self, lead: f64, cap: f32) -> Vec<Pos2> {
        let n = self.samples.len();
        if n < 3 {
            return vec![];
        }
        let newest = self.samples[n - 1];
        let mid = self.samples[n / 2];
        let oldest = self.samples[0];
        let (Some(v_new), Some(v_old)) = (Self::velocity(mid, newest), Self::velocity(oldest, mid))
        else {
            return vec![];
        };
        let speed = v_new.length();
        if speed < MIN_SPEED || !speed.is_finite() {
            return vec![];
        }
        // turning: trust the newest direction less the sharper the turn, and not at all when doubling back
        let turn = if v_old.length() > MIN_SPEED {
            (v_new.dot(v_old) / (speed * v_old.length())).clamp(-1.0, 1.0)
        } else {
            1.0
        };
        if turn < 0.0 {
            return vec![];
        }
        let reach = (speed * lead as f32 * (0.4 + 0.6 * turn)).min(cap.max(0.0));
        let dir = v_new / speed;
        (1..=STEPS)
            .map(|k| newest.0 + dir * reach * (k as f32 / STEPS as f32))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pen moving at `v` page units per second from `from`, sampled at 120 Hz for `n` samples.
    fn moving(from: Pos2, v: Vec2, n: usize) -> Trace {
        let mut t = Trace::default();
        for i in 0..n {
            let time = 10.0 + i as f64 / 120.0;
            t.push(from + v * (i as f32 / 120.0), time);
        }
        t
    }

    #[test]
    fn a_steady_pen_is_predicted_further_along_its_path() {
        let t = moving(Pos2::new(0.0, 0.0), Vec2::new(600.0, 0.0), 8);
        let last = Pos2::new(600.0 * 7.0 / 120.0, 0.0);
        let p = t.predict(LEAD, 100.0);
        assert_eq!(p.len(), STEPS);
        // 600 units/s for 24 ms is 14.4 units
        assert!((p[STEPS - 1].x - last.x - 14.4).abs() < 0.5, "{p:?}");
        assert!(p.iter().all(|q| q.y.abs() < 1e-3), "straight on");
        assert!(
            p.windows(2).all(|w| w[1].x > w[0].x),
            "in order, ahead of the pen"
        );
        assert!(p[0].x > last.x);
    }

    #[test]
    fn the_prediction_follows_a_diagonal_path() {
        let t = moving(Pos2::new(10.0, 10.0), Vec2::new(300.0, 400.0), 8);
        let last = Pos2::new(10.0 + 300.0 * 7.0 / 120.0, 10.0 + 400.0 * 7.0 / 120.0);
        let end = *t.predict(LEAD, 100.0).last().unwrap();
        let d = end - last;
        assert!((d.length() - 500.0 * LEAD as f32).abs() < 0.5);
        assert!((d.y / d.x - 4.0 / 3.0).abs() < 0.01);
    }

    #[test]
    fn a_still_or_barely_moving_pen_predicts_nothing() {
        assert!(moving(Pos2::ZERO, Vec2::ZERO, 8)
            .predict(LEAD, 100.0)
            .is_empty());
        assert!(moving(Pos2::ZERO, Vec2::new(20.0, 0.0), 8)
            .predict(LEAD, 100.0)
            .is_empty());
    }

    #[test]
    fn too_few_samples_say_nothing() {
        let mut t = Trace::default();
        assert!(t.predict(LEAD, 100.0).is_empty());
        t.push(Pos2::new(0.0, 0.0), 1.0);
        t.push(Pos2::new(30.0, 0.0), 1.01);
        assert!(t.predict(LEAD, 100.0).is_empty());
    }

    #[test]
    fn a_fast_flick_is_held_to_the_cap() {
        let t = moving(Pos2::ZERO, Vec2::new(5000.0, 0.0), 8);
        let last = Pos2::new(5000.0 * 7.0 / 120.0, 0.0);
        let end = *t.predict(LEAD, 20.0).last().unwrap();
        assert!((end.x - last.x - 20.0).abs() < 0.01);
        // and a cap of nothing predicts nothing ahead
        let flat = t.predict(LEAD, 0.0);
        assert!(flat.iter().all(|p| (p.x - last.x).abs() < 0.01));
    }

    #[test]
    fn doubling_back_is_not_predicted_and_a_sharp_corner_barely() {
        // out and straight back
        let mut t = Trace::default();
        for (i, x) in [0.0, 10.0, 20.0, 30.0, 20.0, 10.0, 0.0]
            .into_iter()
            .enumerate()
        {
            t.push(Pos2::new(x, 0.0), 5.0 + i as f64 * 0.01);
        }
        assert!(
            t.predict(LEAD, 100.0).is_empty(),
            "never flung past the turn"
        );
        // a right-angle corner: east, then south
        let mut c = Trace::default();
        for (i, p) in [
            (0.0, 0.0),
            (8.0, 0.0),
            (16.0, 0.0),
            (24.0, 0.0),
            (24.0, 8.0),
            (24.0, 16.0),
            (24.0, 24.0),
        ]
        .into_iter()
        .enumerate()
        {
            c.push(Pos2::new(p.0, p.1), 5.0 + i as f64 * 0.01);
        }
        let straight = moving(Pos2::ZERO, Vec2::new(800.0, 0.0), 7)
            .predict(LEAD, 100.0)
            .last()
            .unwrap()
            .x
            - 800.0 * 6.0 / 120.0;
        let corner = *c.predict(LEAD, 100.0).last().unwrap() - Pos2::new(24.0, 24.0);
        assert!(
            corner.y > 0.0 && corner.y < straight,
            "less than going straight: {corner:?}"
        );
    }

    #[test]
    fn old_samples_are_forgotten() {
        let mut t = moving(Pos2::ZERO, Vec2::new(600.0, 0.0), 8);
        // the pen rests for a second, then moves a hair
        t.push(Pos2::new(36.0, 0.0), 11.0);
        t.push(Pos2::new(36.2, 0.0), 11.01);
        assert!(t.predict(LEAD, 100.0).is_empty());
        t.clear();
        assert!(t.predict(LEAD, 100.0).is_empty());
    }

    #[test]
    fn a_pen_that_went_quiet_is_not_fresh() {
        let t = moving(Pos2::ZERO, Vec2::new(600.0, 0.0), 8);
        let last = 10.0 + 7.0 / 120.0;
        assert!(t.fresh(last + 0.01));
        assert!(!t.fresh(last + 0.2), "stopped: nothing to draw ahead");
        assert!(!Trace::default().fresh(1.0));
    }

    #[test]
    fn many_points_in_one_frame_count_once() {
        let mut t = Trace::default();
        t.push(Pos2::new(0.0, 0.0), 1.0);
        t.push(Pos2::new(5.0, 0.0), 1.0);
        t.push(Pos2::new(9.0, 0.0), 1.0);
        assert_eq!(t.samples.len(), 1);
        assert_eq!(t.samples[0].0, Pos2::new(9.0, 0.0));
    }
}
