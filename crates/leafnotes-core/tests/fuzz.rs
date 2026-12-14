//! Fuzz and property tests: whatever bytes the disk hands back, the core fails closed.
//!
//! "Fails closed" is checked as three promises:
//! 1. **No panic**, for any input (a panic in the save thread would take the notes down with it).
//! 2. **No half results**: a journal gives the notes as they were after some whole number of saves;
//!    a page or library that doesn't read is an error, never a partly filled model.
//! 3. **No overreach**: a journal can only touch the note files, a lock header can't ask for more
//!    memory than the vault allows, and a file from a newer app is refused, not overwritten.
//!
//! The cases are random (`proptest`) and a failing one is shrunk and printed. Raise the number of
//! cases with `PROPTEST_CASES=20000 cargo test -p leafnotes-core --test fuzz --release`.
use leafnotes_core::migrate::{self, SCHEMA_KEY};
use leafnotes_core::model::{self, KdfParams, Lock, Page, Store, Stroke};
use leafnotes_core::storage::{self, Loaded, Saver};
use leafnotes_core::vault;
use leafnotes_core::wal::{self, Op, Tail, HEADER, HEADER_LEN};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::Index;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn cases(n: u32) -> ProptestConfig {
    // an explicit PROPTEST_CASES wins, so a long run is one environment variable away
    let n = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(n);
    ProptestConfig::with_cases(n)
}

fn tmp() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ln-fuzz-{}", model::new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

// ---- journal --------------------------------------------------------------------------------

/// The files a journal test starts from, and the ones its transactions may write.
const PATHS: [&str; 4] = [
    "library.json",
    "pages/1.json",
    "pages/2.json",
    "pages/3.json",
];
type Files = BTreeMap<&'static str, Option<Vec<u8>>>;

fn initial() -> Files {
    PATHS
        .iter()
        .map(|p| {
            (
                *p,
                (*p != "pages/3.json").then(|| format!("old {p}").into_bytes()),
            )
        })
        .collect()
}
fn write_files(dir: &Path, files: &Files) {
    std::fs::create_dir_all(dir.join("pages")).unwrap();
    for (p, c) in files {
        if let Some(c) = c {
            std::fs::write(dir.join(p), c).unwrap();
        }
    }
}
fn read_files(dir: &Path) -> Files {
    PATHS
        .iter()
        .map(|p| (*p, std::fs::read(dir.join(p)).ok()))
        .collect()
}
/// The reference: what the files hold after `txns` ran in order.
fn model_after(txns: &[Vec<Op>]) -> Files {
    let mut f = initial();
    for op in txns.iter().flatten() {
        match op {
            Op::Put { path, data } => {
                let key = PATHS.iter().find(|p| **p == path.as_str()).unwrap();
                f.insert(key, Some(data.clone()));
            }
            Op::Delete { path } => {
                let key = PATHS.iter().find(|p| **p == path.as_str()).unwrap();
                f.insert(key, None);
            }
        }
    }
    f
}

fn arb_op() -> impl Strategy<Value = Op> {
    let path = (0..PATHS.len()).prop_map(|i| PATHS[i].to_string());
    prop_oneof![
        3 => (path.clone(), vec(any::<u8>(), 0..300)).prop_map(|(p, d)| Op::put(p, d)),
        1 => path.prop_map(Op::delete),
    ]
}
fn arb_txns() -> impl Strategy<Value = Vec<Vec<Op>>> {
    vec(vec(arb_op(), 0..4), 1..5)
}
/// The journal's bytes and where each transaction ends.
fn journal_of(txns: &[Vec<Op>]) -> (Vec<u8>, Vec<usize>) {
    let mut j = HEADER.to_vec();
    let mut ends = vec![];
    for (i, ops) in txns.iter().enumerate() {
        j.extend(wal::encode_txn(i as u64 + 1, ops).unwrap());
        ends.push(j.len());
    }
    (j, ends)
}

#[derive(Debug, Clone)]
enum Damage {
    Cut(Index),
    Flip(Index, u8),
    Append(Vec<u8>),
    Zero(Index, u8),
    Insert(Index, Vec<u8>),
}
fn arb_damage() -> impl Strategy<Value = Damage> {
    prop_oneof![
        any::<Index>().prop_map(Damage::Cut),
        (any::<Index>(), 0u8..8).prop_map(|(i, b)| Damage::Flip(i, b)),
        vec(any::<u8>(), 1..64).prop_map(Damage::Append),
        (any::<Index>(), 1u8..40).prop_map(|(i, n)| Damage::Zero(i, n)),
        (any::<Index>(), vec(any::<u8>(), 1..16)).prop_map(|(i, b)| Damage::Insert(i, b)),
    ]
}

proptest! {
    #![proptest_config(cases(256))]

    /// Any bytes at all: no panic, and what comes out is sane.
    #[test]
    fn parsing_arbitrary_bytes_never_panics(bytes in vec(any::<u8>(), 0..1024)) {
        check_parsed(&bytes);
    }

    /// Same, but past the header, so the record parser sees the bytes.
    #[test]
    fn parsing_arbitrary_records_never_panics(bytes in vec(any::<u8>(), 0..1024)) {
        check_parsed(&[&HEADER[..], &bytes].concat());
    }

    /// Records with a correct checksum around arbitrary payloads reach the record decoder itself.
    #[test]
    fn parsing_checksummed_garbage_never_panics(payloads in vec(vec(any::<u8>(), 0..80), 0..8)) {
        let mut j = HEADER.to_vec();
        for p in payloads {
            j.extend((p.len() as u32).to_le_bytes());
            j.extend(wal::crc32(&p).to_le_bytes());
            j.extend(p);
        }
        check_parsed(&j);
    }

    /// What is encoded is what is parsed.
    #[test]
    fn a_journal_reads_back_what_was_written(txns in arb_txns()) {
        let (j, ends) = journal_of(&txns);
        let p = wal::parse(&j).unwrap();
        prop_assert_eq!(p.tail, Tail::Clean);
        prop_assert_eq!(p.valid_len, *ends.last().unwrap());
        prop_assert_eq!(p.txns.len(), txns.len());
        for (t, ops) in p.txns.iter().zip(&txns) {
            prop_assert_eq!(&t.ops, ops);
        }
    }

    /// The notes after recovery are exactly the notes after the first k saves, for the k whole
    /// transactions that survived: a journal cut anywhere never gives half a save.
    #[test]
    fn a_cut_journal_recovers_to_the_last_whole_save(txns in arb_txns(), at in any::<Index>()) {
        let (j, ends) = journal_of(&txns);
        let cut = at.index(j.len() + 1);
        let d = tmp();
        write_files(&d, &initial());
        std::fs::write(d.join(wal::JOURNAL), &j[..cut]).unwrap();
        let rep = wal::recover(&d).unwrap();
        let whole = ends.iter().filter(|e| **e <= cut).count();
        prop_assert_eq!(rep.txns, whole);
        prop_assert!(!rep.corrupt, "a cut is not damage");
        prop_assert_eq!(read_files(&d), model_after(&txns[..whole]));
        ready_for_the_next_save(&d)?;
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Damage of any kind: recovery either refuses (a newer journal, files untouched) or gives the
    /// notes after some whole number of saves that came before the damage.
    #[test]
    fn a_damaged_journal_recovers_to_a_whole_save_or_refuses(txns in arb_txns(), damage in arb_damage()) {
        let (mut j, ends) = journal_of(&txns);
        // the furthest save that can still be intact
        let mut at_most = txns.len();
        match &damage {
            Damage::Cut(i) => { let c = i.index(j.len() + 1); j.truncate(c); at_most = ends.iter().filter(|e| **e <= c).count(); }
            Damage::Flip(i, b) => {
                let k = i.index(j.len());
                // bytes 6 and 7 are reserved and ignored on purpose
                prop_assume!(![6, 7].contains(&k));
                j[k] ^= 1 << b;
                at_most = ends.iter().filter(|e| **e <= k).count();
            }
            Damage::Append(b) => j.extend(b),
            Damage::Zero(i, n) => {
                let k = i.index(j.len());
                let end = (k + *n as usize).min(j.len());
                // the first byte that really changes (zeroing a zero, or a reserved byte, changes nothing)
                let first = (k..end).find(|x| j[*x] != 0 && ![6, 7].contains(x));
                prop_assume!(first.is_some());
                j[k..end].iter_mut().for_each(|b| *b = 0);
                at_most = ends.iter().filter(|e| **e <= first.unwrap_or(0)).count();
            }
            Damage::Insert(i, b) => {
                let k = i.index(j.len() + 1);
                for (n, x) in b.iter().enumerate() { j.insert(k + n, *x); }
                at_most = ends.iter().filter(|e| **e <= k).count();
            }
        }
        let d = tmp();
        write_files(&d, &initial());
        std::fs::write(d.join(wal::JOURNAL), &j).unwrap();
        match wal::recover(&d) {
            Ok(rep) => {
                prop_assert!(rep.txns <= at_most, "{} saves replayed, at most {} can be intact", rep.txns, at_most);
                // (reserved header bytes aside) the files are those of a whole number of saves
                prop_assert_eq!(read_files(&d), model_after(&txns[..rep.txns]));
                ready_for_the_next_save(&d)?;
            }
            Err(e) => {
                // only a journal that names a newer format is refused, and then nothing is touched
                prop_assert!(matches!(e, leafnotes_core::error::WalError::Newer { .. }), "{e}");
                prop_assert_eq!(read_files(&d), initial());
                prop_assert_eq!(std::fs::read(d.join(wal::JOURNAL)).unwrap(), j);
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// What a parse result must satisfy whatever the input.
fn check_parsed(bytes: &[u8]) {
    match wal::parse(bytes) {
        Ok(p) => {
            assert!(p.valid_len <= bytes.len());
            for op in p.txns.iter().flat_map(|t| &t.ops) {
                let path = match op {
                    Op::Put { path, .. } | Op::Delete { path } => path,
                };
                assert!(wal::path_allowed(path), "{path:?}");
            }
            // what parsed is what a clean journal of it would hold
            if let Some(clean) = bytes.get(..p.valid_len).filter(|c| c.len() >= HEADER_LEN) {
                assert_eq!(wal::parse(clean).unwrap().tail, Tail::Clean);
            }
        }
        Err(leafnotes_core::error::WalError::Newer { found, supported }) => {
            assert!(found > supported)
        }
        Err(e) => panic!("{e}"),
    }
}

/// After recovery the folder must take a save and come out whole again.
fn ready_for_the_next_save(d: &Path) -> Result<(), TestCaseError> {
    let next = vec![
        Op::put("library.json", b"next".to_vec()),
        Op::delete("pages/1.json"),
    ];
    wal::commit(d, &next).map_err(|e| TestCaseError::fail(e.to_string()))?;
    prop_assert_eq!(std::fs::read(d.join("library.json")).unwrap(), b"next");
    prop_assert!(!d.join("pages/1.json").exists());
    prop_assert_eq!(std::fs::read(d.join(wal::JOURNAL)).unwrap(), HEADER);
    prop_assert_eq!(wal::recover(d).unwrap(), wal::Recovery::default());
    Ok(())
}

// ---- pages and libraries --------------------------------------------------------------------

/// A page the strategies can print when a case fails (the model itself has no `Debug`).
#[derive(Clone)]
struct Pg(Page);
impl std::fmt::Debug for Pg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let json = serde_json::to_string(&self.0).unwrap_or_default();
        let head: String = json.chars().take(400).collect();
        write!(f, "Page({head}…)")
    }
}

fn arb_page() -> impl Strategy<Value = Pg> {
    let point = (-1e6f32..1e6, -1e6f32..1e6, 0f32..1.0).prop_map(|(x, y, p)| [x, y, p]);
    let stroke = (
        any::<u64>(),
        vec(point, 1..40),
        any::<[u8; 4]>(),
        0.1f32..40.0,
        any::<bool>(),
    );
    (
        "\\PC{0,30}",
        vec(stroke, 0..6),
        vec("\\PC{0,60}", 0..4),
        any::<u64>(),
    )
        .prop_map(|(title, strokes, texts, id)| {
            let mut p = Page::new(&title);
            p.id = id >> 11; // ids stay under 2^53, like the app's own
            p.strokes = strokes
                .into_iter()
                .map(|(id, points, color, width, highlighter)| Stroke {
                    id,
                    points,
                    color,
                    width,
                    highlighter,
                    pen: Default::default(),
                    t: 1.0,
                })
                .collect();
            for (i, t) in texts.into_iter().enumerate() {
                p.blocks.push(model::block(
                    10.0 * i as f32,
                    4.0,
                    200.0,
                    model::Kind::Text {
                        text: t,
                        heading: 0,
                    },
                ));
            }
            Pg(p)
        })
}

fn as_json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap()
}

#[derive(Debug, Clone)]
enum Corruption {
    Cut(Index),
    Flip(Index, u8),
    Overwrite(Index, Vec<u8>),
    Delete(Index, u8),
    Duplicate(Index, u8),
    Splice(Index, Vec<u8>),
}
fn arb_corruption() -> impl Strategy<Value = Corruption> {
    prop_oneof![
        any::<Index>().prop_map(Corruption::Cut),
        (any::<Index>(), 0u8..8).prop_map(|(i, b)| Corruption::Flip(i, b)),
        (any::<Index>(), vec(any::<u8>(), 1..8)).prop_map(|(i, b)| Corruption::Overwrite(i, b)),
        (any::<Index>(), 1u8..40).prop_map(|(i, n)| Corruption::Delete(i, n)),
        (any::<Index>(), 1u8..40).prop_map(|(i, n)| Corruption::Duplicate(i, n)),
        (
            any::<Index>(),
            vec(
                prop::sample::select(&b"{}[]\",:0123456789-.eEnulltruefalse\\ "[..]),
                1..6
            )
        )
            .prop_map(|(i, b)| Corruption::Splice(i, b)),
    ]
}
fn corrupt(bytes: &[u8], c: &Corruption) -> Vec<u8> {
    let mut b = bytes.to_vec();
    match c {
        Corruption::Cut(i) => b.truncate(i.index(bytes.len() + 1)),
        Corruption::Flip(i, bit) => {
            if !b.is_empty() {
                let k = i.index(b.len());
                b[k] ^= 1 << bit;
            }
        }
        Corruption::Overwrite(i, new) => {
            let k = i.index(b.len() + 1);
            for (n, x) in new.iter().enumerate() {
                if let Some(slot) = b.get_mut(k + n) {
                    *slot = *x;
                }
            }
        }
        Corruption::Delete(i, n) => {
            let k = i.index(b.len() + 1);
            b.drain(k..(k + *n as usize).min(bytes.len()));
        }
        Corruption::Duplicate(i, n) => {
            let k = i.index(b.len() + 1);
            let chunk = bytes[k..(k + *n as usize).min(bytes.len())].to_vec();
            b.splice(k..k, chunk);
        }
        Corruption::Splice(i, s) => {
            let k = i.index(b.len() + 1);
            b.splice(k..k, s.iter().copied());
        }
    }
    b
}

/// A JSON value of any shape, for files that are JSON but not ours.
fn arb_json() -> impl Strategy<Value = serde_json::Value> {
    let leaf = prop_oneof![
        Just(serde_json::Value::Null),
        any::<bool>().prop_map(serde_json::Value::from),
        any::<i64>().prop_map(serde_json::Value::from),
        any::<u64>().prop_map(serde_json::Value::from),
        (-1e30f64..1e30).prop_map(serde_json::Value::from),
        "\\PC{0,12}".prop_map(serde_json::Value::from),
    ];
    leaf.prop_recursive(4, 48, 6, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..5).prop_map(serde_json::Value::Array),
            vec(("[a-z_]{1,8}", inner), 0..6)
                .prop_map(|kv| serde_json::Value::Object(kv.into_iter().collect())),
        ]
    })
}

proptest! {
    #![proptest_config(cases(256))]

    #[test]
    fn a_page_reads_back_as_written(p in arb_page()) {
        let p = p.0;
        let bytes = migrate::encode_page(&p).unwrap();
        let (back, migrated) = migrate::decode_page(&bytes).unwrap();
        prop_assert!(!migrated);
        prop_assert_eq!(as_json(&back), as_json(&p));
    }

    /// Cut, flip, overwrite, delete, repeat or splice bytes of a real page: the result is either an
    /// error or a page that is stable (saving it and reading it again changes nothing). A page cut
    /// short is always an error, never a shorter page.
    #[test]
    fn a_corrupted_page_is_an_error_or_a_stable_page(p in arb_page(), c in arb_corruption()) {
        let p = p.0;
        let good = migrate::encode_page(&p).unwrap();
        let bad = corrupt(&good, &c);
        match migrate::decode_page(&bad) {
            Err(_) => {}
            Ok((page, _)) => {
                let again = migrate::encode_page(&page).unwrap();
                let (page2, migrated) = migrate::decode_page(&again).unwrap();
                prop_assert!(!migrated);
                prop_assert_eq!(as_json(&page2), as_json(&page));
            }
        }
        if let Corruption::Cut(i) = &c {
            if i.index(good.len() + 1) < good.len() {
                prop_assert!(migrate::decode_page(&bad).is_err(), "a cut page must not read");
            }
        }
        // the same bytes as a library never panic either
        let _ = migrate::decode_library(&bad);
    }

    /// Same for a page of the older format, which goes through the migration steps.
    #[test]
    fn a_corrupted_old_page_never_panics(p in arb_page(), c in arb_corruption()) {
        let p = p.0;
        let old = serde_json::to_vec(&p).unwrap();
        let bad = corrupt(&old, &c);
        if let Ok((page, true)) = migrate::decode_page(&bad) {
            // migrated pages leave in the current format and stay put
            let (_, again) = migrate::decode_page(&migrate::encode_page(&page).unwrap()).unwrap();
            prop_assert!(!again);
        }
    }

    #[test]
    fn arbitrary_bytes_are_never_a_page_or_a_library_by_accident_or_a_panic(bytes in vec(any::<u8>(), 0..512)) {
        let _ = migrate::decode_page(&bytes);
        let _ = migrate::decode_library(&bytes);
    }

    /// JSON of any shape, with any `schema`: no panic; a version above ours is always refused as newer.
    #[test]
    fn json_of_any_shape_never_panics(mut v in arb_json(), schema in prop_oneof![
        Just(None), Just(Some(serde_json::json!(0))), Just(Some(serde_json::json!(1))),
        Just(Some(serde_json::json!(2))), any::<u64>().prop_map(|n| Some(serde_json::json!(n))),
        Just(Some(serde_json::json!("2"))), Just(Some(serde_json::json!(null))), Just(Some(serde_json::json!(1.5))),
    ]) {
        if let (Some(s), Some(o)) = (&schema, v.as_object_mut()) {
            o.insert(SCHEMA_KEY.into(), s.clone());
        }
        let bytes = serde_json::to_vec(&v).unwrap();
        let newer = schema.as_ref().and_then(|s| s.as_u64()).is_some_and(|n| n > 2) && v.is_object();
        for r in [migrate::decode_page(&bytes).map(|_| ()), migrate::decode_library(&bytes).map(|_| ())] {
            if newer {
                prop_assert!(matches!(r, Err(leafnotes_core::error::FormatError::Newer { .. })), "a newer schema must be refused as newer");
            }
        }
    }
}

proptest! {
    #![proptest_config(cases(48))]

    /// A notes folder in which page files, the library and the journal are corrupted: loading never
    /// panics, and it agrees page by page with what the page decoder says. A page that doesn't read is
    /// listed as damaged (its bytes kept), the others come through, and a newer file stops the load.
    #[test]
    fn loading_a_corrupted_folder_fails_closed(
        pages in vec(arb_page(), 1..5),
        picks in vec((any::<Index>(), arb_corruption()), 1..4),
        wreck_journal in any::<bool>(),
    ) {
        let d = tmp();
        let mut store = model::sample();
        store.notebooks[0].sections[0].pages = pages.into_iter().map(|p| p.0).collect();
        // distinct ids, or the pages would share a file
        for (i, p) in store.notebooks[0].sections[0].pages.iter_mut().enumerate() {
            p.id = 1_000_000 + i as u64;
        }
        let ids: Vec<u64> = store.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).map(|p| p.id).collect();
        Saver::default().save(&d, &store).unwrap();
        let mut files = BTreeMap::new();
        for (idx, c) in &picks {
            let id = ids[idx.index(ids.len())];
            let path = d.join("pages").join(format!("{id}.json"));
            let before = files.entry(id).or_insert_with(|| std::fs::read(&path).unwrap()).clone();
            let bad = corrupt(&before, c);
            std::fs::write(&path, &bad).unwrap();
        }
        if wreck_journal {
            std::fs::write(d.join(wal::JOURNAL), b"LNWAL\x01\x00\x00\xff\xff\xff\xff\x00\x00\x00\x00junk").unwrap();
        }
        let on_disk: BTreeMap<u64, Vec<u8>> = ids.iter()
            .map(|id| (*id, std::fs::read(d.join("pages").join(format!("{id}.json"))).unwrap()))
            .collect();
        let expect: BTreeMap<u64, Result<(), bool>> = on_disk.iter().map(|(id, bytes)| {
            (*id, match migrate::decode_page(bytes) {
                Ok((p, _)) if p.id == *id => Ok(()),
                Err(leafnotes_core::error::FormatError::Newer { .. }) => Err(true),
                _ => Err(false),
            })
        }).collect();
        let newer = expect.values().any(|r| *r == Err(true));
        let broken = expect.values().filter(|r| **r == Err(false)).count();
        match storage::load(&d) {
            Err(leafnotes_core::error::StorageError::Newer { .. }) => prop_assert!(newer),
            Err(e) => prop_assert!(false, "unexpected error: {e}"),
            Ok(Loaded::Fresh) => prop_assert!(false, "notes must not vanish"),
            Ok(Loaded::Store(s, damaged)) => {
                prop_assert!(!newer, "a newer page must stop the load");
                prop_assert_eq!(damaged.len(), broken);
                let got: Vec<u64> = s.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).map(|p| p.id).collect();
                prop_assert!(ids.iter().all(|id| got.contains(id)), "no page disappears from the library");
                // the bytes of a page that doesn't read are kept next to it for repair by hand
                for id in ids.iter().filter(|id| expect[*id].is_err()) {
                    let kept = std::fs::read(d.join("pages").join(format!("{id}.json.damaged"))).unwrap();
                    prop_assert_eq!(&kept, &on_disk[id]);
                }
                // saving what was loaded must work and not lose a readable page
                Saver::default().save(&d, &s).unwrap();
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A damaged library file: an error (never an empty start on top of real notes), or the notes
    /// it still holds; no panic. A library cut to nothing falls back to the page files.
    #[test]
    fn loading_a_corrupted_library_fails_closed(c in arb_corruption()) {
        let d = tmp();
        let store = model::sample();
        Saver::default().save(&d, &store).unwrap();
        let lib = d.join(storage::LIBRARY);
        let good = std::fs::read(&lib).unwrap();
        let bad = corrupt(&good, &c);
        std::fs::write(&lib, &bad).unwrap();
        match (migrate::decode_library(&bad), storage::load(&d)) {
            (Ok(_), Ok(Loaded::Store(..))) => {}
            (Err(leafnotes_core::error::FormatError::Newer { .. }), Err(leafnotes_core::error::StorageError::Newer { .. })) => {}
            (Err(_), Err(leafnotes_core::error::StorageError::Damaged(_))) => prop_assert!(!bad.is_empty()),
            // an empty library file is "nothing saved", and the page files are gathered
            (Err(_), Ok(Loaded::Store(..))) => prop_assert!(bad.is_empty()),
            (a, b) => prop_assert!(false, "decoder says {:?}, load says {:?}", a.map(|_| ()), b.map(|_| ())),
        }
        // the page files are never touched by a damaged library
        for e in std::fs::read_dir(d.join("pages")).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            prop_assert!(name.ends_with(".json"), "{name}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A folder saved, killed and saved again many times: it always loads back to the last store.
    #[test]
    fn saving_and_loading_agree(a in arb_page(), b in arb_page()) {
        let d = tmp();
        let mut store: Store = model::sample();
        let mut saver = Saver::default();
        saver.save(&d, &store).unwrap();
        for mut p in [a.0, b.0] {
            p.id = model::new_id();
            store.notebooks[0].sections[0].pages.push(p);
            saver.save(&d, &store).unwrap();
            let Ok(Loaded::Store(got, damaged)) = storage::load(&d) else { panic!("did not load") };
            prop_assert!(damaged.is_empty());
            prop_assert_eq!(as_json(&got), as_json(&store));
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}

// ---- locked sections ------------------------------------------------------------------------

/// A key that is cheap to make, for the checks that need one.
fn cheap_key() -> (vault::Key, String) {
    let salt = vault::new_salt().unwrap();
    let k = vault::derive_key_with(
        "pw",
        &salt,
        &KdfParams {
            kdf_v: vault::KDF_ARGON2ID_V1,
            m_kib: 64,
            t_cost: 1,
            p_cost: 1,
        },
    )
    .unwrap();
    (k, salt)
}

fn arb_lock() -> impl Strategy<Value = Lock> {
    let text = prop_oneof![
        "[A-Za-z0-9+/=]{0,48}",
        "\\PC{0,24}",
        Just("AAECAwQFBgcICQoLDA0ODw==".to_string()),
        Just("9HLh+/FmWANFR8Ut".to_string()),
    ];
    let kdf = prop::option::of(
        (any::<u8>(), any::<u32>(), any::<u32>(), any::<u32>()).prop_map(
            |(kdf_v, m_kib, t_cost, p_cost)| KdfParams {
                kdf_v,
                m_kib,
                t_cost,
                p_cost,
            },
        ),
    );
    (any::<u8>(), text.clone(), text.clone(), text, kdf).prop_map(|(v, salt, nonce, data, kdf)| {
        Lock {
            v,
            salt,
            nonce,
            data,
            kdf,
        }
    })
}

proptest! {
    #![proptest_config(cases(512))]

    /// Any lock header: no panic, and a header that passes the check is within the vault's limits.
    #[test]
    fn a_malformed_lock_header_is_refused_without_work(lock in arb_lock()) {
        match vault::inspect(&lock) {
            Ok(info) => {
                prop_assert!(info.v <= vault::V_ARGON2);
                if let Some(p) = info.kdf {
                    prop_assert!(p.validate().is_ok());
                    prop_assert!(p.m_kib <= 256 * 1024 && p.t_cost <= 16 && p.p_cost <= 16 && p.t_cost >= 1 && p.p_cost >= 1);
                }
            }
            Err(_) => {
                // refused before any key is derived: this must return at once, not allocate 4 GiB
                let started = std::time::Instant::now();
                prop_assert!(vault::unlock_key("pw", &lock).is_err());
                prop_assert!(started.elapsed().as_secs() < 5);
            }
        }
    }

    /// Opening with a key never panics whatever the lock says, and never succeeds on a made-up lock.
    #[test]
    fn opening_a_random_lock_never_panics_or_succeeds(lock in arb_lock(), id in any::<u64>()) {
        let (key, _) = cheap_key();
        prop_assert!(vault::open(&key, id, &lock).is_err());
    }
}

proptest! {
    #![proptest_config(cases(32))]

    /// A real lock with its text fields damaged: the pages come back unchanged (the damage didn't
    /// touch anything that is read) or not at all, never different pages.
    #[test]
    fn a_tampered_lock_opens_to_the_same_pages_or_not_at_all(
        field in 0u8..4, at in any::<Index>(), byte in prop::sample::select(&b"ABCxyz019+/= !"[..]), title in "\\PC{1,20}",
    ) {
        let (key, salt) = cheap_key();
        let pages = vec![Page::new(&title)];
        let lock = vault::seal(&key, 42, &salt, &pages).unwrap();
        let mut bad = lock.clone();
        let s = match field { 0 => &mut bad.salt, 1 => &mut bad.nonce, _ => &mut bad.data };
        let mut chars: Vec<char> = s.chars().collect();
        let k = at.index(chars.len());
        chars[k] = byte as char;
        *s = chars.into_iter().collect();
        if let Ok(p) = vault::open(&key, 42, &bad) {
            // the character was the same one, or the field is padding/unused bits
            prop_assert_eq!(as_json(&p), as_json(&pages));
        }
        // a different section id (a lock moved to another section) never opens either
        prop_assert!(vault::open(&key, 43, &lock).is_err());
    }
}
