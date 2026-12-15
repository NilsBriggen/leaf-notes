//! Interface languages. Text is written in English in the code; `tr` swaps in the German or
//! French version from the table in `i18n_table.rs` (English when a text has no translation).
//! Texts with numbers or names in them use `tf!("… {name} …", name = value)`.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

/// (setting value, name shown in the language list)
pub const LANGUAGES: [(&str, &str); 4] = [("", "Same as system"), ("en", "English"), ("de", "Deutsch"), ("fr", "Français")];

/// 0 English, 1 German, 2 French.
static LANG: AtomicU8 = AtomicU8::new(0);

/// Where the system language comes from when the platform can't be asked from plain Rust
/// (Android: through the JNI bridge, which lives in the app crate).
static SYSTEM_LANGUAGE: OnceLock<fn() -> Option<String>> = OnceLock::new();

/// Register the platform's way to name the system language (Android). Only the first call counts.
pub fn set_system_language_source(source: fn() -> Option<String>) {
    let _ = SYSTEM_LANGUAGE.set(source);
}

/// Use the language from the settings ("" = the system's).
pub fn set(code: &str) {
    let code = if code.is_empty() { system() } else { code.to_string() };
    LANG.store(
        match code.get(..2) {
            Some("de") => 1,
            Some("fr") => 2,
            _ => 0,
        },
        Ordering::Relaxed,
    );
}

/// The system's language code ("de", "fr", …), or "en".
fn system() -> String {
    if let Some(source) = SYSTEM_LANGUAGE.get() {
        return source().unwrap_or_default();
    }
    #[cfg(windows)]
    {
        let mut buf = [0u16; 85];
        let n = unsafe { windows_sys::Win32::Globalization::GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if n > 1 {
            return String::from_utf16_lossy(&buf[..(n - 1) as usize]).to_lowercase();
        }
    }
    #[allow(unreachable_code)]
    // "C", "C.UTF-8" and "POSIX" say nothing about the language: look further
    ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.is_empty() && v != "C" && !v.starts_with("C.") && v != "POSIX")
        .unwrap_or_default()
        .to_lowercase()
}

/// The interface language in use: "en", "de" or "fr".
pub fn code() -> &'static str {
    ["en", "de", "fr"][LANG.load(Ordering::Relaxed) as usize]
}

/// Added to AI instructions so answers come back in the interface language.
pub fn reply_hint() -> &'static str {
    match code() {
        "de" => " Write your reply in German.",
        "fr" => " Write your reply in French.",
        _ => "",
    }
}

fn table() -> &'static HashMap<&'static str, [&'static str; 2]> {
    static T: OnceLock<HashMap<&'static str, [&'static str; 2]>> = OnceLock::new();
    T.get_or_init(|| crate::i18n_table::TABLE.iter().map(|(en, de, fr)| (*en, [*de, *fr])).collect())
}

/// The text in the chosen language.
pub fn tr(en: &str) -> &str {
    match LANG.load(Ordering::Relaxed) {
        0 => en,
        l => table().get(en).map_or(en, |t| t[l as usize - 1]),
    }
}

/// Put values into a translated template: `{name}` becomes the value given for `name`.
pub fn fill(template: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    // one pass over the template: a value that itself contains "{name}" (a page title) stays as it is
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(a) = rest.find('{') {
        out += &rest[..a];
        let after = &rest[a + 1..];
        match after.find('}').and_then(|z| args.iter().find(|(k, _)| *k == &after[..z]).map(|(_, v)| (z, v))) {
            Some((z, v)) => {
                out += &v.to_string();
                rest = &after[z + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out + rest
}

/// Whether `en` is a key of the translation table (for the app crate's tests of texts chosen in code).
pub fn has_key(en: &str) -> bool {
    crate::i18n_table::TABLE.iter().any(|t| t.0 == en)
}

/// `format!` for interface text: `tf!("{n} cards", n = count)` is translated first, then filled in.
#[macro_export]
macro_rules! tf {
    ($t:literal $(, $k:ident = $v:expr)* $(,)?) => { $crate::i18n::fill($crate::i18n::tr($t), &[$((stringify!($k), &$v as &dyn std::fmt::Display)),*]) };
}

/// Tests that switch the (global) interface language take turns (also the app crate's tests).
pub static LANG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `tf!` with a leading icon: `tfi!(icons::PLAY, "Study{x}", x = n)`.
#[macro_export]
macro_rules! tfi {
    ($i:expr, $t:literal $(, $k:ident = $v:expr)* $(,)?) => { format!("{}  {}", $i, $crate::tf!($t $(, $k = $v)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_and_fills() {
        let _turn = LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set("de");
        assert_eq!(tr("Settings"), "Einstellungen");
        assert_eq!(tr("no such text"), "no such text");
        assert_eq!(crate::tf!("Review due ({due_all})", due_all = 3), "Fällige wiederholen (3)");
        set("en");
        assert_eq!(crate::tf!("Review due ({due_all})", due_all = 3), "Review due (3)");
        assert_eq!(fill("{a} and {b}", &[("a", &"{b}"), ("b", &2)]), "{b} and 2", "a filled-in value isn't filled again");
        // every translation keeps the {placeholders} of its English text
        let ph = |s: &str| {
            let mut v: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split_once('}').map(|x| x.0.to_string())).collect();
            v.sort();
            v
        };
        for (en, de, fr) in crate::i18n_table::TABLE {
            assert!(ph(en) == ph(de) && ph(en) == ph(fr), "placeholders differ: {en}");
        }
    }

    /// The table itself is sound: no English text twice (the last would silently win), no blank German or
    /// French, no sentence left in English, and no space or full stop lost or gained in translation.
    #[test]
    fn the_translation_table_is_complete() {
        let mut seen = std::collections::HashSet::new();
        let mut problems = vec![];
        for (en, de, fr) in crate::i18n_table::TABLE {
            if en.trim().is_empty() {
                problems.push("an empty English key".to_string());
            }
            if !seen.insert(*en) {
                problems.push(format!("listed twice: {en}"));
            }
            for (lang, text) in [("de", de), ("fr", fr)] {
                if text.trim().is_empty() {
                    problems.push(format!("{lang} is blank: {en}"));
                    continue;
                }
                // short words are often the same in two languages ("Menu", "Page"); a sentence is not
                if text == en && en.split_whitespace().count() >= 4 {
                    problems.push(format!("{lang} is still English: {en}"));
                }
                if en.starts_with(char::is_whitespace) != text.starts_with(char::is_whitespace) {
                    problems.push(format!("{lang} leading space differs: {en}"));
                }
                if en.ends_with(' ') != text.ends_with(' ') {
                    problems.push(format!("{lang} trailing space differs: {en}"));
                }
                if text.chars().any(|c| ('\u{f0000}'..='\u{ffffd}').contains(&c)) != en.chars().any(|c| ('\u{f0000}'..='\u{ffffd}').contains(&c)) {
                    problems.push(format!("{lang} gained or lost an icon: {en}"));
                }
            }
        }
        problems.sort();
        assert!(problems.is_empty(), "fix these in i18n_table.rs:\n{}", problems.join("\n"));
    }

    /// The literal up to its closing quote (skipping escaped quotes), unescaped as Rust would; it must be a
    /// key of the table when it has words in it.
    fn check(rest: &str, keys: &std::collections::HashSet<&str>, name: &str, missing: &mut Vec<String>) {
        let mut lit = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => match chars.next() {
                    Some('n') => lit.push('\n'),
                    Some('t') => lit.push('\t'),
                    Some(x) => lit.push(x),
                    None => {}
                },
                c => lit.push(c),
            }
        }
        let words = lit.split('{').map(|p| p.split_once('}').map_or(p, |x| x.1)).collect::<String>();
        if words.chars().any(char::is_alphabetic) && !keys.contains(lit.as_str()) {
            missing.push(format!("{name}: {lit}"));
        }
    }

    /// Every interface text written as tr("…"), tf!("…"), .say("…") or .tip("…") has a German and
    /// a French version (new texts were easy to forget).
    #[test]
    fn every_interface_text_is_translated() {
        let keys: std::collections::HashSet<&str> = crate::i18n_table::TABLE.iter().map(|t| t.0).collect();
        // the core crate and the app crate that sits next to it
        let dirs = [concat!(env!("CARGO_MANIFEST_DIR"), "/src"), concat!(env!("CARGO_MANIFEST_DIR"), "/../../src")];
        let mut missing = vec![];
        fn collect_rs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    collect_rs(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let mut files = vec![];
        for dir in dirs {
            collect_rs(std::path::Path::new(dir), &mut files);
        }
        for path in files {
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
            if name.starts_with("i18n") {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            // rustfmt may put the text on the line after the opening bracket: look past the whitespace
            for start in ["tr(", "tf!(", ".say(", ".tip(", ".warn("] {
                for (at, _) in src.match_indices(start) {
                    // "tr(" on its own, not the end of push_str( or similar
                    if src[..at].chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                        continue;
                    }
                    let Some(rest) = src[at + start.len()..].trim_start().strip_prefix('"') else {
                        continue;
                    };
                    check(rest, &keys, &name, &mut missing);
                }
            }
            // `ti(icons::X, "text")` and `tfi!(icons::X, "text")`: the text follows the icon
            for start in ["ti(", "tfi!("] {
                for (at, _) in src.match_indices(start) {
                    if src[..at].chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                        continue;
                    }
                    let rest = &src[at + start.len()..];
                    let line = rest.split('\n').next().unwrap_or("");
                    if let Some(q) = line.find(", \"") {
                        check(&line[q + 3..], &keys, &name, &mut missing);
                    }
                }
            }
        }
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "add these to i18n_table.rs:\n{}", missing.join("\n"));
    }
}
