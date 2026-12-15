//! Backup → restore round trip into a fresh notes folder, the way a person moves to a new machine:
//! Settings › Save a backup (one JSON file, locked sections sealed) plus the `files/` folder that the
//! backup row says attachments stay in, then "Replace everything with the backup" on a fresh install.
//! What comes back must be identical: every notebook, section, page, block, stroke, recording, the bin,
//! flashcard progress, both locked sections (one open, one closed when backed up) and every attachment
//! byte, and nothing in the restored folder may look like an orphan to attachment clean-up.
use crate::storage::{self, Loaded, Saver};
use crate::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const PW_OPEN: &str = "correct horse battery staple";
const PW_CLOSED: &str = "Tr0ub4dor&3 — ünïcødé";

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ln-roundtrip-{tag}-{}", new_id()));
    std::fs::create_dir_all(d.join("files")).unwrap();
    d
}

/// Bytes that catch truncation, text-mode mangling and encoding slips: every byte value, then noise.
fn blob(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed | 1;
    (0..len)
        .map(|i| {
            if i < 256 {
                i as u8
            } else {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            }
        })
        .collect()
}

fn sha(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

/// A page with every kind of content, and a picture, a file and a recording stored in `dir/files/`.
fn rich_page(title: &str, secret: &str, dir: &Path, made: &mut BTreeMap<String, Vec<u8>>) -> Page {
    let mut p = Page::new(title);
    p.paper = Paper::Cornell;
    p.level = 1;
    let id = new_id();
    let (img, doc, wav) = (format!("{id}-pic.png"), format!("{id}-doc.pdf"), format!("{id}-rec.wav"));
    for (i, name) in [&img, &doc, &wav].into_iter().enumerate() {
        let bytes = blob(id.wrapping_add(i as u64), 4096 + i * 777);
        std::fs::write(dir.join("files").join(name), &bytes).unwrap();
        made.insert(name.clone(), bytes);
    }
    let block = |kind: Kind, y: f32| Block { id: new_id(), pos: [12.345_679, y], width: 333.3, tag: Tag::Important, kind, t: 1_765_000_000.123_456 };
    p.blocks = vec![
        block(Kind::Text { text: format!("{secret} · Grüezi \"quotes\" \\ back\\slash\n\ttab 🍃"), heading: 2 }, 0.1),
        block(Kind::Math { src: r"\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt\pi}{2}".into() }, 40.0),
        block(Kind::Checklist { items: vec![(true, "done".into()), (false, "open".into())] }, 80.0),
        block(Kind::Table { rows: vec![vec!["a|b".into(), "".into()], vec!["1".into(), "2\n3".into()]] }, 120.0),
        block(Kind::Code { lang: "rust".into(), code: "fn main() {}\n".into() }, 160.0),
        block(Kind::Link { url: "https://example.org/?q=1&x=ä".into(), title: "".into() }, 200.0),
        block(Kind::Image { file: img }, 240.0),
        block(Kind::File { file: doc, name: "Lecture 3 – Übung.pdf".into(), size: 4096 + 777 }, 280.0),
    ];
    p.strokes = vec![Stroke {
        audio: None,
        id: new_id(),
        points: vec![[0.1, 0.2, 0.3], [f32::MAX, f32::MIN_POSITIVE, -0.0]],
        color: [1, 2, 3, 200],
        width: 2.5,
        highlighter: true,
        pen: PenKind::Calligraphy,
        t: 0.1,
    }];
    p.recordings = vec![Recording { id: new_id(), file: wav, start: 1_765_000_000.987_654_3, secs: 12.75 }];
    p.cards = vec![DeckCard::new(&format!("{secret} front"), "back ∮")];
    p
}

/// Every name the library points at, inside or outside locked sections and the bin.
fn referenced(s: &Store) -> BTreeSet<String> {
    storage::store_files(s).into_iter().collect()
}

fn json(s: &Store) -> serde_json::Value {
    serde_json::to_value(s).unwrap()
}

#[test]
fn backup_and_restore_into_a_fresh_folder_keeps_everything() {
    let (src, dst) = (tmp("src"), tmp("dst"));
    let mut made = BTreeMap::new();
    let mut app = crate::safety::tests::app();
    let sample_files = referenced(&app.store);

    // a populated library: rich pages (with attachments) in two to-be-locked sections and a plain one
    assert!(app.store.notebooks[0].sections.len() >= 2, "the sample has two sections to lock");
    let (open_sec, closed_sec) = (app.store.notebooks[0].sections[0].id, app.store.notebooks[0].sections[1].id);
    let (s_open, s_closed, s_plain) = (format!("open-secret-{}", new_id()), format!("closed-secret-{}", new_id()), format!("plain-{}", new_id()));
    let p = rich_page("Opened locked page", &s_open, &src, &mut made);
    app.store.notebooks[0].sections[0].pages.push(p);
    let p = rich_page("Closed locked page", &s_closed, &src, &mut made);
    app.store.notebooks[0].sections[1].pages.push(p);
    let mut plain = Section { id: new_id(), name: "Plain ✓".into(), color: [9, 8, 7], pages: vec![], lock: None, locked_files: vec![] };
    plain.pages.push(rich_page("Plain page", &s_plain, &src, &mut made));
    let binned = rich_page("Binned page", &s_plain, &src, &mut made);
    let binned_id = binned.id;
    plain.pages.push(binned);
    app.store.notebooks[0].sections.push(plain);
    app.delete(binned_id);
    assert!(app.store.trash.iter().any(|t| matches!(&t.item, TrashItem::Page { page, .. } if page.id == binned_id)), "binned page kept with its files");
    app.store.study.insert(card_key("What is ∮?"), CardState { bx: 3, due: 1_800_000_000, ..Default::default() });

    // one locked section opened in this session, one closed
    app.lock_section(open_sec, PW_OPEN).unwrap();
    app.unlock_section(open_sec, PW_OPEN).unwrap();
    app.lock_section(closed_sec, PW_CLOSED).unwrap();
    assert!(app.store.notebooks[0].sections[1].sealed() && !app.store.notebooks[0].sections[0].sealed());
    let want_files: BTreeSet<String> = made.keys().cloned().chain(sample_files.iter().cloned()).collect();
    assert_eq!(made.len(), 12);

    // the backup: one file, no locked secret readable in it
    let backup = src.join("exports").join("leaf-notes-backup.json");
    app.write_backup(&backup).unwrap();
    let text = std::fs::read_to_string(&backup).unwrap();
    assert!(!text.contains(&s_open) && !text.contains(&s_closed), "a locked section left the app in plain text");
    assert!(text.contains(&s_plain), "control: unlocked content is in the backup");
    let parsed: Store = serde_json::from_str(&text).unwrap();
    assert_eq!(referenced(&parsed), want_files, "the backup still names every attachment (closed sections via their manifest)");

    // a fresh folder: the backup file and the files folder, nothing else
    for e in std::fs::read_dir(src.join("files")).unwrap().flatten() {
        std::fs::copy(e.path(), dst.join("files").join(e.file_name())).unwrap();
    }
    let mut fresh = crate::safety::tests::app();
    fresh.replace_with_backup(parsed.clone(), &dst.join("before-restore.json")).unwrap();
    assert_eq!(json(&fresh.store), json(&parsed), "restoring changed the backup");
    assert!(fresh.store.notebooks[0].sections[0].sealed(), "a restored lock starts closed");
    Saver::default().save(&dst, &fresh.store).unwrap();
    let Ok(Loaded::Store(loaded, damaged)) = storage::load(&dst) else { panic!("restored folder doesn't load") };
    assert!(damaged.is_empty(), "damaged pages after restore: {damaged:?}");
    assert_eq!(json(&loaded), json(&parsed), "saved and reloaded library differs from the backup");
    let on_disk = std::fs::read_to_string(dst.join(storage::LIBRARY)).unwrap()
        + &std::fs::read_dir(dst.join("pages")).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap()).collect::<String>();
    assert!(!on_disk.contains(&s_open) && !on_disk.contains(&s_closed), "restored folder holds a locked secret in plain text");

    // attachments: all there, byte for byte, and clean-up sees none of them as orphans
    assert_eq!(referenced(&loaded), want_files);
    assert_eq!(storage::gc_local_files(&loaded, &dst, None, 0), 0, "clean-up deleted an attachment of the restored library");
    for (name, bytes) in &made {
        let got = std::fs::read(dst.join("files").join(name)).unwrap_or_default();
        assert_eq!(sha(&got), sha(bytes), "{name} differs after restore");
    }

    // the locked sections open with their own passwords only, and then everything matches the original
    fresh.store = loaded;
    assert!(fresh.unlock_section(open_sec, PW_CLOSED).is_err(), "opened with the other section's password");
    assert!(fresh.unlock_section(closed_sec, "").is_err());
    fresh.unlock_section(open_sec, PW_OPEN).unwrap();
    fresh.unlock_section(closed_sec, PW_CLOSED).unwrap();
    app.unlock_section(closed_sec, PW_CLOSED).unwrap();
    assert_eq!(json(&fresh.store), json(&app.store), "the restored library differs from the original");
    let page_with = |s: &Store, secret: &str| s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).any(|p| p.plain_text().contains(secret));
    assert!(page_with(&fresh.store, &s_open) && page_with(&fresh.store, &s_closed), "control: the locked pages really came back");

    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
}

/// The encrypted `.leafbak` backup through the app: a saved notes folder (two locked sections, one
/// open, attachments, the bin) out to one file and back into a fresh install, the way Settings ›
/// Encrypted backup does it. Everything comes back; a wrong password changes nothing.
#[test]
fn leafbak_backup_and_restore_through_the_app_keeps_everything() {
    let (src, dst) = (tmp("lb-src"), tmp("lb-dst"));
    let mut made = BTreeMap::new();
    let mut app = crate::safety::tests::app();
    let (open_sec, closed_sec) = (app.store.notebooks[0].sections[0].id, app.store.notebooks[0].sections[1].id);
    let (s_open, s_closed, s_plain) = (format!("lb-open-{}", new_id()), format!("lb-closed-{}", new_id()), format!("lb-plain-{}", new_id()));
    let p = rich_page("Opened locked page", &s_open, &src, &mut made);
    app.store.notebooks[0].sections[0].pages.push(p);
    let p = rich_page("Closed locked page", &s_closed, &src, &mut made);
    app.store.notebooks[0].sections[1].pages.push(p);
    let plain = rich_page("Plain page", &s_plain, &src, &mut made);
    app.store.notebooks[0].sections.push(Section {
        id: new_id(),
        name: "Plain".into(),
        color: [1, 2, 3],
        pages: vec![plain],
        lock: None,
        locked_files: vec![],
    });
    app.lock_section(open_sec, PW_OPEN).unwrap();
    app.unlock_section(open_sec, PW_OPEN).unwrap();
    app.lock_section(closed_sec, PW_CLOSED).unwrap();
    let sealed = app.sealed().unwrap();
    Saver::default().save(&src, &sealed).unwrap();

    let bak = tmp("lb-out").join("notes.leafbak");
    let pw = "a long backup passphrase ✓";
    let s = crate::leafbak::export(&src, &bak, pw, &crate::leafbak::BACKUP_KDF).unwrap();
    assert!(s.files as usize >= made.len() + 2, "library, pages and every attachment: {s:?}");
    let raw = std::fs::read(&bak).unwrap();
    for secret in [&s_open, &s_closed, &s_plain] {
        assert!(!raw.windows(secret.len()).any(|w| w == secret.as_bytes()), "nothing readable in the file, not even unlocked pages");
    }

    // a wrong password: refused, and the fresh folder is exactly as it was
    assert!(crate::vaultbak::restore_into(&bak, "wrong", &dst).is_err());
    assert!(!dst.join("restored").exists() && std::fs::read_dir(dst.join("files")).unwrap().next().is_none());

    let restored = crate::vaultbak::restore_into(&bak, pw, &dst).unwrap();
    assert!(!dst.join("restored").exists(), "the unpacked copy is gone");
    let mut fresh = crate::safety::tests::app();
    fresh.replace_with_backup(restored, &dst.join("before-restore.json")).unwrap();
    assert_eq!(json(&fresh.store), json(&sealed), "the restored notes are the saved ones");
    assert!(fresh.store.notebooks[0].sections[0].sealed() && fresh.store.notebooks[0].sections[1].sealed(), "restored locks start closed");
    for (name, bytes) in &made {
        assert_eq!(sha(&std::fs::read(dst.join("files").join(name)).unwrap_or_default()), sha(bytes), "{name}");
    }
    fresh.unlock_section(open_sec, PW_OPEN).unwrap();
    fresh.unlock_section(closed_sec, PW_CLOSED).unwrap();
    app.unlock_section(closed_sec, PW_CLOSED).unwrap();
    assert_eq!(json(&fresh.store), json(&app.store), "with both locks open, the same notes as the original");
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
}
