//! Looking after the shared copy (0.7.0).
//!
//! **Clean-up (orphan GC).** Sync already removes an attachment from the shared copy in the round
//! that stops using it. What it can miss: a page or file written by a round that then broke off
//! before `library.json` named it, a delete that failed, leftovers of older versions. The clean-up
//! lists `pages/` and `files/` and removes what nothing refers to, but only:
//!
//! - when `library.json` reads fine, comes from this version of the format and has no old-style
//!   locked section (whose files it can't know);
//! - when every page it names is there and readable (otherwise: run Verify & repair first);
//! - for blobs that nothing refers to in the shared copy, in this device's notes or in this
//!   device's last synced state;
//! - after the blob was seen unused in at least two clean-ups at least `GC_GRACE_SECS` (a week)
//!   apart (the first sighting is recorded in `sync-gc.json` on this device, so a device that
//!   uploaded something and went offline before naming it has a week to come back; the device's
//!   clock only measures that week and a clock that went back restarts it). A device that comes
//!   back later still is safe: its next round uploads whatever the shared copy doesn't have;
//! - when `library.json` is still the same version right before the removal;
//! - and never when it would remove more than half of everything (something is off: a person
//!   should look).
//!
//! Removing is **two-phase**, because a device that was away for weeks can name a blob the very
//! moment it is removed (it uploads the blob, then writes `library.json`, and a clean-up that
//! checked `library.json` just before would delete what is named now). A due blob is only moved
//! to `trash/<same relative path>` (copy then delete where there is no move). Right after the
//! moves `library.json` is read again and whatever it names now goes back at once. A *later*
//! clean-up deletes a trashed blob for good only if it is still unused by what it computes then;
//! if it is used again it goes back to its place. Verify & repair and every download also move a
//! named blob back from the trash when it is missing from its place. The trash is not part of the
//! shared copy for the listing, the "unknown names" rule or the half-of-everything check.
//!
//! It runs by itself at most once a day after a successful round, and from Settings › Sync.
//!
//! **Verify & repair.** Checks that `library.json` reads, that every page it names is there and
//! reads, and that every attachment it lists is there with the size this device's copy has
//! (`deep`: downloaded and compared byte for byte). Repair puts back what is missing or damaged
//! from this device: a page in exactly the version `library.json` names (from the notes here or
//! from the last synced state), otherwise this device's version of it, which unblocks sync without
//! touching `library.json` (so a device that has the newer version keeps it); attachments from the
//! files folder. A damaged `library.json` is only replaced when asked for explicitly: it is rebuilt
//! from this device's notes (see docs/recovery.md).
use super::logsync::{device_file_bytes, load_log, log_name, parse_device_file, parse_log_name, LogMap};
use super::merge::canon;
use super::oplog::{covers, materialize, page_of, record, Clock, Hlc, NoteLog};
use super::remote::{connect, hash, Area, Got, Put, Remote};
use super::retry::{ErrKind, SResult, SyncError};
use super::run::{list_files, parse_manifest_v2, split_store, Base, RemoteManifest};
use super::settings::SyncSettings;
use super::{BASE_FILE, FORMAT};
use crate::model::*;
use crate::storage::{self, write_atomic};
use crate::{tf, tr};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// How long a blob must have been unused before the clean-up removes it.
pub const GC_GRACE_SECS: u64 = 7 * 86_400;
/// The clean-up runs by itself at most this often.
const AUTO_EVERY_SECS: u64 = 86_400;
const GC_FILE: &str = "sync-gc.json";

/// When this device first saw each unused blob (`pages/1.json`, `files/a.png`), per shared copy.
#[derive(Serialize, Deserialize, Default)]
struct Ledger {
    target: String,
    #[serde(default)]
    last_run: u64,
    #[serde(default)]
    seen: BTreeMap<String, Sighting>,
    /// Blobs this device found in the shared copy's trash, and when (`pages/1.json`, `files/a.png`).
    /// One that is still there and still unused in a later clean-up is deleted for good.
    #[serde(default)]
    trashed: BTreeMap<String, u64>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
struct Sighting {
    first: u64,
    #[serde(default)]
    times: u32,
}

fn load_ledger(home: &Path, target: &str) -> Ledger {
    std::fs::read(home.join(GC_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Ledger>(&b).ok())
        .filter(|l| l.target == target)
        .unwrap_or_else(|| Ledger { target: target.to_string(), ..Default::default() })
}

fn save_ledger(home: &Path, l: &Ledger) {
    if let Ok(b) = serde_json::to_vec_pretty(l) {
        let _ = write_atomic(&home.join(GC_FILE), &b);
    }
}

fn read_base(home: &Path, s: &SyncSettings) -> Option<Base> {
    std::fs::read(home.join(BASE_FILE)).ok().and_then(|b| serde_json::from_slice::<Base>(&b).ok()).filter(|b| b.target == s.target())
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// What a clean-up found and did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GcReport {
    /// Blobs nothing refers to.
    pub unused: usize,
    /// Of those, still inside their grace window (removed by a later clean-up if still unused).
    pub waiting: usize,
    /// Taken out of `pages/` and `files/` now: moved to the trash, not deleted yet
    /// (`pages/{id}.json`, `files/{name}`).
    pub removed: Vec<String>,
    /// Deleted for good now: in the trash since an earlier clean-up and still unused.
    pub purged: Vec<String>,
    /// Back in their place now: in the trash, but something refers to them again.
    pub restored: Vec<String>,
    /// Why nothing was removed, when the clean-up held back.
    pub held_back: Option<String>,
}

fn held(why: &str) -> GcReport {
    held_with(GcReport::default(), why)
}

/// `report` as it stands, with the reason nothing (more) was removed.
fn held_with(mut report: GcReport, why: &str) -> GcReport {
    crate::diag::event("gc-held-back", why);
    report.held_back = Some(why.to_string());
    report
}

/// A name this app writes into `files/` (others are left alone, as are half-written `.part`/`.tmp` ones).
fn is_file_blob(name: &str) -> bool {
    safe_name(name) && !name.ends_with(".part") && !name.ends_with(".tmp")
}

fn blob_key(area: Area, name: &str) -> String {
    format!("{}/{name}", area.dir())
}

/// What a `library.json` refers to: pages (ids) and attachments (names).
struct Named {
    pages: HashSet<u64>,
    files: HashSet<String>,
    /// An older version's locked section: its files can't be known, so everything counts as named.
    everything: bool,
}

impl Named {
    fn of(m: &RemoteManifest) -> Named {
        let mut pages: HashSet<u64> = m.page_hashes.keys().copied().collect();
        pages.extend(page_ids(&m.library));
        let mut files: HashSet<String> = m.files.iter().cloned().collect();
        files.extend(storage::store_files(&m.library));
        Named { pages, files, everything: m.legacy_locked || storage::has_unmanifested_locked_section(&m.library) }
    }

    fn has(&self, area: Area, name: &str) -> bool {
        self.everything
            || match area {
                Area::Pages => page_id(name).is_some_and(|id| self.pages.contains(&id)),
                Area::Files => self.files.contains(name),
            }
    }
}

/// Move the blobs in `moved` back out of the trash (best effort; what can't go back stays trashed
/// and is found again by the next clean-up, which restores whatever is named).
fn put_back(remote: &dyn Remote, moved: &[(String, Area)], ledger: &mut Ledger, report: &mut GcReport) {
    for (name, area) in moved {
        let key = blob_key(*area, name);
        match remote.restore_blob(*area, name) {
            Ok(_) => {
                ledger.trashed.remove(&key);
                report.removed.retain(|k| *k != key);
                report.restored.push(key);
            }
            Err(e) => crate::diag::event("gc-restore-failed", &format!("{key} kind={:?}", e.kind)),
        }
    }
}

/// Clean up the shared copy in the settings now (Settings › Sync). `local`: the notes as synced.
pub fn clean_up(s: &SyncSettings, home: &Path, local: &Store) -> Result<GcReport, SyncError> {
    let _log = crate::diag::begin(home, s);
    let remote = connect(s, home, &super::device_id(home), false)?;
    gc_on(remote.as_ref(), s, home, local, None, now_secs(), GC_GRACE_SECS)
}

/// After a successful round (not when closing): the clean-up, at most once a day. `shared`: the
/// notes the round just agreed on. Failures are only logged.
pub(super) fn auto_clean_up(remote: &dyn Remote, s: &SyncSettings, home: &Path, local: &Store, shared: &Store) {
    let now = now_secs();
    let l = load_ledger(home, &s.target());
    if l.last_run <= now && now - l.last_run < AUTO_EVERY_SECS {
        return;
    }
    if let Err(e) = gc_on(remote, s, home, local, Some(shared), now, GC_GRACE_SECS) {
        crate::diag::event("gc-failed", &format!("kind={:?} {e}", e.kind));
    }
}

/// The page id of a `pages/` name (`123.json`).
fn page_id(name: &str) -> Option<u64> {
    name.strip_suffix(".json").and_then(|n| n.parse().ok())
}

/// Every page id in a store (stubs and locked placeholders included).
fn page_ids(s: &Store) -> impl Iterator<Item = u64> + '_ {
    s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|x| &x.pages).map(|p| p.id)
}

/// The clean-up through a given remote. `shared`: the notes the shared copy holds, when already
/// known (after a round); otherwise its pages are read to find the files they use.
pub(super) fn gc_on(remote: &dyn Remote, s: &SyncSettings, home: &Path, local: &Store, shared: Option<&Store>, now: u64, grace: u64) -> SResult<GcReport> {
    let mut ledger = load_ledger(home, &s.target());
    ledger.last_run = now;
    save_ledger(home, &ledger);
    let (bytes, tag) = match remote.get_library(None)? {
        Got::Data(b, t) => (b, t),
        Got::Missing | Got::Same => return Ok(held(tr("There is no shared copy yet."))),
    };
    // damaged or from a newer version: an error, nothing removed
    let manifest = parse_manifest_v2(&bytes)?;
    if manifest.legacy_locked || storage::has_unmanifested_locked_section(&manifest.library) {
        return Ok(held(tr("The shared copy has a locked section from an older version; nothing was removed.")));
    }
    let (Some(pages), Some(files)) = (remote.list(Area::Pages)?, remote.list(Area::Files)?) else {
        return Ok(held(tr("This place can't list its files, so nothing was removed.")));
    };
    // nothing is deleted without a way back: a place without a trash is never cleaned up
    if !remote.can_trash() {
        return Ok(held(tr("This place can't keep a trash folder, so nothing was removed.")));
    }
    // (what is in the trash is not part of the shared copy: it is never counted below as unused or as live)
    let (Some(trash_pages), Some(trash_files)) = (remote.list_trash(Area::Pages)?, remote.list_trash(Area::Files)?) else {
        return Ok(held(tr("This place can't list its files, so nothing was removed.")));
    };

    // everything in use
    let base = read_base(home, s);
    let mut keep_pages: HashSet<u64> = manifest.page_hashes.keys().copied().collect();
    keep_pages.extend(page_ids(&manifest.library));
    keep_pages.extend(page_ids(local));
    let mut keep_files: HashSet<String> = manifest.files.iter().cloned().collect();
    keep_files.extend(storage::store_files(&manifest.library));
    keep_files.extend(storage::store_files(local));
    if let Some(b) = &base {
        keep_pages.extend(page_ids(&b.store));
        keep_pages.extend(b.page_hashes.keys().copied());
        keep_files.extend(b.files.iter().cloned());
        keep_files.extend(storage::store_files(&b.store));
    }
    match shared {
        Some(sh) => {
            keep_pages.extend(page_ids(sh));
            keep_files.extend(storage::store_files(sh));
        }
        None => {
            // the files the shared pages use: from the last synced state where it has the same
            // version of a page, otherwise read from the shared copy
            let known: HashMap<u64, (&String, &Page)> = base
                .as_ref()
                .map(|b| {
                    b.store
                        .notebooks
                        .iter()
                        .flat_map(|n| &n.sections)
                        .flat_map(|x| &x.pages)
                        .filter_map(|p| b.page_hashes.get(&p.id).map(|h| (p.id, (h, p))))
                        .collect()
                })
                .unwrap_or_default();
            for (id, h) in &manifest.page_hashes {
                let page = match known.get(id) {
                    Some((bh, p)) if *bh == h => (*p).clone(),
                    _ => {
                        let Some(b) = remote.fetch_page(*id)? else {
                            return Ok(held(tr("A page of the shared copy is missing: run Verify & repair first.")));
                        };
                        match serde_json::from_slice::<Page>(&b) {
                            Ok(p) => p,
                            Err(_) => return Ok(held(tr("A page of the shared copy can't be read: run Verify & repair first."))),
                        }
                    }
                };
                keep_files.extend(collect_page_files(std::slice::from_ref(&page)));
            }
        }
    }

    // the trash: what is named again goes back at once; what is still unused and was already in
    // the trash at an earlier clean-up is up for the final delete (below); the rest waits
    let mut report = GcReport::default();
    let mut purge: Vec<(String, Area)> = vec![];
    let mut in_trash: HashSet<String> = HashSet::new();
    for (area, listing) in [(Area::Pages, &trash_pages), (Area::Files, &trash_files)] {
        for (name, _) in listing {
            let referenced = match area {
                Area::Pages => page_id(name).map(|id| keep_pages.contains(&id)),
                Area::Files => is_file_blob(name).then(|| keep_files.contains(name)),
            };
            // names this app never writes are left alone, here as in the shared copy
            let Some(referenced) = referenced else { continue };
            let key = blob_key(area, name);
            if referenced {
                if remote.restore_blob(area, name)? {
                    report.restored.push(key.clone());
                }
                ledger.trashed.remove(&key);
            } else {
                in_trash.insert(key.clone());
                // first sighting: recorded now; one recorded by an earlier run is up for the final delete
                match ledger.trashed.entry(key) {
                    std::collections::btree_map::Entry::Vacant(e) => {
                        e.insert(now);
                    }
                    std::collections::btree_map::Entry::Occupied(_) => purge.push((name.clone(), area)),
                }
            }
        }
    }
    ledger.trashed.retain(|k, _| in_trash.contains(k));

    // unused blobs (names this app never writes are left alone)
    let mut unused: Vec<(String, Area)> = vec![];
    for (name, _) in &pages {
        if page_id(name).is_some_and(|id| !keep_pages.contains(&id)) {
            unused.push((name.clone(), Area::Pages));
        }
    }
    for (name, _) in &files {
        if is_file_blob(name) && !keep_files.contains(name) {
            unused.push((name.clone(), Area::Files));
        }
    }
    let total = pages.len() + files.len();
    if unused.len() > 25 && unused.len() * 2 > total {
        crate::diag::event("gc-suspicious", &format!("unused={} total={total}", unused.len()));
        save_ledger(home, &ledger);
        return Ok(held_with(report, tr("More than half of the shared copy looks unused, which is unexpected: nothing was removed. See docs/recovery.md.")));
    }

    // sightings: first seen, how often
    let keys: HashSet<String> = unused.iter().map(|(n, a)| blob_key(*a, n)).collect();
    ledger.seen.retain(|k, _| keys.contains(k));
    let mut due: Vec<(String, Area)> = vec![];
    for (name, area) in &unused {
        let e = ledger.seen.entry(blob_key(*area, name)).or_insert(Sighting { first: now, times: 0 });
        if e.first > now {
            // the clock went back: the week starts again
            e.first = now;
        }
        e.times = e.times.saturating_add(1);
        if e.times >= 2 && now - e.first >= grace {
            due.push((name.clone(), *area));
        }
    }
    report.unused = unused.len();
    report.waiting = unused.len() - due.len();
    if !due.is_empty() || !purge.is_empty() {
        // the shared copy must still be the version all of this was worked out from
        match remote.get_library(Some(&tag))? {
            Got::Same => {}
            Got::Data(b, _) if hash(&b) == hash(&bytes) => {}
            _ => {
                save_ledger(home, &ledger);
                report.held_back = Some(tr("Another device synced meanwhile; the clean-up tries again later.").to_string());
                report.waiting = unused.len();
                return Ok(report);
            }
        }
        #[cfg(test)]
        seam::fire(seam::At::AfterRecheck);

        // Phase one: out of `pages/` and `files/`, into the trash. Nothing is deleted yet, so a
        // device that names one of these blobs right now (its round uploads it, then writes
        // library.json) can still have it back.
        let mut moved: Vec<(String, Area)> = vec![];
        for (name, area) in due {
            let key = blob_key(area, &name);
            match remote.trash_blob(area, &name) {
                Ok(()) => {
                    ledger.seen.remove(&key);
                    ledger.trashed.insert(key.clone(), now);
                    report.removed.push(key);
                    moved.push((name, area));
                }
                Err(e) => crate::diag::event("gc-remove-failed", &format!("{key} kind={:?}", e.kind)),
            }
        }
        #[cfg(test)]
        seam::fire(seam::At::AfterMoves);

        // Whatever library.json names now (read again after the moves) goes back at once, and
        // nothing is deleted for good unless it is still unnamed in that fresh copy. If it can't be
        // read, everything just moved goes back and nothing is deleted.
        let fresh = match remote.get_library(None) {
            Ok(Got::Data(b, _)) => parse_manifest_v2(&b).map(|m| Some(Named::of(&m))),
            Ok(_) => Ok(None),
            Err(e) => Err(e),
        };
        match fresh {
            Ok(Some(named)) => {
                let back: Vec<(String, Area)> = moved.iter().filter(|(n, a)| named.has(*a, n)).cloned().collect();
                put_back(remote, &back, &mut ledger, &mut report);
                // Phase two: in the trash since an earlier clean-up, and still unused: gone for good
                // (a blob moved in just now stays: it is only deleted by a later clean-up)
                for (name, area) in purge {
                    let key = blob_key(area, &name);
                    if moved.iter().any(|(n, a)| *n == name && *a == area) {
                        continue;
                    }
                    if named.has(area, &name) {
                        // named again since the clean-up started: back it goes
                        if remote.restore_blob(area, &name)? {
                            ledger.trashed.remove(&key);
                            report.restored.push(key);
                        }
                        continue;
                    }
                    match remote.purge_blob(area, &name) {
                        Ok(()) => {
                            ledger.trashed.remove(&key);
                            report.purged.push(key);
                        }
                        Err(e) => crate::diag::event("gc-purge-failed", &format!("{key} kind={:?}", e.kind)),
                    }
                }
            }
            other => {
                put_back(remote, &moved, &mut ledger, &mut report);
                save_ledger(home, &ledger);
                return match other {
                    Err(e) => Err(e),
                    _ => Ok(held_with(report, tr("Another device synced meanwhile; the clean-up tries again later."))),
                };
            }
        }
    }
    save_ledger(home, &ledger);
    crate::diag::event(
        "gc",
        &format!(
            "unused={} waiting={} trashed={} purged={} restored={}",
            report.unused,
            report.waiting,
            report.removed.len(),
            report.purged.len(),
            report.restored.len()
        ),
    );
    Ok(report)
}

/// Test seams: closures that run at a named point inside `gc_on`, so a test can interleave another
/// device's round at exactly that point (no sleeps, no threads).
#[cfg(test)]
pub(super) mod seam {
    use std::cell::RefCell;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(in crate::sync) enum At {
        /// The clean-up has re-checked `library.json` and is about to remove (or move) the due blobs.
        AfterRecheck,
        /// The due blobs are in the trash; `library.json` is not read again yet.
        AfterMoves,
    }

    type Hook = Box<dyn FnOnce()>;

    thread_local! {
        static HOOKS: RefCell<Vec<(At, Hook)>> = const { RefCell::new(Vec::new()) };
    }

    /// Run `f` the next time the clean-up on this thread reaches `at`.
    pub(in crate::sync) fn on(at: At, f: impl FnOnce() + 'static) {
        HOOKS.with(|h| h.borrow_mut().push((at, Box::new(f))));
    }

    pub(super) fn fire(at: At) {
        let hook = HOOKS.with(|h| {
            let mut h = h.borrow_mut();
            h.iter().position(|(a, _)| *a == at).map(|i| h.remove(i).1)
        });
        if let Some(f) = hook {
            f();
        }
    }
}

/// Something wrong with the shared copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// `library.json` is there but can't be read.
    LibraryDamaged,
    PageMissing(u64),
    PageDamaged(u64),
    FileMissing(String),
    /// Not the size (or, checked deeply, not the bytes) of this device's copy, or a download that breaks off.
    FileDamaged(String),
    /// A device's op log of a page that `library.json` names isn't there (Sync Doctor, 0.9.0).
    LogMissing {
        page: u64,
        device: String,
    },
    /// A device's op log of a page can't be read.
    LogDamaged {
        page: u64,
        device: String,
    },
    /// This device's op log of a page in the shared copy lacks changes this device made (it was
    /// rolled back or lost).
    LogBehind(u64),
    /// The op logs of a page don't show the page the shared copy holds (an older version wrote it,
    /// or a log went missing): devices would merge it from different starting points.
    LogDiverged(u64),
}

/// What repair did about a problem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fix {
    /// Only checked (or a damaged `library.json` that wasn't asked to be rebuilt).
    NotTried,
    /// Put back exactly as the shared copy names it.
    Repaired,
    /// Put back with this device's version of the page (the version the shared copy names isn't here).
    ThisDevicesVersion,
    /// This device doesn't have it: repair on a device that does.
    NotHere,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub problem: Problem,
    pub fix: Fix,
}

/// What Verify & repair found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifyReport {
    /// There is no shared copy yet (nothing to check).
    pub empty: bool,
    pub pages: usize,
    pub files: usize,
    pub findings: Vec<Finding>,
    /// Pages a little newer than `library.json` says (another device in the middle of a round; sync sorts it out).
    pub newer_pages: usize,
    /// Blobs nothing refers to (see the clean-up).
    pub unused: usize,
    /// `library.json` was rebuilt from this device's notes.
    pub rebuilt: bool,
    /// Blobs that were missing from their place but sat in the trash: moved back.
    pub restored: usize,
    /// Op log files checked (one per device and page).
    pub logs: usize,
    /// Every device with an op log in the shared copy, and when it last wrote one (ms).
    pub log_devices: Vec<(String, u64)>,
    /// Items two devices changed at once, kept twice in the shared copy and not settled yet.
    pub kept_both: usize,
    /// Pages whose logs another device is writing right now (not compared; sync sorts it out).
    pub logs_in_flux: usize,
    /// `library.json` was written by an older version that doesn't name the op logs.
    pub logs_unnamed: bool,
}

/// A device that hasn't written an op log for this long holds compaction back (Sync Doctor).
pub const STALE_DEVICE_MS: u64 = 60 * 86_400_000;

impl VerifyReport {
    /// Devices whose newest op log is older than [`STALE_DEVICE_MS`] at `now_ms`.
    pub fn stale_devices(&self, now_ms: u64) -> Vec<&str> {
        self.log_devices.iter().filter(|(_, at)| now_ms.saturating_sub(*at) > STALE_DEVICE_MS).map(|(d, _)| d.as_str()).collect()
    }
}

impl VerifyReport {
    pub fn healthy(&self) -> bool {
        self.findings.is_empty()
    }

    pub fn fixed(&self) -> usize {
        self.findings.iter().filter(|f| matches!(f.fix, Fix::Repaired | Fix::ThisDevicesVersion)).count()
    }

    pub fn open(&self) -> usize {
        self.findings.len() - self.fixed()
    }
}

/// What to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Check {
    /// Put back what is missing or damaged.
    pub repair: bool,
    /// Download every attachment and compare it with this device's copy.
    pub deep: bool,
    /// A damaged `library.json` is replaced by one built from this device's notes.
    pub rebuild: bool,
}

/// Verify (and repair) the shared copy in the settings. `local`: the notes as synced.
pub fn verify(s: &SyncSettings, home: &Path, local: &Store, check: Check) -> Result<VerifyReport, SyncError> {
    let _log = crate::diag::begin(home, s);
    let remote = connect(s, home, &super::device_id(home), false)?;
    let r = verify_on(remote.as_ref(), s, home, local, check);
    match &r {
        Ok(v) => crate::diag::event(
            "verify",
            &format!(
                "repair={} deep={} pages={} files={} problems={} fixed={} newer={} unused={} rebuilt={} restored={}",
                check.repair,
                check.deep,
                v.pages,
                v.files,
                v.findings.len(),
                v.fixed(),
                v.newer_pages,
                v.unused,
                v.rebuilt,
                v.restored
            ),
        ),
        Err(e) => crate::diag::event("verify-failed", &format!("kind={:?} {e}", e.kind)),
    }
    r
}

/// The same bytes in two files (read in pieces).
fn same_file(a: &Path, b: &Path) -> bool {
    use std::io::Read;
    let (Ok(mut fa), Ok(mut fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    let (mut ba, mut bb) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    loop {
        let Ok(na) = fa.read(&mut ba) else { return false };
        let mut nb = 0;
        while nb < na {
            match fb.read(&mut bb[nb..na]) {
                Ok(0) | Err(_) => return false,
                Ok(n) => nb += n,
            }
        }
        if ba[..na] != bb[..na] {
            return false;
        }
        if na == 0 {
            return fb.read(&mut bb[..1]).is_ok_and(|n| n == 0);
        }
    }
}

pub(super) fn verify_on(remote: &dyn Remote, s: &SyncSettings, home: &Path, local: &Store, check: Check) -> SResult<VerifyReport> {
    let mut report = VerifyReport::default();
    let (bytes, tag) = match remote.get_library(None)? {
        Got::Data(b, t) => (b, t),
        Got::Missing | Got::Same => {
            report.empty = true;
            return Ok(report);
        }
    };
    let manifest = match parse_manifest_v2(&bytes) {
        Ok(m) => m,
        // from a newer version: not damaged, and not ours to touch
        Err(e)
            if serde_json::from_slice::<serde_json::Value>(&bytes).ok().and_then(|v| v.get("format").and_then(|f| f.as_u64())).is_some_and(|f| f > FORMAT) =>
        {
            return Err(e)
        }
        Err(_) => {
            let fix = if check.repair && check.rebuild {
                match rebuild(remote, home, local, &tag) {
                    Ok(()) => {
                        report.rebuilt = true;
                        Fix::Repaired
                    }
                    Err(e) => Fix::Failed(e.msg),
                }
            } else {
                Fix::NotTried
            };
            report.findings.push(Finding { problem: Problem::LibraryDamaged, fix });
            return Ok(report);
        }
    };

    // pages
    let (_, local_pages) = split_store(local).map_err(SyncError::from)?;
    let base = read_base(home, s);
    let mut ids: Vec<u64> = manifest.page_hashes.keys().copied().collect();
    ids.sort();
    report.pages = ids.len();
    for id in ids {
        let want = &manifest.page_hashes[&id];
        let mut got = remote.get_page(id)?;
        // not there but in the trash (the clean-up moved it just as a device named it): back it goes
        if got.is_none() && remote.restore_blob(Area::Pages, &format!("{id}.json"))? {
            report.restored += 1;
            got = remote.get_page(id)?;
        }
        let problem = match got {
            None => Problem::PageMissing(id),
            Some(b) if serde_json::from_slice::<Page>(&b).is_err() => Problem::PageDamaged(id),
            Some(b) => {
                if hash(&b) != *want {
                    report.newer_pages += 1;
                }
                continue;
            }
        };
        let fix = if !check.repair {
            Fix::NotTried
        } else {
            // the exact version the shared copy names: from the notes here, or the last synced state
            let exact = local_pages.get(&id).filter(|(h, _)| h == want).map(|(_, b)| b.clone()).or_else(|| {
                let b = base.as_ref().filter(|b| b.page_hashes.get(&id) == Some(want))?;
                let p = b.store.notebooks.iter().flat_map(|n| &n.sections).flat_map(|x| &x.pages).find(|p| p.id == id)?;
                serde_json::to_vec(p).ok().filter(|v| hash(v) == *want)
            });
            match (exact, local_pages.get(&id)) {
                (Some(b), _) => match remote.put_page(id, &b) {
                    Ok(()) => Fix::Repaired,
                    Err(e) => Fix::Failed(e.msg),
                },
                (None, Some((_, b))) => match remote.put_page(id, b) {
                    Ok(()) => Fix::ThisDevicesVersion,
                    Err(e) => Fix::Failed(e.msg),
                },
                (None, None) => Fix::NotHere,
            }
        };
        report.findings.push(Finding { problem, fix });
    }

    // attachments
    let listing: Option<HashMap<String, Option<u64>>> = remote.list(Area::Files)?.map(|v| v.into_iter().collect());
    let dir = home.join("files");
    let tmp = home.join("verify-download.tmp");
    let mut names: Vec<&String> = manifest.files.iter().filter(|f| safe_name(f)).collect();
    names.sort();
    names.dedup();
    report.files = names.len();
    for name in names {
        let here = dir.join(name);
        let here_len = std::fs::metadata(&here).ok().filter(|m| m.is_file()).map(|m| m.len());
        let listed = listing.as_ref().map(|l| l.get(name).copied());
        let mut problem = match listed {
            // not in the listing: make sure (a listing can lag behind)
            Some(None) => {
                // (or in the trash: the download below moves it back as well, this is only to count it)
                if remote.restore_blob(Area::Files, name)? {
                    report.restored += 1;
                }
                (!remote.get_file(name, &tmp).unwrap_or(false)).then(|| Problem::FileMissing(name.clone()))
            }
            Some(Some(Some(len))) if here_len.is_some_and(|h| h != len) => Some(Problem::FileDamaged(name.clone())),
            _ => None,
        };
        if problem.is_none() && (check.deep || listing.is_none()) {
            problem = match remote.get_file(name, &tmp) {
                Ok(false) => Some(Problem::FileMissing(name.clone())),
                Ok(true) if here_len.is_some() && !same_file(&tmp, &here) => Some(Problem::FileDamaged(name.clone())),
                Ok(true) => None,
                // a download that breaks off every time (after its retries)
                Err(e) if e.kind == ErrKind::Offline && check.deep => Some(Problem::FileDamaged(name.clone())),
                Err(e) => return Err(e),
            };
        }
        let _ = std::fs::remove_file(&tmp);
        let Some(problem) = problem else { continue };
        let fix = if !check.repair {
            Fix::NotTried
        } else if here_len.is_none() {
            Fix::NotHere
        } else {
            if matches!(problem, Problem::FileDamaged(_)) {
                let _ = remote.delete_file(name);
            }
            match remote.put_file(name, &here) {
                Ok(()) => Fix::Repaired,
                Err(e) => Fix::Failed(e.msg),
            }
        };
        report.findings.push(Finding { problem, fix });
    }

    // unused blobs (only counted here; the clean-up removes them)
    let keep_pages: HashSet<u64> = manifest.page_hashes.keys().copied().chain(page_ids(&manifest.library)).chain(page_ids(local)).collect();
    let mut keep_files: HashSet<String> = manifest.files.iter().cloned().collect();
    keep_files.extend(storage::store_files(local));
    if let Some(p) = remote.list(Area::Pages)? {
        report.unused += p.iter().filter(|(n, _)| page_id(n).is_some_and(|id| !keep_pages.contains(&id))).count();
    }
    if let Some(l) = &listing {
        report.unused += l.keys().filter(|n| safe_name(n) && !n.ends_with(".part") && !n.ends_with(".tmp") && !keep_files.contains(*n)).count();
    }
    // the op logs (Sync Doctor, 0.9.0)
    if remote.keeps_logs() {
        check_logs(remote, home, &bytes, &tag, &manifest, check, &mut report)?;
    }
    Ok(report)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Sync Doctor: every op log `library.json` names is there and reads; this device's own logs in the
/// shared copy hold every change this device made; and each page's logs show exactly the page the
/// shared copy holds (log divergence). Repair puts back missing or damaged logs from this device's
/// copy of them, sends this device's log again where the shared copy lost part of it, and records a
/// diverged page as it is in the shared copy, from this device, so every device merges from the same
/// start again. Then `library.json` names the new files (only if no device wrote it meanwhile).
fn check_logs(remote: &dyn Remote, home: &Path, lib: &[u8], tag: &str, manifest: &RemoteManifest, check: Check, report: &mut VerifyReport) -> SResult<()> {
    let me = super::device_id(home);
    let now = now_ms();
    let named: LogMap = match &manifest.logs {
        Some(m) => m.clone(),
        None => {
            report.logs_unnamed = true;
            let mut m = LogMap::new();
            for (name, _) in remote.list_logs()?.unwrap_or_default() {
                if let Some((page, dev)) = parse_log_name(&name) {
                    m.entry(page).or_default().insert(dev, String::new());
                }
            }
            m
        }
    };
    let mut updated = named.clone();
    let mut to_name: Vec<usize> = vec![];
    let mut devices: BTreeMap<String, u64> = BTreeMap::new();
    let mut clock = Clock::new(Hlc(now, 0));
    for (&page, devs) in &named {
        let local = load_log(home, page);
        clock.observe(local.max_hlc());
        let mut shared = NoteLog::default();
        let mut mine: Option<NoteLog> = None;
        let mut stable = !report.logs_unnamed;
        for (dev, h) in devs {
            report.logs += 1;
            let name = log_name(page, dev);
            let got = remote.get_log(&name)?;
            if got.as_deref().is_some_and(|b| hash(b) != *h) {
                stable = false;
            }
            let problem = match got.as_deref().map(|b| parse_device_file(b).filter(|f| f.note == page)) {
                None => Problem::LogMissing { page, device: dev.clone() },
                Some(None) => Problem::LogDamaged { page, device: dev.clone() },
                Some(Some(f)) => {
                    let e = devices.entry(dev.clone()).or_default();
                    *e = (*e).max(f.written_ms);
                    clock.observe(f.log.max_hlc());
                    shared.ingest(&f.log);
                    if *dev == me {
                        mine = Some(f.log);
                    }
                    continue;
                }
            };
            stable = false;
            // put it back from this device's copy of that device's changes
            let file = local.file_for(dev);
            let fix = if !check.repair {
                Fix::NotTried
            } else if file.ops.is_empty() && file.snaps.is_empty() {
                Fix::NotHere
            } else {
                let b = device_file_bytes(page, dev, &file);
                match remote.put_log(&name, &b) {
                    Ok(()) => {
                        shared.ingest(&file);
                        updated.entry(page).or_default().insert(dev.clone(), hash(&b));
                        to_name.push(report.findings.len());
                        Fix::Repaired
                    }
                    Err(e) => Fix::Failed(e.msg),
                }
            };
            report.findings.push(Finding { problem, fix });
        }
        // this device's changes that its log in the shared copy lacks
        let there = mine.clone().unwrap_or_default();
        let lost = local.ops.keys().filter(|id| id.1 == me).any(|id| !there.ops.contains_key(id) && !there.snaps.values().any(|s| covers(&s.frontier, id)));
        let missing_here = report
            .findings
            .iter()
            .any(|f| matches!(&f.problem, Problem::LogMissing { page: p, device } | Problem::LogDamaged { page: p, device } if *p == page && *device == me));
        if lost && !missing_here {
            let mut both = there.clone();
            both.merge(&local);
            both.acks.insert(me.clone(), both.seen());
            let file = both.file_for(&me);
            let fix = if !check.repair {
                Fix::NotTried
            } else {
                let b = device_file_bytes(page, &me, &file);
                match remote.put_log(&log_name(page, &me), &b) {
                    Ok(()) => {
                        shared.ingest(&file);
                        updated.entry(page).or_default().insert(me.clone(), hash(&b));
                        to_name.push(report.findings.len());
                        Fix::Repaired
                    }
                    Err(e) => Fix::Failed(e.msg),
                }
            };
            report.findings.push(Finding { problem: Problem::LogBehind(page), fix });
        }
        // log divergence: what the logs show against the page in the shared copy
        let Some(want) = manifest.page_hashes.get(&page) else { continue };
        let Some(pb) = remote.get_page(page)? else { continue };
        let Ok(sp) = serde_json::from_slice::<Page>(&pb) else { continue };
        if !stable || hash(&pb) != *want {
            report.logs_in_flux += 1;
            continue;
        }
        let st = shared.state(None);
        let shown = materialize(&st, page);
        report.kept_both += shown.siblings;
        if page_of(&st, page).map(|p| canon(&p)) == Some(canon(&sp)) {
            continue;
        }
        let fix = if !check.repair {
            Fix::NotTried
        } else {
            // record the shared page against every log there is, from this device
            let mut all = shared.clone();
            all.merge(&local);
            for op in record(&all, page, Some(&sp), &me, &mut clock, now) {
                all.insert(op);
            }
            all.acks.insert(me.clone(), all.seen());
            let file = all.file_for(&me);
            let b = device_file_bytes(page, &me, &file);
            match remote.put_log(&log_name(page, &me), &b) {
                Ok(()) => {
                    updated.entry(page).or_default().insert(me.clone(), hash(&b));
                    to_name.push(report.findings.len());
                    Fix::Repaired
                }
                Err(e) => Fix::Failed(e.msg),
            }
        };
        report.findings.push(Finding { problem: Problem::LogDiverged(page), fix });
    }
    report.log_devices = devices.into_iter().collect();
    report.log_devices.sort_by_key(|d| std::cmp::Reverse(d.1));
    if to_name.is_empty() {
        return Ok(());
    }
    // name the files put back in library.json (only if it is still the version checked)
    let named_ok = (|| -> SResult<bool> {
        let mut m = parse_manifest_v2(lib)?;
        m.logs = Some(updated);
        let bytes = serde_json::to_vec(&m).map_err(|e| SyncError::from(e.to_string()))?;
        Ok(matches!(remote.put_library(&bytes, Some(tag))?, Put::Done(_)))
    })();
    if !matches!(named_ok, Ok(true)) {
        let why = match named_ok {
            Err(e) => e.msg,
            _ => tr("Another device synced meanwhile; nothing was replaced. Check again.").to_string(),
        };
        for i in to_name {
            report.findings[i].fix = Fix::Failed(why.clone());
        }
    }
    crate::diag::event(
        "doctor-logs",
        &format!("logs={} problems={} in_flux={} kept_both={}", report.logs, report.findings.len(), report.logs_in_flux, report.kept_both),
    );
    Ok(())
}

/// Replace a damaged `library.json` (still at version `tag`) by one built from this device's
/// notes: their pages and attachments go up first, then `library.json` (only if nobody replaced
/// it meanwhile). The damaged one is kept as `notes.prev.json` on a shared folder.
fn rebuild(remote: &dyn Remote, home: &Path, local: &Store, tag: &str) -> SResult<()> {
    let (library, pages) = split_store(local).map_err(SyncError::from)?;
    let mut ids: Vec<&u64> = pages.keys().collect();
    ids.sort();
    for id in ids {
        remote.put_page(*id, &pages[id].1)?;
    }
    let referenced = storage::store_files(local);
    let dir = home.join("files");
    let mut files = vec![];
    for f in list_files(&dir).into_iter().filter(|f| referenced.contains(f)) {
        match remote.put_file(&f, &dir.join(&f)) {
            Ok(()) => files.push(f),
            Err(e) => crate::diag::event("rebuild-upload-failed", &format!("file={f} kind={:?}", e.kind)),
        }
    }
    let manifest = RemoteManifest {
        format: FORMAT,
        library,
        page_hashes: pages.iter().map(|(id, (h, _))| (*id, h.clone())).collect(),
        files,
        legacy_locked: storage::has_unmanifested_locked_section(local),
        // (the logs are found by listing `logs/` until the next round names them again)
        logs: None,
    };
    let bytes = serde_json::to_vec(&manifest).map_err(|e| SyncError::from(e.to_string()))?;
    match remote.put_library(&bytes, Some(tag))? {
        Put::Done(_) => {
            crate::diag::event("library-rebuilt", &format!("pages={} files={}", manifest.page_hashes.len(), manifest.files.len()));
            Ok(())
        }
        Put::Changed => Err(SyncError::new(ErrKind::Busy, tr("Another device synced meanwhile; nothing was replaced. Check again.").to_string())),
    }
}

/// A one-line summary of a check for the Sync health panel.
pub fn verify_summary(r: &VerifyReport) -> String {
    if r.empty {
        return tr("There is no shared copy yet.").to_string();
    }
    if r.rebuilt {
        return tr("The shared copy was rebuilt from this device's notes.").to_string();
    }
    if r.healthy() {
        if r.logs > 0 {
            return tf!(
                "All {pages} page(s), {files} file(s) and {logs} history log(s) in the shared copy are there, read fine and agree.",
                pages = r.pages,
                files = r.files,
                logs = r.logs
            );
        }
        return tf!("All {pages} page(s) and {files} file(s) in the shared copy are there and read fine.", pages = r.pages, files = r.files);
    }
    tf!("{n} problem(s) found, {fixed} put right, {open} still open.", n = r.findings.len(), fixed = r.fixed(), open = r.open())
}

/// One line per problem, for the Sync health panel.
pub fn finding_text(f: &Finding) -> String {
    let what = match &f.problem {
        Problem::LibraryDamaged => tr("library.json can't be read").to_string(),
        Problem::PageMissing(id) => tf!("page {id} is missing", id = id),
        Problem::PageDamaged(id) => tf!("page {id} can't be read", id = id),
        Problem::FileMissing(n) => tf!("{name} is missing", name = n),
        Problem::FileDamaged(n) => tf!("{name} is damaged", name = n),
        Problem::LogMissing { page, device } => tf!("the history of page {id} from device {device} is missing", id = page, device = device),
        Problem::LogDamaged { page, device } => tf!("the history of page {id} from device {device} can't be read", id = page, device = device),
        Problem::LogBehind(id) => tf!("the shared copy lost changes this device made to page {id}", id = id),
        Problem::LogDiverged(id) => tf!("the history of page {id} doesn't match the page", id = id),
    };
    let fix = match &f.fix {
        Fix::NotTried => String::new(),
        Fix::Repaired => tr(" — put back").to_string(),
        Fix::ThisDevicesVersion => tr(" — put back with this device's version").to_string(),
        Fix::NotHere => tr(" — not on this device: repair from a device that has it").to_string(),
        Fix::Failed(e) => tf!(" — couldn't put it back: {e}", e = e),
    };
    what + &fix
}

#[cfg(test)]
mod tests {
    use super::super::remote_dav::tests::dav_server;
    use super::super::remote_dav::DavRemote;
    use super::super::remote_folder::FolderRemote;
    use super::super::resume::Journal;
    use super::super::settings::Via;
    use super::*;

    const DAY: u64 = 86_400;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("ln-maint-{tag}-{}", new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A shared folder synced once from device `a`, whose first page has a picture.
    fn synced_folder() -> (std::path::PathBuf, std::path::PathBuf, SyncSettings, Store) {
        let (shared, a) = (tmp("shared"), tmp("a"));
        let s = SyncSettings { via: Via::Folder, folder: shared.display().to_string(), ..Default::default() };
        std::fs::create_dir_all(a.join("files")).unwrap();
        std::fs::write(a.join("files/pic1.png"), vec![7u8; 4000]).unwrap();
        let mut notes = sample();
        notes.notebooks[0].sections[0].pages[0].blocks.push(block(0.0, 0.0, 200.0, Kind::Image { file: "pic1.png".into() }));
        let notes = sync_once(&s, &a, &notes);
        (shared, a, s, notes)
    }

    fn sync_once(s: &SyncSettings, home: &Path, notes: &Store) -> Store {
        match super::super::run::run(s, home, notes, None, false) {
            Ok(super::super::Outcome::Synced { store, base, .. }) => {
                base.commit(home).unwrap();
                store
            }
            Ok(_) => panic!("asked first"),
            Err(e) => panic!("sync failed: {e}"),
        }
    }

    fn folder(s: &SyncSettings) -> FolderRemote {
        FolderRemote::connect(s, "dev-test", false).unwrap()
    }

    #[test]
    fn unused_blobs_are_removed_only_after_the_grace_window_and_two_sightings() {
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        // leftovers: a page and a file a broken-off round wrote but never named, plus things this app never writes
        std::fs::write(lf.join("pages/999.json"), b"{}").unwrap();
        std::fs::write(lf.join("files/orphan.png"), b"junk").unwrap();
        std::fs::write(lf.join("files/big.wav.part"), b"half").unwrap();
        std::fs::write(lf.join("pages/readme.txt"), b"not ours").unwrap();
        let r = folder(&s);
        let t0 = 1_800_000_000;

        let rep = gc_on(&r, &s, &a, &notes, None, t0, GC_GRACE_SECS).unwrap();
        assert_eq!((rep.unused, rep.waiting, rep.removed.len()), (2, 2, 0), "{rep:?}");
        // a day later: still waiting
        let rep = gc_on(&r, &s, &a, &notes, None, t0 + DAY, GC_GRACE_SECS).unwrap();
        assert_eq!((rep.waiting, rep.removed.len()), (2, 0));
        // a week and a day later: removed
        let rep = gc_on(&r, &s, &a, &notes, None, t0 + 8 * DAY, GC_GRACE_SECS).unwrap();
        assert_eq!(rep.removed, vec!["pages/999.json".to_string(), "files/orphan.png".to_string()]);
        assert!(!lf.join("pages/999.json").exists() && !lf.join("files/orphan.png").exists());
        // everything in use, and what this app never writes, is untouched
        assert!(lf.join("files/pic1.png").exists() && lf.join("files/big.wav.part").exists() && lf.join("pages/readme.txt").exists());
        let manifest: RemoteManifest = serde_json::from_slice(&std::fs::read(lf.join("library.json")).unwrap()).unwrap();
        for id in manifest.page_hashes.keys() {
            assert!(lf.join(format!("pages/{id}.json")).exists(), "page {id} kept");
        }
        // the synced notes still sync
        sync_once(&s, &a, &notes);
        for d in [shared, a] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_blob_that_comes_back_into_use_restarts_its_wait_and_a_clock_jump_never_shortens_it() {
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        std::fs::write(lf.join("files/late.png"), vec![3u8; 100]).unwrap();
        let r = folder(&s);
        let t0 = 1_800_000_000;
        assert_eq!(gc_on(&r, &s, &a, &notes, None, t0, GC_GRACE_SECS).unwrap().waiting, 1);
        // another device's round names it now (it had uploaded it, then went offline before naming it)
        let mut more = notes.clone();
        more.notebooks[0].sections[0].pages[1].blocks.push(block(0.0, 0.0, 100.0, Kind::Image { file: "late.png".into() }));
        std::fs::write(a.join("files/late.png"), vec![3u8; 100]).unwrap();
        let more = sync_once(&s, &a, &more);
        assert_eq!(gc_on(&r, &s, &a, &more, None, t0 + 10 * DAY, GC_GRACE_SECS).unwrap().unused, 0, "in use again");
        assert!(lf.join("files/late.png").exists());
        // the ledger forgot it: unused again later means a fresh week
        let mut less = more.clone();
        less.notebooks[0].sections[0].pages[1].blocks.retain(|b| !matches!(&b.kind, Kind::Image { file } if file == "late.png"));
        std::fs::remove_file(a.join("files/late.png")).unwrap();
        // (sync would remove it itself; put it back to play the leftover)
        let less = sync_once(&s, &a, &less);
        std::fs::write(lf.join("files/late.png"), vec![3u8; 100]).unwrap();
        assert_eq!(gc_on(&r, &s, &a, &less, None, t0 + 20 * DAY, GC_GRACE_SECS).unwrap().removed.len(), 0);
        // the clock jumps back, then forward by less than a week from the jump: still waiting
        assert_eq!(gc_on(&r, &s, &a, &less, None, t0, GC_GRACE_SECS).unwrap().removed.len(), 0);
        assert_eq!(gc_on(&r, &s, &a, &less, None, t0 + 3 * DAY, GC_GRACE_SECS).unwrap().removed.len(), 0);
        assert!(lf.join("files/late.png").exists());
        for d in [shared, a] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn the_clean_up_holds_back_when_anything_looks_off() {
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        let r = folder(&s);
        let t0 = 1_800_000_000;
        std::fs::write(lf.join("files/orphan.png"), b"junk").unwrap();
        gc_on(&r, &s, &a, &notes, None, t0, GC_GRACE_SECS).unwrap();

        // a page of the shared copy is missing: nothing is removed, verify first
        let some_page = *serde_json::from_slice::<RemoteManifest>(&std::fs::read(lf.join("library.json")).unwrap()).unwrap().page_hashes.keys().next().unwrap();
        let page_path = lf.join(format!("pages/{some_page}.json"));
        let saved = std::fs::read(&page_path).unwrap();
        std::fs::remove_file(&page_path).unwrap();
        // (a device that has every page in its last synced state doesn't need to read them: use one that doesn't)
        let fresh = tmp("fresh");
        let rep = gc_on(&r, &s, &fresh, &Store { notebooks: vec![], trash: vec![], study: HashMap::new() }, None, t0 + 9 * DAY, GC_GRACE_SECS).unwrap();
        assert!(rep.held_back.is_some() && rep.removed.is_empty(), "{rep:?}");
        std::fs::write(&page_path, &saved).unwrap();

        // a damaged library.json: an error, nothing removed
        let lib = std::fs::read(lf.join("library.json")).unwrap();
        std::fs::write(lf.join("library.json"), b"{torn").unwrap();
        assert!(gc_on(&r, &s, &a, &notes, None, t0 + 9 * DAY, GC_GRACE_SECS).is_err());
        assert!(lf.join("files/orphan.png").exists());
        std::fs::write(lf.join("library.json"), &lib).unwrap();

        // more than half of everything unused: held back
        for i in 0..40 {
            std::fs::write(lf.join(format!("files/junk{i}.png")), b"x").unwrap();
        }
        let rep = gc_on(&r, &s, &a, &notes, None, t0 + 9 * DAY, GC_GRACE_SECS).unwrap();
        assert!(rep.held_back.is_some() && rep.removed.is_empty(), "{rep:?}");
        for i in 0..40 {
            std::fs::remove_file(lf.join(format!("files/junk{i}.png"))).unwrap();
        }

        // files this device still uses (not synced yet) are never removed
        std::fs::write(lf.join("files/mine.png"), b"mine").unwrap();
        let mut mine = notes.clone();
        mine.notebooks[0].sections[0].pages[0].blocks.push(block(0.0, 0.0, 10.0, Kind::Image { file: "mine.png".into() }));
        gc_on(&r, &s, &a, &mine, None, t0, GC_GRACE_SECS).unwrap();
        let rep = gc_on(&r, &s, &a, &mine, None, t0 + 30 * DAY, GC_GRACE_SECS).unwrap();
        assert!(lf.join("files/mine.png").exists() && rep.removed == vec!["files/orphan.png".to_string()], "{rep:?}");
        for d in [shared, a, fresh] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn the_clean_up_waits_when_another_device_syncs_in_between() {
        /// A shared folder where another device writes library.json right after the clean-up first reads it.
        struct Racing<'a>(&'a FolderRemote, std::cell::Cell<usize>, std::path::PathBuf);
        impl Remote for Racing<'_> {
            fn get_named_root(&self, name: &str, known: Option<&str>) -> SResult<Got> {
                let n = self.1.get();
                self.1.set(n + 1);
                if n == 1 {
                    let lib = self.2.join("LeafNotes/library.json");
                    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&lib).unwrap()).unwrap();
                    v["files"].as_array_mut().unwrap().push("orphan.png".into());
                    std::fs::write(&lib, serde_json::to_vec(&v).unwrap()).unwrap();
                }
                self.0.get_named_root(name, known)
            }
            fn put_library(&self, b: &[u8], e: Option<&str>) -> SResult<Put> {
                self.0.put_library(b, e)
            }
            fn get_page(&self, id: u64) -> SResult<Option<Vec<u8>>> {
                self.0.get_page(id)
            }
            fn put_page(&self, id: u64, b: &[u8]) -> SResult<()> {
                self.0.put_page(id, b)
            }
            fn delete_page(&self, id: u64) -> SResult<()> {
                self.0.delete_page(id)
            }
            fn put_file(&self, n: &str, f: &Path) -> SResult<()> {
                self.0.put_file(n, f)
            }
            fn remove_file(&self, n: &str) -> SResult<()> {
                self.0.remove_file(n)
            }
            fn download_file(&self, n: &str, t: &Path) -> SResult<bool> {
                self.0.download_file(n, t)
            }
            fn list(&self, a: Area) -> SResult<Option<super::super::remote::Listing>> {
                self.0.list(a)
            }
        }
        let (shared, a, s, notes) = synced_folder();
        std::fs::write(shared.join("LeafNotes/files/orphan.png"), b"junk").unwrap();
        let f = folder(&s);
        let t0 = 1_800_000_000;
        gc_on(&f, &s, &a, &notes, None, t0, GC_GRACE_SECS).unwrap();
        let racing = Racing(&f, std::cell::Cell::new(0), shared.clone());
        let rep = gc_on(&racing, &s, &a, &notes, None, t0 + 8 * DAY, GC_GRACE_SECS).unwrap();
        assert!(rep.removed.is_empty() && rep.held_back.is_some(), "{rep:?}");
        assert!(shared.join("LeafNotes/files/orphan.png").exists(), "named by the other device meanwhile: kept");
        for d in [shared, a] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_blob_a_returning_device_names_between_the_recheck_and_the_removal_is_never_lost() {
        use super::super::run::run_on;
        use super::super::{First, Outcome};
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        let r = folder(&s);
        let round = |s: &SyncSettings, home: &Path, notes: &Store, first: Option<First>| match run_on(&folder(s), s, home, notes, first, false) {
            Ok(Outcome::Synced { store, base, .. }) => {
                base.commit(home).unwrap();
                store
            }
            Ok(_) => panic!("asked first"),
            Err(e) => panic!("round failed: {e}"),
        };
        // device B joined, then went away for weeks. It uses late.png; its last round had put the
        // picture up and broke off before library.json named it.
        let b = tmp("b");
        std::fs::create_dir_all(b.join("files")).unwrap();
        std::fs::write(b.join("files/late.png"), vec![3u8; 100]).unwrap();
        let mut b_notes = round(&s, &b, &sample(), Some(First::UseShared));
        b_notes.notebooks[0].sections[0].pages[1].blocks.push(block(0.0, 0.0, 100.0, Kind::Image { file: "late.png".into() }));
        std::fs::write(lf.join("files/late.png"), vec![3u8; 100]).unwrap();

        // device A's clean-up sees the leftover twice, a week apart ...
        let t0 = 1_800_000_000;
        assert_eq!(gc_on(&r, &s, &a, &notes, None, t0, GC_GRACE_SECS).unwrap().waiting, 1);
        // ... and between its re-check of library.json and the removal, B is back: its round finds
        // late.png missing from the manifest, "uploads" it, and writes library.json naming it
        let (s2, b2) = (s.clone(), b.clone());
        seam::on(seam::At::AfterRecheck, move || {
            let _ = round(&s2, &b2, &b_notes, None);
        });
        gc_on(&r, &s, &a, &notes, None, t0 + 8 * DAY, GC_GRACE_SECS).unwrap();

        // library.json names late.png now, so the shared copy must be able to serve it
        let manifest: RemoteManifest = serde_json::from_slice(&std::fs::read(lf.join("library.json")).unwrap()).unwrap();
        assert!(manifest.files.iter().any(|f| f == "late.png"), "B's round named it");
        let fresh = tmp("fresh");
        match run_on(&folder(&s), &s, &fresh, &sample(), Some(First::UseShared), false) {
            Ok(Outcome::Synced { .. }) => {}
            _ => panic!("a new device can join"),
        }
        assert_eq!(std::fs::read(fresh.join("files/late.png")).ok(), Some(vec![3u8; 100]), "a device joining later gets the picture library.json names");
        assert!(verify_on(&r, &s, &b, &sample(), Check { deep: true, ..Default::default() }).unwrap().healthy(), "and Verify doesn't find it missing");
        for d in [shared, a, b, fresh] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// One ordinary round (no clean-up: these tests run their own at set times), committing its base.
    fn round(s: &SyncSettings, home: &Path, notes: &Store, first: Option<super::super::First>) -> Store {
        match super::super::run::run_on(&folder(s), s, home, notes, first, false) {
            Ok(super::super::Outcome::Synced { store, base, .. }) => {
                base.commit(home).unwrap();
                store
            }
            Ok(_) => panic!("asked first"),
            Err(e) => panic!("round failed: {e}"),
        }
    }

    /// Change the shared `library.json` the way another device's round would (without any upload).
    fn edit_library(lf: &Path, f: impl FnOnce(&mut serde_json::Value)) {
        let path = lf.join("library.json");
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        f(&mut v);
        std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
        v.sort();
        v
    }

    #[test]
    fn due_blobs_go_to_the_trash_first_and_a_later_clean_up_deletes_them_while_they_stay_unused() {
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        std::fs::write(lf.join("pages/999.json"), b"{}").unwrap();
        std::fs::write(lf.join("files/orphan.png"), b"junk").unwrap();
        std::fs::write(lf.join("files/big.wav.part"), b"half").unwrap();
        let r = folder(&s);
        let t0 = 1_800_000_000;
        gc_on(&r, &s, &a, &notes, None, t0, GC_GRACE_SECS).unwrap();
        gc_on(&r, &s, &a, &notes, None, t0 + DAY, GC_GRACE_SECS).unwrap();

        // due: moved to trash/<same relative path>, not deleted
        let rep = gc_on(&r, &s, &a, &notes, None, t0 + 8 * DAY, GC_GRACE_SECS).unwrap();
        assert_eq!(rep.removed, vec!["pages/999.json".to_string(), "files/orphan.png".to_string()], "{rep:?}");
        assert!(rep.purged.is_empty() && rep.restored.is_empty(), "{rep:?}");
        assert!(!lf.join("pages/999.json").exists() && !lf.join("files/orphan.png").exists());
        assert_eq!(std::fs::read(lf.join("trash/files/orphan.png")).unwrap(), b"junk");
        assert_eq!(std::fs::read(lf.join("trash/pages/999.json")).unwrap(), b"{}");
        // what this app never writes is left alone, in the trash as outside it
        std::fs::write(lf.join("trash/files/stray.tmp"), b"x").unwrap();
        std::fs::write(lf.join("trash/pages/readme.txt"), b"not ours").unwrap();

        // a later clean-up: still unused, so gone for good
        let rep = gc_on(&r, &s, &a, &notes, None, t0 + 9 * DAY, GC_GRACE_SECS).unwrap();
        assert_eq!(rep.purged, vec!["pages/999.json".to_string(), "files/orphan.png".to_string()], "{rep:?}");
        assert!(rep.removed.is_empty() && rep.restored.is_empty() && rep.held_back.is_none(), "{rep:?}");
        assert_eq!(names_in(&lf.join("trash/files")), vec!["stray.tmp".to_string()]);
        assert_eq!(names_in(&lf.join("trash/pages")), vec!["readme.txt".to_string()]);
        // what is in use stays, and the notes still sync
        assert!(lf.join("files/pic1.png").exists() && lf.join("files/big.wav.part").exists());
        assert!(super::super::same(&round(&s, &a, &notes, None), &notes));
        for d in [shared, a] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_trashed_blob_is_not_deleted_by_the_next_clean_up_when_something_names_it_again() {
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        std::fs::write(lf.join("files/orphan.png"), b"junk").unwrap();
        let a_page = std::fs::read(lf.join(format!(
            "pages/{}.json",
            serde_json::from_slice::<RemoteManifest>(&std::fs::read(lf.join("library.json")).unwrap()).unwrap().page_hashes.keys().min().unwrap()
        )))
        .unwrap();
        std::fs::write(lf.join("pages/999.json"), &a_page).unwrap();
        let r = folder(&s);
        let t0 = 1_800_000_000;
        gc_on(&r, &s, &a, &notes, None, t0, GC_GRACE_SECS).unwrap();
        assert_eq!(gc_on(&r, &s, &a, &notes, None, t0 + 8 * DAY, GC_GRACE_SECS).unwrap().removed.len(), 2);
        assert!(lf.join("trash/files/orphan.png").exists() && lf.join("trash/pages/999.json").exists());

        // a device that was away names both (its round wrote library.json, whose upload went to a place
        // that didn't hold them: nothing re-uploaded them)
        edit_library(&lf, |v| {
            v["files"].as_array_mut().unwrap().push("orphan.png".into());
            v["page_hashes"]["999"] = "x".into();
        });
        let rep = gc_on(&r, &s, &a, &notes, None, t0 + 9 * DAY, GC_GRACE_SECS).unwrap();
        assert!(rep.purged.is_empty() && rep.held_back.is_none(), "{rep:?}");
        assert_eq!(rep.restored, vec!["files/orphan.png".to_string()], "(the page is read for its files, which moves it back too): {rep:?}");
        assert_eq!(std::fs::read(lf.join("files/orphan.png")).unwrap(), b"junk", "back in its place, bytes intact");
        assert_eq!(std::fs::read(lf.join("pages/999.json")).unwrap(), a_page);
        assert!(names_in(&lf.join("trash/files")).is_empty() && names_in(&lf.join("trash/pages")).is_empty());
        for d in [shared, a] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn what_library_json_names_after_the_moves_goes_back_at_once() {
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        std::fs::write(lf.join("files/orphan.png"), b"junk").unwrap();
        std::fs::write(lf.join("pages/999.json"), b"{}").unwrap();
        std::fs::write(lf.join("files/other.png"), b"other").unwrap();
        let r = folder(&s);
        let t0 = 1_800_000_000;
        gc_on(&r, &s, &a, &notes, None, t0, GC_GRACE_SECS).unwrap();
        // a device's round had put the picture and the page up before the moves; its library.json lands right after them
        let lf2 = lf.clone();
        seam::on(seam::At::AfterMoves, move || {
            edit_library(&lf2, |v| {
                v["files"].as_array_mut().unwrap().push("orphan.png".into());
                v["page_hashes"]["999"] = "x".into();
            })
        });
        let rep = gc_on(&r, &s, &a, &notes, None, t0 + 8 * DAY, GC_GRACE_SECS).unwrap();
        assert_eq!(rep.restored.len(), 2, "{rep:?}");
        assert_eq!(rep.removed, vec!["files/other.png".to_string()], "only what nothing names was taken out: {rep:?}");
        assert!(lf.join("files/orphan.png").exists() && lf.join("pages/999.json").exists());
        assert_eq!(names_in(&lf.join("trash/files")), vec!["other.png".to_string()]);
        assert!(names_in(&lf.join("trash/pages")).is_empty());
        for d in [shared, a] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn if_library_json_can_t_be_read_again_after_the_moves_everything_goes_back_and_nothing_is_deleted() {
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        std::fs::write(lf.join("files/older.png"), b"older").unwrap();
        let r = folder(&s);
        let t0 = 1_800_000_000;
        gc_on(&r, &s, &a, &notes, None, t0, GC_GRACE_SECS).unwrap();
        std::fs::write(lf.join("files/late.png"), b"late").unwrap();
        // older.png is trashed by this one; late.png is seen for the first time
        assert_eq!(gc_on(&r, &s, &a, &notes, None, t0 + 8 * DAY, GC_GRACE_SECS).unwrap().removed, vec!["files/older.png".to_string()]);
        // the next one: late.png is due, older.png is up for the final delete, but library.json is torn after the moves
        let good = std::fs::read(lf.join("library.json")).unwrap();
        let lf2 = lf.clone();
        seam::on(seam::At::AfterMoves, move || std::fs::write(lf2.join("library.json"), b"{torn").unwrap());
        assert!(gc_on(&r, &s, &a, &notes, None, t0 + 16 * DAY, GC_GRACE_SECS).is_err());
        assert!(lf.join("files/late.png").exists(), "the blob just moved went back");
        assert!(lf.join("trash/files/older.png").exists(), "nothing is deleted for good by a clean-up that can't check library.json");
        std::fs::write(lf.join("library.json"), good).unwrap();
        for d in [shared, a] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn the_trash_is_neither_live_nor_counted_in_the_half_unused_safety_check() {
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        std::fs::create_dir_all(lf.join("trash/files")).unwrap();
        for i in 0..40 {
            std::fs::write(lf.join(format!("trash/files/old{i}.png")), b"x").unwrap();
        }
        std::fs::write(lf.join("trash/files/notes.txt.part"), b"x").unwrap();
        std::fs::write(lf.join("files/orphan.png"), b"junk").unwrap();
        let r = folder(&s);
        assert_eq!(
            r.list(Area::Files).unwrap().unwrap().iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            vec!["orphan.png", "pic1.png"],
            "trash is not listed as live"
        );
        let t0 = 1_800_000_000;
        // 40 blobs in the trash would be "more than half of everything" if they counted
        let rep = gc_on(&r, &s, &a, &notes, None, t0, GC_GRACE_SECS).unwrap();
        assert_eq!((rep.unused, rep.held_back.as_ref()), (1, None), "{rep:?}");
        let rep = gc_on(&r, &s, &a, &notes, None, t0 + 8 * DAY, GC_GRACE_SECS).unwrap();
        assert_eq!(rep.purged.len(), 40, "everything unused that sat in the trash since the earlier run: {rep:?}");
        assert_eq!(rep.removed, vec!["files/orphan.png".to_string()]);
        assert_eq!(names_in(&lf.join("trash/files")), vec!["notes.txt.part".to_string(), "orphan.png".to_string()]);
        // and verify doesn't count it as unused either
        assert_eq!(verify_on(&r, &s, &a, &notes, Check::default()).unwrap().unused, 0);
        for d in [shared, a] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn verify_moves_a_named_blob_back_from_the_trash_instead_of_reporting_it_missing() {
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        let r = folder(&s);
        let manifest: RemoteManifest = serde_json::from_slice(&std::fs::read(lf.join("library.json")).unwrap()).unwrap();
        let id = *manifest.page_hashes.keys().min().unwrap();
        let page = std::fs::read(lf.join(format!("pages/{id}.json"))).unwrap();
        std::fs::create_dir_all(lf.join("trash/files")).unwrap();
        std::fs::create_dir_all(lf.join("trash/pages")).unwrap();
        std::fs::rename(lf.join("files/pic1.png"), lf.join("trash/files/pic1.png")).unwrap();
        std::fs::rename(lf.join(format!("pages/{id}.json")), lf.join(format!("trash/pages/{id}.json"))).unwrap();
        for check in [Check::default(), Check { repair: true, deep: true, rebuild: false }] {
            let rep = verify_on(&r, &s, &a, &notes, check).unwrap();
            assert!(rep.healthy(), "{rep:?}");
            assert_eq!(rep.restored, 2, "{rep:?}");
            assert_eq!(std::fs::read(lf.join("files/pic1.png")).unwrap(), vec![7u8; 4000]);
            assert_eq!(std::fs::read(lf.join(format!("pages/{id}.json"))).unwrap(), page);
            assert!(names_in(&lf.join("trash/files")).is_empty() && names_in(&lf.join("trash/pages")).is_empty());
            // (and again, for the second kind of check)
            std::fs::rename(lf.join("files/pic1.png"), lf.join("trash/files/pic1.png")).unwrap();
            std::fs::rename(lf.join(format!("pages/{id}.json")), lf.join(format!("trash/pages/{id}.json"))).unwrap();
        }
        // verify when the blob is in neither place still says so
        std::fs::remove_file(lf.join("trash/files/pic1.png")).unwrap();
        let rep = verify_on(&r, &s, &a, &notes, Check::default()).unwrap();
        assert_eq!(rep.findings.iter().map(|f| f.problem.clone()).collect::<Vec<_>>(), vec![Problem::FileMissing("pic1.png".into())]);
        for d in [shared, a] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_device_downloading_a_named_blob_that_sits_in_the_trash_gets_it_and_the_blob_goes_back() {
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        let manifest: RemoteManifest = serde_json::from_slice(&std::fs::read(lf.join("library.json")).unwrap()).unwrap();
        let id = *manifest.page_hashes.keys().min().unwrap();
        std::fs::create_dir_all(lf.join("trash/files")).unwrap();
        std::fs::create_dir_all(lf.join("trash/pages")).unwrap();
        std::fs::rename(lf.join("files/pic1.png"), lf.join("trash/files/pic1.png")).unwrap();
        std::fs::rename(lf.join(format!("pages/{id}.json")), lf.join(format!("trash/pages/{id}.json"))).unwrap();
        // a device joining: page and picture are downloaded
        let fresh = tmp("fresh");
        let joined = round(&s, &fresh, &sample(), Some(super::super::First::UseShared));
        assert!(super::super::same(&joined, &notes));
        assert_eq!(std::fs::read(fresh.join("files/pic1.png")).unwrap(), vec![7u8; 4000], "downloaded, not reported missing");
        assert!(lf.join("files/pic1.png").exists() && lf.join(format!("pages/{id}.json")).exists(), "and moved back");
        assert!(names_in(&lf.join("trash/files")).is_empty() && names_in(&lf.join("trash/pages")).is_empty());
        for d in [shared, a, fresh] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_place_that_can_t_keep_a_trash_is_never_cleaned_up() {
        /// Lists like a folder but has no trash.
        struct NoTrash<'a>(&'a FolderRemote);
        impl Remote for NoTrash<'_> {
            fn get_named_root(&self, name: &str, known: Option<&str>) -> SResult<Got> {
                self.0.get_named_root(name, known)
            }
            fn put_library(&self, b: &[u8], e: Option<&str>) -> SResult<Put> {
                self.0.put_library(b, e)
            }
            fn get_page(&self, id: u64) -> SResult<Option<Vec<u8>>> {
                self.0.get_page(id)
            }
            fn put_page(&self, id: u64, b: &[u8]) -> SResult<()> {
                self.0.put_page(id, b)
            }
            fn delete_page(&self, id: u64) -> SResult<()> {
                self.0.delete_page(id)
            }
            fn put_file(&self, n: &str, f: &Path) -> SResult<()> {
                self.0.put_file(n, f)
            }
            fn remove_file(&self, n: &str) -> SResult<()> {
                self.0.remove_file(n)
            }
            fn download_file(&self, n: &str, t: &Path) -> SResult<bool> {
                self.0.download_file(n, t)
            }
            fn list(&self, a: Area) -> SResult<Option<super::super::remote::Listing>> {
                self.0.list(a)
            }
        }
        let (shared, a, s, notes) = synced_folder();
        std::fs::write(shared.join("LeafNotes/files/orphan.png"), b"junk").unwrap();
        let f = folder(&s);
        let r = NoTrash(&f);
        let t0 = 1_800_000_000;
        gc_on(&r, &s, &a, &notes, None, t0, GC_GRACE_SECS).unwrap();
        let rep = gc_on(&r, &s, &a, &notes, None, t0 + 8 * DAY, GC_GRACE_SECS).unwrap();
        assert!(rep.held_back.is_some() && rep.removed.is_empty() && rep.purged.is_empty(), "{rep:?}");
        assert!(shared.join("LeafNotes/files/orphan.png").exists());
        for d in [shared, a] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn the_daily_clean_up_after_a_round_runs_once_a_day() {
        let (shared, a, s, notes) = synced_folder();
        let l = load_ledger(&a, &s.target());
        assert!(l.last_run > 0, "the round ran the clean-up");
        // a second round the same day doesn't run it again
        let before = l.last_run;
        sync_once(&s, &a, &notes);
        assert_eq!(load_ledger(&a, &s.target()).last_run, before);
        for d in [shared, a] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn verify_finds_missing_and_damaged_blobs_and_repair_puts_them_back() {
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        let r = folder(&s);
        assert!(verify_on(&r, &s, &a, &notes, Check::default()).unwrap().healthy());

        let manifest: RemoteManifest = serde_json::from_slice(&std::fs::read(lf.join("library.json")).unwrap()).unwrap();
        let mut ids: Vec<u64> = manifest.page_hashes.keys().copied().collect();
        ids.sort();
        let (gone, torn) = (ids[0], ids[1]);
        let good = std::fs::read(lf.join(format!("pages/{gone}.json"))).unwrap();
        std::fs::remove_file(lf.join(format!("pages/{gone}.json"))).unwrap();
        std::fs::write(lf.join(format!("pages/{torn}.json")), b"{\"id\": 1, \"tit").unwrap();
        std::fs::write(lf.join("files/pic1.png"), vec![7u8; 1000]).unwrap(); // cut off
        let check = verify_on(&r, &s, &a, &notes, Check::default()).unwrap();
        assert_eq!(
            check.findings.iter().map(|f| f.problem.clone()).collect::<Vec<_>>(),
            vec![Problem::PageMissing(gone), Problem::PageDamaged(torn), Problem::FileDamaged("pic1.png".into())]
        );
        assert!(check.findings.iter().all(|f| f.fix == Fix::NotTried));
        // sync itself refuses a shared copy with a missing page that it needs (a fresh device)
        let fresh = tmp("fresh");
        assert!(super::super::run::run(&s, &fresh, &sample(), Some(super::super::First::UseShared), false).is_err());

        let rep = verify_on(&r, &s, &a, &notes, Check { repair: true, deep: true, rebuild: false }).unwrap();
        assert_eq!(rep.fixed(), 3, "{rep:?}");
        assert!(rep.findings.iter().all(|f| f.fix == Fix::Repaired), "exact versions put back: {rep:?}");
        assert_eq!(std::fs::read(lf.join(format!("pages/{gone}.json"))).unwrap(), good);
        assert_eq!(std::fs::read(lf.join("files/pic1.png")).unwrap(), vec![7u8; 4000]);
        assert!(verify_on(&r, &s, &a, &notes, Check { deep: true, ..Default::default() }).unwrap().healthy());
        // and a fresh device can join again
        let Ok(super::super::Outcome::Synced { store, .. }) = super::super::run::run(&s, &fresh, &sample(), Some(super::super::First::UseShared), false) else {
            panic!("join after repair")
        };
        assert!(super::super::same(&store, &notes));
        for d in [shared, a, fresh] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn deep_verify_catches_same_size_corruption_and_repair_cant_invent_what_isnt_here() {
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        let r = folder(&s);
        let mut flipped = vec![7u8; 4000];
        flipped[1234] = 8;
        std::fs::write(lf.join("files/pic1.png"), &flipped).unwrap();
        assert!(verify_on(&r, &s, &a, &notes, Check::default()).unwrap().healthy(), "same size: only a deep check sees it");
        let deep = verify_on(&r, &s, &a, &notes, Check { deep: true, ..Default::default() }).unwrap();
        assert_eq!(deep.findings[0].problem, Problem::FileDamaged("pic1.png".into()));

        // device B never had the picture: repair can't put it back from there
        let b = tmp("b");
        std::fs::remove_file(lf.join("files/pic1.png")).unwrap();
        let rep = verify_on(&r, &s, &b, &notes, Check { repair: true, ..Default::default() }).unwrap();
        assert_eq!(rep.findings, vec![Finding { problem: Problem::FileMissing("pic1.png".into()), fix: Fix::NotHere }]);
        // device A can
        let rep = verify_on(&r, &s, &a, &notes, Check { repair: true, ..Default::default() }).unwrap();
        assert_eq!(rep.findings[0].fix, Fix::Repaired);
        assert_eq!(std::fs::read(lf.join("files/pic1.png")).unwrap(), vec![7u8; 4000]);
        for d in [shared, a, b] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_page_only_this_device_has_in_another_version_is_put_back_without_rewriting_the_library() {
        let (shared, a, s, mut notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        let r = folder(&s);
        let lib_before = std::fs::read(lf.join("library.json")).unwrap();
        let p = &mut notes.notebooks[0].sections[0].pages[0];
        let id = p.id;
        p.title = "Edited here, not synced yet".into();
        // and this device's last synced state is gone too
        std::fs::remove_file(a.join(BASE_FILE)).unwrap();
        std::fs::remove_file(lf.join(format!("pages/{id}.json"))).unwrap();
        let rep = verify_on(&r, &s, &a, &notes, Check { repair: true, ..Default::default() }).unwrap();
        assert_eq!(rep.findings, vec![Finding { problem: Problem::PageMissing(id), fix: Fix::ThisDevicesVersion }]);
        assert_eq!(std::fs::read(lf.join("library.json")).unwrap(), lib_before, "library.json untouched");
        assert!(verify_on(&r, &s, &a, &notes, Check::default()).unwrap().healthy());
        for d in [shared, a] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_damaged_library_is_only_rebuilt_when_asked_and_sync_works_again() {
        let (shared, a, s, notes) = synced_folder();
        let lf = shared.join("LeafNotes");
        let r = folder(&s);
        std::fs::write(lf.join("library.json"), b"{\"format\": 2, \"libr").unwrap();
        assert!(super::super::run::run(&s, &a, &notes, None, false).is_err(), "sync stops on a damaged library.json");
        let rep = verify_on(&r, &s, &a, &notes, Check { repair: true, deep: false, rebuild: false }).unwrap();
        assert_eq!(rep.findings, vec![Finding { problem: Problem::LibraryDamaged, fix: Fix::NotTried }]);
        assert_eq!(std::fs::read(lf.join("library.json")).unwrap(), b"{\"format\": 2, \"libr", "not replaced without being asked");

        let rep = verify_on(&r, &s, &a, &notes, Check { repair: true, deep: false, rebuild: true }).unwrap();
        assert!(rep.rebuilt && rep.fixed() == 1, "{rep:?}");
        assert_eq!(std::fs::read(lf.join("notes.prev.json")).unwrap(), b"{\"format\": 2, \"libr", "the damaged one is kept aside");
        assert!(verify_on(&r, &s, &a, &notes, Check { deep: true, ..Default::default() }).unwrap().healthy());
        // sync works again on this device and a new one
        let after = sync_once(&s, &a, &notes);
        assert!(super::super::same(&after, &notes));
        let fresh = tmp("fresh");
        let Ok(super::super::Outcome::Synced { store, .. }) = super::super::run::run(&s, &fresh, &sample(), Some(super::super::First::UseShared), false) else {
            panic!("join after rebuild")
        };
        assert!(super::super::same(&store, &notes));
        // a library.json from a newer version is not "damaged": left alone
        std::fs::write(lf.join("library.json"), br#"{"format": 99, "whatever": true}"#).unwrap();
        assert!(verify_on(&r, &s, &a, &notes, Check { repair: true, deep: false, rebuild: true }).is_err());
        assert_eq!(std::fs::read(lf.join("library.json")).unwrap(), br#"{"format": 99, "whatever": true}"#);
        for d in [shared, a, fresh] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn webdav_listing_feeds_the_clean_up_and_verify() {
        let (state, s, _server) = dav_server(false);
        let a = tmp("dav-a");
        std::fs::create_dir_all(a.join("files")).unwrap();
        std::fs::write(a.join("files/pic1.png"), vec![5u8; 300]).unwrap();
        let mut notes = sample();
        notes.notebooks[0].sections[0].pages[0].blocks.push(block(0.0, 0.0, 200.0, Kind::Image { file: "pic1.png".into() }));
        let notes = sync_once(&s, &a, &notes);
        let r = DavRemote::connect(&s, Journal::new(&a, s.target()), false).unwrap();
        let files = r.list(Area::Files).unwrap().unwrap();
        assert_eq!(files, vec![("pic1.png".to_string(), Some(300))]);
        assert!(r.list(Area::Pages).unwrap().unwrap().iter().all(|(n, _)| page_id(n).is_some()));
        // a leftover on the server, and a damaged picture
        {
            let mut d = state.lock().unwrap();
            let base = d.files.keys().find(|k| k.ends_with("/files/pic1.png")).unwrap().trim_end_matches("pic1.png").to_string();
            d.files.insert(format!("{base}left.png"), vec![1, 2, 3]);
            d.files.insert(format!("{base}pic1.png"), vec![5u8; 10]);
        }
        let v = verify_on(&r, &s, &a, &notes, Check { repair: true, ..Default::default() }).unwrap();
        assert_eq!(v.findings, vec![Finding { problem: Problem::FileDamaged("pic1.png".into()), fix: Fix::Repaired }]);
        assert_eq!(v.unused, 1);
        let t0 = 1_800_000_000;
        gc_on(&r, &s, &a, &notes, None, t0, GC_GRACE_SECS).unwrap();
        let rep = gc_on(&r, &s, &a, &notes, None, t0 + 8 * DAY, GC_GRACE_SECS).unwrap();
        assert_eq!(rep.removed, vec!["files/left.png".to_string()]);
        // moved to the trash folder on the server, not deleted
        {
            let d = state.lock().unwrap();
            assert!(d.files.keys().any(|k| k.ends_with("/LeafNotes/files/pic1.png")) && !d.files.keys().any(|k| k.ends_with("/LeafNotes/files/left.png")));
            assert_eq!(d.files.iter().find(|(k, _)| k.ends_with("/LeafNotes/trash/files/left.png")).unwrap().1, &vec![1, 2, 3]);
            assert_eq!(d.files.iter().find(|(k, _)| k.ends_with("/LeafNotes/files/pic1.png")).unwrap().1.len(), 300);
        }
        assert_eq!(r.list(Area::Files).unwrap().unwrap().len(), 1, "the trash is not part of the live listing");
        assert_eq!(r.list_trash(Area::Files).unwrap().unwrap(), vec![("left.png".to_string(), Some(3))]);
        // a later clean-up deletes it for good
        let rep = gc_on(&r, &s, &a, &notes, None, t0 + 9 * DAY, GC_GRACE_SECS).unwrap();
        assert_eq!(rep.purged, vec!["files/left.png".to_string()], "{rep:?}");
        let d = state.lock().unwrap();
        assert!(!d.files.keys().any(|k| k.contains("left.png")));
        drop(d);
        let _ = std::fs::remove_dir_all(a);
    }

    #[test]
    fn webdav_moves_to_the_trash_and_back_and_a_server_without_move_gets_copy_then_delete() {
        let (state, s, _server) = dav_server(false);
        let a = tmp("dav-trash");
        let r = DavRemote::connect(&s, Journal::new(&a, s.target()), false).unwrap();
        std::fs::write(a.join("x.png"), b"picture").unwrap();
        r.put_file("x.png", &a.join("x.png")).unwrap();
        r.put_page(5, b"{\"p\":5}").unwrap();
        let path = |rel: &str| format!("/dav/LeafNotes/{rel}");
        // with MOVE
        r.trash_blob(Area::Files, "x.png").unwrap();
        r.trash_blob(Area::Pages, "5.json").unwrap();
        {
            let d = state.lock().unwrap();
            assert!(!d.files.contains_key(&path("files/x.png")) && !d.files.contains_key(&path("pages/5.json")));
            assert_eq!(d.files[&path("trash/files/x.png")], b"picture");
            assert_eq!(d.files[&path("trash/pages/5.json")], b"{\"p\":5}");
        }
        assert!(r.get_page(5).unwrap().is_none());
        assert_eq!(r.fetch_page(5).unwrap().unwrap(), b"{\"p\":5}", "fetching a page that sits in the trash moves it back");
        assert!(r.restore_blob(Area::Files, "x.png").unwrap());
        assert!(!r.restore_blob(Area::Files, "x.png").unwrap(), "not in the trash any more");
        {
            let d = state.lock().unwrap();
            assert_eq!(d.files[&path("files/x.png")], b"picture");
            assert!(!d.files.keys().any(|k| k.contains("/trash/") && k.ends_with("x.png")));
        }
        // a copy uploaded anew while the old one sat in the trash: the live one stays, the trashed one goes
        r.trash_blob(Area::Files, "x.png").unwrap();
        std::fs::write(a.join("x.png"), b"new picture").unwrap();
        r.put_file("x.png", &a.join("x.png")).unwrap();
        assert!(r.restore_blob(Area::Files, "x.png").unwrap());
        {
            let d = state.lock().unwrap();
            assert_eq!(d.files[&path("files/x.png")], b"new picture");
            assert!(!d.files.contains_key(&path("trash/files/x.png")));
        }
        // a server without MOVE: copied up under the new name, and only then deleted
        state.lock().unwrap().no_move = true;
        let before = state.lock().unwrap().log.len();
        r.trash_blob(Area::Files, "x.png").unwrap();
        {
            let d = state.lock().unwrap();
            assert_eq!(d.files[&path("trash/files/x.png")], b"new picture");
            assert!(!d.files.contains_key(&path("files/x.png")));
            let log: Vec<&String> = d.log[before..].iter().filter(|l| l.contains("x.png")).collect();
            let at = |m: &str| log.iter().position(|l| l.starts_with(m)).unwrap_or(usize::MAX);
            assert!(at("GET") < at("PUT") && at("PUT") < at("DELETE"), "copy first, then delete: {log:?}");
        }
        assert!(r.restore_blob(Area::Files, "x.png").unwrap());
        assert_eq!(state.lock().unwrap().files[&path("files/x.png")], b"new picture");
        r.purge_blob(Area::Pages, "5.json").unwrap();
        assert!(r.list_trash(Area::Pages).unwrap().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(a);
    }
}
