//! Where the shared copy lives: one `Remote` trait, with a shared folder, a WebDAV server and
//! Google Drive behind it.
use super::remote_dav::DavRemote;
use super::remote_drive::DriveRemote;
use super::remote_folder::FolderRemote;
use super::settings::{SyncSettings, Via};
use super::{LEGACY_NOTES, LIBRARY_FILE};
use crate::model::safe_name;
use crate::storage;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) enum Got {
    Missing,
    Same,
    Data(Vec<u8>, String),
}
pub(super) enum Put {
    Done(String),
    Changed,
}

/// One place the shared copy can live. Each method is a single step of a sync round; the
/// round itself (`run`) knows nothing about folders, WebDAV or Drive.
pub(super) trait Remote {
    /// A file in the root of the shared copy (`library.json`, legacy `notes.json`).
    /// `known`: the tag of the version this device already has (`Got::Same` if unchanged).
    fn get_named_root(&self, name: &str, known: Option<&str>) -> Result<Got, String>;

    /// Write `library.json` only if the shared copy is still at version `expect` (`None`: missing).
    fn put_library(&self, bytes: &[u8], expect: Option<&str>) -> Result<Put, String>;

    fn get_page(&self, id: u64) -> Result<Option<Vec<u8>>, String>;

    fn put_page(&self, id: u64, bytes: &[u8]) -> Result<(), String>;

    fn delete_page(&self, id: u64) -> Result<(), String>;

    fn put_file(&self, name: &str, from: &Path) -> Result<(), String>;

    /// Remove an attachment (`name` is already checked to be a plain file name).
    fn remove_file(&self, name: &str) -> Result<(), String>;

    /// Copy an attachment into `tmp`; false if the shared copy doesn't have it (yet).
    fn download_file(&self, name: &str, tmp: &Path) -> Result<bool, String>;

    fn get_library(&self, known: Option<&str>) -> Result<Got, String> {
        self.get_named_root(LIBRARY_FILE, known)
    }

    fn get_legacy_notes(&self, known: Option<&str>) -> Result<Got, String> {
        self.get_named_root(LEGACY_NOTES, known)
    }

    fn delete_file(&self, name: &str) -> Result<(), String> {
        if !safe_name(name) {
            return Ok(());
        }
        self.remove_file(name)
    }

    /// Download into place via a temporary file; false if the shared copy doesn't have it (yet).
    fn get_file(&self, name: &str, to: &Path) -> Result<bool, String> {
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = PathBuf::from(format!("{}.part", to.display()));
        let r = match self.download_file(name, &tmp) {
            Ok(false) => return Ok(false),
            Ok(true) => {
                storage::set_private_perms(&tmp);
                std::fs::rename(&tmp, to).map_err(|e| e.to_string())
            }
            Err(e) => Err(e),
        };
        match r {
            Ok(()) => Ok(true),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    }
}

/// Connect to the place `s` points at. `device`: this device's id (see lease.rs).
pub(super) fn connect(s: &SyncSettings, device: &str, quick: bool) -> Result<Box<dyn Remote>, String> {
    match s.via {
        Via::Off => Err(crate::tr("Sync is off.").into()),
        Via::Folder => Ok(Box::new(FolderRemote::connect(s, device, quick)?)),
        Via::Google => Ok(Box::new(DriveRemote::connect(s, quick)?)),
        Via::WebDav => Ok(Box::new(DavRemote::connect(s, quick)?)),
    }
}

pub(super) fn hash(b: &[u8]) -> String {
    // FNV-1a: stable across runs and Rust versions (the tag is saved)
    let h = b.iter().fold(0xcbf29ce484222325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x100000001b3));
    format!("{h:016x}-{}", b.len())
}

pub(super) fn agent(quick: bool) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(if quick { 5 } else { 20 })))
        .timeout_global(Some(Duration::from_secs(if quick { 15 } else { 600 })))
        .build()
        .into()
}

pub(super) fn offline_hint(e: &impl std::fmt::Display) -> &'static str {
    if cfg!(target_os = "android") && e.to_string().contains("lookup address") {
        crate::tr(" Android may be keeping Leaf Notes off the internet: check Settings ▸ Apps ▸ Leaf Notes ▸ Mobile data & Wi-Fi, and Data Saver.")
    } else {
        ""
    }
}
