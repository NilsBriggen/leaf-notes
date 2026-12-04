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
    if json.is_empty() { return Vec::new(); }
    serde_json::from_str(json).unwrap_or_default()
}

/// Translates keyboard messages into egui events, remembering whether a composition (the underlined
/// word a keyboard is still working on) is open in the focused text field.
#[derive(Default)]
pub struct Bridge {
    composing: bool,
}

impl Bridge {
    /// A composition is open: the keyboard has sent text it may still replace.
    #[cfg(test)]
    pub fn composing(&self) -> bool { self.composing }

    /// egui events for these messages, in order.
    pub fn events(&mut self, msgs: Vec<Msg>) -> Vec<Event> {
        let mut out = Vec::new();
        for m in msgs {
            match m.k.as_str() {
                "preedit" => {
                    self.composing = !m.t.is_empty();
                    out.push(Event::Ime(ImeEvent::Preedit { text: m.t, active_range_chars: None }));
                }
                // a lone line break is the Enter key: egui's text fields ignore it as text
                "commit" if m.t == "\n" || m.t == "\r" => {
                    self.composing = false;
                    out.extend(enter());
                }
                "commit" => {
                    self.composing = false;
                    out.push(Event::Ime(ImeEvent::Commit(m.t)));
                }
                "delete" => out.push(Event::Ime(ImeEvent::DeleteSurrounding { before_chars: m.b, after_chars: m.a })),
                // the keyboard takes the last `b` characters (the word `t`) up again to correct them:
                // take them out and start the same word as a composition
                "recompose" if m.b > 0 && !m.t.is_empty() => {
                    self.composing = true;
                    out.push(Event::Ime(ImeEvent::DeleteSurrounding { before_chars: m.b, after_chars: 0 }));
                    out.push(Event::Ime(ImeEvent::Preedit { text: m.t, active_range_chars: None }));
                }
                // the cursor was moved `b` characters left, or `a` right
                "move" => {
                    out.extend(arrows(Key::ArrowLeft, m.b));
                    out.extend(arrows(Key::ArrowRight, m.a));
                }
                "enter" => out.extend(enter()),
                "paste" if !m.t.is_empty() => {
                    self.composing = false;
                    out.push(Event::Paste(m.t));
                }
                _ => {}
            }
        }
        out
    }

    /// The cursor was moved by hand (a tap) or the field changed: whatever the keyboard was composing
    /// stays as plain text and the next word starts a new composition. `None` when nothing was open.
    pub fn finish_composition(&mut self) -> Option<Event> {
        std::mem::take(&mut self.composing).then(|| Event::Ime(ImeEvent::Commit(String::new())))
    }

    /// The text field lost focus to another one: the old composition can't be continued.
    pub fn forget(&mut self) { self.composing = false; }
}

fn enter() -> [Event; 2] { press(Key::Enter) }

fn press(key: Key) -> [Event; 2] {
    let ev = |pressed| Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers: Modifiers::NONE };
    [ev(true), ev(false)]
}

/// `n` presses of an arrow key (a cursor swipe never moves far; the cap keeps a bad count harmless).
fn arrows(key: Key, n: usize) -> impl Iterator<Item = Event> {
    (0..n.min(512)).flat_map(move |_| press(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(k: &str, t: &str) -> Msg { Msg { k: k.into(), t: t.into(), b: 0, a: 0 } }

    #[test]
    fn parses_what_the_java_side_writes() {
        let m = parse(r#"[{"k":"preedit","t":"wörd"},{"k":"delete","b":2,"a":0},{"k":"commit","t":"a\nb \"q\" \u00e4"}]"#);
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
        assert_eq!(ev, vec![
            Event::Ime(ImeEvent::Preedit { text: "he".into(), active_range_chars: None }),
            Event::Ime(ImeEvent::Preedit { text: "hel".into(), active_range_chars: None }),
        ]);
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
        let ev = b.events(vec![Msg { k: "delete".into(), t: String::new(), b: 3, a: 1 }]);
        assert_eq!(ev, vec![Event::Ime(ImeEvent::DeleteSurrounding { before_chars: 3, after_chars: 1 })]);
    }

    #[test]
    fn re_composing_a_word_replaces_it_instead_of_adding_it_again() {
        let mut b = Bridge::default();
        let ev = b.events(vec![Msg { k: "recompose".into(), t: "Welt".into(), b: 4, a: 0 }]);
        assert_eq!(ev, vec![
            Event::Ime(ImeEvent::DeleteSurrounding { before_chars: 4, after_chars: 0 }),
            Event::Ime(ImeEvent::Preedit { text: "Welt".into(), active_range_chars: None }),
        ]);
        assert!(b.composing());
        // nothing to take up: nothing happens
        assert!(b.events(vec![Msg { k: "recompose".into(), t: String::new(), b: 0, a: 0 }]).is_empty());
    }

    #[test]
    fn a_cursor_swipe_is_arrow_presses() {
        let mut b = Bridge::default();
        let ev = b.events(vec![Msg { k: "move".into(), t: String::new(), b: 2, a: 0 }]);
        assert_eq!(ev.len(), 4);
        assert!(ev.iter().all(|e| matches!(e, Event::Key { key: Key::ArrowLeft, .. })));
        let ev = b.events(vec![Msg { k: "move".into(), t: String::new(), b: 0, a: 3 }]);
        assert_eq!(ev.len(), 6);
        assert!(ev.iter().all(|e| matches!(e, Event::Key { key: Key::ArrowRight, .. })));
        let ev = b.events(vec![Msg { k: "move".into(), t: String::new(), b: 100_000, a: 0 }]);
        assert_eq!(ev.len(), 1024); // capped
    }

    #[test]
    fn a_committed_line_break_is_the_enter_key() {
        let mut b = Bridge::default();
        let ev = b.events(vec![msg("commit", "\n")]);
        assert_eq!(ev.len(), 2);
        assert!(matches!(ev[0], Event::Key { key: Key::Enter, pressed: true, .. }));
        assert!(matches!(ev[1], Event::Key { key: Key::Enter, pressed: false, .. }));
        assert_eq!(b.events(vec![msg("enter", "")]).len(), 2);
    }

    #[test]
    fn text_with_a_line_break_inside_is_still_text() {
        let mut b = Bridge::default();
        assert_eq!(b.events(vec![msg("commit", "a\nb")]), vec![Event::Ime(ImeEvent::Commit("a\nb".into()))]);
    }

    #[test]
    fn paste_is_a_paste_event_and_an_empty_one_is_nothing() {
        let mut b = Bridge::default();
        b.events(vec![msg("preedit", "x")]);
        assert_eq!(b.events(vec![msg("paste", "sk-abc")]), vec![Event::Paste("sk-abc".into())]);
        assert!(!b.composing());
        assert!(b.events(vec![msg("paste", "")]).is_empty());
    }

    #[test]
    fn unknown_messages_are_ignored() {
        assert!(Bridge::default().events(vec![msg("frobnicate", "x")]).is_empty());
    }

    #[test]
    fn a_tap_ends_an_open_composition_once() {
        let mut b = Bridge::default();
        assert_eq!(b.finish_composition(), None); // nothing open: egui's text field mustn't get a stray commit
        b.events(vec![msg("preedit", "wor")]);
        assert_eq!(b.finish_composition(), Some(Event::Ime(ImeEvent::Commit(String::new()))));
        assert_eq!(b.finish_composition(), None);
    }

    #[test]
    fn a_new_field_forgets_the_old_composition() {
        let mut b = Bridge::default();
        b.events(vec![msg("preedit", "wor")]);
        b.forget();
        assert_eq!(b.finish_composition(), None);
    }
}
