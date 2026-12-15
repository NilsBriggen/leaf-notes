//! A lease on the shared folder, so two devices never write `library.json` at the same moment.
//!
//! It replaces a `create_new` lockfile that was judged stale by its modification time: on a
//! folder that Dropbox, Syncthing or an SMB share keeps in sync, that time comes from another
//! machine's clock (or the sync tool's), so clock skew made a live lock look stale (two writers)
//! or a dead one look fresh (nobody could sync).
//!
//! The lease never compares clocks across machines:
//! - `LeafNotes/.sync.lease` holds `{device, token, beat, ttl_ms}`, written atomically (temporary
//!   file + rename, atomic on local disks and SMB).
//! - Taking it: write our own lease, wait a moment (`settle`), read it back. Only if our token is
//!   still there do we hold it; a device that wrote at the same time and lost backs off.
//! - Holding it: a heartbeat thread rewrites the lease with `beat + 1` every `ttl / 3`.
//! - Waiting: another device's lease counts as abandoned only after *this* device has watched it
//!   stay exactly the same (token and beat) for its whole `ttl`, measured with this device's own
//!   monotonic clock. Observations last for the app's lifetime, so a crashed holder is taken over
//!   by a later sync round even when each round only waits a few seconds.
//! - Our own leftover (same device id, e.g. after a crash) is taken over at once: one device runs
//!   one Leaf Notes on its data folder.
//! - Before `library.json` is written the lease is checked again (`still_held`); the write itself is
//!   a compare-and-swap on the version this round read, so even a lease that a slow sync tool
//!   delivered late can't make two devices overwrite each other.
use crate::storage::write_atomic;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) const LEASE_FILE: &str = ".sync.lease";
const DEVICE_FILE: &str = "device-id";

#[derive(Clone, Copy, Debug)]
pub(super) struct LeaseConfig {
    /// How long a lease stays valid without a heartbeat.
    pub ttl: Duration,
    /// How often the holder renews it.
    pub beat: Duration,
    /// How long to wait after writing our lease before reading it back.
    pub settle: Duration,
    /// How often to look again while another device holds it.
    pub poll: Duration,
    /// How long one attempt waits for the lease before giving up for this round.
    pub wait: Duration,
}

impl LeaseConfig {
    /// `quick`: closing the app, wait less.
    pub(super) fn normal(quick: bool) -> Self {
        if cfg!(test) {
            return Self::fast();
        }
        Self {
            ttl: Duration::from_secs(30),
            beat: Duration::from_secs(10),
            settle: Duration::from_millis(300),
            poll: Duration::from_millis(150),
            wait: Duration::from_secs(if quick { 2 } else { 8 }),
        }
    }

    /// Short timings for tests.
    pub(super) fn fast() -> Self {
        Self {
            ttl: Duration::from_millis(600),
            beat: Duration::from_millis(150),
            settle: Duration::from_millis(30),
            poll: Duration::from_millis(5),
            wait: Duration::from_secs(5),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct LeaseFile {
    device: String,
    token: String,
    beat: u64,
    ttl_ms: u64,
}

fn read_lease(path: &Path) -> Option<LeaseFile> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn write_lease(path: &Path, l: &LeaseFile) -> std::io::Result<()> {
    write_atomic(path, &serde_json::to_vec(l).map_err(std::io::Error::other)?)
}

/// Write `l` to a temporary file next to `path`, flushed to disk, ready to be renamed into place.
/// Staging it before looking at the current lease keeps the gap between "it's free" and "it's
/// mine" down to one rename.
fn stage(path: &Path, l: &LeaseFile) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let tmp = path.with_file_name(format!("{LEASE_FILE}.{}.tmp", crate::model::new_id()));
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(&serde_json::to_vec(l).map_err(std::io::Error::other)?)?;
    f.sync_all()?;
    Ok(tmp)
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    if getrandom::fill(&mut b).is_err() {
        // never fails in practice; ids then still differ per call
        b = crate::model::new_id().to_le_bytes().to_vec();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// This device's id, made once and kept in its data folder.
pub(crate) fn device_id(home: &Path) -> String {
    let path = home.join(DEVICE_FILE);
    if let Some(id) = std::fs::read_to_string(&path).ok().map(|s| s.trim().to_string()).filter(|s| s.len() >= 8 && s.chars().all(|c| c.is_ascii_hexdigit())) {
        return id;
    }
    let id = random_hex(8);
    let _ = write_atomic(&path, id.as_bytes());
    id
}

/// Another device's lease as last seen here: `(token, beat)` and since when (monotonic).
type Sighting = (String, u64, Instant);

/// What this device has seen of other devices' leases, per lease file.
static SEEN: Mutex<Option<HashMap<PathBuf, Sighting>>> = Mutex::new(None);

/// True once `l` has stayed exactly the same for its whole ttl, as watched from here.
fn abandoned(path: &Path, l: &LeaseFile) -> bool {
    let ttl = Duration::from_millis(l.ttl_ms.clamp(100, 600_000));
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(HashMap::new);
    match seen.get(path) {
        Some((t, b, since)) if *t == l.token && *b == l.beat => since.elapsed() >= ttl,
        _ => {
            seen.insert(path.to_path_buf(), (l.token.clone(), l.beat, Instant::now()));
            false
        }
    }
}

fn forget_seen(path: &Path) {
    if let Some(m) = SEEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        m.remove(path);
    }
}

/// Why the lease couldn't be had this round.
#[derive(Debug, PartialEq)]
pub(super) enum LeaseError {
    /// Another device holds it (its id).
    Busy(String),
    /// The folder can't be written.
    Io(String),
}

/// A held lease: renewed in the background until dropped, then removed.
pub(super) struct Lease {
    path: PathBuf,
    token: String,
    lost: Arc<AtomicBool>,
    stop: Option<Sender<()>>,
    heart: Option<std::thread::JoinHandle<()>>,
    /// How long taking it took (for the diagnostics log).
    pub waited: Duration,
    /// Whether an abandoned lease of another device was taken over.
    pub took_over: Option<String>,
}

impl Lease {
    /// Take the lease on `dir` for `device`.
    pub(super) fn acquire(dir: &Path, device: &str, cfg: &LeaseConfig) -> Result<Lease, LeaseError> {
        let path = dir.join(LEASE_FILE);
        let start = Instant::now();
        let mine = LeaseFile { device: device.to_string(), token: random_hex(12), beat: 0, ttl_ms: cfg.ttl.as_millis() as u64 };
        let mut staged: Option<PathBuf> = None;
        let result = loop {
            if staged.is_none() {
                match stage(&path, &mine) {
                    Ok(t) => staged = Some(t),
                    Err(e) => break Err(LeaseError::Io(e.to_string())),
                }
            }
            let mut took_over = None;
            let free = match read_lease(&path) {
                None => true,
                Some(l) if l.device == device => true,
                Some(l) => {
                    let gone = abandoned(&path, &l);
                    if gone {
                        took_over = Some(l.device.clone());
                    }
                    gone
                }
            };
            if free {
                let Some(tmp) = staged.take() else {
                    break Err(LeaseError::Io("the lease file wasn't staged".into()));
                };
                if let Err(e) = std::fs::rename(&tmp, &path) {
                    let _ = std::fs::remove_file(&tmp);
                    break Err(LeaseError::Io(e.to_string()));
                }
                #[cfg(unix)]
                if let Ok(d) = std::fs::File::open(dir) {
                    let _ = d.sync_all();
                }
                std::thread::sleep(cfg.settle);
                if read_lease(&path).is_some_and(|l| l.token == mine.token) {
                    forget_seen(&path);
                    break Ok(Lease::hold(path.clone(), mine.clone(), cfg, start.elapsed(), took_over));
                }
                // another device wrote at the same moment and won: its lease is fresh, watch it
            }
            if start.elapsed() >= cfg.wait {
                break Err(LeaseError::Busy(read_lease(&path).map(|l| l.device).unwrap_or_default()));
            }
            std::thread::sleep(cfg.poll);
        };
        if let Some(t) = staged {
            let _ = std::fs::remove_file(t);
        }
        result
    }

    fn hold(path: PathBuf, mine: LeaseFile, cfg: &LeaseConfig, waited: Duration, took_over: Option<String>) -> Lease {
        let lost = Arc::new(AtomicBool::new(false));
        let (stop, rx) = channel::<()>();
        let (p, lost2, beat) = (path.clone(), lost.clone(), cfg.beat);
        let mut cur = mine.clone();
        // a loop that lives as long as the hold: a service thread, not a pool job (it would pin a worker)
        let heart = crate::jobs::spawn_service("lease-heartbeat", move || loop {
            match rx.recv_timeout(beat) {
                Err(RecvTimeoutError::Timeout) => {}
                _ => return,
            }
            match read_lease(&p) {
                Some(l) if l.token == cur.token => {
                    cur.beat += 1;
                    if write_lease(&p, &cur).is_err() {
                        lost2.store(true, Ordering::Release);
                    }
                }
                _ => {
                    lost2.store(true, Ordering::Release);
                    return;
                }
            }
        });
        // without its heartbeat the lease would run out under us: report it as lost, don't pretend
        let heart = match heart {
            Ok(h) => Some(h),
            Err(_) => {
                lost.store(true, Ordering::Release);
                None
            }
        };
        Lease { path, token: mine.token, lost, stop: Some(stop), heart, waited, took_over }
    }

    /// Still ours: nobody took it over and the heartbeat kept it alive.
    pub(super) fn still_held(&self) -> bool {
        !self.lost.load(Ordering::Acquire) && read_lease(&self.path).is_some_and(|l| l.token == self.token)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(h) = self.heart.take() {
            let _ = h.join();
        }
        if read_lease(&self.path).is_some_and(|l| l.token == self.token) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ln-lease-{tag}-{}", crate::model::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn device_id_is_stable() {
        let h = tmp("dev");
        let a = device_id(&h);
        assert_eq!(a, device_id(&h));
        assert!(a.len() == 16 && a != device_id(&tmp("dev2")));
    }

    #[test]
    fn one_holder_at_a_time() {
        let d = tmp("excl");
        let cfg = LeaseConfig::fast();
        let inside = Arc::new(AtomicUsize::new(0));
        let max = Arc::new(AtomicUsize::new(0));
        let done = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..6)
            .map(|i| {
                let (d, inside, max, done) = (d.clone(), inside.clone(), max.clone(), done.clone());
                std::thread::spawn(move || {
                    for _ in 0..3 {
                        let cfg = LeaseConfig { wait: Duration::from_secs(20), ..cfg };
                        let l = Lease::acquire(&d, &format!("device{i}"), &cfg).expect("eventually");
                        let n = inside.fetch_add(1, Ordering::SeqCst) + 1;
                        max.fetch_max(n, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(10));
                        assert!(l.still_held());
                        inside.fetch_sub(1, Ordering::SeqCst);
                        drop(l);
                        done.fetch_add(1, Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(done.load(Ordering::SeqCst), 18);
        assert_eq!(max.load(Ordering::SeqCst), 1, "never two holders at once");
        assert!(!d.join(LEASE_FILE).exists(), "released");
    }

    #[test]
    fn heartbeat_keeps_a_long_hold_and_waiters_give_up_cleanly() {
        let d = tmp("beat");
        let cfg = LeaseConfig::fast();
        // a roomy ttl next to the 150 ms heartbeat, so a busy test machine can't make it look abandoned
        let holder = LeaseConfig { ttl: Duration::from_millis(1500), ..cfg };
        let held = Lease::acquire(&d, "laptop", &holder).unwrap();
        // waiting longer than the ttl: the heartbeat keeps it alive, so nobody takes it over
        let short = LeaseConfig { wait: holder.ttl + Duration::from_millis(900), ..cfg };
        assert_eq!(Lease::acquire(&d, "phone", &short).err(), Some(LeaseError::Busy("laptop".into())));
        assert!(held.still_held());
        drop(held);
        let l = Lease::acquire(&d, "phone", &cfg).unwrap();
        assert!(l.waited < cfg.ttl && l.took_over.is_none(), "free once released");
    }

    #[test]
    fn abandoned_lease_is_taken_over_whatever_its_clock_says() {
        let d = tmp("skew");
        let cfg = LeaseConfig::fast();
        // a device that crashed while holding the lease; its clock (and the file's modification time)
        // is far in the future, so an mtime check would think it's fresh for a long time
        let dead = LeaseFile { device: "crashed-tablet".into(), token: "t".into(), beat: 7, ttl_ms: cfg.ttl.as_millis() as u64 };
        write_lease(&d.join(LEASE_FILE), &dead).unwrap();
        let future = std::time::SystemTime::now() + Duration::from_secs(86_400 * 365);
        std::fs::File::options().write(true).open(d.join(LEASE_FILE)).unwrap().set_modified(future).unwrap();
        let l = Lease::acquire(&d, "laptop", &cfg).unwrap();
        assert_eq!(l.took_over.as_deref(), Some("crashed-tablet"));
        assert!(l.waited >= cfg.ttl, "only after watching it unchanged for its ttl");
        drop(l);

        // and one whose clock is far in the past: still not stolen while its heartbeat runs
        let holder = LeaseConfig { ttl: Duration::from_millis(1500), ..cfg };
        let alive = Lease::acquire(&d, "desktop", &holder).unwrap();
        let past = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1);
        std::fs::File::options().write(true).open(d.join(LEASE_FILE)).unwrap().set_modified(past).unwrap();
        let short = LeaseConfig { wait: holder.ttl + Duration::from_millis(600), ..cfg };
        assert!(matches!(Lease::acquire(&d, "laptop", &short), Err(LeaseError::Busy(_))));
        assert!(alive.still_held());
    }

    #[test]
    fn waiting_is_remembered_across_rounds_and_own_leftovers_are_reused() {
        let d = tmp("rounds");
        let cfg = LeaseConfig::fast();
        let dead = LeaseFile { device: "gone".into(), token: "x".into(), beat: 0, ttl_ms: cfg.ttl.as_millis() as u64 };
        write_lease(&d.join(LEASE_FILE), &dead).unwrap();
        // each round waits less than the ttl, but together they see it unchanged for long enough
        let round = LeaseConfig { wait: cfg.ttl / 3, ..cfg };
        let mut got = None;
        for _ in 0..12 {
            if let Ok(l) = Lease::acquire(&d, "me", &round) {
                got = Some(l);
                break;
            }
        }
        assert_eq!(got.as_ref().and_then(|l| l.took_over.as_deref()), Some("gone"));
        drop(got);
        // our own leftover from a crash: taken at once
        let mine = LeaseFile { device: "me".into(), token: "old".into(), beat: 3, ttl_ms: 600_000 };
        write_lease(&d.join(LEASE_FILE), &mine).unwrap();
        let l = Lease::acquire(&d, "me", &cfg).unwrap();
        assert!(l.waited < cfg.ttl);
        // taken over from under us: no longer held, and dropping it leaves the new holder's lease alone
        let thief = LeaseFile { device: "other".into(), token: "new".into(), beat: 0, ttl_ms: 600_000 };
        write_lease(&d.join(LEASE_FILE), &thief).unwrap();
        assert!(!l.still_held());
        drop(l);
        assert_eq!(read_lease(&d.join(LEASE_FILE)), Some(thief));
    }
}
