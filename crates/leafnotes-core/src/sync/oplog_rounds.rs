//! Integration tests of the op logs through real sync rounds over a shared folder (0.9.0): offline
//! devices merging one page paragraph by paragraph, the migration of notes synced before 0.9, a page
//! an older version wrote, compaction once every device acknowledged, the Sync Doctor's log checks
//! and repairs, and point-in-time restore. A property test runs random edits on three devices
//! through real rounds: they converge, keep every word, and never need an "(other device)" page.
use super::history::{from_shared_trash_on, history, insert_restored, page_at, restore_at, shared_log_on, shared_trash_on};
use super::logsync::{log_name, parse_device_file, COMPACT_AT, LOG_DIR};
use super::maint::{verify_on, Check, Fix, Problem};
use super::merge::canon;
use super::oplog::page_of;
use super::remote::{Got, Put, Remote};
use super::remote_folder::FolderRemote;
use super::retry::SResult;
use super::run::{run, run_on, Outcome};
use super::settings::{First, SyncSettings, Via};
use crate::model::*;
use proptest::prelude::*;
use std::path::{Path, PathBuf};

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ln-oplog-{tag}-{}", new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn cfg(shared: &Path) -> SyncSettings {
    SyncSettings { via: Via::Folder, folder: shared.display().to_string(), ..Default::default() }
}

fn sync(s: &SyncSettings, home: &Path, notes: &Store, first: Option<First>) -> Store {
    match run(s, home, notes, first, false) {
        Ok(Outcome::Synced { store, base, .. }) => {
            base.commit(home).unwrap();
            store
        }
        Ok(Outcome::AskFirst { .. }) => panic!("asked how to join"),
        Err(e) => panic!("sync failed: {e}"),
    }
}

/// A shared folder as Leaf Notes 0.8 saw it: no op logs.
struct Old(FolderRemote);

impl Remote for Old {
    fn get_named_root(&self, name: &str, known: Option<&str>) -> SResult<Got> {
        self.0.get_named_root(name, known)
    }
    fn put_library(&self, bytes: &[u8], expect: Option<&str>) -> SResult<Put> {
        // 0.8 doesn't know `logs` and drops it when it writes
        let mut v: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        v.as_object_mut().unwrap().remove("logs");
        self.0.put_library(&serde_json::to_vec(&v).unwrap(), expect)
    }
    fn get_page(&self, id: u64) -> SResult<Option<Vec<u8>>> {
        self.0.get_page(id)
    }
    fn put_page(&self, id: u64, bytes: &[u8]) -> SResult<()> {
        self.0.put_page(id, bytes)
    }
    fn delete_page(&self, id: u64) -> SResult<()> {
        self.0.delete_page(id)
    }
    fn put_file(&self, name: &str, from: &Path) -> SResult<()> {
        self.0.put_file(name, from)
    }
    fn remove_file(&self, name: &str) -> SResult<()> {
        self.0.remove_file(name)
    }
    fn download_file(&self, name: &str, tmp: &Path) -> SResult<bool> {
        self.0.download_file(name, tmp)
    }
}

fn old_sync(s: &SyncSettings, home: &Path, notes: &Store, first: Option<First>) -> Store {
    let r = Old(FolderRemote::connect(s, &super::device_id(home), false).unwrap());
    match run_on(&r, s, home, notes, first, false) {
        Ok(Outcome::Synced { store, base, .. }) => {
            base.commit(home).unwrap();
            store
        }
        Ok(Outcome::AskFirst { .. }) => panic!("asked how to join"),
        Err(e) => panic!("sync failed: {e}"),
    }
}

fn folder(s: &SyncSettings, home: &Path) -> FolderRemote {
    FolderRemote::connect(s, &super::device_id(home), false).unwrap()
}

fn first_page(s: &Store) -> u64 {
    s.notebooks[0].sections[0].pages.iter().find(|p| p.kind == PageKind::Notes).unwrap().id
}

fn page(s: &mut Store, id: u64) -> &mut Page {
    s.notebooks.iter_mut().flat_map(|n| &mut n.sections).flat_map(|x| &mut x.pages).find(|p| p.id == id).unwrap()
}

fn page_ref(s: &Store, id: u64) -> Option<&Page> {
    s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|x| &x.pages).find(|p| p.id == id)
}

fn add_text(p: &mut Page, t: &str) -> u64 {
    let b = block(10.0, 10.0 + 30.0 * p.blocks.len() as f32, 300.0, Kind::Text { text: t.into(), heading: 0 });
    let id = b.id;
    p.blocks.push(b);
    id
}

fn set_text(p: &mut Page, block: u64, t: &str) {
    if let Some(Kind::Text { text, .. }) = p.blocks.iter_mut().find(|b| b.id == block).map(|b| &mut b.kind) {
        *text = t.into();
    }
}

fn all_text(s: &Store) -> String {
    s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|x| &x.pages).map(|p| p.plain_text()).collect::<Vec<_>>().join("\n")
}

fn titles(s: &Store) -> Vec<String> {
    s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|x| &x.pages).map(|p| p.title.clone()).collect()
}

fn same(a: &Store, b: &Store) -> bool {
    canon(a) == canon(b)
}

fn logs_of(shared: &Path, page: u64) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(shared.join("LeafNotes/logs"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .filter(|n| n.starts_with(&format!("{page}.")))
        .collect();
    v.sort();
    v
}

fn library(shared: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(shared.join("LeafNotes/library.json")).unwrap()).unwrap()
}

fn edit_library(shared: &Path, f: impl FnOnce(&mut serde_json::Value)) {
    let mut v = library(shared);
    f(&mut v);
    std::fs::write(shared.join("LeafNotes/library.json"), serde_json::to_vec(&v).unwrap()).unwrap();
}

/// Three devices, each set up and synced once, then offline.
fn three(shared: &Path) -> (SyncSettings, [PathBuf; 3], [Store; 3]) {
    let s = cfg(shared);
    let homes = [tmp("a"), tmp("b"), tmp("c")];
    let a = sync(&s, &homes[0], &sample(), None);
    let b = sync(&s, &homes[1], &sample(), Some(First::UseShared));
    let c = sync(&s, &homes[2], &sample(), Some(First::UseShared));
    (s, homes, [a, b, c])
}

#[test]
fn three_offline_devices_merge_one_page_paragraph_by_paragraph() {
    let shared = tmp("shared");
    let (s, homes, [mut a, mut b, mut c]) = three(&shared);
    let p = first_page(&a);
    // one paragraph everyone has
    let para = add_text(page(&mut a, p), "shared paragraph");
    a = sync(&s, &homes[0], &a, None);
    b = sync(&s, &homes[1], &b, None);
    c = sync(&s, &homes[2], &c, None);
    // offline: all three change that paragraph, and each writes one of its own
    for (st, who) in [(&mut a, "A"), (&mut b, "B"), (&mut c, "C")] {
        set_text(page(st, p), para, &format!("shared paragraph + {who}"));
        add_text(page(st, p), &format!("only {who}"));
    }
    for _ in 0..2 {
        a = sync(&s, &homes[0], &a, None);
        b = sync(&s, &homes[1], &b, None);
        c = sync(&s, &homes[2], &c, None);
    }
    assert!(same(&a, &b) && same(&b, &c), "the devices differ");
    let text = page_ref(&a, p).unwrap().plain_text();
    for w in ["+ A", "+ B", "+ C", "only A", "only B", "only C"] {
        assert!(text.contains(w), "{w} was lost: {text}");
    }
    assert!(!titles(&a).iter().any(|t| t.contains("(other device)")), "{:?}", titles(&a));
    assert_eq!(logs_of(&shared, p).len(), 3, "one log per device: {:?}", logs_of(&shared, p));
    assert!(library(&shared)["logs"][p.to_string()].as_object().is_some_and(|m| m.len() == 3));
    // nothing left to do
    match run(&s, &homes[0], &a, None, false) {
        Ok(Outcome::Synced { up, changed, conflicts, .. }) => assert!(up == 0 && !changed && conflicts == 0),
        _ => panic!("a quiet round failed"),
    }
    // this device's log shows its page exactly
    let log = super::logsync::load_log(&homes[1], p);
    assert_eq!(canon(&page_of(&log.state(None), p).unwrap()), canon(page_ref(&b, p).unwrap()));
    for d in [shared, homes[0].clone(), homes[1].clone(), homes[2].clone()] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn two_devices_retitling_one_page_offline_keep_both_titles() {
    // a title is one value: the log shows the winner as the title and keeps the other title on the
    // same page, as a heading block below everything else (not as a copy of the page); the next
    // record settles it into an ordinary block (regression: proptest seed in proptest-regressions)
    let shared = tmp("shared");
    let (s, homes, [mut a, mut b, mut c]) = three(&shared);
    let p = first_page(&a);
    let pages_before = titles(&a).len();
    page(&mut a, p).title.push_str(" #m1#");
    page(&mut b, p).title.push_str(" #m2#");
    let check = |st: &Store, when: &str| {
        // every word written is there exactly once (titles, blocks, cards and the trash)
        let json = serde_json::to_string(&(&st.notebooks, &st.trash)).unwrap();
        for m in ["#m1#", "#m2#"] {
            assert_eq!(json.matches(m).count(), 1, "{m} {when}: not kept exactly once");
        }
        // one title is the page's, the other a heading on that same page, where it is drawn
        let pg = page_ref(st, p).unwrap();
        let other = if pg.title.contains("#m1#") { "#m2#" } else { "#m1#" };
        assert!(pg.title.contains("#m1#") != pg.title.contains("#m2#"), "{when}: title {:?}", pg.title);
        let kept = pg.blocks.iter().any(|b| matches!(&b.kind, Kind::Text { text, heading } if *heading > 0 && text.contains(other)));
        assert!(kept, "{when}: {other} is not a heading on page {p}: {}", serde_json::to_string(&pg.blocks).unwrap());
        // and no copy of the page was needed
        assert_eq!(titles(st).len(), pages_before, "{when}: {:?}", titles(st));
        assert!(!titles(st).iter().any(|t| t.contains("(other device)")), "{when}: {:?}", titles(st));
    };
    for _ in 0..3 {
        a = sync(&s, &homes[0], &a, None);
        b = sync(&s, &homes[1], &b, None);
        c = sync(&s, &homes[2], &c, None);
    }
    assert!(same(&a, &b) && same(&b, &c), "the devices differ");
    for (st, who) in [(&a, "on A"), (&b, "on B"), (&c, "on C")] {
        check(st, who);
    }
    // once more each: settled, still both titles exactly once
    for _ in 0..2 {
        a = sync(&s, &homes[0], &a, None);
        b = sync(&s, &homes[1], &b, None);
        c = sync(&s, &homes[2], &c, None);
    }
    assert!(same(&a, &b) && same(&b, &c), "the devices differ once settled");
    for (st, who) in [(&a, "settled on A"), (&b, "settled on B"), (&c, "settled on C")] {
        check(st, who);
    }
    // nothing left to do
    match run(&s, &homes[0], &a, None, false) {
        Ok(Outcome::Synced { up, changed, .. }) => assert!(up == 0 && !changed),
        _ => panic!("a quiet round failed"),
    }
    for d in [shared, homes[0].clone(), homes[1].clone(), homes[2].clone()] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn notes_synced_before_0_9_migrate_without_a_change_or_a_conflict() {
    let shared = tmp("shared");
    let s = cfg(&shared);
    let (ha, hb) = (tmp("a"), tmp("b"));
    // two devices on 0.8, with edits
    let mut a = old_sync(&s, &ha, &sample(), None);
    let mut b = old_sync(&s, &hb, &sample(), Some(First::UseShared));
    let p = first_page(&a);
    add_text(page(&mut a, p), "written on 0.8 (A)");
    a = old_sync(&s, &ha, &a, None);
    add_text(page(&mut b, p), "written on 0.8 (B)");
    b = old_sync(&s, &hb, &b, None);
    a = old_sync(&s, &ha, &a, None);
    assert!(same(&a, &b));
    assert!(library(&shared).get("logs").is_none() && logs_of(&shared, p).is_empty());
    let before = canon(&a);
    // both update to 0.9: nothing changes, nothing is kept twice, and every page gets its logs
    for (home, notes) in [(&ha, &mut a), (&hb, &mut b)] {
        match run(&s, home, notes, None, false) {
            Ok(Outcome::Synced { store, base, changed, conflicts, .. }) => {
                assert!(!changed && conflicts == 0);
                base.commit(home).unwrap();
                *notes = store;
            }
            _ => panic!("the first 0.9 round failed"),
        }
    }
    assert_eq!(canon(&a), before);
    assert!(!logs_of(&shared, p).is_empty());
    assert!(ha.join(LOG_DIR).join(format!("{p}.json")).exists() && hb.join(LOG_DIR).join(format!("{p}.json")).exists());
    // and from now on the same paragraph changed on both stays on its page twice, not as a page copy
    let para = page_ref(&a, p).unwrap().blocks.last().unwrap().id;
    set_text(page(&mut a, p), para, "A's version");
    set_text(page(&mut b, p), para, "B's version");
    a = sync(&s, &ha, &a, None);
    b = sync(&s, &hb, &b, None);
    a = sync(&s, &ha, &a, None);
    assert!(same(&a, &b));
    let text = page_ref(&a, p).unwrap().plain_text();
    assert!(text.contains("A's version") && text.contains("B's version"), "{text}");
    assert!(!titles(&a).iter().any(|t| t.contains("(other device)")));
    for d in [shared, ha, hb] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_page_an_older_version_wrote_is_folded_in_and_the_logs_are_found_again() {
    let shared = tmp("shared");
    let (s, homes, [mut a, mut b, _]) = three(&shared);
    let p = first_page(&a);
    // a device still on 0.8 writes the page (and drops the list of logs from library.json)
    let hc = tmp("old");
    let mut c = old_sync(&s, &hc, &sample(), Some(First::UseShared));
    add_text(page(&mut c, p), "from 0.8");
    old_sync(&s, &hc, &c, None);
    assert!(library(&shared).get("logs").is_none());
    // meanwhile A wrote in the same page
    add_text(page(&mut a, p), "from A");
    a = sync(&s, &homes[0], &a, None);
    b = sync(&s, &homes[1], &b, None);
    a = sync(&s, &homes[0], &a, None);
    assert!(same(&a, &b));
    let text = page_ref(&a, p).unwrap().plain_text();
    assert!(text.contains("from 0.8") && text.contains("from A"), "{text}");
    assert!(library(&shared)["logs"].as_object().is_some(), "the logs are named again");
    // and the logs now show the page the shared copy holds
    let r = verify_on(&folder(&s, &homes[1]), &s, &homes[1], &b, Check::default()).unwrap();
    assert!(r.healthy(), "{:?}", r.findings);
    for d in [shared, homes[0].clone(), homes[1].clone(), homes[2].clone(), hc] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_long_log_is_compacted_once_every_device_acknowledged_it() {
    let shared = tmp("shared");
    let (s, homes, [mut a, mut b, _]) = three(&shared);
    let p = first_page(&a);
    // B writes the page once (so it keeps a log of it, and acknowledges)
    add_text(page(&mut b, p), "B was here");
    b = sync(&s, &homes[1], &b, None);
    a = sync(&s, &homes[0], &a, None);
    // A draws a lot
    for i in 0..(COMPACT_AT + 40) {
        let x = i as f32;
        page(&mut a, p).strokes.push(Stroke {
            id: new_id(),
            points: vec![[x, x, 0.5], [x + 1.0, x + 2.0, 0.5]],
            color: [0, 0, 0, 255],
            width: 2.0,
            highlighter: false,
            pen: Default::default(),
            t: 0.0,
            audio: None,
        });
    }
    a = sync(&s, &homes[0], &a, None);
    let read = |home: &Path| parse_device_file(&std::fs::read(shared.join("LeafNotes/logs").join(log_name(p, &super::device_id(home)))).unwrap()).unwrap();
    assert!(read(&homes[0]).log.ops.len() > COMPACT_AT, "B hasn't acknowledged A's strokes yet");
    // B reads them (and acknowledges), A compacts
    b = sync(&s, &homes[1], &b, None);
    a = sync(&s, &homes[0], &a, None);
    let f = read(&homes[0]);
    assert!(!f.log.snaps.is_empty() && f.log.ops.len() < 20, "kept {} ops", f.log.ops.len());
    b = sync(&s, &homes[1], &b, None);
    assert!(same(&a, &b));
    assert_eq!(page_ref(&a, p).unwrap().strokes.len(), page_ref(&b, p).unwrap().strokes.len());
    // a device that joins now gets the whole page from the snapshot
    let hd = tmp("d");
    let d = sync(&s, &hd, &sample(), Some(First::UseShared));
    let d = sync(&s, &hd, &d, None);
    assert!(same(&a, &d));
    let all = shared_log_on(&folder(&s, &hd), &hd, p).unwrap();
    assert_eq!(canon(&page_of(&all.state(None), p).unwrap()), canon(page_ref(&a, p).unwrap()));
    // the history on A still goes back to before (raw history is kept on the device)
    assert_eq!(history(&homes[0], p).earliest_ms, 0);
    for d in [shared, homes[0].clone(), homes[1].clone(), homes[2].clone(), hd] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn sync_doctor_finds_and_repairs_missing_damaged_lost_and_diverged_logs() {
    let shared = tmp("shared");
    let (s, homes, [mut a, mut b, _]) = three(&shared);
    let p = first_page(&a);
    add_text(page(&mut a, p), "from A");
    a = sync(&s, &homes[0], &a, None);
    add_text(page(&mut b, p), "from B");
    b = sync(&s, &homes[1], &b, None);
    a = sync(&s, &homes[0], &a, None);
    let r = verify_on(&folder(&s, &homes[0]), &s, &homes[0], &a, Check::default()).unwrap();
    assert!(r.healthy() && r.logs >= 2, "{:?}", r.findings);
    assert!(r.log_devices.len() >= 2);
    let logs = shared.join("LeafNotes/logs");
    let (ida, idb) = (super::device_id(&homes[0]), super::device_id(&homes[1]));

    // B's log of the page goes missing, A's gets damaged
    std::fs::remove_file(logs.join(log_name(p, &idb))).unwrap();
    std::fs::write(logs.join(log_name(p, &ida)), b"{\"v\":1,\"note\":").unwrap();
    let r = verify_on(&folder(&s, &homes[0]), &s, &homes[0], &a, Check::default()).unwrap();
    assert!(r.findings.iter().any(|f| f.problem == Problem::LogMissing { page: p, device: idb.clone() }), "{:?}", r.findings);
    assert!(r.findings.iter().any(|f| f.problem == Problem::LogDamaged { page: p, device: ida.clone() }), "{:?}", r.findings);
    let fixed = verify_on(&folder(&s, &homes[0]), &s, &homes[0], &a, Check { repair: true, ..Default::default() }).unwrap();
    assert!(fixed.findings.iter().all(|f| f.fix == Fix::Repaired), "{:?}", fixed.findings);
    let r = verify_on(&folder(&s, &homes[0]), &s, &homes[0], &a, Check::default()).unwrap();
    assert!(r.healthy(), "{:?}", r.findings);

    // the shared copy loses A's latest changes (its log goes back to an older version)
    let old = std::fs::read(logs.join(log_name(p, &ida))).unwrap();
    add_text(page(&mut a, p), "A again");
    a = sync(&s, &homes[0], &a, None);
    std::fs::write(logs.join(log_name(p, &ida)), &old).unwrap();
    let r = verify_on(&folder(&s, &homes[0]), &s, &homes[0], &a, Check { repair: true, ..Default::default() }).unwrap();
    assert!(r.findings.iter().any(|f| f.problem == Problem::LogBehind(p) && f.fix == Fix::Repaired), "{:?}", r.findings);

    // a page changed behind the logs' back (as an older version would): the logs diverge
    let pages = shared.join("LeafNotes/pages");
    let mut sp: Page = serde_json::from_slice(&std::fs::read(pages.join(format!("{p}.json"))).unwrap()).unwrap();
    add_text(&mut sp, "behind the logs");
    let bytes = serde_json::to_vec(&sp).unwrap();
    std::fs::write(pages.join(format!("{p}.json")), &bytes).unwrap();
    edit_library(&shared, |v| v["page_hashes"][p.to_string()] = super::remote::hash(&bytes).into());
    let r = verify_on(&folder(&s, &homes[1]), &s, &homes[1], &b, Check::default()).unwrap();
    assert!(r.findings.iter().any(|f| f.problem == Problem::LogDiverged(p)), "{:?}", r.findings);
    let r = verify_on(&folder(&s, &homes[1]), &s, &homes[1], &b, Check { repair: true, ..Default::default() }).unwrap();
    assert!(r.findings.iter().any(|f| f.problem == Problem::LogDiverged(p) && f.fix == Fix::Repaired), "{:?}", r.findings);
    let r = verify_on(&folder(&s, &homes[1]), &s, &homes[1], &b, Check::default()).unwrap();
    assert!(r.healthy(), "{:?}", r.findings);
    // and both devices end with every word
    for _ in 0..2 {
        a = sync(&s, &homes[0], &a, None);
        b = sync(&s, &homes[1], &b, None);
    }
    assert!(same(&a, &b));
    let text = all_text(&a);
    for w in ["from A", "from B", "A again", "behind the logs"] {
        assert!(text.contains(w), "{w} was lost");
    }
    for d in [shared, homes[0].clone(), homes[1].clone(), homes[2].clone()] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn point_in_time_restore_brings_a_page_back_as_it_was_without_touching_anything_else() {
    let shared = tmp("shared");
    let (s, homes, [mut a, mut b, _]) = three(&shared);
    let p = first_page(&a);
    let para = add_text(page(&mut a, p), "version 1");
    a = sync(&s, &homes[0], &a, None);
    let t1 = history(&homes[0], p).points.last().unwrap().at_ms;
    std::thread::sleep(std::time::Duration::from_millis(5));
    set_text(page(&mut a, p), para, "version 2");
    a = sync(&s, &homes[0], &a, None);
    let t2 = history(&homes[0], p).points.last().unwrap().at_ms;
    assert!(t2 > t1);
    assert!(page_at(&homes[0], p, t1).unwrap().plain_text().contains("version 1"));
    assert!(page_at(&homes[0], p, t2).unwrap().plain_text().contains("version 2"));
    assert!(page_at(&homes[0], p, 1).is_err(), "before the page existed");
    // the page is deleted everywhere (into Recently deleted, where its history stays)
    let (nb, sec) = (a.notebooks[0].id, a.notebooks[0].sections[0].id);
    let gone = page_ref(&a, p).unwrap().clone();
    a.notebooks[0].sections[0].pages.retain(|q| q.id != p);
    a.trash.push(Trashed { label: gone.title.clone(), deleted: now_secs(), item: TrashItem::Page { notebook: nb, section: sec, page: gone }, at: None });
    a = sync(&s, &homes[0], &a, None);
    b = sync(&s, &homes[1], &b, None);
    assert!(page_ref(&b, p).is_none());
    assert!(history(&homes[0], p).deleted);
    assert!(!logs_of(&shared, p).is_empty(), "a page in Recently deleted keeps its history");
    // restored as it was at t1, as a new page; everything else as it was
    let before: Vec<_> = a.notebooks.iter().flat_map(|n| &n.sections).flat_map(|x| &x.pages).map(canon).collect();
    let id = restore_at(&mut a, &homes[0], p, t1).unwrap();
    let after: Vec<_> = a.notebooks.iter().flat_map(|n| &n.sections).flat_map(|x| &x.pages).filter(|q| q.id != id).map(canon).collect();
    assert_eq!(before, after, "restoring changed another page");
    let restored = page_ref(&a, id).unwrap();
    assert!(restored.plain_text().contains("version 1") && restored.title.ends_with("(restored)"));
    sync(&s, &homes[0], &a, None);
    b = sync(&s, &homes[1], &b, None);
    assert!(page_ref(&b, id).is_some_and(|q| q.plain_text().contains("version 1")));
    for d in [shared, homes[0].clone(), homes[1].clone(), homes[2].clone()] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// The history window fetches a log once and previews every point from it: that must be what the
/// one-shot calls give, for this device's log and for the shared one with another device's edits.
#[test]
fn a_log_fetched_once_gives_the_same_history_and_pages_as_the_one_shot_calls() {
    let shared = tmp("shared");
    let (s, homes, [mut a, mut b, _]) = three(&shared);
    let p = first_page(&a);
    add_text(page(&mut a, p), "from A");
    a = sync(&s, &homes[0], &a, None);
    b = sync(&s, &homes[1], &b, None);
    std::thread::sleep(std::time::Duration::from_millis(5));
    add_text(page(&mut b, p), "from B");
    sync(&s, &homes[1], &b, None);
    let local = super::history::local_log(&homes[0], p);
    assert_eq!(super::history::history_in(&local, p), history(&homes[0], p));
    let remote = super::history::shared_log(&s, &homes[0], p).unwrap();
    let all = super::history::history_in(&remote, p);
    assert_eq!(all, super::history::shared_history(&s, &homes[0], p).unwrap());
    assert!(all.points.len() > history(&homes[0], p).points.len(), "B's edit is only in the shared log");
    let last = all.points.last().unwrap().at_ms;
    let one = |p: Result<Page, String>| canon(&p.unwrap());
    assert!(super::history::page_in(&remote, p, last).unwrap().plain_text().contains("from B"));
    assert_eq!(one(super::history::page_in(&remote, p, last)), one(super::history::shared_page_at(&s, &homes[0], p, last).map_err(|e| e.msg)));
    for pt in history(&homes[0], p).points {
        assert_eq!(one(super::history::page_in(&local, p, pt.at_ms)), one(page_at(&homes[0], p, pt.at_ms)));
    }
    let _ = a;
    for d in [shared, homes[0].clone(), homes[1].clone(), homes[2].clone()] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_page_gone_for_good_takes_its_history_along_here_and_in_the_shared_copy() {
    let shared = tmp("shared");
    let (s, homes, [mut a, mut b, _]) = three(&shared);
    let p = first_page(&a);
    add_text(page(&mut a, p), "soon gone");
    a = sync(&s, &homes[0], &a, None);
    b = sync(&s, &homes[1], &b, None);
    add_text(page(&mut b, p), "B too");
    b = sync(&s, &homes[1], &b, None);
    assert_eq!(logs_of(&shared, p).len(), 2);
    assert!(homes[0].join(LOG_DIR).join(format!("{p}.json")).exists());
    // deleted for good (not into Recently deleted), as emptying it or locking the section does
    a = sync(&s, &homes[0], &a, None);
    a.notebooks[0].sections[0].pages.retain(|q| q.id != p);
    a = sync(&s, &homes[0], &a, None);
    assert!(logs_of(&shared, p).is_empty(), "{:?}", logs_of(&shared, p));
    assert!(!homes[0].join(LOG_DIR).join(format!("{p}.json")).exists());
    assert!(library(&shared)["logs"].get(p.to_string()).is_none());
    b = sync(&s, &homes[1], &b, None);
    assert!(page_ref(&b, p).is_none());
    assert!(!homes[1].join(LOG_DIR).join(format!("{p}.json")).exists());
    assert!(same(&a, &b));
    for d in [shared, homes[0].clone(), homes[1].clone(), homes[2].clone()] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_page_in_the_shared_copys_trash_comes_back_as_a_copy() {
    let shared = tmp("shared");
    let (s, homes, [mut a, _, _]) = three(&shared);
    let p = first_page(&a);
    add_text(page(&mut a, p), "in the trash soon");
    a = sync(&s, &homes[0], &a, None);
    let r = folder(&s, &homes[0]);
    // what the clean-up does with a page nothing names any more: into the trash, first phase
    r.trash_blob(super::remote::Area::Pages, &format!("{p}.json")).unwrap();
    assert_eq!(shared_trash_on(&r).unwrap(), vec![p]);
    let got = from_shared_trash_on(&r, p).unwrap();
    assert!(got.plain_text().contains("in the trash soon"));
    let id = insert_restored(&mut a, got).unwrap();
    assert_ne!(id, p);
    assert!(page_ref(&a, id).unwrap().plain_text().contains("in the trash soon"));
    for d in [shared, homes[0].clone(), homes[1].clone(), homes[2].clone()] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[derive(Clone, Debug)]
enum Step {
    /// Add a marker to the n-th paragraph of the page.
    Append(usize),
    /// A new paragraph with a marker.
    Add,
    /// Delete the n-th paragraph if it holds no marker.
    Delete(usize),
    Sync,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![4 => (0..6usize).prop_map(Step::Append), 2 => Just(Step::Add), 1 => (0..6usize).prop_map(Step::Delete), 3 => Just(Step::Sync)]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 16, ..ProptestConfig::default() })]

    /// Three devices write in one page offline and sync in any order through real rounds: they end
    /// up identical, every word written is there, and no "(other device)" page was ever needed.
    #[test]
    fn real_rounds_converge_and_keep_every_word(steps in prop::collection::vec((0usize..3, step()), 1..24)) {
        let shared = tmp("pshared");
        let (s, homes, mut notes) = three(&shared);
        let p = first_page(&notes[0]);
        let mut marker = 0;
        let mut written: Vec<String> = vec![];
        for (dev, st) in &steps {
            let n = &mut notes[*dev];
            match st {
                Step::Append(i) => {
                    let pg = page(n, p);
                    let texts: Vec<u64> = pg.blocks.iter().filter(|b| matches!(b.kind, Kind::Text { .. })).map(|b| b.id).collect();
                    if texts.is_empty() {
                        continue;
                    }
                    marker += 1;
                    let m = format!("#m{marker}#");
                    let id = texts[i % texts.len()];
                    if let Some(Kind::Text { text, .. }) = pg.blocks.iter_mut().find(|b| b.id == id).map(|b| &mut b.kind) {
                        text.push_str(&m);
                    }
                    written.push(m);
                }
                Step::Add => {
                    marker += 1;
                    let m = format!("#m{marker}#");
                    add_text(page(n, p), &m);
                    written.push(m);
                }
                Step::Delete(i) => {
                    let pg = page(n, p);
                    if pg.blocks.is_empty() {
                        continue;
                    }
                    let k = i % pg.blocks.len();
                    let keep = match &pg.blocks[k].kind {
                        Kind::Text { text, .. } => text.contains("#m"),
                        _ => true,
                    };
                    if !keep {
                        pg.blocks.remove(k);
                    }
                }
                Step::Sync => *n = sync(&s, &homes[*dev], n, None),
            }
        }
        for _ in 0..2 {
            for i in 0..3 {
                notes[i] = sync(&s, &homes[i], &notes[i], None);
            }
        }
        prop_assert!(same(&notes[0], &notes[1]) && same(&notes[1], &notes[2]), "the devices differ");
        let text = all_text(&notes[0]);
        for m in &written {
            prop_assert!(text.contains(m.as_str()), "{} was lost", m);
        }
        prop_assert!(!titles(&notes[0]).iter().any(|t| t.contains("(other device)")), "{:?}", titles(&notes[0]));
        for d in [shared, homes[0].clone(), homes[1].clone(), homes[2].clone()] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
