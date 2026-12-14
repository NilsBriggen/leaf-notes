//! The Android soft-keyboard bridge, Rust side.
//!
//! NativeActivity has no `InputConnection`, so keyboards only ever sent raw key events: no paste chip,
//! no suggestions, no glide typing, no dictation. `ImeView` (android/java) is a tiny focusable view that
//! gives the keyboard a real `InputConnection`; everything the keyboard does there is queued as JSON and
//! turned into egui's own IME events here, which `TextEdit` already understands (composition, commit,
//! delete-surrounding). This module is the platform-independent half (parsing and translation, unit
//! tested on every platform); `droid.rs` holds the JNI calls and `app/frame.rs` the hooks.
use egui::{Event, ImeEvent, Key, Modifiers};
use serde::Deserialize;

/// One thing the keyboard asked for, as `ImeView` reports it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Msg {
    /// `preedit` (setComposingText), `commit` (commitText), `delete` (deleteSurroundingText),
    /// `recompose` (the keyboard takes the last `b` characters, the word `t`, up again),
    /// `move` (cursor swiped `b` characters left / `a` right), `enter` (its action button),
    /// `paste` (its clipboard panel / paste menu).
    pub k: String,
    #[serde(default)]
    pub t: String,
    /// Characters to delete before / after the cursor (`delete` only).
    #[serde(default)]
    pub b: usize,
    #[serde(default)]
    pub a: usize,
}

/// Parse what `ImeView.take()` returned: a JSON array of messages. Anything unreadable is dropped.
pub fn parse(json: &str) -> Vec<Msg> {
    let json = json.trim();
    if json.is_empty() {
        return Vec::new();
    }
    serde_json::from_str(json).unwrap_or_default()
}

/// Translates keyboard messages into egui events, remembering whether a composition (the underlined
/// word a keyboard is still working on) is open in the focused text field.
#[derive(Default)]
pub struct Bridge {
    /// The text of the open composition (empty = none). egui's `Commit` replaces the preedit text with its
    /// own text, so ending a composition without losing the word means committing this very text.
    preedit: String,
}

impl Bridge {
    /// A composition is open: the keyboard has sent text it may still replace.
    #[cfg(test)]
    pub fn composing(&self) -> bool {
        !self.preedit.is_empty()
    }

    /// egui events for these messages, in order.
    pub fn events(&mut self, msgs: Vec<Msg>) -> Vec<Event> {
        let mut out = Vec::new();
        for m in msgs {
            match m.k.as_str() {
                "preedit" => {
                    self.preedit.clone_from(&m.t);
                    out.push(Event::Ime(ImeEvent::Preedit {
                        text: m.t,
                        active_range_chars: None,
                    }));
                }
                // a lone line break is the Enter key: egui's text fields ignore it as text
                "commit" if m.t == "\n" || m.t == "\r" => {
                    self.preedit.clear();
                    out.extend(enter());
                }
                "commit" => {
                    self.preedit.clear();
                    out.push(Event::Ime(ImeEvent::Commit(m.t)));
                }
                "delete" => out.push(Event::Ime(ImeEvent::DeleteSurrounding {
                    before_chars: m.b,
                    after_chars: m.a,
                })),
                // the keyboard takes the last `b` characters (the word `t`) up again to correct them:
                // take them out and start the same word as a composition
                "recompose" if m.b > 0 && !m.t.is_empty() => {
                    self.preedit.clone_from(&m.t);
                    out.push(Event::Ime(ImeEvent::DeleteSurrounding {
                        before_chars: m.b,
                        after_chars: 0,
                    }));
                    out.push(Event::Ime(ImeEvent::Preedit {
                        text: m.t,
                        active_range_chars: None,
                    }));
                }
                // the cursor was moved `b` characters left, or `a` right
                "move" => {
                    out.extend(arrows(Key::ArrowLeft, m.b));
                    out.extend(arrows(Key::ArrowRight, m.a));
                }
                "enter" => out.extend(enter()),
                "paste" if !m.t.is_empty() => {
                    self.preedit.clear();
                    out.push(Event::Paste(m.t));
                }
                _ => {}
            }
        }
        out
    }

    /// The cursor was moved by hand (a tap) or the field changed: whatever the keyboard was composing
    /// stays as plain text and the next word starts a new composition. `None` when nothing was open.
    /// This commits the preedit text itself: egui clears the preedit before inserting a commit, so an
    /// empty commit would delete the word instead of keeping it.
    pub fn finish_composition(&mut self) -> Option<Event> {
        let word = std::mem::take(&mut self.preedit);
        (!word.is_empty()).then_some(Event::Ime(ImeEvent::Commit(word)))
    }

    /// The text field lost focus to another one: the old composition can't be continued.
    pub fn forget(&mut self) {
        self.preedit.clear();
    }
}

fn enter() -> [Event; 2] {
    press(Key::Enter)
}

fn press(key: Key) -> [Event; 2] {
    let ev = |pressed| Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    [ev(true), ev(false)]
}

/// `n` presses of an arrow key (a cursor swipe never moves far; the cap keeps a bad count harmless).
fn arrows(key: Key, n: usize) -> impl Iterator<Item = Event> {
    (0..n.min(512)).flat_map(move |_| press(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(k: &str, t: &str) -> Msg {
        Msg {
            k: k.into(),
            t: t.into(),
            b: 0,
            a: 0,
        }
    }

    #[test]
    fn parses_what_the_java_side_writes() {
        let m = parse(
            r#"[{"k":"preedit","t":"wörd"},{"k":"delete","b":2,"a":0},{"k":"commit","t":"a\nb \"q\" \u00e4"}]"#,
        );
        assert_eq!(m.len(), 3);
        assert_eq!(m[0], msg("preedit", "wörd"));
        assert_eq!((m[1].b, m[1].a), (2, 0));
        assert_eq!(m[2].t, "a\nb \"q\" ä");
    }

    #[test]
    fn unreadable_input_gives_nothing() {
        assert!(parse("").is_empty());
        assert!(parse("  \n").is_empty());
        assert!(parse("not json").is_empty());
        assert!(parse("{\"k\":\"commit\"}").is_empty()); // an object, not an array
    }

    #[test]
    fn a_word_is_composed_then_committed() {
        let mut b = Bridge::default();
        let ev = b.events(vec![msg("preedit", "he"), msg("preedit", "hel")]);
        assert!(b.composing());
        assert_eq!(
            ev,
            vec![
                Event::Ime(ImeEvent::Preedit {
                    text: "he".into(),
                    active_range_chars: None
                }),
                Event::Ime(ImeEvent::Preedit {
                    text: "hel".into(),
                    active_range_chars: None
                }),
            ]
        );
        let ev = b.events(vec![msg("commit", "hello ")]);
        assert!(!b.composing());
        assert_eq!(ev, vec![Event::Ime(ImeEvent::Commit("hello ".into()))]);
    }

    #[test]
    fn an_empty_preedit_ends_the_composition() {
        let mut b = Bridge::default();
        b.events(vec![msg("preedit", "h")]);
        assert!(b.composing());
        b.events(vec![msg("preedit", "")]);
        assert!(!b.composing());
    }

    #[test]
    fn delete_surrounding_keeps_its_counts() {
        let mut b = Bridge::default();
        let ev = b.events(vec![Msg {
            k: "delete".into(),
            t: String::new(),
            b: 3,
            a: 1,
        }]);
        assert_eq!(
            ev,
            vec![Event::Ime(ImeEvent::DeleteSurrounding {
                before_chars: 3,
                after_chars: 1
            })]
        );
    }

    #[test]
    fn re_composing_a_word_replaces_it_instead_of_adding_it_again() {
        let mut b = Bridge::default();
        let ev = b.events(vec![Msg {
            k: "recompose".into(),
            t: "Welt".into(),
            b: 4,
            a: 0,
        }]);
        assert_eq!(
            ev,
            vec![
                Event::Ime(ImeEvent::DeleteSurrounding {
                    before_chars: 4,
                    after_chars: 0
                }),
                Event::Ime(ImeEvent::Preedit {
                    text: "Welt".into(),
                    active_range_chars: None
                }),
            ]
        );
        assert!(b.composing());
        // nothing to take up: nothing happens
        assert!(b
            .events(vec![Msg {
                k: "recompose".into(),
                t: String::new(),
                b: 0,
                a: 0
            }])
            .is_empty());
    }

    #[test]
    fn a_cursor_swipe_is_arrow_presses() {
        let mut b = Bridge::default();
        let ev = b.events(vec![Msg {
            k: "move".into(),
            t: String::new(),
            b: 2,
            a: 0,
        }]);
        assert_eq!(ev.len(), 4);
        assert!(ev.iter().all(|e| matches!(
            e,
            Event::Key {
                key: Key::ArrowLeft,
                ..
            }
        )));
        let ev = b.events(vec![Msg {
            k: "move".into(),
            t: String::new(),
            b: 0,
            a: 3,
        }]);
        assert_eq!(ev.len(), 6);
        assert!(ev.iter().all(|e| matches!(
            e,
            Event::Key {
                key: Key::ArrowRight,
                ..
            }
        )));
        let ev = b.events(vec![Msg {
            k: "move".into(),
            t: String::new(),
            b: 100_000,
            a: 0,
        }]);
        assert_eq!(ev.len(), 1024); // capped
    }

    #[test]
    fn a_committed_line_break_is_the_enter_key() {
        let mut b = Bridge::default();
        let ev = b.events(vec![msg("commit", "\n")]);
        assert_eq!(ev.len(), 2);
        assert!(matches!(
            ev[0],
            Event::Key {
                key: Key::Enter,
                pressed: true,
                ..
            }
        ));
        assert!(matches!(
            ev[1],
            Event::Key {
                key: Key::Enter,
                pressed: false,
                ..
            }
        ));
        assert_eq!(b.events(vec![msg("enter", "")]).len(), 2);
    }

    #[test]
    fn text_with_a_line_break_inside_is_still_text() {
        let mut b = Bridge::default();
        assert_eq!(
            b.events(vec![msg("commit", "a\nb")]),
            vec![Event::Ime(ImeEvent::Commit("a\nb".into()))]
        );
    }

    #[test]
    fn paste_is_a_paste_event_and_an_empty_one_is_nothing() {
        let mut b = Bridge::default();
        b.events(vec![msg("preedit", "x")]);
        assert_eq!(
            b.events(vec![msg("paste", "sk-abc")]),
            vec![Event::Paste("sk-abc".into())]
        );
        assert!(!b.composing());
        assert!(b.events(vec![msg("paste", "")]).is_empty());
    }

    #[test]
    fn unknown_messages_are_ignored() {
        assert!(Bridge::default()
            .events(vec![msg("frobnicate", "x")])
            .is_empty());
    }

    #[test]
    fn a_tap_ends_an_open_composition_once() {
        let mut b = Bridge::default();
        assert_eq!(b.finish_composition(), None); // nothing open: egui's text field mustn't get a stray commit
        b.events(vec![msg("preedit", "wor")]);
        assert_eq!(
            b.finish_composition(),
            Some(Event::Ime(ImeEvent::Commit("wor".into())))
        );
        assert_eq!(b.finish_composition(), None);
        // the latest preedit wins, a recomposed word counts too, an emptied one is nothing
        b.events(vec![msg("preedit", "w"), msg("preedit", "wo")]);
        assert_eq!(
            b.finish_composition(),
            Some(Event::Ime(ImeEvent::Commit("wo".into())))
        );
        b.events(vec![Msg {
            k: "recompose".into(),
            t: "Welt".into(),
            b: 4,
            a: 0,
        }]);
        assert_eq!(
            b.finish_composition(),
            Some(Event::Ime(ImeEvent::Commit("Welt".into())))
        );
        b.events(vec![msg("preedit", "x"), msg("preedit", "")]);
        assert_eq!(b.finish_composition(), None);
    }

    /// Run one headless egui frame with a focused single-line `TextEdit` holding `text`.
    fn frame(ctx: &egui::Context, text: &mut String, events: Vec<Event>) {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let out = egui::TextEdit::singleline(text)
                .id(egui::Id::unique("t"))
                .show(ui);
            out.response.request_focus();
        });
        out.textures_delta.clear(); // nobody paints here: egui panics on dropping unapplied texture uploads
    }

    /// The real egui text field, driven the way `raw_input_hook` drives it: a word is composing, then a tap.
    #[test]
    fn a_tap_while_composing_keeps_the_word_in_a_real_text_field() {
        for tap_pos in [egui::pos2(5.0, 5.0), egui::pos2(700.0, 500.0)] {
            // inside the field, and far outside it
            let ctx = egui::Context::default();
            let mut b = Bridge::default();
            let mut text = String::from("Hello ");
            frame(&ctx, &mut text, vec![]);
            frame(&ctx, &mut text, vec![]);
            let ev = b.events(vec![msg("preedit", "wor")]);
            frame(&ctx, &mut text, ev);
            assert_eq!(text, "Hello wor", "the composing word is shown");
            let mut ev = vec![
                Event::PointerMoved(tap_pos),
                Event::PointerButton {
                    pos: tap_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos: tap_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ];
            ev.extend(b.finish_composition());
            frame(&ctx, &mut text, ev);
            assert!(
                text.contains("wor"),
                "tap at {tap_pos:?} lost the word: {text:?}"
            );
            // and the next word starts a fresh composition after it
            let ev = b.events(vec![msg("preedit", "d")]);
            frame(&ctx, &mut text, ev);
            assert!(text.contains("wor"), "{text:?}");
        }
    }

    /// Why the empty commit was wrong: egui's own contract for it.
    #[test]
    fn an_empty_commit_would_delete_the_word() {
        let ctx = egui::Context::default();
        let mut text = String::from("Hello ");
        frame(&ctx, &mut text, vec![]);
        frame(&ctx, &mut text, vec![]);
        frame(
            &ctx,
            &mut text,
            vec![Event::Ime(ImeEvent::Preedit {
                text: "wor".into(),
                active_range_chars: None,
            })],
        );
        assert_eq!(text, "Hello wor");
        frame(
            &ctx,
            &mut text,
            vec![Event::Ime(ImeEvent::Commit(String::new()))],
        );
        assert_eq!(text, "Hello ");
    }

    #[test]
    fn a_new_field_forgets_the_old_composition() {
        let mut b = Bridge::default();
        b.events(vec![msg("preedit", "wor")]);
        b.forget();
        assert_eq!(b.finish_composition(), None);
    }
}
