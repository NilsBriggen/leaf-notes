//! When the toolbar may fold by itself: after a pause in the writing, never at the moment a stroke ends.
//!
//! The rules are plain and need no egui, so they are tested with made-up times (see `mod tests`):
//!   * a stroke (or an eraser / lasso drag) that ends, or a key typed, starts the countdown;
//!   * a new stroke that begins before it runs out cancels it (the stroke's own end starts it again);
//!   * the countdown does not run while the person is holding something else (a dialog, a menu, the keyboard,
//!     a finger on the toolbar): it starts over from the moment that is over, so the toolbar never goes
//!     the instant a dialog closes;
//!   * when it has run out, `step` says "fold" once.

/// What this frame looks like to the timer.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct FoldInput {
    /// A stroke (or an eraser / lasso drag) is going on right now.
    pub busy: bool,
    /// A stroke ended this frame.
    pub ended: bool,
    /// A key was typed this frame.
    pub typed: bool,
    /// Something else has the person's attention: a dialog, a menu or popup, the keyboard, a finger on the
    /// screen that is not writing (the toolbar's own buttons).
    pub held: bool,
}

#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct FoldTimer {
    /// When the last stroke ended (or the last key was typed or the last hold was let go); `None`: nothing pending.
    since: Option<f64>,
}

impl FoldTimer {
    /// Called once a frame with the time in seconds; true when the toolbar should fold now.
    pub fn step(&mut self, now: f64, i: FoldInput) -> bool {
        if i.busy {
            // never during a stroke; the stroke's end starts the wait again
            self.since = None;
            return false;
        }
        if i.ended || i.typed {
            self.since = Some(now);
        }
        let Some(since) = self.since else {
            return false;
        };
        if i.held {
            self.since = Some(now);
            return false;
        }
        if now - since >= crate::RIBBON_FOLD_IDLE_SECS {
            self.since = None;
            return true;
        }
        false
    }

    /// Seconds until the countdown runs out, when one is running (so the app can wake up for it).
    pub fn remaining(&self, now: f64) -> Option<f64> {
        self.since
            .map(|s| (s + crate::RIBBON_FOLD_IDLE_SECS - now).max(0.0))
    }

    /// Forgets a pending fold (the toolbar is already folded, the setting is off, ...).
    pub fn cancel(&mut self) {
        self.since = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RIBBON_FOLD_IDLE_SECS as IDLE;

    const NONE: FoldInput = FoldInput {
        busy: false,
        ended: false,
        typed: false,
        held: false,
    };
    const END: FoldInput = FoldInput {
        ended: true,
        ..NONE
    };
    const INKING: FoldInput = FoldInput { busy: true, ..NONE };

    /// Runs a frame every 50 ms from `from` to `to` (seconds) with `input`, true if it said "fold" at any of them.
    fn frames(t: &mut FoldTimer, from: f64, to: f64, input: FoldInput) -> Option<f64> {
        let mut now = from;
        while now <= to + 1e-9 {
            if t.step(now, input) {
                return Some(now);
            }
            now += 0.05;
        }
        None
    }

    #[test]
    fn the_value_is_a_pause_in_writing_not_an_instant() {
        assert!((1.0..=2.5).contains(&IDLE), "an idle period of {IDLE} s");
    }

    #[test]
    fn stroke_end_then_idle_then_fold() {
        let mut t = FoldTimer::default();
        assert!(!t.step(10.0, END), "not at the moment the stroke ends");
        assert_eq!(
            frames(&mut t, 10.05, 10.0 + IDLE - 0.1, NONE),
            None,
            "not while the pause is still short"
        );
        let at = frames(&mut t, 10.0 + IDLE - 0.1, 20.0, NONE).expect("it folds after the pause");
        assert!(
            (at - (10.0 + IDLE)).abs() < 0.06,
            "folded at {at}, the pause was over at {}",
            10.0 + IDLE
        );
        assert_eq!(
            frames(&mut t, at + 0.05, at + 10.0, NONE),
            None,
            "and only once"
        );
    }

    #[test]
    fn a_new_stroke_inside_the_window_cancels_the_fold_and_restarts_the_wait() {
        let mut t = FoldTimer::default();
        t.step(10.0, END);
        // the next stroke starts 1 s later, before the pause was over, and lasts 3 s
        assert_eq!(frames(&mut t, 10.05, 11.0, NONE), None);
        assert_eq!(
            frames(&mut t, 11.0, 14.0, INKING),
            None,
            "never folds during a stroke, however long"
        );
        // it ends at 14: the wait starts from there, not from the first stroke
        assert!(!t.step(14.0, END));
        assert_eq!(
            frames(&mut t, 14.05, 14.0 + IDLE - 0.1, NONE),
            None,
            "the first stroke's window is gone"
        );
        let at = frames(&mut t, 14.0 + IDLE - 0.1, 30.0, NONE).expect("then it folds");
        assert!((at - (14.0 + IDLE)).abs() < 0.06, "folded at {at}");
    }

    #[test]
    fn a_stroke_that_begins_just_before_the_end_of_the_window_still_wins() {
        let mut t = FoldTimer::default();
        t.step(5.0, END);
        assert!(
            !t.step(5.0 + IDLE - 0.05, INKING),
            "the pen came down 50 ms before it would have folded"
        );
        assert_eq!(
            frames(&mut t, 5.0 + IDLE, 60.0, NONE),
            None,
            "with no stroke end to start it again, nothing is pending"
        );
    }

    #[test]
    fn a_key_typed_counts_as_writing_and_every_key_restarts_the_wait() {
        let mut t = FoldTimer::default();
        let key = FoldInput {
            typed: true,
            ..NONE
        };
        for i in 0..10 {
            assert!(
                !t.step(1.0 + i as f64 * 0.5, key),
                "typing at a normal pace: no fold"
            );
        }
        let last = 1.0 + 9.0 * 0.5;
        let at =
            frames(&mut t, last + 0.05, last + 10.0, NONE).expect("folds after the typing stops");
        assert!((at - (last + IDLE)).abs() < 0.06);
    }

    #[test]
    fn a_dialog_a_menu_or_the_keyboard_hold_it_and_the_wait_starts_over_afterwards() {
        let mut t = FoldTimer::default();
        let held = FoldInput { held: true, ..NONE };
        t.step(10.0, END);
        assert_eq!(
            frames(&mut t, 10.05, 25.0, held),
            None,
            "15 s of a dialog: no fold"
        );
        assert!(
            !t.step(25.0 + 0.05, NONE),
            "the dialog closed: not at that instant either"
        );
        let at = frames(&mut t, 25.1, 40.0, NONE)
            .expect("folds after a pause that began when it closed");
        assert!((at - (25.0 + IDLE)).abs() < 0.12, "folded at {at}");
    }

    #[test]
    fn nothing_is_pending_without_a_stroke_or_a_key() {
        let mut t = FoldTimer::default();
        assert_eq!(
            frames(&mut t, 0.0, 100.0, NONE),
            None,
            "an open toolbar the person is just looking at stays"
        );
        assert_eq!(
            frames(&mut t, 100.0, 110.0, FoldInput { held: true, ..NONE }),
            None
        );
        assert!(t.remaining(110.0).is_none());
    }

    #[test]
    fn cancel_forgets_a_pending_fold() {
        let mut t = FoldTimer::default();
        t.step(1.0, END);
        assert!(t
            .remaining(1.5)
            .is_some_and(|r| (r - (IDLE - 0.5)).abs() < 1e-9));
        t.cancel();
        assert_eq!(frames(&mut t, 1.0, 10.0, NONE), None);
    }
}
