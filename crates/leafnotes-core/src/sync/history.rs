//! Point-in-time restore (0.9.0): a page as it was at any moment its op log still covers, and pages
//! the clean-up moved to the shared copy's trash (two-phase delete, see maint.rs).
//!
//! Restoring never overwrites anything: the page comes back as a copy ("… (restored)") next to the
//! page it was, or in its old section, so whatever the page holds now stays too. The copy is an
//! ordinary new page and syncs as one.
//!
//! The history is the page's op log: this device's (`oplog/{page}.json`), or that together with every
//! device's file in the shared copy, read in memory (a device's own log is what it records its edits
//! against, so other devices' ops never go into it outside a sync round). Exact points go back to the
//! last compaction on this device (`earliest_ms`).
use super::logsync::{load_log, parse_device_file, parse_log_name};
use super::oplog::{page_of, NoteLog};
use super::remote::{connect, Area, Remote};
use super::retry::{ErrKind, SResult, SyncError};
use super::settings::SyncSettings;
use crate::model::*;
use crate::{tf, tr};
use std::collections::BTreeMap;
use std::path::Path;

/// One moment the page changed: when (ms), on which devices, and how many changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestorePoint {
    pub at_ms: u64,
    pub devices: Vec<String>,
    pub changes: usize,
}

/// What a page's log offers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    pub page: u64,
    /// Oldest first.
    pub points: Vec<RestorePoint>,
    /// No exact restore point before this moment (compacted); 0: from the beginning.
    pub earliest_ms: u64,
    /// The log says the page was deleted (it may still be in Recently deleted).
    pub deleted: bool,
}

/// The history `log` holds of `page` (the log comes from [`local_log`] or [`shared_log`]).
pub fn history_in(log: &NoteLog, page: u64) -> History {
    let mut by_ms: BTreeMap<u64, (Vec<String>, usize)> = BTreeMap::new();
    for id in log.ops.keys().filter(|id| id.0 .0 >= log.history_from_ms) {
        let e = by_ms.entry(id.0 .0).or_default();
        if !e.0.contains(&id.1) {
            e.0.push(id.1.clone());
        }
        e.1 += 1;
    }
    let st = log.state(None);
    History {
        page,
        points: by_ms.into_iter().map(|(at_ms, (devices, changes))| RestorePoint { at_ms, devices, changes }).collect(),
        earliest_ms: log.history_from_ms,
        deleted: !st.keys.is_empty() && !st.alive(),
    }
}

/// The history this device holds of `page`.
pub fn history(home: &Path, page: u64) -> History {
    history_in(&load_log(home, page), page)
}

/// `page` as it was at `at_ms`, from `log` (no disk, no network: a preview can call it for every point).
pub fn page_in(log: &NoteLog, page: u64, at_ms: u64) -> Result<Page, String> {
    if at_ms < log.history_from_ms {
        return Err(tr("The history of this page doesn't go back that far any more.").to_string());
    }
    page_of(&log.state(Some(at_ms)), page).ok_or_else(|| tr("The page didn't exist yet at that moment.").to_string())
}

/// `page` as it was at `at_ms`, from this device's history.
pub fn page_at(home: &Path, page: u64, at_ms: u64) -> Result<Page, String> {
    page_in(&load_log(home, page), page, at_ms)
}

/// This device's log of `page` with every device's file in the shared copy read in (in memory).
pub(super) fn shared_log_on(remote: &dyn Remote, home: &Path, page: u64) -> SResult<NoteLog> {
    let mut log = load_log(home, page);
    for (name, _) in remote.list_logs()?.unwrap_or_default() {
        if parse_log_name(&name).is_none_or(|(p, _)| p != page) {
            continue;
        }
        if let Some(f) = remote.get_log(&name)?.as_deref().and_then(parse_device_file).filter(|f| f.note == page) {
            log.ingest(&f.log);
        }
    }
    Ok(log)
}

/// This device's log of `page`, for [`history_in`] and [`page_in`] (reads one small file).
pub fn local_log(home: &Path, page: u64) -> NoteLog {
    load_log(home, page)
}

/// This device's log of `page` with every device's file in the shared copy read in (network: run it
/// off the window's thread). Fetched once, then [`history_in`] and [`page_in`] work on it offline.
pub fn shared_log(s: &SyncSettings, home: &Path, page: u64) -> Result<NoteLog, SyncError> {
    let remote = connect(s, home, &super::device_id(home), false)?;
    shared_log_on(remote.as_ref(), home, page)
}

/// The history of `page` across every device that synced it.
pub fn shared_history(s: &SyncSettings, home: &Path, page: u64) -> Result<History, SyncError> {
    let remote = connect(s, home, &super::device_id(home), false)?;
    Ok(history_in(&shared_log_on(remote.as_ref(), home, page)?, page))
}

/// `page` as it was at `at_ms`, from every device's history.
pub fn shared_page_at(s: &SyncSettings, home: &Path, page: u64, at_ms: u64) -> Result<Page, SyncError> {
    let remote = connect(s, home, &super::device_id(home), false)?;
    let log = shared_log_on(remote.as_ref(), home, page)?;
    page_in(&log, page, at_ms).map_err(|e| SyncError::new(ErrKind::Other, e))
}

/// The pages in the shared copy's trash (moved there by the clean-up, deleted for good by a later one).
pub fn shared_trash(s: &SyncSettings, home: &Path) -> Result<Vec<u64>, SyncError> {
    let remote = connect(s, home, &super::device_id(home), false)?;
    shared_trash_on(remote.as_ref())
}

pub(super) fn shared_trash_on(remote: &dyn Remote) -> SResult<Vec<u64>> {
    let mut ids: Vec<u64> = remote.list_trash(Area::Pages)?.unwrap_or_default().iter().filter_map(|(n, _)| n.strip_suffix(".json")?.parse().ok()).collect();
    ids.sort();
    Ok(ids)
}

/// A page from the shared copy's trash. It is moved back to `pages/` first (where nothing names
/// it, so a later clean-up moves it out again once the copy made from it has synced).
pub fn from_shared_trash(s: &SyncSettings, home: &Path, page: u64) -> Result<Page, SyncError> {
    let remote = connect(s, home, &super::device_id(home), false)?;
    from_shared_trash_on(remote.as_ref(), page)
}

pub(super) fn from_shared_trash_on(remote: &dyn Remote, page: u64) -> SResult<Page> {
    let missing = || SyncError::new(ErrKind::Other, tr("That page isn't in the shared copy's trash any more.").to_string());
    let bytes = match remote.get_page(page)? {
        Some(b) => b,
        None if remote.restore_blob(Area::Pages, &format!("{page}.json"))? => remote.get_page(page)?.ok_or_else(missing)?,
        None => return Err(missing()),
    };
    serde_json::from_slice(&bytes).map_err(|e| SyncError::new(ErrKind::Damaged, tf!("The synced notes couldn't be read ({e}), so nothing was changed.", e = e)))
}

fn reid(p: &mut Page) {
    p.id = new_id();
    p.other_of = None;
    for b in &mut p.blocks {
        b.id = new_id();
    }
    for s in &mut p.strokes {
        s.id = new_id();
    }
    for c in &mut p.cards {
        c.id = new_id();
    }
    for r in &mut p.recordings {
        r.id = new_id();
    }
}

/// Put `page` back into the notes as a new page "… (restored)": after the page it was, else in
/// the section it was deleted from, else at the end of the first section that isn't locked.
/// Returns the new page's id.
pub fn insert_restored(store: &mut Store, page: Page) -> Result<u64, String> {
    let original = page.id;
    let mut copy = page;
    reid(&mut copy);
    let title = if copy.title.trim().is_empty() { tr("Untitled page").to_string() } else { copy.title.clone() };
    copy.title = tf!("{title} (restored)", title = title);
    if copy.kind == PageKind::Locked {
        copy.kind = PageKind::Notes;
    }
    let id = copy.id;
    let open = |x: &Section| !x.sealed() && x.lock.is_none();
    // next to the page it was
    for n in &mut store.notebooks {
        for x in n.sections.iter_mut().filter(|x| open(x)) {
            if let Some(i) = x.pages.iter().position(|p| p.id == original) {
                x.pages.insert(i + 1, copy);
                return Ok(id);
            }
        }
    }
    // in the section it was deleted from
    let from = store.trash.iter().find_map(|t| match &t.item {
        TrashItem::Page { section, page, .. } if page.id == original => Some(*section),
        _ => None,
    });
    if let Some(sec) = from {
        if let Some(x) = store.notebooks.iter_mut().flat_map(|n| &mut n.sections).find(|x| x.id == sec && open(x)) {
            x.pages.push(copy);
            return Ok(id);
        }
    }
    match store.notebooks.iter_mut().flat_map(|n| &mut n.sections).find(|x| open(x)) {
        Some(x) => {
            x.pages.push(copy);
            Ok(id)
        }
        None => Err(tr("There is no section to put the page in.").to_string()),
    }
}

/// [`page_at`] and [`insert_restored`] in one: the page as it was at `at_ms`, back as a copy.
pub fn restore_at(store: &mut Store, home: &Path, page: u64, at_ms: u64) -> Result<u64, String> {
    let p = page_at(home, page, at_ms)?;
    insert_restored(store, p)
}
