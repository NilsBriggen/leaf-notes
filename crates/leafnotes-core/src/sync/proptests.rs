//! Property tests for the merge in merge.rs and the sync round in run.rs, over random edits on
//! several devices in random orders:
//! - convergence: once everyone has synced, every device and the shared copy hold the same notes;
//! - idempotence: merging something with itself, or syncing again, changes nothing;
//! - commutativity: swapping which side is "this device" only changes which version of a page
//!   edited on both is called "(other device)", never what survives;
//! - zero data loss: every word anyone wrote is still there at the end.
//!
//! Edits to content only ever add text (a unique marker `#m<n>#`), so "nothing lost" is exact:
//! deleting is only done to pages without markers (in the deleting device's view), and a page
//! deleted on one device while another wrote in it must come back. Renaming a section replaces one
//! value (both devices renaming it at once: this device's name wins, by design), so it's covered by
//! convergence, not counted as written words.
use super::merge::{canon, merge, tidy};
use super::run::{run, Outcome};
use super::settings::{First, SyncSettings, Via};
use crate::model::*;
use proptest::prelude::*;
use std::collections::BTreeSet;

const NB: u64 = 1;

fn text_block(id: u64, text: &str) -> Block {
    Block { id, pos: [0.0, id as f32 % 500.0], width: 300.0, tag: Default::default(), kind: Kind::Text { text: text.into(), heading: 0 }, t: 0.0 }
}

fn page(id: u64, title: &str, blocks: Vec<Block>) -> Page {
    Page { id, created: 0, blocks, ..Page::new(title) }
}

fn section(id: u64, name: &str, pages: Vec<Page>) -> Section {
    Section { id, name: name.into(), color: [1, 2, 3], pages, lock: None, locked_files: vec![] }
}

/// Small, with fixed ids, so random edits on different devices often hit the same things.
fn base_store() -> Store {
    let pages = |ids: &[u64]| ids.iter().map(|&i| page(i, &format!("page {i}"), vec![text_block(i * 10, "base text")])).collect::<Vec<_>>();
    Store {
        notebooks: vec![Notebook {
            id: NB,
            name: "Studies".into(),
            color: [0, 0, 0],
            sections: vec![section(10, "Lectures", pages(&[100, 101, 102])), section(20, "Ideas", pages(&[200]))],
        }],
        trash: vec![],
        study: Default::default(),
    }
}

#[derive(Clone, Debug)]
enum Op {
    AddPage { sec: u8 },
    AddBlock { page: u8 },
    AppendText { page: u8, block: u8 },
    Retitle { page: u8 },
    DeletePage { page: u8 },
    AddSection,
    RenameSection { sec: u8 },
    Study,
    Trash,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        any::<u8>().prop_map(|sec| Op::AddPage { sec }),
        any::<u8>().prop_map(|page| Op::AddBlock { page }),
        (any::<u8>(), any::<u8>()).prop_map(|(page, block)| Op::AppendText { page, block }),
        any::<u8>().prop_map(|page| Op::Retitle { page }),
        any::<u8>().prop_map(|page| Op::DeletePage { page }),
        Just(Op::AddSection),
        any::<u8>().prop_map(|sec| Op::RenameSection { sec }),
        Just(Op::Study),
        Just(Op::Trash),
    ]
}

/// Hands out markers and ids, and remembers every marker (the words that must survive).
#[derive(Default)]
struct Ink {
    n: u64,
    written: BTreeSet<String>,
}

impl Ink {
    fn next(&mut self) -> (u64, String) {
        self.n += 1;
        // ids ten apart: a new section takes three (section, page, block)
        (1_000_000 + self.n * 10, format!("#m{}#", self.n))
    }
}

fn pages_mut(s: &mut Store) -> Vec<&mut Page> {
    s.notebooks.iter_mut().flat_map(|n| n.sections.iter_mut()).flat_map(|s| s.pages.iter_mut()).collect()
}

fn has_marker<T: serde::Serialize>(v: &T) -> bool {
    serde_json::to_string(v).unwrap().contains("#m")
}

/// Apply one edit as a person would on one device.
fn apply(s: &mut Store, op: &Op, ink: &mut Ink) {
    let (id, mark) = ink.next();
    let wrote = match op {
        Op::AddPage { sec } => {
            let n = s.notebooks[0].sections.len();
            let sec = &mut s.notebooks[0].sections[*sec as usize % n];
            sec.pages.push(page(id, &format!("new {mark}"), vec![text_block(id + 500_000, &mark)]));
            true
        }
        Op::AddBlock { page } => {
            let mut ps = pages_mut(s);
            let n = ps.len();
            match ps.get_mut(*page as usize % n.max(1)) {
                Some(p) => {
                    p.blocks.push(text_block(id, &mark));
                    true
                }
                None => false,
            }
        }
        Op::AppendText { page, block } => {
            let mut ps = pages_mut(s);
            let n = ps.len();
            let p = ps.get_mut(*page as usize % n.max(1));
            let b = p.and_then(|p| {
                let k = p.blocks.len();
                p.blocks.get_mut(*block as usize % k.max(1))
            });
            match b.map(|b| &mut b.kind) {
                Some(Kind::Text { text, .. }) => {
                    text.push(' ');
                    text.push_str(&mark);
                    true
                }
                _ => false,
            }
        }
        Op::Retitle { page } => {
            let mut ps = pages_mut(s);
            let n = ps.len();
            match ps.get_mut(*page as usize % n.max(1)) {
                Some(p) => {
                    p.title.push(' ');
                    p.title.push_str(&mark);
                    true
                }
                None => false,
            }
        }
        Op::DeletePage { page } => {
            // only pages nobody wrote a marker in (as far as this device knows): a deliberate
            // delete of written words isn't "loss"
            let all: Vec<(usize, usize, bool)> = s
                .notebooks
                .iter()
                .flat_map(|n| n.sections.iter().enumerate())
                .flat_map(|(si, sec)| sec.pages.iter().enumerate().map(move |(pi, p)| (si, pi, has_marker(p))))
                .collect();
            if let Some(&(si, pi, false)) = all.get(*page as usize % all.len().max(1)) {
                s.notebooks[0].sections[si].pages.remove(pi);
            }
            false
        }
        Op::AddSection => {
            s.notebooks[0].sections.push(section(id, &format!("section {mark}"), vec![page(id + 1, "first", vec![text_block(id + 2, &mark)])]));
            true
        }
        Op::RenameSection { sec } => {
            // a section's name is one value: renamed on two devices at once, this device's name wins
            // (by design, see merge.rs), so a rename is a replacement and its word isn't counted
            let n = s.notebooks[0].sections.len();
            let sec = &mut s.notebooks[0].sections[*sec as usize % n];
            sec.name = format!("renamed #s{id}#");
            false
        }
        Op::Study => {
            s.study.insert(format!("card{id}"), CardState { bx: 2, due: id, ..Default::default() });
            ink.written.insert(format!("card{id}"));
            false
        }
        Op::Trash => {
            s.trash.push(Trashed {
                label: mark.clone(),
                deleted: id,
                item: TrashItem::Page { notebook: NB, section: 10, page: page(id, "gone", vec![]) },
                at: None,
            });
            true
        }
    };
    if wrote {
        ink.written.insert(mark);
    }
}

/// Every marker and flashcard key still in `s`.
fn tokens(s: &Store) -> BTreeSet<String> {
    let json = serde_json::to_string(&(&s.notebooks, &s.trash)).unwrap();
    let mut out: BTreeSet<String> = s.study.keys().cloned().collect();
    let mut rest = json.as_str();
    while let Some(i) = rest.find("#m") {
        let tail = &rest[i + 2..];
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && tail.as_bytes().get(digits) == Some(&b'#') {
            out.insert(format!("#m{}#", &tail[..digits]));
        }
        rest = &rest[i + 2..];
    }
    out
}

fn same(a: &Store, b: &Store) -> bool {
    canon(a) == canon(b)
}

fn tidied(s: &Store) -> Store {
    let mut t = s.clone();
    tidy(&mut t);
    t
}

/// Ids of pages that aren't "(other device)" copies.
fn originals(s: &Store) -> BTreeSet<u64> {
    s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).filter(|p| p.other_of.is_none()).map(|p| p.id).collect()
}

fn page_of(s: &Store, id: u64) -> Option<serde_json::Value> {
    s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).find(|p| p.id == id).map(canon)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// Merging a version with itself, or with an unchanged side, gives that version; merging the
    /// result again changes nothing.
    #[test]
    fn merge_is_idempotent(ops in prop::collection::vec(op(), 0..12)) {
        let b = base_store();
        let mut x = b.clone();
        let mut ink = Ink::default();
        for o in &ops { apply(&mut x, o, &mut ink); }
        let tx = tidied(&x);
        prop_assert!(same(&merge(&b, &x, &x).unwrap(), &tx));
        prop_assert!(same(&merge(&b, &x, &b).unwrap(), &tx), "only this device changed");
        prop_assert!(same(&merge(&b, &b, &x).unwrap(), &tx), "only the other device changed");
        let m = merge(&b, &x, &x).unwrap();
        prop_assert!(same(&merge(&m, &m, &m).unwrap(), &m), "a second sync changes nothing");
        prop_assert_eq!(tokens(&m), ink.written);
    }

    /// Two devices edit the same base: whichever is "here", the same words, the same pages and the
    /// same deletions survive, and nothing either wrote is lost.
    #[test]
    fn merge_commutes_and_loses_nothing(l_ops in prop::collection::vec(op(), 0..10), r_ops in prop::collection::vec(op(), 0..10)) {
        let b = base_store();
        let mut ink = Ink::default();
        let (mut l, mut r) = (b.clone(), b.clone());
        for o in &l_ops { apply(&mut l, o, &mut ink); }
        for o in &r_ops { apply(&mut r, o, &mut ink); }
        let lr = merge(&b, &l, &r).unwrap();
        let rl = merge(&b, &r, &l).unwrap();
        let written: BTreeSet<String> = tokens(&l).union(&tokens(&r)).cloned().collect();
        prop_assert_eq!(&written, &ink.written);
        prop_assert_eq!(tokens(&lr), written.clone(), "nothing lost (this side first)");
        prop_assert_eq!(tokens(&rl), written, "nothing lost (other side first)");
        prop_assert_eq!(originals(&lr), originals(&rl), "the same pages either way");
        prop_assert_eq!(
            lr.notebooks.iter().flat_map(|n| &n.sections).map(|s| s.pages.len()).sum::<usize>(),
            rl.notebooks.iter().flat_map(|n| &n.sections).map(|s| s.pages.len()).sum::<usize>()
        );
        // a page deleted on one side and untouched on the other is gone either way
        for p in b.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages) {
            let (bp, lp, rp) = (Some(canon(p)), page_of(&l, p.id), page_of(&r, p.id));
            if (lp.is_none() && rp == bp) || (rp.is_none() && lp == bp) {
                prop_assert!(page_of(&lr, p.id).is_none() && page_of(&rl, p.id).is_none(), "deleted page {} came back", p.id);
            }
        }
        // and merging the result with either side's view of it again changes nothing
        prop_assert!(same(&merge(&lr, &lr, &lr).unwrap(), &lr));
    }

    /// Three devices edit and sync through one shared copy in any order: after everyone has synced
    /// twice more they all hold the same notes, and every word written anywhere is there.
    #[test]
    fn devices_converge_through_a_shared_copy(steps in prop::collection::vec((0u8..3, prop::option::weighted(0.7, op())), 1..40)) {
        let b = base_store();
        let mut ink = Ink::default();
        let mut shared = b.clone();
        let mut devices: Vec<(Store, Store)> = (0..3).map(|_| (b.clone(), b.clone())).collect(); // (notes, last agreed)
        let sync = |d: &mut (Store, Store), shared: &mut Store| -> Result<(), TestCaseError> {
            let m = merge(&d.1, &d.0, shared).map_err(TestCaseError::fail)?;
            *shared = m.clone();
            d.0 = m.clone();
            d.1 = m;
            Ok(())
        };
        for (dev, step) in &steps {
            let d = &mut devices[*dev as usize];
            match step {
                Some(o) => apply(&mut d.0, o, &mut ink),
                None => sync(d, &mut shared)?,
            }
        }
        for _ in 0..2 {
            for d in devices.iter_mut() {
                sync(d, &mut shared)?;
            }
        }
        for (i, d) in devices.iter().enumerate() {
            prop_assert!(same(&d.0, &shared), "device {} differs from the shared copy", i);
        }
        prop_assert_eq!(tokens(&shared), ink.written);
    }
}

fn tmp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("ln-prop-{tag}-{}", new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// One real sync round (sync.rs `run`, through a shared folder), committing its base like the app.
fn real_sync(cfg: &SyncSettings, home: &std::path::Path, notes: &Store, first: Option<First>) -> Result<Store, TestCaseError> {
    match run(cfg, home, notes, first, false) {
        Ok(Outcome::Synced { store, base, .. }) => {
            base.commit(home).map_err(TestCaseError::fail)?;
            Ok(store)
        }
        Ok(Outcome::AskFirst { .. }) => Err(TestCaseError::fail("asked how to join after joining")),
        Err(e) => Err(TestCaseError::fail(e.msg)),
    }
}

/// Two devices in sync each rename the same page, then both sync (through a real shared folder,
/// with and without other changes in the same round, on a notes page and on a flashcard deck):
/// both titles are still on both devices where the app shows them, the devices agree, and syncing
/// again settles the copy without losing or doubling it.
#[test]
fn two_devices_retitling_the_same_page_keep_both_titles() {
    for (add_section, deck) in [(false, false), (true, false), (false, true), (true, true)] {
        let shared = tmp("shared");
        let homes = [tmp("a"), tmp("b")];
        let cfg = SyncSettings { via: Via::Folder, folder: shared.display().to_string(), ..Default::default() };
        let sync = |i: usize, n: &Store, first: Option<First>| real_sync(&cfg, &homes[i], n, first).unwrap();
        let mut start = base_store();
        if deck {
            let p = pages_mut(&mut start).into_iter().find(|p| p.id == 101).unwrap();
            p.kind = PageKind::Deck;
            p.blocks.clear();
            p.cards = vec![DeckCard { id: 7, front: "q".into(), back: "a".into(), img: None, clip: None, src: None }];
        }
        let mut a = sync(0, &start, None);
        let mut b = sync(1, &start, Some(First::UseShared));
        if add_section {
            a.notebooks[0].sections.push(section(5_000, "new section", vec![page(5_001, "first", vec![text_block(5_002, "hello")])]));
        }
        pages_mut(&mut b).into_iter().find(|p| p.id == 101).unwrap().title.push_str(" WORD-FROM-B");
        pages_mut(&mut a).into_iter().find(|p| p.id == 101).unwrap().title.push_str(" WORD-FROM-A");
        for _ in 0..2 {
            a = sync(0, &a, None);
            b = sync(1, &b, None);
        }
        assert!(same(&a, &b), "the two devices differ (add_section={add_section})");
        let count = |s: &Store, w: &str| serde_json::to_string(&(&s.notebooks, &s.trash)).unwrap().matches(w).count();
        for s in [&a, &b] {
            assert_eq!(count(s, "WORD-FROM-A"), 1, "A's title (add_section={add_section})");
            assert_eq!(count(s, "WORD-FROM-B"), 1, "B's title (add_section={add_section})");
            let p = s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).find(|p| p.id == 101).unwrap();
            // what the app draws of the page: a deck only its cards, a notes page its blocks
            let drawn = if deck { serde_json::to_string(&p.cards).unwrap() } else { serde_json::to_string(&p.blocks).unwrap() };
            // one title is the page's, the other on the same page where it is drawn (not some other page)
            assert!(
                p.title.contains("WORD-FROM-") && drawn.contains("WORD-FROM-") && !drawn.contains(p.title.as_str()),
                "both on page 101 (deck={deck}): {:?} / {drawn}",
                p.title
            );
            if deck {
                assert_eq!(p.kind, PageKind::Deck);
                assert!(p.blocks.is_empty(), "nothing hidden in a deck's blocks: {}", serde_json::to_string(&p.blocks).unwrap());
                // the copy is not studied until it has a back
                assert_eq!(p.deck().len(), 1);
            }
        }
        // once more each: settled, still both titles once, and then nothing left to do
        for _ in 0..2 {
            a = sync(0, &a, None);
            b = sync(1, &b, None);
        }
        assert!(same(&a, &b));
        assert_eq!((count(&a, "WORD-FROM-A"), count(&a, "WORD-FROM-B")), (1, 1));
        if deck {
            let p = pages_mut(&mut a).into_iter().find(|p| p.id == 101).unwrap();
            assert_eq!((p.cards.len(), p.blocks.len()), (2, 0), "settled copy stays a card");
        }
        match run(&cfg, &homes[0], &a, None, false) {
            Ok(Outcome::Synced { up, changed, .. }) => assert!(up == 0 && !changed),
            _ => panic!("a quiet sync failed"),
        }
        for d in [shared, homes[0].clone(), homes[1].clone()] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 12, ..ProptestConfig::default() })]

    /// The same, through the real sync round and a shared folder (per-page files, manifest,
    /// lease): two devices end up identical and nothing written is lost.
    #[test]
    fn real_folder_sync_converges(steps in prop::collection::vec((0u8..2, prop::option::weighted(0.6, op())), 1..16)) {
        let shared = tmp("shared");
        let homes = [tmp("a"), tmp("b")];
        let cfg = SyncSettings { via: Via::Folder, folder: shared.display().to_string(), ..Default::default() };
        let mut ink = Ink::default();
        let mut notes = [real_sync(&cfg, &homes[0], &base_store(), None)?, base_store()];
        notes[1] = real_sync(&cfg, &homes[1], &notes[1], Some(First::UseShared))?;
        for (dev, step) in &steps {
            let i = *dev as usize;
            match step {
                Some(o) => apply(&mut notes[i], o, &mut ink),
                None => notes[i] = real_sync(&cfg, &homes[i], &notes[i], None)?,
            }
        }
        for _ in 0..2 {
            for i in 0..2 {
                notes[i] = real_sync(&cfg, &homes[i], &notes[i], None)?;
            }
        }
        prop_assert!(same(&notes[0], &notes[1]), "the two devices differ");
        prop_assert_eq!(tokens(&notes[0]), ink.written);
        // syncing once more uploads nothing and changes nothing
        match run(&cfg, &homes[0], &notes[0], None, false) {
            Ok(Outcome::Synced { up, changed, .. }) => prop_assert!(up == 0 && !changed),
            _ => prop_assert!(false, "a quiet sync failed"),
        }
        for d in [shared, homes[0].clone(), homes[1].clone()] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
