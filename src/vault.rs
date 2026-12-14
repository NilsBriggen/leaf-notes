//! Locked sections: pages are encrypted with AES-256-GCM.
//! - `v = 1` (current): Argon2id (19 MiB, t=2, p=1) + AES-256-GCM with AAD binding `section_id || salt || v`.
//! - `v = 0` (legacy): PBKDF2-HMAC-SHA256 (300,000 rounds) + AES-256-GCM with empty AAD (decrypted for backward
//!   compatibility and transparently upgraded to `v = 1` on unlock).
//!
//! Keys and plaintext buffers are zeroized on drop.
use crate::model::{Lock, Page};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use std::num::NonZeroU32;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub const V_PBKDF2: u8 = 0;
pub const V_ARGON2: u8 = 1;

const PBKDF2_ROUNDS: u32 = 300_000;
/// OWASP mobile-safe Argon2id parameters: 19 MiB, 2 iterations, 1 lane.
const ARGON2_M_KIB: u32 = 19 * 1024;
const ARGON2_T_COST: u32 = 2;
const ARGON2_P_COST: u32 = 1;

/// 256-bit symmetric key that scrubs itself from memory when dropped.
///
/// The bytes live in their own heap allocation and are derived straight into it, so there is
/// exactly one copy: moving a `Key` (into a `HashMap` that rehashes, a `Vec` that grows, a channel,
/// out of a function) moves only the pointer. With the bytes inline, every such move would leave a
/// copy of the key behind in memory that no destructor ever scrubs.
pub struct Key(Box<[u8; 32]>);

impl Key {
    /// All zero, to be filled in place by a KDF.
    fn zeroed() -> Key {
        Key(Box::new([0u8; 32]))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Filled in place by a KDF (attachment file keys, see attach.rs).
    pub(crate) fn derive_with<E>(fill: impl FnOnce(&mut [u8; 32]) -> Result<(), E>) -> Result<Key, E> {
        let mut k = Key::zeroed();
        fill(&mut k.0)?;
        Ok(k)
    }

    /// A key from bytes the caller already holds (tests). The caller's copy is the caller's to scrub.
    #[cfg(test)]
    pub(crate) fn from_bytes(b: [u8; 32]) -> Key {
        Key(Box::new(b))
    }
}

impl Clone for Key {
    fn clone(&self) -> Key {
        // copied heap to heap: no stack temporary
        let mut k = Key::zeroed();
        k.0.copy_from_slice(&self.0[..]);
        k
    }
}

impl Zeroize for Key {
    fn zeroize(&mut self) {
        (*self.0).zeroize();
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl ZeroizeOnDrop for Key {}

/// Never print a key, not even in a debug log or a panic message.
impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(<redacted>)")
    }
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(b)
}

fn aad_v1(section_id: u64, salt: &str, v: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(14 + 8 + salt.len() + 1);
    out.extend_from_slice(b"leafnotes-v1\0");
    out.extend_from_slice(&section_id.to_le_bytes());
    out.extend_from_slice(salt.as_bytes());
    out.push(v);
    out
}

/// Derive a 256-bit key for lock version `v` (`0` = PBKDF2 legacy, `1` = Argon2id).
pub fn derive_key(password: &str, salt_b64: &str, v: u8) -> Result<Key, String> {
    let salt = b64().decode(salt_b64).map_err(|e| e.to_string())?;
    match v {
        V_PBKDF2 => Key::derive_with(|k| {
            ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(PBKDF2_ROUNDS).expect("non-zero"), &salt, password.as_bytes(), k);
            Ok(())
        }),
        V_ARGON2 => {
            let params = Params::new(ARGON2_M_KIB, ARGON2_T_COST, ARGON2_P_COST, Some(32)).map_err(|e| e.to_string())?;
            let a2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params.clone());
            // Our own working memory, scrubbed when dropped: `hash_password_into` frees its 19 MiB
            // unscrubbed, and its last block is one BLAKE2b away from the key. (`Block: Zeroize` needs
            // argon2's `zeroize` feature, see Cargo.toml; that feature also scrubs argon2's own temporaries.)
            let mut memory = Zeroizing::new(vec![argon2::Block::default(); params.block_count()]);
            Key::derive_with(|k| a2.hash_password_into_with_memory(password.as_bytes(), &salt, k, &mut memory[..]).map_err(|e| e.to_string()))
        }
        _ => Err("This locked section was encrypted by a newer version of Leaf Notes.".into()),
    }
}

/// Derive a current (`v = 1` Argon2id) key for a password and salt.
pub fn key(password: &str, salt_b64: &str) -> Result<Key, String> {
    derive_key(password, salt_b64, V_ARGON2)
}

/// A new 128-bit salt (once per locked section).
pub fn new_salt() -> Result<String, String> {
    Ok(b64().encode(random::<16>()?))
}

/// The pages as JSON, in a buffer that is scrubbed when dropped and never reallocated while it holds
/// plain text: the exact size is measured first, then the JSON is written into a buffer that already
/// has room for it and for the AES-GCM tag. (`serde_json::to_vec` grows its buffer by doubling, and
/// every grow frees the previous, unscrubbed copy of the plain text.)
fn plain_json(pages: &[Page]) -> Result<Zeroizing<Vec<u8>>, String> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut n = Count(0);
    serde_json::to_writer(&mut n, pages).map_err(|e| e.to_string())?;
    let mut out = Zeroizing::new(Vec::with_capacity(n.0 + AES_256_GCM.tag_len()));
    serde_json::to_writer(&mut *out, pages).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Encrypt pages under `key` (`v = 1` with fresh nonce and AAD binding `section_id + salt + v`).
pub fn seal(key: &Key, section_id: u64, salt: &str, pages: &[Page]) -> Result<Lock, String> {
    let mut data = plain_json(pages)?;
    let nonce = random::<12>()?;
    let k = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key.as_bytes()).map_err(|_| "bad key".to_string())?);
    let aad = aad_v1(section_id, salt, V_ARGON2);
    k.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(&aad), &mut *data).map_err(|_| "encryption failed".to_string())?;
    Ok(Lock { v: V_ARGON2, salt: salt.to_string(), nonce: b64().encode(nonce), data: b64().encode(&*data) })
}

/// Legacy `v = 0` seal (used only in tests to verify migration from older vaults).
#[cfg(test)]
pub fn seal_v0_for_test(key: &Key, salt: &str, pages: &[Page]) -> Result<Lock, String> {
    let mut data = plain_json(pages)?;
    let nonce = random::<12>()?;
    let k = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key.as_bytes()).map_err(|_| "bad key".to_string())?);
    k.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut *data).map_err(|_| "encryption failed".to_string())?;
    Ok(Lock { v: V_PBKDF2, salt: salt.to_string(), nonce: b64().encode(nonce), data: b64().encode(&*data) })
}

/// Decrypt a locked section (supports `v = 0` legacy and `v = 1` Argon2id+AAD).
pub fn open(key: &Key, section_id: u64, lock: &Lock) -> Result<Vec<Page>, String> {
    if lock.v > V_ARGON2 {
        return Err("This locked section was encrypted by a newer version of Leaf Notes.".into());
    }
    let nonce: [u8; 12] = b64().decode(&lock.nonce).ok().and_then(|n| n.try_into().ok()).ok_or("damaged lock")?;
    let mut data = Zeroizing::new(b64().decode(&lock.data).map_err(|_| "damaged lock")?);
    let k = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key.as_bytes()).map_err(|_| "bad key")?);
    let aad_buf = if lock.v == V_ARGON2 { aad_v1(section_id, &lock.salt, lock.v) } else { Vec::new() };
    let plain = k.open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(&aad_buf[..]), &mut data).map_err(|_| "wrong password".to_string())?;
    // Authenticated but not pages: say "damaged", never echo serde's message (it can quote the plaintext).
    serde_json::from_slice(plain).map_err(|_| "damaged lock".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seals_and_opens() {
        let salt = new_salt().unwrap();
        let k = key("correct horse", &salt).unwrap();
        let pages = vec![Page::new("Diary"), Page::new("Plans")];
        let lock = seal(&k, 42, &salt, &pages).unwrap();
        assert_eq!(lock.v, V_ARGON2);
        assert!(!lock.data.contains("Diary"), "nothing readable in the saved form");
        let back = open(&k, 42, &lock).unwrap();
        assert_eq!(back.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["Diary", "Plans"]);
        assert!(open(&key("wrong", &salt).unwrap(), 42, &lock).is_err());
        // AAD binds section_id and salt: moving ciphertext to another section or altering salt fails authentication.
        assert!(open(&k, 99, &lock).is_err(), "section_id mismatch must fail AAD");
        let mut bad_salt = lock.clone();
        bad_salt.salt = new_salt().unwrap();
        assert!(open(&k, 42, &bad_salt).is_err(), "salt mismatch must fail AAD");
        let mut broken = lock.clone();
        broken.data.replace_range(4..8, "AAAA");
        assert!(open(&k, 42, &broken).is_err(), "tampering is detected");
        assert_ne!(seal(&k, 42, &salt, &pages).unwrap().nonce, lock.nonce, "a fresh nonce each time");
    }

    #[test]
    fn opens_legacy_v0_pbkdf2_vault() {
        let salt = new_salt().unwrap();
        let k0 = derive_key("legacy-pass", &salt, V_PBKDF2).unwrap();
        let pages = vec![Page::new("Old Secret")];
        let lock0 = seal_v0_for_test(&k0, &salt, &pages).unwrap();
        assert_eq!(lock0.v, V_PBKDF2);
        let back = open(&k0, 123, &lock0).unwrap();
        assert_eq!(back[0].title, "Old Secret");
    }

    // ---- Negative and tamper tests: every failure must be an Err with a fixed, plaintext-free message. ----

    const PW: &str = "correct horse battery staple";
    const SECRET: &str = "Top secret diary entry 7f3a";
    const SID: u64 = 42;
    const NEWER: &str = "This locked section was encrypted by a newer version of Leaf Notes.";

    /// A v1 vault holding one page titled `SECRET`, with the key derived the way unlocking does it.
    fn v1_fixture() -> (Key, Lock) {
        let salt = new_salt().unwrap();
        let k = derive_key(PW, &salt, V_ARGON2).unwrap();
        let lock = seal(&k, SID, &salt, &[Page::new(SECRET)]).unwrap();
        (k, lock)
    }

    fn v0_fixture() -> (Key, Lock) {
        let salt = new_salt().unwrap();
        let k = derive_key(PW, &salt, V_PBKDF2).unwrap();
        let lock = seal_v0_for_test(&k, &salt, &[Page::new(SECRET)]).unwrap();
        (k, lock)
    }

    /// Fails closed: an error (so no pages, not even part of them) whose message is one of the fixed
    /// strings and so can't carry any plaintext.
    #[track_caller]
    fn assert_fails_closed(r: Result<Vec<Page>, String>, what: &str) {
        match r {
            Ok(pages) => panic!("{what}: opened ({} page(s)) but must fail", pages.len()),
            Err(e) => {
                assert!(!e.contains(SECRET), "{what}: error leaks plaintext: {e}");
                assert!(["wrong password", "damaged lock", NEWER].contains(&e.as_str()), "{what}: unexpected error {e:?}");
            }
        }
    }

    /// Unlock exactly like `locks::unlock_worker`: the key follows the lock's own `v` and salt.
    fn unlock(password: &str, section_id: u64, lock: &Lock) -> Result<Vec<Page>, String> {
        open(&derive_key(password, &lock.salt, lock.v)?, section_id, lock)
    }

    fn with_data(lock: &Lock, data: &[u8]) -> Lock {
        Lock { data: b64().encode(data), ..lock.clone() }
    }

    fn raw(field: &str) -> Vec<u8> {
        b64().decode(field).unwrap()
    }

    #[test]
    fn fixtures_open_with_the_right_password() {
        let (_, l1) = v1_fixture();
        assert_eq!(unlock(PW, SID, &l1).unwrap()[0].title, SECRET);
        let (_, l0) = v0_fixture();
        assert_eq!(unlock(PW, SID, &l0).unwrap()[0].title, SECRET);
    }

    #[test]
    fn wrong_passwords_fail_closed() {
        let (_, l1) = v1_fixture();
        let (_, l0) = v0_fixture();
        let near_misses = [
            "",
            " ",
            "correct horse battery stapl",
            "correct horse battery staple ",
            " correct horse battery staple",
            "Correct horse battery staple",
            "correct horse battery staplf",
            "correct\u{a0}horse battery staple",
        ];
        for pw in near_misses {
            assert_fails_closed(unlock(pw, SID, &l1), &format!("v1 with {pw:?}"));
            assert_fails_closed(unlock(pw, SID, &l0), &format!("v0 with {pw:?}"));
        }
        // Trailing NUL bytes: Argon2id (v1) tells them apart.
        let nul = "correct horse battery staple\0";
        assert_fails_closed(unlock(nul, SID, &l1), "v1 with trailing NUL");
        // Known PBKDF2-HMAC property, kept here so it stays a documented fact, not a surprise: HMAC zero-pads
        // keys shorter than its 64-byte block, so `pw` and `pw\0` derive the same v0 key. Legacy v0 vaults are
        // re-sealed as v1 on their first unlock, which ends this.
        assert!(unlock(nul, SID, &l0).is_ok(), "PBKDF2-HMAC equivalence changed: revisit this test");
        // the right password under the other KDF is a different key too
        assert_fails_closed(open(&derive_key(PW, &l1.salt, V_PBKDF2).unwrap(), SID, &l1), "v1 with PBKDF2 key");
        assert_fails_closed(open(&derive_key(PW, &l0.salt, V_ARGON2).unwrap(), SID, &l0), "v0 with Argon2 key");
        // a key for another salt (same password) doesn't open it either
        assert_fails_closed(open(&key(PW, &new_salt().unwrap()).unwrap(), SID, &l1), "v1 with other salt's key");
    }

    #[test]
    fn every_ciphertext_and_tag_bit_flip_is_rejected() {
        for (k, lock) in [v1_fixture(), v0_fixture()] {
            let data = raw(&lock.data);
            assert!(data.len() > 16, "ciphertext plus 16-byte tag");
            for i in 0..data.len() {
                for bit in 0..8 {
                    let mut d = data.clone();
                    d[i] ^= 1 << bit;
                    assert_fails_closed(open(&k, SID, &with_data(&lock, &d)), &format!("v{} byte {i} bit {bit}", lock.v));
                }
            }
            let mut longer = data.clone();
            longer.push(0);
            assert_fails_closed(open(&k, SID, &with_data(&lock, &longer)), "appended byte");
            let mut swapped = data.clone();
            swapped.swap(0, data.len() - 1);
            assert_fails_closed(open(&k, SID, &with_data(&lock, &swapped)), "swapped bytes");
        }
    }

    #[test]
    fn tampered_nonce_is_rejected() {
        for (k, lock) in [v1_fixture(), v0_fixture()] {
            let nonce = raw(&lock.nonce);
            for i in 0..nonce.len() {
                let mut n = nonce.clone();
                n[i] ^= 0x01;
                let l = Lock { nonce: b64().encode(&n), ..lock.clone() };
                assert_fails_closed(open(&k, SID, &l), &format!("v{} nonce byte {i}", lock.v));
            }
            let other = Lock { nonce: b64().encode(random::<12>().unwrap()), ..lock.clone() };
            assert_fails_closed(open(&k, SID, &other), "fresh random nonce");
        }
    }

    #[test]
    fn tampered_aad_is_rejected() {
        let (k, lock) = v1_fixture();
        // section id: moved to another section, off by one, high bit, extremes
        for sid in [SID + 1, SID - 1, SID ^ (1 << 63), 0, u64::MAX] {
            assert_fails_closed(open(&k, sid, &lock), &format!("section id {sid}"));
        }
        // salt is bound as stored text: a different salt, or the same bytes written differently, fails
        let salt_variants =
            [new_salt().unwrap(), format!("{} ", lock.salt), lock.salt.trim_end_matches('=').to_string(), lock.salt.to_lowercase(), String::new()];
        for salt in salt_variants {
            if salt == lock.salt {
                continue;
            }
            assert_fails_closed(open(&k, SID, &Lock { salt: salt.clone(), ..lock.clone() }), &format!("salt {salt:?}"));
        }
        // the same ciphertext sealed for section SID can't be replayed into section SID+1 even with a
        // matching salt: seal a second section under the same key and swap the bodies
        let other = seal(&k, SID + 1, &lock.salt, &[Page::new("other")]).unwrap();
        let spliced = Lock { data: other.data.clone(), nonce: other.nonce.clone(), ..lock.clone() };
        assert_eq!(open(&k, SID + 1, &spliced).unwrap()[0].title, "other", "control: valid where it was sealed");
        assert_fails_closed(open(&k, SID, &spliced), "ciphertext spliced from another section");
    }

    #[test]
    fn truncated_lock_is_rejected() {
        for (k, lock) in [v1_fixture(), v0_fixture()] {
            let data = raw(&lock.data);
            for n in 0..data.len() {
                assert_fails_closed(open(&k, SID, &with_data(&lock, &data[..n])), &format!("data cut to {n} bytes"));
            }
            // tag stripped / only the tag left
            assert_fails_closed(open(&k, SID, &with_data(&lock, &data[..data.len() - 16])), "no tag");
            assert_fails_closed(open(&k, SID, &with_data(&lock, &data[data.len() - 16..])), "only the tag");
            let nonce = raw(&lock.nonce);
            for n in 0..nonce.len() {
                let l = Lock { nonce: b64().encode(&nonce[..n]), ..lock.clone() };
                assert_eq!(open(&k, SID, &l).err().unwrap(), "damaged lock", "nonce cut to {n} bytes");
            }
            let mut long_nonce = nonce.clone();
            long_nonce.push(0);
            let l = Lock { nonce: b64().encode(&long_nonce), ..lock.clone() };
            assert_eq!(open(&k, SID, &l).err().unwrap(), "damaged lock", "13-byte nonce");
            // base64 itself cut mid-quantum or otherwise invalid
            for bad in [&lock.data[..lock.data.len() - 1], "!!!!", "A", &lock.data[1..]] {
                assert_fails_closed(open(&k, SID, &Lock { data: bad.to_string(), ..lock.clone() }), &format!("data b64 {bad:?}"));
            }
            assert_eq!(open(&k, SID, &Lock { nonce: "%%%%".into(), ..lock.clone() }).err().unwrap(), "damaged lock");
        }
    }

    #[test]
    fn truncated_lock_json_never_parses() {
        // a lock as written to disk / synced; every prefix of it is rejected by the parser
        let (_, lock) = v1_fixture();
        let json = serde_json::to_string(&lock).unwrap();
        for n in 0..json.len() {
            assert!(serde_json::from_str::<Lock>(&json[..n]).is_err(), "prefix of {n} bytes parsed");
        }
        assert_eq!(serde_json::from_str::<Lock>(&json).unwrap(), lock);
        // a lock missing a required field doesn't parse either
        for field in ["salt", "nonce", "data"] {
            let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
            v.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<Lock>(v).is_err(), "lock without {field} parsed");
        }
    }

    #[test]
    fn downgrade_from_v1_to_v0_is_rejected() {
        let (k, lock) = v1_fixture();
        let down = Lock { v: V_PBKDF2, ..lock.clone() };
        // what unlocking does: derive the key the (forged) label asks for -> PBKDF2 key, empty AAD
        assert_fails_closed(unlock(PW, SID, &down), "v relabelled 0, key per label");
        // even holding the real Argon2 key: the AAD bound v = 1, so an empty AAD fails authentication
        assert_fails_closed(open(&k, SID, &down), "v relabelled 0, real key");
        // `v` defaults to 0 when missing: deleting the field is the same downgrade and fails the same way
        let mut v: serde_json::Value = serde_json::to_value(&lock).unwrap();
        v.as_object_mut().unwrap().remove("v");
        let stripped: Lock = serde_json::from_value(v).unwrap();
        assert_eq!(stripped.v, V_PBKDF2);
        assert_fails_closed(unlock(PW, SID, &stripped), "v field deleted, key per label");
        assert_fails_closed(open(&k, SID, &stripped), "v field deleted, real key");
        // and the reverse: a legacy v0 body relabelled v1 doesn't open as v1
        let (k0, l0) = v0_fixture();
        let up = Lock { v: V_ARGON2, ..l0 };
        assert_fails_closed(unlock(PW, SID, &up), "v0 relabelled 1, key per label");
        assert_fails_closed(open(&k0, SID, &up), "v0 relabelled 1, real key");
    }

    #[test]
    fn unknown_future_versions_are_refused() {
        let (k, lock) = v1_fixture();
        for v in [2u8, 3, 0x7f, 0x80, u8::MAX] {
            let l = Lock { v, ..lock.clone() };
            assert_eq!(open(&k, SID, &l).err().unwrap(), NEWER, "v = {v}");
            assert_eq!(derive_key(PW, &lock.salt, v).err().as_deref(), Some(NEWER), "derive_key v = {v}");
        }
    }

    #[test]
    fn authentic_but_malformed_plaintext_does_not_leak_into_the_error() {
        // correct key + valid tag, but the sealed bytes aren't a page list: the message must not quote them
        let (k, lock) = v1_fixture();
        let nonce = random::<12>().unwrap();
        let mut body = format!("{{\"not pages\": \"{SECRET}\"}}").into_bytes();
        let lk = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, k.as_bytes()).unwrap());
        let aad = aad_v1(SID, &lock.salt, V_ARGON2);
        lk.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(&aad), &mut body).unwrap();
        let l = Lock { nonce: b64().encode(nonce), data: b64().encode(&body), ..lock };
        assert_eq!(open(&k, SID, &l).err().unwrap(), "damaged lock");
    }

    // ---- Memory hygiene: one scrubbable copy of a key, plain text never in a reallocated buffer. ----

    #[test]
    fn key_bytes_stay_put_when_the_key_moves() {
        // The containers keys live in (the open-section map, the attachment key ring, channel messages)
        // move their elements when they grow. A key whose bytes were inline would leave a copy behind at
        // every move; a heap-pinned key's bytes never move, so its destructor scrubs the only copy.
        let salt = new_salt().unwrap();
        let k = key(PW, &salt).unwrap();
        let (at, want) = (k.as_bytes().as_ptr(), *k.as_bytes());
        let mut ring: Vec<Key> = Vec::with_capacity(1);
        ring.push(k);
        for i in 0..1000u32 {
            ring.push(Key::from_bytes([(i % 251) as u8; 32]));
        }
        assert!(ring.capacity() > 1, "the vector reallocated");
        assert_eq!(ring[0].as_bytes().as_ptr(), at, "Vec growth moved the key bytes");
        let mut map = std::collections::HashMap::with_capacity(1);
        map.insert(0u64, ring.swap_remove(0));
        for i in 1..1000u64 {
            map.insert(i, Key::from_bytes([1; 32]));
        }
        assert_eq!(map[&0].as_bytes().as_ptr(), at, "HashMap rehash moved the key bytes");
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(map.remove(&0).unwrap()).unwrap();
        let back = std::thread::spawn(move || rx.recv().unwrap()).join().unwrap();
        assert_eq!(back.as_bytes().as_ptr(), at, "sending moved the key bytes");
        assert_eq!(*back.as_bytes(), want);
    }

    #[test]
    fn keys_scrub_clone_and_never_print() {
        let salt = new_salt().unwrap();
        let mut k = key(PW, &salt).unwrap();
        let c = k.clone();
        assert_ne!(c.as_bytes().as_ptr(), k.as_bytes().as_ptr(), "a clone is its own copy");
        assert_eq!(c.as_bytes(), k.as_bytes());
        assert_ne!(*k.as_bytes(), [0u8; 32]);
        k.zeroize();
        assert_eq!(*k.as_bytes(), [0u8; 32], "zeroize scrubs the bytes in place");
        assert_ne!(*c.as_bytes(), [0u8; 32], "and leaves the clone alone");
        let shown = format!("{c:?}");
        assert_eq!(shown, "Key(<redacted>)");
        // a key derived with the scrubbed Argon2 working memory is the same key as before the change
        let known = derive_key("hunter22", "AAAAAAAAAAAAAAAAAAAAAA==", V_ARGON2).unwrap();
        let mut a2 = [0u8; 32];
        Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(ARGON2_M_KIB, ARGON2_T_COST, ARGON2_P_COST, Some(32)).unwrap())
            .hash_password_into(b"hunter22", &[0u8; 16], &mut a2)
            .unwrap();
        assert_eq!(*known.as_bytes(), a2, "Argon2id output unchanged by using our own memory");
    }

    #[test]
    fn page_json_is_built_without_reallocating() {
        // big enough that `serde_json::to_vec` would double its buffer several times
        let mut pages = vec![Page::new(SECRET)];
        for i in 0..200 {
            pages.push(Page::new(&format!("{SECRET} page {i} {}", "x".repeat(i))));
        }
        let want = serde_json::to_vec(&pages).unwrap();
        let got = plain_json(&pages).unwrap();
        assert_eq!(&got[..], &want[..]);
        // the capacity it was created with, untouched: room for the JSON and the tag, nothing more
        assert_eq!(got.capacity(), want.len() + AES_256_GCM.tag_len(), "the buffer grew (a plain copy was freed unscrubbed)");
        // and sealing appends the tag without growing it either
        let (k, _) = v1_fixture();
        let lock = seal(&k, SID, &new_salt().unwrap(), &pages).unwrap();
        assert_eq!(raw(&lock.data).len(), want.len() + AES_256_GCM.tag_len());
    }
}
