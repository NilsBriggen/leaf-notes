//! Where the shared copy lives: one `Remote` trait, with a shared folder, a WebDAV server and
//! Google Drive behind it.
use super::remote_dav::DavRemote;
use super::remote_drive::DriveRemote;
use super::remote_folder::FolderRemote;
use super::resume::Journal;
use super::retry::{ErrKind, SResult, SyncError};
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

/// The two folders of blobs in the shared copy.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Area {
    /// `pages/{id}.json`
    Pages,
    /// `files/{name}`
    Files,
}

impl Area {
    pub(super) fn dir(self) -> &'static str {
        match self {
            Area::Pages => "pages",
            Area::Files => "files",
        }
    }
}

/// The folder the clean-up moves unused blobs to before deleting them for good, next to `pages/`
/// and `files/`: `trash/pages/{id}.json`, `trash/files/{name}`.
pub(super) const TRASH_DIR: &str = "trash";

/// The folder of the per-page op logs, next to `pages/` and `files/`.
pub(super) const LOGS_DIR: &str = "logs";

/// What is in one of the folders: names, and their sizes when the provider says.
pub(super) type Listing = Vec<(String, Option<u64>)>;

/// One place the shared copy can live. Each method is a single step of a sync round; the
/// round itself (`run`) knows nothing about folders, WebDAV or Drive.
///
/// Every step either happens completely or not at all as far as other devices can tell: files are
/// written under a temporary name and moved into place, or sent with the provider's own atomic
/// upload. Passing failures are retried inside the step (see retry.rs).
pub(super) trait Remote {
    /// A file in the root of the shared copy (`library.json`, legacy `notes.json`).
    /// `known`: the tag of the version this device already has (`Got::Same` if unchanged).
    fn get_named_root(&self, name: &str, known: Option<&str>) -> SResult<Got>;

    /// Write `library.json` only if the shared copy is still at version `expect` (`None`: missing).
    fn put_library(&self, bytes: &[u8], expect: Option<&str>) -> SResult<Put>;

    fn get_page(&self, id: u64) -> SResult<Option<Vec<u8>>>;

    fn put_page(&self, id: u64, bytes: &[u8]) -> SResult<()>;

    fn delete_page(&self, id: u64) -> SResult<()>;

    /// Upload an attachment; big ones go in chunks and resume where an earlier try stopped.
    fn put_file(&self, name: &str, from: &Path) -> SResult<()>;

    /// Remove an attachment (`name` is already checked to be a plain file name).
    fn remove_file(&self, name: &str) -> SResult<()>;

    /// Copy an attachment into `tmp`; false if the shared copy doesn't have it (yet).
    /// A download that broke off is an error, never a shorter file.
    fn download_file(&self, name: &str, tmp: &Path) -> SResult<bool>;

    /// How far the provider's clock is ahead of this device's (seconds), if it was seen this round.
    /// Only shown (Sync health); sync never depends on it.
    fn clock_skew(&self) -> Option<i64> {
        None
    }

    /// What is in `pages/` or `files/`: names, with their sizes when the provider says. `Ok(None)`:
    /// this place can't list its folders (the clean-up then leaves everything alone). A listing that
    /// fails is an error, never an empty list.
    fn list(&self, area: Area) -> SResult<Option<Listing>> {
        let _ = area;
        Ok(None)
    }

    /// This place can move blobs into its trash folder and back (see `trash_blob`). One that can't
    /// is never cleaned up: nothing is deleted without a way back.
    fn can_trash(&self) -> bool {
        false
    }

    /// Move `pages/{name}` or `files/{name}` to `trash/<same relative path>` (an older copy there is
    /// replaced). Where the provider has no move this is a copy followed by a delete, in that
    /// order. A blob that isn't there is not an error.
    fn trash_blob(&self, area: Area, name: &str) -> SResult<()> {
        let _ = (area, name);
        Err(SyncError::new(ErrKind::Setup, crate::tr("This place can't keep a trash folder, so nothing was removed.")))
    }

    /// Move a blob from the trash back to its place. `Ok(true)`: it is in its place now (moved back,
    /// or a copy was already there again, in which case the trashed one is dropped);
    /// `Ok(false)`: it isn't in the trash (or this place has none).
    fn restore_blob(&self, area: Area, name: &str) -> SResult<bool> {
        let _ = (area, name);
        Ok(false)
    }

    /// What is in `trash/pages/` or `trash/files/`. `Ok(None)`: this place has no trash. Never
    /// mixed up with `list`: the trash is not part of the live shared copy.
    fn list_trash(&self, area: Area) -> SResult<Option<Listing>> {
        let _ = area;
        Ok(None)
    }

    /// Delete a blob from the trash for good.
    fn purge_blob(&self, area: Area, name: &str) -> SResult<()> {
        let _ = (area, name);
        Ok(())
    }

    /// A page; one that is missing from `pages/` but sits in the trash is moved back first.
    fn fetch_page(&self, id: u64) -> SResult<Option<Vec<u8>>> {
        if let Some(b) = self.get_page(id)? {
            return Ok(Some(b));
        }
        if self.restore_blob(Area::Pages, &format!("{id}.json"))? {
            return self.get_page(id);
        }
        Ok(None)
    }

    fn get_library(&self, known: Option<&str>) -> SResult<Got> {
        self.get_named_root(LIBRARY_FILE, known)
    }

    fn get_legacy_notes(&self, known: Option<&str>) -> SResult<Got> {
        self.get_named_root(LEGACY_NOTES, known)
    }

    /// This place keeps the per-page op logs (`logs/{page}.{device}.json`, see logsync.rs). One
    /// that doesn't syncs pages with the three-way merge alone, as before 0.9.
    fn keeps_logs(&self) -> bool {
        false
    }

    /// One device's log of one page (`name`: `{page}.{device}.json`); None if it isn't there.
    fn get_log(&self, name: &str) -> SResult<Option<Vec<u8>>> {
        let _ = name;
        Ok(None)
    }

    /// Write this device's log of one page (replaces it; only this device ever writes it).
    fn put_log(&self, name: &str, bytes: &[u8]) -> SResult<()> {
        let _ = (name, bytes);
        Err(SyncError::new(ErrKind::Setup, crate::tr("This place can't keep the notes' history.")))
    }

    /// What is in `logs/` (None: can't list), for a `library.json` written by an older version
    /// that doesn't name the logs.
    fn list_logs(&self) -> SResult<Option<Listing>> {
        Ok(None)
    }

    /// Remove a log (a page gone for good, or now in a locked section: its history goes with it).
    fn delete_log(&self, name: &str) -> SResult<()> {
        let _ = name;
        Ok(())
    }

    fn delete_file(&self, name: &str) -> SResult<()> {
        if !safe_name(name) {
            return Ok(());
        }
        self.remove_file(name)
    }

    /// Download into place via a temporary file; false if the shared copy doesn't have it (yet).
    /// Whatever happens, `to` is either the whole file or not there.
    fn get_file(&self, name: &str, to: &Path) -> SResult<bool> {
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| SyncError::new(super::retry::io_kind(&e), e.to_string()))?;
        }
        let tmp = PathBuf::from(format!("{}.part", to.display()));
        let mut got = self.download_file(name, &tmp);
        // not in `files/` but in the trash (the clean-up moved it just as a device named it): back it goes
        if matches!(got, Ok(false)) && safe_name(name) && self.restore_blob(Area::Files, name)? {
            got = self.download_file(name, &tmp);
        }
        let r = match got {
            Ok(false) => Ok(false),
            Ok(true) => {
                storage::set_private_perms(&tmp);
                std::fs::rename(&tmp, to).map(|_| true).map_err(|e| SyncError::new(super::retry::io_kind(&e), e.to_string()))
            }
            Err(e) => Err(e),
        };
        if !matches!(r, Ok(true)) {
            let _ = std::fs::remove_file(&tmp);
        }
        r
    }
}

/// Connect to the place `s` points at. `home`: this device's data folder; `device`: its id (see lease.rs).
pub(super) fn connect(s: &SyncSettings, home: &Path, device: &str, quick: bool) -> SResult<Box<dyn Remote>> {
    let journal = Journal::new(home, s.target());
    match s.via {
        Via::Off => Err(SyncError::new(ErrKind::Setup, crate::tr("Sync is off."))),
        Via::Folder => Ok(Box::new(FolderRemote::connect(s, device, quick)?)),
        Via::Google => Ok(Box::new(DriveRemote::connect(s, journal, quick)?)),
        Via::WebDav => Ok(Box::new(DavRemote::connect(s, journal, quick)?)),
    }
}

pub(super) fn hash(b: &[u8]) -> String {
    // FNV-1a: stable across runs and Rust versions (the tag is saved)
    let h = b.iter().fold(0xcbf29ce484222325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x100000001b3));
    format!("{h:016x}-{}", b.len())
}

pub(super) fn agent(quick: bool) -> ureq::Agent {
    agent_with(quick, 10)
}

/// `redirects`: how many to follow (Google Drive's upload sessions answer 308 "resume incomplete",
/// which must come back as it is, so they follow none).
pub(super) fn agent_with(quick: bool, redirects: u32) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        // WebDAV's MKCOL, PROPFIND and MOVE: ureq refuses methods outside HTTP's own list otherwise
        .allow_non_standard_methods(true)
        .max_redirects(redirects)
        .timeout_connect(Some(Duration::from_secs(if quick { 5 } else { 20 })))
        .timeout_global(Some(Duration::from_secs(if quick { 15 } else { 600 })))
        .build()
        .into()
}

pub(super) fn offline_hint(e: &impl std::fmt::Display) -> &'static str {
    if cfg!(target_os = "android") && e.to_string().contains("lookup address") {
        crate::tr(" Android may be keeping Leaf Notes off the internet: check Settings › Apps › Leaf Notes › Mobile data & Wi-Fi, and Data Saver.")
    } else {
        ""
    }
}

/// Copy a download into `tmp`, refusing one that ends before `expect` bytes (when the server said how many).
pub(super) fn save_download(body: impl std::io::Read, tmp: &Path, expect: Option<u64>, name: &str) -> SResult<bool> {
    let mut f = std::fs::File::create(tmp).map_err(|e| SyncError::new(super::retry::io_kind(&e), e.to_string()))?;
    let mut body = body.take(1 << 33);
    let n = std::io::copy(&mut body, &mut f)
        .map_err(|e| SyncError::new(ErrKind::Offline, crate::tf!("The download of {name} broke off: {e}", name = name, e = e)))?;
    if expect.is_some_and(|x| x != n) {
        return Err(SyncError::new(
            ErrKind::Offline,
            crate::tf!("The download of {name} broke off: {e}", name = name, e = format!("{n} of {} bytes", expect.unwrap_or(0))),
        ));
    }
    f.sync_all().map_err(|e| SyncError::new(super::retry::io_kind(&e), e.to_string()))?;
    Ok(true)
}
