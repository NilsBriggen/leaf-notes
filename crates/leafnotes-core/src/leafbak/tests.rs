//! `.leafbak` round trips, wrong passwords, every kind of tampering, and the promise that no plain
//! text is written anywhere but the restored folder.
use super::*;
use std::collections::BTreeMap;
use std::io::Cursor;

/// Cheap Argon2id so the exhaustive tamper tests stay quick (the format is the same at any cost).
const CHEAP: KdfParams = KdfParams { kdf_v: vault::KDF_ARGON2ID_V1, m_kib: 64, t_cost: 1, p_cost: 1 };
const PW: &str = "correct horse battery staple — ünïcødé";
/// Text that must never show up in a backup file: it's in the plain notes.
const SECRET: &[u8] = b"PLAINTEXT-MARKER-the exam answers are 42";
/// What `sync.json` looks like on a device without a keyring: the sign-ins in plain text.
const SYNC_SECRET: &[u8] = b"{\"password\":\"webdav-pw-MARKER\",\"google_token\":\"1//refresh-MARKER\"}";

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ln-leafbak-{tag}-{}", crate::model::new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(dir: &Path, name: &str, bytes: &[u8]) {
    let p = dir.join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

/// Every byte value, then noise: catches truncation and text-mode slips.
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

/// A notes folder with pages, attachments (one spanning several chunks, one empty), and everything a
/// backup must leave out.
fn vault() -> PathBuf {
    let d = tmp("vault");
    let mut lib = b"{\"schema\":7,\"notebooks\":[{\"name\":\"".to_vec();
    lib.extend_from_slice(SECRET);
    lib.extend_from_slice(b"\"}]}");
    put(&d, "library.json", &lib);
    put(&d, "library.json.backup", b"{}");
    put(&d, "prefs.json", b"{\"dark\":true}");
    put(&d, "pages/1.json", SECRET);
    put(&d, "pages/2.json", b"{\"title\":\"two\"}");
    put(&d, "history/1.jsonl", b"{}\n{}\n");
    put(&d, "files/big.wav", &blob(7, 200_000));
    put(&d, "files/empty.png", b"");
    put(&d, "files/123_e0011223344556677.png", &blob(9, 70_000));
    put(&d, "trash/pages/9.json", b"{}");
    // not in a backup
    put(&d, "opened/answers.pdf", SECRET);
    put(&d, "backups/2026-12-01.json", SECRET);
    put(&d, "exports/old.leafbak", b"x");
    put(&d, "logs/sync.log", b"log");
    put(&d, ".lock", b"1");
    put(&d, "ai-settings.json", b"{\"key\":\"sk-secret\"}");
    put(&d, "sync.json", SYNC_SECRET);
    put(&d, "sync-base.json", b"{\"base\":1}");
    put(&d, "sync-health.json", b"{}");
    put(&d, "sync-uploads.json", b"{}");
    put(&d, "sync-gc.json", b"{}");
    put(&d, "search-index.json", SECRET);
    put(&d, "journal.wal", b"");
    put(&d, "files/rec.wav.part", b"partial");
    put(&d, "pages/3.json.123.tmp", b"half");
    d
}

const KEPT: &[&str] = &[
    "files/123_e0011223344556677.png",
    "files/big.wav",
    "files/empty.png",
    "history/1.jsonl",
    "library.json",
    "library.json.backup",
    "pages/1.json",
    "pages/2.json",
    "prefs.json",
    "trash/pages/9.json",
];

/// Every file under `dir`, relative name → bytes.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    if dir.exists() {
        walk(dir, dir, &mut out);
    }
    out
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn make(chunk: u32) -> (PathBuf, Vec<u8>) {
    let v = vault();
    let names = vault_files(&v).unwrap();
    let (_, bytes) = write_archive_chunked(Vec::new(), &v, &names, PW, &CHEAP, chunk).unwrap();
    (v, bytes)
}

fn read_bytes(bytes: &[u8], pw: &str) -> Result<(Manifest, BTreeMap<String, Vec<u8>>), BackupError> {
    let mut got = BTreeMap::new();
    let m = read_archive(Cursor::new(bytes), pw, |name, len, pull| {
        let mut v = vec![];
        let mut buf = [0u8; 1000];
        loop {
            let n = pull(&mut buf)?;
            if n == 0 {
                break;
            }
            v.extend_from_slice(&buf[..n]);
        }
        assert_eq!(v.len() as u64, len);
        got.insert(name.to_string(), v);
        Ok(())
    })?;
    Ok((m, got))
}

#[test]
fn the_backup_holds_the_notes_and_leaves_out_device_files_and_plain_copies() {
    let v = vault();
    assert_eq!(vault_files(&v).unwrap(), KEPT);
}

#[test]
fn sign_ins_and_api_keys_never_reach_a_backup() {
    let v = vault();
    let dst = tmp("creds").join("notes.leafbak");
    export(&v, &dst, PW, &CHEAP).unwrap();
    let target = tmp("creds-restore").join("notes");
    restore(&dst, PW, &target).unwrap();
    let got = tree(&target);
    for name in ["sync.json", "sync-base.json", "sync-health.json", "sync-uploads.json", "sync-gc.json", "ai-settings.json"] {
        assert!(!got.contains_key(name), "{name} is in the backup");
    }
    for (name, bytes) in &got {
        for marker in [&b"webdav-pw-MARKER"[..], b"refresh-MARKER", b"sk-secret"] {
            assert!(!contains(bytes, marker), "a credential leaked into {name}");
        }
    }
}

#[test]
fn export_verify_restore_round_trip_is_byte_identical() {
    let v = vault();
    let out = tmp("out");
    let dst = out.join("notes.leafbak");
    let s = export(&v, &dst, PW, &CHEAP).unwrap();
    assert_eq!(s.files, KEPT.len() as u64);
    let m = verify(&dst, PW).unwrap();
    assert_eq!((m.files, m.bytes, m.app.as_str()), (s.files, s.bytes, env!("CARGO_PKG_VERSION")));

    let target = tmp("restore").join("notes");
    let r = restore(&dst, PW, &target).unwrap();
    assert_eq!(r, s);
    let want: BTreeMap<_, _> = tree(&v).into_iter().filter(|(k, _)| KEPT.contains(&k.as_str())).collect();
    assert_eq!(tree(&target), want, "every kept file comes back, byte for byte, and nothing else");

    // restoring into an empty folder that exists works too
    let empty = tmp("restore-empty");
    restore(&dst, PW, &empty).unwrap();
    assert_eq!(tree(&empty), want);
}

#[test]
fn chunk_boundaries_round_trip_at_every_awkward_length() {
    let chunk = 4096u32;
    for len in [0usize, 1, 15, 16, 17, 4095, 4096, 4097, 8191, 8192, 8193, 3 * 4096 - 1, 3 * 4096] {
        let data = blob(len as u64, len);
        let mut w = ChunkWriter::new(Vec::new(), Header::new(CHEAP, chunk).unwrap(), PW).unwrap();
        w.put(&data).unwrap();
        let bytes = w.finish().unwrap();
        let chunks = len.div_ceil(chunk as usize).max(1);
        assert_eq!(bytes.len(), HEADER + CHECK + len + chunks * TAG, "len {len}: one tag per chunk, an empty stream has one empty chunk");
        let mut r = ChunkReader::open(Cursor::new(&bytes), PW).unwrap();
        let mut back = vec![0u8; len];
        r.take(&mut back).unwrap();
        assert_eq!(back, data, "len {len}");
        r.expect_end().unwrap();
        // one byte more than there is: refused
        let mut r = ChunkReader::open(Cursor::new(&bytes), PW).unwrap();
        let mut more = vec![0u8; len + 1];
        assert!(matches!(r.take(&mut more), Err(BackupError::Damaged)), "len {len}");
        // a stream that ends at a full chunk without the last mark: dropping the final chunk fails
        if chunks > 1 {
            let cut = HEADER + CHECK + (chunks - 1) * (chunk as usize + TAG);
            let mut r = ChunkReader::open(Cursor::new(&bytes[..cut]), PW).unwrap();
            let mut all = vec![0u8; (chunks - 1) * chunk as usize];
            assert!(matches!(r.take(&mut all), Err(BackupError::Damaged)), "len {len}: cut at a chunk boundary");
        }
    }
}

#[test]
fn small_chunks_round_trip_the_whole_vault() {
    let (v, bytes) = make(4096);
    let (m, got) = read_bytes(&bytes, PW).unwrap();
    assert_eq!(m.files, KEPT.len() as u64);
    let want: BTreeMap<_, _> = tree(&v).into_iter().filter(|(k, _)| KEPT.contains(&k.as_str())).collect();
    assert_eq!(got, want);
}

#[test]
fn a_wrong_password_is_told_apart_from_damage_and_writes_nothing() {
    let v = vault();
    let out = tmp("wrong");
    let dst = out.join("b.leafbak");
    export(&v, &dst, PW, &CHEAP).unwrap();
    for pw in ["", "correct horse battery staple", "Correct horse battery staple — ünïcødé", &format!("{PW} ")] {
        assert!(matches!(verify(&dst, pw), Err(BackupError::WrongPassword)), "{pw:?}");
        let target = out.join("restored");
        assert!(matches!(restore(&dst, pw, &target), Err(BackupError::WrongPassword)));
        assert!(!target.exists(), "nothing is written for a wrong password");
    }
    assert_eq!(tree(&out).keys().collect::<Vec<_>>(), ["b.leafbak"]);
}

#[test]
fn flipping_any_byte_is_caught() {
    let (_, bytes) = make(4096);
    assert!(bytes.len() > 3 * 4096, "several chunks: {}", bytes.len());
    // every byte of the header, the key check, the first chunk and its tag; then a stride through the rest
    let mut at: Vec<usize> = (0..HEADER + CHECK + 4096 + TAG + 8).collect();
    at.extend((HEADER + CHECK + 4096 + TAG + 8..bytes.len()).step_by(97));
    at.push(bytes.len() - 1);
    for i in at {
        let mut b = bytes.clone();
        b[i] ^= 0x01;
        match read_bytes(&b, PW) {
            Err(BackupError::Damaged | BackupError::WrongPassword | BackupError::NotABackup | BackupError::Newer) => {}
            other => panic!("byte {i} flipped: {:?}", other.map(|(m, _)| m)),
        }
        if i >= HEADER + CHECK {
            // past the key check a flip is damage, never "wrong password"
            assert!(matches!(read_bytes(&b, PW), Err(BackupError::Damaged)), "byte {i}");
        }
    }
}

#[test]
fn reordered_dropped_repeated_truncated_or_extended_chunks_are_caught() {
    let (_, bytes) = make(4096);
    let body = HEADER + CHECK;
    let c = 4096 + TAG;
    let n = (bytes.len() - body).div_ceil(c);
    assert!(n >= 4);
    let chunk = |i: usize| bytes[body + i * c..(body + (i + 1) * c).min(bytes.len())].to_vec();
    let with = |order: &[usize]| {
        let mut b = bytes[..body].to_vec();
        for &i in order {
            b.extend(chunk(i));
        }
        b
    };
    let all: Vec<usize> = (0..n).collect();
    assert!(read_bytes(&with(&all), PW).is_ok(), "the rebuilt original reads");
    let mut swapped = all.clone();
    swapped.swap(1, 2);
    let mut dropped = all.clone();
    dropped.remove(1);
    let mut repeated = all.clone();
    repeated.insert(2, 1);
    let without_last: Vec<usize> = all[..n - 1].to_vec();
    for (what, b) in [("swapped", with(&swapped)), ("dropped", with(&dropped)), ("repeated", with(&repeated)), ("last chunk dropped", with(&without_last))] {
        assert!(matches!(read_bytes(&b, PW), Err(BackupError::Damaged)), "{what}");
    }
    for cut in [bytes.len() - 1, bytes.len() - TAG, body + c, body + 1, body] {
        assert!(matches!(read_bytes(&bytes[..cut], PW), Err(BackupError::Damaged)), "cut at {cut}");
    }
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(matches!(read_bytes(&longer, PW), Err(BackupError::Damaged)), "a byte appended");
    let mut doubled = bytes.clone();
    doubled.extend(chunk(n - 1));
    assert!(matches!(read_bytes(&doubled, PW), Err(BackupError::Damaged)), "the last chunk twice");
    assert!(matches!(read_bytes(&bytes[..HEADER - 1], PW), Err(BackupError::NotABackup)));
}

#[test]
fn a_tampered_backup_restores_nothing() {
    let v = vault();
    let out = tmp("tamper");
    let dst = out.join("b.leafbak");
    export(&v, &dst, PW, &CHEAP).unwrap();
    let mut b = std::fs::read(&dst).unwrap();
    // late in the file: an early check would already have written the first files
    let i = b.len() - 40;
    b[i] ^= 0x80;
    std::fs::write(&dst, &b).unwrap();
    let target = out.join("restored");
    assert!(matches!(restore(&dst, PW, &target), Err(BackupError::Damaged)));
    assert!(!target.exists(), "nothing of a tampered backup is written");
    let empty = out.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert!(restore(&dst, PW, &empty).is_err());
    assert!(tree(&empty).is_empty() && empty.exists(), "an empty folder stays empty");
}

#[test]
fn no_plain_text_is_written_by_export_verify_or_a_failed_restore() {
    let v = vault();
    let before = tree(&v);
    let out = tmp("noplain");
    let dst = out.join("b.leafbak");
    export(&v, &dst, PW, &CHEAP).unwrap();
    assert_eq!(tree(&out).keys().collect::<Vec<_>>(), ["b.leafbak"], "only the backup: no temporary file is left");
    let bytes = std::fs::read(&dst).unwrap();
    assert!(!contains(&bytes, SECRET) && !contains(&bytes, b"library.json") && !contains(&bytes, b"pages/"), "names and contents are encrypted");
    assert!(!contains(&bytes, &blob(7, 200_000)[300..364]), "attachment bytes are encrypted");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&dst).unwrap().permissions().mode() & 0o777, 0o600, "for this user only");
    }
    verify(&dst, PW).unwrap();
    assert_eq!(tree(&out).keys().collect::<Vec<_>>(), ["b.leafbak"], "verify writes nothing");
    let _ = restore(&dst, "wrong", &out.join("r"));
    assert_eq!(tree(&out).keys().collect::<Vec<_>>(), ["b.leafbak"]);
    // a backup that can't be completed leaves nothing behind either
    assert!(matches!(export(&v, &out.join("c.leafbak"), "", &CHEAP), Err(BackupError::NoPassword)));
    assert_eq!(tree(&out).keys().collect::<Vec<_>>(), ["b.leafbak"]);
    assert_eq!(tree(&v), before, "the notes folder is only read");
}

#[test]
fn export_replaces_an_older_backup_of_the_same_name() {
    let v = vault();
    let out = tmp("replace");
    let dst = out.join("b.leafbak");
    std::fs::write(&dst, b"old").unwrap();
    export(&v, &dst, PW, &CHEAP).unwrap();
    verify(&dst, PW).unwrap();
    assert_eq!(tree(&out).len(), 1);
}

/// A backup written by hand: a valid stream around whatever records the test wants.
fn craft(records: &[&[u8]]) -> Vec<u8> {
    let mut w = ChunkWriter::new(Vec::new(), Header::new(CHEAP, 4096).unwrap(), PW).unwrap();
    for r in records {
        w.put(r).unwrap();
    }
    w.finish().unwrap()
}

fn manifest(files: u64, bytes: u64) -> Vec<u8> {
    let m = serde_json::to_vec(&Manifest { app: "x".into(), created: 0, files, bytes }).unwrap();
    let mut r = vec![REC_MANIFEST];
    r.extend((m.len() as u32).to_le_bytes());
    r.extend(m);
    r
}

fn file(name: &str, data: &[u8]) -> Vec<u8> {
    let mut r = vec![REC_FILE];
    r.extend((name.len() as u16).to_le_bytes());
    r.extend(name.as_bytes());
    r.extend((data.len() as u64).to_le_bytes());
    r.extend(data);
    r
}

fn end(files: u64) -> Vec<u8> {
    let mut r = vec![REC_END];
    r.extend(files.to_le_bytes());
    r
}

#[test]
fn names_that_would_leave_the_folder_are_refused_and_nothing_is_written() {
    for bad in ["../evil", "a/../../evil", "/etc/passwd", "a//b", "./a", "a/.", "C:/x", "a\\..\\b", "a\0b", "", "x/\nb"] {
        assert!(!safe_name(bad), "{bad:?}");
    }
    for good in ["library.json", "pages/1.json", "files/123_e0011.png", ".hidden", "a..b", "ünï/cødé"] {
        assert!(safe_name(good), "{good:?}");
    }
    let base = tmp("unsafe");
    for bad in ["../evil", "/abs", "a/../../evil"] {
        let f = file(bad, b"pwned");
        let b = craft(&[&manifest(1, 5), &f, &end(1)]);
        let src = base.join("b.leafbak");
        std::fs::write(&src, &b).unwrap();
        let target = base.join("t");
        assert!(matches!(restore(&src, PW, &target), Err(BackupError::UnsafeName(_))), "{bad}");
        assert!(!target.exists());
    }
    assert_eq!(tree(&base).keys().collect::<Vec<_>>(), ["b.leafbak"], "nothing escaped");
    assert!(!base.parent().unwrap().join("evil").exists());
}

#[test]
fn records_that_disagree_with_the_manifest_or_repeat_a_name_are_damage() {
    let base = tmp("records");
    let a = file("a", b"1");
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("count off", craft(&[&manifest(2, 1), &a, &end(1)])),
        ("bytes off", craft(&[&manifest(1, 2), &a, &end(1)])),
        ("end count off", craft(&[&manifest(1, 1), &a, &end(2)])),
        ("no end", craft(&[&manifest(1, 1), &a])),
        ("no manifest", craft(&[&a, &end(1)])),
        ("data after the end", craft(&[&manifest(1, 1), &a, &end(1), b"x"])),
        ("unknown record", craft(&[&manifest(1, 1), &[9u8], &a, &end(1)])),
        ("same name twice", craft(&[&manifest(2, 2), &a, &a, &end(2)])),
    ];
    for (what, b) in cases {
        let src = base.join("b.leafbak");
        std::fs::write(&src, &b).unwrap();
        let target = base.join("t");
        assert!(matches!(restore(&src, PW, &target), Err(BackupError::Damaged)), "{what}");
        assert!(!target.exists(), "{what}: nothing stays");
    }
    // and the well-formed version of the same reads
    let src = base.join("ok.leafbak");
    std::fs::write(&src, craft(&[&manifest(1, 1), &a, &end(1)])).unwrap();
    restore(&src, PW, &base.join("ok")).unwrap();
    assert_eq!(std::fs::read(base.join("ok/a")).unwrap(), b"1");
}

#[test]
fn a_header_is_checked_before_any_key_is_derived() {
    let (_, bytes) = make(4096);
    let edit = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut b = bytes.clone();
        f(&mut b);
        read_bytes(&b, PW).map(|_| ())
    };
    assert!(matches!(edit(&|b| b[0] = b'X'), Err(BackupError::NotABackup)));
    assert!(matches!(edit(&|b| b[8] = 2), Err(BackupError::Newer)));
    assert!(matches!(edit(&|b| b[9] = 2), Err(BackupError::Newer)), "an unknown key derivation");
    // 4 TiB of memory: refused from the header alone (validate), never attempted
    assert!(matches!(edit(&|b| b[12..16].copy_from_slice(&u32::MAX.to_le_bytes())), Err(BackupError::Damaged)));
    assert!(matches!(edit(&|b| b[16..20].copy_from_slice(&0u32.to_le_bytes())), Err(BackupError::Damaged)));
    assert!(matches!(edit(&|b| b[48..52].copy_from_slice(&3000u32.to_le_bytes())), Err(BackupError::Damaged)), "not a power of two");
    assert!(matches!(edit(&|b| b[48..52].copy_from_slice(&(1u32 << 24).to_le_bytes())), Err(BackupError::Damaged)), "too big a chunk");
    assert!(matches!(edit(&|b| b[60] = 1), Err(BackupError::Damaged)), "reserved bytes are zero");
    // a header that is valid but different (another salt) gives another key: the check says wrong password
    assert!(matches!(edit(&|b| b[30] ^= 1), Err(BackupError::WrongPassword)));
}

#[test]
fn restoring_over_existing_files_is_refused() {
    let v = vault();
    let out = tmp("nonempty");
    let dst = out.join("b.leafbak");
    export(&v, &dst, PW, &CHEAP).unwrap();
    let target = out.join("t");
    put(&target, "library.json", b"mine");
    assert!(matches!(restore(&dst, PW, &target), Err(BackupError::TargetNotEmpty(_))));
    assert_eq!(std::fs::read(target.join("library.json")).unwrap(), b"mine");
}

#[cfg(unix)]
#[test]
fn symbolic_links_in_the_notes_folder_are_not_followed() {
    let v = vault();
    let outside = tmp("outside");
    put(&outside, "secret.txt", SECRET);
    std::os::unix::fs::symlink(outside.join("secret.txt"), v.join("files/link.png")).unwrap();
    std::os::unix::fs::symlink(&outside, v.join("pages/linkdir")).unwrap();
    assert_eq!(vault_files(&v).unwrap(), KEPT);
}

#[test]
fn the_default_cost_is_accepted_by_the_header_check() {
    BACKUP_KDF.validate().unwrap();
    assert!(!BACKUP_KDF.weaker_than(&KdfParams::CURRENT), "a backup is at least as costly to guess as a section lock");
}
