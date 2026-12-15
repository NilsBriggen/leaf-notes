//! Sync diagnostics: a small rotating log of what each sync round did, for "why didn't my notes
//! sync?" questions, and a report that can be exported and sent along.
//!
//! Nothing secret goes in: entries are counts, timings, provider kinds and error messages, and every
//! line is redacted twice (when written, and again when exported): the WebDAV password and user, the
//! Google sign-in and account, the folder and server address, e-mail addresses, anything after
//! `Bearer`/`Basic`, `token=`-style values, quoted text (which could quote a note) and long
//! token-like strings all become placeholders. Note titles and text are never logged.
//!
//! The log lives in `<data folder>/logs/sync.log`, at most `MAX_BYTES` per file with two older files
//! kept (`sync.log.1`, `sync.log.2`).
use crate::sync::{SyncSettings, Via};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_BYTES: u64 = 128 * 1024;
const KEEP: usize = 2;

/// Serializes writes (several sync rounds never interleave half lines or race a rotation).
static WRITE: Mutex<()> = Mutex::new(());

pub fn log_path(home: &Path) -> PathBuf {
    home.join("logs").join("sync.log")
}

fn rotated(home: &Path, n: usize) -> PathBuf {
    home.join("logs").join(format!("sync.log.{n}"))
}

/// The things to scrub from every line, with what they become.
fn secrets(s: &SyncSettings, home: &Path) -> Vec<(String, &'static str)> {
    let mut v: Vec<(String, &'static str)> = vec![
        (s.password.clone(), "<password>"),
        (s.google_token.clone(), "<sign-in>"),
        (s.google_email.clone(), "<account>"),
        (s.url.trim().trim_end_matches('/').to_string(), "<server>"),
        (s.folder.trim().trim_end_matches(['/', '\\']).to_string(), "<sync folder>"),
        (s.user.trim().to_string(), "<user>"),
        (home.display().to_string(), "<data folder>"),
    ];
    // the WebDAV sign-in as it travels in an `Authorization: Basic` header, should an error ever echo it
    if !s.user.trim().is_empty() && !s.password.is_empty() {
        use base64::Engine;
        let basic = base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", s.user.trim(), s.password));
        v.push((basic.trim_end_matches('=').to_string(), "<redacted>"));
    }
    if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        v.push((PathBuf::from(h).display().to_string(), "~"));
    }
    // longest first, so a folder inside the home folder becomes "<sync folder>", not "~/…"
    v.retain(|(s, _)| s.chars().count() >= 3);
    v.sort_by_key(|(s, _)| std::cmp::Reverse(s.len()));
    v
}

const SENSITIVE_KEYS: &[&str] = &[
    "token",
    "access_token",
    "refresh_token",
    "id_token",
    "password",
    "passwd",
    "pass",
    "secret",
    "client_secret",
    "code",
    "key",
    "apikey",
    "api_key",
    "auth",
    "authorization",
    "state",
    "code_verifier",
];

/// Token-like: long, and a mix of upper case, lower case and digits (sign-ins, API keys, JWTs),
/// unlike file names and ids (digits and lower-case hex).
fn token_like(w: &str) -> bool {
    let core = w.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    core.len() >= 20
        && core.chars().all(|c| c.is_ascii_alphanumeric() || "-_./+=~".contains(c))
        && core.chars().any(|c| c.is_ascii_uppercase())
        && core.chars().any(|c| c.is_ascii_lowercase())
        && core.chars().any(|c| c.is_ascii_digit())
}

/// `key=value` / `key:value` with a sensitive key: the value goes.
fn sensitive_pair(w: &str) -> Option<String> {
    for sep in ['=', ':'] {
        if let Some((k, v)) = w.split_once(sep) {
            if !v.is_empty() && sensitive_key(k) {
                return Some(format!("{k}{sep}<redacted>"));
            }
        }
    }
    None
}

fn sensitive_key(k: &str) -> bool {
    let key = k.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_').to_ascii_lowercase();
    SENSITIVE_KEYS.contains(&key.as_str())
}

fn redact_word(w: &str, prev: &str) -> String {
    let lower = w.to_ascii_lowercase();
    // the word after "Bearer" / "Basic"
    if matches!(prev.to_ascii_lowercase().trim_end_matches(':'), "bearer" | "basic") && !w.is_empty() {
        return "<redacted>".into();
    }
    // the value after a sensitive key written with a space: `token: abc`, `password = abc` (see `redact`)
    if !w.is_empty() {
        let p = prev.trim_end();
        if let Some(k) = p.strip_suffix(':').or_else(|| p.strip_suffix('=')) {
            if sensitive_key(k) {
                return "<redacted>".into();
            }
        }
    }
    // addresses: scheme and host stay, everything after them (paths with user names, queries) goes
    for scheme in ["https://", "http://"] {
        if let Some(i) = lower.find(scheme) {
            let rest = &w[i + scheme.len()..];
            let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
            let host = auth.rsplit('@').next().unwrap_or("");
            let more = rest.len() > auth.len();
            return format!("{}{scheme}{host}{}", &w[..i], if more { "/…" } else { "" });
        }
    }
    // e-mail addresses
    if let Some(at) = w.find('@') {
        let (a, b) = (&w[..at], &w[at + 1..]);
        if !a.is_empty() && b.contains('.') && !b.starts_with('.') {
            return "<email>".into();
        }
    }
    // a query or form string outside an address: `grant_type=refresh&refresh_token=…` — every pair
    if w.contains('=') && w.contains(['&', ';']) {
        return w
            .split_inclusive(['&', ';'])
            .map(|part| {
                let (body, end) = part.split_at(part.trim_end_matches(['&', ';']).len());
                let body = sensitive_pair(body).unwrap_or_else(|| if token_like(body) { "<redacted>".into() } else { body.to_string() });
                body + end
            })
            .collect();
    }
    // key=value and key:value with a sensitive key
    if let Some(r) = sensitive_pair(w) {
        return r;
    }
    if token_like(w) {
        return "<redacted>".into();
    }
    w.to_string()
}

/// Remove quoted text ("…" and “…”): an error message may quote what it couldn't read.
fn unquote(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut inside: Option<char> = None;
    for c in s.chars() {
        match inside {
            Some(close) if c == close => {
                out.push('…');
                out.push(c);
                inside = None;
            }
            Some(_) => {}
            None => {
                out.push(c);
                match c {
                    '"' => inside = Some('"'),
                    '“' => inside = Some('”'),
                    '«' => inside = Some('»'),
                    '„' => inside = Some('“'),
                    // serde quotes values it can't use in backticks: "unknown variant `…`"
                    '`' => inside = Some('`'),
                    _ => {}
                }
            }
        }
    }
    if inside.is_some() {
        out.push('…');
    }
    out
}

/// A line with secrets, addresses, quoted text and token-like strings replaced.
pub fn redact(line: &str, secrets: &[(String, &'static str)]) -> String {
    let mut s = line.replace(['\r', '\n', '\t'], " ");
    for (secret, label) in secrets {
        if !secret.is_empty() {
            s = s.replace(secret.as_str(), label);
        }
    }
    let s = unquote(&s);
    let mut out = String::with_capacity(s.len());
    let mut prev = String::new();
    for (i, w) in s.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let r = redact_word(w, &prev);
        out.push_str(&r);
        if !w.is_empty() {
            // a lone `=` / `:` joins the word before it, so `password = abc` reads like `password= abc`
            prev = if (w == "=" || w == ":") && !prev.is_empty() { format!("{prev}{w}") } else { w.to_string() };
        }
    }
    out
}

/// `2026-12-14T21:03:05Z` for a Unix time (UTC, no time zone data needed).
fn utc(secs: u64) -> String {
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Append lines to the log, rotating it when it gets too big.
fn append(home: &Path, lines: &[String]) {
    use std::io::Write;
    if lines.is_empty() {
        return;
    }
    let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let path = log_path(home);
    if let Some(dir) = path.parent() {
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::remove_file(rotated(home, KEEP));
        for n in (1..KEEP).rev() {
            let _ = std::fs::rename(rotated(home, n), rotated(home, n + 1));
        }
        let _ = std::fs::rename(&path, rotated(home, 1));
    }
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    if let Ok(mut f) = o.open(&path) {
        let _ = f.write_all(lines.concat().as_bytes());
    }
}

struct Round {
    home: PathBuf,
    id: String,
    secrets: Vec<(String, &'static str)>,
    lines: Vec<String>,
}

thread_local! {
    /// The sync round running on this thread: events from deep inside it (the folder lease) land here.
    static ROUND: RefCell<Option<Round>> = const { RefCell::new(None) };
}

/// Logs one sync round: events recorded on this thread until it's dropped are written then.
pub struct RoundLog {
    _private: (),
}

/// Start logging a sync round for the data folder `home`.
pub fn begin(home: &Path, s: &SyncSettings) -> RoundLog {
    let id = format!("{:04x}", crate::model::new_id() & 0xffff);
    ROUND.with(|r| *r.borrow_mut() = Some(Round { home: home.to_path_buf(), id, secrets: secrets(s, home), lines: vec![] }));
    RoundLog { _private: () }
}

impl Drop for RoundLog {
    fn drop(&mut self) {
        if let Some(r) = ROUND.with(|r| r.borrow_mut().take()) {
            append(&r.home, &r.lines);
        }
    }
}

/// Record an event of the sync round running on this thread (none: nothing is recorded).
/// `detail` is redacted before it is kept.
pub fn event(kind: &str, detail: &str) {
    ROUND.with(|r| {
        if let Some(r) = r.borrow_mut().as_mut() {
            let line = redact(&format!("{} round={} {kind} {detail}", utc(now_secs()), r.id), &r.secrets);
            r.lines.push(line.trim_end().to_string() + "\n");
        }
    });
}

pub fn via_name(v: Via) -> &'static str {
    match v {
        Via::Off => "off",
        Via::Folder => "folder",
        Via::WebDav => "webdav",
        Via::Google => "google-drive",
    }
}

/// The log, oldest line first (all kept files).
fn lines(home: &Path) -> Vec<String> {
    let mut files: Vec<PathBuf> = (1..=KEEP).rev().map(|n| rotated(home, n)).collect();
    files.push(log_path(home));
    files.iter().filter_map(|p| std::fs::read_to_string(p).ok()).flat_map(|t| t.lines().map(String::from).collect::<Vec<_>>()).collect()
}

/// The last `n` log lines (for showing in Settings).
pub fn recent(home: &Path, n: usize) -> Vec<String> {
    let all = lines(home);
    all[all.len().saturating_sub(n)..].to_vec()
}

/// A report to send along with a question: app and system, how sync is set up (never where or as
/// whom), and the log, all redacted once more.
pub fn report(home: &Path, s: &SyncSettings) -> String {
    let sec = secrets(s, home);
    let configured = |x: &str| if x.trim().is_empty() { "no" } else { "yes" };
    let mut out = String::new();
    out.push_str("Leaf Notes sync report\n");
    out.push_str(&format!("Created: {}\n", utc(now_secs())));
    out.push_str(&format!("Version: {} ({} {})\n", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH));
    out.push_str(&format!("Sync through: {} (switched on: {})\n", via_name(s.via), if s.on() { "yes" } else { "no" }));
    match s.via {
        Via::Folder => out.push_str(&format!("Folder set: {}\n", configured(&s.folder))),
        Via::WebDav => out.push_str(&format!(
            "Server set: {}, https: {}, user set: {}, password set: {}, plain http on the local network allowed: {}\n",
            configured(&s.url),
            if s.url.trim().starts_with("https://") { "yes" } else { "no" },
            configured(&s.user),
            configured(&s.password),
            if s.allow_lan_http { "yes" } else { "no" }
        )),
        Via::Google => out.push_str(&format!("Signed in: {}\n", configured(&s.google_token))),
        Via::Off => {}
    }
    out.push_str(&format!(
        "Recordings kept on this device above: {}\n",
        if s.max_recording_mb == 0 { "no limit".to_string() } else { format!("{} MB", s.max_recording_mb) }
    ));
    out.push_str("Passwords, sign-ins, addresses and note text are not in this report.\n\n--- sync health ---\n");
    for l in crate::sync::health_summary(home).lines() {
        out.push_str(&redact(l, &sec));
        out.push('\n');
    }
    out.push_str("\n--- sync log (oldest first) ---\n");
    let log = lines(home);
    if log.is_empty() {
        out.push_str("(empty)\n");
    }
    for l in log {
        out.push_str(&redact(&l, &sec));
        out.push('\n');
    }
    out
}

/// Remove the log.
pub fn clear(home: &Path) {
    let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::remove_file(log_path(home));
    for n in 1..=KEEP {
        let _ = std::fs::remove_file(rotated(home, n));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> SyncSettings {
        SyncSettings {
            via: Via::WebDav,
            url: "https://cloud.example.org/remote.php/dav/files/nils/".into(),
            user: "nils.briggen".into(),
            password: "Hunter2-very-secret".into(),
            google_token: "1//0gLx9AbCdEfGhIjKlMnOpQrStUv".into(),
            google_email: "nils@example.com".into(),
            ..Default::default()
        }
    }

    #[test]
    fn redacts_secrets_addresses_and_quotes() {
        let home = std::env::temp_dir().join(format!("ln-diag-{}", crate::model::new_id()));
        let sec = secrets(&settings(), &home);
        let cases = [
            "Couldn't reach https://cloud.example.org/remote.php/dav/files/nils/LeafNotes/library.json: timeout",
            "auth Basic bmlsczpIdW50ZXIy and Bearer ya29.A0ARrdaM-abc123XYZ",
            "password=Hunter2-very-secret token=abc user nils.briggen",
            "signed in as nils@example.com, other: someone@mail.ch",
            "The synced notes couldn't be read (invalid type: string \"My secret diary entry\", expected u64)",
            "pasted “Dear diary” here",
            "sign-in 1//0gLx9AbCdEfGhIjKlMnOpQrStUv expired; key sk-ant-api03-AbCdEf123456GhIjKl",
            "http://user:pw@192.168.1.5:8080/dav?x=1",
            "refresh failed at https://oauth2.googleapis.com/token?code=4/0AbCd&state=xyz",
        ];
        let joined = cases.iter().map(|c| redact(c, &sec)).collect::<Vec<_>>().join("\n");
        for bad in [
            "Hunter2",
            "nils.briggen",
            "remote.php",
            "nils@",
            "someone@",
            "bmlsczpIdW50ZXIy",
            "ya29",
            "secret diary",
            "Dear diary",
            "1//0gLx9",
            "sk-ant",
            "user:pw",
            "files/nils",
            "x=1",
            "4/0AbCd",
        ] {
            assert!(!joined.contains(bad), "{bad} leaked:\n{joined}");
        }
        for kept in ["<server>/LeafNotes", "https://oauth2.googleapis.com/…", "timeout", "192.168.1.5:8080", "expected u64", "<email>", "token=<redacted>"] {
            assert!(joined.contains(kept), "{kept} missing:\n{joined}");
        }
        // file names, ids and counts stay readable
        let plain = redact("file-failed name=1765432109876543_e00112233aabbccdd.png up=3 down=0 ms=120", &sec);
        assert_eq!(plain, "file-failed name=1765432109876543_e00112233aabbccdd.png up=3 down=0 ms=120");
    }

    #[test]
    fn redacts_form_strings_spaced_pairs_backticks_and_basic_credentials() {
        // found in the 0.7 audit: each of these reached the log in 0.5.0
        let home = std::env::temp_dir().join(format!("ln-diag-f-{}", crate::model::new_id()));
        let sec = secrets(&settings(), &home);
        use base64::Engine;
        let basic = base64::engine::general_purpose::STANDARD.encode("nils.briggen:Hunter2-very-secret");
        let cases = [
            // a form body or bare query string: only the first pair's key used to be looked at
            "refresh failed: grant_type=refresh_token&refresh_token=1//0gLx9rt&client_secret=GOCSPX-abc;code=4/0AbCd",
            // key and value as separate words
            "server said token: s3cr3tv4lue and password = hunter99 and Authorization: Basic Zm9vOmJhcg==",
            // serde quotes data it can't use in backticks
            "unknown variant `my private diary`, expected one of `Text`, `Math`",
            // the WebDAV sign-in as it would travel in the header, without the word `Basic` in front
            // (belt and braces: most such strings were already caught as token-like)
            &format!("echoed header value {basic}"),
        ];
        let joined = cases.iter().map(|c| redact(c, &sec)).collect::<Vec<_>>().join("\n");
        for bad in ["1//0gLx9rt", "GOCSPX-abc", "4/0AbCd", "s3cr3tv4lue", "hunter99", "Zm9vOmJhcg", "my private diary", &basic[..20]] {
            assert!(!joined.contains(bad), "{bad} leaked:\n{joined}");
        }
        for kept in [
            "grant_type=refresh_token&refresh_token=<redacted>&client_secret=<redacted>;code=<redacted>",
            "token: <redacted>",
            "password = <redacted>",
            "unknown variant",
        ] {
            assert!(joined.contains(kept), "{kept} missing:\n{joined}");
        }
        // harmless pairs and counts are left alone
        assert_eq!(redact("retry attempt=2 reason=shared-copy-changed&x=1 status: 503", &sec), "retry attempt=2 reason=shared-copy-changed&x=1 status: 503");
    }

    #[test]
    fn rounds_rotate_and_export() {
        let home = std::env::temp_dir().join(format!("ln-diag-r-{}", crate::model::new_id()));
        let s = settings();
        {
            let _r = begin(&home, &s);
            event("start", "via=webdav");
            event("error", "The sync server refused nils.briggen / Hunter2-very-secret at https://cloud.example.org/remote.php/x");
        }
        event("outside", "no round: dropped");
        let text = std::fs::read_to_string(log_path(&home)).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(!text.contains("Hunter2") && !text.contains("nils.briggen") && !text.contains("outside"));
        // grow past the limit: older files rotate, at most KEEP + 1 files, newest last in the report
        let big: Vec<String> = (0..3000).map(|i| format!("line {i} padding padding padding padding\n")).collect();
        for _ in 0..4 {
            append(&home, &big);
        }
        {
            let _r = begin(&home, &s);
            event("done", "up=1");
        }
        assert!(rotated(&home, 1).exists() && rotated(&home, 2).exists() && !rotated(&home, 3).exists());
        let total: u64 = std::fs::read_dir(home.join("logs")).unwrap().flatten().map(|e| e.metadata().unwrap().len()).sum();
        assert!(total < (KEEP as u64 + 1) * (MAX_BYTES + 200_000));
        let rep = report(&home, &s);
        assert!(rep.trim_end().ends_with("done up=1"), "newest last");
        for bad in ["Hunter2", "nils.briggen", "cloud.example.org/remote", "nils@example.com", "1//0gLx9"] {
            assert!(!rep.contains(bad), "{bad} in report");
        }
        assert!(rep.contains("Sync through: webdav") && rep.contains("password set: yes"));
        assert_eq!(recent(&home, 1).len(), 1);
        clear(&home);
        assert!(lines(&home).is_empty());
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn utc_dates() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(1_797_283_913), "2026-12-14T21:31:53Z");
        assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
    }
}
