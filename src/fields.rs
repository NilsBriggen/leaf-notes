//! Fields for things that are copied from somewhere else and can't be eyeballed: API keys, sync passwords and
//! server addresses. A phone has no Ctrl+V and a half-pasted key looks exactly like a whole one, so `secret_field`
//! puts a Paste, a Clear and (for secrets) a Show/Hide button under the box and says what is in it:
//! a check mark and `108 chars · sk-ant-…xyz`, or a warning mark and what looks wrong (`keys for Anthropic start with sk-ant-`).
//!
//! Text that arrives (pasted by the button, by the keyboard's paste chip, by Ctrl+V) is cleaned: line breaks,
//! spaces and zero-width characters at the ends go (and, in a key or an address, everywhere: they never contain any),
//! as does a leading `Bearer `.
use crate::chrome::sheet::Reveal;
use crate::icons::{self, ti};
use crate::{tfi, tr};
use eframe::egui::{self, Id, RichText, Vec2};

/// What a field holds; decides the cleaning and the checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// An API key or token: no whitespace inside, an optional `Bearer ` in front goes.
    Key,
    /// A password: only the ends are trimmed (a password may have a space inside), no preview of its characters.
    Password,
    /// A server address.
    Url,
}

impl Kind {
    fn secret(self) -> bool {
        self != Kind::Url
    }
}

/// What a field is shown with.
pub(crate) struct Field<'a> {
    /// Stable name of the field: its id, and where "shown" is remembered.
    pub salt: &'a str,
    pub kind: Kind,
    pub hint: Option<&'a str>,
    /// As for `TextEdit::desired_width`.
    pub width: f32,
    /// Finger layout: every control at least 44 dp.
    pub touch: bool,
    /// A key for this server starts like this (shown as a warning when it doesn't).
    pub prefix: Option<&'a str>,
}

impl<'a> Field<'a> {
    pub fn new(salt: &'a str, kind: Kind, width: f32, touch: bool) -> Self {
        Field { salt, kind, hint: None, width, touch, prefix: None }
    }
    pub fn hint(mut self, hint: &'a str) -> Self {
        self.hint = Some(hint);
        self
    }
    pub fn prefix(mut self, prefix: Option<&'a str>) -> Self {
        self.prefix = prefix;
        self
    }
}

/// What the `Bearer`/header words in front of a copied key look like (lower case, with what must follow).
const HEADER_WORDS: [&str; 2] = ["authorization:", "bearer"];

fn invisible(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200d}' | '\u{2060}' | '\u{feff}')
}

/// `s` as it belongs in a field of this kind.
pub(crate) fn clean(kind: Kind, s: &str) -> String {
    let s: String = s.chars().filter(|c| !invisible(*c)).map(|c| if c == '\u{a0}' { ' ' } else { c }).collect();
    let mut s = s.trim();
    match kind {
        Kind::Password => s.to_string(),
        Kind::Url => s.split_whitespace().collect(),
        Kind::Key => {
            // "Authorization: Bearer sk-…", "Bearer sk-…": the words are not part of the key
            for word in HEADER_WORDS {
                let n = word.len();
                if s.len() > n && s.is_char_boundary(n) && s[..n].eq_ignore_ascii_case(word) && s[n..].starts_with(char::is_whitespace) {
                    s = s[n..].trim_start();
                }
            }
            s.split_whitespace().collect()
        }
    }
}

/// How a field's content looks, for the line under it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Check {
    /// Nothing typed yet.
    Empty,
    /// Looks right: how it is described.
    Good(String),
    /// Looks wrong: what to tell.
    Warn(String),
}

/// `sk-ant-…xyz`: the first and last characters of a long key (nothing of a short one).
pub(crate) fn preview(key: &str) -> Option<String> {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() < 16 {
        return None;
    }
    Some(format!("{}…{}", chars[..7].iter().collect::<String>(), chars[chars.len() - 3..].iter().collect::<String>()))
}

/// The shortest a key of a known service is (they are all much longer: Anthropic 100+, OpenAI 50+, Groq 50+).
const KEY_MIN: usize = 20;

pub(crate) fn check(kind: Kind, text: &str, prefix: Option<&str>) -> Check {
    if text.is_empty() {
        return Check::Empty;
    }
    let n = text.chars().count();
    match kind {
        Kind::Password => Check::Good(tfi!(icons::CHECK, "{n} chars", n = n)),
        Kind::Url => match crate::ai::key_host(text) {
            Some(host) => Check::Good(format!("{}  {host}", icons::CHECK)),
            None => Check::Warn(ti(icons::WARNING, "Start with https:// (or http://) and no spaces")),
        },
        Kind::Key => {
            if text.chars().any(|c| !c.is_ascii_graphic()) {
                return Check::Warn(tfi!(icons::WARNING, "{n} chars, with characters that don't belong in a key", n = n));
            }
            if let Some(p) = prefix.filter(|p| !text.starts_with(p)) {
                return Check::Warn(tfi!(icons::WARNING, "{n} chars, but keys for this server start with {prefix}", n = n, prefix = p));
            }
            if prefix.is_some() && n < KEY_MIN {
                return Check::Warn(tfi!(icons::WARNING, "Only {n} chars: a key is usually longer, was it cut off?", n = n));
            }
            match preview(text) {
                Some(p) => Check::Good(tfi!(icons::CHECK, "{n} chars · {preview}", n = n, preview = p)),
                None => Check::Good(tfi!(icons::CHECK, "{n} chars", n = n)),
            }
        }
    }
}

/// How keys of well-known services start (for the warning when a pasted key is the wrong one). `host` as from `ai::key_host`.
pub(crate) fn key_prefix(host: &str) -> Option<&'static str> {
    let host = host.split(':').next().unwrap_or(host);
    match host {
        "api.anthropic.com" => Some("sk-ant-"),
        "openrouter.ai" => Some("sk-or-"),
        "api.openai.com" => Some("sk-"),
        "api.groq.com" => Some("gsk_"),
        _ => None,
    }
}

/// What the last tap on Paste found, shown until the text changes.
#[derive(Clone, Copy, PartialEq)]
enum Pasted {
    Nothing,
    Unreadable,
}

/// egui's `TextEdit` feeds a clone of its text to an undo history (`TextEditState::undoer`) on every frame, a
/// password field included, and keeps it in egui's memory long after the field's own `String` was zeroized.
/// Called right after a secret box was drawn, this drops that history again (a password is never worth
/// undoing), so a copy lives for the length of one frame instead of for the session.
pub(crate) fn scrub_undo(ctx: &egui::Context, id: Id) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        state.clear_undoer();
        state.store(ctx, id);
    }
}

/// Forget everything egui remembers about the box with this id (history, cursor, selection), for when a prompt closes.
pub(crate) fn forget_edit(ctx: &egui::Context, id: Id) {
    egui::TextEdit::store_state(ctx, id, egui::text_edit::TextEditState::default());
}

fn mark_key(id: Id) -> Id {
    id.with("secret-field")
}

/// The field with this id (a `TextEdit` id) was drawn as a secret, even while it shows what is in it: the soft
/// keyboard must treat it as one (no suggestions, nothing remembered) whatever egui reports about masking.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn is_secret(ctx: &egui::Context, id: Id) -> bool {
    ctx.data(|d| d.get_temp::<bool>(mark_key(id))).unwrap_or(false)
}

/// A box for a key, password or address with its buttons and its check line. Returns the box's response:
/// `changed()` when the user or a button changed the text (the text is clean by then).
pub(crate) fn secret_field(ui: &mut egui::Ui, text: &mut String, o: &Field) -> egui::Response {
    let base = Id::unique(("leaf-field", o.salt));
    let (edit_id, show_id, note_id) = (base.with("edit"), base.with("show"), base.with("note"));
    let secret = o.kind.secret();
    let shown = secret && ui.data(|d| d.get_temp::<bool>(show_id)).unwrap_or(false);
    let h = if o.touch { 44.0 } else { ui.spacing().interact_size.y };
    ui.ctx().data_mut(|d| d.insert_temp(mark_key(edit_id), secret));

    let group = ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        let mut edit = egui::TextEdit::singleline(text)
            .id(edit_id)
            .password(secret && !shown)
            .desired_width(o.width)
            .min_size(Vec2::new(40.0, h))
            .align(egui::Align2::LEFT_CENTER);
        if let Some(hint) = o.hint {
            edit = edit.hint_text(hint);
        }
        let mut r = ui.add(edit).reveal();
        scrub_undo(ui.ctx(), edit_id);
        let mut changed = r.changed();
        // the buttons and, when there is room beside them, the check line
        let mut buttons_changed = false;
        ui.horizontal_wrapped(|ui| {
            let button = |ui: &mut egui::Ui, label: String| ui.add(egui::Button::new(label).min_size(Vec2::new(if o.touch { 44.0 } else { 0.0 }, h)));
            if crate::clip::can_read() && button(ui, ti(icons::PASTE, "Paste")).clicked() {
                let note = match crate::clip::get_text() {
                    Some(t) if !clean(o.kind, &t).is_empty() => {
                        *text = clean(o.kind, &t);
                        buttons_changed = true;
                        None
                    }
                    Some(_) => Some(Pasted::Nothing),
                    None => Some(Pasted::Unreadable),
                };
                ui.data_mut(|d| {
                    if let Some(n) = note {
                        d.insert_temp(note_id, n);
                    } else {
                        d.remove::<Pasted>(note_id);
                    }
                });
            }
            if !text.is_empty() && button(ui, ti(icons::CLOSE, "Clear")).clicked() {
                text.clear();
                buttons_changed = true;
                ui.data_mut(|d| d.remove::<Pasted>(note_id));
            }
            if secret && button(ui, if shown { ti(icons::EYE_SLASH, "Hide") } else { ti(icons::EYE, "Show") }).clicked() {
                ui.data_mut(|d| d.insert_temp(show_id, !shown));
            }
            // typed or pasted by something else (Ctrl+V, the keyboard's paste chip): clean it. A password is only trimmed
            // once the box is left, since a space typed in the middle of one must stay.
            if changed || r.lost_focus() {
                let tidy = clean(o.kind, text);
                if tidy != *text && (o.kind != Kind::Password || !r.has_focus()) {
                    *text = tidy;
                    buttons_changed = true;
                }
            }
            if buttons_changed {
                changed = true;
                ui.data_mut(|d| d.remove::<Pasted>(note_id));
            }
            let (msg, warn) = match ui.data(|d| d.get_temp::<Pasted>(note_id)) {
                Some(Pasted::Nothing) => (Some(tr("Nothing to paste: copy the text first").to_string()), true),
                Some(Pasted::Unreadable) => (Some(tr("Couldn't read the clipboard").to_string()), true),
                None => match check(o.kind, text, o.prefix) {
                    Check::Empty => (None, false),
                    Check::Good(s) => (Some(s), false),
                    Check::Warn(s) => (Some(s), true),
                },
            };
            if let Some(msg) = msg {
                let color = if warn { crate::chrome::danger_color(ui) } else { crate::accent(ui) };
                ui.label(RichText::new(msg).size(12.0).color(color));
            }
        });
        if changed {
            r.mark_changed();
        }
        r
    });
    group.inner
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_key_loses_what_copying_added() {
        let key = "sk-ant-api03-abcDEF_123-xyz";
        for copied in [
            format!("{key}\n"),
            format!("  {key}  "),
            format!("Bearer {key}"),
            format!("bearer\t{key}\r\n"),
            format!("Authorization: Bearer {key}"),
            format!("\u{feff}{key}\u{200b}"),
            format!("{}\n{}", &key[..10], &key[10..]),
        ] {
            assert_eq!(clean(Kind::Key, &copied), key, "{copied:?}");
        }
    }

    #[test]
    fn bearer_only_goes_when_it_is_a_word_of_its_own() {
        assert_eq!(clean(Kind::Key, "Bearertoken123"), "Bearertoken123");
        assert_eq!(clean(Kind::Key, "Bearer"), "Bearer");
        assert_eq!(clean(Kind::Key, "Bearer "), "Bearer");
        assert_eq!(clean(Kind::Key, "sk-Bearer abc"), "sk-Bearerabc");
    }

    #[test]
    fn a_password_keeps_its_inside() {
        assert_eq!(clean(Kind::Password, " my pass phrase\n"), "my pass phrase");
        assert_eq!(clean(Kind::Password, "Bearer x"), "Bearer x", "a password is never something to strip words from");
        assert_eq!(clean(Kind::Password, "a\u{200b}b\u{a0}"), "ab");
    }

    #[test]
    fn an_address_has_no_whitespace() {
        assert_eq!(clean(Kind::Url, " https://cloud.example/remote.php/\ndav/files/me/ "), "https://cloud.example/remote.php/dav/files/me/");
    }

    #[test]
    fn cleaning_is_idempotent_and_safe_on_odd_text() {
        for k in [Kind::Key, Kind::Password, Kind::Url] {
            for s in ["", " ", "Bearer", "ä€😀", "bearer ä", "Authorization:", "authorization:\u{a0}x"] {
                let once = clean(k, s);
                assert_eq!(clean(k, &once), once, "{k:?} {s:?}");
            }
        }
    }

    #[test]
    fn the_preview_shows_the_ends_of_a_long_key_only() {
        assert_eq!(preview("sk-ant-api03-abcdefghijklmnopqrstuvwxyz"), Some("sk-ant-…xyz".into()));
        assert_eq!(preview("short-key-123"), None);
        assert_eq!(preview("ääääääääääääääääääää").map(|p| p.chars().count()), Some(11), "counts characters, not bytes");
    }

    #[test]
    fn a_good_key_says_how_long_it_is() {
        let key = format!("sk-ant-{}xyz", "a".repeat(98));
        assert_eq!(key.len(), 108);
        assert_eq!(check(Kind::Key, &key, Some("sk-ant-")), Check::Good("\u{fe182}  108 chars · sk-ant-…xyz".into()));
        assert_eq!(check(Kind::Key, "", Some("sk-ant-")), Check::Empty);
    }

    #[test]
    fn a_wrong_or_cut_off_key_is_flagged() {
        assert!(matches!(check(Kind::Key, &format!("sk-{}", "a".repeat(60)), Some("sk-ant-")), Check::Warn(m) if m.contains("sk-ant-")));
        assert!(matches!(check(Kind::Key, "sk-ant-abc", Some("sk-ant-")), Check::Warn(m) if m.contains("10 chars")), "a cut-off paste");
        assert!(matches!(check(Kind::Key, "sk-ant-“quoted”-key-key-key", None), Check::Warn(_)), "smart quotes never belong in a key");
        // no known prefix, no opinion: a local server's dummy key is fine
        assert!(matches!(check(Kind::Key, "ollama", None), Check::Good(_)));
    }

    #[test]
    fn a_password_shows_no_characters() {
        assert_eq!(check(Kind::Password, "hunter2hunter2hunter2", None), Check::Good("\u{fe182}  21 chars".into()));
    }

    #[test]
    fn an_address_needs_a_scheme_and_a_host() {
        assert_eq!(check(Kind::Url, "https://api.groq.com/openai/v1", None), Check::Good("\u{fe182}  api.groq.com".into()));
        assert!(matches!(check(Kind::Url, "api.groq.com", None), Check::Warn(_)));
        assert!(matches!(check(Kind::Url, "https://", None), Check::Warn(_)));
    }

    #[test]
    fn known_services_have_their_key_prefix() {
        assert_eq!(key_prefix("api.anthropic.com"), Some("sk-ant-"));
        assert_eq!(key_prefix("openrouter.ai"), Some("sk-or-"));
        assert_eq!(key_prefix("api.openai.com"), Some("sk-"));
        assert_eq!(key_prefix("api.groq.com"), Some("gsk_"));
        assert_eq!(key_prefix("localhost:11434"), None);
        assert_eq!(key_prefix("nas.local"), None);
    }

    /// Every text egui's undo history of the box with this id still holds. What is still settling (in flux) has
    /// no accessor, so it shows up as a marker.
    pub(crate) fn remembered(ctx: &egui::Context, id: Id) -> Vec<String> {
        let Some(state) = egui::TextEdit::load_state(ctx, id) else { return vec![] };
        let mut undoer = state.undoer();
        let mut out = vec![];
        let mut cur = (egui::text::CCursorRange::default(), "\u{0}".to_string());
        while let Some(prev) = undoer.undo(&cur).cloned() {
            out.push(prev.1.clone());
            cur = prev;
        }
        if undoer.is_in_flux() {
            out.push("<in flux>".into());
        }
        out
    }

    /// Run `draw` for a few frames over a few seconds, with `typed` typed on the second one.
    fn type_into(ctx: &egui::Context, typed: &str, mut draw: impl FnMut(&mut egui::Ui)) {
        let mut t = 0.0;
        for step in 0..8 {
            let events = if step == 1 { vec![egui::Event::Text(typed.into())] } else { vec![] };
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))),
                time: Some(t),
                events,
                focused: true,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| draw(ui));
            out.textures_delta.clear();
            t += 1.5;
        }
    }

    /// The suspicion behind the scrubbing, verified: a plain `TextEdit` keeps what is typed into a password box in
    /// egui's memory, in clear, after the box's own `String` is gone.
    #[test]
    fn egui_keeps_what_is_typed_into_a_password_box_in_its_undo_history() {
        let (ctx, id) = (egui::Context::default(), Id::unique("plain-password-box"));
        let mut text = String::new();
        type_into(&ctx, "hunter22", |ui| {
            ui.memory_mut(|m| m.request_focus(id));
            ui.add(egui::TextEdit::singleline(&mut text).id(id).password(true));
        });
        assert_eq!(text, "hunter22", "the keystrokes reached the box");
        zeroize::Zeroize::zeroize(&mut text);
        let kept = remembered(&ctx, id);
        assert!(kept.iter().any(|t| t == "hunter22"), "{kept:?}");
    }

    #[test]
    fn scrubbing_leaves_nothing_of_the_text_in_egui() {
        let (ctx, id) = (egui::Context::default(), Id::unique("scrubbed-password-box"));
        let mut text = String::new();
        type_into(&ctx, "hunter22", |ui| {
            ui.memory_mut(|m| m.request_focus(id));
            ui.add(egui::TextEdit::singleline(&mut text).id(id).password(true));
            scrub_undo(ui.ctx(), id);
        });
        assert_eq!(text, "hunter22");
        assert!(remembered(&ctx, id).iter().all(|t| t.is_empty()), "{:?}", remembered(&ctx, id));
        forget_edit(&ctx, id);
        assert!(remembered(&ctx, id).is_empty());
    }

    #[test]
    fn a_secret_field_forgets_what_was_typed_into_it() {
        for kind in [Kind::Password, Kind::Key, Kind::Url] {
            let ctx = egui::Context::default();
            let o = Field::new("scrub-test", kind, 200.0, false);
            let id = Id::unique(("leaf-field", o.salt)).with("edit");
            let mut text = String::new();
            type_into(&ctx, "sk-ant-secretsecretsecret", |ui| {
                ui.memory_mut(|m| m.request_focus(id));
                secret_field(ui, &mut text, &o);
            });
            assert!(text.contains("secretsecret"), "{kind:?}: the keystrokes reached the box");
            let kept = remembered(&ctx, id);
            assert!(kept.iter().all(|t| t.is_empty()), "{kind:?}: {kept:?}");
        }
    }
}
