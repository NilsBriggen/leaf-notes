//! Cross-version migration: notes folders written by older releases open in this one, lose
//! nothing, and after the first save in this release hold nothing of a locked section in plain text.
//!
//! The folders in `src/fixtures/<version>/` were written by those releases' own code
//! (`tools/fixtures/freeze.sh`, see `tools/fixtures/gen_fixture.rs`) and are never regenerated.
//! Each holds `data/` (the notes folder as that release left it), `backup.json` (its Settings › Save
//! a backup) and `expected.json` (everything opened, as that release saw it: the ground truth).
//!
//! What each one covers: an Argon2id-locked section with pictures, PDFs and recordings, a page
//! deleted from it while it was open (in the bin, sealed), a legacy v0 (PBKDF2) locked section, a
//! plain section with a page in the bin and page history, and flashcard progress.
use crate::storage::{self, Loaded, Saver};
use crate::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Every frozen release. Freeze each new release when it ships and add it here.
const FIXTURES: &[&str] = &["v0.4.1", "v0.5.0"];

#[derive(serde::Deserialize)]
struct Expected {
    version: String,
    store: Store,
    bin_pages: BTreeMap<String, Vec<Page>>,
    passwords: BTreeMap<String, String>,
    files: BTreeMap<String, String>,
    never_on_disk: Vec<String>,
    visible: String,
    plain_page: String,
    legacy_section: String,
}

impl Expected {
    fn password(&self, id: u64) -> &str {
        self.passwords.get(&id.to_string()).unwrap_or_else(|| panic!("no password for section {id}"))
    }
}

fn fixture(version: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("fixtures").join(version)
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() {
            copy_dir(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

fn all_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            all_files(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn sha(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

fn load(home: &Path) -> Store {
    match storage::load(home) {
        Ok(Loaded::Store(s, damaged)) => {
            assert!(damaged.is_empty(), "pages that didn't load: {damaged:?}");
            s
        }
        Ok(Loaded::Fresh) => panic!("{} loaded as a fresh install", home.display()),
        Err(e) => panic!("{} doesn't load: {e}", home.display()),
    }
}

fn sections_mut(s: &mut Store) -> impl Iterator<Item = &mut Section> {
    let trash = s.trash.iter_mut().flat_map(|t| match &mut t.item {
        TrashItem::Section { section, .. } => vec![section],
        TrashItem::Notebook(nb) => nb.sections.iter_mut().collect(),
        TrashItem::Page { .. } => vec![],
    });
    s.notebooks.iter_mut().flat_map(|n| n.sections.iter_mut()).chain(trash)
}

/// The notes as a person sees them: binned locked sections decrypted, the lock blobs (re-encrypted
/// with a fresh nonce on every save, upgraded from v0) left out, and with `plain_names` attachment
/// names without their key mark (encrypting a file renames it).
fn seen(store: &Store, bin_pages: &dyn Fn(&Section) -> Vec<Page>, plain_names: bool) -> serde_json::Value {
    let mut s = store.clone();
    for sec in sections_mut(&mut s) {
        if sec.sealed() {
            sec.pages = bin_pages(sec);
        }
        sec.lock = None;
        sec.locked_files.clear();
    }
    if plain_names {
        let mut names = storage::store_files(&s).into_iter().map(|f| (f.clone(), crate::attach::plain_name(&f))).collect::<std::collections::HashMap<_, _>>();
        names.retain(|a, b| a != b);
        let pages =
            s.notebooks.iter_mut().flat_map(|n| n.sections.iter_mut()).flat_map(|x| x.pages.iter_mut()).chain(s.trash.iter_mut().flat_map(
                |t| match &mut t.item {
                    TrashItem::Page { page, .. } => vec![page],
                    TrashItem::Section { section, .. } => section.pages.iter_mut().collect(),
                    TrashItem::Notebook(nb) => nb.sections.iter_mut().flat_map(|x| x.pages.iter_mut()).collect(),
                },
            ));
        crate::attach::rename_refs(pages, &names);
    }
    serde_json::to_value(&s).unwrap()
}

/// Equal, or both sides written next to each other for a diff (the JSON is far too big for a panic message).
#[track_caller]
fn same(got: serde_json::Value, want: serde_json::Value, what: &str) {
    if got != want {
        let dir = std::env::temp_dir().join(format!("ln-migrate-diff-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("got.json"), serde_json::to_vec_pretty(&got).unwrap()).unwrap();
        std::fs::write(dir.join("want.json"), serde_json::to_vec_pretty(&want).unwrap()).unwrap();
        panic!("{what}: see `diff {0}/want.json {0}/got.json`", dir.display());
    }
}

/// Decrypt a closed (binned) locked section with the fixture's password, the way unlocking does.
fn open_closed(exp: &Expected, sec: &Section) -> Vec<Page> {
    let lock = sec.lock.as_ref().unwrap();
    let k = crate::vault::derive_key(exp.password(sec.id), &lock.salt, lock.v).unwrap();
    crate::vault::open(&k, sec.id, lock).unwrap_or_else(|e| panic!("binned locked section {} doesn't open: {e}", sec.id))
}

fn expected_bin(exp: &Expected) -> impl Fn(&Section) -> Vec<Page> + '_ {
    |sec: &Section| exp.bin_pages.get(&sec.id.to_string()).cloned().unwrap_or_else(|| panic!("no expected pages for {}", sec.id))
}

/// The pages of every closed locked section in the bin, decrypted.
fn closed_bins(exp: &Expected, store: &Store) -> Vec<Vec<Page>> {
    let bins: Vec<Vec<Page>> = store
        .trash
        .iter()
        .filter_map(|t| match &t.item {
            TrashItem::Section { section, .. } if section.sealed() => Some(open_closed(exp, section)),
            _ => None,
        })
        .collect();
    assert_eq!(bins.len(), exp.bin_pages.len(), "binned locked sections");
    bins
}

/// The app as it runs on that folder, with every locked section opened with its password (wrong
/// passwords refused first).
fn open_all(exp: &Expected, store: Store, files: &Path) -> NotesApp {
    let mut app = crate::safety::tests::app();
    app.st.locks.files_dir = Some(files.to_path_buf());
    app.store = store;
    let locked: Vec<u64> = app.store.notebooks.iter().flat_map(|n| &n.sections).filter(|s| s.sealed()).map(|s| s.id).collect();
    assert_eq!(locked.len(), 2, "the Argon2id and the legacy v0 section arrive closed");
    for id in locked {
        assert!(app.unlock_section(id, "wrong password").is_err());
        assert!(app.unlock_section(id, &format!("{} ", exp.password(id))).is_err());
        app.unlock_section(id, exp.password(id)).unwrap_or_else(|e| panic!("section {id} doesn't open: {e}"));
    }
    app
}

fn check_files(exp: &Expected, files: &Path, store: &Store, bins: &[Vec<Page>], plain_names: bool) {
    let mut names: Vec<String> = storage::store_files(store).into_iter().collect();
    names.extend(bins.iter().flat_map(|p| crate::model::collect_page_files(p)));
    names.sort();
    names.dedup();
    let mut got = BTreeMap::new();
    for n in names {
        let bytes = crate::attach::read(&files.join(&n)).unwrap_or_else(|e| panic!("{n} can't be read: {e}"));
        got.insert(if plain_names { crate::attach::plain_name(&n) } else { n }, sha(&bytes));
    }
    let want: BTreeMap<String, String> =
        exp.files.iter().map(|(n, h)| (if plain_names { crate::attach::plain_name(n) } else { n.clone() }, h.clone())).collect();
    assert_eq!(got, want, "attachments differ (name → SHA-256 of the plain bytes)");
}

fn migrate(version: &str) {
    let fx = fixture(version);
    let exp: Expected = serde_json::from_slice(&std::fs::read(fx.join("expected.json")).unwrap()).unwrap();
    assert_eq!(format!("v{}", exp.version), version, "fixture folder and the release that wrote it");
    let home = std::env::temp_dir().join(format!("ln-migrate-{version}-{}", new_id()));
    copy_dir(&fx.join("data"), &home);
    let files = home.join("files");
    let legacy: u64 = exp.legacy_section.parse().unwrap();

    // 1. it loads, nothing damaged, locked sections still sealed and unreadable
    let store = load(&home);
    let as_json = serde_json::to_string(&store).unwrap();
    assert!(as_json.contains(&exp.visible), "control: the plain section is there");
    for s in exp.never_on_disk.iter().filter(|s| !s.starts_with("ATTACH<")) {
        assert!(!as_json.contains(s.as_str()), "{s} readable before unlocking");
    }
    let lv = store.notebooks.iter().flat_map(|n| &n.sections).find(|s| s.id == legacy).unwrap().lock.as_ref().unwrap().v;
    assert_eq!(lv, crate::vault::V_PBKDF2, "the legacy section arrives as v0");

    // 2. every locked section opens with its own password, and then everything is as that release had it
    //    (opening may already encrypt files that release left plain: compare names without the key mark)
    let mut app = open_all(&exp, store, &files);
    let bin = |sec: &Section| open_closed(&exp, sec);
    same(seen(&app.store, &bin, true), seen(&exp.store, &expected_bin(&exp), true), &format!("{version}: the notes differ after opening"));
    let bins: Vec<Vec<Page>> = closed_bins(&exp, &app.store);
    check_files(&exp, &files, &app.store, &bins, true);
    let plain_page: u64 = exp.plain_page.parse().unwrap();
    let history = storage::history(&home, plain_page);
    assert!(!history.is_empty(), "page history survived");
    assert!(history.iter().all(|(_, p)| !p.plain_text().contains("(edited)")), "the history holds the version before the edit");

    // 3. the first save in this release: the legacy lock is Argon2id now, every attachment of an opened
    //    locked section is encrypted (0.4.1 kept them plain), and the plain copies are gone
    let sealed = app.sealed().unwrap();
    let mut saver = Saver::default();
    saver.save(&home, &sealed).unwrap();
    storage::remove_stale_plaintexts(&home, &sealed);
    let reloaded = load(&home);
    assert_eq!(serde_json::to_value(&reloaded).unwrap(), serde_json::to_value(&sealed).unwrap(), "{version}: save and reload changed the notes");
    let lv = reloaded.notebooks.iter().flat_map(|n| &n.sections).find(|s| s.id == legacy).unwrap().lock.as_ref().unwrap().v;
    assert_eq!(lv, crate::vault::V_ARGON2, "the legacy v0 lock is upgraded on the first save");
    let mut on_disk = vec![];
    all_files(&home, &mut on_disk);
    for f in &on_disk {
        let bytes = std::fs::read(f).unwrap();
        for s in &exp.never_on_disk {
            assert!(!bytes.windows(s.len()).any(|w| w == s.as_bytes()), "{version}: {s} readable in {} after the upgrade", f.display());
        }
    }
    let gone = storage::gc_local_files(&reloaded, &home, None, 0);
    assert_eq!(gone, 0, "{version}: clean-up deleted files of the upgraded notes");

    // 4. a fresh start on the upgraded folder: still everything, byte for byte
    let app2 = open_all(&exp, reloaded, &files);
    let bins = closed_bins(&exp, &app2.store);
    same(seen(&app2.store, &bin, true), seen(&exp.store, &expected_bin(&exp), true), &format!("{version}: the notes differ after the upgrade"));
    check_files(&exp, &files, &app2.store, &bins, true);
    drop(app);
    drop(app2);

    // 5. that release's backup file restores into this one (with the folder's files next to it)
    let home2 = std::env::temp_dir().join(format!("ln-migrate-bk-{version}-{}", new_id()));
    copy_dir(&fx.join("data").join("files"), &home2.join("files"));
    let backup: Store = serde_json::from_slice(&std::fs::read(fx.join("backup.json")).unwrap()).unwrap();
    let mut fresh = crate::safety::tests::app();
    fresh.replace_with_backup(backup, &home2.join("before-restore.json")).unwrap();
    let restored = open_all(&exp, fresh.store.clone(), &home2.join("files"));
    same(seen(&restored.store, &bin, true), seen(&exp.store, &expected_bin(&exp), true), &format!("{version}: the backup restores differently"));

    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&home2);
}

#[test]
fn v0_4_1_folders_upgrade_losslessly() {
    migrate("v0.4.1");
}

#[test]
fn v0_5_0_folders_upgrade_losslessly() {
    migrate("v0.5.0");
}

#[test]
fn every_frozen_fixture_is_tested() {
    let mut on_disk: Vec<String> = std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("fixtures"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().join("expected.json").is_file())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    on_disk.sort();
    assert_eq!(on_disk, FIXTURES, "a fixture folder without a test, or a test without its folder");
    for v in FIXTURES {
        let frozen = std::fs::read_to_string(fixture(v).join("FROZEN")).unwrap();
        assert!(frozen.contains(&format!("version: {v}")) && frozen.contains("commit: "), "{v}: FROZEN says where it came from");
    }
}
