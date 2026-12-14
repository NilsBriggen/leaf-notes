//! Typed errors of the core crate.
//!
//! Each error keeps the exact wording the old `String` errors had, because that text is what the
//! person sees. `From<…> for String` lets the app's UI code, which still passes messages around as
//! strings, use `?` unchanged.
use std::path::PathBuf;

/// Why a locked section couldn't be sealed, opened or keyed (see `vault`).
#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("{0}")]
    Random(String),
    #[error("{0}")]
    Salt(#[from] base64::DecodeError),
    #[error("This locked section was encrypted by a newer version of Leaf Notes.")]
    Newer,
    /// The key-derivation header asks for something this app won't do (zero, or so much memory that
    /// a synced file could be used to exhaust the device).
    #[error("This locked section asks for key settings that aren't supported ({0}).")]
    KdfParams(String),
    #[error("{0}")]
    Kdf(String),
    #[error("bad key")]
    BadKey,
    /// The key came from the legacy PBKDF2 scheme: it can open a `v = 0` lock but never seals a new one.
    #[error("this key can't seal a section")]
    NotSealable,
    #[error("encryption failed")]
    Encrypt,
    #[error("damaged lock")]
    Damaged,
    #[error("wrong password")]
    WrongPassword,
    #[error("{0}")]
    Json(#[from] serde_json::Error),
}

impl From<VaultError> for String {
    fn from(e: VaultError) -> String {
        e.to_string()
    }
}

/// Why the notes folder couldn't be loaded (see `storage`).
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    /// A library exists, but neither it nor its backup can be read: the caller must not start over on top of it.
    #[error("{} is damaged and has no readable backup.", .0.display())]
    Damaged(PathBuf),
}

impl From<StorageError> for String {
    fn from(e: StorageError) -> String {
        e.to_string()
    }
}

/// Failures of the sync engine that are bugs or corrupt state rather than a network problem.
#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    /// A method of one kind of remote ran on another (a programming error, reported instead of aborting the app).
    #[error("Sync stopped: an internal error ({0}). Your notes on this device are safe.")]
    WrongRemote(&'static str),
    /// The server answered "unchanged since the last sync" but there is no saved copy to compare with.
    #[error("Sync stopped: the saved copy of the last sync is missing. Your notes on this device are safe — try again.")]
    MissingBase,
}

impl From<SyncError> for String {
    fn from(e: SyncError) -> String {
        e.to_string()
    }
}
