//! Known-answer tests for the crypto swap from `ring` (AES-256-GCM, HKDF-SHA256, SHA-256) to RustCrypto
//! (`aes-gcm`, `hkdf`, `sha2`): the bytes on disk must not change by one bit, or the notes folders written
//! by every earlier version stop opening.
//!
//! Three kinds of proof, each catching what the others can't:
//! - **frozen vectors**: hard-coded bytes (some from NIST/RFC documents, some written by the `ring` build
//!   that preceded the swap) that must still open and still be produced;
//! - **a reference written with `ring`** (still a dependency for the legacy PBKDF2 and the TLS stack, so it
//!   is available here) that re-implements the lock and `LNENC` layouts independently of `vault.rs` and
//!   `attach.rs`, and is compared with them in both directions, including multi-chunk files;
//! - **the scrubbing itself**: the RustCrypto types are dropped and their memory is read back.
use crate::attach;
use crate::model::{new_id, Lock, Page};
use crate::vault::{self, Key};
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use std::io::{Read, Seek, SeekFrom};

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn unhex(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `ring`: ciphertext followed by the 16-byte tag.
fn ring_seal(key: &[u8; 32], nonce: [u8; 12], aad: &[u8], plain: &[u8]) -> Vec<u8> {
    let k = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).unwrap());
    let mut buf = plain.to_vec();
    k.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad), &mut buf).unwrap();
    buf
}

fn ring_open(key: &[u8; 32], nonce: [u8; 12], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    let k = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).unwrap());
    let mut buf = sealed.to_vec();
    let n = k.open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(aad), &mut buf).ok()?.len();
    buf.truncate(n);
    Some(buf)
}

/// RustCrypto through the production helper.
fn rc_seal(key: &Key, nonce: [u8; 12], aad: &[u8], plain: &[u8]) -> Vec<u8> {
    use aes_gcm::aead::AeadInOut;
    let mut buf = plain.to_vec();
    vault::cipher(key).encrypt_in_place((&nonce).into(), aad, &mut buf).unwrap();
    buf
}

fn seq(n: usize, mul: usize) -> Vec<u8> {
    (0..n).map(|i| (i * mul % 251) as u8).collect()
}

// ---------- AES-256-GCM ----------

/// McGrew & Viega, "The Galois/Counter Mode of Operation", test case 16 (AES-256, 96-bit IV, 20 bytes of
/// AAD, 60 bytes of plain text): an answer from a document, not from either implementation.
#[test]
fn aes_256_gcm_matches_the_published_test_vector() {
    let key: [u8; 32] = unhex("feffe9928665731c6d6a8f9467308308 feffe9928665731c6d6a8f9467308308").try_into().unwrap();
    let nonce: [u8; 12] = unhex("cafebabefacedbaddecaf888").try_into().unwrap();
    let aad = unhex("feedfacedeadbeeffeedfacedeadbeefabaddad2");
    let plain = unhex("d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72 1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39");
    let want = unhex(
        "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa 8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662 76fc6ece0f4e1768cddf8853bb2d551b",
    );
    assert_eq!(rc_seal(&Key::from_bytes(key), nonce, &aad, &plain), want, "aes-gcm");
    assert_eq!(ring_seal(&key, nonce, &aad, &plain), want, "ring (sanity: the vector itself)");
}

#[test]
fn aes_256_gcm_agrees_with_ring_for_every_length_and_aad() {
    let key: [u8; 32] = std::array::from_fn(|i| i as u8);
    let k = Key::from_bytes(key);
    for len in (0..=70).chain([255, 256, 257, 4096, 65535, 65536, 65537]) {
        for aad_len in [0usize, 1, 15, 16, 17, 53] {
            let plain = seq(len, 7);
            let aad = seq(aad_len, 13);
            let nonce: [u8; 12] = std::array::from_fn(|i| (len + i) as u8);
            let (a, b) = (rc_seal(&k, nonce, &aad, &plain), ring_seal(&key, nonce, &aad, &plain));
            assert_eq!(a, b, "seal, plain {len} aad {aad_len}");
            assert_eq!(a.len(), len + vault::TAG_LEN);
            assert_eq!(ring_open(&key, nonce, &aad, &a).unwrap(), plain, "ring opens ours, plain {len} aad {aad_len}");
        }
    }
}

// ---------- locked sections (lock v0 / v1) ----------

const SID: u64 = 42;
const SALT: &str = "c2FsdHNhbHRzYWx0c2FsdA==";
const PAGES_JSON: &str = r#"[{"id":1797291623340340,"title":"Frozen","created":1797290427,"level":0,"paper":"Plain","blocks":[],"strokes":[],"recordings":[],"kind":"Notes","cards":[]}]"#;

/// The AAD of a v1 lock, spelled out byte by byte (not through `vault::aad_v1`).
fn lock_aad(section_id: u64, salt: &str, v: u8) -> Vec<u8> {
    let mut a = b"leafnotes-v1\0".to_vec();
    a.extend_from_slice(&section_id.to_le_bytes());
    a.extend_from_slice(salt.as_bytes());
    a.push(v);
    a
}

fn ring_lock(key: &[u8; 32], nonce: [u8; 12], v: u8, plain: &[u8]) -> Lock {
    let aad = if v == 1 { lock_aad(SID, SALT, 1) } else { Vec::new() };
    Lock { v, salt: SALT.into(), nonce: b64().encode(nonce), data: b64().encode(ring_seal(key, nonce, &aad, plain)), kdf: None }
}

#[test]
fn locks_sealed_by_ring_open_and_ours_open_with_ring() {
    let key: [u8; 32] = std::array::from_fn(|i| 255 - i as u8);
    let k = Key::from_bytes(key);
    let pages = vec![Page::new("Diary"), Page::new("Plans")];
    let plain = serde_json::to_vec(&pages).unwrap();
    for v in [0u8, 1] {
        // ring -> ours
        let lock = ring_lock(&key, [9; 12], v, &plain);
        let back = vault::open(&k, SID, &lock).unwrap();
        assert_eq!(back.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["Diary", "Plans"], "v{v}");
    }
    // ours -> ring (v1; the v0 seal exists only in the test build)
    let lock = vault::seal(&k, SID, SALT, &pages).unwrap();
    assert_eq!(lock.v, 1);
    let nonce: [u8; 12] = b64().decode(&lock.nonce).unwrap().try_into().unwrap();
    let opened = ring_open(&key, nonce, &lock_aad(SID, SALT, 1), &b64().decode(&lock.data).unwrap()).expect("ring opens a lock we sealed");
    assert_eq!(opened, plain);
    let l0 = vault::seal_v0_for_test(&k, SALT, &pages).unwrap();
    let nonce: [u8; 12] = b64().decode(&l0.nonce).unwrap().try_into().unwrap();
    assert_eq!(ring_open(&key, nonce, &[], &b64().decode(&l0.data).unwrap()).expect("v0: empty AAD"), plain);
    // the AAD still binds section, salt and version: nothing else opens it
    assert!(ring_open(&key, nonce, &lock_aad(SID, SALT, 1), &b64().decode(&l0.data).unwrap()).is_none());
}

/// Written by the `ring` build before the swap (key = 00 01 .. 1f, nonce = 00 .. 0b): must open for ever.
#[test]
fn frozen_locks_written_by_ring_still_open() {
    let key: [u8; 32] = std::array::from_fn(|i| i as u8);
    let k = Key::from_bytes(key);
    let nonce: [u8; 12] = std::array::from_fn(|i| i as u8);
    for (v, data) in [(0u8, FROZEN_V0), (1, FROZEN_V1)] {
        let lock = Lock { v, salt: SALT.into(), nonce: b64().encode(nonce), data: data.into(), kdf: None };
        let pages = vault::open(&k, SID, &lock).unwrap();
        assert_eq!((pages.len(), pages[0].title.as_str()), (1, "Frozen"), "v{v}");
        // and sealing the same thing today gives the very same bytes
        let aad = if v == 1 { lock_aad(SID, SALT, 1) } else { Vec::new() };
        assert_eq!(b64().encode(rc_seal(&k, nonce, &aad, PAGES_JSON.as_bytes())), data, "v{v}: sealing is byte for byte the same");
    }
}

const FROZEN_V0: &str = "HHn0cqHH+Cq6eKC5iNhOX7DlswTDT29QGhOM8XEMIogjVtyT1aR8uliGHJ/t5lxdintavG3vlOgGpx4rL8/XgpVKoxbx6xZNPiTLHor9LNIa2qUDHw1xRN+f8qMbm8qv8aMEyoYyvGjxd1vBak96IpZFEM6Aqlf+JJEwvqDcNVOXcGuv2rPpaSqvJ9VYqW7uFJeCR1FisXDXApUq+AEi1ePITy6oJWfsm+th1w==";
const FROZEN_V1: &str = "HHn0cqHH+Cq6eKC5iNhOX7DlswTDT29QGhOM8XEMIogjVtyT1aR8uliGHJ/t5lxdintavG3vlOgGpx4rL8/XgpVKoxbx6xZNPiTLHor9LNIa2qUDHw1xRN+f8qMbm8qv8aMEyoYyvGjxd1vBak96IpZFEM6Aqlf+JJEwvqDcNVOXcGuv2rPpaSqvJ9VYqW7uFJeCR1FisXDXApUqvV91i0yAysF2Zrbu+FEwVg==";

// ---------- HKDF-SHA256 and the key id ----------

fn ring_file_key(section_key: &[u8; 32], lock_salt: &str) -> [u8; 32] {
    struct Len;
    impl ring::hkdf::KeyType for Len {
        fn len(&self) -> usize {
            32
        }
    }
    let prk = ring::hkdf::Salt::new(ring::hkdf::HKDF_SHA256, b"leafnotes-attachments-v1").extract(section_key);
    let info = [b"file-key".as_slice(), lock_salt.as_bytes()];
    let mut out = [0u8; 32];
    prk.expand(&info, Len).unwrap().fill(&mut out).unwrap();
    out
}

#[test]
fn file_keys_and_key_ids_are_what_ring_derived() {
    for seed in 0..40u8 {
        let section: [u8; 32] = std::array::from_fn(|i| seed.wrapping_mul(7).wrapping_add(i as u8));
        let salt = b64().encode([seed; 16]);
        let ours = attach::file_key(&Key::from_bytes(section), &salt);
        let want = ring_file_key(&section, &salt);
        assert_eq!(ours.as_bytes(), &want, "file key, seed {seed}");
        let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
        ctx.update(b"leafnotes-attachment-key-id\0");
        ctx.update(&want);
        assert_eq!(attach::key_id(&ours)[..], ctx.finish().as_ref()[..8], "key id, seed {seed}");
    }
}

#[test]
fn frozen_file_key_and_key_id() {
    let section: [u8; 32] = std::array::from_fn(|i| i as u8);
    let fk = attach::file_key(&Key::from_bytes(section), "c2FsdA==");
    assert_eq!(hex(fk.as_bytes()), FROZEN_FILE_KEY);
    assert_eq!(hex(&attach::key_id(&fk)), FROZEN_KEY_ID);
}

const FROZEN_FILE_KEY: &str = "9323af9652aa88e0e692e2ab62a6ea567820ec9dc65560b157973660c83dde22";
const FROZEN_KEY_ID: &str = "abf7f0dca6aa978b";

/// RFC 5869, appendix A.1: the HKDF crate itself, with the SHA-256 the app uses.
#[test]
fn hkdf_sha256_matches_rfc_5869_test_case_1() {
    let ikm = unhex("0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b");
    let salt = unhex("000102030405060708090a0b0c");
    let info = unhex("f0f1f2f3f4f5f6f7f8f9");
    let (prk, hk) = hkdf::Hkdf::<sha2::Sha256>::extract(Some(&salt), &ikm);
    assert_eq!(hex(&prk), "077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5");
    let mut okm = [0u8; 42];
    hk.expand(&info, &mut okm).unwrap();
    assert_eq!(hex(&okm), "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865");
}

// ---------- LNENC v1 ----------

const CHUNK: usize = 64 * 1024;

/// An `LNENC` v1 file as the format description says (header, nonce = prefix || counter BE, AAD = header ||
/// counter LE || last), built with `ring` and nothing from `attach.rs` except the key id.
fn ring_lnenc(file_key: &[u8; 32], id: [u8; 8], prefix: [u8; 8], plain: &[u8]) -> Vec<u8> {
    let mut header = Vec::new();
    header.extend_from_slice(b"LNENC");
    header.push(1);
    header.extend_from_slice(&id);
    header.extend_from_slice(&prefix);
    header.extend_from_slice(&(CHUNK as u32).to_le_bytes());
    header.extend_from_slice(&(plain.len() as u64).to_le_bytes());
    header.extend_from_slice(&[0u8; 6]);
    assert_eq!(header.len(), 40);
    let mut out = header.clone();
    let n = plain.len().div_ceil(CHUNK).max(1);
    for i in 0..n {
        let part = &plain[(i * CHUNK).min(plain.len())..((i + 1) * CHUNK).min(plain.len())];
        let mut nonce = [0u8; 12];
        nonce[..8].copy_from_slice(&prefix);
        nonce[8..].copy_from_slice(&(i as u32).to_be_bytes());
        let mut aad = header.clone();
        aad.extend_from_slice(&(i as u32).to_le_bytes());
        aad.push((i + 1 == n) as u8);
        out.extend_from_slice(&ring_seal(file_key, nonce, &aad, part));
    }
    out
}

fn tmp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("ln-kat-{tag}-{}", new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn lnenc_files_written_by_ring_open_and_ours_open_with_ring() {
    let d = tmp("lnenc");
    let owner = new_id();
    let fk = attach::file_key(&Key::from_bytes([3; 32]), "c2FsdA==");
    let id = attach::key_id(&fk);
    attach::set_keys(owner, [fk.clone()]);
    let key = *fk.as_bytes();
    for len in [0usize, 1, 16, 4000, CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK, 2 * CHUNK + 5, 3 * CHUNK + 17] {
        let plain = seq(len, 31);
        // ring -> ours: whole read, and random access
        let file = ring_lnenc(&key, id, [0xA5; 8], &plain);
        std::fs::write(d.join("ring.bin"), &file).unwrap();
        assert_eq!(*attach::read(&d.join("ring.bin")).unwrap(), plain, "ring file, len {len}");
        let mut a = attach::open(&d.join("ring.bin")).unwrap();
        for at in [len / 2, len.saturating_sub(3), 0, len / 3] {
            a.seek(SeekFrom::Start(at as u64)).unwrap();
            let mut rest = Vec::new();
            a.read_to_end(&mut rest).unwrap();
            assert_eq!(rest, plain[at..], "seek to {at} of {len}");
        }
        // ours -> ring: same layout, and every chunk opens with the reference rules
        std::fs::write(d.join("plain.bin"), &plain).unwrap();
        attach::encrypt_file(&d.join("plain.bin"), &d.join("ours.bin"), &fk).unwrap();
        let ours = std::fs::read(d.join("ours.bin")).unwrap();
        assert_eq!(ours.len(), file.len(), "same size, len {len}");
        assert_eq!(ours[..14], file[..14], "magic, version, key id");
        assert_eq!(ours[22..40], file[22..40], "chunk size, length, padding");
        let prefix: [u8; 8] = ours[14..22].try_into().unwrap();
        // a file sealed with the same prefix is byte for byte what we wrote
        assert_eq!(ours, ring_lnenc(&key, id, prefix, &plain), "ours == ring layout, len {len}");
    }
    std::fs::remove_dir_all(&d).ok();
}

/// A small encrypted attachment written by the `ring` build before the swap.
#[test]
fn frozen_lnenc_files_written_by_ring_still_open() {
    let d = tmp("frozen-lnenc");
    let owner = new_id();
    let fk = attach::file_key(&Key::from_bytes(std::array::from_fn(|i| i as u8)), "c2FsdA==");
    attach::set_keys(owner, [fk.clone()]);
    for (name, plain, file) in [("one chunk", b"hello, locked world".as_slice(), FROZEN_LNENC), ("empty", b"".as_slice(), FROZEN_LNENC_EMPTY)] {
        std::fs::write(d.join("f.bin"), unhex(file)).unwrap();
        assert_eq!(*attach::read(&d.join("f.bin")).unwrap(), plain, "{name}");
        // and with the same prefix we write it byte for byte the same
        let raw = unhex(file);
        let prefix: [u8; 8] = raw[14..22].try_into().unwrap();
        assert_eq!(ring_lnenc(fk.as_bytes(), attach::key_id(&fk), prefix, plain), raw, "{name}: layout");
        // one flipped bit anywhere in a file with contents, and it no longer reads as the original. (An empty file is never
        // authenticated: there is no byte to read, so its one empty chunk is never opened. Not a leak, and
        // the format stays as it is; but it is why the empty vector has no such check.)
        if plain.is_empty() {
            continue;
        }
        for i in 0..raw.len() {
            let mut bad = raw.clone();
            bad[i] ^= 0x10;
            std::fs::write(d.join("bad.bin"), &bad).unwrap();
            let r = attach::open(&d.join("bad.bin")).and_then(|mut a| {
                let mut v = Vec::new();
                a.read_to_end(&mut v).map(|_| v)
            });
            // (a damaged magic makes it an ordinary file: it reads, as the garbage it is)
            assert!(r.map(|v| v != plain).unwrap_or(true), "{name}: byte {i} flipped, still reads as the original");
        }
    }
    std::fs::remove_dir_all(&d).ok();
}

const FROZEN_LNENC: &str =
    "4c4e454e4301abf7f0dca6aa978b010203040506070800000100130000000000000000000000000056ecf491b496ba7ff3eae83cdf063636f987b163903785cc2a4286970eb077ab4f5484";
const FROZEN_LNENC_EMPTY: &str = "4c4e454e4301abf7f0dca6aa978b0807060504030201000001000000000000000000000000000000e88a32203aa85aed6b2fa41923510fc5";

// ---------- scrubbing ----------

/// Build a value in a slot we own, drop it in place, and look at the bytes it occupied.
/// Returns `(non-zero bytes before the drop, non-zero bytes after)`.
#[allow(unsafe_code)]
fn nonzero_bytes_around_drop<T>(make: impl FnOnce() -> T) -> (usize, usize) {
    use std::mem::MaybeUninit;
    let mut slot = Box::new(MaybeUninit::<T>::zeroed());
    slot.write(make());
    let p = slot.as_mut_ptr() as *mut u8;
    let count = |p: *const u8| (0..std::mem::size_of::<T>()).filter(|&i| unsafe { std::ptr::read_volatile(p.add(i)) } != 0).count();
    let before = count(p);
    // SAFETY: the slot holds a live `T`, and is not used as one again.
    unsafe { std::ptr::drop_in_place(slot.as_mut_ptr()) };
    (before, count(p))
}

/// The AES round keys and the GHASH key live inside the cipher: dropping it must wipe both, which is what
/// `ring`'s `LessSafeKey` did not do. Fails if the `zeroize` feature of `aes-gcm` is ever switched off.
#[test]
fn aes_gcm_cipher_is_wiped_when_dropped() {
    fn zeroize_on_drop<T: zeroize::ZeroizeOnDrop>(_: &T) {}
    let (before, after) = nonzero_bytes_around_drop(|| {
        let c = vault::cipher(&Key::from_bytes([0x5c; 32]));
        zeroize_on_drop(&c);
        c
    });
    assert!(before > 100, "the key schedule and the hash key are in the struct ({before} non-zero bytes)");
    assert_eq!(after, 0, "{after} bytes of the cipher state survived the drop");
}

/// The keyed HMAC inside `Hkdf` (derived from the section key) must be wiped too: `hkdf` has no feature
/// of its own, the scrubbing comes from `sha2`'s `zeroize` feature. Fails if that feature is switched off.
#[test]
fn hkdf_state_is_wiped_when_dropped() {
    let (before, after) = nonzero_bytes_around_drop(|| hkdf::Hkdf::<sha2::Sha256>::new(Some(b"leafnotes-attachments-v1"), &[0x5c; 32]));
    assert!(before > 40, "the keyed hash state is in the struct ({before} non-zero bytes)");
    assert_eq!(after, 0, "{after} bytes of the HKDF state survived the drop");
}

/// Same for the hasher behind `key_id`, which has been fed the file key.
#[test]
fn sha256_state_is_wiped_when_dropped() {
    use sha2::Digest;
    let (before, after) = nonzero_bytes_around_drop(|| {
        let mut h = sha2::Sha256::new();
        h.update([0x5cu8; 40]);
        h
    });
    assert!(before > 20, "{before}");
    assert_eq!(after, 0, "{after} bytes of the hash state survived the drop");
}

/// The control: the same probe sees a type that is not wiped (so the probe isn't blind).
#[test]
fn the_probe_sees_state_that_is_not_wiped() {
    let (before, after) = nonzero_bytes_around_drop(|| std::mem::ManuallyDrop::new([0x5cu8; 64]));
    assert_eq!((before, after), (64, 64));
}

/// Where the `FROZEN_*` constants come from: `cargo test -- --ignored --nocapture print_vectors` writes them with
/// the `ring` reference above (they were taken from the build that still used `ring` for everything).
#[test]
#[ignore]
fn print_vectors() {
    let key: [u8; 32] = std::array::from_fn(|i| i as u8);
    let nonce: [u8; 12] = std::array::from_fn(|i| i as u8);
    println!("V0 {}", b64().encode(ring_seal(&key, nonce, &[], PAGES_JSON.as_bytes())));
    println!("V1 {}", b64().encode(ring_seal(&key, nonce, &lock_aad(SID, SALT, 1), PAGES_JSON.as_bytes())));
    let fk = ring_file_key(&key, "c2FsdA==");
    println!("FK {}", hex(&fk));
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    ctx.update(b"leafnotes-attachment-key-id\0");
    ctx.update(&fk);
    let id: [u8; 8] = ctx.finish().as_ref()[..8].try_into().unwrap();
    println!("ID {}", hex(&id));
    println!("LN {}", hex(&ring_lnenc(&fk, id, [1, 2, 3, 4, 5, 6, 7, 8], b"hello, locked world")));
    println!("LE {}", hex(&ring_lnenc(&fk, id, [8, 7, 6, 5, 4, 3, 2, 1], b"")));
}
