use super::merge::*;
use super::oauth::*;
use super::run::*;
use super::settings::*;
use super::url::*;
use crate::model::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[test]
fn sign_in_code_from_a_pasted_address() {
    let a = "http://127.0.0.1:33669/?state=abc&code=4%2F0Ab_x-y&scope=email%20openid";
    assert_eq!(redirect_code(a, "abc"), Ok(Some("4/0Ab_x-y".into())));
    assert_eq!(redirect_code(a, "other"), Ok(None), "another sign-in's address");
    assert_eq!(redirect_code("http://127.0.0.1:1/favicon.ico", "abc"), Ok(None));
    assert!(redirect_code("http://127.0.0.1:1/?error=access_denied&state=abc", "abc").is_err());
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ln-sync-{tag}-{}", new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn page_mut<'a>(s: &'a mut Store, title: &str) -> &'a mut Page {
    s.notebooks.iter_mut().flat_map(|n| &mut n.sections).flat_map(|s| &mut s.pages).find(|p| p.title == title).unwrap()
}
fn titles(s: &Store) -> Vec<String> {
    s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).map(|p| p.title.clone()).collect()
}
fn text(p: &Page) -> String {
    p.plain_text()
}

#[test]
fn merges_note_by_note() {
    let base = sample();
    let (mut l, mut r) = (base.clone(), base.clone());
    page_mut(&mut l, "Week 1 — Intro").title = crate::tr("Week 1 — Introduction").into();
    l.notebooks[1].sections[0].pages.clear();
    page_mut(&mut r, "Week 2 — Convolution").blocks.push(Block {
        id: 7,
        pos: [0.0, 0.0],
        width: 300.0,
        tag: Default::default(),
        kind: Kind::Text { text: "flip and slide".into(), heading: 0 },
        t: 0.0,
    });
    r.notebooks[0].sections[0].pages.push(Page::new("Week 3"));
    r.study.insert("card1".into(), CardState { bx: 2, due: 5, ..Default::default() });
    let m = merge(&base, &l, &r).unwrap();
    let t = titles(&m);
    assert!(t.contains(&crate::tr("Week 1 — Introduction").to_string()) && t.contains(&"Week 3".to_string()) && !t.contains(&"Groceries".to_string()), "{t:?}");
    assert!(text(page_mut(&mut m.clone(), "Week 2 — Convolution")).contains("flip and slide"));
    assert_eq!(m.study.get("card1"), Some(&CardState { bx: 2, due: 5, ..Default::default() }));

    // The same text block edited on both sides: the page is kept twice, nothing lost, and inner IDs regenerated.
    let (mut l2, mut r2) = (m.clone(), m.clone());
    for (s, w) in [(&mut l2, "here"), (&mut r2, "there")] {
        if let Kind::Text { text, .. } = &mut page_mut(s, "Week 2 — Convolution").blocks.last_mut().unwrap().kind {
            *text = w.into();
        }
    }
    let m2 = merge(&m, &l2, &r2).unwrap();
    let t2 = titles(&m2);
    assert!(t2.contains(&crate::tr("Week 2 — Convolution (other device)").to_string()), "{t2:?}");
    let all: String = m2.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).map(text).collect();
    assert!(all.contains("here") && all.contains("there"));

    // Deleted here but edited there: kept.
    let (mut l3, mut r3) = (m.clone(), m.clone());
    l3.notebooks[0].sections[0].pages.retain(|p| p.title != "Week 3");
    page_mut(&mut r3, "Week 3").title = crate::tr("Week 3 — Sampling").into();
    assert!(titles(&merge(&m, &l3, &r3).unwrap()).contains(&crate::tr("Week 3 — Sampling").to_string()));

    // Both sides added to Recently deleted: both kept.
    let (mut l4, mut r4) = (m.clone(), m.clone());
    l4.trash.push(Trashed { label: "a".into(), deleted: 1, item: TrashItem::Notebook(l4.notebooks[1].clone()), at: None });
    r4.trash.push(Trashed { label: "b".into(), deleted: 2, item: TrashItem::Notebook(r4.notebooks[1].clone()), at: None });
    assert_eq!(merge(&m, &l4, &r4).unwrap().trash.len(), 2);

    // A locked section changed on both devices: both encrypted versions are kept.
    let mut b5 = m.clone();
    let sec = &mut b5.notebooks[1].sections[0];
    sec.lock = Some(Lock { v: 1, salt: "s".into(), nonce: "n0".into(), data: "d0".into(), kdf: None });
    sec.pages = vec![sec.placeholder()];
    let (mut l5, mut r5) = (b5.clone(), b5.clone());
    l5.notebooks[1].sections[0].lock.as_mut().unwrap().data = "here".into();
    r5.notebooks[1].sections[0].lock.as_mut().unwrap().data = "there".into();
    let m5 = merge(&b5, &l5, &r5).unwrap();
    let secs = &m5.notebooks[1].sections;
    assert_eq!(secs.len(), 2);
    assert!(secs[1].name.ends_with("(other device)") && secs[1].pages[0].id == secs[1].id);
    assert_eq!((secs[0].lock.as_ref().unwrap().data.as_str(), secs[1].lock.as_ref().unwrap().data.as_str()), ("here", "there"));
}

#[test]
fn edits_survive_a_lock_from_another_device() {
    let base = sample();
    let locked = |s: &mut Store| {
        let sec = &mut s.notebooks[0].sections[0];
        sec.lock = Some(Lock { v: 1, salt: "s".into(), nonce: "n".into(), data: "d".into(), kdf: None });
        sec.pages = vec![sec.placeholder()];
    };
    let mut edited = base.clone();
    let t = edited.notebooks[0].sections[0].pages[0].title.clone();
    page_mut(&mut edited, &t).title = "written meanwhile".into();
    let mut l = base.clone();
    locked(&mut l);
    for m in [merge(&base, &l, &edited).unwrap(), merge(&base, &edited, &l).unwrap()] {
        let secs = &m.notebooks[0].sections;
        assert!(secs[0].sealed() && secs[0].pages.len() == 1, "the locked section holds only its placeholder");
        assert!(secs[1].lock.is_none() && secs[1].name.ends_with("(other device)"));
        assert!(secs[1].pages.iter().any(|p| p.title == "written meanwhile"));
    }
    let mut bad = l.clone();
    bad.notebooks[0].sections[0].pages.push(Page::new("stray"));
    let m = merge(&l, &l, &bad).unwrap();
    assert!(m.notebooks[0].sections[0].sealed() && m.notebooks[0].sections[1].pages[0].title == "stray");
}

fn run(s: &SyncSettings, home: &Path, local: &Store, first: Option<First>, quick: bool) -> Result<Outcome, String> {
    let r = super::run::run(s, home, local, first, quick).map_err(|e| e.msg);
    if let Ok(Outcome::Synced { base, .. }) = &r {
        base.commit(home).unwrap();
    }
    r
}

#[test]
fn syncs_two_devices_through_a_folder() {
    let shared = tmp("shared");
    let (a, b) = (tmp("a"), tmp("b"));
    let cfg = SyncSettings { via: Via::Folder, folder: shared.display().to_string(), ..Default::default() };

    // Device A starts with a referenced picture AND an unreferenced local orphan.
    std::fs::create_dir_all(a.join("files")).unwrap();
    std::fs::write(a.join("files/123.png"), b"png").unwrap();
    std::fs::write(a.join("files/orphan.png"), b"junk").unwrap();
    let mut sa = sample();
    sa.notebooks[0].sections[0].pages[0].blocks.push(block(0.0, 0.0, 200.0, Kind::Image { file: "123.png".into() }));
    let Ok(Outcome::Synced { store: s1, up: 1, .. }) = run(&cfg, &a, &sa, None, false) else { panic!("first sync should upload only the 1 referenced file") };
    sa = s1;
    assert!(shared.join("LeafNotes/library.json").exists(), "v2 manifest written");
    assert!(!shared.join("LeafNotes/files/orphan.png").exists(), "unreferenced local orphan never uploaded");

    // A new device with only the untouched sample notebook takes the synced notes without asking.
    let c = tmp("c");
    let Ok(Outcome::Synced { store: sc, .. }) = run(&cfg, &c, &sample(), None, false) else { panic!("the sample shouldn't ask") };
    assert!(same(&sc, &sa));
    let _ = std::fs::remove_dir_all(c);

    // Device B has its own notes: asked first, then joins.
    let mut sb = sample();
    sb.notebooks[0].sections[0].pages[0].title = "My own page".into();
    assert!(matches!(run(&cfg, &b, &sb, None, false), Ok(Outcome::AskFirst { .. })));
    let Ok(Outcome::Synced { store: mut sb, down: 1, .. }) = run(&cfg, &b, &sb, Some(First::UseShared), false) else { panic!("join") };
    assert_eq!(std::fs::read(b.join("files/123.png")).unwrap(), b"png");
    assert!(same(&sa, &sb));

    // Incremental per-page check: editing one page only rewrites that page file on remote.
    let untouched_id = sa.notebooks[1].sections[0].pages[0].id;
    let untouched_path = shared.join("LeafNotes/pages").join(format!("{untouched_id}.json"));
    let before_mtime = std::fs::metadata(&untouched_path).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(20));

    page_mut(&mut sa, "Week 1 — Intro").title = "Intro (A)".into();
    page_mut(&mut sb, "Groceries").title = "Groceries (B)".into();
    let Ok(Outcome::Synced { store: sa2, .. }) = run(&cfg, &a, &sa, None, false) else { panic!() };
    assert_eq!(std::fs::metadata(&untouched_path).unwrap().modified().unwrap(), before_mtime, "unchanged page was not rewritten");
    let Ok(Outcome::Synced { store: sb2, .. }) = run(&cfg, &b, &sb, None, false) else { panic!() };
    let Ok(Outcome::Synced { store: sa3, .. }) = run(&cfg, &a, &sa2, None, false) else { panic!() };
    assert!(same(&sa3, &sb2));
    let t = titles(&sa3);
    assert!(t.contains(&"Intro (A)".into()) && t.contains(&"Groceries (B)".into()), "{t:?}");

    // Safe remote attachment GC: removing the image block and syncing prunes 123.png remotely.
    let mut sa4 = sa3.clone();
    sa4.notebooks[0].sections[0].pages[0].blocks.retain(|bl| !matches!(&bl.kind, Kind::Image { file } if file == "123.png"));
    let Ok(Outcome::Synced { store: sa5, .. }) = run(&cfg, &a, &sa4, None, false) else { panic!() };
    assert!(!shared.join("LeafNotes/files/123.png").exists(), "orphaned remote attachment pruned");

    // A damaged shared manifest is never overwritten.
    std::fs::write(shared.join("LeafNotes/library.json"), b"{broken").unwrap();
    assert!(run(&cfg, &a, &sa5, None, false).is_err());
    assert_eq!(std::fs::read(shared.join("LeafNotes/library.json")).unwrap(), b"{broken");

    // Copies get their own IDs (including inner IDs), and locked placeholders keep their section's ID.
    let mut twice = sa5.clone();
    let mut copy = twice.notebooks[0].clone();
    copy.sections[0].lock = Some(Lock { v: 1, salt: "s".into(), nonce: "n".into(), data: "d".into(), kdf: None });
    copy.sections[0].pages = vec![copy.sections[0].placeholder()];
    twice.notebooks.push(copy);
    dedupe(&mut twice);
    let sec = &twice.notebooks[2].sections[0];
    assert!(sec.id != twice.notebooks[0].sections[0].id && sec.pages[0].id == sec.id);

    // Network URL security policy: loopback auto-allowed, LAN requires opt-in, public rejected.
    assert!(validate_http_url("https://cloud.example.com/dav", false).is_ok());
    assert!(validate_http_url("http://localhost:11434/v1", false).is_ok());
    assert!(validate_http_url("http://127.0.0.1:8080/dav", false).is_ok());
    assert!(validate_http_url("http://[::1]:80/dav", false).is_ok());
    assert!(validate_http_url("http://192.168.1.5:8080/dav", false).is_err());
    assert!(validate_http_url("http://192.168.1.5:8080/dav", true).is_ok());
    assert!(validate_http_url("http://nas.local/dav", false).is_err());
    assert!(validate_http_url("http://nas.local/dav", true).is_ok());
    assert!(validate_http_url("http://10.evil.com", true).is_err());
    assert!(validate_http_url("http://127.0.0.1@evil.com", true).is_err());
    assert!(validate_http_url("http://8.8.8.8/dav", true).is_err());

    // Names from other devices can't escape the files folder.
    assert!(!safe_name("../x") && !safe_name("a/b") && !safe_name(".hidden") && safe_name("123.png"));
    assert_eq!((dec("4%2F0Ab%3D+x"), dec("bad%2"), enc("a b/'")), ("4/0Ab= x".to_string(), "bad%2".to_string(), "a%20b%2F%27".to_string()));
    assert_eq!(id_email("x.eyJlbWFpbCI6ImFAYi5jIn0.y"), "a@b.c");

    // A folder that doesn't exist is refused, not created.
    let missing = SyncSettings { folder: shared.join("nope").display().to_string(), ..cfg.clone() };
    assert!(run(&missing, &a, &sa5, None, false).is_err() && !shared.join("nope").exists());
    for d in [shared, a, b] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn migrates_legacy_v1_notes_json_to_v2_per_page_sync() {
    let shared = tmp("v1-shared");
    let a = tmp("v1-a");
    std::fs::create_dir_all(shared.join("LeafNotes/files")).unwrap();
    let mut legacy_store = sample();
    legacy_store.notebooks[0].sections[0].pages[0].title = "From legacy v1".into();
    let v1_bytes = serde_json::to_vec(&serde_json::json!({
        "format": 1,
        "store": &legacy_store,
        "files": []
    }))
    .unwrap();
    std::fs::write(shared.join("LeafNotes/notes.json"), &v1_bytes).unwrap();

    let cfg = SyncSettings { via: Via::Folder, folder: shared.display().to_string(), ..Default::default() };
    let Ok(Outcome::Synced { store, .. }) = run(&cfg, &a, &sample(), None, false) else { panic!("migration should succeed") };
    assert_eq!(store.notebooks[0].sections[0].pages[0].title, "From legacy v1");
    assert!(shared.join("LeafNotes/library.json").exists(), "upgraded to v2 library.json");
    let p0_id = store.notebooks[0].sections[0].pages[0].id;
    assert!(shared.join("LeafNotes/pages").join(format!("{p0_id}.json")).exists(), "per-page file written");
    for d in [shared, a] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_cancelled_sync_changes_nothing_and_a_later_one_still_works() {
    use crate::jobs::CancelToken;
    let shared = tmp("cancel-shared");
    let a = tmp("cancel-a");
    let cfg = SyncSettings { via: Via::Folder, folder: shared.display().to_string(), ..Default::default() };
    let cancel = CancelToken::new();
    cancel.cancel();
    let r = run_cancellable(&cfg, &a, &sample(), None, false, &cancel);
    assert!(matches!(&r, Err(e) if is_cancelled(&e.msg)), "a cancelled sync reports the cancel marker");
    assert!(!shared.join("LeafNotes/library.json").exists(), "nothing was committed to the shared folder");
    assert!(!a.join(crate::sync::BASE_FILE).exists(), "no base state was written");
    // the same settings sync normally afterwards
    assert!(matches!(run(&cfg, &a, &sample(), None, false), Ok(Outcome::Synced { .. })));
    assert!(shared.join("LeafNotes/library.json").exists());
    assert!(!is_cancelled("Another device kept syncing"));
}

/// A locked section's pictures leave the device only encrypted: the shared copy and the other
/// device get the encrypted file, which opens there once the section is unlocked; the plain original
/// (left behind until the next save) never goes up.
#[test]
fn locked_section_attachments_sync_only_encrypted() {
    let shared = tmp("enc-shared");
    let (a, b) = (tmp("enc-a"), tmp("enc-b"));
    let cfg = SyncSettings { via: Via::Folder, folder: shared.display().to_string(), ..Default::default() };
    std::fs::create_dir_all(a.join("files")).unwrap();
    std::fs::write(a.join("files/5.png"), b"secret pixels").unwrap();
    let salt = crate::vault::new_salt().unwrap();
    let key = crate::vault::key("correct horse", &salt).unwrap();
    let fkey = crate::attach::file_key(&key, &salt);
    let ring = new_id();
    crate::attach::set_keys(ring, [fkey.clone()]);
    let mut store = sample();
    let sec = &mut store.notebooks[0].sections[0];
    let mut pages = vec![Page { blocks: vec![block(0.0, 0.0, 200.0, Kind::Image { file: "5.png".into() })], ..Page::new("Diary") }];
    let renamed = crate::attach::seal_page_files(&mut pages, &a.join("files"), &fkey, None);
    let sealed_name = renamed["5.png"].clone();
    sec.lock = Some(crate::vault::seal(&key, sec.id, &salt, &pages).unwrap());
    sec.locked_files = collect_page_files(&pages);
    sec.pages = vec![sec.placeholder()];

    let Ok(Outcome::Synced { store: sa, up: 1, .. }) = run(&cfg, &a, &store, None, false) else { panic!("one file goes up") };
    let up: Vec<String> = std::fs::read_dir(shared.join("LeafNotes/files")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    assert_eq!(up, std::slice::from_ref(&sealed_name), "only the encrypted copy is shared");
    let raw = std::fs::read(shared.join("LeafNotes/files").join(&sealed_name)).unwrap();
    assert!(!raw.windows(6).any(|w| w == b"secret"), "no plain bytes in the shared folder");

    let Ok(Outcome::Synced { store: sb, down: 1, .. }) = run(&cfg, &b, &sample(), Some(First::UseShared), false) else { panic!("join") };
    assert!(same(&sa, &sb));
    assert_eq!(crate::attach::read(&b.join("files").join(&sealed_name)).unwrap()[..], b"secret pixels"[..], "opens on the other device with the section's key");
    crate::attach::set_keys(ring, []);
    assert!(crate::attach::read(&b.join("files").join(&sealed_name)).is_err(), "and not without it");
    // once saved, the plain original on the first device goes too
    assert_eq!(crate::storage::remove_stale_plaintexts(&a, &sa), 1);
    assert!(!a.join("files/5.png").exists());
    for d in [shared, a, b] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// The Sync health panel's queue: nothing waiting right after a round; an edited page, a new
/// picture and a recording over the limit show up until the next one. Conflict copies are counted.
#[test]
fn health_queue_and_conflict_count() {
    let shared = tmp("q-shared");
    let (a, b) = (tmp("q-a"), tmp("q-b"));
    let cfg = SyncSettings { via: Via::Folder, folder: shared.display().to_string(), max_recording_mb: 1, ..Default::default() };
    let q = super::run::queue(&cfg, &a, &sample());
    assert!(!q.synced_before && q.library);
    let Ok(Outcome::Synced { store: mut sa, .. }) = run(&cfg, &a, &sample(), None, false) else { panic!() };
    let q = super::run::queue(&cfg, &a, &sa);
    assert_eq!((q.synced_before, q.pages, q.library, q.files), (true, 0, false, 0), "{q:?}");
    std::fs::create_dir_all(a.join("files")).unwrap();
    std::fs::write(a.join("files/1.png"), vec![1u8; 4000]).unwrap();
    std::fs::write(a.join("files/2.wav"), vec![0u8; 1_200_000]).unwrap();
    let p = &mut sa.notebooks[0].sections[0].pages[0];
    p.title = "Changed here".into();
    p.blocks.push(block(0.0, 0.0, 100.0, Kind::Image { file: "1.png".into() }));
    p.recordings.push(Recording { id: 9, file: "2.wav".into(), start: 0.0, secs: 1.0 });
    let q = super::run::queue(&cfg, &a, &sa);
    assert_eq!((q.pages, q.files, q.bytes, q.kept_here), (1, 1, 4000, 1), "{q:?}");
    let Ok(Outcome::Synced { store: sa, .. }) = run(&cfg, &a, &sa, None, false) else { panic!() };
    let q = super::run::queue(&cfg, &a, &sa);
    assert_eq!((q.pages, q.files, q.kept_here), (0, 0, 1), "{q:?}");
    // the same paragraph changed on two devices: kept twice on the same page (0.9: the op logs merge
    // paragraph by paragraph, no "(other device)" page), counted, and in the health record
    let mut sa = sa;
    sa.notebooks[0].sections[0].pages[0].blocks.push(block(0.0, 0.0, 100.0, Kind::Text { text: "draft".into(), heading: 0 }));
    let Ok(Outcome::Synced { store: mut sa, .. }) = run(&cfg, &a, &sa, None, false) else { panic!() };
    let Ok(Outcome::Synced { store: mut sb, .. }) = run(&cfg, &b, &sample(), Some(First::UseShared), false) else { panic!() };
    for (s, w) in [(&mut sa, "here"), (&mut sb, "there")] {
        if let Kind::Text { text, .. } = &mut s.notebooks[0].sections[0].pages[0].blocks.last_mut().unwrap().kind {
            *text = w.into();
        }
    }
    let Ok(Outcome::Synced { conflicts: 0, .. }) = run(&cfg, &a, &sa, None, false) else { panic!("A goes first") };
    let Ok(Outcome::Synced { conflicts: 1, store: sb, .. }) = run(&cfg, &b, &sb, None, false) else { panic!("B keeps both") };
    assert_eq!(crate::sync::health(&b).conflicts, 1);
    let page = text(&sb.notebooks[0].sections[0].pages[0]);
    assert!(page.contains("here") && page.contains("there"), "{page}");
    assert!(!titles(&sb).iter().any(|t| t.contains("(other device)")), "{:?}", titles(&sb));
    for d in [shared, a, b] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// The folder lease leaves nothing behind after a round, and a sync round is written to the
/// diagnostics log without the folder's path.
#[test]
fn folder_rounds_release_the_lease_and_log_redacted() {
    let shared = tmp("diag-shared");
    let a = tmp("diag-a");
    let cfg = SyncSettings { via: Via::Folder, folder: shared.display().to_string(), ..Default::default() };
    assert!(matches!(run(&cfg, &a, &sample(), None, false), Ok(Outcome::Synced { .. })));
    assert!(!shared.join("LeafNotes/.sync.lease").exists(), "lease released");
    let log = std::fs::read_to_string(crate::diag::log_path(&a)).unwrap();
    assert!(log.contains(" start via=folder") && log.contains(" done up=0"), "{log}");
    assert!(!log.contains(&shared.display().to_string()) && !log.contains(&a.display().to_string()), "{log}");
    let missing = SyncSettings { folder: shared.join("nope").display().to_string(), ..cfg.clone() };
    assert!(run(&missing, &a, &sample(), None, false).is_err());
    let log = std::fs::read_to_string(crate::diag::log_path(&a)).unwrap();
    assert!(log.lines().last().unwrap().contains(" error The folder <sync folder> doesn't exist."), "{log}");
    for d in [shared, a] {
        let _ = std::fs::remove_dir_all(d);
    }
}
