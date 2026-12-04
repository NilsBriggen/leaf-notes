//! Shared folder remote (Dropbox, OneDrive, Syncthing…): plain files under `LeafNotes/`.
use super::remote::{hash, Got, Put, Remote};
use super::LIBRARY_FILE;
use super::settings::SyncSettings;
use crate::storage::write_atomic;
use crate::tf;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The `LeafNotes` folder inside the chosen sync folder.
pub(super) struct FolderRemote(PathBuf);

impl FolderRemote {
    pub(super) fn connect(s: &SyncSettings) -> Result<Self, String> {
        let root = PathBuf::from(s.folder.trim());
        if !root.is_dir() {
            return Err(tf!("The folder {root} doesn't exist.", root = root.display()));
        }
        let d = root.join("LeafNotes");
        std::fs::create_dir_all(d.join("files"))
            .and_then(|_| std::fs::create_dir_all(d.join("pages")))
            .map_err(|e| tf!("Can't write to {d}: {e}", d = d.display(), e = e))?;
        Ok(Self(d))
    }
}

/// Exclusive lockfile guard for Folder sync to eliminate check-then-rename TOCTOU races.
struct FolderLock(PathBuf);

impl FolderLock {
    fn acquire(dir: &Path) -> Result<Self, String> {
        let path = dir.join(".sync.lock");
        for _ in 0..10 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // Clean up stale lock left by a crashed process (> 120s old).
                    let stale = std::fs::metadata(&path)
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
                        .is_some_and(|age| age.as_secs() > 120);
                    if stale {
                        let _ = std::fs::remove_file(&path);
                    } else {
                        std::thread::sleep(Duration::from_millis(80));
                    }
                }
                Err(e) => return Err(tf!("Can't lock sync folder: {e}", e = e)),
            }
        }
        Err(crate::tr("Another device kept syncing at the same moment — trying again shortly.").into())
    }
}

impl Drop for FolderLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Remote for FolderRemote {
    fn get_named_root(&self, name: &str, known: Option<&str>) -> Result<Got, String> {
        match std::fs::read(self.0.join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Got::Missing),
            Err(e) => Err(tf!("Couldn't read the synced notes: {e}", e = e)),
            Ok(b) => {
                let t = hash(&b);
                Ok(if known == Some(t.as_str()) { Got::Same } else { Got::Data(b, t) })
            }
        }
    }

    fn put_library(&self, bytes: &[u8], expect: Option<&str>) -> Result<Put, String> {
        let d = &self.0;
        let _guard = FolderLock::acquire(d)?;
        let path = d.join(LIBRARY_FILE);
        let now = std::fs::read(&path).ok();
        if now.as_deref().map(hash).as_deref() != expect {
            return Ok(Put::Changed);
        }
        if let Some(prev) = &now {
            let _ = write_atomic(&d.join("notes.prev.json"), prev);
        }
        write_atomic(&path, bytes).map_err(|e| tf!("Couldn't write the synced notes: {e}", e = e))?;
        Ok(Put::Done(hash(bytes)))
    }

    fn get_page(&self, id: u64) -> Result<Option<Vec<u8>>, String> {
        let name = format!("{id}.json");
        match std::fs::read(self.0.join("pages").join(&name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(tf!("Couldn't read the synced notes: {e}", e = e)),
            Ok(b) => Ok(Some(b)),
        }
    }

    fn put_page(&self, id: u64, bytes: &[u8]) -> Result<(), String> {
        let name = format!("{id}.json");
        write_atomic(&self.0.join("pages").join(&name), bytes)
            .map_err(|e| tf!("Couldn't write the synced notes: {e}", e = e))
    }

    fn delete_page(&self, id: u64) -> Result<(), String> {
        let name = format!("{id}.json");
        let _ = std::fs::remove_file(self.0.join("pages").join(name));
        Ok(())
    }

    fn put_file(&self, name: &str, from: &Path) -> Result<(), String> {
        let to = self.0.join("files").join(name);
        if to.exists() {
            return Ok(());
        }
        let tmp = PathBuf::from(format!("{}.part", to.display()));
        std::fs::copy(from, &tmp)
            .and_then(|_| std::fs::rename(&tmp, &to))
            .map_err(|e| tf!("Couldn't copy {name}: {e}", name = name, e = e))
    }

    fn remove_file(&self, name: &str) -> Result<(), String> {
        let _ = std::fs::remove_file(self.0.join("files").join(name));
        Ok(())
    }

    fn download_file(&self, name: &str, tmp: &Path) -> Result<bool, String> {
        let from = self.0.join("files").join(name);
        if !from.exists() {
            return Ok(false);
        }
        std::fs::copy(&from, tmp)
            .map(|_| true)
            .map_err(|e| tf!("Couldn't copy {name}: {e}", name = name, e = e))
    }
}
