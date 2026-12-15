//! Fault-injection harness: sync must never damage this device's notes or the shared copy, whatever
//! goes wrong in the middle of a round.
//!
//! A realistic round (device A brings an edit, a new picture and a deleted page; device B has
//! meanwhile synced an edit and a picture of its own, so A also has to fetch pages and files) is
//! replayed once for every call it makes to the shared copy, with that one call failing:
//!
//! - `Disconnect`: the connection drops before the call does anything;
//! - `LostReply`: the call does its work, but the answer never arrives (mid-sync disconnect);
//! - `Torn`: a write stops part way, leaving half a file behind under its real name (a provider
//!   without atomic writes), and a download stops half way;
//! - `Quota`: the shared copy is full (every write is refused).
//!
//! After every faulty round: a failed round left this device's agreed state (`sync-base.json`) and
//! its files exactly as they were and reported the right kind of failure; no device ever holds a
//! cut-off attachment; the shared copy still reads (`library.json` parses, every page it names
//! is there and readable, every attachment it lists is complete). Then ordinary rounds on both
//! devices must bring them to the same notes, with every edit, picture and deletion from both,
//! and a shared copy whose page hashes all match.
//!
//! It runs against an in-memory shared copy without atomic writes (the worst case) and against a
//! real shared folder (`FolderRemote`, with its lease), plus a whole round through a WebDAV
//! server that drops connections all the time.
use super::remote::{hash, Got, Put, Remote};
use super::remote_folder::FolderRemote;
use super::retry::{ErrKind, SResult, SyncError};
use super::run::{run_on, same, Outcome};
use super::settings::{First, SyncSettings, Via};
use super::LIBRARY_FILE;
use crate::model::*;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ln-faults-{tag}-{}", new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            copy_dir(&p, &to.join(e.file_name()));
        } else {
            std::fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

/// The contents of the attachment `name` (every device and the shared copy must end with exactly these bytes).
fn pic(name: &str) -> Vec<u8> {
    let seed = name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    (0..3000u32).map(|i| (i.wrapping_mul(seed) >> 3) as u8).collect()
}

/// An in-memory shared copy. Writes are plain stores (nothing atomic about them), `library.json`
/// is a compare-and-swap on its hash, like a WebDAV `If-Match`.
#[derive(Clone, Default)]
struct Mem {
    roots: BTreeMap<String, Vec<u8>>,
    pages: BTreeMap<u64, Vec<u8>>,
    files: BTreeMap<String, Vec<u8>>,
    logs: BTreeMap<String, Vec<u8>>,
}

struct MemRemote(Rc<RefCell<Mem>>);

fn io(e: std::io::Error) -> SyncError {
    SyncError::from(e.to_string())
}

impl Remote for MemRemote {
    fn get_named_root(&self, name: &str, known: Option<&str>) -> SResult<Got> {
        Ok(match self.0.borrow().roots.get(name) {
            None => Got::Missing,
            Some(b) => {
                let t = hash(b);
                if known == Some(t.as_str()) {
                    Got::Same
                } else {
                    Got::Data(b.clone(), t)
                }
            }
        })
    }

    fn put_library(&self, bytes: &[u8], expect: Option<&str>) -> SResult<Put> {
        let mut m = self.0.borrow_mut();
        if m.roots.get(LIBRARY_FILE).map(|b| hash(b)).as_deref() != expect {
            return Ok(Put::Changed);
        }
        m.roots.insert(LIBRARY_FILE.into(), bytes.to_vec());
        Ok(Put::Done(hash(bytes)))
    }

    fn get_page(&self, id: u64) -> SResult<Option<Vec<u8>>> {
        Ok(self.0.borrow().pages.get(&id).cloned())
    }

    fn put_page(&self, id: u64, bytes: &[u8]) -> SResult<()> {
        self.0.borrow_mut().pages.insert(id, bytes.to_vec());
        Ok(())
    }

    fn delete_page(&self, id: u64) -> SResult<()> {
        self.0.borrow_mut().pages.remove(&id);
        Ok(())
    }

    fn put_file(&self, name: &str, from: &Path) -> SResult<()> {
        let b = std::fs::read(from).map_err(io)?;
        let mut m = self.0.borrow_mut();
        if m.files.get(name).is_some_and(|x| x.len() == b.len()) {
            return Ok(());
        }
        m.files.insert(name.into(), b);
        Ok(())
    }

    fn remove_file(&self, name: &str) -> SResult<()> {
        self.0.borrow_mut().files.remove(name);
        Ok(())
    }

    fn download_file(&self, name: &str, tmp: &Path) -> SResult<bool> {
        let Some(b) = self.0.borrow().files.get(name).cloned() else { return Ok(false) };
        std::fs::write(tmp, b).map_err(io)?;
        Ok(true)
    }

    fn keeps_logs(&self) -> bool {
        true
    }

    fn get_log(&self, name: &str) -> SResult<Option<Vec<u8>>> {
        Ok(self.0.borrow().logs.get(name).cloned())
    }

    fn put_log(&self, name: &str, bytes: &[u8]) -> SResult<()> {
        self.0.borrow_mut().logs.insert(name.into(), bytes.to_vec());
        Ok(())
    }

    fn list_logs(&self) -> SResult<Option<super::remote::Listing>> {
        Ok(Some(self.0.borrow().logs.iter().map(|(k, v)| (k.clone(), Some(v.len() as u64))).collect()))
    }

    fn delete_log(&self, name: &str) -> SResult<()> {
        self.0.borrow_mut().logs.remove(name);
        Ok(())
    }
}

/// Where the shared copy lives in a scenario.
#[derive(Clone)]
enum Backend {
    Mem(Rc<RefCell<Mem>>),
    Folder(PathBuf),
}

enum Target<'a> {
    Library,
    Page(u64),
    File(&'a str),
    Log(&'a str),
}

impl Backend {
    fn settings(&self) -> SyncSettings {
        match self {
            Backend::Mem(_) => SyncSettings { via: Via::WebDav, url: "https://mem.invalid/dav".into(), ..Default::default() },
            Backend::Folder(d) => SyncSettings { via: Via::Folder, folder: d.display().to_string(), ..Default::default() },
        }
    }

    fn remote(&self, home: &Path) -> Box<dyn Remote> {
        match self {
            Backend::Mem(m) => Box::new(MemRemote(m.clone())),
            Backend::Folder(_) => Box::new(FolderRemote::connect(&self.settings(), &super::device_id(home), false).unwrap()),
        }
    }

    /// A copy of an in-memory shared copy (a folder is reset from its pristine copy instead, see `Scene::fork`).
    fn snapshot(&self) -> Backend {
        match self {
            Backend::Mem(m) => Backend::Mem(Rc::new(RefCell::new(m.borrow().clone()))),
            Backend::Folder(_) => unreachable!("folders are reset, not copied"),
        }
    }

    fn path(&self, t: &Target) -> Option<PathBuf> {
        let Backend::Folder(d) = self else { return None };
        let d = d.join("LeafNotes");
        Some(match t {
            Target::Library => d.join(LIBRARY_FILE),
            Target::Page(id) => d.join("pages").join(format!("{id}.json")),
            Target::File(n) => d.join("files").join(n),
            Target::Log(n) => d.join("logs").join(n),
        })
    }

    fn read(&self, t: Target) -> Option<Vec<u8>> {
        match self {
            Backend::Mem(m) => {
                let m = m.borrow();
                match t {
                    Target::Library => m.roots.get(LIBRARY_FILE).cloned(),
                    Target::Page(id) => m.pages.get(&id).cloned(),
                    Target::File(n) => m.files.get(n).cloned(),
                    Target::Log(n) => m.logs.get(n).cloned(),
                }
            }
            Backend::Folder(_) => std::fs::read(self.path(&t)?).ok(),
        }
    }

    /// A write that stopped half way, left under the real name.
    fn tear(&self, t: Target, bytes: &[u8]) {
        let half = bytes[..bytes.len() / 2].to_vec();
        match self {
            Backend::Mem(m) => {
                let mut m = m.borrow_mut();
                match t {
                    Target::Library => m.roots.insert(LIBRARY_FILE.into(), half),
                    Target::Page(id) => m.pages.insert(id, half),
                    Target::File(n) => m.files.insert(n.into(), half),
                    Target::Log(n) => m.logs.insert(n.into(), half),
                };
            }
            Backend::Folder(_) => std::fs::write(self.path(&t).unwrap(), half).unwrap(),
        }
    }

    /// The shared copy reads: `library.json` parses, every page it names is there and parses, and
    /// every attachment it lists is complete. `strict`: every page also matches its hash.
    fn check(&self, strict: bool) -> Result<(), String> {
        let lib = self.read(Target::Library).ok_or("no library.json")?;
        let m: serde_json::Value = serde_json::from_slice(&lib).map_err(|e| format!("library.json: {e}"))?;
        for (id, h) in m["page_hashes"].as_object().ok_or("no page_hashes")? {
            let id: u64 = id.parse().map_err(|_| "page id")?;
            let b = self.read(Target::Page(id)).ok_or(format!("page {id} is missing"))?;
            serde_json::from_slice::<Page>(&b).map_err(|e| format!("page {id} doesn't read: {e}"))?;
            if strict && h.as_str() != Some(hash(&b).as_str()) {
                return Err(format!("page {id} isn't the version library.json names"));
            }
        }
        for f in m["files"].as_array().ok_or("no files")? {
            let f = f.as_str().ok_or("file name")?;
            if self.read(Target::File(f)) != Some(pic(f)) {
                return Err(format!("attachment {f} is missing or cut off"));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    Disconnect,
    LostReply,
    Torn,
    Quota,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Op {
    GetRoot,
    PutLibrary,
    GetPage,
    PutPage,
    DeletePage,
    PutFile,
    RemoveFile,
    Download,
    GetLog,
    PutLog,
    DeleteLog,
}

impl Op {
    fn stores(self) -> bool {
        matches!(self, Op::PutLibrary | Op::PutPage | Op::PutFile | Op::PutLog)
    }
}

/// A remote whose `at`-th call (counting every call from 0) runs into `fault`.
struct Faulty<'a> {
    inner: Box<dyn Remote>,
    backend: &'a Backend,
    at: Option<usize>,
    fault: Fault,
    calls: Cell<usize>,
    hit: Cell<Option<Op>>,
}

fn dropped() -> SyncError {
    SyncError::new(ErrKind::Offline, "connection dropped (injected)")
}

impl<'a> Faulty<'a> {
    fn new(backend: &'a Backend, home: &Path, at: Option<usize>, fault: Fault) -> Self {
        Faulty { inner: backend.remote(home), backend, at, fault, calls: Cell::new(0), hit: Cell::new(None) }
    }

    fn step<T>(&self, op: Op, apply: impl FnOnce() -> SResult<T>, tear: impl FnOnce()) -> SResult<T> {
        let n = self.calls.get();
        self.calls.set(n + 1);
        if self.at != Some(n) {
            return apply();
        }
        self.hit.set(Some(op));
        match self.fault {
            Fault::Disconnect => Err(dropped()),
            Fault::LostReply => {
                let _ = apply();
                Err(dropped())
            }
            Fault::Torn => {
                tear();
                Err(dropped())
            }
            Fault::Quota if op.stores() => Err(SyncError::new(ErrKind::Full, "the shared copy is full (injected)")),
            Fault::Quota => apply(),
        }
    }
}

impl Remote for Faulty<'_> {
    fn get_named_root(&self, name: &str, known: Option<&str>) -> SResult<Got> {
        self.step(Op::GetRoot, || self.inner.get_named_root(name, known), || {})
    }

    fn put_library(&self, bytes: &[u8], expect: Option<&str>) -> SResult<Put> {
        self.step(Op::PutLibrary, || self.inner.put_library(bytes, expect), || self.backend.tear(Target::Library, bytes))
    }

    fn get_page(&self, id: u64) -> SResult<Option<Vec<u8>>> {
        self.step(Op::GetPage, || self.inner.get_page(id), || {})
    }

    fn put_page(&self, id: u64, bytes: &[u8]) -> SResult<()> {
        self.step(Op::PutPage, || self.inner.put_page(id, bytes), || self.backend.tear(Target::Page(id), bytes))
    }

    fn delete_page(&self, id: u64) -> SResult<()> {
        self.step(Op::DeletePage, || self.inner.delete_page(id), || {})
    }

    fn put_file(&self, name: &str, from: &Path) -> SResult<()> {
        self.step(Op::PutFile, || self.inner.put_file(name, from), || self.backend.tear(Target::File(name), &std::fs::read(from).unwrap()))
    }

    fn remove_file(&self, name: &str) -> SResult<()> {
        self.step(Op::RemoveFile, || self.inner.remove_file(name), || {})
    }

    fn download_file(&self, name: &str, tmp: &Path) -> SResult<bool> {
        self.step(
            Op::Download,
            || self.inner.download_file(name, tmp),
            || {
                if let Some(b) = self.backend.read(Target::File(name)) {
                    std::fs::write(tmp, &b[..b.len() / 2]).unwrap();
                }
            },
        )
    }

    fn keeps_logs(&self) -> bool {
        self.inner.keeps_logs()
    }

    fn get_log(&self, name: &str) -> SResult<Option<Vec<u8>>> {
        self.step(Op::GetLog, || self.inner.get_log(name), || {})
    }

    fn put_log(&self, name: &str, bytes: &[u8]) -> SResult<()> {
        self.step(Op::PutLog, || self.inner.put_log(name, bytes), || self.backend.tear(Target::Log(name), bytes))
    }

    fn list_logs(&self) -> SResult<Option<super::remote::Listing>> {
        self.inner.list_logs()
    }

    fn delete_log(&self, name: &str) -> SResult<()> {
        self.step(Op::DeleteLog, || self.inner.delete_log(name), || {})
    }
}

fn find_page<'a>(s: &'a mut Store, title: &str) -> &'a mut Page {
    s.notebooks.iter_mut().flat_map(|n| &mut n.sections).flat_map(|s| &mut s.pages).find(|p| p.title == title).unwrap()
}

fn titles(s: &Store) -> Vec<String> {
    s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).map(|p| p.title.clone()).collect()
}

fn add_picture(home: &Path, notes: &mut Store, page: &str, name: &str) {
    std::fs::create_dir_all(home.join("files")).unwrap();
    std::fs::write(home.join("files").join(name), pic(name)).unwrap();
    find_page(notes, page).blocks.push(block(0.0, 0.0, 200.0, Kind::Image { file: name.into() }));
}

/// The files a device holds (name → bytes).
fn local_files(home: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(home.join("files"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().to_string(), std::fs::read(e.path()).unwrap()))
        .collect()
}

/// One ordinary round, committing its base like the app does.
fn clean(backend: &Backend, home: &Path, notes: &Store, first: Option<First>) -> Store {
    let r = backend.remote(home);
    match run_on(r.as_ref(), &backend.settings(), home, notes, first, false) {
        Ok(Outcome::Synced { store, base, .. }) => {
            base.commit(home).unwrap();
            store
        }
        Ok(Outcome::AskFirst { .. }) => panic!("asked how to join"),
        Err(e) => panic!("an ordinary round failed: {e}"),
    }
}

struct Scene {
    backend: Backend,
    homes: [PathBuf; 2],
    notes: [Store; 2],
    /// A shared folder's state right after setting up, put back in place for every case (the folder
    /// keeps its path: the devices' synced state names it).
    pristine: Option<PathBuf>,
}

impl Scene {
    fn new(backend: Backend) -> Self {
        let (a, b) = (tmp("a"), tmp("b"));
        let mut na = sample();
        add_picture(&a, &mut na, "Week 1 — Intro", "11.png");
        let mut na = clean(&backend, &a, &na, None);
        let mut nb = clean(&backend, &b, &sample(), Some(First::UseShared));
        // B: an edit and a picture, synced
        find_page(&mut nb, "Groceries").title = "Groceries (B)".into();
        add_picture(&b, &mut nb, "Groceries (B)", "21.png");
        let nb = clean(&backend, &b, &nb, None);
        // A, not synced yet: an edit, a picture and a deleted page
        find_page(&mut na, "Week 1 — Intro").title = "Intro (A)".into();
        add_picture(&a, &mut na, "Intro (A)", "13.png");
        for n in &mut na.notebooks {
            for s in &mut n.sections {
                s.pages.retain(|p| p.title != "Week 2 — Convolution");
            }
        }
        let pristine = match &backend {
            Backend::Folder(live) => {
                let p = tmp("pristine");
                copy_dir(live, &p);
                Some(p)
            }
            Backend::Mem(_) => None,
        };
        Scene { backend, homes: [a, b], notes: [na, nb], pristine }
    }

    /// A copy to break things in (a shared folder is reset to how it was set up).
    fn fork(&self) -> Self {
        let homes = [tmp("a"), tmp("b")];
        for (from, to) in self.homes.iter().zip(&homes) {
            copy_dir(from, to);
        }
        let backend = match (&self.backend, &self.pristine) {
            (Backend::Folder(live), Some(p)) => {
                let _ = std::fs::remove_dir_all(live);
                copy_dir(p, live);
                Backend::Folder(live.clone())
            }
            (b, _) => b.snapshot(),
        };
        Scene { backend, homes, notes: self.notes.clone(), pristine: None }
    }

    fn cleanup(self) {
        for h in self.homes {
            let _ = std::fs::remove_dir_all(h);
        }
        if let (Backend::Folder(d), Some(p)) = (self.backend, self.pristine) {
            let _ = std::fs::remove_dir_all(d);
            let _ = std::fs::remove_dir_all(p);
        }
    }
}

/// Device A's round with call `at` failing; then all the checks. Returns the call that failed.
fn case(s0: &Scene, fault: Fault, at: usize) -> Op {
    let mut s = s0.fork();
    let cfg = s.backend.settings();
    let a = s.homes[0].clone();
    let base_before = std::fs::read(a.join(super::BASE_FILE)).unwrap();
    let files_before = local_files(&a);
    let f = Faulty::new(&s.backend, &a, Some(at), fault);
    let r = run_on(&f, &cfg, &a, &s.notes[0], None, false);
    let hit = f.hit.get().expect("the fault was injected");
    drop(f);
    let ctx = format!("{fault:?} at call {at} ({hit:?})");

    // this device: never a cut-off attachment, and files it had are untouched
    for (name, bytes) in local_files(&a) {
        assert!(!name.ends_with(".part"), "{ctx}: leftover {name}");
        assert_eq!(bytes, files_before.get(&name).cloned().unwrap_or_else(|| pic(&name)), "{ctx}: {name} damaged");
    }
    match r {
        Err(e) => {
            assert_eq!(std::fs::read(a.join(super::BASE_FILE)).unwrap(), base_before, "{ctx}: a failed round must leave the agreed state alone");
            let want = if fault == Fault::Quota { ErrKind::Full } else { ErrKind::Offline };
            assert_eq!(e.kind, want, "{ctx}: {e}");
        }
        Ok(Outcome::Synced { store, base, failed, .. }) => {
            if fault == Fault::Quota && hit == Op::PutFile {
                assert!(!failed.is_empty(), "{ctx}: a file that didn't fit is reported");
            }
            base.commit(&a).unwrap();
            s.notes[0] = store;
        }
        Ok(Outcome::AskFirst { .. }) => panic!("{ctx}: asked how to join"),
    }

    if fault == Fault::Torn && hit == Op::PutLibrary {
        // A provider that cut library.json off: every device refuses it, and nobody overwrites it,
        // so nothing in it is lost while a person looks at it.
        let torn = s.backend.read(Target::Library);
        for (home, notes) in s.homes.iter().zip(&s.notes) {
            let before = std::fs::read(home.join(super::BASE_FILE)).unwrap();
            let r = s.backend.remote(home);
            let e = run_on(r.as_ref(), &cfg, home, notes, None, false).err().expect("a damaged library.json is refused");
            assert_eq!(e.kind, ErrKind::Damaged, "{ctx}");
            assert_eq!(std::fs::read(home.join(super::BASE_FILE)).unwrap(), before);
        }
        assert_eq!(s.backend.read(Target::Library), torn, "{ctx}: never overwritten");
        s.cleanup();
        return hit;
    }
    if fault != Fault::Torn {
        // a fault that leaves no half-written file behind keeps the shared copy readable throughout
        s.backend.check(false).unwrap_or_else(|e| panic!("{ctx}: {e}"));
    }

    // ordinary rounds from here on: both devices end up with the same notes, nothing lost
    for _ in 0..2 {
        for k in 0..2 {
            s.notes[k] = clean(&s.backend, &s.homes[k], &s.notes[k], None);
        }
    }
    assert!(same(&s.notes[0], &s.notes[1]), "{ctx}: the devices differ");
    let t = titles(&s.notes[0]);
    assert!(t.contains(&"Intro (A)".to_string()) && t.contains(&"Groceries (B)".to_string()), "{ctx}: an edit was lost: {t:?}");
    assert!(!t.contains(&"Week 2 — Convolution".to_string()), "{ctx}: the deletion was lost");
    for home in &s.homes {
        for name in ["11.png", "13.png", "21.png"] {
            assert_eq!(std::fs::read(home.join("files").join(name)).ok(), Some(pic(name)), "{ctx}: {name} missing or damaged");
        }
    }
    s.backend.check(true).unwrap_or_else(|e| panic!("{ctx}: after recovery: {e}"));
    s.cleanup();
    hit
}

/// Every call of A's round, failing in every way in `faults`.
fn sweep(backend: Backend, faults: &[Fault]) -> BTreeSet<Op> {
    let s0 = Scene::new(backend);
    let calls = {
        let s = s0.fork();
        let f = Faulty::new(&s.backend, &s.homes[0], None, Fault::Disconnect);
        assert!(matches!(run_on(&f, &s.backend.settings(), &s.homes[0], &s.notes[0], None, false), Ok(Outcome::Synced { .. })));
        let n = f.calls.get();
        drop(f);
        s.cleanup();
        n
    };
    assert!(calls >= 6, "the round should touch the shared copy many times, not {calls}");
    let mut hit = BTreeSet::new();
    for &fault in faults {
        for at in 0..calls {
            hit.insert(case(&s0, fault, at));
        }
    }
    s0.cleanup();
    hit
}

#[test]
fn no_fault_in_any_call_damages_either_side_in_memory() {
    let hit = sweep(Backend::Mem(Rc::default()), &[Fault::Disconnect, Fault::LostReply, Fault::Torn, Fault::Quota]);
    for op in [Op::GetRoot, Op::GetPage, Op::Download, Op::PutFile, Op::PutPage, Op::PutLibrary, Op::DeletePage] {
        assert!(hit.contains(&op), "the scenario never reached {op:?}: {hit:?}");
    }
}

#[test]
fn no_fault_in_any_call_damages_either_side_through_a_shared_folder() {
    let hit = sweep(Backend::Folder(tmp("shared")), &[Fault::Disconnect, Fault::LostReply, Fault::Quota]);
    assert!(hit.contains(&Op::PutLibrary) && hit.contains(&Op::Download));
}

/// Half-written pages and files on a shared folder (a network share without atomic renames):
/// the folder remote replaces a cut-off attachment and the next round repairs the page.
#[test]
fn torn_writes_on_a_shared_folder_are_repaired() {
    let s0 = Scene::new(Backend::Folder(tmp("shared")));
    let calls = {
        let s = s0.fork();
        let f = Faulty::new(&s.backend, &s.homes[0], None, Fault::Disconnect);
        let _ = run_on(&f, &s.backend.settings(), &s.homes[0], &s.notes[0], None, false);
        let n = f.calls.get();
        drop(f);
        s.cleanup();
        n
    };
    let mut torn = BTreeSet::new();
    for at in 0..calls {
        // the folder's own library.json write is atomic (temporary file + rename): not torn here
        let probe = {
            let s = s0.fork();
            let f = Faulty::new(&s.backend, &s.homes[0], Some(at), Fault::Disconnect);
            let _ = run_on(&f, &s.backend.settings(), &s.homes[0], &s.notes[0], None, false);
            let h = f.hit.get();
            drop(f);
            s.cleanup();
            h
        };
        if probe != Some(Op::PutLibrary) {
            torn.insert(case(&s0, Fault::Torn, at));
        }
    }
    assert!(torn.contains(&Op::PutFile) && torn.contains(&Op::PutPage), "{torn:?}");
    s0.cleanup();
}

/// A round that wrote a page and then lost the connection leaves a page file newer than the
/// `library.json` that names it. A device that fetches that page takes it as it is and writes the
/// manifest again, so every device agrees on what the page is.
#[test]
fn a_page_newer_than_its_manifest_is_taken_and_the_manifest_put_right() {
    let s0 = Scene::new(Backend::Mem(Rc::default()));
    let at = (0..20)
        .find(|&at| {
            let s = s0.fork();
            let f = Faulty::new(&s.backend, &s.homes[0], Some(at), Fault::Disconnect);
            let _ = run_on(&f, &s.backend.settings(), &s.homes[0], &s.notes[0], None, false);
            let h = f.hit.get();
            drop(f);
            s.cleanup();
            h == Some(Op::PutLibrary)
        })
        .expect("the round writes library.json");
    // the connection goes just before library.json: A's pages are up, the manifest is the old one
    let s = s0.fork();
    let f = Faulty::new(&s.backend, &s.homes[0], Some(at), Fault::Disconnect);
    assert!(run_on(&f, &s.backend.settings(), &s.homes[0], &s.notes[0], None, false).is_err());
    drop(f);
    assert!(s.backend.check(true).is_err(), "a page is newer than the manifest says");
    // a new device joins and fetches every page
    let c = tmp("c");
    let nc = clean(&s.backend, &c, &sample(), Some(First::UseShared));
    assert!(titles(&nc).contains(&"Intro (A)".to_string()), "the newer page is taken as it is");
    s.backend.check(true).unwrap_or_else(|e| panic!("the manifest wasn't put right: {e}"));
    let _ = std::fs::remove_dir_all(c);
    s.cleanup();
    s0.cleanup();
}

/// A whole round through a WebDAV server that drops every third request: the retries carry it
/// through, and a second device gets everything.
#[test]
fn a_round_through_a_flaky_webdav_server_still_converges() {
    let (state, cfg, _srv) = super::remote_dav::tests::dav_server(true);
    let (a, b) = (tmp("dav-a"), tmp("dav-b"));
    let mut na = sample();
    add_picture(&a, &mut na, "Week 1 — Intro", "11.png");
    state.lock().unwrap().drop_every = 3;
    let run = |home: &Path, notes: &Store, first| match super::run::run(&cfg, home, notes, first, false) {
        Ok(Outcome::Synced { store, base, .. }) => {
            base.commit(home).unwrap();
            store
        }
        Ok(Outcome::AskFirst { .. }) => panic!("asked"),
        Err(e) => panic!("{e}"),
    };
    let na = run(&a, &na, None);
    let nb = run(&b, &sample(), Some(First::UseShared));
    assert!(same(&na, &nb));
    assert_eq!(std::fs::read(b.join("files/11.png")).unwrap(), pic("11.png"));
    let h = super::health::load(&a);
    assert!(h.retries > 0 && h.fails == 0 && h.last_ok > 0, "{h:?}");
    let log = std::fs::read_to_string(crate::diag::log_path(&a)).unwrap();
    assert!(log.contains(" retry-net "), "{log}");
    // the server goes away for good: the round fails as Offline and the health record says so
    state.lock().unwrap().drop_every = 1;
    let e = super::run::run(&cfg, &a, &na, None, true).err().expect("no server");
    assert_eq!(e.kind, ErrKind::Offline);
    let h = super::health::load(&a);
    assert_eq!((h.fails, h.kind), (1, Some(ErrKind::Offline)));
    for d in [a, b] {
        let _ = std::fs::remove_dir_all(d);
    }
}
