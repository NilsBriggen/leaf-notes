//! The op logs in a sync round (0.9.0). See oplog.rs for the merge itself.
//!
//! In the shared copy each device keeps one file per page, `logs/{page}.{device}.json`, and only
//! ever writes its own: two devices never contend for a log (`library.json` still has its
//! compare-and-swap, as before). `library.json` names every file with a hash (`logs`), so a round
//! only reads the files that changed since this device last saw them. On this device the merged log
//! of each page lives in `oplog/{page}.json`, and `oplog/index.json` remembers the page and the files
//! as of the last round.
//!
//! A round, per page that changed anywhere:
//!
//! 1. read the other devices' new files into this device's log;
//! 2. if the log explains the shared copy's page (it shows exactly that page), record this device's
//!    edits against the log as it was before (their `prev` are what this device saw), and give both
//!    sides of the three-way merge the page the merged log shows: the merge finds nothing to fight
//!    over, and two offline devices' edits to the same page both stay, paragraph by paragraph;
//! 3. otherwise (a page written by an older version, or this device has no log of the page yet: the
//!    migration of existing notes) the three-way merge does what it always did;
//! 4. after the merge, record what the merged page is against the log (so the log always shows the
//!    page as saved), compact this device's file once every device acknowledged enough, and send
//!    the file if it changed.
//!
//! The local logs and the index are written with the sync state (`PendingBase`), after the notes
//! are saved: a log ahead of the notes would make the next round record an undo of other devices' edits.
use super::merge::canon;
use super::oplog::{materialize, page_of, record, Clock, Hlc, NoteLog};
use super::remote::{hash, Remote};
use super::retry::SResult;
use crate::model::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// This device's logs, next to the notes.
pub const LOG_DIR: &str = "oplog";
const INDEX_FILE: &str = "index.json";
/// A device file with more ops than this is compacted (once acknowledged).
pub const COMPACT_AT: usize = 256;
/// Raw history kept on this device behind a snapshot, for point-in-time restore.
pub const HISTORY_MS: u64 = 30 * 86_400_000;

/// page → device → hash of that device's file, as `library.json` names them.
pub type LogMap = BTreeMap<u64, BTreeMap<String, String>>;

/// Local log files to write (path, bytes), and to remove.
pub type LogWrites = (Vec<(PathBuf, Vec<u8>)>, Vec<PathBuf>);

/// One device's file of one page in the shared copy.
#[derive(Clone, Serialize, Deserialize)]
pub struct DeviceFile {
    pub v: u32,
    pub note: u64,
    pub device: String,
    /// Wall time of the newest op in it (ms): when the device last wrote this page.
    #[serde(default)]
    pub written_ms: u64,
    pub log: NoteLog,
}

pub fn log_name(page: u64, device: &str) -> String {
    format!("{page}.{device}.json")
}

/// `{page}.{device}.json` → (page, device).
pub fn parse_log_name(name: &str) -> Option<(u64, String)> {
    let (page, rest) = name.strip_suffix(".json")?.split_once('.')?;
    (!rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric())).then(|| Some((page.parse().ok()?, rest.to_string())))?
}

pub fn parse_device_file(bytes: &[u8]) -> Option<DeviceFile> {
    serde_json::from_slice::<DeviceFile>(bytes).ok().filter(|f| f.v == 1)
}

pub fn device_file_bytes(note: u64, device: &str, log: &NoteLog) -> Vec<u8> {
    let written_ms = log.ops.keys().filter(|id| id.1 == device).map(|id| id.0 .0).max().unwrap_or(0);
    serde_json::to_vec(&DeviceFile { v: 1, note, device: device.to_string(), written_ms, log: log.clone() }).unwrap_or_default()
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Entry {
    /// The page as saved after the last round (hash of its JSON, as in `page_hashes`).
    #[serde(default)]
    hash: String,
    /// The files of the shared copy as this device last read them.
    #[serde(default)]
    remote: BTreeMap<String, String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    #[serde(default)]
    target: String,
    #[serde(default)]
    clock: Hlc,
    #[serde(default)]
    pages: BTreeMap<u64, Entry>,
}

pub fn log_path(home: &Path, page: u64) -> PathBuf {
    home.join(LOG_DIR).join(format!("{page}.json"))
}

/// This device's log of a page (empty if it has none, or it can't be read).
pub fn load_log(home: &Path, page: u64) -> NoteLog {
    match std::fs::read(log_path(home, page)) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
            crate::diag::event("oplog-unreadable", &format!("page={page} {e}"));
            NoteLog::default()
        }),
        Err(_) => NoteLog::default(),
    }
}

/// The pages a log can hold: not in a locked section (open or not: a locked section's pages never
/// leave this device unencrypted, and neither does their history).
pub fn plain_pages(s: &Store) -> BTreeMap<u64, &Page> {
    s.notebooks
        .iter()
        .flat_map(|n| &n.sections)
        .filter(|x| x.lock.is_none())
        .flat_map(|x| &x.pages)
        .filter(|p| p.kind != PageKind::Locked)
        .map(|p| (p.id, p))
        .collect()
}

/// Pages in Recently deleted (on their own, or in a deleted section or notebook).
fn trashed_pages(s: &Store) -> BTreeSet<u64> {
    let mut out = BTreeSet::new();
    for t in &s.trash {
        let sections: Vec<&Section> = match &t.item {
            TrashItem::Page { page, .. } => {
                out.insert(page.id);
                vec![]
            }
            TrashItem::Section { section, .. } => vec![section],
            TrashItem::Notebook(n) => n.sections.iter().collect(),
        };
        for x in sections.into_iter().filter(|x| x.lock.is_none()) {
            out.extend(x.pages.iter().filter(|p| p.kind != PageKind::Locked).map(|p| p.id));
        }
    }
    out
}

fn page_hash(p: &Page) -> String {
    hash(&serde_json::to_vec(p).unwrap_or_default())
}

fn replace_page(s: &mut Store, page: &Page) {
    for n in &mut s.notebooks {
        for x in n.sections.iter_mut().filter(|x| x.lock.is_none()) {
            for p in x.pages.iter_mut().filter(|p| p.id == page.id && p.kind != PageKind::Locked) {
                *p = page.clone();
            }
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The logs' part of one sync round.
pub(super) struct LogRound {
    home: PathBuf,
    device: String,
    now_ms: u64,
    idx: Index,
    clock: Clock,
    /// This device's log per page plus the edits recorded this round (kept across tries).
    views: HashMap<u64, NoteLog>,
    /// Pages whose edits on this device were recorded this round (kept across tries).
    recorded: BTreeSet<u64>,
    /// Per try: the views with the other devices' files read in.
    full: BTreeMap<u64, NoteLog>,
    /// Per try: the files named in `library.json` (or found by listing `logs/`).
    named: LogMap,
    /// Per try: this device's file as read from the shared copy, per page.
    mine_there: HashMap<u64, NoteLog>,
    /// What goes to disk once the notes are saved.
    pending: Vec<(PathBuf, Vec<u8>)>,
    /// Per try: items two devices changed at once, kept twice (see oplog.rs).
    kept_both: usize,
    /// Per try: local logs of pages gone for good, removed once the notes are saved.
    dropped: Vec<PathBuf>,
    /// Per try: the shared copy's logs of pages gone for good.
    purge: Vec<String>,
    /// Closing the app: no first logs (they wait for the next round).
    quick: bool,
}

impl LogRound {
    pub(super) fn new(home: &Path, device: &str, target: &str, quick: bool) -> Self {
        let mut r = Self::at(home, device, target, now_ms());
        r.quick = quick;
        r
    }

    pub(super) fn at(home: &Path, device: &str, target: &str, now_ms: u64) -> Self {
        let mut idx: Index = std::fs::read(home.join(LOG_DIR).join(INDEX_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if idx.target != target {
            // another shared copy: what was read from the old one says nothing about this one
            for e in idx.pages.values_mut() {
                e.remote.clear();
            }
            idx.target = target.to_string();
        }
        let clock = Clock::new(idx.clock);
        LogRound {
            home: home.to_path_buf(),
            device: device.to_string(),
            now_ms,
            idx,
            clock,
            views: HashMap::new(),
            recorded: BTreeSet::new(),
            full: BTreeMap::new(),
            named: LogMap::new(),
            mine_there: HashMap::new(),
            pending: vec![],
            kept_both: 0,
            dropped: vec![],
            purge: vec![],
            quick: false,
        }
    }

    /// Blocks, strokes, cards or recordings two devices changed at once that this try kept twice.
    pub(super) fn kept_both(&self) -> usize {
        self.kept_both
    }

    fn view(&mut self, page: u64) -> &mut NoteLog {
        let home = &self.home;
        self.views.entry(page).or_insert_with(|| load_log(home, page))
    }

    /// The files of the shared copy: as `library.json` names them, or (written by an older version,
    /// which drops the list) found by listing `logs/`, keyed by size.
    fn discover(remote: &dyn Remote, named: Option<&LogMap>) -> SResult<LogMap> {
        if let Some(m) = named {
            return Ok(m.clone());
        }
        let mut out = LogMap::new();
        for (name, size) in remote.list_logs()?.unwrap_or_default() {
            if let Some((page, dev)) = parse_log_name(&name) {
                out.entry(page).or_default().insert(dev, format!("size:{}", size.unwrap_or(0)));
            }
        }
        Ok(out)
    }

    /// Steps 1–3: read the other devices' files, record this device's edits, and hand back the
    /// two sides for the three-way merge (pages the logs explain replaced by what the logs show).
    pub(super) fn prepare(&mut self, remote: &dyn Remote, local: &Store, shared: Option<&Store>, named: Option<&LogMap>) -> SResult<(Store, Option<Store>)> {
        self.full.clear();
        self.mine_there.clear();
        self.kept_both = 0;
        self.named = Self::discover(remote, named)?;
        let mut local_out = local.clone();
        let mut shared_out = shared.cloned();
        let local_pages = plain_pages(local);
        let shared_pages = shared.map(plain_pages).unwrap_or_default();
        let mut ids: BTreeSet<u64> = local_pages.keys().chain(shared_pages.keys()).copied().collect();
        ids.extend(self.named.keys());
        ids.extend(self.idx.pages.keys());
        let mut replaced = 0;
        for id in ids {
            let entry = self.idx.pages.get(&id).cloned();
            let lh = local_pages.get(&id).map(|p| page_hash(p));
            let sh = shared_pages.get(&id).map(|p| page_hash(p));
            let files = self.named.get(&id).cloned().unwrap_or_default();
            let changed = match &entry {
                None => true,
                Some(e) => lh.unwrap_or_default() != e.hash || sh.unwrap_or_default() != e.hash || files.iter().any(|(d, h)| e.remote.get(d) != Some(h)),
            };
            if !changed {
                continue;
            }
            let known = entry.map(|e| e.remote).unwrap_or_default();
            let mut full = self.view(id).clone();
            for (dev, h) in &files {
                if known.get(dev) == Some(h) && !full.ops.is_empty() {
                    continue;
                }
                match remote.get_log(&log_name(id, dev))? {
                    Some(b) => match parse_device_file(&b).filter(|f| f.note == id) {
                        Some(f) => {
                            self.clock.observe(f.log.max_hlc());
                            full.ingest(&f.log);
                            if *dev == self.device {
                                self.mine_there.insert(id, f.log);
                            }
                        }
                        None => crate::diag::event("oplog-damaged", &format!("page={id} device={dev}")),
                    },
                    None => crate::diag::event("oplog-missing", &format!("page={id} device={dev}")),
                }
            }
            let has_log = !self.view(id).ops.is_empty() || !self.view(id).snaps.is_empty();
            let shows = page_of(&full.state(None), id);
            let explained = match (shared_pages.get(&id), &shows) {
                (Some(sp), Some(m)) => canon(*sp) == canon(m),
                (None, _) => true,
                (Some(_), None) => false,
            };
            if has_log {
                // this device's edits since the last round, against what it saw then
                let now = self.now_ms;
                let device = self.device.clone();
                let mut clock = self.clock;
                let view = self.view(id);
                let ops = record(view, id, local_pages.get(&id).copied(), &device, &mut clock, now);
                let any = !ops.is_empty();
                for op in ops {
                    view.insert(op.clone());
                    full.insert(op);
                }
                if any {
                    self.recorded.insert(id);
                }
                self.clock = clock;
                if explained {
                    let st = full.state(None);
                    let shown = materialize(&st, id);
                    if shown.field_conflicts > 0 {
                        // two devices set the same field (a title, …) to different values at once, and a
                        // field shows only one: leave the page to the three-way merge, which keeps the
                        // other device's version as a copy, so neither value is lost
                        crate::diag::event("oplog-field-conflict", &format!("page={id} fields={}", shown.field_conflicts));
                    } else if let Some(m) = shown.page.and_then(|v| serde_json::from_value::<Page>(v).ok()).filter(|_| shown.alive) {
                        self.kept_both += shown.siblings;
                        if local_pages.contains_key(&id) {
                            replace_page(&mut local_out, &m);
                        }
                        if let Some(s) = shared_out.as_mut().filter(|_| shared_pages.contains_key(&id)) {
                            replace_page(s, &m);
                        }
                        replaced += 1;
                    }
                } else {
                    crate::diag::event("oplog-not-explained", &format!("page={id}"));
                }
            }
            self.full.insert(id, full);
        }
        if replaced > 0 {
            crate::diag::event("oplog-merged", &format!("pages={replaced}"));
        }
        Ok((local_out, shared_out))
    }

    /// Step 4: record the merged notes, compact, send this device's changed files. Returns the
    /// files for `library.json`.
    pub(super) fn finish(&mut self, remote: &dyn Remote, merged: &Store) -> SResult<LogMap> {
        let merged_pages = plain_pages(merged);
        let trashed = trashed_pages(merged);
        let mut ids: BTreeSet<u64> = self.full.keys().copied().collect();
        for (id, p) in &merged_pages {
            if self.idx.pages.get(id).is_none_or(|e| e.hash != page_hash(p)) {
                ids.insert(*id);
            }
        }
        let mut out = self.named.clone();
        let mut sent = 0;
        self.pending.clear();
        self.dropped.clear();
        self.purge.clear();
        // (a copy: a try that doesn't get to write library.json must leave the index as it was)
        let mut idx = Index { target: self.idx.target.clone(), clock: self.idx.clock, pages: self.idx.pages.clone() };
        for id in ids {
            let target = merged_pages.get(&id).copied();
            if target.is_none() && !trashed.contains(&id) {
                // gone for good (not even in Recently deleted), or now in a locked section: its
                // history goes too, here and in the shared copy (once library.json stops naming it)
                self.full.remove(&id);
                self.views.remove(&id);
                for dev in out.remove(&id).unwrap_or_default().into_keys() {
                    self.purge.push(log_name(id, &dev));
                }
                idx.pages.remove(&id);
                self.dropped.push(log_path(&self.home, id));
                continue;
            }
            let no_log_yet = !self.named.contains_key(&id) && self.views.get(&id).is_none_or(|v| v.ops.is_empty() && v.snaps.is_empty());
            if self.quick && no_log_yet && !self.full.get(&id).is_some_and(|f| !f.ops.is_empty()) {
                // closing the app: the first log of a page (the migration) waits for the next round
                continue;
            }
            let mut full = match self.full.remove(&id) {
                Some(f) => f,
                None => self.view(id).clone(),
            };
            let mut clock = self.clock;
            let ops = record(&full, id, target, &self.device, &mut clock, self.now_ms);
            let wrote = !ops.is_empty() || self.recorded.contains(&id);
            for op in ops {
                full.insert(op);
            }
            let seen = full.seen();
            full.acks.insert(self.device.clone(), seen);
            let mut file = full.file_for(&self.device);
            let mut compacted = false;
            if file.ops.len() > COMPACT_AT {
                let f = full.acked_frontier();
                if let Some(s) = full.compact(&f, &self.device, clock.tick(self.now_ms)) {
                    full.snaps.insert(s.id(), s);
                    full.normalize();
                    full.trim(Some(self.now_ms.saturating_sub(HISTORY_MS)));
                    file = full.file_for(&self.device);
                    compacted = true;
                    crate::diag::event("oplog-compacted", &format!("page={id} kept={}", file.ops.len()));
                }
            }
            self.clock = clock;
            let mine_named = out.get(&id).and_then(|m| m.get(&self.device)).cloned();
            let has_any = !file.ops.is_empty() || mine_named.is_some() || compacted;
            let there_differs = self.mine_there.get(&id).is_some_and(|t| t.ops != file.ops || t.snaps != file.snaps);
            let lots = full.ops.len() > COMPACT_AT;
            if has_any && (wrote || compacted || mine_named.is_none() || there_differs || lots) {
                let bytes = device_file_bytes(id, &self.device, &file);
                let h = hash(&bytes);
                if mine_named.as_deref() != Some(h.as_str()) {
                    remote.put_log(&log_name(id, &self.device), &bytes)?;
                    sent += 1;
                }
                out.entry(id).or_default().insert(self.device.clone(), h);
            }
            let e = idx.pages.entry(id).or_default();
            // (a page in Recently deleted keeps its history, for restoring it)
            e.hash = target.map(page_hash).unwrap_or_default();
            e.remote = out.get(&id).cloned().unwrap_or_default();
            if let Ok(b) = serde_json::to_vec(&full) {
                self.pending.push((log_path(&self.home, id), b));
            }
        }
        out.retain(|id, _| merged_pages.contains_key(id) || trashed.contains(id));
        idx.clock = self.clock.last();
        if let Ok(b) = serde_json::to_vec(&idx) {
            self.pending.push((self.home.join(LOG_DIR).join(INDEX_FILE), b));
        }
        if sent > 0 || !self.purge.is_empty() {
            crate::diag::event("oplog-sent", &format!("files={sent} gone={}", self.purge.len()));
        }
        Ok(out)
    }

    /// The local logs and the index to write, and the local logs to remove, once the notes are saved.
    pub(super) fn take_pending(&mut self) -> LogWrites {
        (std::mem::take(&mut self.pending), std::mem::take(&mut self.dropped))
    }

    /// Logs of pages gone for good, to remove from the shared copy once `library.json` stopped naming them.
    pub(super) fn take_purge(&mut self) -> Vec<String> {
        std::mem::take(&mut self.purge)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_names_go_both_ways_and_refuse_odd_ones() {
        assert_eq!(parse_log_name(&log_name(42, "ab12cd34")), Some((42, "ab12cd34".to_string())));
        assert_eq!(parse_log_name("42.json"), None);
        assert_eq!(parse_log_name("x.ab.json"), None);
        assert_eq!(parse_log_name("42.a/b.json"), None);
        assert_eq!(parse_log_name("42.ab.json.part"), None);
    }
}
