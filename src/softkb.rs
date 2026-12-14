//! When to show and hide the Android soft keyboard.
//!
//! The rule is about *focus changes*, not about the pointer or a timer that keeps asking:
//! * a text field gets focus, or another one does (or the same field turns into a secret one): show the
//!   keyboard, and tell it to start over;
//! * every tap on the focused field shows it again only when the system says it is not on screen (the user
//!   pressed Back) and a request hasn't just gone out; a tap while the keyboard is up does nothing at all. A tap
//!   anywhere else is not a tap on the field: egui lets go of the field, nothing wants the keyboard, and it goes;
//! * nothing wants the keyboard any more: hide it, after a short grace. Tapping from one field to the next
//!   passes through a frame without focus, and hiding there is what made the keyboard flicker.
//!
//! "On screen" comes from the real insets (`insets.rs`). This is pure decision logic, driven by `app/frame.rs`
//! and unit tested on every platform.
use egui::Id;

/// How long nothing may want the keyboard before it is hidden, in seconds.
pub const GRACE: f64 = 0.15;
/// A tap shows the keyboard again at most this often while the system still says it isn't up (it needs a moment to appear).
pub const RESHOW_GAP: f64 = 0.6;

/// What the frame saw.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub now: f64,
    /// egui wants keyboard input (a text field has focus).
    pub wants: bool,
    pub focus: Option<Id>,
    /// Whether the focused field is a secret (API key, password), when egui has said (it only does while the field is drawn).
    pub purpose: Option<bool>,
    /// The primary pointer was released this frame on the focused field (see [`tap_on_field`]). A tap anywhere else
    /// lets go of the field, so it must not bring the keyboard back.
    pub tapped: bool,
    /// The system says a keyboard is showing.
    pub visible: bool,
}

/// The primary pointer was released this frame on the field `focus`. (`Context::read_response` is no way to find the
/// field: it re-runs the interaction, and a click elsewhere then makes it let go of its focus.)
#[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
pub fn tap_on_field(ctx: &egui::Context, focus: Option<Id>) -> bool {
    let Some((layer, rect)) = focus.and_then(|f| {
        ctx.viewport(|v| {
            v.this_pass
                .widgets
                .get(f)
                .or_else(|| v.prev_pass.widgets.get(f))
                .map(|w| (w.layer_id, w.interact_rect))
        })
    }) else {
        return false;
    };
    let field = (ctx.layer_transform_to_global(layer).unwrap_or_default() * rect).expand(2.0);
    let releases: Vec<egui::Pos2> = ctx.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    ..
                } => Some(*pos),
                _ => None,
            })
            .collect()
    });
    releases.iter().any(|p| field.contains(*p))
}

/// What to do about it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Out {
    /// Show the keyboard: (secret, start over).
    pub show: Option<(bool, bool)>,
    pub hide: bool,
    /// The composition state belongs to another field now: forget it.
    pub forget: bool,
    /// Draw another frame in this many seconds (0: the next one), then ask again.
    pub repaint: Option<f64>,
}

#[derive(Default)]
pub struct Ctl {
    /// A keyboard was asked for and not hidden since.
    shown: bool,
    /// What the keyboard edits: the focused field, and whether it is a secret.
    field: (Option<Id>, bool),
    /// Frames a freshly focused field has been given to say what kind of field it is.
    wait: u8,
    /// Since when nothing wants the keyboard.
    lost: Option<f64>,
    /// When the keyboard was last asked for.
    asked: f64,
}

impl Ctl {
    /// A keyboard has been asked for and not hidden since.
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn step(&mut self, f: Frame) -> Out {
        let mut out = Out::default();
        if f.wants {
            self.lost = None;
            // egui reports a field's kind only while it is on screen (the keyboard may cover it), so a secret stays one for as long as the same field has focus
            let secret = f.purpose.unwrap_or(f.focus == self.field.0 && self.field.1);
            let field = (f.focus, secret);
            let changed = field != self.field;
            if changed && f.purpose.is_none() && self.wait < 2 {
                // a field just got focus and hasn't said what it is yet: give it a frame, so the keyboard starts right
                self.wait += 1;
                out.repaint = Some(0.0);
                return out;
            }
            self.wait = 0;
            out.forget = changed;
            let again = f.tapped && !f.visible && f.now - self.asked >= RESHOW_GAP;
            if !self.shown || changed || again {
                out.show = Some((secret, changed || !self.shown));
                self.shown = true;
                self.asked = f.now;
            }
            self.field = field;
        } else if self.shown {
            let since = *self.lost.get_or_insert(f.now);
            if f.now - since >= GRACE {
                out.hide = true;
                out.forget = true;
                *self = Ctl::default();
            } else {
                out.repaint = Some((GRACE - (f.now - since)).max(0.0));
            }
        } else {
            self.lost = None;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle(now: f64) -> Frame {
        Frame {
            now,
            wants: false,
            focus: None,
            purpose: None,
            tapped: false,
            visible: false,
        }
    }
    fn on(now: f64, id: &str) -> Frame {
        Frame {
            now,
            wants: true,
            focus: Some(Id::unique(id)),
            purpose: Some(false),
            tapped: false,
            visible: false,
        }
    }

    #[test]
    fn a_field_getting_focus_shows_the_keyboard_once() {
        let mut c = Ctl::default();
        let o = c.step(on(0.0, "a"));
        assert_eq!(o.show, Some((false, true)));
        for k in 1..30 {
            let f = Frame {
                visible: true,
                ..on(k as f64 * 0.016, "a")
            };
            assert_eq!(
                c.step(f),
                Out::default(),
                "frame {k}: nothing more to say while the keyboard stays up"
            );
        }
    }

    #[test]
    fn tapping_the_focused_field_while_the_keyboard_is_up_does_nothing() {
        let mut c = Ctl::default();
        c.step(on(0.0, "a"));
        let tap = Frame {
            tapped: true,
            visible: true,
            ..on(5.0, "a")
        };
        assert_eq!(c.step(tap), Out::default());
    }

    #[test]
    fn tapping_from_one_field_to_another_never_hides_the_keyboard() {
        let mut c = Ctl::default();
        let mut hides = 0;
        c.step(on(0.0, "a"));
        // the field is left for a frame or two, then the next one has focus
        for (t, f) in [
            (1.00, idle(1.00)),
            (1.016, idle(1.016)),
            (
                1.032,
                Frame {
                    tapped: true,
                    visible: true,
                    ..on(1.032, "b")
                },
            ),
        ] {
            let o = c.step(f);
            hides += o.hide as u32;
            if t > 1.02 {
                assert_eq!(
                    o.show,
                    Some((false, true)),
                    "the new field restarts the keyboard"
                );
                assert!(o.forget);
            }
        }
        assert_eq!(hides, 0);
    }

    #[test]
    fn switching_fields_in_one_frame_restarts_the_keyboard_without_a_hide() {
        let mut c = Ctl::default();
        c.step(on(0.0, "a"));
        let o = c.step(Frame {
            visible: true,
            tapped: true,
            ..on(1.0, "b")
        });
        assert_eq!(
            (o.show, o.hide, o.forget),
            (Some((false, true)), false, true)
        );
    }

    #[test]
    fn losing_focus_hides_after_the_grace_and_only_once() {
        let mut c = Ctl::default();
        c.step(on(0.0, "a"));
        let o = c.step(idle(1.0));
        assert!(!o.hide);
        assert_eq!(
            o.repaint,
            Some(GRACE),
            "one wake-up is scheduled, not a polling loop"
        );
        let o = c.step(idle(1.0 + GRACE / 2.0));
        assert!(!o.hide);
        assert!(o.repaint.is_some_and(|r| r > 0.0 && r < GRACE));
        let o = c.step(idle(1.0 + GRACE + 0.001));
        assert!(o.hide && o.forget);
        assert!(!c.shown());
        for k in 1..20 {
            assert_eq!(
                c.step(idle(2.0 + k as f64)),
                Out::default(),
                "hidden stays hidden, no more wake-ups"
            );
        }
    }

    #[test]
    fn focus_coming_back_inside_the_grace_cancels_the_hide() {
        let mut c = Ctl::default();
        c.step(on(0.0, "a"));
        c.step(idle(1.0));
        let o = c.step(Frame {
            visible: true,
            ..on(1.05, "a")
        });
        assert_eq!(o, Out::default());
        // and the clock starts over the next time
        let o = c.step(idle(2.0));
        assert!(!o.hide && o.repaint == Some(GRACE));
    }

    #[test]
    fn after_back_a_tap_on_the_field_brings_the_keyboard_back_but_not_twice() {
        let mut c = Ctl::default();
        c.step(on(0.0, "a"));
        // the system hides it (Back); the field keeps focus and nothing happens by itself
        for k in 1..60 {
            assert_eq!(
                c.step(Frame {
                    visible: false,
                    ..on(k as f64 * 0.1, "a")
                }),
                Out::default()
            );
        }
        let tap = |t: f64, visible: bool| Frame {
            tapped: true,
            visible,
            ..on(t, "a")
        };
        assert_eq!(
            c.step(tap(10.0, false)).show,
            Some((false, false)),
            "shown again, without starting the keyboard over"
        );
        assert_eq!(
            c.step(tap(10.2, false)).show,
            None,
            "it isn't up yet: don't ask again"
        );
        assert_eq!(c.step(tap(10.4, true)).show, None);
        assert_eq!(c.step(tap(11.0, true)).show, None);
    }

    #[test]
    fn a_secret_field_is_told_apart_and_keeps_its_kind_while_it_is_off_screen() {
        let mut c = Ctl::default();
        let key = |now, purpose| Frame {
            purpose,
            ..on(now, "key")
        };
        assert_eq!(c.step(key(0.0, Some(true))).show, Some((true, true)));
        // the keyboard covers the field: egui stops saying what it is
        assert_eq!(c.step(key(0.5, None)), Out::default());
        // another field, plain
        assert_eq!(c.step(on(1.0, "model")).show, Some((false, true)));
    }

    #[test]
    fn a_new_field_that_has_not_said_what_it_is_waits_two_frames_and_then_starts_as_plain() {
        let mut c = Ctl::default();
        let f = Frame {
            purpose: None,
            ..on(0.0, "a")
        };
        assert_eq!(
            c.step(f),
            Out {
                repaint: Some(0.0),
                ..Out::default()
            }
        );
        assert_eq!(c.step(Frame { now: 0.016, ..f }).repaint, Some(0.0));
        assert_eq!(c.step(Frame { now: 0.032, ..f }).show, Some((false, true)));
    }

    #[test]
    fn the_keyboard_is_never_asked_for_when_nothing_ever_had_focus() {
        let mut c = Ctl::default();
        for k in 0..100 {
            assert_eq!(
                c.step(Frame {
                    tapped: k % 3 == 0,
                    ..idle(k as f64 * 0.05)
                }),
                Out::default()
            );
        }
    }
}
