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

/// Who may hold the sync folder, and in which order (the lease, see lease.rs).
#[cfg(test)]
mod lock_tests {
    use super::super::lease::{Lease, LeaseConfig, LeaseError, LEASE_FILE};
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ln-folder-lock-{tag}-{}", crate::model::new_id()));
        std::fs::create_dir_all(&d).expect("temp folder");
        d
    }

    #[test]
    fn exclusive_and_released_on_drop() {
        let d = tmp("excl");
        let cfg = LeaseConfig { wait: Duration::from_millis(500), ..LeaseConfig::fast() };
        let first = Lease::acquire(&d, "device-a", &cfg).expect("free folder");
        assert!(d.join(LEASE_FILE).exists());
        let started = std::time::Instant::now();
        assert_eq!(Lease::acquire(&d, "device-b", &cfg).err(), Some(LeaseError::Busy("device-a".into())), "a held lease is not handed out twice");
        assert!(started.elapsed() >= Duration::from_millis(500), "it waits and retries before giving up");
        drop(first);
        assert!(!d.join(LEASE_FILE).exists(), "dropping releases the lease file");
        drop(Lease::acquire(&d, "device-b", &cfg).expect("free again"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn hands_over_in_order() {
        let d = tmp("order");
        let cfg = LeaseConfig::fast();
        let log = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let push = |l: &Arc<Mutex<Vec<&'static str>>>, s| l.lock().unwrap_or_else(|e| e.into_inner()).push(s);
        let held = Lease::acquire(&d, "device-a", &cfg).expect("first");
        push(&log, "a-acquired");
        let waiter = {
            let (d, log) = (d.clone(), log.clone());
            std::thread::spawn(move || {
                let got = Lease::acquire(&d, "device-b", &cfg);
                push(&log, "b-acquired");
                got.map(drop)
            })
        };
        // B is already waiting when A lets go: it must get in only afterwards
        std::thread::sleep(Duration::from_millis(250));
        push(&log, "a-released");
        drop(held);
        let b = waiter.join().expect("waiter thread");
        assert!(b.is_ok(), "the waiter gets the lease once it is released: {b:?}");
        let order = log.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert_eq!(order, ["a-acquired", "a-released", "b-acquired"]);
        assert!(!d.join(LEASE_FILE).exists(), "the last holder cleans up");
        let _ = std::fs::remove_dir_all(d);
    }

    /// The old `.sync.lock` was judged by its file's modification time, which on a synced folder comes from
    /// another machine's clock. The lease is judged by whether it is still being renewed.
    #[test]
    fn an_abandoned_lease_is_taken_over_but_a_renewed_one_is_not_whatever_its_file_time_says() {
        let d = tmp("stale");
        let cfg = LeaseConfig { wait: Duration::from_millis(400), ..LeaseConfig::fast() };
        let held = Lease::acquire(&d, "device-a", &cfg).expect("free folder");
        let old = std::time::SystemTime::now() - Duration::from_secs(600);
        std::fs::File::options().write(true).open(d.join(LEASE_FILE)).and_then(|f| f.set_modified(old)).expect("old mtime");
        assert!(Lease::acquire(&d, "device-b", &cfg).is_err(), "a lease that is renewed isn't taken over, however old its file looks");
        drop(held);
        // left behind by a crashed run: nobody renews it
        std::fs::write(d.join(LEASE_FILE), r#"{"device":"crashed","token":"x","beat":3,"ttl_ms":600}"#).expect("lease file");
        let taken = Lease::acquire(&d, "device-b", &LeaseConfig::fast()).expect("an abandoned lease is cleared");
        assert_eq!(taken.took_over.as_deref(), Some("crashed"));
        drop(taken);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_unusable_folder_is_an_error_not_a_panic() {
        let d = tmp("gone").join("missing");
        let e = Lease::acquire(&d, "device-a", &LeaseConfig::fast()).err().expect("no folder, no lease");
        assert!(matches!(e, LeaseError::Io(_)) && !d.exists(), "{e:?}");
    }
}
