//! Shared folder remote (Dropbox, OneDrive, Syncthing…): plain files under `LeafNotes/`.
use super::lease::{Lease, LeaseConfig, LeaseError};
use super::remote::{hash, Got, Put, Remote};
use super::settings::SyncSettings;
use super::LIBRARY_FILE;
use crate::storage::write_atomic;
use crate::tf;
use std::path::{Path, PathBuf};

/// The `LeafNotes` folder inside the chosen sync folder.
pub(super) struct FolderRemote {
    dir: PathBuf,
    /// This device's id (in the lease, so a crashed run of this device is taken over at once).
    device: String,
    lease: LeaseConfig,
}

impl FolderRemote {
    pub(super) fn connect(s: &SyncSettings, device: &str, quick: bool) -> Result<Self, String> {
        let root = PathBuf::from(s.folder.trim());
        if !root.is_dir() {
            return Err(tf!("The folder {root} doesn't exist.", root = root.display()));
        }
        let d = root.join("LeafNotes");
        std::fs::create_dir_all(d.join("files"))
            .and_then(|_| std::fs::create_dir_all(d.join("pages")))
            .map_err(|e| tf!("Can't write to {d}: {e}", d = d.display(), e = e))?;
        Ok(Self { dir: d, device: device.to_string(), lease: LeaseConfig::normal(quick) })
    }
}

impl Remote for FolderRemote {
    fn get_named_root(&self, name: &str, known: Option<&str>) -> Result<Got, String> {
        match std::fs::read(self.dir.join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Got::Missing),
            Err(e) => Err(tf!("Couldn't read the synced notes: {e}", e = e)),
            Ok(b) => {
                let t = hash(&b);
                Ok(if known == Some(t.as_str()) { Got::Same } else { Got::Data(b, t) })
            }
        }
    }

    fn put_library(&self, bytes: &[u8], expect: Option<&str>) -> Result<Put, String> {
        let d = &self.dir;
        let lease = match Lease::acquire(d, &self.device, &self.lease) {
            Ok(l) => l,
            Err(LeaseError::Busy(holder)) => {
                crate::diag::event("lease-busy", &format!("holder={holder}"));
                return Err(crate::tr("Another device kept syncing at the same moment — trying again shortly.").into());
            }
            Err(LeaseError::Io(e)) => return Err(tf!("Can't lock sync folder: {e}", e = e)),
        };
        if let Some(from) = &lease.took_over {
            crate::diag::event("lease-takeover", &format!("from={from} waited_ms={}", lease.waited.as_millis()));
        } else if lease.waited.as_millis() > 500 {
            crate::diag::event("lease-wait", &format!("waited_ms={}", lease.waited.as_millis()));
        }
        let path = d.join(LIBRARY_FILE);
        let now = std::fs::read(&path).ok();
        if now.as_deref().map(hash).as_deref() != expect {
            return Ok(Put::Changed);
        }
        if let Some(prev) = &now {
            let _ = write_atomic(&d.join("notes.prev.json"), prev);
        }
        // the lease must still be ours right before the write (a sync tool may have delivered another
        // device's lease meanwhile): otherwise try again in a moment
        if !lease.still_held() {
            crate::diag::event("lease-lost", "before writing library.json");
            return Ok(Put::Changed);
        }
        write_atomic(&path, bytes).map_err(|e| tf!("Couldn't write the synced notes: {e}", e = e))?;
        Ok(Put::Done(hash(bytes)))
    }

    fn get_page(&self, id: u64) -> Result<Option<Vec<u8>>, String> {
        let name = format!("{id}.json");
        match std::fs::read(self.dir.join("pages").join(&name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(tf!("Couldn't read the synced notes: {e}", e = e)),
            Ok(b) => Ok(Some(b)),
        }
    }

    fn put_page(&self, id: u64, bytes: &[u8]) -> Result<(), String> {
        let name = format!("{id}.json");
        write_atomic(&self.dir.join("pages").join(&name), bytes).map_err(|e| tf!("Couldn't write the synced notes: {e}", e = e))
    }

    fn delete_page(&self, id: u64) -> Result<(), String> {
        let name = format!("{id}.json");
        let _ = std::fs::remove_file(self.dir.join("pages").join(name));
        Ok(())
    }

    fn put_file(&self, name: &str, from: &Path) -> Result<(), String> {
        let to = self.dir.join("files").join(name);
        if to.exists() {
            return Ok(());
        }
        let tmp = PathBuf::from(format!("{}.part", to.display()));
        std::fs::copy(from, &tmp).and_then(|_| std::fs::rename(&tmp, &to)).map_err(|e| tf!("Couldn't copy {name}: {e}", name = name, e = e))
    }

    fn remove_file(&self, name: &str) -> Result<(), String> {
        let _ = std::fs::remove_file(self.dir.join("files").join(name));
        Ok(())
    }

    fn download_file(&self, name: &str, tmp: &Path) -> Result<bool, String> {
        let from = self.dir.join("files").join(name);
        if !from.exists() {
            return Ok(false);
        }
        std::fs::copy(&from, tmp).map(|_| true).map_err(|e| tf!("Couldn't copy {name}: {e}", name = name, e = e))
    }
}
