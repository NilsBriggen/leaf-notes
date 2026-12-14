//! Where notes live on disk: `library.json` holds notebooks, sections, page titles and Recently
//! deleted; each page's content is its own file in `pages/`. A save only rewrites pages that
//! changed, so big notebooks stay fast, and a damaged file costs one page, not everything.
//! Before a changed page is overwritten, its previous version goes to `history/` (at most every
//! 10 minutes per page, the last 40 kept), so older versions can be brought back.
//!
//! A save goes through the write-ahead journal (`wal`): every file it changes is first written to
//! `journal.wal` as one transaction, then to its place. [`load`] replays a journal that a crash left
//! behind, so the notes are either as before the save or as after it. Files carry a `schema` version
//! (`migrate`): older ones are brought forward when read, newer ones are refused.
use crate::error::StorageError;
use crate::migrate;
use crate::model::*;
use crate::wal::{self, Op};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const LIBRARY: &str = "library.json";
/// The single-file format of earlier versions (read once, then kept as a backup).
const OLD_STORE: &str = "notebooks.json";
const HISTORY_EVERY: u64 = 600;
const HISTORY_KEEP: usize = 40;

/// What loading found.
pub enum Loaded {
    /// Nothing saved yet: a new install.
    Fresh,
    /// The notes, plus the titles of pages whose file couldn't be read (kept as empty pages).
    Store(Store, Vec<String>),
}

fn page_path(dir: &Path, id: u64) -> PathBuf {
    dir.join("pages").join(format!("{id}.json"))
}
fn history_path(dir: &Path, id: u64) -> PathBuf {
    dir.join("history").join(format!("{id}.jsonl"))
}

/// Set owner-only permissions (0o600) on Unix for private attachments and reports.
pub fn set_private_perms(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    let _ = path;
}

/// Write a file so that a crash, a dead battery or a pulled plug leaves either the old or the new
/// version, never an empty file: a temporary file, flushed to the disk, then renamed over the old
/// one (and the folder flushed, so the rename itself is kept).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    // a unique name: two writers (this app, a sync folder) never share a temporary file
    let tmp = path.with_extension(format!("{}.tmp", crate::model::new_id()));
    let done = (|| {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        // notes and settings (which hold secrets where there's no keyring) are for this user only
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done?;
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// A library file of any known version. `Ok(None)`: missing or unreadable. `Err`: it is from a
/// newer Leaf Notes, which must neither be loaded nor overwritten.
fn read_library(path: &Path) -> Result<Option<Store>, StorageError> {
    let Ok(bytes) = std::fs::read(path) else {
        return Ok(None);
    };
    match migrate::decode_library(&bytes) {
        Ok((store, _)) => Ok(Some(store)),
        Err(crate::error::FormatError::Newer { found, supported }) => Err(StorageError::Newer {
            path: path.to_path_buf(),
            found,
            supported,
        }),
        Err(_) => Ok(None),
    }
}

/// A page file as read.
enum PageRead {
    Page(Box<Page>),
    /// From a newer Leaf Notes (the format it names).
    Newer(u32),
    /// Missing, cut off or not a page.
    Damaged,
}

fn read_page(path: &Path) -> PageRead {
    let Ok(bytes) = std::fs::read(path) else {
        return PageRead::Damaged;
    };
    match migrate::decode_page(&bytes) {
        Ok((page, _)) => PageRead::Page(Box::new(page)),
        Err(crate::error::FormatError::Newer { found, .. }) => PageRead::Newer(found),
        Err(_) => PageRead::Damaged,
    }
}

/// A page without its content (what `library.json` keeps).
fn stub(p: &Page) -> Page {
    Page {
        id: p.id,
        title: p.title.clone(),
        created: p.created,
        level: p.level,
        paper: p.paper,
        blocks: vec![],
        strokes: vec![],
        recordings: vec![],
        kind: p.kind,
        cards: vec![],
        other_of: p.other_of,
    }
}

/// Load the notes, first putting back what a crash left in the journal (see [`wal::recover`]).
/// An unreadable or missing library falls back to its backup, then to the page files themselves;
/// if a library exists but nothing can be read this is an error, so the caller never starts over
/// on top of real notes. Files from a newer Leaf Notes are an error too.
///
/// Call this only while this process owns the notes folder; a second window that doesn't own it
/// uses [`load_read_only`].
pub fn load(dir: &Path) -> Result<Loaded, StorageError> {
    load_reporting(dir).map(|(l, _)| l)
}

/// Like [`load`], and says what the recovery did (so the app can tell the person).
pub fn load_reporting(dir: &Path) -> Result<(Loaded, wal::Recovery), StorageError> {
    let report = wal::recover(dir)?;
    Ok((load_files(dir)?, report))
}

/// Load without touching the journal or any file: for a window that doesn't own the notes folder
/// (another one is running and may be in the middle of a save).
pub fn load_read_only(dir: &Path) -> Result<Loaded, StorageError> {
    load_files(dir)
}

fn load_files(dir: &Path) -> Result<Loaded, StorageError> {
    let lib = dir.join(LIBRARY);
    let backup = dir.join(format!("{LIBRARY}.backup"));
    if lib.exists() || backup.exists() {
        let found = match read_library(&lib)? {
            Some(s) => Some(s),
            None => read_library(&backup)?,
        };
        let mut store: Store = match found {
            Some(s) => s,
            // Only treat as empty/recoverable when NEITHER library nor backup holds non-empty corrupt data.
            None if std::fs::metadata(&lib).map_or(true, |m| m.len() == 0)
                && std::fs::metadata(&backup).map_or(true, |m| m.len() == 0) =>
            {
                return Ok(recover_pages(dir, &Default::default())
                    .map_or(Loaded::Fresh, |s| Loaded::Store(s, vec![])));
            }
            None => return Err(StorageError::Damaged(lib)),
        };
        let mut damaged = vec![];
        for p in store
            .notebooks
            .iter_mut()
            .flat_map(|n| n.sections.iter_mut())
            .flat_map(|s| s.pages.iter_mut())
        {
            let path = page_path(dir, p.id);
            match read_page(&path) {
                PageRead::Page(mut full) if full.id == p.id => {
                    full.strokes.retain(|s| !s.points.is_empty()); // a stroke with no points is nothing to keep
                    *p = Page {
                        title: p.title.clone(),
                        level: p.level,
                        ..*full
                    }
                }
                PageRead::Newer(found) => {
                    return Err(StorageError::Newer {
                        path,
                        found,
                        supported: migrate::PAGE_SCHEMA,
                    })
                }
                _ => {
                    // keep the damaged bytes for repair by hand; the empty page saved in their place must not overwrite them
                    if path.exists() {
                        let _ = std::fs::rename(&path, path.with_extension("json.damaged"));
                    }
                    damaged.push(p.title.clone());
                }
            }
        }
        // page files the library doesn't list (it came from the backup, or lost them): gathered, never deleted
        let mut known: std::collections::HashSet<u64> = store
            .notebooks
            .iter()
            .flat_map(|n| &n.sections)
            .flat_map(|s| &s.pages)
            .map(|p| p.id)
            .collect();
        known.extend(trashed_page_ids(&store));
        if let Some(found) = recover_pages(dir, &known) {
            store.notebooks.extend(found.notebooks);
        }
        return Ok(Loaded::Store(store, damaged));
    }
    let old = dir.join(OLD_STORE);
    if old.exists() {
        let store = match read_library(&old)? {
            Some(s) => Some(s),
            None => read_library(&dir.join(format!("{OLD_STORE}.backup")))?,
        };
        return store
            .map(|s| Loaded::Store(s, vec![]))
            .ok_or(StorageError::Damaged(old));
    }
    Ok(recover_pages(dir, &Default::default()).map_or(Loaded::Fresh, |s| Loaded::Store(s, vec![])))
}

/// Every page id, in the notebooks and in Recently deleted.
pub fn all_page_ids(store: &Store) -> std::collections::HashSet<u64> {
    store
        .notebooks
        .iter()
        .flat_map(|n| &n.sections)
        .flat_map(|s| &s.pages)
        .map(|p| p.id)
        .chain(trashed_page_ids(store))
        .collect()
}

/// Pages waiting in Recently deleted (their content is in the library, so their old files may go).
fn trashed_page_ids(store: &Store) -> Vec<u64> {
    store
        .trash
        .iter()
        .flat_map(|t| match &t.item {
            TrashItem::Page { page, .. } => vec![page.id],
            TrashItem::Section { section, .. } => section.pages.iter().map(|p| p.id).collect(),
            TrashItem::Notebook(n) => n
                .sections
                .iter()
                .flat_map(|s| &s.pages)
                .map(|p| p.id)
                .collect(),
        })
        .collect()
}

/// Every readable page file not in `known`, gathered into one notebook (when the list of notebooks lost them).
fn recover_pages(dir: &Path, known: &std::collections::HashSet<u64>) -> Option<Store> {
    let mut pages: Vec<Page> = std::fs::read_dir(dir.join("pages"))
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        // a known page's file (its id is its name) isn't read a second time
        .filter(|e| {
            e.path()
                .file_stem()
                .and_then(|n| n.to_str())
                .and_then(|n| n.parse::<u64>().ok())
                .is_none_or(|id| !known.contains(&id))
        })
        // a page from a newer Leaf Notes is left alone, not gathered
        .filter_map(|e| match read_page(&e.path()) {
            PageRead::Page(p) => Some(*p),
            _ => None,
        })
        .filter(|p| !known.contains(&p.id))
        .collect();
    if pages.is_empty() {
        return None;
    }
    pages.sort_by_key(|p| p.created);
    let section = Section {
        id: new_id(),
        name: crate::i18n::tr("Recovered pages").into(),
        color: crate::model::PALETTE[1],
        pages,
        lock: None,
        locked_files: vec![],
    };
    Some(Store {
        notebooks: vec![Notebook {
            id: new_id(),
            name: crate::i18n::tr("Recovered notes").into(),
            color: crate::model::PALETTE[0],
            sections: vec![section],
        }],
        trash: vec![],
        study: Default::default(),
    })
}

fn hash(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf29ce484222325u64, |h, &x| {
        (h ^ x as u64).wrapping_mul(0x100000001b3)
    })
}

/// A quick fingerprint of a page: everything but the inside of its ink strokes (their count, ends
/// and looks are in). Ink only changes on the page in front, which is always fully compared.
fn quick_sig(p: &Page) -> u64 {
    let meta = serde_json::to_vec(&(
        &p.title,
        p.level,
        p.paper,
        p.kind,
        p.created,
        p.other_of,
        &p.blocks,
        &p.cards,
        &p.recordings,
    ))
    .unwrap_or_default();
    let mut h = hash(&meta);
    let mut add = |x: u64| h = (h ^ x).wrapping_mul(0x100000001b3);
    for s in &p.strokes {
        add(s.id);
        add(s.points.len() as u64);
        for q in s.points.first().into_iter().chain(s.points.last()) {
            for v in q {
                add(v.to_bits() as u64);
            }
        }
        add(u32::from_be_bytes(s.color) as u64);
        add(s.width.to_bits() as u64);
    }
    h
}

/// Saves only what changed since the last save of this session.
#[derive(Default)]
pub struct Saver {
    written: HashMap<u64, u64>,
    /// quick fingerprint of each page as last written (see `quick_sig`)
    sigs: HashMap<u64, u64>,
    history_at: HashMap<u64, u64>,
    /// hash of the library as last written
    library: u64,
    started: bool,
}

impl Saver {
    pub fn save(&mut self, dir: &Path, store: &Store) -> std::io::Result<()> {
        self.save_with(dir, store, None)
    }

    /// With `front`: a quick save. That page is compared in full; the others only by their quick
    /// fingerprint, which saves turning every page of a big library into text a few times a minute.
    ///
    /// Everything this save changes (pages, library, files of deleted pages) goes into the journal
    /// as one transaction, so a crash leaves all of it or none of it. This saver's own bookkeeping
    /// (what it believes is on disk) is updated only after the transaction went through, so a failed
    /// save is tried again in full by the next one.
    pub fn save_with(
        &mut self,
        dir: &Path,
        store: &Store,
        front: Option<u64>,
    ) -> std::io::Result<()> {
        std::fs::create_dir_all(dir.join("pages"))?;
        // an earlier save that was cut short is finished first, so what is read below is current
        wal::settle(dir)?;
        if !self.started && matches!(read_library(&dir.join(LIBRARY)), Ok(Some(_))) {
            // Atomically write the session backup so a crash mid-copy can never corrupt library.json.backup.
            if let Ok(b) = std::fs::read(dir.join(LIBRARY)) {
                let _ = write_atomic(&dir.join(format!("{LIBRARY}.backup")), &b);
            }
        }
        let now = now_secs();
        let mut seen = std::collections::HashSet::new();
        let mut ops: Vec<Op> = Vec::new();
        // what the saver may believe once the transaction is on disk
        let mut written: Vec<(u64, u64)> = Vec::new();
        let mut sigs: Vec<(u64, u64)> = Vec::new();
        for p in store
            .notebooks
            .iter()
            .flat_map(|n| &n.sections)
            .flat_map(|s| &s.pages)
        {
            seen.insert(p.id);
            let sig = quick_sig(p);
            if self.started
                && front.is_some_and(|f| f != p.id)
                && self.sigs.get(&p.id) == Some(&sig)
            {
                continue;
            }
            sigs.push((p.id, sig));
            let bytes = migrate::encode_page(p)?;
            let h = hash(&bytes);
            if self.written.get(&p.id) == Some(&h) {
                continue;
            }
            let path = page_path(dir, p.id);
            // the first save of a session can't know what's on disk: compare before rewriting
            let old = std::fs::read(&path).ok();
            if old.as_deref() == Some(&bytes[..]) {
                written.push((p.id, h));
                continue;
            }
            if let Some(old) = old.filter(|old| {
                self.history_at
                    .get(&p.id)
                    .is_none_or(|t| now.saturating_sub(*t) >= HISTORY_EVERY)
                    && !only_the_format_changed(old, &bytes)
            }) {
                self.add_history(dir, p.id, now, &old);
            }
            ops.push(Op::put(format!("pages/{}.json", p.id), bytes));
            written.push((p.id, h));
        }
        let library = Store {
            notebooks: store
                .notebooks
                .iter()
                .map(|n| Notebook {
                    sections: n
                        .sections
                        .iter()
                        .map(|s| Section {
                            pages: s.pages.iter().map(stub).collect(),
                            ..s.clone_meta()
                        })
                        .collect(),
                    ..n.clone_meta()
                })
                .collect(),
            trash: store.trash.clone(),
            study: store.study.clone(),
        };
        let bytes = migrate::encode_library(&library)?;
        let library_hash = hash(&bytes);
        if library_hash != self.library || !self.started {
            ops.push(Op::put(LIBRARY, bytes));
        }
        let mut forget = Vec::new();
        if !self.started {
            // page files of deleted pages (they live on in the library's Recently deleted). Any other
            // unknown page file is left alone: loading gathers those into Recovered pages.
            let trashed: std::collections::HashSet<u64> =
                trashed_page_ids(store).into_iter().collect();
            for e in std::fs::read_dir(dir.join("pages"))
                .into_iter()
                .flatten()
                .flatten()
            {
                let id = e
                    .file_name()
                    .to_str()
                    .and_then(|n| n.strip_suffix(".json"))
                    .and_then(|n| n.parse::<u64>().ok());
                if let Some(id) = id.filter(|id| !seen.contains(id) && trashed.contains(id)) {
                    ops.push(Op::delete(format!("pages/{id}.json")));
                }
            }
        } else {
            // the pages that are gone from the library lose their files
            for id in self.written.keys().filter(|id| !seen.contains(id)) {
                forget.push(*id);
                ops.push(Op::delete(format!("pages/{id}.json")));
            }
        }
        wal::commit(dir, &ops)?;
        self.written.extend(written);
        self.sigs.extend(sigs);
        self.library = library_hash;
        if !self.started {
            self.started = true;
            // the old single file has been split up: keep it next to the new files as a backup
            let old = dir.join(OLD_STORE);
            if old.exists() {
                let _ = std::fs::rename(&old, dir.join(format!("{OLD_STORE}.before-split")));
            }
        } else {
            // a page restored later (undo delete, the bin) must be written again even if unchanged
            self.sigs.retain(|id, _| seen.contains(id));
            for id in forget {
                self.written.remove(&id);
            }
        }
        Ok(())
    }

    fn add_history(&mut self, dir: &Path, id: u64, now: u64, old_page: &[u8]) {
        self.history_at.insert(id, now);
        let path = history_path(dir, id);
        let mut lines: Vec<String> = std::fs::read_to_string(&path)
            .map(|s| s.lines().map(String::from).collect())
            .unwrap_or_default();
        lines.push(format!(
            "{{\"t\":{now},\"page\":{}}}",
            String::from_utf8_lossy(old_page)
        ));
        let keep = lines.len().saturating_sub(HISTORY_KEEP);
        let _ = write_atomic(&path, (lines[keep..].join("\n") + "\n").as_bytes());
    }
}

/// True when `old` is a page file of an older format that holds the same page as `new`: saving it
/// in the current format is an upgrade, not an edit, so it needs no entry in the page history.
fn only_the_format_changed(old: &[u8], new: &[u8]) -> bool {
    migrate::decode_page(old)
        .ok()
        .and_then(|(p, _)| migrate::encode_page(&p).ok())
        .is_some_and(|re| re == new)
}

/// Earlier versions of a page, newest first: (when it was replaced, the page then).
pub fn history(dir: &Path, id: u64) -> Vec<(u64, Page)> {
    #[derive(serde::Deserialize)]
    struct Entry {
        t: u64,
        page: Page,
    }
    let mut v: Vec<(u64, Page)> = std::fs::read_to_string(history_path(dir, id))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Entry>(l).ok())
        .map(|e| (e.t, e.page))
        .collect();
    v.reverse();
    v
}

impl Notebook {
    pub fn clone_meta(&self) -> Notebook {
        Notebook {
            id: self.id,
            name: self.name.clone(),
            color: self.color,
            sections: vec![],
        }
    }
}
impl Section {
    pub fn clone_meta(&self) -> Section {
        Section {
            id: self.id,
            name: self.name.clone(),
            color: self.color,
            pages: vec![],
            lock: self.lock.clone(),
            locked_files: self.locked_files.clone(),
        }
    }
}

/// Every attachment filename referenced anywhere inside `store`: open pages, `Section::locked_files`
/// manifests (both live and trashed), and trashed open pages.
pub fn store_files(store: &Store) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let add_section = |out: &mut std::collections::HashSet<String>, s: &Section| {
        for f in collect_page_files(&s.pages) {
            out.insert(f);
        }
        for f in &s.locked_files {
            out.insert(f.clone());
        }
    };
    for n in &store.notebooks {
        for s in &n.sections {
            add_section(&mut out, s);
        }
    }
    for t in &store.trash {
        match &t.item {
            TrashItem::Page { page, .. } => {
                for f in collect_page_files(std::slice::from_ref(page)) {
                    out.insert(f);
                }
            }
            TrashItem::Section { section, .. } => add_section(&mut out, section),
            TrashItem::Notebook(n) => {
                for s in &n.sections {
                    add_section(&mut out, s);
                }
            }
        }
    }
    out
}

/// True when any closed locked section (live or trashed) is a legacy `v = 0` section that lacks a
/// `locked_files` manifest. Attachment GC must stand down until such sections are unlocked once and
/// migrated so we can never delete an attachment referenced inside an opaque ciphertext blob.
pub fn has_unmanifested_locked_section(store: &Store) -> bool {
    let check = |s: &Section| {
        s.sealed() && s.lock.as_ref().is_some_and(|l| l.v == 0) && s.locked_files.is_empty()
    };
    if store.notebooks.iter().flat_map(|n| &n.sections).any(check) {
        return true;
    }
    store.trash.iter().any(|t| match &t.item {
        TrashItem::Section { section, .. } => check(section),
        TrashItem::Notebook(n) => n.sections.iter().any(check),
        TrashItem::Page { .. } => false,
    })
}

/// Every attachment filename that must be kept on local disk: `store_files(store)` plus any files
/// referenced by local `history/*.jsonl` snapshots plus an optional in-progress recording filename.
pub fn live_files(
    store: &Store,
    dir: &Path,
    active_rec_file: Option<&str>,
) -> std::collections::HashSet<String> {
    let mut out = store_files(store);
    if let Some(f) = active_rec_file {
        out.insert(f.to_string());
    }
    #[derive(serde::Deserialize)]
    struct Entry {
        page: Page,
    }
    for e in std::fs::read_dir(dir.join("history"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let Ok(text) = std::fs::read_to_string(e.path()) else {
            continue;
        };
        for line in text.lines() {
            if let Ok(ent) = serde_json::from_str::<Entry>(line) {
                for f in collect_page_files(std::slice::from_ref(&ent.page)) {
                    out.insert(f);
                }
            }
        }
    }
    out
}

/// Safely delete unreferenced orphan files from `dir/files/`.
/// Preserves closed locked sections (`locked_files`), page history, temp/part files, dotfiles, and
/// files newer than `min_age_secs`. Does nothing if any legacy unmanifested locked section exists.
pub fn gc_local_files(
    store: &Store,
    dir: &Path,
    active_rec_file: Option<&str>,
    min_age_secs: u64,
) -> usize {
    if has_unmanifested_locked_section(store) {
        return 0;
    }
    let live = live_files(store, dir, active_rec_file);
    let now = std::time::SystemTime::now();
    let mut removed = 0;
    for e in std::fs::read_dir(dir.join("files"))
        .into_iter()
        .flatten()
        .flatten()
    {
        if !e.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let Some(name) = e.file_name().to_str().map(String::from) else {
            continue;
        };
        if !safe_name(&name) || name.ends_with(".part") || name.ends_with(".tmp") {
            continue;
        }
        if live.contains(&name) {
            continue;
        }
        if min_age_secs > 0 {
            let fresh = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| now.duration_since(t).ok())
                .is_none_or(|age| age.as_secs() < min_age_secs);
            if fresh {
                continue;
            }
        }
        if std::fs::remove_file(e.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("ln-store-{}", new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn titles(s: &Store) -> Vec<String> {
        s.notebooks
            .iter()
            .flat_map(|n| &n.sections)
            .flat_map(|s| &s.pages)
            .map(|p| p.title.clone())
            .collect()
    }

    #[test]
    fn empty_library_file_recovers() {
        // nothing at all: an empty library file means a fresh start, not "can't read, never save"
        let d = tmp();
        std::fs::write(d.join(LIBRARY), b"").unwrap();
        assert!(matches!(load(&d), Ok(Loaded::Fresh)));
        // with page files next to it: they come back
        let p = Page::new("Kept");
        write_atomic(&page_path(&d, p.id), &serde_json::to_vec(&p).unwrap()).unwrap();
        match load(&d) {
            Ok(Loaded::Store(s, _)) => assert_eq!(titles(&s), vec!["Kept".to_string()]),
            _ => panic!("pages not recovered"),
        }
        // a library with real but unreadable content is still never treated as empty
        std::fs::write(d.join(LIBRARY), b"{ not json").unwrap();
        assert!(load(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn splits_saves_and_reloads() {
        let dir = tmp();
        // an old single-file store is read, split up on the first save, and kept as a backup
        let mut store = sample();
        std::fs::write(dir.join(OLD_STORE), serde_json::to_vec(&store).unwrap()).unwrap();
        let Ok(Loaded::Store(loaded, damaged)) = load(&dir) else {
            panic!()
        };
        assert!(damaged.is_empty() && same(&loaded, &store));
        let mut saver = Saver::default();
        saver.save(&dir, &store).unwrap();
        assert!(
            dir.join(LIBRARY).exists()
                && dir.join(format!("{OLD_STORE}.before-split")).exists()
                && !dir.join(OLD_STORE).exists()
        );
        let Ok(Loaded::Store(again, _)) = load(&dir) else {
            panic!()
        };
        assert!(same(&again, &store), "a round trip keeps everything");
        // only the changed page is rewritten, and its old version goes to history
        let id = store.notebooks[0].sections[0].pages[0].id;
        let other = page_path(&dir, store.notebooks[1].sections[0].pages[0].id);
        let before = std::fs::metadata(&other).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        store.notebooks[0].sections[0].pages[0].title = "Renamed".into();
        saver.save(&dir, &store).unwrap();
        assert_eq!(
            std::fs::metadata(&other).unwrap().modified().unwrap(),
            before
        );
        let h = history(&dir, id);
        assert_eq!(h.len(), 1);
        assert_ne!(h[0].1.title, "Renamed");
        // a new session keeps a backup of the library it started with
        Saver::default().save(&dir, &store).unwrap();
        assert!(dir.join(format!("{LIBRARY}.backup")).exists());
        // a damaged page file costs that page only; a damaged library falls back to its backup
        std::fs::write(page_path(&dir, id), b"{broken").unwrap();
        let Ok(Loaded::Store(s, damaged)) = load(&dir) else {
            panic!()
        };
        assert_eq!(damaged, vec!["Renamed".to_string()]);
        assert!(titles(&s).contains(&"Groceries".into()));
        std::fs::write(dir.join(LIBRARY), b"{broken").unwrap();
        assert!(
            matches!(load(&dir), Ok(Loaded::Store(..))),
            "the backup library is used"
        );
        std::fs::write(dir.join(format!("{LIBRARY}.backup")), b"{broken").unwrap();
        assert!(load(&dir).is_err(), "never silently start over");
        // a deleted page's file goes away
        let mut store2 = store.clone();
        store2.notebooks[1].sections[0].pages.clear();
        saver.save(&dir, &store2).unwrap();
        assert!(!other.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_lost_or_damaged_library_never_costs_pages() {
        // the library is gone, its backup too: the page files come back instead of a fresh start that deletes them
        let d = tmp();
        let store = sample();
        Saver::default().save(&d, &store).unwrap();
        std::fs::remove_file(d.join(LIBRARY)).unwrap();
        let _ = std::fs::remove_file(d.join(format!("{LIBRARY}.backup")));
        let Ok(Loaded::Store(s, _)) = load(&d) else {
            panic!("pages not recovered")
        };
        assert_eq!(titles(&s).len(), titles(&store).len());
        // the library is gone but its backup isn't: the backup is used, and a page made after it is kept
        let d = tmp();
        let mut store = sample();
        let mut saver = Saver::default();
        saver.save(&d, &store).unwrap();
        Saver::default().save(&d, &store).unwrap(); // a second session: the backup exists now
        store.notebooks[0].sections[0]
            .pages
            .push(Page::new("Made after the backup"));
        saver.save(&d, &store).unwrap();
        std::fs::write(d.join(LIBRARY), b"{broken").unwrap();
        let Ok(Loaded::Store(s, _)) = load(&d) else {
            panic!()
        };
        assert!(
            titles(&s).contains(&"Made after the backup".into()),
            "orphan page gathered"
        );
        // the next session's first save neither overwrites the good backup nor deletes the page
        Saver::default().save(&d, &s).unwrap();
        assert!(matches!(
            read_library(&d.join(format!("{LIBRARY}.backup"))),
            Ok(Some(_))
        ));
        let Ok(Loaded::Store(again, _)) = load(&d) else {
            panic!()
        };
        assert_eq!(
            titles(&again)
                .iter()
                .filter(|t| *t == "Made after the backup")
                .count(),
            1
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(d.join(LIBRARY))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn quick_saves_still_catch_changes_elsewhere() {
        let d = tmp();
        let mut store = sample();
        let mut saver = Saver::default();
        saver.save(&d, &store).unwrap();
        let front = store.notebooks[0].sections[0].pages[0].id;
        let other = store.notebooks[1].sections[0].pages[0].id;
        let before = std::fs::metadata(page_path(&d, other))
            .unwrap()
            .modified()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        // nothing changed elsewhere: not rewritten
        store.notebooks[0].sections[0].pages[0].title = "Front".into();
        saver.save_with(&d, &store, Some(front)).unwrap();
        assert_eq!(
            std::fs::metadata(page_path(&d, other))
                .unwrap()
                .modified()
                .unwrap(),
            before
        );
        // a change on another page (an AI job, a tick in the task list): written by a quick save too
        store.notebooks[1].sections[0].pages[0].blocks.push(block(
            0.0,
            0.0,
            100.0,
            Kind::Text {
                text: "elsewhere".into(),
                heading: 0,
            },
        ));
        saver.save_with(&d, &store, Some(front)).unwrap();
        let Ok(Loaded::Store(s, _)) = load(&d) else {
            panic!()
        };
        assert!(s.notebooks[1].sections[0].pages[0]
            .blocks
            .iter()
            .any(|b| matches!(&b.kind, Kind::Text { text, .. } if text == "elsewhere")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_restored_page_is_written_again_at_once() {
        let d = tmp();
        let mut store = sample();
        let mut saver = Saver::default();
        saver.save(&d, &store).unwrap();
        let front = store.notebooks[0].sections[0].pages[0].id;
        let gone = store.notebooks[1].sections[0].pages.remove(0);
        saver.save_with(&d, &store, Some(front)).unwrap();
        assert!(!page_path(&d, gone.id).exists());
        // undo delete brings it back unchanged: a quick save writes it, not only the next full save
        store.notebooks[1].sections[0].pages.insert(0, gone.clone());
        saver.save_with(&d, &store, Some(front)).unwrap();
        assert!(page_path(&d, gone.id).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn gc_preserves_locked_and_history_files_and_cleans_orphans() {
        let d = tmp();
        std::fs::create_dir_all(d.join("files")).unwrap();
        std::fs::create_dir_all(d.join("history")).unwrap();
        let mut store = sample();
        // 1. Live open page attachment
        store.notebooks[0].sections[0].pages[0].blocks.push(block(
            0.0,
            0.0,
            200.0,
            Kind::Image {
                file: "live.png".into(),
            },
        ));
        // 2. Closed v=1 locked section with locked_files manifest
        let locked_sec = &mut store.notebooks[1].sections[0];
        locked_sec.lock = Some(Lock {
            v: 1,
            salt: "s".into(),
            nonce: "n".into(),
            data: "d".into(),
            kdf: None,
        });
        locked_sec.locked_files = vec!["secret.png".into()];
        locked_sec.pages = vec![locked_sec.placeholder()];
        // 3. History file referencing hist.png
        let mut hp = Page::new("Old");
        hp.blocks.push(block(
            0.0,
            0.0,
            200.0,
            Kind::File {
                file: "hist.pdf".into(),
                name: "a.pdf".into(),
                size: 10,
            },
        ));
        let hline = format!(
            "{{\"t\":1,\"page\":{}}}\n",
            serde_json::to_string(&hp).unwrap()
        );
        std::fs::write(d.join("history").join(format!("{}.jsonl", hp.id)), hline).unwrap();
        // 4. Write live, secret, hist, active rec, part file, and orphan
        for f in [
            "live.png",
            "secret.png",
            "hist.pdf",
            "rec.wav",
            "wip.wav.part",
            "orphan.png",
        ] {
            std::fs::write(d.join("files").join(f), b"x").unwrap();
        }
        let removed = gc_local_files(&store, &d, Some("rec.wav"), 0);
        assert_eq!(removed, 1);
        assert!(!d.join("files/orphan.png").exists(), "orphan cleaned");
        for keep in [
            "live.png",
            "secret.png",
            "hist.pdf",
            "rec.wav",
            "wip.wav.part",
        ] {
            assert!(
                d.join("files").join(keep).exists(),
                "{keep} must be preserved"
            );
        }
        // 5. Legacy v=0 closed locked section without locked_files blocks GC completely
        std::fs::write(d.join("files/orphan2.png"), b"x").unwrap();
        store.notebooks[1].sections[0].lock.as_mut().unwrap().v = 0;
        store.notebooks[1].sections[0].locked_files.clear();
        assert_eq!(gc_local_files(&store, &d, None, 0), 0);
        assert!(
            d.join("files/orphan2.png").exists(),
            "legacy v0 lock stands down GC"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    // ---- crash recovery: the process dies at every point of a save ----

    use crate::wal::{Crash, CRASH};

    /// What a save changes: a renamed page, a new page and a deleted one.
    fn edited(store: &Store) -> Store {
        let mut s = store.clone();
        s.notebooks[0].sections[0].pages[0].title = "Renamed".into();
        s.notebooks[0].sections[0]
            .pages
            .push(Page::new("Brand new"));
        s.notebooks[1].sections[0].pages.clear();
        s
    }
    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let t = to.join(e.file_name());
            if e.file_type().unwrap().is_dir() {
                copy_dir(&e.path(), &t);
            } else {
                std::fs::copy(e.path(), &t).unwrap();
            }
        }
    }
    fn loaded(d: &Path) -> Store {
        match load(d) {
            Ok(Loaded::Store(s, damaged)) => {
                assert!(
                    damaged.is_empty(),
                    "nothing may be reported damaged: {damaged:?}"
                );
                s
            }
            _ => panic!("the notes did not load"),
        }
    }
    /// A folder with a saved `old` store, and a save of `new` that dies as `crash` says.
    fn crashed(crash: Crash) -> (PathBuf, Store, Store) {
        let d = tmp();
        let old = sample();
        let new = edited(&old);
        let mut saver = Saver::default();
        saver.save(&d, &old).unwrap();
        CRASH.set(Some(crash));
        assert!(saver.save(&d, &new).is_err(), "the save dies");
        CRASH.set(None);
        (d, old, new)
    }

    #[test]
    fn a_save_that_dies_after_the_journal_is_finished_on_the_next_start() {
        let (d, old, new) = crashed(Crash::AfterJournal);
        // nothing of the save reached the files yet
        assert!(same(&loaded_without_recovery(&d), &old));
        assert!(same(&loaded(&d), &new), "recovery completes the save");
        // and the journal is empty afterwards: a second start finds nothing to do
        assert_eq!(wal::recover(&d).unwrap(), wal::Recovery::default());
        let _ = std::fs::remove_dir_all(&d);
    }

    fn loaded_without_recovery(d: &Path) -> Store {
        match load_read_only(d) {
            Ok(Loaded::Store(s, _)) => s,
            _ => panic!("the notes did not load"),
        }
    }

    #[test]
    fn a_save_that_dies_after_any_number_of_files_is_finished_on_the_next_start() {
        // the save writes two pages, the library and removes one page file
        for done in 0..=5 {
            let (d, _, new) = crashed(Crash::AfterFiles(done));
            assert!(same(&loaded(&d), &new), "died after {done} files");
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// The journal is cut off at many places while it is being written, with no file touched yet:
    /// the notes are the old ones (a transaction without its commit never happened), and only the
    /// complete journal gives the new ones. Never anything in between.
    #[test]
    fn a_journal_cut_off_mid_write_leaves_the_old_notes_whole() {
        let (base, old, new) = crashed(Crash::AfterJournal);
        let full = std::fs::read(base.join(wal::JOURNAL)).unwrap();
        assert!(full.len() > 1000);
        let step = (full.len() / 120).max(1);
        let mut cuts: Vec<usize> = (0..full.len()).step_by(step).collect();
        cuts.extend([
            1,
            7,
            8,
            9,
            15,
            16,
            full.len() - 2,
            full.len() - 1,
            full.len(),
        ]);
        for cut in cuts {
            let d = tmp();
            copy_dir(&base, &d);
            std::fs::write(d.join(wal::JOURNAL), &full[..cut]).unwrap();
            let got = loaded(&d);
            let want = if cut == full.len() { &new } else { &old };
            assert!(same(&got, want), "journal cut at {cut} of {}", full.len());
            // a save after the crash works and keeps the notes it was given
            let mut saver = Saver::default();
            saver.save(&d, &got).unwrap();
            assert!(same(&loaded(&d), &got));
            let _ = std::fs::remove_dir_all(&d);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A page file cut off in the middle (what a plain overwrite leaves when the power fails)
    /// costs that page only, and the damaged bytes are kept next to it.
    #[test]
    fn a_page_file_cut_off_mid_write_costs_one_page_and_keeps_its_bytes() {
        let d = tmp();
        let store = sample();
        Saver::default().save(&d, &store).unwrap();
        let victim = store.notebooks[0].sections[0].pages[0].clone();
        let file = page_path(&d, victim.id);
        let whole = std::fs::read(&file).unwrap();
        for cut in [0, 1, whole.len() / 3, whole.len() - 1] {
            std::fs::write(&file, &whole[..cut]).unwrap();
            let Ok(Loaded::Store(s, damaged)) = load(&d) else {
                panic!("did not load at cut {cut}")
            };
            assert_eq!(damaged, vec![victim.title.clone()], "cut at {cut}");
            assert_eq!(titles(&s).len(), titles(&store).len());
            assert_eq!(
                std::fs::read(file.with_extension("json.damaged")).unwrap(),
                &whole[..cut]
            );
            let _ = std::fs::remove_file(file.with_extension("json.damaged"));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A save that failed must not make the saver believe the page is on disk.
    #[test]
    fn a_failed_save_is_tried_again_in_full() {
        let d = tmp();
        let mut store = sample();
        let mut saver = Saver::default();
        saver.save(&d, &store).unwrap();
        let front = store.notebooks[0].sections[0].pages[0].id;
        let other = store.notebooks[1].sections[0].pages[0].id;
        store.notebooks[1].sections[0].pages[0].title = "Edited elsewhere".into();
        CRASH.set(Some(Crash::AfterJournal));
        assert!(saver.save_with(&d, &store, Some(front)).is_err());
        CRASH.set(None);
        // the same saver, a quick save of another page: the earlier change is still written
        saver.save_with(&d, &store, Some(front)).unwrap();
        let bytes = std::fs::read(page_path(&d, other)).unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("Edited elsewhere"));
        assert!(same(&loaded(&d), &store));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_save_goes_through_the_journal_and_leaves_it_empty() {
        let d = tmp();
        Saver::default().save(&d, &sample()).unwrap();
        assert_eq!(std::fs::read(d.join(wal::JOURNAL)).unwrap().len(), 8);
        let _ = std::fs::remove_dir_all(&d);
    }

    // ---- versions on disk ----

    #[test]
    fn saved_files_name_their_version() {
        let d = tmp();
        let store = sample();
        Saver::default().save(&d, &store).unwrap();
        let v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(d.join(LIBRARY)).unwrap()).unwrap();
        assert_eq!(v["schema"], migrate::LIBRARY_SCHEMA);
        let id = store.notebooks[0].sections[0].pages[0].id;
        let v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(page_path(&d, id)).unwrap()).unwrap();
        assert_eq!(v["schema"], migrate::PAGE_SCHEMA);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_folder_written_by_0_6_is_migrated_without_noise() {
        // the files exactly as 0.6.0 wrote them: no `schema`
        let d = tmp();
        let store = sample();
        std::fs::create_dir_all(d.join("pages")).unwrap();
        let mut lib = Store {
            notebooks: vec![],
            trash: store.trash.clone(),
            study: store.study.clone(),
        };
        for n in &store.notebooks {
            lib.notebooks.push(Notebook {
                sections: n
                    .sections
                    .iter()
                    .map(|s| Section {
                        pages: s.pages.iter().map(stub).collect(),
                        ..s.clone_meta()
                    })
                    .collect(),
                ..n.clone_meta()
            });
        }
        std::fs::write(d.join(LIBRARY), serde_json::to_vec(&lib).unwrap()).unwrap();
        for p in store
            .notebooks
            .iter()
            .flat_map(|n| &n.sections)
            .flat_map(|s| &s.pages)
        {
            std::fs::write(page_path(&d, p.id), serde_json::to_vec(p).unwrap()).unwrap();
        }
        let got = loaded(&d);
        assert!(same(&got, &store));
        // the first save writes everything in the current format, and the old pages are the same
        // pages, so they don't pile up in the page history
        let mut saver = Saver::default();
        saver.save(&d, &got).unwrap();
        let id = store.notebooks[0].sections[0].pages[0].id;
        let v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(page_path(&d, id)).unwrap()).unwrap();
        assert_eq!(v["schema"], migrate::PAGE_SCHEMA);
        assert!(history(&d, id).is_empty(), "an upgrade is not an edit");
        assert!(same(&loaded(&d), &store));
        // an edit after that does reach the history
        let mut edited = got.clone();
        edited.notebooks[0].sections[0].pages[0].title = "Edited".into();
        saver.save(&d, &edited).unwrap();
        assert_eq!(history(&d, id).len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn files_from_a_newer_app_are_never_loaded_or_overwritten() {
        // a page
        let d = tmp();
        let store = sample();
        Saver::default().save(&d, &store).unwrap();
        let id = store.notebooks[0].sections[0].pages[0].id;
        let file = page_path(&d, id);
        let future = br#"{"schema":3,"id":1,"something":"only a newer app knows"}"#;
        std::fs::write(&file, future).unwrap();
        assert!(matches!(
            load(&d),
            Err(StorageError::Newer {
                found: 3,
                supported: 2,
                ..
            })
        ));
        assert_eq!(
            std::fs::read(&file).unwrap(),
            future,
            "untouched, not renamed to .damaged"
        );
        let msg = load(&d).err().unwrap().to_string();
        assert!(
            msg.contains("newer version") && msg.contains("untouched"),
            "{msg}"
        );
        // a library: its backup is not a way around it
        let d = tmp();
        Saver::default().save(&d, &store).unwrap();
        Saver::default().save(&d, &store).unwrap(); // a second session makes the backup
        assert!(d.join(format!("{LIBRARY}.backup")).exists());
        let future = br#"{"schema":9,"notebooks":[]}"#;
        std::fs::write(d.join(LIBRARY), future).unwrap();
        assert!(matches!(
            load(&d),
            Err(StorageError::Newer { found: 9, .. })
        ));
        assert_eq!(std::fs::read(d.join(LIBRARY)).unwrap(), future);
        // a stray page of a newer app is skipped when gathering lost pages, and left on disk
        let d = tmp();
        std::fs::create_dir_all(d.join("pages")).unwrap();
        std::fs::write(d.join("pages/5.json"), br#"{"schema":9,"id":5}"#).unwrap();
        assert!(matches!(load(&d), Ok(Loaded::Fresh)));
        assert!(d.join("pages/5.json").exists());
    }

    #[test]
    fn a_second_window_reads_without_touching_the_journal() {
        let (d, old, new) = crashed(Crash::AfterJournal);
        let journal = std::fs::read(d.join(wal::JOURNAL)).unwrap();
        assert!(same(&loaded_without_recovery(&d), &old));
        assert_eq!(std::fs::read(d.join(wal::JOURNAL)).unwrap(), journal);
        let (l, rep) = load_reporting(&d).unwrap();
        assert!(rep.replayed() && rep.txns == 1);
        let Loaded::Store(s, _) = l else { panic!() };
        assert!(same(&s, &new));
        let _ = std::fs::remove_dir_all(&d);
    }

    fn same(a: &Store, b: &Store) -> bool {
        serde_json::to_string(a).unwrap() == serde_json::to_string(b).unwrap()
    }
}
