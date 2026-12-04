//! The system clipboard on Android.
//!
//! eframe's `clipboard` feature (arboard) doesn't exist on Android, so egui-winit falls back to a clipboard that
//! lives inside the app: copying works only within Leaf Notes, and pasting something copied in a browser did
//! nothing. `Bridge` (an egui plugin, added in `android_main`) connects it to `ClipboardManager`:
//!
//! * output: the last `CopyText` of a frame is handed to `LeafActivity.setClipboardText`;
//! * input: every `Event::Paste` (Ctrl+V, the Paste key, a hardware keyboard) gets the system clipboard's
//!   current text instead of the app-internal copy;
//! * egui-winit only makes a `Paste` event when its internal clipboard is not empty, so the bridge puts a
//!   placeholder in there (`PRIMER`) that is swapped for the real text on its way in.
//!
//! The paste button next to key and password fields (`field`) reads the clipboard directly.
#![cfg_attr(not(target_os = "android"), allow(dead_code))] // the bridge itself is Android-only; its logic is tested everywhere
use crate::chrome::sheet::Reveal;
use eframe::egui::{self, Event, OutputCommand};

/// Sits in egui-winit's internal clipboard so that Ctrl+V always produces a `Paste` event; never reaches a text field.
pub(crate) const PRIMER: &str = "\u{200b}";

/// What the frame's output wants done with the system clipboard.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outgoing {
    Nothing,
    /// Copy this text.
    Text(String),
    /// Something copied the empty string, which leaves egui-winit's internal clipboard empty (no more `Paste` events).
    Emptied,
}

/// The last text copy in the frame's output wins, as it does in egui-winit.
pub(crate) fn outgoing(commands: &[OutputCommand]) -> Outgoing {
    match commands.iter().rev().find_map(|c| if let OutputCommand::CopyText(t) = c { Some(t) } else { None }) {
        None => Outgoing::Nothing,
        Some(t) if t == PRIMER => Outgoing::Nothing,
        Some(t) if t.is_empty() => Outgoing::Emptied,
        Some(t) => Outgoing::Text(t.clone()),
    }
}

/// Replace the text of every `Paste` event with what the system clipboard holds now. `read` is only called when
/// there is a paste, and answers `None` when the clipboard can't be asked (then the app-internal text stays, if it is
/// real) or `Some("")` when it holds nothing pasteable as text (then there is nothing to paste).
pub(crate) fn rewrite_pastes(events: &mut Vec<Event>, read: impl FnOnce() -> Option<String>) {
    if !events.iter().any(|e| matches!(e, Event::Paste(_))) { return; }
    let system = read();
    events.retain_mut(|e| {
        let Event::Paste(text) = e else { return true };
        match &system {
            Some(s) if !s.is_empty() => { *text = s.replace("\r\n", "\n"); true }
            Some(_) => false,
            None => text != PRIMER,
        }
    });
}

/// The system clipboard's text: `None` when it can't be read, `Some("")` when it holds no text.
#[cfg(target_os = "android")]
pub(crate) fn get_text() -> Option<String> { crate::droid::clipboard_text() }

/// Put text on the system clipboard (false: it didn't work).
#[cfg(target_os = "android")]
pub(crate) fn set_text(text: &str) -> bool { crate::droid::set_clipboard_text(text) }

#[cfg(target_os = "android")]
#[derive(Default)]
pub(crate) struct Bridge { primed: bool }

#[cfg(target_os = "android")]
impl egui::Plugin for Bridge {
    fn debug_name(&self) -> &'static str { "leafnotes clipboard bridge" }

    fn input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        rewrite_pastes(&mut input.events, get_text);
    }

    fn output_hook(&mut self, _ctx: &egui::Context, output: &mut egui::FullOutput) {
        let commands = &mut output.platform_output.commands;
        let out = outgoing(commands);
        let reprime = matches!(out, Outgoing::Emptied) || (!self.primed && matches!(out, Outgoing::Nothing));
        if let Outgoing::Text(t) = out { set_text(&t); }
        if reprime { commands.push(OutputCommand::CopyText(PRIMER.into())); }
        self.primed = true;
    }
}

/// A text field; on Android with a Paste button beside it, since a phone has no Ctrl+V.
/// The pasted text is trimmed (copied keys often carry a line break). `width` is as for `TextEdit::desired_width`.
pub(crate) fn field(ui: &mut egui::Ui, id: egui::Id, text: &mut String, password: bool, hint: Option<String>, width: f32) -> egui::Response {
    fn edit<'t>(id: egui::Id, text: &'t mut String, password: bool, hint: &Option<String>, width: f32) -> egui::TextEdit<'t> {
        let mut e = egui::TextEdit::singleline(text).id(id).password(password).desired_width(width);
        if let Some(h) = hint { e = e.hint_text(h.clone()); }
        e
    }
    #[cfg(not(target_os = "android"))]
    { ui.add(edit(id, text, password, &hint, width)).reveal() }
    #[cfg(target_os = "android")]
    {
        ui.horizontal(|ui| {
            let button_w = 76.0;
            let mut r = ui.add(edit(id, text, password, &hint, (width.min(ui.available_width()) - button_w).max(80.0))).reveal();
            if ui.button(crate::tr("Paste")).clicked() {
                if let Some(t) = get_text().filter(|t| !t.trim().is_empty()) {
                    *text = t.trim().to_string();
                    r.mark_changed();
                }
            }
            r
        }).inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(t: &str) -> OutputCommand { OutputCommand::CopyText(t.into()) }

    #[test]
    fn last_copy_wins() {
        assert_eq!(outgoing(&[copy("a"), copy("b")]), Outgoing::Text("b".into()));
    }

    #[test]
    fn no_copy_no_change() {
        assert_eq!(outgoing(&[]), Outgoing::Nothing);
        assert_eq!(outgoing(&[OutputCommand::TextSelectionSettled("x".into())]), Outgoing::Nothing);
    }

    #[test]
    fn the_primer_never_leaves_the_app() {
        assert_eq!(outgoing(&[copy("a"), copy(PRIMER)]), Outgoing::Nothing);
    }

    #[test]
    fn copying_nothing_is_noticed() {
        assert_eq!(outgoing(&[copy("a"), copy("")]), Outgoing::Emptied);
    }

    #[test]
    fn paste_takes_the_system_text() {
        let mut ev = vec![Event::Paste("old".into()), Event::Text("x".into())];
        rewrite_pastes(&mut ev, || Some("sk-key\r\nline".into()));
        assert_eq!(ev, vec![Event::Paste("sk-key\nline".into()), Event::Text("x".into())]);
    }

    #[test]
    fn paste_of_the_primer_becomes_the_system_text() {
        let mut ev = vec![Event::Paste(PRIMER.into())];
        rewrite_pastes(&mut ev, || Some("from the browser".into()));
        assert_eq!(ev, vec![Event::Paste("from the browser".into())]);
    }

    #[test]
    fn nothing_on_the_system_clipboard_pastes_nothing() {
        let mut ev = vec![Event::Paste(PRIMER.into()), Event::Paste("stale".into())];
        rewrite_pastes(&mut ev, || Some(String::new()));
        assert!(ev.is_empty());
    }

    #[test]
    fn unreadable_clipboard_keeps_the_in_app_copy_but_not_the_primer() {
        let mut ev = vec![Event::Paste(PRIMER.into()), Event::Paste("in app".into())];
        rewrite_pastes(&mut ev, || None);
        assert_eq!(ev, vec![Event::Paste("in app".into())]);
    }

    #[test]
    fn the_clipboard_is_only_asked_for_a_paste() {
        let mut ev = vec![Event::Text("x".into())];
        rewrite_pastes(&mut ev, || panic!("no paste, no read"));
        assert_eq!(ev.len(), 1);
    }
}
