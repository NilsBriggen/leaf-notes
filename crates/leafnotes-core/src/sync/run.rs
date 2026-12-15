//! One sync round: read the shared copy, merge, upload what changed, report the outcome.
use super::health::{self, Health};
use super::logsync::{LogMap, LogRound, LogWrites};
use super::merge::{canon, merge, tidy};
use super::remote::{connect, hash, Got, Put, Remote};
use super::resume::{unfinished, Unfinished};
use super::retry::{take_retries, ErrKind, SResult, SyncError};
use super::settings::{First, SyncSettings};
use super::{BASE_FILE, FORMAT};
use crate::error::SyncError as StateError;
use crate::jobs::CancelToken;
use crate::model::*;
use crate::storage::{self, write_atomic};
use crate::tf;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

/// The last state this device and the shared copy agreed on (`tag` identifies that version of `library.json`).
#[derive(Serialize, Deserialize)]
pub(super) struct Base {
    pub(super) target: String,
    pub(super) tag: String,
    #[serde(default)]
    pub(super) files: Vec<String>,
    #[serde(default)]
    pub(super) page_hashes: HashMap<u64, String>,
    #[serde(default)]
    legacy_locked: bool,
    /// The op log files the shared copy named then (see logsync.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) logs: Option<LogMap>,
    pub(super) store: Store,
}

/// Remote v2 manifest stored in `LeafNotes/library.json`.
#[derive(Serialize, Deserialize)]
pub(super) struct RemoteManifest {
    pub(super) format: u64,
    pub(super) library: Store,
    #[serde(default)]
    pub(super) page_hashes: HashMap<u64, String>,
    #[serde(default)]
    pub(super) files: Vec<String>,
    #[serde(default)]
    pub(super) legacy_locked: bool,
    /// Every device's op log file of every page, with its hash (0.9.0; older versions leave it out
    /// and drop it when they write: then the logs are found by listing `logs/`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) logs: Option<LogMap>,
}

pub enum Outcome {
    /// Done: `store` is now on both sides. Commit `base` once `store` is saved on this device.
    /// `changed`: `store` differs from the notes this round started with (worked out here, off the window's thread).
    /// `conflicts`: pages and sections this round kept twice ("… (other device)").
    /// `failed`: attachments that couldn't go up or down this time (`problem` says why).
    Synced { store: Store, up: usize, down: usize, base: PendingBase, problem: Option<String>, changed: bool, conflicts: usize, failed: Vec<String> },
    /// First sync here and both sides have notes: ask the person how to join (pages in the shared copy).
    AskFirst { pages: usize },
}

/// The new agreed state, written only after the notes it describes are saved here: if the app
/// stopped in between, a base ahead of the saved notes would make the next sync undo other devices' edits.
/// The same goes for this device's op logs, which are written (and removed) with it.
pub struct PendingBase {
    base: Vec<u8>,
    /// This device's op logs to write, and to remove.
    logs: Box<LogWrites>,
}

impl PendingBase {
    pub fn commit(&self, home: &Path) -> Result<(), String> {
        for (path, bytes) in &self.logs.0 {
            write_atomic(path, bytes).map_err(|e| tf!("Couldn't save the sync state: {e}", e = e))?;
        }
        for path in &self.logs.1 {
            let _ = std::fs::remove_file(path);
        }
        write_atomic(&home.join(BASE_FILE), &self.base).map_err(|e| tf!("Couldn't save the sync state: {e}", e = e))
    }
}

fn page_stub(p: &Page) -> Page {
    Page {
        id: p.id,
        title: p.title.clone(),
        created: p.created,
        paper: p.paper,
        level: p.level,
        kind: p.kind,
        other_of: p.other_of,
        blocks: vec![],
        strokes: vec![],
        cards: vec![],
        recordings: vec![],
    }
}

pub(super) type PagePayloads = HashMap<u64, (String, Vec<u8>)>;

/// Split a full `Store` into its manifest library (page stubs) and a map of serialized non-locked pages.
pub(super) fn split_store(store: &Store) -> Result<(Store, PagePayloads), String> {
    let mut pages = HashMap::new();
    let mut notebooks = Vec::with_capacity(store.notebooks.len());
    for n in &store.notebooks {
        let mut sections = Vec::with_capacity(n.sections.len());
        for s in &n.sections {
            let mut stubs = Vec::with_capacity(s.pages.len());
            for p in &s.pages {
                if p.kind == PageKind::Locked || s.sealed() {
                    stubs.push(p.clone());
                } else {
                    let bytes = serde_json::to_vec(p).map_err(|e| e.to_string())?;
                    pages.insert(p.id, (hash(&bytes), bytes));
                    stubs.push(page_stub(p));
                }
            }
            sections.push(Section { pages: stubs, ..s.clone_meta() });
        }
        notebooks.push(Notebook { sections, ..n.clone_meta() });
    }
    let library = Store { notebooks, trash: store.trash.clone(), study: store.study.clone() };
    Ok((library, pages))
}

struct SharedState {
    store: Store,
    files: Vec<String>,
    page_hashes: HashMap<u64, String>,
    legacy_locked: bool,
    tag: Option<String>,
    from_v1: bool,
    /// The manifest named an older version of a page than the page file holds (another device was
    /// in the middle of writing, or stopped there): write the manifest again so every device agrees.
    stale: bool,
    logs: Option<LogMap>,
}

fn damaged() -> SyncError {
    SyncError::new(ErrKind::Damaged, crate::tr("The synced notes file is damaged, so nothing was changed. Your notes on this device are safe."))
}

impl SharedState {
    /// The server says the shared copy is unchanged since `base`, so `base` is what it holds. Without a
    /// saved base that answer can't be right (we sent no tag): an error, not a panic.
    fn unchanged_since(base: Option<&Base>) -> Result<SharedState, StateError> {
        let b = base.ok_or(StateError::MissingBase)?;
        Ok(SharedState {
            store: b.store.clone(),
            files: b.files.clone(),
            page_hashes: b.page_hashes.clone(),
            legacy_locked: b.legacy_locked,
            tag: Some(b.tag.clone()),
            from_v1: false,
            stale: false,
            logs: b.logs.clone(),
        })
    }
}

/// Reassemble a full `Store` from a v2 `RemoteManifest`, reusing unchanged pages from `base` and
/// downloading only the pages whose hash changed.
///
/// A page file that is missing or can't be read fails the round without changing anything (the
/// device that was writing it puts it right in its next round). A page file that reads fine but
/// isn't the version the manifest names is taken as it is, under its real hash.
fn hydrate_v2(remote: &dyn Remote, manifest: RemoteManifest, base: Option<&Base>, tag: String) -> SResult<SharedState> {
    let base_pages: HashMap<u64, &Page> = base
        .map(|b| b.store.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).filter(|p| p.kind != PageKind::Locked).map(|p| (p.id, p)).collect())
        .unwrap_or_default();
    let base_hashes = base.map(|b| &b.page_hashes);
    let logs = manifest.logs;
    let mut store = manifest.library;
    let mut page_hashes = manifest.page_hashes;
    let mut stale = false;
    for n in &mut store.notebooks {
        for s in &mut n.sections {
            if s.sealed() {
                continue;
            }
            for p in &mut s.pages {
                if p.kind == PageKind::Locked {
                    continue;
                }
                let remote_h = page_hashes.get(&p.id);
                if let (Some(rh), Some(bh), Some(bp)) = (remote_h, base_hashes.and_then(|m| m.get(&p.id)), base_pages.get(&p.id)) {
                    if rh == bh {
                        *p = (*bp).clone();
                        continue;
                    }
                }
                let bytes = remote.fetch_page(p.id)?.ok_or_else(|| SyncError::new(ErrKind::Other, damaged().msg))?;
                let loaded: Page = serde_json::from_slice(&bytes)
                    .map_err(|e| SyncError::new(ErrKind::Other, tf!("The synced notes couldn't be read ({e}), so nothing was changed.", e = e)))?;
                let real = hash(&bytes);
                if remote_h.is_some_and(|h| *h != real) {
                    crate::diag::event("page-mid-update", &format!("page={}", p.id));
                    page_hashes.insert(p.id, real);
                    stale = true;
                }
                *p = loaded;
            }
        }
    }
    Ok(SharedState { store, files: manifest.files, page_hashes, legacy_locked: manifest.legacy_locked, tag: Some(tag), from_v1: false, stale, logs })
}

/// What a sync that was stopped on purpose reports as its error. The UI checks for it with
/// [`is_cancelled`] and shows nothing, so it is not translated.
pub const CANCELLED: &str = "sync cancelled";

/// True if `err` is the error of a cancelled sync (see [`run_cancellable`]).
pub fn is_cancelled(err: &str) -> bool {
    err == CANCELLED
}

fn stop_if_cancelled(cancel: &CancelToken) -> Result<(), String> {
    if cancel.is_cancelled() {
        Err(CANCELLED.into())
    } else {
        Ok(())
    }
}

/// One sync round. `home` is this device's data folder. `quick` uses short timeouts (when closing the app).
/// What it did goes to the sync diagnostics log (redacted, see diag.rs) and to the Sync health record.
pub fn run(s: &SyncSettings, home: &Path, local: &Store, first: Option<First>, quick: bool) -> Result<Outcome, SyncError> {
    run_cancellable(s, home, local, first, quick, &CancelToken::new())
}

/// [`run`] that stops when `cancel` turns. It looks before each round, each file and each page it
/// would send, and never after the shared copy was committed, so a cancel leaves the shared notes
/// and this device's saved state exactly as they were (files and pages already uploaded are
/// harmless: nothing refers to them until the manifest is written). Returns [`CANCELLED`] as the
/// error message; a cancelled round is not a failure and doesn't count in the Sync health record.
pub fn run_cancellable(s: &SyncSettings, home: &Path, local: &Store, first: Option<First>, quick: bool, cancel: &CancelToken) -> Result<Outcome, SyncError> {
    let _log = crate::diag::begin(home, s);
    let started = begin(s, first, quick);
    let remote = connect(s, home, &super::device_id(home), quick);
    let (r, skew) = match &remote {
        Ok(rm) => {
            let r = round(rm.as_ref(), s, home, local, first, quick, cancel);
            // the daily clean-up (not when closing the app: it would hold the window up)
            if let (false, Ok(Outcome::Synced { store, .. })) = (quick, &r) {
                super::maint::auto_clean_up(rm.as_ref(), s, home, local, store);
            }
            (r, rm.clock_skew())
        }
        Err(e) => (Err(e.clone()), None),
    };
    finish(s, home, &r, started, skew);
    r
}

/// The same round through a given remote (the fault-injection tests wrap one).
#[cfg(test)]
pub(super) fn run_on(remote: &dyn Remote, s: &SyncSettings, home: &Path, local: &Store, first: Option<First>, quick: bool) -> Result<Outcome, SyncError> {
    let _log = crate::diag::begin(home, s);
    let started = begin(s, first, quick);
    let r = round(remote, s, home, local, first, quick, &CancelToken::new());
    finish(s, home, &r, started, remote.clock_skew());
    r
}

fn begin(s: &SyncSettings, first: Option<First>, quick: bool) -> std::time::Instant {
    take_retries();
    crate::diag::event(
        "start",
        &format!(
            "via={} quick={quick} first={}",
            crate::diag::via_name(s.via),
            first.map_or("none", |f| if f == First::Merge { "merge" } else { "use-shared" })
        ),
    );
    std::time::Instant::now()
}

fn finish(s: &SyncSettings, home: &Path, r: &Result<Outcome, SyncError>, started: std::time::Instant, skew: Option<i64>) {
    let ms = started.elapsed().as_millis();
    let retries = take_retries();
    let mut h = health::load(home);
    h.via = crate::diag::via_name(s.via).into();
    h.last_try = now_secs();
    h.last_ms = ms as u64;
    h.retries = retries;
    if skew.is_some() {
        h.skew_secs = skew;
    }
    match r {
        Ok(Outcome::Synced { up, down, problem, changed, conflicts, failed, .. }) => {
            crate::diag::event("done", &format!("up={up} down={down} changed={changed} conflict_copies={conflicts} retries={retries} ms={ms}"));
            if let Some(p) = problem {
                crate::diag::event("files-incomplete", p);
            }
            if let Some(k) = skew.filter(|k| k.abs() > 120) {
                crate::diag::event("clock-skew", &format!("server_minus_device_s={k}"));
            }
            h = Health {
                last_ok: h.last_try,
                fails: 0,
                kind: None,
                error: String::new(),
                up: *up,
                down: *down,
                failed_files: failed.clone(),
                conflicts: *conflicts,
                ..h
            };
        }
        Ok(Outcome::AskFirst { pages }) => crate::diag::event("ask-first", &format!("shared_pages={pages} ms={ms}")),
        // stopped on purpose (closing the app): nothing went wrong, so nothing for the Sync health record
        Err(e) if is_cancelled(&e.msg) => {
            crate::diag::event("cancelled", &format!("retries={retries} ms={ms}"));
            return;
        }
        Err(e) => {
            crate::diag::event("error", &format!("{e} kind={:?} retries={retries} ms={ms}", e.kind));
            h.fails = h.fails.saturating_add(1);
            h.kind = Some(e.kind);
            h.error = e.msg.clone();
        }
    }
    health::save(home, &h);
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Pages and sections kept twice by this round ("… (other device)") that this device didn't have yet.
fn conflict_copies(local: &Store, merged: &Store) -> usize {
    let had: HashSet<u64> = local.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).map(|p| p.id).collect();
    let pages = merged.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).filter(|p| p.other_of.is_some() && !had.contains(&p.id)).count();
    let sections = |s: &Store| s.notebooks.iter().flat_map(|n| &n.sections).filter(|x| x.name.ends_with("(other device)")).count();
    pages + sections(merged).saturating_sub(sections(local))
}

fn round(remote: &dyn Remote, s: &SyncSettings, home: &Path, local: &Store, first: Option<First>, quick: bool, cancel: &CancelToken) -> SResult<Outcome> {
    // closing the app: the files get about 10 s in all, the rest go next time
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let base: Option<Base> = std::fs::read(home.join(BASE_FILE)).ok().and_then(|b| serde_json::from_slice::<Base>(&b).ok()).filter(|b| b.target == s.target());
    let files = home.join("files");
    // files that wouldn't go up or down this round: tried once, reported, and the notes still sync
    let mut failed: Vec<(String, SyncError)> = vec![];
    // the connection went away during a file: no more files this round (each would wait through its
    // retries), but the notes themselves still get their chance
    let mut offline = false;
    // sent in an earlier try of this round: not sent again when another device wrote in between
    let mut sent_files: HashSet<String> = HashSet::new();
    let mut sent_pages: HashMap<u64, String> = HashMap::new();
    // the per-page op logs (where the shared copy can keep them)
    let mut oplogs: Option<LogRound> = remote.keeps_logs().then(|| LogRound::new(home, &super::device_id(home), &s.target(), quick));

    // Several tries: if another device writes in between, fetch its version and merge again.
    for attempt in 0..4 {
        stop_if_cancelled(cancel)?;
        let known = base.as_ref().map(|b| b.tag.as_str()).filter(|t| !t.is_empty());
        let shared: Option<SharedState> = match remote.get_library(known)? {
            Got::Same => Some(SharedState::unchanged_since(base.as_ref())?),
            Got::Data(bytes, tag) => {
                let manifest = parse_manifest_v2(&bytes)?;
                Some(hydrate_v2(remote, manifest, base.as_ref(), tag)?)
            }
            Got::Missing => {
                // Seamless one-time migration from legacy v1 `notes.json` if present.
                match remote.get_legacy_notes(None)? {
                    Got::Missing => None,
                    Got::Same => None,
                    Got::Data(bytes, _) => {
                        let (store, v1_files) = parse_shared_v1(&bytes)?;
                        let legacy_locked = storage::has_unmanifested_locked_section(&store);
                        Some(SharedState {
                            store,
                            files: v1_files,
                            page_hashes: HashMap::new(),
                            legacy_locked,
                            tag: None, // library.json does not exist yet
                            from_v1: true,
                            stale: false,
                            logs: None,
                        })
                    }
                }
            }
        };

        // per page, the op logs merge what they can explain; both sides of the three-way merge get that
        let (local_v, shared_v) = match &mut oplogs {
            Some(lr) => lr.prepare(remote, local, shared.as_ref().map(|sh| &sh.store), shared.as_ref().and_then(|sh| sh.logs.as_ref()))?,
            None => (local.clone(), shared.as_ref().map(|sh| sh.store.clone())),
        };
        let empty = Store { notebooks: vec![], trash: vec![], study: HashMap::new() };
        let mut merged = match (&shared, &base, first) {
            (None, _, _) => local_v.clone(),
            (Some(sh), _, Some(First::UseShared)) => sh.store.clone(),
            (Some(sh), Some(b), _) => merge(&b.store, &local_v, shared_v.as_ref().unwrap_or(&sh.store))?,
            (Some(sh), None, Some(First::Merge)) => merge(&empty, &local_v, shared_v.as_ref().unwrap_or(&sh.store))?,
            (Some(sh), None, None) => {
                // the untouched sample notebook isn't "this device's notes": the synced ones simply replace it
                if has_notes(local) && !untouched_sample(local) {
                    return Ok(Outcome::AskFirst { pages: sh.store.notebooks.iter().flat_map(|n| &n.sections).map(|s| s.pages.len()).sum() });
                }
                sh.store.clone()
            }
        };
        tidy(&mut merged);
        stop_if_cancelled(cancel)?;
        // record the merged notes in the logs and send this device's changed log files
        let log_map: Option<LogMap> = match &mut oplogs {
            Some(lr) => Some(lr.finish(remote, &merged)?),
            None => shared.as_ref().and_then(|sh| sh.logs.clone()),
        };

        // Compute referenced attachments so we never upload local orphan files.
        let referenced = storage::store_files(&merged);
        let merged_legacy_locked = storage::has_unmanifested_locked_section(&merged)
            || shared.as_ref().is_some_and(|sh| sh.legacy_locked && storage::has_unmanifested_locked_section(&sh.store));
        let mut have: Vec<String> = shared.as_ref().map(|sh| sh.files.clone()).unwrap_or_default();
        let mut have_set: HashSet<String> = have.iter().cloned().collect();
        let (mut up, mut down) = (0, 0);

        // Upload referenced attachments first so other devices never see pages pointing to missing files.
        for f in list_files(&files) {
            stop_if_cancelled(cancel)?;
            if !referenced.contains(&f) {
                continue;
            }
            if have_set.contains(&f) || failed.iter().any(|(n, _)| *n == f) {
                continue;
            }
            if s.max_recording_mb > 0 && f.ends_with(".wav") && std::fs::metadata(files.join(&f)).is_ok_and(|m| m.len() > s.max_recording_mb as u64 * 1_000_000)
            {
                continue;
            }
            if sent_files.contains(&f) {
                have_set.insert(f.clone());
                have.push(f);
                continue;
            }
            if offline {
                failed.push((f, SyncError::new(ErrKind::Offline, crate::tr("Not sent: the connection went away."))));
                continue;
            }
            match remote.put_file(&f, &files.join(&f)) {
                Ok(()) => {
                    sent_files.insert(f.clone());
                    have_set.insert(f.clone());
                    have.push(f);
                    up += 1;
                }
                Err(e) => {
                    crate::diag::event("upload-failed", &format!("file={f} kind={:?} {e}", e.kind));
                    offline |= e.kind == ErrKind::Offline;
                    failed.push((f, e))
                }
            }
            if quick && (!failed.is_empty() || std::time::Instant::now() > deadline) {
                break;
            }
        }

        // Download missing attachments (skip during quick exit sync).
        for f in have.iter().filter(|_| !quick && !offline) {
            stop_if_cancelled(cancel)?;
            if !safe_name(f) || files.join(f).exists() || failed.iter().any(|(n, _)| n == f) {
                continue;
            }
            match remote.get_file(f, &files.join(f)) {
                Ok(true) => down += 1,
                Ok(false) => {}
                Err(e) => {
                    crate::diag::event("download-failed", &format!("file={f} kind={:?} {e}", e.kind));
                    let gone = e.kind == ErrKind::Offline;
                    failed.push((f.clone(), e));
                    if gone {
                        offline = true;
                        break;
                    }
                }
            }
        }

        // Safe remote attachment GC: only prune files that are unreferenced in `merged`,
        // already known in `base.files` (so never racing another device's fresh upload),
        // and only when no unmanifested legacy v0 locked section exists anywhere.
        let mut pruned_files: Vec<String> = vec![];
        if !quick && !merged_legacy_locked {
            if let Some(b) = &base {
                let base_files: HashSet<&str> = b.files.iter().map(String::as_str).collect();
                have.retain(|f| {
                    let drop_it = !referenced.contains(f) && base_files.contains(f.as_str());
                    if drop_it {
                        pruned_files.push(f.clone());
                    }
                    !drop_it
                });
            }
        }
        have.sort();
        have.dedup();

        // Split merged store into library stubs + per-page payloads and upload only changed pages.
        let (library, merged_pages) = split_store(&merged)?;
        let merged_page_hashes: HashMap<u64, String> = merged_pages.iter().map(|(&id, (h, _))| (id, h.clone())).collect();
        let remote_hashes = shared.as_ref().map(|sh| &sh.page_hashes);

        let need_write = shared.as_ref().is_none_or(|sh| {
            sh.from_v1
                || sh.stale
                || sh.files != have
                || sh.page_hashes != merged_page_hashes
                || sh.legacy_locked != merged_legacy_locked
                || sh.logs != log_map
                || canon(&sh.store) != canon(&merged)
        });

        let tag = if !need_write {
            shared.as_ref().and_then(|sh| sh.tag.clone()).unwrap_or_default()
        } else {
            for (&id, (h, bytes)) in &merged_pages {
                stop_if_cancelled(cancel)?;
                let already_remote = remote_hashes.and_then(|m| m.get(&id)) == Some(h);
                let already_sent = sent_pages.get(&id) == Some(h);
                if already_remote || already_sent {
                    continue;
                }
                remote.put_page(id, bytes)?;
                sent_pages.insert(id, h.clone());
            }
            let manifest = RemoteManifest {
                format: FORMAT,
                library,
                page_hashes: merged_page_hashes.clone(),
                files: have.clone(),
                legacy_locked: merged_legacy_locked,
                logs: log_map.clone(),
            };
            let bytes = serde_json::to_vec(&manifest).map_err(|e| e.to_string())?;
            let expect = shared.as_ref().and_then(|sh| sh.tag.as_deref());
            match remote.put_library(&bytes, expect)? {
                Put::Done(t) => t,
                Put::Changed => {
                    crate::diag::event("retry", &format!("attempt={} reason=shared-copy-changed", attempt + 1));
                    continue;
                }
            }
        };

        // Best-effort remote cleanup AFTER `library.json` has been committed.
        if !quick {
            for f in &pruned_files {
                let _ = remote.delete_file(f);
            }
            if let Some(sh) = &shared {
                for &old_id in sh.page_hashes.keys() {
                    if !merged_page_hashes.contains_key(&old_id) {
                        let _ = remote.delete_page(old_id);
                    }
                }
            }
        }
        // the history of pages gone for good (or now locked) goes with them
        for name in oplogs.as_mut().map(LogRound::take_purge).unwrap_or_default() {
            let _ = remote.delete_log(&name);
        }

        let b = serde_json::to_vec(&Base {
            target: s.target(),
            tag,
            files: have,
            page_hashes: merged_page_hashes,
            legacy_locked: merged_legacy_locked,
            logs: log_map,
            store: merged.clone(),
        })
        .map_err(|e| e.to_string())?;
        let logs = Box::new(oplogs.as_mut().map(LogRound::take_pending).unwrap_or_default());
        let problem = failed.first().map(|(f, e)| tf!("{n} file(s) couldn't be synced this time (first: {f}: {e}).", n = failed.len(), f = f, e = e));
        let changed = canon(&merged) != canon(local);
        let conflicts = conflict_copies(local, &merged) + oplogs.as_ref().map_or(0, LogRound::kept_both);
        let failed = failed.into_iter().map(|(f, _)| f).collect();
        return Ok(Outcome::Synced { store: merged, up, down, base: PendingBase { base: b, logs }, problem, changed, conflicts, failed });
    }
    Err(SyncError::new(ErrKind::Busy, crate::tr("Another device kept syncing at the same moment — trying again shortly.")))
}

pub(super) fn parse_manifest_v2(bytes: &[u8]) -> SResult<RemoteManifest> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| damaged())?;
    if v.get("format").and_then(Value::as_u64).unwrap_or(0) > FORMAT {
        return Err(SyncError::new(ErrKind::Damaged, crate::tr("The synced notes come from a newer Leaf Notes — update this app to keep syncing.")));
    }
    serde_json::from_value::<RemoteManifest>(v)
        .map_err(|e| SyncError::new(ErrKind::Damaged, tf!("The synced notes couldn't be read ({e}), so nothing was changed.", e = e)))
}

fn parse_shared_v1(bytes: &[u8]) -> SResult<(Store, Vec<String>)> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| damaged())?;
    if v.get("format").and_then(Value::as_u64).unwrap_or(0) > FORMAT {
        return Err(SyncError::new(ErrKind::Damaged, crate::tr("The synced notes come from a newer Leaf Notes — update this app to keep syncing.")));
    }
    let store: Store = serde_json::from_value(v.get("store").cloned().unwrap_or(Value::Null))
        .map_err(|e| SyncError::new(ErrKind::Damaged, tf!("The synced notes couldn't be read ({e}), so nothing was changed.", e = e)))?;
    let files = v.get("files").and_then(Value::as_array).map(|a| a.iter().filter_map(|f| f.as_str().map(String::from)).collect()).unwrap_or_default();
    Ok((store, files))
}

/// Still exactly the sample notebook a new install starts with.
fn untouched_sample(s: &Store) -> bool {
    let texts = |s: &Store| {
        let mut v: Vec<String> =
            s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|x| &x.pages).map(|p| format!("{}\n{}", p.plain_text(), p.strokes.len())).collect();
        v.sort();
        v
    };
    s.trash.is_empty() && texts(s) == texts(&crate::model::sample())
}

fn has_notes(s: &Store) -> bool {
    s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).any(|p| {
        !p.blocks.is_empty()
            || !p.strokes.is_empty()
            || p.cards.iter().any(|c| !c.front.is_empty())
            || (!p.title.trim().is_empty() && p.title != "Untitled page")
    })
}

pub(super) fn list_files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .filter(|n| safe_name(n) && !n.ends_with(".part") && !n.ends_with(".tmp"))
        .collect();
    v.sort();
    v
}

pub fn same(a: &Store, b: &Store) -> bool {
    canon(a) == canon(b)
}

/// What is waiting to go out from this device (for the Sync health panel).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Queue {
    /// This device has synced with the place in the settings before.
    pub synced_before: bool,
    /// Pages changed, added or removed here since the last sync.
    pub pages: usize,
    /// Notebooks, sections, Recently deleted or study progress changed.
    pub library: bool,
    /// Attachments not in the shared copy yet, and their size.
    pub files: usize,
    pub bytes: u64,
    /// Recordings that stay on this device (over the size limit in the settings).
    pub kept_here: usize,
    /// Big uploads that stopped part way and will carry on.
    pub unfinished: Vec<Unfinished>,
}

/// Compare the notes here (`local`, as they would be synced: locked sections sealed) with the
/// last state this device and the shared copy agreed on. Reads the data folder only; no network.
pub fn queue(s: &SyncSettings, home: &Path, local: &Store) -> Queue {
    let base: Option<Base> = std::fs::read(home.join(BASE_FILE)).ok().and_then(|b| serde_json::from_slice::<Base>(&b).ok()).filter(|b| b.target == s.target());
    let target = s.target();
    let unfinished: Vec<Unfinished> = unfinished(home).into_iter().filter(|u| u.target == target).collect();
    let Ok((library, pages)) = split_store(local) else { return Queue { unfinished, ..Default::default() } };
    let referenced = storage::store_files(local);
    let have: HashSet<&str> = base.as_ref().map(|b| b.files.iter().map(String::as_str).collect()).unwrap_or_default();
    let dir = home.join("files");
    let (mut files, mut bytes, mut kept_here) = (0, 0, 0);
    for f in list_files(&dir).into_iter().filter(|f| referenced.contains(f) && !have.contains(f.as_str())) {
        let len = std::fs::metadata(dir.join(&f)).map(|m| m.len()).unwrap_or(0);
        if s.max_recording_mb > 0 && f.ends_with(".wav") && len > s.max_recording_mb as u64 * 1_000_000 {
            kept_here += 1;
        } else {
            files += 1;
            bytes += len;
        }
    }
    let Some(b) = base else {
        return Queue { synced_before: false, pages: pages.len(), library: true, files, bytes, kept_here, unfinished };
    };
    let changed = pages.iter().filter(|(id, (h, _))| b.page_hashes.get(id) != Some(h)).count();
    let removed = b.page_hashes.keys().filter(|id| !pages.contains_key(id)).count();
    let base_library = split_store(&b.store).map(|(l, _)| canon(&l)).ok();
    Queue { synced_before: true, pages: changed + removed, library: base_library != Some(canon(&library)), files, bytes, kept_here, unfinished }
}

#[cfg(test)]
mod shared_state_tests {
    use super::*;

    #[test]
    fn unchanged_without_a_base_is_a_typed_error() {
        assert!(matches!(SharedState::unchanged_since(None), Err(StateError::MissingBase)));
        let e = String::from(StateError::MissingBase);
        assert!(e.contains("Your notes on this device are safe"), "{e}");
    }

    #[test]
    fn unchanged_hands_back_the_saved_base() {
        let base = Base {
            target: "t".into(),
            tag: "tag-1".into(),
            files: vec!["a.png".into()],
            page_hashes: HashMap::new(),
            legacy_locked: false,
            logs: None,
            store: sample(),
        };
        let s = SharedState::unchanged_since(Some(&base)).expect("a base");
        assert_eq!((s.tag.as_deref(), s.files.as_slice(), s.from_v1), (Some("tag-1"), &["a.png".to_string()][..], false));
        assert_eq!(s.store.notebooks.len(), base.store.notebooks.len());
    }
}
