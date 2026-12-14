// Leaf Notes: palm rejection, as plain logic with no Android types so it can be unit-tested on a desktop
// (the app's test build includes this file through `#[path]` in src/lib.rs; unit tests below, recorded
// MotionEvent sequences in src/palm_fixtures replayed by src/palm_replay_tests.rs).
//
// The rules:
//  * "Pen nearby" = the stylus hovers over the screen, touches it, or did either within the grace time.
//    While the pen is nearby every finger / palm touch is dropped, and fingers already down are cancelled.
//  * A touch the system or the hardware already calls a palm (tool type PALM, FLAG_CANCELED, a contact
//    much larger than a fingertip) is dropped for as long as it lasts.
//  * While a pen tool is armed a new finger-down waits `DOWN_DELAY` before it counts, because a palm often
//    lands a few milliseconds before the hover or touch of the pen is reported.
//
// Time is passed in by the caller so tests can drive a clock.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Default time after the last stylus event during which fingers are ignored.
pub const DEFAULT_GRACE_MS: u32 = 500;
/// How long a new finger-down is held back while a pen tool is armed.
pub const DOWN_DELAY: Duration = Duration::from_millis(40);
/// A hover that stops reporting (a lost HOVER_EXIT) ends after this long.
pub const HOVER_STALE: Duration = Duration::from_millis(2000);
/// A contact wider than this (in dp, the long axis) is a palm, not a fingertip.
pub const PALM_MAJOR_DP: f32 = 110.0;

// Set by the app each frame (see `platform::android::set_palm_guard`).
static GRACE_MS: AtomicU32 = AtomicU32::new(DEFAULT_GRACE_MS);
static PEN_ARMED: AtomicBool = AtomicBool::new(false);

pub fn set_config(grace_ms: u32, pen_armed: bool) {
    GRACE_MS.store(grace_ms.min(5000), Ordering::Relaxed);
    PEN_ARMED.store(pen_armed, Ordering::Relaxed);
}

pub fn config() -> (Duration, bool) {
    (
        Duration::from_millis(GRACE_MS.load(Ordering::Relaxed) as u64),
        PEN_ARMED.load(Ordering::Relaxed),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Start,
    Move,
    End,
    Cancel,
}

/// A finger touch to hand on to the application.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Out {
    pub phase: Phase,
    pub id: u64,
    pub pos: [f64; 2],
    pub device: i32,
}

/// `MotionEvent.getToolType()` of a pointer, without the Android types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Finger,
    Stylus,
    Eraser,
    Palm,
    Mouse,
    Unknown,
}

impl Tool {
    /// The S Pen, either end.
    pub fn is_pen(self) -> bool {
        matches!(self, Tool::Stylus | Tool::Eraser)
    }
}

/// `MotionEvent.getActionMasked()`; everything the guard has no use for is `Other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Down,
    PointerDown,
    Up,
    PointerUp,
    Move,
    Cancel,
    HoverEnter,
    HoverMove,
    HoverExit,
    Other,
}

/// One pointer of a `MotionEvent`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ptr {
    pub id: u64,
    pub pos: [f64; 2],
    pub tool: Tool,
    pub touch_major: f32,
}

/// A `MotionEvent`: the action, `getActionIndex()`, every pointer, `FLAG_CANCELED`, the device id.
#[derive(Clone, Copy, Debug)]
pub struct Motion<'a> {
    pub action: Action,
    pub index: usize,
    pub pointers: &'a [Ptr],
    pub canceled: bool,
    pub device: i32,
}

/// What `PalmGuard::motion` hands on, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Routed {
    /// A finger touch (or the cancel of one) for the application.
    Finger(Out),
    /// The pointer at `index` of the event is the pen; the caller sends it on as it always did (pressure,
    /// history, eraser end, side button), the guard only keeps track of it.
    Pen { index: usize, phase: Phase },
}

#[derive(Clone, Copy, Debug)]
struct Held {
    id: u64,
    pos: [f64; 2],
    device: i32,
    since: Instant,
}

#[derive(Default)]
pub struct PalmGuard {
    /// When the stylus last did anything (hover, touch, lift).
    last_pen: Option<Instant>,
    /// The stylus is hovering now (cleared by HOVER_EXIT or when it goes stale).
    hovering: bool,
    /// The stylus touches the screen now.
    pen_down: bool,
    /// Fingers the application knows about.
    fingers: Vec<Out>,
    /// Finger-downs held back for `DOWN_DELAY`.
    held: Vec<Held>,
    /// Contacts rejected for as long as they last.
    rejected: Vec<u64>,
}

impl PalmGuard {
    /// Is the pen close enough that other touches are most likely the hand holding it?
    pub fn pen_nearby(&self, now: Instant, grace: Duration) -> bool {
        // a pen on the glass always wins; with no grace time that is the only rule left
        if self.pen_down {
            return true;
        }
        if grace.is_zero() {
            return false;
        }
        let Some(last) = self.last_pen else {
            return false;
        };
        let since = now.saturating_duration_since(last);
        (self.hovering && since < HOVER_STALE) || since < grace
    }

    fn drop_all(&mut self, out: &mut Vec<Out>) {
        for f in std::mem::take(&mut self.fingers) {
            out.push(Out {
                phase: Phase::Cancel,
                ..f
            });
        }
        for h in std::mem::take(&mut self.held) {
            self.rejected.push(h.id);
        }
    }

    /// The stylus hovers (enter, move) or leaves (`over == false`) the screen.
    pub fn pen_hover(&mut self, now: Instant, over: bool, grace: Duration) -> Vec<Out> {
        let mut out = vec![];
        self.hovering = over;
        self.last_pen = Some(now);
        if !grace.is_zero() {
            self.drop_all(&mut out);
        }
        out
    }

    /// The stylus touches the screen (`Start`), moves on it, or lifts (`End`/`Cancel`).
    pub fn pen_touch(&mut self, now: Instant, phase: Phase) -> Vec<Out> {
        let mut out = vec![];
        self.last_pen = Some(now);
        match phase {
            Phase::Start | Phase::Move => self.pen_down = true,
            Phase::End | Phase::Cancel => self.pen_down = false,
        }
        if self.pen_down {
            self.drop_all(&mut out);
        }
        out
    }

    /// A finger (or palm) contact. `palm` = the system or the size of the contact says it is a palm.
    /// `armed` = a pen tool is selected, so a new finger-down is held for `DOWN_DELAY`.
    pub fn finger(
        &mut self,
        now: Instant,
        o: Out,
        palm: bool,
        armed: bool,
        grace: Duration,
    ) -> Vec<Out> {
        let mut out = vec![];
        let rej = self.rejected.iter().position(|&r| r == o.id);
        let known = self.fingers.iter().position(|f| f.id == o.id);
        let held = self.held.iter().position(|h| h.id == o.id);
        let ended = matches!(o.phase, Phase::End | Phase::Cancel);
        if palm || rej.is_some() {
            // a palm stays a palm until it lifts, even if it later looks small
            if let Some(i) = known {
                out.push(Out {
                    phase: Phase::Cancel,
                    ..self.fingers.remove(i)
                });
            }
            if let Some(i) = held {
                self.held.remove(i);
            }
            match (ended, rej) {
                (true, Some(i)) => {
                    self.rejected.remove(i);
                }
                (false, None) => self.rejected.push(o.id),
                _ => {}
            }
            return out;
        }
        match o.phase {
            Phase::Start => {
                if self.pen_nearby(now, grace) {
                    self.rejected.push(o.id);
                } else if armed && !grace.is_zero() {
                    self.held.push(Held {
                        id: o.id,
                        pos: o.pos,
                        device: o.device,
                        since: now,
                    });
                } else {
                    self.fingers.push(o);
                    out.push(o);
                }
            }
            Phase::Move => {
                if let Some(i) = known {
                    self.fingers[i].pos = o.pos;
                    out.push(o);
                } else if let Some(i) = held {
                    self.held[i].pos = o.pos;
                }
            }
            Phase::End | Phase::Cancel => {
                if let Some(i) = known {
                    self.fingers.remove(i);
                    out.push(o);
                } else if let Some(i) = held {
                    // a tap shorter than the delay: a finger unless the pen turned up meanwhile
                    let h = self.held.remove(i);
                    if o.phase == Phase::End && !self.pen_nearby(now, grace) {
                        out.push(Out {
                            phase: Phase::Start,
                            id: h.id,
                            pos: h.pos,
                            device: h.device,
                        });
                        out.push(Out {
                            phase: Phase::End,
                            id: h.id,
                            pos: o.pos,
                            device: h.device,
                        });
                    }
                }
            }
        }
        out
    }

    /// Hand on held finger-downs that waited long enough without a pen showing up.
    pub fn tick(&mut self, now: Instant, grace: Duration) -> Vec<Out> {
        let mut out = vec![];
        let nearby = self.pen_nearby(now, grace);
        let mut keep = vec![];
        for h in std::mem::take(&mut self.held) {
            if nearby {
                self.rejected.push(h.id);
            } else if now.saturating_duration_since(h.since) >= DOWN_DELAY {
                let o = Out {
                    phase: Phase::Start,
                    id: h.id,
                    pos: h.pos,
                    device: h.device,
                };
                self.fingers.push(o);
                out.push(o);
            } else {
                keep.push(h);
            }
        }
        self.held = keep;
        out
    }

    /// How long the event loop may sleep before `tick` has something to do.
    pub fn next_deadline(&self, now: Instant) -> Option<Duration> {
        self.held
            .iter()
            .map(|h| (h.since + DOWN_DELAY).saturating_duration_since(now))
            .min()
    }

    /// One Android `MotionEvent`, end to end: which of its pointers are the pen and which are fingers or palms,
    /// hover handling, the palm test and the finger logic above. `palm_px` is `PALM_MAJOR_DP` in pixels.
    /// The result is in the order the application must see it (a finger's cancel comes before the pen's first
    /// sample). The Android event loop calls exactly this, so the replay tests in src/palm_replay_tests.rs
    /// exercise the code that runs on the tablet, minus the `MotionEvent` accessors.
    pub fn motion(
        &mut self,
        now: Instant,
        m: &Motion<'_>,
        palm_px: f32,
        armed: bool,
        grace: Duration,
    ) -> Vec<Routed> {
        let mut routed = vec![];
        let phase = match m.action {
            // a hovering S Pen is the best sign that a hand is about to write (a mouse or finger hover is not)
            Action::HoverEnter | Action::HoverMove | Action::HoverExit => {
                if m.pointers.first().is_some_and(|p| p.tool.is_pen()) {
                    let over = m.action != Action::HoverExit;
                    routed.extend(
                        self.pen_hover(now, over, grace)
                            .into_iter()
                            .map(Routed::Finger),
                    );
                }
                return routed;
            }
            Action::Down | Action::PointerDown => Phase::Start,
            Action::Up | Action::PointerUp => Phase::End,
            Action::Move => Phase::Move,
            Action::Cancel => Phase::Cancel,
            Action::Other => return routed,
        };
        // Down / Up name the one pointer that changed; Move / Cancel carry them all
        let indices: Vec<usize> = match phase {
            Phase::Start | Phase::End => vec![m.index],
            Phase::Move | Phase::Cancel => (0..m.pointers.len()).collect(),
        };
        for index in indices {
            let Some(p) = m.pointers.get(index) else {
                continue;
            };
            if p.tool.is_pen() {
                routed.extend(self.pen_touch(now, phase).into_iter().map(Routed::Finger));
                routed.push(Routed::Pen { index, phase });
            } else {
                let palm = p.tool == Tool::Palm
                    || (m.canceled && phase != Phase::Move)
                    || p.touch_major > palm_px;
                let o = Out {
                    phase,
                    id: p.id,
                    pos: p.pos,
                    device: m.device,
                };
                routed.extend(
                    self.finger(now, o, palm, armed, grace)
                        .into_iter()
                        .map(Routed::Finger),
                );
            }
        }
        routed
    }

    /// Everything is forgotten (the window lost focus, no Up will come).
    pub fn reset(&mut self) -> Vec<Out> {
        let out = self
            .fingers
            .drain(..)
            .map(|f| Out {
                phase: Phase::Cancel,
                ..f
            })
            .collect();
        *self = PalmGuard::default();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: Duration = Duration::from_millis(500);
    fn ms(t0: Instant, n: u64) -> Instant {
        t0 + Duration::from_millis(n)
    }
    fn f(phase: Phase, id: u64) -> Out {
        Out {
            phase,
            id,
            pos: [id as f64, 0.0],
            device: 1,
        }
    }

    #[test]
    fn finger_passes_when_no_pen_has_been_seen() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        assert_eq!(g.finger(t0, f(Phase::Start, 1), false, false, G).len(), 1);
        assert_eq!(g.finger(t0, f(Phase::Move, 1), false, false, G).len(), 1);
        assert_eq!(g.finger(t0, f(Phase::End, 1), false, false, G).len(), 1);
    }

    #[test]
    fn palm_that_lands_before_the_pen_is_cancelled_when_the_pen_hovers() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        g.finger(t0, f(Phase::Start, 1), false, false, G);
        let out = g.pen_hover(ms(t0, 300), true, G);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].phase, Phase::Cancel);
        // and the palm's later moves and lift never reach the app
        assert!(g
            .finger(ms(t0, 320), f(Phase::Move, 1), false, false, G)
            .is_empty());
        assert!(g
            .finger(ms(t0, 900), f(Phase::End, 1), false, false, G)
            .is_empty());
    }

    #[test]
    fn palm_landing_while_the_pen_hovers_is_dropped_for_its_whole_life() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        g.pen_hover(t0, true, G);
        assert!(g
            .finger(ms(t0, 10), f(Phase::Start, 2), false, false, G)
            .is_empty());
        g.pen_hover(ms(t0, 20), false, G);
        // long after the grace time the same contact still counts as a palm
        assert!(g
            .finger(ms(t0, 5000), f(Phase::Move, 2), false, false, G)
            .is_empty());
        assert!(g
            .finger(ms(t0, 5001), f(Phase::End, 2), false, false, G)
            .is_empty());
        // a fresh finger after the grace time is fine again
        assert_eq!(
            g.finger(ms(t0, 5002), f(Phase::Start, 3), false, false, G)
                .len(),
            1
        );
    }

    #[test]
    fn palm_between_strokes_is_dropped_within_the_grace_time_only() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        g.pen_touch(t0, Phase::Start);
        g.pen_touch(ms(t0, 400), Phase::End);
        assert!(
            g.finger(ms(t0, 450), f(Phase::Start, 7), false, false, G)
                .is_empty(),
            "palm just after the lift"
        );
        assert_eq!(
            g.finger(ms(t0, 400 + 501), f(Phase::Start, 8), false, false, G)
                .len(),
            1,
            "finger after the grace time"
        );
    }

    #[test]
    fn two_palm_contacts_between_strokes_cannot_make_an_undo_tap() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        g.pen_touch(t0, Phase::End);
        let mut seen = 0;
        for (t, o) in [
            (50, f(Phase::Start, 1)),
            (60, f(Phase::Start, 2)),
            (120, f(Phase::End, 1)),
            (130, f(Phase::End, 2)),
        ] {
            seen += g.finger(ms(t0, t), o, false, false, G).len();
        }
        assert_eq!(seen, 0);
    }

    #[test]
    fn fingers_are_cancelled_when_the_pen_touches_down() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        g.finger(t0, f(Phase::Start, 1), false, false, G);
        g.finger(t0, f(Phase::Start, 2), false, false, G);
        let out = g.pen_touch(ms(t0, 5), Phase::Start);
        assert_eq!(out.iter().filter(|o| o.phase == Phase::Cancel).count(), 2);
        assert!(
            g.finger(ms(t0, 10), f(Phase::Start, 3), false, false, G)
                .is_empty(),
            "no new finger while the pen is down, however long"
        );
        assert!(g.pen_nearby(ms(t0, 60_000), G));
    }

    #[test]
    fn palm_flagged_by_the_system_is_dropped() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        assert!(g.finger(t0, f(Phase::Start, 1), true, false, G).is_empty());
        assert!(g.finger(t0, f(Phase::Move, 1), false, false, G).is_empty());
        assert!(g.finger(t0, f(Phase::End, 1), false, false, G).is_empty());
        assert_eq!(
            g.finger(t0, f(Phase::Start, 1), false, false, G).len(),
            1,
            "id is free again"
        );
    }

    #[test]
    fn finger_that_grows_into_a_palm_is_cancelled() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        g.finger(t0, f(Phase::Start, 1), false, false, G);
        let out = g.finger(t0, f(Phase::Move, 1), true, false, G);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].phase, Phase::Cancel);
    }

    #[test]
    fn finger_down_waits_while_a_pen_tool_is_armed() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        assert!(g.finger(t0, f(Phase::Start, 1), false, true, G).is_empty());
        assert_eq!(g.next_deadline(ms(t0, 10)), Some(Duration::from_millis(30)));
        assert!(g.tick(ms(t0, 39), G).is_empty());
        let out = g.tick(ms(t0, 40), G);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].phase, Phase::Start);
        assert_eq!(g.next_deadline(ms(t0, 41)), None);
        assert_eq!(
            g.finger(ms(t0, 50), f(Phase::Move, 1), false, true, G)
                .len(),
            1
        );
    }

    #[test]
    fn held_finger_is_dropped_when_the_pen_shows_up_within_the_delay() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        g.finger(t0, f(Phase::Start, 1), false, true, G);
        assert!(g.pen_hover(ms(t0, 20), true, G).is_empty());
        assert!(g.tick(ms(t0, 60), G).is_empty());
        assert!(g
            .finger(ms(t0, 70), f(Phase::End, 1), false, true, G)
            .is_empty());
    }

    #[test]
    fn held_tap_shorter_than_the_delay_still_taps() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        g.finger(t0, f(Phase::Start, 1), false, true, G);
        let out = g.finger(ms(t0, 20), f(Phase::End, 1), false, true, G);
        assert_eq!(
            out.iter().map(|o| o.phase).collect::<Vec<_>>(),
            vec![Phase::Start, Phase::End]
        );
    }

    #[test]
    fn grace_zero_switches_everything_off() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        let z = Duration::ZERO;
        assert!(g.pen_hover(t0, true, z).is_empty());
        assert_eq!(
            g.finger(t0, f(Phase::Start, 1), false, true, z).len(),
            1,
            "no delay, no rejection"
        );
    }

    #[test]
    fn hover_that_never_ends_goes_stale() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        g.pen_hover(t0, true, G);
        assert!(
            g.pen_nearby(ms(t0, 1900), G),
            "a hovering pen that holds still still counts"
        );
        assert!(
            !g.pen_nearby(ms(t0, 2100), G),
            "but a lost HOVER_EXIT does not block fingers for ever"
        );
    }

    #[test]
    fn reset_cancels_known_fingers() {
        let (t0, mut g) = (Instant::now(), PalmGuard::default());
        g.finger(t0, f(Phase::Start, 1), false, false, G);
        assert_eq!(g.reset().len(), 1);
        assert!(!g.pen_nearby(t0, G));
    }
}
