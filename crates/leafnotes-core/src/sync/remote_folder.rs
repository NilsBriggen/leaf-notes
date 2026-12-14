//! Shared folder remote (Dropbox, OneDrive, Syncthing…): plain files under `LeafNotes/`.
use super::remote::{hash, Got, Put, Remote};
use super::settings::SyncSettings;
use super::LIBRARY_FILE;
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
            return Err(tf!(
                "The folder {root} doesn't exist.",
                root = root.display()
            ));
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
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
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
        Err(
            crate::tr("Another device kept syncing at the same moment — trying again shortly.")
                .into(),
        )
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
                Ok(if known == Some(t.as_str()) {
                    Got::Same
                } else {
                    Got::Data(b, t)
                })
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
        write_atomic(&path, bytes)
            .map_err(|e| tf!("Couldn't write the synced notes: {e}", e = e))?;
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

/// Who may hold the sync folder, and in which order.
#[cfg(test)]
mod lock_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn tmp(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("ln-folder-lock-{tag}-{}", crate::model::new_id()));
        std::fs::create_dir_all(&d).expect("temp folder");
        d
    }

    #[test]
    fn exclusive_and_released_on_drop() {
        let d = tmp("excl");
        let first = FolderLock::acquire(&d).expect("free folder");
        assert!(d.join(".sync.lock").exists());
        let started = std::time::Instant::now();
        assert!(
            FolderLock::acquire(&d).is_err(),
            "a held lock is not handed out twice"
        );
        assert!(
            started.elapsed() >= Duration::from_millis(500),
            "it waits and retries before giving up"
        );
        drop(first);
        assert!(
            !d.join(".sync.lock").exists(),
            "dropping releases the lock file"
        );
        drop(FolderLock::acquire(&d).expect("free again"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn hands_over_in_order() {
        let d = tmp("order");
        let log = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let push = |l: &Arc<Mutex<Vec<&'static str>>>, s| {
            l.lock().unwrap_or_else(|e| e.into_inner()).push(s)
        };
        let held = FolderLock::acquire(&d).expect("first");
        push(&log, "a-acquired");
        let waiter = {
            let (d, log) = (d.clone(), log.clone());
            std::thread::spawn(move || {
                let got = FolderLock::acquire(&d);
                push(&log, "b-acquired");
                got.map(drop)
            })
        };
        // B is already waiting when A lets go: it must get in only afterwards
        std::thread::sleep(Duration::from_millis(250));
        push(&log, "a-released");
        drop(held);
        let b = waiter.join().expect("waiter thread");
        assert!(
            b.is_ok(),
            "the waiter gets the lock once it is released: {b:?}"
        );
        let order = log.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert_eq!(order, ["a-acquired", "a-released", "b-acquired"]);
        assert!(!d.join(".sync.lock").exists(), "the last holder cleans up");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_stale_lock_is_taken_over_but_a_fresh_one_is_not() {
        let d = tmp("stale");
        // left behind by a crashed run, long ago
        let f = std::fs::File::create(d.join(".sync.lock")).expect("lock file");
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(600))
            .expect("old mtime");
        drop(f);
        let taken = FolderLock::acquire(&d).expect("a stale lock is cleared");
        // while it's held its file is fresh: nobody else takes it over
        assert!(FolderLock::acquire(&d).is_err());
        drop(taken);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_unusable_folder_is_an_error_not_a_panic() {
        let d = tmp("gone").join("missing");
        let e = FolderLock::acquire(&d)
            .map(drop)
            .expect_err("no folder, no lock");
        assert!(!e.is_empty() && !d.exists(), "{e}");
    }
}
