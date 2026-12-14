//! Tap gestures with fingers: a quick tap with two fingers undoes, with three redoes. The tracker watches
//! finger touches only (the pen is another matter) and says how many fingers made a tap once the last one
//! lifts. A pinch, a scroll, a press that lingers, or fingers that lift one after the other are not taps.

use eframe::egui::{Pos2, TouchPhase};
use std::collections::HashMap;

/// From the first finger down to the last one up (seconds).
pub(crate) const TAP_TIME: f64 = 0.35;
/// The fingers must all be up within this of the first one lifting (seconds).
pub(crate) const LIFT_TOGETHER: f64 = 0.08;
/// A finger that moves further than this (points) is scrolling or pinching.
pub(crate) const SLOP: f32 = 10.0;

/// What a tap with several fingers asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TapAction {
    Undo,
    Redo,
}

/// Two fingers undo, three redo; one finger is an ordinary tap, and four or more are a hand resting.
pub(crate) fn action(fingers: usize) -> Option<TapAction> {
    match fingers {
        2 => Some(TapAction::Undo),
        3 => Some(TapAction::Redo),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TapTracker {
    /// Fingers on the screen now, and where each began.
    fingers: HashMap<u64, Pos2>,
    /// When the gesture began.
    began: f64,
    /// The most fingers down at once.
    most: usize,
    /// Any finger travelled past the slop, or the touch was cancelled.
    moved: bool,
    /// When the first finger lifted.
    first_up: f64,
}

impl Default for TapTracker {
    fn default() -> Self {
        TapTracker {
            fingers: HashMap::new(),
            began: 0.0,
            most: 0,
            moved: false,
            first_up: f64::MAX,
        }
    }
}

impl TapTracker {
    /// One finger touch event at time `now`. When it is the last finger lifting at the end of a tap, the
    /// number of fingers that made the tap.
    pub(crate) fn touch(
        &mut self,
        id: u64,
        pos: Pos2,
        phase: TouchPhase,
        now: f64,
    ) -> Option<usize> {
        match phase {
            TouchPhase::Start => {
                if self.fingers.is_empty() {
                    *self = TapTracker {
                        began: now,
                        ..Default::default()
                    };
                }
                self.fingers.insert(id, pos);
                self.most = self.most.max(self.fingers.len());
                None
            }
            TouchPhase::Move => {
                if self
                    .fingers
                    .get(&id)
                    .is_some_and(|p| p.distance(pos) > SLOP)
                {
                    self.moved = true;
                }
                None
            }
            TouchPhase::End | TouchPhase::Cancel => {
                if phase == TouchPhase::Cancel {
                    self.moved = true;
                }
                self.first_up = self.first_up.min(now);
                let was_down = self.fingers.remove(&id).is_some();
                (was_down
                    && self.fingers.is_empty()
                    && !self.moved
                    && now - self.began < TAP_TIME
                    && now - self.first_up < LIFT_TOGETHER)
                    .then_some(self.most)
            }
        }
    }

    /// Forget every finger (the window lost focus).
    pub(crate) fn reset(&mut self) {
        *self = TapTracker::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f32, y: f32) -> Pos2 {
        Pos2::new(x, y)
    }

    /// Put `n` fingers down at `t`, move each by `drift` points at `t + 0.05`, and lift them `lifts` apart
    /// starting at `up`.
    fn tap(
        tr: &mut TapTracker,
        n: u64,
        down: f64,
        up: f64,
        apart: f64,
        drift: f32,
    ) -> Option<usize> {
        for id in 0..n {
            tr.touch(
                id,
                p(100.0 + id as f32 * 60.0, 200.0),
                TouchPhase::Start,
                down,
            );
        }
        for id in 0..n {
            tr.touch(
                id,
                p(100.0 + id as f32 * 60.0 + drift, 200.0),
                TouchPhase::Move,
                down + 0.05,
            );
        }
        let mut done = None;
        for id in 0..n {
            done = tr.touch(
                id,
                p(100.0 + id as f32 * 60.0, 200.0),
                TouchPhase::End,
                up + apart * id as f64,
            );
        }
        done
    }

    #[test]
    fn two_fingers_tapping_together_is_an_undo() {
        let mut t = TapTracker::default();
        let n = tap(&mut t, 2, 1.0, 1.12, 0.01, 2.0);
        assert_eq!(n, Some(2));
        assert_eq!(action(n.unwrap()), Some(TapAction::Undo));
    }

    #[test]
    fn three_fingers_tapping_together_is_a_redo() {
        let mut t = TapTracker::default();
        let n = tap(&mut t, 3, 5.0, 5.1, 0.015, 0.0);
        assert_eq!(n, Some(3));
        assert_eq!(action(n.unwrap()), Some(TapAction::Redo));
    }

    #[test]
    fn one_finger_is_a_plain_tap_and_a_whole_hand_is_nothing() {
        let mut t = TapTracker::default();
        assert_eq!(action(tap(&mut t, 1, 1.0, 1.1, 0.0, 0.0).unwrap()), None);
        assert_eq!(action(tap(&mut t, 4, 2.0, 2.1, 0.0, 0.0).unwrap()), None);
        assert_eq!(action(5), None);
        assert_eq!(action(0), None);
    }

    #[test]
    fn a_pinch_or_a_scroll_is_not_a_tap() {
        let mut t = TapTracker::default();
        assert_eq!(
            tap(&mut t, 2, 1.0, 1.2, 0.0, 40.0),
            None,
            "fingers travelled"
        );
        // and a tiny tremor is still a tap
        assert_eq!(tap(&mut t, 2, 3.0, 3.1, 0.0, SLOP - 1.0), Some(2));
    }

    #[test]
    fn a_press_that_lingers_is_not_a_tap() {
        let mut t = TapTracker::default();
        assert_eq!(tap(&mut t, 2, 1.0, 1.6, 0.0, 0.0), None, "held for 0.6 s");
        assert_eq!(
            tap(&mut t, 2, 3.0, 3.0 + TAP_TIME - 0.05, 0.0, 0.0),
            Some(2)
        );
    }

    #[test]
    fn fingers_that_lift_one_after_the_other_are_not_one_tap() {
        let mut t = TapTracker::default();
        assert_eq!(tap(&mut t, 2, 1.0, 1.1, 0.2, 0.0), None, "0.2 s apart");
        assert_eq!(
            tap(&mut t, 3, 3.0, 3.1, 0.03, 0.0),
            Some(3),
            "0.06 s over three"
        );
    }

    #[test]
    fn a_cancelled_touch_is_not_a_tap() {
        let mut t = TapTracker::default();
        t.touch(1, p(10.0, 10.0), TouchPhase::Start, 1.0);
        t.touch(2, p(80.0, 10.0), TouchPhase::Start, 1.0);
        t.touch(1, p(10.0, 10.0), TouchPhase::Cancel, 1.05);
        assert_eq!(t.touch(2, p(80.0, 10.0), TouchPhase::End, 1.06), None);
    }

    #[test]
    fn each_gesture_starts_fresh() {
        let mut t = TapTracker::default();
        assert_eq!(tap(&mut t, 3, 1.0, 1.1, 0.0, 0.0), Some(3));
        assert_eq!(
            tap(&mut t, 2, 2.0, 2.1, 0.0, 0.0),
            Some(2),
            "not three again"
        );
        assert_eq!(
            tap(&mut t, 2, 3.0, 3.1, 0.0, 99.0),
            None,
            "the last drift is forgotten"
        );
        assert_eq!(tap(&mut t, 2, 4.0, 4.1, 0.0, 0.0), Some(2));
    }

    #[test]
    fn a_lift_the_tracker_never_saw_go_down_is_ignored() {
        let mut t = TapTracker::default();
        assert_eq!(t.touch(9, p(0.0, 0.0), TouchPhase::End, 1.0), None);
        t.touch(1, p(0.0, 0.0), TouchPhase::Start, 2.0);
        t.touch(2, p(50.0, 0.0), TouchPhase::Start, 2.0);
        t.reset();
        assert_eq!(t.touch(1, p(0.0, 0.0), TouchPhase::End, 2.05), None);
    }
}
