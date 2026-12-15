//! What went wrong in a sync step, and retrying the failures that pass on their own.
//!
//! - Every remote step reports a [`SyncError`] with a kind: a dropped connection or a busy
//!   server (`Offline`) tries again by itself; a refused sign-in, a full server or a missing folder
//!   needs the person, so the app doesn't keep hammering on it (see [`next_try_secs`]).
//! - Passing failures are retried inside the step with exponential backoff and jitter
//!   ([`with_backoff`]); a server's `Retry-After` is honoured (capped).
//! - Clock skew: nothing here trusts this device's clock against another machine's. A
//!   `Retry-After` date is read against the server's own `Date` header, and the difference between
//!   the two clocks is only measured (for the Sync health panel), never used to decide anything.
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::time::Duration;

/// What kind of failure a sync step ran into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ErrKind {
    /// Network down, server busy or rate limits: passes on its own.
    Offline,
    /// The server refused the user name, password or sign-in.
    SignIn,
    /// The shared copy has no room left.
    Full,
    /// Another device was syncing at the same moment.
    Busy,
    /// The shared copy can't be read (damaged, or written by a newer Leaf Notes).
    Damaged,
    /// The settings point somewhere that doesn't work (missing folder, wrong address).
    Setup,
    #[default]
    Other,
}

impl ErrKind {
    /// Goes away by itself: retried soon.
    pub fn passing(self) -> bool {
        matches!(self, ErrKind::Offline | ErrKind::Busy)
    }
}

/// A failed sync step: what kind of failure, and the message for the person.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncError {
    pub kind: ErrKind,
    pub msg: String,
}

impl SyncError {
    pub fn new(kind: ErrKind, msg: impl Into<String>) -> Self {
        Self { kind, msg: msg.into() }
    }
}

impl From<String> for SyncError {
    fn from(msg: String) -> Self {
        Self { kind: ErrKind::Other, msg }
    }
}

impl From<&str> for SyncError {
    fn from(msg: &str) -> Self {
        Self { kind: ErrKind::Other, msg: msg.to_string() }
    }
}

/// The saved state of an earlier round is missing: the person is told, nothing is lost.
impl From<crate::error::SyncError> for SyncError {
    fn from(e: crate::error::SyncError) -> Self {
        Self { kind: ErrKind::Other, msg: e.to_string() }
    }
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

pub(super) type SResult<T> = Result<T, SyncError>;

/// How often and how patiently one step is retried.
#[derive(Clone, Copy, Debug)]
pub(super) struct Backoff {
    /// Tries in all (the first one included).
    pub tries: u32,
    /// The wait before the first retry; it doubles each time.
    pub base: Duration,
    /// The longest single wait (also caps a server's `Retry-After`).
    pub max: Duration,
}

impl Backoff {
    /// `quick`: closing the app, give up sooner.
    pub(super) fn normal(quick: bool) -> Self {
        if cfg!(test) {
            return Self { tries: 4, base: Duration::from_millis(1), max: Duration::from_millis(8) };
        }
        if quick {
            Self { tries: 2, base: Duration::from_millis(250), max: Duration::from_secs(1) }
        } else {
            Self { tries: 5, base: Duration::from_millis(500), max: Duration::from_secs(20) }
        }
    }

    /// The wait before retry number `n` (0: the first retry): `base · 2ⁿ`, capped at `max`, with
    /// "equal jitter" (half fixed, half random) so devices that lost the same server don't all come
    /// back at the same moment, and no wait is ever near zero.
    pub(super) fn delay(&self, n: u32, jitter: f64) -> Duration {
        let capped = self.base.saturating_mul(1u32 << n.min(20)).min(self.max);
        capped / 2 + capped.mul_f64(jitter.clamp(0.0, 1.0) / 2.0)
    }
}

/// The outcome of one try of a step.
pub(super) enum Step<T> {
    Done(T),
    /// Failed for a passing reason; `after`: how long the server asked us to wait.
    Retry(SyncError, Option<Duration>),
    Fail(SyncError),
}

thread_local! {
    /// Retries made on this thread since the last `take_retries` (for the health panel).
    static RETRIES: Cell<u32> = const { Cell::new(0) };
}

pub(super) fn take_retries() -> u32 {
    RETRIES.with(|r| r.replace(0))
}

fn jitter() -> f64 {
    let mut b = [0u8; 8];
    if getrandom::fill(&mut b).is_err() {
        b = crate::model::new_id().to_le_bytes();
    }
    (u64::from_le_bytes(b) >> 11) as f64 / (1u64 << 53) as f64
}

/// Run `f` until it is done, fails for good, or the tries run out (then: its last error).
pub(super) fn with_backoff<T>(policy: &Backoff, what: &str, mut f: impl FnMut() -> Step<T>) -> SResult<T> {
    let mut n = 0;
    loop {
        match f() {
            Step::Done(t) => return Ok(t),
            Step::Fail(e) => return Err(e),
            Step::Retry(e, after) => {
                if n + 1 >= policy.tries {
                    return Err(e);
                }
                let wait = after.map_or_else(|| policy.delay(n, jitter()), |a| a.min(policy.max));
                RETRIES.with(|r| r.set(r.get() + 1));
                crate::diag::event("retry-net", &format!("step={what} try={} wait_ms={} {}", n + 2, wait.as_millis(), e.msg));
                std::thread::sleep(wait);
                n += 1;
            }
        }
    }
}

/// HTTP answers worth another try: timeouts, rate limits, a server that is restarting.
pub(super) fn passing_status(s: u16) -> bool {
    matches!(s, 408 | 425 | 429 | 500 | 502 | 503 | 504)
}

/// Connection failures worth another try (not TLS or address mistakes, those stay wrong).
pub(super) fn passing_transport(e: &ureq::Error) -> bool {
    matches!(e, ureq::Error::Io(_) | ureq::Error::Timeout(_) | ureq::Error::HostNotFound | ureq::Error::ConnectionFailed | ureq::Error::Protocol(_))
}

/// File errors worth another try: a file another program (an antivirus, the sync tool) holds for a moment.
pub(super) fn passing_io(e: &std::io::Error) -> bool {
    use std::io::ErrorKind as K;
    matches!(e.kind(), K::Interrupted | K::TimedOut | K::WouldBlock | K::ResourceBusy)
        // Windows: ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
        || (cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)))
}

/// The kind of a file error that isn't passing.
pub(super) fn io_kind(e: &std::io::Error) -> ErrKind {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::StorageFull | K::QuotaExceeded | K::FileTooLarge => ErrKind::Full,
        K::PermissionDenied | K::ReadOnlyFilesystem | K::NotFound => ErrKind::Setup,
        _ if passing_io(e) => ErrKind::Offline,
        _ => ErrKind::Other,
    }
}

/// Retry a file operation on a shared folder.
pub(super) fn io_retry<T>(policy: &Backoff, what: &str, mut f: impl FnMut() -> std::io::Result<T>) -> Result<T, std::io::Error> {
    let mut last = None;
    let r = with_backoff(policy, what, || match f() {
        Ok(t) => Step::Done(t),
        Err(e) if passing_io(&e) => {
            let msg = e.to_string();
            last = Some(e);
            Step::Retry(SyncError::new(ErrKind::Offline, msg), None)
        }
        Err(e) => {
            let msg = e.to_string();
            last = Some(e);
            Step::Fail(SyncError::new(ErrKind::Other, msg))
        }
    });
    r.map_err(|_| last.take().unwrap_or_else(|| std::io::Error::other("failed")))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Days since 1970-01-01 of a date (proleptic Gregorian, Howard Hinnant's days-from-civil).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// An HTTP date (`Sun, 06 Nov 1994 08:49:37 GMT`) as Unix seconds.
pub(super) fn http_date(s: &str) -> Option<u64> {
    let p: Vec<&str> = s.split_whitespace().collect();
    if p.len() != 6 || !p[5].eq_ignore_ascii_case("GMT") {
        return None;
    }
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let d: i64 = p[1].parse().ok()?;
    let m = MONTHS.iter().position(|x| x.eq_ignore_ascii_case(p[2]))? as i64 + 1;
    let y: i64 = p[3].parse().ok()?;
    let t: Vec<i64> = p[4].split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    if t.len() != 3 || !(1..=31).contains(&d) || !(0..24).contains(&t[0]) || !(0..60).contains(&t[1]) || !(0..=60).contains(&t[2]) {
        return None;
    }
    u64::try_from(days_from_civil(y, m, d) * 86_400 + t[0] * 3600 + t[1] * 60 + t[2]).ok()
}

/// A `Retry-After` header as a wait: seconds, or a date, which is read against the server's own
/// `Date` (when it sent one), so a device whose clock is off neither waits for ever nor hammers.
pub(super) fn retry_after(value: Option<&str>, server_date: Option<&str>) -> Option<Duration> {
    let v = value?.trim();
    if let Ok(s) = v.parse::<u64>() {
        return Some(Duration::from_secs(s));
    }
    let at = http_date(v)?;
    let now = server_date.and_then(http_date).unwrap_or_else(now_secs);
    Some(Duration::from_secs(at.saturating_sub(now)))
}

/// How far the server's clock is ahead of this device's, in seconds (negative: behind).
pub(super) fn skew(server_date: Option<&str>) -> Option<i64> {
    let s = http_date(server_date?)?;
    Some(s as i64 - now_secs() as i64)
}

/// Seconds until the app tries a failed sync again (`fails`: failed rounds in a row, from 1).
/// Passing failures back off from 30 s to 15 min; ones that need the person (sign-in, full
/// server, settings) wait 15 min straight away ("Sync now" still tries at once).
pub fn next_try_secs(fails: u32, kind: ErrKind) -> f64 {
    if !kind.passing() && kind != ErrKind::Other {
        return 900.0;
    }
    (30.0 * f64::from(1u32 << fails.saturating_sub(1).min(5))).min(900.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_with_jitter_and_caps() {
        let b = Backoff { tries: 6, base: Duration::from_millis(100), max: Duration::from_secs(1) };
        assert_eq!(b.delay(0, 0.0), Duration::from_millis(50));
        assert_eq!(b.delay(0, 1.0), Duration::from_millis(100));
        assert_eq!(b.delay(2, 0.0), Duration::from_millis(200));
        assert_eq!(b.delay(2, 1.0), Duration::from_millis(400));
        assert_eq!(b.delay(9, 1.0), Duration::from_secs(1), "capped");
        assert_eq!(b.delay(40, 0.5), Duration::from_millis(750), "no overflow");
        for _ in 0..50 {
            let d = b.delay(1, jitter());
            assert!(d >= Duration::from_millis(100) && d <= Duration::from_millis(200), "{d:?}");
        }
    }

    #[test]
    fn retries_passing_failures_only() {
        let b = Backoff { tries: 4, base: Duration::from_millis(1), max: Duration::from_millis(2) };
        let mut calls = 0;
        let r = with_backoff(&b, "t", || {
            calls += 1;
            if calls < 3 {
                Step::Retry(SyncError::new(ErrKind::Offline, "dropped"), None)
            } else {
                Step::Done(calls)
            }
        });
        assert_eq!(r, Ok(3));
        let mut calls = 0;
        let r: SResult<()> = with_backoff(&b, "t", || {
            calls += 1;
            Step::Retry(SyncError::new(ErrKind::Offline, "down"), Some(Duration::from_secs(3600)))
        });
        assert_eq!((r.unwrap_err().kind, calls), (ErrKind::Offline, 4), "gives up after `tries`; a long Retry-After is capped");
        let mut calls = 0;
        let r: SResult<()> = with_backoff(&b, "t", || {
            calls += 1;
            Step::Fail(SyncError::new(ErrKind::Full, "full"))
        });
        assert_eq!((r.unwrap_err().kind, calls), (ErrKind::Full, 1), "a full server isn't asked again");
    }

    #[test]
    fn http_dates_and_retry_after_use_the_servers_clock() {
        assert_eq!(http_date("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777));
        assert_eq!(http_date("Mon, 14 Dec 2026 21:31:53 GMT"), Some(1_797_283_913));
        assert_eq!(http_date("Tue, 29 Feb 2000 00:00:00 GMT"), Some(951_782_400));
        assert_eq!(http_date("Sunday, 06-Nov-94 08:49:37 GMT"), None);
        assert_eq!(http_date("06 Nov 1994 25:49:37 GMT"), None);
        assert_eq!(retry_after(Some(" 120 "), None), Some(Duration::from_secs(120)));
        // a date 90 s after the server's own "now": 90 s, whatever this device's clock says
        assert_eq!(retry_after(Some("Sun, 06 Nov 1994 08:51:07 GMT"), Some("Sun, 06 Nov 1994 08:49:37 GMT")), Some(Duration::from_secs(90)));
        assert_eq!(retry_after(Some("Sun, 06 Nov 1994 08:40:00 GMT"), Some("Sun, 06 Nov 1994 08:49:37 GMT")), Some(Duration::ZERO));
        assert_eq!(retry_after(Some("soon"), None), None);
        assert_eq!(retry_after(None, None), None);
        let s = skew(Some("Sun, 06 Nov 1994 08:49:37 GMT")).unwrap();
        assert!(s < -900_000_000, "a server far in the past is measured, not trusted: {s}");
    }

    #[test]
    fn app_retry_waits_grow_and_respect_kind() {
        assert_eq!(next_try_secs(1, ErrKind::Offline), 30.0);
        assert_eq!(next_try_secs(2, ErrKind::Offline), 60.0);
        assert_eq!(next_try_secs(4, ErrKind::Busy), 240.0);
        assert_eq!(next_try_secs(30, ErrKind::Offline), 900.0);
        assert_eq!(next_try_secs(1, ErrKind::SignIn), 900.0);
        assert_eq!(next_try_secs(1, ErrKind::Full), 900.0);
        assert_eq!(next_try_secs(1, ErrKind::Other), 30.0);
    }

    #[test]
    fn classifies_file_errors() {
        use std::io::{Error, ErrorKind as K};
        assert!(passing_io(&Error::from(K::Interrupted)) && passing_io(&Error::from(K::ResourceBusy)));
        assert!(!passing_io(&Error::from(K::StorageFull)));
        assert_eq!(io_kind(&Error::from(K::StorageFull)), ErrKind::Full);
        assert_eq!(io_kind(&Error::from(K::QuotaExceeded)), ErrKind::Full);
        assert_eq!(io_kind(&Error::from(K::PermissionDenied)), ErrKind::Setup);
        let b = Backoff { tries: 3, base: Duration::from_millis(1), max: Duration::from_millis(1) };
        let mut n = 0;
        let r = io_retry(&b, "t", || {
            n += 1;
            if n == 1 {
                Err(Error::from(K::Interrupted))
            } else {
                Ok(n)
            }
        });
        assert_eq!(r.unwrap(), 2);
        let r: std::io::Result<()> = io_retry(&b, "t", || Err(Error::from(K::StorageFull)));
        assert_eq!(r.unwrap_err().kind(), K::StorageFull, "the original error comes back");
    }
}
