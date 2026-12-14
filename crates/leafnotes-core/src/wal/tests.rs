use super::*;

fn tmp() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ln-wal-{}", crate::model::new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn read(dir: &Path, rel: &str) -> Option<Vec<u8>> {
    std::fs::read(dir.join(rel)).ok()
}
/// The three files a test transaction writes, filled with `n`, and a page it removes.
fn ops(n: u8) -> Vec<Op> {
    vec![
        Op::put("library.json", vec![n; 50]),
        Op::put("pages/1.json", vec![n; 100]),
        Op::delete("pages/2.json"),
    ]
}
/// What the folder holds before any transaction.
fn start(dir: &Path) {
    std::fs::create_dir_all(dir.join("pages")).unwrap();
    std::fs::write(dir.join("library.json"), b"old library").unwrap();
    std::fs::write(dir.join("pages/1.json"), b"old page").unwrap();
    std::fs::write(dir.join("pages/2.json"), b"doomed page").unwrap();
}
/// The folder after `k` of the test transactions (`ops(1)`, `ops(2)`, …) went through.
fn expect(dir: &Path, k: u8) {
    if k == 0 {
        assert_eq!(read(dir, "library.json").unwrap(), b"old library");
        assert_eq!(read(dir, "pages/1.json").unwrap(), b"old page");
        assert_eq!(read(dir, "pages/2.json").unwrap(), b"doomed page");
    } else {
        assert_eq!(read(dir, "library.json").unwrap(), vec![k; 50]);
        assert_eq!(read(dir, "pages/1.json").unwrap(), vec![k; 100]);
        assert!(read(dir, "pages/2.json").is_none());
    }
}
fn journal(txns: &[(u64, Vec<Op>)]) -> Vec<u8> {
    let mut j = HEADER.to_vec();
    for (id, o) in txns {
        j.extend(encode_txn(*id, o).unwrap());
    }
    j
}

#[test]
fn crc32_matches_the_standard_check_value() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    assert_eq!(crc32(b""), 0);
}

#[test]
fn paths_are_limited_to_the_note_files() {
    for ok in [
        "library.json",
        "pages/1.json",
        "pages/18446744073709551615.json",
        "history/7.jsonl",
    ] {
        assert!(path_allowed(ok), "{ok}");
    }
    for bad in [
        "",
        "/etc/passwd",
        "../library.json",
        "pages/../library.json",
        "pages/1.json/..",
        "pages/.json",
        "pages/a.json",
        "pages/1.jsonl",
        "history/1.json",
        "pages//1.json",
        "pages\\1.json",
        "library.json.backup",
        "prefs.json",
        "pages/1.json\0",
        "pages/-1.json",
        "pages/ 1.json",
        "pages/123456789012345678901.json",
    ] {
        assert!(!path_allowed(bad), "{bad:?}");
    }
    assert!(matches!(
        encode_txn(1, &[Op::put("../x.json", vec![])]),
        Err(WalError::BadPath(_))
    ));
}

#[test]
fn a_transaction_round_trips() {
    let all = vec![(7, ops(1)), (8, ops(2))];
    let p = parse(&journal(&all)).unwrap();
    assert_eq!(p.tail, Tail::Clean);
    assert_eq!(p.txns.len(), 2);
    assert_eq!((p.txns[0].id, &p.txns[0].ops), (7, &all[0].1));
    assert_eq!((p.txns[1].id, &p.txns[1].ops), (8, &all[1].1));
    assert_eq!(p.valid_len, journal(&all).len());
    // an empty transaction is fine too
    let p = parse(&journal(&[(1, vec![])])).unwrap();
    assert_eq!(p.txns.len(), 1);
}

#[test]
fn commit_writes_the_files_and_empties_the_journal() {
    let d = tmp();
    start(&d);
    commit(&d, &ops(1)).unwrap();
    expect(&d, 1);
    assert_eq!(read(&d, JOURNAL).unwrap(), HEADER);
    commit(&d, &ops(2)).unwrap();
    expect(&d, 2);
    assert_eq!(read(&d, JOURNAL).unwrap(), HEADER);
    // nothing to do, nothing written
    let before = std::fs::metadata(d.join(JOURNAL)).unwrap().len();
    commit(&d, &[]).unwrap();
    assert_eq!(std::fs::metadata(d.join(JOURNAL)).unwrap().len(), before);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_committed_transaction_that_was_never_applied_is_replayed() {
    let d = tmp();
    start(&d);
    journal_only(&d, &ops(1)).unwrap();
    expect(&d, 0); // the crash came before any file was written
    let rep = recover(&d).unwrap();
    assert_eq!((rep.txns, rep.files, rep.discarded_bytes), (1, 3, 0));
    assert!(rep.replayed());
    expect(&d, 1);
    assert_eq!(read(&d, JOURNAL).unwrap(), HEADER);
    // recovering again changes nothing
    assert_eq!(recover(&d).unwrap(), Recovery::default());
    expect(&d, 1);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn replaying_what_was_already_applied_changes_nothing() {
    let d = tmp();
    start(&d);
    // crash after the files were written but before the journal was emptied
    std::fs::write(d.join(JOURNAL), journal(&[(1, ops(1))])).unwrap();
    apply(&d, &ops(1)).unwrap();
    recover(&d).unwrap();
    expect(&d, 1);
    let _ = std::fs::remove_dir_all(&d);
}

/// The central property: cut the journal at every byte. The notes are then exactly as after the
/// last transaction that was complete, never half of one.
#[test]
fn a_journal_cut_at_any_byte_leaves_the_notes_whole() {
    let two = journal(&[(1, ops(1)), (2, ops(2))]);
    let end1 = journal(&[(1, ops(1))]).len();
    for cut in 0..=two.len() {
        let d = tmp();
        start(&d);
        std::fs::write(d.join(JOURNAL), &two[..cut]).unwrap();
        let rep = recover(&d).unwrap();
        let k = if cut >= two.len() {
            2
        } else if cut >= end1 {
            1
        } else {
            0
        };
        expect(&d, k);
        assert_eq!(rep.txns, k as usize, "cut at {cut}");
        // whatever was cut off is kept for repair by hand, and the journal is ready for the next save
        let kept = if cut > HEADER_LEN {
            cut - [HEADER_LEN, end1, two.len()][k as usize]
        } else {
            0
        };
        assert_eq!(rep.discarded_bytes, kept, "cut at {cut}");
        assert!(!rep.corrupt, "a cut is a crash, not damage (cut at {cut})");
        commit(&d, &ops(9)).unwrap();
        assert_eq!(read(&d, "library.json").unwrap(), vec![9; 50]);
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[test]
fn a_flipped_bit_stops_replay_at_that_transaction() {
    let one = journal(&[(1, ops(1))]);
    let two = journal(&[(1, ops(1)), (2, ops(2))]);
    // bytes 6 and 7 of the header are reserved: ignored today, so that a later version may use them
    for byte in (0..two.len()).filter(|b| ![6, 7].contains(b)) {
        for bit in [0u8, 3, 7] {
            let mut j = two.clone();
            j[byte] ^= 1 << bit;
            let d = tmp();
            start(&d);
            std::fs::write(d.join(JOURNAL), &j).unwrap();
            match recover(&d) {
                Ok(rep) => {
                    // a single flipped bit always breaks a checksum, a length or the header (a
                    // length made too big looks like a cut, so `corrupt` may be either)
                    let k = if byte < one.len() { 0 } else { 1 };
                    expect(&d, k);
                    assert!(
                        rep.txns == k as usize && rep.discarded_bytes > 0,
                        "byte {byte} bit {bit}: {rep:?}"
                    );
                }
                Err(WalError::Newer { .. }) => {
                    // the version byte became 3, 9 or 129: refused, and nothing was changed
                    assert_eq!(byte, MAGIC.len());
                    expect(&d, 0);
                    assert_eq!(read(&d, JOURNAL).unwrap(), j);
                }
                Err(e) => panic!("byte {byte} bit {bit}: {e}"),
            }
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

#[test]
fn the_reserved_header_bytes_are_ignored() {
    let d = tmp();
    start(&d);
    let mut j = journal(&[(1, ops(1))]);
    j[6] = 0xAB;
    j[7] = 0xCD;
    std::fs::write(d.join(JOURNAL), &j).unwrap();
    assert_eq!(recover(&d).unwrap().txns, 1);
    expect(&d, 1);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_journal_from_a_newer_app_is_left_alone() {
    let d = tmp();
    start(&d);
    let mut j = journal(&[(1, ops(1))]);
    j[MAGIC.len()] = WAL_VERSION + 1;
    std::fs::write(d.join(JOURNAL), &j).unwrap();
    assert!(matches!(
        recover(&d),
        Err(WalError::Newer {
            found: 2,
            supported: 1
        })
    ));
    assert!(
        commit(&d, &ops(2)).is_err(),
        "saving must not run over it either"
    );
    expect(&d, 0);
    assert_eq!(read(&d, JOURNAL).unwrap(), j);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_journal_cannot_write_outside_the_note_files() {
    let d = tmp();
    start(&d);
    let mut j = HEADER.to_vec();
    let mut rec = |p: Vec<u8>| record(&mut j, &p).unwrap();
    rec([&[T_BEGIN][..], &1u64.to_le_bytes()].concat());
    let evil = b"../escaped.json";
    rec([
        &[T_PUT][..],
        &(evil.len() as u16).to_le_bytes(),
        evil,
        b"pwned",
    ]
    .concat());
    rec([&[T_COMMIT][..], &1u64.to_le_bytes(), &1u32.to_le_bytes()].concat());
    std::fs::write(d.join(JOURNAL), &j).unwrap();
    let rep = recover(&d).unwrap();
    assert!(rep.corrupt && rep.txns == 0);
    assert!(!d.parent().unwrap().join("escaped.json").exists());
    expect(&d, 0);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn records_out_of_order_or_lying_about_their_size_are_refused() {
    let mut cases: Vec<Vec<u8>> = vec![];
    let rec = |p: Vec<u8>| {
        let mut o = vec![];
        record(&mut o, &p).unwrap();
        o
    };
    let begin = |id: u64| rec([&[T_BEGIN][..], &id.to_le_bytes()].concat());
    let put = rec([&[T_PUT][..], &12u16.to_le_bytes(), b"library.json", b"x"].concat());
    let commit_of =
        |id: u64, n: u32| rec([&[T_COMMIT][..], &id.to_le_bytes(), &n.to_le_bytes()].concat());
    cases.push([begin(1), put.clone(), commit_of(1, 2)].concat()); // count lies
    cases.push([begin(1), put.clone(), commit_of(2, 1)].concat()); // wrong id
    cases.push([put.clone(), commit_of(1, 1)].concat()); // no BEGIN
    cases.push([begin(1), begin(2)].concat()); // nested
    cases.push([commit_of(1, 0)].concat()); // COMMIT alone
    cases.push(rec(vec![99, 1, 2, 3])); // unknown record
    cases.push(rec(vec![])); // empty record
    cases.push(
        [
            begin(1),
            rec([
                &[T_DELETE][..],
                &12u16.to_le_bytes(),
                b"library.json",
                b"junk",
            ]
            .concat()),
        ]
        .concat(),
    );
    for body in cases {
        let p = parse(&[&HEADER[..], &body].concat()).unwrap();
        assert!(p.txns.is_empty(), "{body:?}");
        assert!(matches!(p.tail, Tail::Corrupt(_)), "{body:?}");
    }
    // a record that claims to be gigabytes long is refused without reading further
    let mut huge = HEADER.to_vec();
    huge.extend_from_slice(&u32::MAX.to_le_bytes());
    huge.extend_from_slice(&[0; 4]);
    assert!(matches!(
        parse(&huge).unwrap().tail,
        Tail::Corrupt("record too long")
    ));
}

#[test]
fn damaged_bytes_are_kept_for_repair_by_hand() {
    let d = tmp();
    start(&d);
    let mut j = journal(&[(1, ops(1))]);
    let good = j.len();
    j.extend_from_slice(b"\xff\xff\xff\x7fgarbage after the commit");
    std::fs::write(d.join(JOURNAL), &j).unwrap();
    let rep = recover(&d).unwrap();
    assert!(rep.corrupt && rep.txns == 1 && rep.discarded_bytes == j.len() - good);
    expect(&d, 1);
    assert_eq!(read(&d, DISCARDED).unwrap(), &j[good..]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn leftover_temporary_files_of_cut_off_writes_are_swept() {
    let d = tmp();
    start(&d);
    for f in ["library.123.tmp", "pages/1.456.tmp", "prefs.789.tmp"] {
        std::fs::write(d.join(f), b"half a wri").unwrap();
    }
    std::fs::create_dir_all(d.join("files")).unwrap();
    std::fs::write(d.join("files/keep.tmp"), b"an attachment's own business").unwrap();
    let rep = recover(&d).unwrap();
    assert_eq!(rep.tmp_removed, 3);
    assert!(d.join("files/keep.tmp").exists());
    expect(&d, 0);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_save_after_a_crash_finishes_the_old_one_first() {
    let d = tmp();
    start(&d);
    CRASH.set(Some(Crash::AfterFiles(1)));
    assert!(commit(&d, &ops(1)).is_err());
    CRASH.set(None);
    assert_eq!(
        read(&d, "library.json").unwrap(),
        vec![1; 50],
        "one file was written"
    );
    assert_eq!(read(&d, "pages/1.json").unwrap(), b"old page");
    // no recover() call: the next commit settles the journal itself
    commit(&d, &ops(2)).unwrap();
    expect(&d, 2);
    assert_eq!(read(&d, JOURNAL).unwrap(), HEADER);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_garbage_journal_never_blocks_saving() {
    for junk in [
        &b"x"[..],
        b"LNW",
        b"12345678",
        b"LNWAL\x00\x00\x00",
        &[0xff; 300],
    ] {
        let d = tmp();
        start(&d);
        std::fs::write(d.join(JOURNAL), junk).unwrap();
        commit(&d, &ops(1)).unwrap();
        expect(&d, 1);
        assert_eq!(read(&d, JOURNAL).unwrap(), HEADER);
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[test]
fn the_journal_is_private() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp();
        commit(&d, &ops(1)).unwrap();
        let mode = std::fs::metadata(d.join(JOURNAL))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&d);
    }
}
