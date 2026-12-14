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
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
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
    pub const CURRENT: KdfParams = KdfParams {
        kdf_v: KDF_ARGON2ID_V1,
        m_kib: 19 * 1024,
        t_cost: 2,
        p_cost: 1,
    };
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
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Key {
    bytes: [u8; 32],
    #[zeroize(skip)]
    kdf: Option<KdfParams>,
}

impl Key {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.bytes
    }
    /// The Argon2id settings this key came from (`None` for the legacy PBKDF2 key).
    pub fn kdf(&self) -> Option<KdfParams> {
        self.kdf
    }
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
pub fn derive_key_with(
    password: &str,
    salt_b64: &str,
    params: &KdfParams,
) -> Result<Key, VaultError> {
    params.validate()?;
    let salt = b64().decode(salt_b64)?;
    let p = Params::new(params.m_kib, params.t_cost, params.p_cost, Some(32))
        .map_err(|e| VaultError::Kdf(e.to_string()))?;
    let mut k = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, p)
        .hash_password_into(password.as_bytes(), &salt, &mut k)
        .map_err(|e| VaultError::Kdf(e.to_string()))?;
    Ok(Key {
        bytes: k,
        kdf: Some(*params),
    })
}

/// Derive a 256-bit key for lock version `v` (`0` = PBKDF2 legacy, `1` = Argon2id with the original
/// parameters). Prefer [`unlock_key`], which also honours a lock's `kdf` header.
pub fn derive_key(password: &str, salt_b64: &str, v: u8) -> Result<Key, VaultError> {
    match v {
        V_PBKDF2 => {
            let salt = b64().decode(salt_b64)?;
            let rounds = NonZeroU32::new(PBKDF2_ROUNDS)
                .ok_or_else(|| VaultError::Kdf("no PBKDF2 rounds".into()))?;
            let mut k = [0u8; 32];
            ring::pbkdf2::derive(
                ring::pbkdf2::PBKDF2_HMAC_SHA256,
                rounds,
                &salt,
                password.as_bytes(),
                &mut k,
            );
            Ok(Key {
                bytes: k,
                kdf: None,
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
        V_ARGON2 => derive_key_with(
            password,
            &lock.salt,
            &lock.kdf.unwrap_or(KdfParams::LEGACY_V1),
        ),
        _ => Err(VaultError::Newer),
    }
}

/// Derive a current (`v = 1` Argon2id, [`KdfParams::CURRENT`]) key for a password and salt.
pub fn key(password: &str, salt_b64: &str) -> Result<Key, VaultError> {
    derive_key_with(password, salt_b64, &KdfParams::CURRENT)
}

/// A new 128-bit salt (once per locked section).
pub fn new_salt() -> Result<String, VaultError> {
    Ok(b64().encode(random::<16>()?))
}

/// Encrypt pages under `key` (`v = 1` with fresh nonce and AAD binding `section_id + salt + v`).
/// The lock records the key's KDF settings in its `kdf` header.
pub fn seal(key: &Key, section_id: u64, salt: &str, pages: &[Page]) -> Result<Lock, VaultError> {
    let kdf = key.kdf.ok_or(VaultError::NotSealable)?;
    let mut data = Zeroizing::new(serde_json::to_vec(pages)?);
    let nonce = random::<12>()?;
    let k = LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, key.as_bytes()).map_err(|_| VaultError::BadKey)?,
    );
    let aad = aad_v1(section_id, salt, V_ARGON2);
    k.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(&aad),
        &mut *data,
    )
    .map_err(|_| VaultError::Encrypt)?;
    Ok(Lock {
        v: V_ARGON2,
        salt: salt.to_string(),
        nonce: b64().encode(nonce),
        data: b64().encode(&*data),
        kdf: Some(kdf),
    })
}

/// Legacy `v = 0` seal (used only in tests to verify migration from older vaults).
#[cfg(any(test, feature = "test-support"))]
pub fn seal_v0_for_test(key: &Key, salt: &str, pages: &[Page]) -> Result<Lock, VaultError> {
    let mut data = Zeroizing::new(serde_json::to_vec(pages)?);
    let nonce = random::<12>()?;
    let k = LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, key.as_bytes()).map_err(|_| VaultError::BadKey)?,
    );
    k.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::empty(),
        &mut *data,
    )
    .map_err(|_| VaultError::Encrypt)?;
    Ok(Lock {
        v: V_PBKDF2,
        salt: salt.to_string(),
        nonce: b64().encode(nonce),
        data: b64().encode(&*data),
        kdf: None,
    })
}

/// Decrypt a locked section (supports `v = 0` legacy and `v = 1` Argon2id+AAD).
pub fn open(key: &Key, section_id: u64, lock: &Lock) -> Result<Vec<Page>, VaultError> {
    inspect(lock)?;
    let nonce: [u8; 12] = b64()
        .decode(&lock.nonce)
        .ok()
        .and_then(|n| n.try_into().ok())
        .ok_or(VaultError::Damaged)?;
    let mut data = Zeroizing::new(b64().decode(&lock.data).map_err(|_| VaultError::Damaged)?);
    let k = LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, key.as_bytes()).map_err(|_| VaultError::BadKey)?,
    );
    let aad_buf = if lock.v == V_ARGON2 {
        aad_v1(section_id, &lock.salt, lock.v)
    } else {
        Vec::new()
    };
    let plain = k
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(&aad_buf[..]),
            &mut data,
        )
        .map_err(|_| VaultError::WrongPassword)?;
    Ok(serde_json::from_slice(plain)?)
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
pub fn upgrade_after_unlock(
    password: &str,
    section_id: u64,
    lock: &Lock,
    key: &Key,
    pages: &[Page],
) -> Result<Option<(String, Key, Lock)>, VaultError> {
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
    const CHEAP: KdfParams = KdfParams {
        kdf_v: KDF_ARGON2ID_V1,
        m_kib: 64,
        t_cost: 1,
        p_cost: 1,
    };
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
    fn seals_and_opens() {
        let salt = new_salt().unwrap();
        let k = key("correct horse", &salt).unwrap();
        let pages = vec![Page::new("Diary"), Page::new("Plans")];
        let lock = seal(&k, 42, &salt, &pages).unwrap();
        assert_eq!(lock.v, V_ARGON2);
        assert!(
            !lock.data.contains("Diary"),
            "nothing readable in the saved form"
        );
        let back = open(&k, 42, &lock).unwrap();
        assert_eq!(titles(&back), ["Diary", "Plans"]);
        assert!(open(&key("wrong", &salt).unwrap(), 42, &lock).is_err());
        // AAD binds section_id and salt: moving ciphertext to another section or altering salt fails authentication.
        assert!(
            open(&k, 99, &lock).is_err(),
            "section_id mismatch must fail AAD"
        );
        let mut bad_salt = lock.clone();
        bad_salt.salt = new_salt().unwrap();
        assert!(
            open(&k, 42, &bad_salt).is_err(),
            "salt mismatch must fail AAD"
        );
        let mut broken = lock.clone();
        broken.data.replace_range(4..8, "AAAA");
        assert!(open(&k, 42, &broken).is_err(), "tampering is detected");
        assert_ne!(
            seal(&k, 42, &salt, &pages).unwrap().nonce,
            lock.nonce,
            "a fresh nonce each time"
        );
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
        assert_eq!(
            json["kdf"],
            serde_json::json!({ "kdf_v": 1, "m_kib": 19456, "t_cost": 2, "p_cost": 1 })
        );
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
        let (salt, new_key, new_lock) = upgrade_after_unlock(GOLDEN_PW, 42, &lock, &k, &pages)
            .unwrap()
            .expect("needs a header");
        assert_eq!(salt, lock.salt);
        assert_eq!(new_lock.kdf, Some(KdfParams::LEGACY_V1));
        assert_eq!(open(&new_key, 42, &new_lock).unwrap()[0].title, "Golden");
        assert_eq!(
            open(&unlock_key(GOLDEN_PW, &new_lock).unwrap(), 42, &new_lock).unwrap()[0].id,
            7
        );
        assert_eq!(upgrade_needed(&new_lock), Upgrade::None);
        assert!(
            upgrade_after_unlock(GOLDEN_PW, 42, &new_lock, &new_key, &pages)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_041_pbkdf2_vault_is_rederived_with_a_header() {
        let lock = golden(GOLDEN_V0_041);
        assert_eq!(upgrade_needed(&lock), Upgrade::Rederive);
        let k = unlock_key(GOLDEN_PW, &lock).unwrap();
        assert_eq!(k.kdf(), None);
        let pages = open(&k, 42, &lock).unwrap();
        assert_eq!(pages[0].title, "Golden");
        let (salt, new_key, new_lock) = upgrade_after_unlock(GOLDEN_PW, 42, &lock, &k, &pages)
            .unwrap()
            .expect("upgrade");
        assert_ne!(salt, lock.salt, "a new salt");
        assert_eq!(
            (new_lock.v, new_lock.kdf),
            (V_ARGON2, Some(KdfParams::CURRENT))
        );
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
        let (_, nk, nl) = upgrade_after_unlock("pw", 5, &lock, &reopened, &[Page::new("Cheap")])
            .unwrap()
            .expect("upgrade");
        assert_eq!(nl.kdf, Some(KdfParams::CURRENT));
        assert_eq!(open(&nk, 5, &nl).unwrap()[0].title, "Cheap");
        // stronger-than-today settings are kept as they are
        let strong = KdfParams {
            m_kib: 32 * 1024,
            t_cost: 3,
            ..KdfParams::CURRENT
        };
        let mut l2 = lock.clone();
        l2.kdf = Some(strong);
        assert_eq!(upgrade_needed(&l2), Upgrade::None);
    }

    #[test]
    fn a_changed_header_cannot_open_the_lock() {
        let salt = new_salt().unwrap();
        let lock = seal(
            &derive_key_with("pw", &salt, &CHEAP).unwrap(),
            5,
            &salt,
            &[Page::new("X")],
        )
        .unwrap();
        let mut forged = lock.clone();
        forged.kdf = Some(KdfParams { t_cost: 2, ..CHEAP });
        let k = unlock_key("pw", &forged).unwrap();
        assert!(
            matches!(open(&k, 5, &forged), Err(VaultError::WrongPassword)),
            "other settings, other key, no match"
        );
    }

    #[test]
    fn hostile_headers_are_refused_before_any_work() {
        let salt = new_salt().unwrap();
        let mut lock = seal(
            &derive_key_with("pw", &salt, &CHEAP).unwrap(),
            5,
            &salt,
            &[Page::new("X")],
        )
        .unwrap();
        for bad in [
            KdfParams {
                m_kib: u32::MAX,
                ..CHEAP
            },
            KdfParams {
                m_kib: MAX_M_KIB + 1,
                ..CHEAP
            },
            KdfParams { m_kib: 0, ..CHEAP },
            KdfParams { m_kib: 7, ..CHEAP },
            KdfParams { t_cost: 0, ..CHEAP },
            KdfParams {
                t_cost: MAX_T_COST + 1,
                ..CHEAP
            },
            KdfParams { p_cost: 0, ..CHEAP },
            KdfParams {
                p_cost: MAX_P_COST + 1,
                ..CHEAP
            },
        ] {
            lock.kdf = Some(bad);
            assert!(
                matches!(unlock_key("pw", &lock), Err(VaultError::KdfParams(_))),
                "{bad:?}"
            );
        }
        // a KDF this app doesn't know is "from a newer version", not a wrong password
        lock.kdf = Some(KdfParams { kdf_v: 2, ..CHEAP });
        assert!(matches!(unlock_key("pw", &lock), Err(VaultError::Newer)));
        lock.kdf = None;
        lock.v = 2;
        assert!(matches!(unlock_key("pw", &lock), Err(VaultError::Newer)));
        assert!(matches!(
            open(&derive_key_with("pw", &salt, &CHEAP).unwrap(), 5, &lock),
            Err(VaultError::Newer)
        ));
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
        assert_eq!(
            (old.v, old.salt, old.nonce, old.data),
            (lock.v, lock.salt, lock.nonce, lock.data)
        );
    }

    #[test]
    fn a_pbkdf2_key_never_seals() {
        let salt = new_salt().unwrap();
        let k0 = derive_key("pw", &salt, V_PBKDF2).unwrap();
        assert!(matches!(
            seal(&k0, 1, &salt, &[Page::new("A")]),
            Err(VaultError::NotSealable)
        ));
    }

    #[test]
    fn errors_keep_their_old_wording() {
        assert_eq!(String::from(VaultError::WrongPassword), "wrong password");
        assert_eq!(VaultError::Damaged.to_string(), "damaged lock");
        assert_eq!(
            VaultError::Newer.to_string(),
            "This locked section was encrypted by a newer version of Leaf Notes."
        );
        let salt = new_salt().unwrap();
        let lock = Lock {
            v: 1,
            salt,
            nonce: "!!".into(),
            data: String::new(),
            kdf: None,
        };
        let k = derive_key_with("pw", &lock.salt, &CHEAP).unwrap();
        assert!(matches!(open(&k, 1, &lock), Err(VaultError::Damaged)));
        assert!(matches!(
            derive_key("pw", "***not base64***", V_ARGON2),
            Err(VaultError::Salt(_))
        ));
    }
}
