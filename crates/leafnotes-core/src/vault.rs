//! Locked sections: pages are encrypted with AES-256-GCM.
//! - `v = 1` (current): Argon2id + AES-256-GCM with AAD binding `section_id || salt || v`. The Argon2id
//!   cost (memory, passes, lanes) and the KDF version are stored in the lock's `kdf` header
//!   (`kdf_v`, `m_kib`, `t_cost`, `p_cost`), so the cost can be raised later and old locks still open.
//!   A `v = 1` lock without a header (written before 0.5.0) means the original 19 MiB / t=2 / p=1.
//! - `v = 0` (legacy): PBKDF2-HMAC-SHA256 (300,000 rounds) + AES-256-GCM with empty AAD (decrypted for backward
//!   compatibility and transparently upgraded to `v = 1` on unlock).
//!
//! The header isn't part of the AAD on purpose: an app from before 0.5.0 builds the AAD without it and
//! must still open a lock that uses the original parameters. Tampering with the header changes the
//! derived key, so the AES-GCM tag fails: the header is authenticated through the key it produces.
//! Because the header comes from a synced file, its values are range-checked before any memory is
//! allocated. Keys and plaintext buffers are zeroized on drop.
use crate::error::VaultError;
use crate::model::{KdfParams, Lock, Page};
use aes_gcm::aead::{AeadInOut, KeyInit};
use aes_gcm::Aes256Gcm;
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use std::num::NonZeroU32;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub const V_PBKDF2: u8 = 0;
pub const V_ARGON2: u8 = 1;
/// `kdf_v` 1: Argon2id, version 0x13, 32-byte output.
pub const KDF_ARGON2ID_V1: u8 = 1;

const PBKDF2_ROUNDS: u32 = 300_000;

/// Largest cost a header may ask for: 256 MiB, 16 passes, 16 lanes. A synced file that wants more is refused.
const MAX_M_KIB: u32 = 256 * 1024;
const MAX_T_COST: u32 = 16;
const MAX_P_COST: u32 = 16;

impl KdfParams {
    /// What new locks use: OWASP mobile-safe Argon2id, 19 MiB, 2 passes, 1 lane.
    pub const CURRENT: KdfParams = KdfParams { kdf_v: KDF_ARGON2ID_V1, m_kib: 19 * 1024, t_cost: 2, p_cost: 1 };
    /// What a `v = 1` lock without a header was made with (apps before 0.5.0 never wrote a header).
    pub const LEGACY_V1: KdfParams = KdfParams::CURRENT;

    /// Refuse values that are zero, would use absurd memory or time, or that Argon2 itself rejects.
    pub fn validate(&self) -> Result<(), VaultError> {
        if self.kdf_v != KDF_ARGON2ID_V1 {
            return Err(VaultError::Newer);
        }
        let bad = |what: &str| Err(VaultError::KdfParams(what.to_string()));
        if self.p_cost == 0 || self.p_cost > MAX_P_COST {
            return bad("lanes");
        }
        if self.t_cost == 0 || self.t_cost > MAX_T_COST {
            return bad("passes");
        }
        if self.m_kib < 8 * self.p_cost || self.m_kib > MAX_M_KIB {
            return bad("memory");
        }
        Ok(())
    }

    /// True when these settings are cheaper than `other` in memory or passes (so worth re-deriving).
    pub fn weaker_than(&self, other: &KdfParams) -> bool {
        self.m_kib < other.m_kib || self.t_cost < other.t_cost
    }
}

/// 256-bit symmetric key that scrubs itself from memory when dropped. It remembers the KDF settings
/// it was derived with, so sealing writes the matching header.
///
/// The bytes live in their own heap allocation and are derived straight into it, so there is
/// exactly one copy: moving a `Key` (into a `HashMap` that rehashes, a `Vec` that grows, a channel,
/// out of a function) moves only the pointer. With the bytes inline, every such move would leave a
/// copy of the key behind in memory that no destructor ever scrubs.
pub struct Key {
    bytes: Box<[u8; 32]>,
    kdf: Option<KdfParams>,
}

impl Key {
    /// All zero, to be filled in place by a KDF.
    fn zeroed(kdf: Option<KdfParams>) -> Key {
        Key { bytes: Box::new([0u8; 32]), kdf }
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.bytes
    }

    /// The Argon2id settings this key came from (`None` for the legacy PBKDF2 key).
    pub fn kdf(&self) -> Option<KdfParams> {
        self.kdf
    }

    /// Filled in place by a KDF, with the settings it used (`None`: not a section key).
    fn derive_into<E>(kdf: Option<KdfParams>, fill: impl FnOnce(&mut [u8; 32]) -> Result<(), E>) -> Result<Key, E> {
        let mut k = Key::zeroed(kdf);
        fill(&mut k.bytes)?;
        Ok(k)
    }

    /// Filled in place by a KDF that isn't a section's (attachment file keys, see attach.rs).
    pub(crate) fn derive_with<E>(fill: impl FnOnce(&mut [u8; 32]) -> Result<(), E>) -> Result<Key, E> {
        Key::derive_into(None, fill)
    }

    /// A section key from bytes the caller already holds (tests): it seals with today's KDF header. The
    /// caller's copy is the caller's to scrub.
    #[cfg(any(test, feature = "test-support"))]
    pub fn from_bytes(b: [u8; 32]) -> Key {
        Key { bytes: Box::new(b), kdf: Some(KdfParams::CURRENT) }
    }
}

impl Clone for Key {
    fn clone(&self) -> Key {
        // copied heap to heap: no stack temporary
        let mut k = Key::zeroed(self.kdf);
        k.bytes.copy_from_slice(&self.bytes[..]);
        k
    }
}

impl Zeroize for Key {
    fn zeroize(&mut self) {
        (*self.bytes).zeroize();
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

/// Length of the AES-GCM tag, appended to the ciphertext.
#[doc(hidden)]
pub const TAG_LEN: usize = 16;

/// AES-256-GCM under `key`. The cipher holds the AES round keys and the GHASH key: both are scrubbed
/// when it is dropped (RustCrypto's `zeroize` feature; `ring`'s `LessSafeKey` left them in memory), so
/// let it go out of scope as soon as the work is done.
#[doc(hidden)]
pub fn cipher(key: &Key) -> Aes256Gcm {
    Aes256Gcm::new(key.as_bytes().into())
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn random<const N: usize>() -> Result<[u8; N], VaultError> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| VaultError::Random(e.to_string()))?;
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

/// Derive a 256-bit key with explicit Argon2id settings (validated first).
pub fn derive_key_with(password: &str, salt_b64: &str, params: &KdfParams) -> Result<Key, VaultError> {
    params.validate()?;
    let salt = b64().decode(salt_b64)?;
    let p = Params::new(params.m_kib, params.t_cost, params.p_cost, Some(32)).map_err(|e| VaultError::Kdf(e.to_string()))?;
    let a2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, p.clone());
    // Our own working memory, scrubbed when dropped: `hash_password_into` frees its blocks unscrubbed,
    // and its last block is one BLAKE2b away from the key. (`Block: Zeroize` needs argon2's `zeroize`
    // feature, see Cargo.toml; that feature also scrubs argon2's own temporaries.) The header's cost is
    // range-checked by `validate` above, so this allocation is bounded.
    let mut memory = Zeroizing::new(vec![argon2::Block::default(); p.block_count()]);
    Key::derive_into(Some(*params), |k| {
        a2.hash_password_into_with_memory(password.as_bytes(), &salt, k, &mut memory[..]).map_err(|e| VaultError::Kdf(e.to_string()))
    })
}

/// Derive a 256-bit key for lock version `v` (`0` = PBKDF2 legacy, `1` = Argon2id with the original
/// parameters). Prefer [`unlock_key`], which also honours a lock's `kdf` header.
pub fn derive_key(password: &str, salt_b64: &str, v: u8) -> Result<Key, VaultError> {
    match v {
        V_PBKDF2 => {
            let salt = b64().decode(salt_b64)?;
            let rounds = NonZeroU32::new(PBKDF2_ROUNDS).ok_or_else(|| VaultError::Kdf("no PBKDF2 rounds".into()))?;
            Key::derive_into(None, |k| {
                ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, rounds, &salt, password.as_bytes(), k);
                Ok(())
            })
        }
        V_ARGON2 => derive_key_with(password, salt_b64, &KdfParams::LEGACY_V1),
        _ => Err(VaultError::Newer),
    }
}

/// What a lock's header says once it has been checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LockInfo {
    /// Lock version: [`V_PBKDF2`] or [`V_ARGON2`].
    pub v: u8,
    /// The Argon2id settings in force (`None` for a PBKDF2 lock).
    pub kdf: Option<KdfParams>,
}

/// Smallest and largest salt (decoded bytes) a lock may carry. Argon2 needs 8 or more.
const SALT_LEN: std::ops::RangeInclusive<usize> = 8..=1024;
/// AES-GCM tag, as base64 characters: a lock whose data is shorter holds nothing.
const MIN_DATA_B64: usize = 24;

/// Check a lock's header before any key is derived or anything is decrypted: the version, the
/// salt and nonce, the size of the data and the key-derivation settings. The header comes from a
/// file that may be damaged or tampered with, so this is where a lock that makes no sense is
/// refused (`Newer`, `KdfParams`, `Damaged`) cheaply, before it can cost memory or time.
pub fn inspect(lock: &Lock) -> Result<LockInfo, VaultError> {
    if lock.v > V_ARGON2 {
        return Err(VaultError::Newer);
    }
    let salt = b64().decode(&lock.salt).map_err(|_| VaultError::Damaged)?;
    if !SALT_LEN.contains(&salt.len()) {
        return Err(VaultError::Damaged);
    }
    let nonce = b64().decode(&lock.nonce).map_err(|_| VaultError::Damaged)?;
    if nonce.len() != 12 || lock.data.len() < MIN_DATA_B64 {
        return Err(VaultError::Damaged);
    }
    let kdf = match (lock.v, &lock.kdf) {
        (V_PBKDF2, None) => None,
        // a PBKDF2 lock has no Argon2id settings: a header that says otherwise is not one we wrote
        (V_PBKDF2, Some(_)) => return Err(VaultError::Damaged),
        (_, Some(p)) => {
            p.validate()?;
            Some(*p)
        }
        (_, None) => Some(KdfParams::LEGACY_V1),
    };
    Ok(LockInfo { v: lock.v, kdf })
}

/// The key that opens `lock`: derived with whatever the lock's header says (or the legacy settings).
pub fn unlock_key(password: &str, lock: &Lock) -> Result<Key, VaultError> {
    inspect(lock)?;
    match lock.v {
        V_PBKDF2 => derive_key(password, &lock.salt, V_PBKDF2),
        V_ARGON2 => derive_key_with(password, &lock.salt, &lock.kdf.unwrap_or(KdfParams::LEGACY_V1)),
        _ => Err(VaultError::Newer),
    }
}

/// Derive a current (`v = 1` Argon2id, [`KdfParams::CURRENT`]) key for a password and salt.
pub fn key(password: &str, salt_b64: &str) -> Result<Key, VaultError> {
    derive_key_with(password, salt_b64, &KdfParams::CURRENT)
}

/// A section key that was kept outside this process (wrapped by the Android key store for
/// fingerprint unlock) and handed back as raw bytes. It gets the KDF settings of `lock`, so sealing
/// writes the same header. `raw` is scrubbed whatever happens. Only `v = 1` locks: a legacy PBKDF2
/// key never seals, and is never kept.
pub fn restore_key(raw: &mut [u8], lock: &Lock) -> Result<Key, VaultError> {
    let res = (|| {
        let info = inspect(lock)?;
        if info.v != V_ARGON2 || raw.len() != 32 {
            return Err(VaultError::BadKey);
        }
        Key::derive_into(info.kdf, |k| {
            k.copy_from_slice(raw);
            Ok(())
        })
    })();
    raw.zeroize();
    res
}

/// A new 128-bit salt (once per locked section).
pub fn new_salt() -> Result<String, VaultError> {
    Ok(b64().encode(random::<16>()?))
}

/// The pages as JSON, in a buffer that is scrubbed when dropped and never reallocated while it holds
/// plain text: the exact size is measured first, then the JSON is written into a buffer that already
/// has room for it and for the AES-GCM tag. (`serde_json::to_vec` grows its buffer by doubling, and
/// every grow frees the previous, unscrubbed copy of the plain text.)
fn plain_json(pages: &[Page]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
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
    serde_json::to_writer(&mut n, pages)?;
    let mut out = Zeroizing::new(Vec::with_capacity(n.0 + TAG_LEN));
    serde_json::to_writer(&mut *out, pages)?;
    Ok(out)
}

/// Encrypt pages under `key` (`v = 1` with fresh nonce and AAD binding `section_id + salt + v`).
/// The lock records the key's KDF settings in its `kdf` header.
pub fn seal(key: &Key, section_id: u64, salt: &str, pages: &[Page]) -> Result<Lock, VaultError> {
    let kdf = key.kdf.ok_or(VaultError::NotSealable)?;
    let mut data = plain_json(pages)?;
    let nonce = random::<12>()?;
    let aad = aad_v1(section_id, salt, V_ARGON2);
    cipher(key).encrypt_in_place((&nonce).into(), &aad, &mut *data).map_err(|_| VaultError::Encrypt)?;
    Ok(Lock { v: V_ARGON2, salt: salt.to_string(), nonce: b64().encode(nonce), data: b64().encode(&*data), kdf: Some(kdf) })
}

/// Legacy `v = 0` seal (used only in tests to verify migration from older vaults).
#[cfg(any(test, feature = "test-support"))]
pub fn seal_v0_for_test(key: &Key, salt: &str, pages: &[Page]) -> Result<Lock, VaultError> {
    let mut data = plain_json(pages)?;
    let nonce = random::<12>()?;
    cipher(key).encrypt_in_place((&nonce).into(), &[], &mut *data).map_err(|_| VaultError::Encrypt)?;
    Ok(Lock { v: V_PBKDF2, salt: salt.to_string(), nonce: b64().encode(nonce), data: b64().encode(&*data), kdf: None })
}

/// Decrypt a locked section (supports `v = 0` legacy and `v = 1` Argon2id+AAD).
pub fn open(key: &Key, section_id: u64, lock: &Lock) -> Result<Vec<Page>, VaultError> {
    inspect(lock)?;
    let nonce: [u8; 12] = b64().decode(&lock.nonce).ok().and_then(|n| n.try_into().ok()).ok_or(VaultError::Damaged)?;
    let mut data = Zeroizing::new(b64().decode(&lock.data).map_err(|_| VaultError::Damaged)?);
    let aad_buf = if lock.v == V_ARGON2 { aad_v1(section_id, &lock.salt, lock.v) } else { Vec::new() };
    // in place; on success the tag is cut off, on failure `data` (scrubbed on drop) is thrown away
    cipher(key).decrypt_in_place((&nonce).into(), &aad_buf, &mut *data).map_err(|_| VaultError::WrongPassword)?;
    // Authenticated but not pages: say "damaged", never echo serde's message (it can quote the plaintext).
    serde_json::from_slice(&data).map_err(|_| VaultError::Damaged)
}

/// What an unlocked lock needs so it matches today's format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upgrade {
    /// Already current.
    None,
    /// A `v = 1` lock from before 0.5.0 whose settings are fine: just write the `kdf` header (same salt and key).
    AddHeader,
    /// A `v = 0` PBKDF2 lock, or Argon2id settings weaker than today's: derive a new key with a new salt.
    Rederive,
}

/// What [`upgrade_after_unlock`] should do for `lock`.
pub fn upgrade_needed(lock: &Lock) -> Upgrade {
    if lock.v == V_PBKDF2 {
        return Upgrade::Rederive;
    }
    match &lock.kdf {
        None => Upgrade::AddHeader,
        Some(p) if p.weaker_than(&KdfParams::CURRENT) => Upgrade::Rederive,
        Some(_) => Upgrade::None,
    }
}

/// After a successful unlock with `password`: the lock to save instead of `lock`, if it needs upgrading,
/// together with the salt and key now in force. `None` when `lock` is already current.
pub fn upgrade_after_unlock(password: &str, section_id: u64, lock: &Lock, key: &Key, pages: &[Page]) -> Result<Option<(String, Key, Lock)>, VaultError> {
    match upgrade_needed(lock) {
        Upgrade::None => Ok(None),
        Upgrade::AddHeader => {
            let new_lock = seal(key, section_id, &lock.salt, pages)?;
            Ok(Some((lock.salt.clone(), key.clone(), new_lock)))
        }
        Upgrade::Rederive => {
            let salt = new_salt()?;
            let new_key = self::key(password, &salt)?;
            let new_lock = seal(&new_key, section_id, &salt, pages)?;
            Ok(Some((salt, new_key, new_lock)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cheap Argon2id settings so tests that derive many keys stay quick.
    const CHEAP: KdfParams = KdfParams { kdf_v: KDF_ARGON2ID_V1, m_kib: 64, t_cost: 1, p_cost: 1 };
    const GOLDEN_PW: &str = "golden-pw";
    /// Written by the 0.4.1 code (no `kdf` header): section 42, one page titled "Golden" with id 7.
    const GOLDEN_V1_041: &str = r#"{"v":1,"salt":"AAECAwQFBgcICQoLDA0ODw==","nonce":"9HLh+/FmWANFR8Ut","data":"riQIfY7+edRcQ6SfMFvwcqeghVjIVxwrGbfvwZ+0MjC4Yr5itxUgRX3QS4imqLGha9wZBSBa9EV4sWo1srXjjDTZ4DZiUcz2eJVi5ffi8cgfpynKtg9U0mYhF//k5/fTlIgF3CpdrTK3QWjDB+k8w5xgp1VOJk0ANMQUfJG8wU2HtqTkWbaLedarBjPxCOLM/pwDoUxzRNF7HlU+Dw=="}"#;
    const GOLDEN_V0_041: &str = r#"{"v":0,"salt":"AAECAwQFBgcICQoLDA0ODw==","nonce":"k5QDLyt/yVatXQ7A","data":"+7VyLMMSN32/2gbr1/yI5S2IBf4vUrlg0H713r3we+aY+kjWBj+nuRshYF7FipNIc4P/9pfLGkuHmMUDKrD8y0tl+tFC/lAhYwLqR39JgodlCKAWXPNNJHwQbecN5h6AxBMCXk1+3P4pXBG01Kqnvkro8+ZfY2nPzdurHjtXMBgBhDQgwvH6DvSDew0RcpSR/0mr5gFmjVcyo/5q3w=="}"#;

    fn golden(json: &str) -> Lock {
        serde_json::from_str(json).expect("fixture parses")
    }
    fn titles(pages: &[Page]) -> Vec<&str> {
        pages.iter().map(|p| p.title.as_str()).collect()
    }

    #[test]
    fn a_key_kept_outside_comes_back_with_the_locks_settings_and_the_raw_copy_is_scrubbed() {
        let salt = new_salt().unwrap();
        let k = derive_key_with("pw", &salt, &CHEAP).unwrap();
        let pages = vec![Page::new("Kept")];
        let lock = seal(&k, 5, &salt, &pages).unwrap();
        let mut raw = k.as_bytes().to_vec();
        let back = restore_key(&mut raw, &lock).unwrap();
        assert!(raw.iter().all(|&b| b == 0), "the raw bytes are scrubbed");
        assert_eq!(back.kdf(), Some(CHEAP), "seals with the lock's own header");
        assert_eq!(titles(&open(&back, 5, &lock).unwrap()), ["Kept"]);
        let resealed = seal(&back, 5, &salt, &pages).unwrap();
        assert_eq!(resealed.kdf, lock.kdf);
        // the wrong length, a legacy lock, a damaged lock: refused, and still scrubbed
        let mut short = vec![7u8; 31];
        assert!(restore_key(&mut short, &lock).is_err());
        assert!(short.iter().all(|&b| b == 0));
        let legacy = seal_v0_for_test(&derive_key("pw", &salt, V_PBKDF2).unwrap(), &salt, &pages).unwrap();
        let mut raw = vec![1u8; 32];
        assert!(matches!(restore_key(&mut raw, &legacy), Err(VaultError::BadKey)));
        assert!(raw.iter().all(|&b| b == 0));
        let mut damaged = lock.clone();
        damaged.nonce = "x".into();
        let mut raw = vec![1u8; 32];
        assert!(restore_key(&mut raw, &damaged).is_err() && raw.iter().all(|&b| b == 0));
    }

    #[test]
    fn seals_and_opens() {
        let salt = new_salt().unwrap();
        let k = key("correct horse", &salt).unwrap();
        let pages = vec![Page::new("Diary"), Page::new("Plans")];
        let lock = seal(&k, 42, &salt, &pages).unwrap();
        assert_eq!(lock.v, V_ARGON2);
        assert!(!lock.data.contains("Diary"), "nothing readable in the saved form");
        let back = open(&k, 42, &lock).unwrap();
        assert_eq!(titles(&back), ["Diary", "Plans"]);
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

    #[test]
    fn new_locks_carry_the_kdf_header() {
        let salt = new_salt().unwrap();
        let lock = seal(&key("pw", &salt).unwrap(), 1, &salt, &[Page::new("A")]).unwrap();
        assert_eq!(lock.kdf, Some(KdfParams::CURRENT));
        let json = serde_json::to_value(&lock).unwrap();
        assert_eq!(json["kdf"], serde_json::json!({ "kdf_v": 1, "m_kib": 19456, "t_cost": 2, "p_cost": 1 }));
        let back: Lock = serde_json::from_value(json).unwrap();
        assert_eq!(back, lock, "the header survives saving and loading");
    }

    #[test]
    fn a_041_vault_opens_and_is_upgraded_in_place() {
        // a real v = 1 lock written by 0.4.1: no header
        let lock = golden(GOLDEN_V1_041);
        assert_eq!(lock.kdf, None);
        assert_eq!(upgrade_needed(&lock), Upgrade::AddHeader);
        let k = unlock_key(GOLDEN_PW, &lock).unwrap();
        assert_eq!(k.kdf(), Some(KdfParams::LEGACY_V1));
        let pages = open(&k, 42, &lock).unwrap();
        assert_eq!((titles(&pages), pages[0].id), (vec!["Golden"], 7));
        assert!(open(&unlock_key("nope", &lock).unwrap(), 42, &lock).is_err());
        // the upgrade keeps salt and key (cheap: no second Argon2 run) and adds the header
        let (salt, new_key, new_lock) = upgrade_after_unlock(GOLDEN_PW, 42, &lock, &k, &pages).unwrap().expect("needs a header");
        assert_eq!(salt, lock.salt);
        assert_eq!(new_lock.kdf, Some(KdfParams::LEGACY_V1));
        assert_eq!(open(&new_key, 42, &new_lock).unwrap()[0].title, "Golden");
        assert_eq!(open(&unlock_key(GOLDEN_PW, &new_lock).unwrap(), 42, &new_lock).unwrap()[0].id, 7);
        assert_eq!(upgrade_needed(&new_lock), Upgrade::None);
        assert!(upgrade_after_unlock(GOLDEN_PW, 42, &new_lock, &new_key, &pages).unwrap().is_none());
    }

    #[test]
    fn a_041_pbkdf2_vault_is_rederived_with_a_header() {
        let lock = golden(GOLDEN_V0_041);
        assert_eq!(upgrade_needed(&lock), Upgrade::Rederive);
        let k = unlock_key(GOLDEN_PW, &lock).unwrap();
        assert_eq!(k.kdf(), None);
        let pages = open(&k, 42, &lock).unwrap();
        assert_eq!(pages[0].title, "Golden");
        let (salt, new_key, new_lock) = upgrade_after_unlock(GOLDEN_PW, 42, &lock, &k, &pages).unwrap().expect("upgrade");
        assert_ne!(salt, lock.salt, "a new salt");
        assert_eq!((new_lock.v, new_lock.kdf), (V_ARGON2, Some(KdfParams::CURRENT)));
        assert_eq!(open(&new_key, 42, &new_lock).unwrap()[0].title, "Golden");
    }

    #[test]
    fn the_header_picks_the_parameters() {
        let salt = new_salt().unwrap();
        let k = derive_key_with("pw", &salt, &CHEAP).unwrap();
        let lock = seal(&k, 5, &salt, &[Page::new("Cheap")]).unwrap();
        assert_eq!(lock.kdf, Some(CHEAP));
        // a newer lock with other settings is opened with its own settings, not today's
        let reopened = unlock_key("pw", &lock).unwrap();
        assert_eq!(reopened.kdf(), Some(CHEAP));
        assert_eq!(open(&reopened, 5, &lock).unwrap()[0].title, "Cheap");
        // …and since they're weaker than today's, an unlock moves them up
        assert_eq!(upgrade_needed(&lock), Upgrade::Rederive);
        let (_, nk, nl) = upgrade_after_unlock("pw", 5, &lock, &reopened, &[Page::new("Cheap")]).unwrap().expect("upgrade");
        assert_eq!(nl.kdf, Some(KdfParams::CURRENT));
        assert_eq!(open(&nk, 5, &nl).unwrap()[0].title, "Cheap");
        // stronger-than-today settings are kept as they are
        let strong = KdfParams { m_kib: 32 * 1024, t_cost: 3, ..KdfParams::CURRENT };
        let mut l2 = lock.clone();
        l2.kdf = Some(strong);
        assert_eq!(upgrade_needed(&l2), Upgrade::None);
    }

    #[test]
    fn a_changed_header_cannot_open_the_lock() {
        let salt = new_salt().unwrap();
        let lock = seal(&derive_key_with("pw", &salt, &CHEAP).unwrap(), 5, &salt, &[Page::new("X")]).unwrap();
        let mut forged = lock.clone();
        forged.kdf = Some(KdfParams { t_cost: 2, ..CHEAP });
        let k = unlock_key("pw", &forged).unwrap();
        assert!(matches!(open(&k, 5, &forged), Err(VaultError::WrongPassword)), "other settings, other key, no match");
    }

    #[test]
    fn hostile_headers_are_refused_before_any_work() {
        let salt = new_salt().unwrap();
        let mut lock = seal(&derive_key_with("pw", &salt, &CHEAP).unwrap(), 5, &salt, &[Page::new("X")]).unwrap();
        for bad in [
            KdfParams { m_kib: u32::MAX, ..CHEAP },
            KdfParams { m_kib: MAX_M_KIB + 1, ..CHEAP },
            KdfParams { m_kib: 0, ..CHEAP },
            KdfParams { m_kib: 7, ..CHEAP },
            KdfParams { t_cost: 0, ..CHEAP },
            KdfParams { t_cost: MAX_T_COST + 1, ..CHEAP },
            KdfParams { p_cost: 0, ..CHEAP },
            KdfParams { p_cost: MAX_P_COST + 1, ..CHEAP },
        ] {
            lock.kdf = Some(bad);
            assert!(matches!(unlock_key("pw", &lock), Err(VaultError::KdfParams(_))), "{bad:?}");
        }
        // a KDF this app doesn't know is "from a newer version", not a wrong password
        lock.kdf = Some(KdfParams { kdf_v: 2, ..CHEAP });
        assert!(matches!(unlock_key("pw", &lock), Err(VaultError::Newer)));
        lock.kdf = None;
        lock.v = 2;
        assert!(matches!(unlock_key("pw", &lock), Err(VaultError::Newer)));
        assert!(matches!(open(&derive_key_with("pw", &salt, &CHEAP).unwrap(), 5, &lock), Err(VaultError::Newer)));
    }

    #[test]
    fn older_apps_ignore_the_header() {
        // what a 0.4.1 reader looks like: it only knows these four fields
        #[derive(serde::Deserialize)]
        struct OldLock {
            v: u8,
            salt: String,
            nonce: String,
            data: String,
        }
        let salt = new_salt().unwrap();
        let lock = seal(&key("pw", &salt).unwrap(), 1, &salt, &[Page::new("A")]).unwrap();
        let old: OldLock = serde_json::from_str(&serde_json::to_string(&lock).unwrap()).unwrap();
        assert_eq!((old.v, old.salt, old.nonce, old.data), (lock.v, lock.salt, lock.nonce, lock.data));
    }

    #[test]
    fn a_pbkdf2_key_never_seals() {
        let salt = new_salt().unwrap();
        let k0 = derive_key("pw", &salt, V_PBKDF2).unwrap();
        assert!(matches!(seal(&k0, 1, &salt, &[Page::new("A")]), Err(VaultError::NotSealable)));
    }

    #[test]
    fn errors_keep_their_old_wording() {
        assert_eq!(String::from(VaultError::WrongPassword), "wrong password");
        assert_eq!(VaultError::Damaged.to_string(), "damaged lock");
        assert_eq!(VaultError::Newer.to_string(), "This locked section was encrypted by a newer version of Leaf Notes.");
        let salt = new_salt().unwrap();
        let lock = Lock { v: 1, salt, nonce: "!!".into(), data: String::new(), kdf: None };
        let k = derive_key_with("pw", &lock.salt, &CHEAP).unwrap();
        assert!(matches!(open(&k, 1, &lock), Err(VaultError::Damaged)));
        assert!(matches!(derive_key("pw", "***not base64***", V_ARGON2), Err(VaultError::Salt(_))));
    }
}

#[cfg(test)]
mod tamper_and_hygiene_tests {
    use super::*;
    use zeroize::Zeroize;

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
    fn assert_fails_closed(r: Result<Vec<Page>, VaultError>, what: &str) {
        match r {
            Ok(pages) => panic!("{what}: opened ({} page(s)) but must fail", pages.len()),
            Err(e) => {
                let e = e.to_string();
                assert!(!e.contains(SECRET), "{what}: error leaks plaintext: {e}");
                assert!(["wrong password", "damaged lock", NEWER].contains(&e.as_str()), "{what}: unexpected error {e:?}");
            }
        }
    }

    /// Unlock exactly like `locks::unlock_worker`: the key follows the lock's own `v` and salt.
    fn unlock(password: &str, section_id: u64, lock: &Lock) -> Result<Vec<Page>, VaultError> {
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
                assert_eq!(open(&k, SID, &l).err().unwrap().to_string(), "damaged lock", "nonce cut to {n} bytes");
            }
            let mut long_nonce = nonce.clone();
            long_nonce.push(0);
            let l = Lock { nonce: b64().encode(&long_nonce), ..lock.clone() };
            assert_eq!(open(&k, SID, &l).err().unwrap().to_string(), "damaged lock", "13-byte nonce");
            // base64 itself cut mid-quantum or otherwise invalid
            for bad in [&lock.data[..lock.data.len() - 1], "!!!!", "A", &lock.data[1..]] {
                assert_fails_closed(open(&k, SID, &Lock { data: bad.to_string(), ..lock.clone() }), &format!("data b64 {bad:?}"));
            }
            assert_eq!(open(&k, SID, &Lock { nonce: "%%%%".into(), ..lock.clone() }).err().unwrap().to_string(), "damaged lock");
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
            assert_eq!(open(&k, SID, &l).err().unwrap().to_string(), NEWER, "v = {v}");
            assert_eq!(derive_key(PW, &lock.salt, v).err().map(|e| e.to_string()).as_deref(), Some(NEWER), "derive_key v = {v}");
        }
    }

    #[test]
    fn authentic_but_malformed_plaintext_does_not_leak_into_the_error() {
        // correct key + valid tag, but the sealed bytes aren't a page list: the message must not quote them
        let (k, lock) = v1_fixture();
        let nonce = random::<12>().unwrap();
        let mut body = format!("{{\"not pages\": \"{SECRET}\"}}").into_bytes();
        let aad = aad_v1(SID, &lock.salt, V_ARGON2);
        cipher(&k).encrypt_in_place((&nonce).into(), &aad, &mut body).unwrap();
        let l = Lock { nonce: b64().encode(nonce), data: b64().encode(&body), ..lock };
        assert_eq!(open(&k, SID, &l).err().unwrap().to_string(), "damaged lock");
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
        Argon2::new(
            Algorithm::Argon2id,
            Version::V0x13,
            Params::new(KdfParams::CURRENT.m_kib, KdfParams::CURRENT.t_cost, KdfParams::CURRENT.p_cost, Some(32)).unwrap(),
        )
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
        assert_eq!(got.capacity(), want.len() + TAG_LEN, "the buffer grew (a plain copy was freed unscrubbed)");
        // and sealing appends the tag without growing it either
        let (k, _) = v1_fixture();
        let lock = seal(&k, SID, &new_salt().unwrap(), &pages).unwrap();
        assert_eq!(raw(&lock.data).len(), want.len() + TAG_LEN);
    }
}
