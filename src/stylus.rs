//! S Pen / stylus input routing: what a touch *is* (finger, pen tip, side button, eraser end), which
//! touches are palms, and when the pen briefly turns into an eraser.
//!
//! The Android build of winit (vendor/winit) tells a stylus from a finger by its tool type and rides
//! the pen state on the touch's `force`: `None` = finger, `0..=1` = pen tip pressure,
//! above 1 = pen with the side button held (`1 + pressure`), below 0 = eraser end (`-pressure`).
//! Everything in here is plain data in, decision out, so it can be tested without a screen.

use crate::Tool;
use eframe::egui::{Pos2, TouchPhase};
use std::collections::{HashMap, HashSet};

/// What touched the screen.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Tip {
    Finger,
    /// The pen's writing tip.
    Pen,
    /// The pen's tip with its side (barrel) button held.
    Barrel,
    /// The eraser end of the pen.
    Eraser,
}

impl Tip {
    pub(crate) fn is_stylus(self) -> bool {
        self != Tip::Finger
    }
}

/// Split a touch's `force` into who touched and how hard (0..=1; `None` for fingers).
pub(crate) fn decode(force: Option<f32>) -> (Tip, Option<f32>) {
    match force {
        None => (Tip::Finger, None),
        Some(f) if f.is_nan() => (Tip::Pen, None),
        Some(f) if f < 0.0 => (Tip::Eraser, Some((-f).clamp(0.0, 1.0))),
        Some(f) if f > 1.0 => (Tip::Barrel, Some((f - 1.0).clamp(0.0, 1.0))),
        Some(f) => (Tip::Pen, Some(f)),
    }
}

/// Fingers are ignored for this long after the pen lifts (a palm lands as the hand sets down or lifts off).
pub(crate) const PALM_GRACE: f64 = 0.5;
/// A pen that has been silent this long is no longer "down" (its End event got lost).
const STALE: f64 = 3.0;

/// How far the pen is tipped over, 0 (upright) to 1 (lying down), when the device says; none for a finger,
/// a mouse or a pen that does not report it. Only Android reports it (winit has it as a Leaf Notes addition).
pub(crate) fn pen_tilt() -> Option<f32> {
    #[cfg(target_os = "android")]
    let angle = winit::platform::android::stylus_tilt();
    #[cfg(not(target_os = "android"))]
    let angle: Option<f32> = None;
    angle.map(crate::canvas::ink_style::tilt_from_angle)
}

/// What to do with one touch event.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Verdict {
    Keep,
    /// A palm: the app never sees this touch.
    Drop,
}

/// The pen's eraser state: the tool to give back, and whether the eraser removes whole strokes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    previous: Tool,
    restore: bool,
}

/// Palm rejection and the pen-as-eraser state, fed one touch at a time.
pub(crate) struct Stylus {
    down: Option<u64>,
    last_event: f64,
    last_up: f64,
    fingers: HashMap<u64, Pos2>,
    dropped: HashSet<u64>,
    held: Option<Held>,
    /// Erase whole strokes while the eraser end is used (the user's own eraser mode otherwise).
    whole_strokes: bool,
}

impl Default for Stylus {
    fn default() -> Self {
        Self {
            down: None,
            last_event: -10.0,
            last_up: -10.0,
            fingers: HashMap::new(),
            dropped: HashSet::new(),
            held: None,
            whole_strokes: false,
        }
    }
}

impl Stylus {
    /// A pen is on the screen, or just left it: touching fingers are palms.
    pub(crate) fn palm_active(&self, now: f64) -> bool {
        self.down.is_some() && now - self.last_event < STALE || now - self.last_up < PALM_GRACE
    }

    /// Judge one touch. When the pen lands, fingers already down are palms too: their ids come back
    /// in `cancel` so the caller can end them (the app must not wait for a lift that never comes).
    pub(crate) fn touch(
        &mut self,
        id: u64,
        pos: Pos2,
        tip: Tip,
        phase: TouchPhase,
        now: f64,
        cancel: &mut Vec<(u64, Pos2)>,
    ) -> Verdict {
        if tip.is_stylus() {
            self.last_event = now;
            match phase {
                TouchPhase::Start => {
                    self.down = Some(id);
                    for (fid, at) in self.fingers.drain() {
                        self.dropped.insert(fid);
                        cancel.push((fid, at));
                    }
                }
                TouchPhase::End | TouchPhase::Cancel if self.down == Some(id) => {
                    self.down = None;
                    self.last_up = now;
                }
                _ => {}
            }
            return Verdict::Keep;
        }
        match phase {
            TouchPhase::Start if self.palm_active(now) => {
                self.dropped.insert(id);
                Verdict::Drop
            }
            TouchPhase::Start => {
                self.fingers.insert(id, pos);
                Verdict::Keep
            }
            TouchPhase::Move => {
                if self.dropped.contains(&id) {
                    return Verdict::Drop;
                }
                if let Some(p) = self.fingers.get_mut(&id) {
                    *p = pos;
                }
                Verdict::Keep
            }
            TouchPhase::End | TouchPhase::Cancel => {
                self.fingers.remove(&id);
                if self.dropped.remove(&id) {
                    Verdict::Drop
                } else {
                    Verdict::Keep
                }
            }
        }
    }

    /// The window lost focus or the like: forget everything in flight.
    pub(crate) fn reset(&mut self) {
        self.down = None;
        self.fingers.clear();
        self.dropped.clear();
    }

    /// A pen touch started. The eraser end, or the side button, turns `tool` into the eraser until the
    /// pen lifts. Returns true when the tool must change to the eraser now.
    pub(crate) fn begin(&mut self, tip: Tip, tool: Tool) -> bool {
        if !matches!(tip, Tip::Eraser | Tip::Barrel) {
            return false;
        }
        if self.held.is_none() {
            self.held = Some(Held {
                previous: tool,
                restore: false,
            });
        }
        self.whole_strokes = tip == Tip::Eraser;
        true
    }

    /// The pen lifted: the tool comes back with the next frame (the last bit of the stroke still erases).
    pub(crate) fn lifted(&mut self) {
        if let Some(h) = &mut self.held {
            h.restore = true;
        }
    }

    /// At the start of a frame: the tool to put back, if the pen has lifted.
    pub(crate) fn take_restore(&mut self) -> Option<Tool> {
        if self.held.is_some_and(|h| h.restore) {
            self.whole_strokes = false;
            return self.held.take().map(|h| h.previous);
        }
        None
    }

    /// The eraser end removes whole strokes, whatever the eraser setting says; the side button follows it.
    pub(crate) fn erase_partial(&self, setting: bool) -> bool {
        setting && !(self.held.is_some() && self.whole_strokes)
    }

    /// The pen is currently an eraser (held eraser end or side button).
    #[cfg(test)]
    pub(crate) fn erasing(&self) -> bool {
        self.held.is_some()
    }
}

/// What a drag on the paper does for this kind of input.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Role {
    /// Draws (or erases, selects) with the armed tool.
    Ink,
    /// Scrolls and zooms the page: the input is not allowed to draw.
    Pan,
}

/// The stylus always draws; a finger pans and zooms unless "draw with finger" is on; the mouse works as a mouse
/// unless "draw with mouse" is on. Tools that make no ink (Type, lasso, eraser) are not decided here.
pub(crate) fn role(input: crate::Input, draw_finger: bool, draw_mouse: bool) -> Role {
    let allowed = match input {
        crate::Input::Pen => true,
        crate::Input::Finger => draw_finger,
        crate::Input::Mouse => draw_mouse,
    };
    if allowed {
        Role::Ink
    } else {
        Role::Pan
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Input;

    const P: Pos2 = Pos2::ZERO;

    fn t(s: &mut Stylus, id: u64, tip: Tip, phase: TouchPhase, now: f64) -> Verdict {
        s.touch(id, P, tip, phase, now, &mut vec![])
    }

    #[test]
    fn force_encodes_the_pen_state() {
        assert_eq!(decode(None), (Tip::Finger, None));
        assert_eq!(decode(Some(0.4)), (Tip::Pen, Some(0.4)));
        assert_eq!(decode(Some(0.0)), (Tip::Pen, Some(0.0)));
        assert_eq!(
            decode(Some(1.0)),
            (Tip::Pen, Some(1.0)),
            "full pressure is still the tip"
        );
        let (tip, p) = decode(Some(1.5));
        assert_eq!(
            (tip, p.map(|p| (p * 10.0).round())),
            (Tip::Barrel, Some(5.0))
        );
        assert_eq!(decode(Some(-0.25)), (Tip::Eraser, Some(0.25)));
        assert_eq!(decode(Some(f32::NAN)).0, Tip::Pen);
        assert_eq!(decode(Some(7.0)).1, Some(1.0), "pressure stays in 0..=1");
    }

    #[test]
    fn a_palm_beside_the_pen_is_dropped() {
        let mut s = Stylus::default();
        assert_eq!(
            t(&mut s, 1, Tip::Pen, TouchPhase::Start, 1.0),
            Verdict::Keep
        );
        assert_eq!(
            t(&mut s, 2, Tip::Finger, TouchPhase::Start, 1.1),
            Verdict::Drop
        );
        assert_eq!(
            t(&mut s, 2, Tip::Finger, TouchPhase::Move, 1.2),
            Verdict::Drop
        );
        assert_eq!(
            t(&mut s, 1, Tip::Pen, TouchPhase::Move, 1.3),
            Verdict::Keep,
            "the pen itself is never dropped"
        );
        assert_eq!(
            t(&mut s, 2, Tip::Finger, TouchPhase::End, 1.4),
            Verdict::Drop,
            "the palm's whole life is dropped, End included"
        );
        assert_eq!(t(&mut s, 1, Tip::Pen, TouchPhase::End, 1.5), Verdict::Keep);
    }

    #[test]
    fn a_palm_landing_as_the_pen_lifts_is_still_a_palm() {
        let mut s = Stylus::default();
        t(&mut s, 1, Tip::Pen, TouchPhase::Start, 1.0);
        t(&mut s, 1, Tip::Pen, TouchPhase::End, 2.0);
        assert!(s.palm_active(2.0 + PALM_GRACE * 0.5));
        assert_eq!(
            t(
                &mut s,
                5,
                Tip::Finger,
                TouchPhase::Start,
                2.0 + PALM_GRACE * 0.5
            ),
            Verdict::Drop
        );
        assert!(!s.palm_active(2.0 + PALM_GRACE + 0.01));
        assert_eq!(
            t(
                &mut s,
                6,
                Tip::Finger,
                TouchPhase::Start,
                2.0 + PALM_GRACE + 0.01
            ),
            Verdict::Keep,
            "a finger after the grace pans and zooms"
        );
    }

    #[test]
    fn fingers_work_when_no_pen_is_about() {
        let mut s = Stylus::default();
        for (id, now) in [(1, 0.0), (2, 0.0)] {
            assert_eq!(
                t(&mut s, id, Tip::Finger, TouchPhase::Start, now),
                Verdict::Keep
            );
        }
        assert_eq!(
            t(&mut s, 1, Tip::Finger, TouchPhase::Move, 0.1),
            Verdict::Keep,
            "two fingers can pinch"
        );
        assert_eq!(
            t(&mut s, 1, Tip::Finger, TouchPhase::End, 0.2),
            Verdict::Keep
        );
    }

    #[test]
    fn fingers_already_down_are_cancelled_when_the_pen_lands() {
        let mut s = Stylus::default();
        let mut cancel = vec![];
        s.touch(
            10,
            Pos2::new(3.0, 4.0),
            Tip::Finger,
            TouchPhase::Start,
            0.0,
            &mut cancel,
        );
        s.touch(
            11,
            Pos2::new(5.0, 6.0),
            Tip::Finger,
            TouchPhase::Start,
            0.0,
            &mut cancel,
        );
        assert!(cancel.is_empty());
        s.touch(1, P, Tip::Pen, TouchPhase::Start, 0.5, &mut cancel);
        cancel.sort_by_key(|c| c.0);
        assert_eq!(
            cancel,
            vec![(10, Pos2::new(3.0, 4.0)), (11, Pos2::new(5.0, 6.0))]
        );
        assert_eq!(
            t(&mut s, 10, Tip::Finger, TouchPhase::Move, 0.6),
            Verdict::Drop,
            "the resting hand stays out"
        );
        assert_eq!(
            t(&mut s, 10, Tip::Finger, TouchPhase::End, 0.7),
            Verdict::Drop
        );
    }

    #[test]
    fn a_lost_pen_up_does_not_block_fingers_forever() {
        let mut s = Stylus::default();
        t(&mut s, 1, Tip::Pen, TouchPhase::Start, 0.0);
        assert!(s.palm_active(1.0));
        assert!(!s.palm_active(STALE + 0.1));
        s.reset();
        assert!(!s.palm_active(0.1));
    }

    #[test]
    fn the_eraser_end_erases_whole_strokes_and_gives_the_tool_back() {
        let mut s = Stylus::default();
        assert!(
            !s.begin(Tip::Pen, Tool::Pen),
            "the writing tip changes nothing"
        );
        assert!(s.begin(Tip::Eraser, Tool::Pen));
        assert!(s.erasing());
        assert!(
            !s.erase_partial(true),
            "eraser end: whole strokes even if the setting says partial"
        );
        assert!(!s.erase_partial(false));
        assert_eq!(s.take_restore(), None, "not before the pen lifts");
        s.lifted();
        assert_eq!(s.take_restore(), Some(Tool::Pen));
        assert!(!s.erasing());
        assert!(s.erase_partial(true), "back to the user's setting");
    }

    #[test]
    fn the_barrel_button_is_a_temporary_eraser_in_the_users_mode() {
        let mut s = Stylus::default();
        assert!(s.begin(Tip::Barrel, Tool::Highlighter));
        assert!(s.erase_partial(true), "partial eraser stays partial");
        assert!(!s.erase_partial(false));
        s.lifted();
        assert_eq!(s.take_restore(), Some(Tool::Highlighter));
    }

    #[test]
    fn a_second_erasing_touch_keeps_the_first_tool_to_restore() {
        let mut s = Stylus::default();
        s.begin(Tip::Barrel, Tool::Lasso);
        s.begin(Tip::Eraser, Tool::Eraser);
        s.lifted();
        assert_eq!(s.take_restore(), Some(Tool::Lasso));
    }

    #[test]
    fn who_draws_and_who_pans() {
        assert_eq!(
            role(Input::Pen, false, false),
            Role::Ink,
            "the stylus always draws"
        );
        assert_eq!(
            role(Input::Finger, false, false),
            Role::Pan,
            "a finger pans and zooms"
        );
        assert_eq!(
            role(Input::Finger, true, false),
            Role::Ink,
            "unless draw-with-finger is on"
        );
        assert_eq!(role(Input::Mouse, false, false), Role::Pan);
        assert_eq!(role(Input::Mouse, false, true), Role::Ink);
    }
}
