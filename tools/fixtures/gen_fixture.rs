//! Fixture generator for the cross-version migration tests (`src/migration_tests.rs`).
//!
//! Compiled with this release's tests (so it can't rot) but only run by `tools/fixtures/freeze.sh
//! <git-ref> <version>`: that checks out an old release in a temporary worktree, copies this file in
//! as `src/fixture_gen.rs` (plus a small `src/fixture_hook.rs` for the few calls that differ between
//! releases), and runs it there, so the data folder in `src/fixtures/<version>/` is written by that
//! release's own code. It has to compile against every release from 0.4.1 on: use only APIs that
//! 0.4.1 already had, and put anything newer behind `fixture_hook`.
//!
//! Output (`LEAFNOTES_FIXTURE_OUT`):
//! - `data/`: the notes folder exactly as that release leaves it on disk (library.json, pages/,
//!   history/, files/)
//! - `backup.json`: Settings ▸ Save a backup of the same notes
//! - `expected.json`: the ground truth: every section opened, every binned locked page decrypted,
//!   the SHA-256 of every attachment's plain bytes, the passwords and the strings that must never be
//!   readable on disk once the current release has upgraded the folder.
use crate::fixture_hook;
use crate::storage::Saver;
use crate::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const PW_A: &str = "correct horse battery staple";
pub const PW_LEGACY: &str = "Tr0ub4dor&3 — ünïcødé";

fn blob(seed: u64, len: usize, marker: &str) -> Vec<u8> {
    let mut x = seed | 1;
    let mut v: Vec<u8> = (0..len)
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
        .collect();
    // a readable marker in the middle: a plain copy on disk is found by a byte search
    let at = len / 2;
    v[at..at + marker.len()].copy_from_slice(marker.as_bytes());
    v
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn rich_page(title: &str, secret: &str, files: &Path) -> Page {
    let mut p = Page::new(title);
    p.paper = Paper::Cornell;
    p.level = 1;
    let id = new_id();
    let (img, doc, wav) = (format!("{id}-pic.png"), format!("{id}-doc.pdf"), format!("{id}-rec.wav"));
    for (i, name) in [&img, &doc, &wav].into_iter().enumerate() {
        std::fs::write(files.join(name), blob(id.wrapping_add(i as u64), 4096 + i * 777, &format!("ATTACH<{secret}>"))).unwrap();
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

fn pages_of(s: &Store) -> impl Iterator<Item = &Page> {
    s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages)
}

#[test]
#[ignore = "writes a migration fixture; run by tools/fixtures/freeze.sh"]
fn write_fixture() {
    let out = PathBuf::from(std::env::var("LEAFNOTES_FIXTURE_OUT").expect("LEAFNOTES_FIXTURE_OUT"));
    let data = out.join("data");
    let files = data.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let mut app = crate::safety::tests::app();
    fixture_hook::set_files_dir(&mut app, &files);

    let nb = &app.store.notebooks[0];
    assert!(nb.sections.len() >= 2);
    let (sec_a, sec_legacy) = (nb.sections[0].id, nb.sections[1].id);
    let s_a = "locked-a-secret-7f3d";
    let s_bin = "locked-bin-secret-1c9e";
    let s_legacy = "legacy-v0-secret-52aa";
    let s_plain = "plain-visible-text-0b44";

    // section A: Argon2id lock, a rich page with attachments, and a page deleted from it while open
    let p = rich_page("Locked page A", s_a, &files);
    app.store.notebooks[0].sections[0].pages.push(p);
    let binned_locked = rich_page("Locked page deleted", s_bin, &files);
    let binned_locked_id = binned_locked.id;
    app.store.notebooks[0].sections[0].pages.push(binned_locked);
    app.lock_section(sec_a, PW_A).unwrap();
    app.unlock_section(sec_a, PW_A).unwrap();
    app.delete(binned_locked_id);

    // section "legacy": a v0 (PBKDF2) lock as the oldest releases wrote it, no attachments, no manifest
    {
        let s = &mut app.store.notebooks[0].sections[1];
        s.pages.push(Page::new(s_legacy));
        let salt = crate::vault::new_salt().unwrap();
        let k = crate::vault::derive_key(PW_LEGACY, &salt, crate::vault::V_PBKDF2).unwrap();
        s.lock = Some(crate::vault::seal_v0_for_test(&k, &salt, &s.pages).unwrap());
        s.pages = vec![s.placeholder()];
        s.locked_files = vec![];
    }

    // a plain section, a page of it in the bin, flashcard progress
    let mut plain = Section { id: new_id(), name: "Plain ✓".into(), color: [9, 8, 7], pages: vec![], lock: None, locked_files: vec![] };
    plain.pages.push(rich_page("Plain page", s_plain, &files));
    let binned = rich_page("Plain binned page", s_plain, &files);
    let (plain_id, plain_page, binned_id) = (plain.id, plain.pages[0].id, binned.id);
    plain.pages.push(binned);
    app.store.notebooks[0].sections.push(plain);
    app.delete(binned_id);
    app.store.study.insert(card_key("What is ∮?"), CardState { bx: 3, due: 1_800_000_000, ..Default::default() });

    // saved twice, the plain page changed in between: page history on disk too
    let mut saver = Saver::default();
    let first = app.sealed().unwrap();
    saver.save(&data, &first).unwrap();
    fixture_hook::after_save(&data, &first);
    for p in app.store.notebooks.iter_mut().flat_map(|n| n.sections.iter_mut()).filter(|s| s.id == plain_id).flat_map(|s| s.pages.iter_mut()) {
        if let Kind::Text { text, .. } = &mut p.blocks[0].kind {
            text.push_str(" (edited)");
        }
    }
    let sealed = app.sealed().unwrap();
    saver.save(&data, &sealed).unwrap();
    fixture_hook::after_save(&data, &sealed);
    std::fs::write(out.join("backup.json"), serde_json::to_vec_pretty(&sealed).unwrap()).unwrap();

    // the ground truth: everything opened
    app.unlock_section(sec_legacy, PW_LEGACY).unwrap();
    let mut passwords = BTreeMap::new();
    passwords.insert(sec_a.to_string(), PW_A.to_string());
    passwords.insert(sec_legacy.to_string(), PW_LEGACY.to_string());
    let mut bin_pages: BTreeMap<String, Vec<Page>> = BTreeMap::new();
    for t in &app.store.trash {
        if let TrashItem::Section { section, .. } = &t.item {
            let lock = section.lock.as_ref().unwrap();
            let k = crate::vault::derive_key(PW_A, &lock.salt, lock.v).unwrap();
            bin_pages.insert(section.id.to_string(), crate::vault::open(&k, section.id, lock).unwrap());
            passwords.insert(section.id.to_string(), PW_A.to_string());
        }
    }
    assert_eq!(bin_pages.len(), 1, "the page deleted from the opened locked section is in the bin, sealed");
    let mut names: Vec<String> = crate::storage::store_files(&app.store).into_iter().collect();
    names.extend(bin_pages.values().flat_map(|p| crate::model::collect_page_files(p)));
    names.sort();
    names.dedup();
    let mut shas = BTreeMap::new();
    for n in &names {
        let bytes = fixture_hook::read_plain(&files.join(n));
        shas.insert(n.clone(), hex(&Sha256::digest(&bytes)));
    }
    assert_eq!(shas.len(), 12, "4 rich pages with 3 attachments each");
    let never_on_disk = vec![s_a.to_string(), s_bin.to_string(), s_legacy.to_string(), format!("ATTACH<{s_a}>"), format!("ATTACH<{s_bin}>")];
    assert!(pages_of(&app.store).any(|p| p.id == plain_page));
    let expected = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "store": app.store,
        "bin_pages": bin_pages,
        "passwords": passwords,
        "files": shas,
        "never_on_disk": never_on_disk,
        "visible": s_plain,
        "plain_page": plain_page.to_string(),
        "legacy_section": sec_legacy.to_string(),
    });
    std::fs::write(out.join("expected.json"), serde_json::to_vec_pretty(&expected).unwrap()).unwrap();
}
