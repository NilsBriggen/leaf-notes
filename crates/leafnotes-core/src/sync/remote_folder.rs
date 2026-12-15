//! Shared folder remote (Dropbox, OneDrive, Syncthing…): plain files under `LeafNotes/`.
use super::lease::{Lease, LeaseConfig, LeaseError};
use super::remote::{hash, Area, Got, Listing, Put, Remote, LOGS_DIR, TRASH_DIR};
use super::retry::{io_kind, io_retry, Backoff, ErrKind, SResult, SyncError};
use super::settings::SyncSettings;
use super::LIBRARY_FILE;
use crate::storage::write_atomic;
use crate::tf;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// The `LeafNotes` folder inside the chosen sync folder.
pub(super) struct FolderRemote {
    dir: PathBuf,
    /// This device's id (in the lease, so a crashed run of this device is taken over at once).
    device: String,
    lease: LeaseConfig,
    backoff: Backoff,
}

fn err(e: std::io::Error, msg: String) -> SyncError {
    SyncError::new(io_kind(&e), msg)
}

impl FolderRemote {
    pub(super) fn connect(s: &SyncSettings, device: &str, quick: bool) -> SResult<Self> {
        let root = PathBuf::from(s.folder.trim());
        if !root.is_dir() {
            return Err(SyncError::new(ErrKind::Setup, tf!("The folder {root} doesn't exist.", root = root.display())));
        }
        let d = root.join("LeafNotes");
        std::fs::create_dir_all(d.join("files"))
            .and_then(|_| std::fs::create_dir_all(d.join("pages")))
            .map_err(|e| SyncError::new(ErrKind::Setup, tf!("Can't write to {d}: {e}", d = d.display(), e = e)))?;
        Ok(Self { dir: d, device: device.to_string(), lease: LeaseConfig::normal(quick), backoff: Backoff::normal(quick) })
    }

    /// Where a blob is in its place, and in the trash.
    fn blob_paths(&self, area: Area, name: &str) -> (PathBuf, PathBuf) {
        (self.dir.join(area.dir()).join(name), self.dir.join(TRASH_DIR).join(area.dir()).join(name))
    }

    /// Move `from` to `to` (an existing `to` is replaced; a rename that isn't possible is a copy, then a delete).
    fn relocate(&self, from: &Path, to: &Path) -> SResult<()> {
        if !from.is_file() {
            // nothing to move: an older copy at `to` is left as it is
            return Ok(());
        }
        let moved = io_retry(&self.backoff, "move", || {
            if let Some(d) = to.parent() {
                std::fs::create_dir_all(d)?;
            }
            // a rename onto an existing file fails on some systems
            let _ = std::fs::remove_file(to);
            std::fs::rename(from, to).or_else(|_| copy_resumable(from, to).and_then(|_| std::fs::remove_file(from)))
        });
        match moved {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !from.exists() => Ok(()),
            Err(e) => {
                let m = tf!("Couldn't write the synced notes: {e}", e = e);
                Err(err(e, m))
            }
        }
    }

    fn read(&self, path: &Path) -> SResult<Option<Vec<u8>>> {
        match io_retry(&self.backoff, "read", || std::fs::read(path)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => {
                let m = tf!("Couldn't read the synced notes: {e}", e = e);
                Err(err(e, m))
            }
            Ok(b) => Ok(Some(b)),
        }
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> SResult<()> {
        io_retry(&self.backoff, "write", || write_atomic(path, bytes)).map_err(|e| {
            let m = tf!("Couldn't write the synced notes: {e}", e = e);
            err(e, m)
        })
    }
}

/// The last bytes of `part` (its first `have` bytes) are the same as `from` at the same place.
fn same_tail(from: &Path, part: &Path, have: u64) -> std::io::Result<bool> {
    let n = have.min(64 << 10);
    let at = have - n;
    let (a, b) = (super::resume::read_chunk(from, at, n)?, super::resume::read_chunk(part, at, n)?);
    Ok(a == b)
}

/// Copy `from` to `to` through `to.part`: an earlier copy that broke off is carried on from where
/// it stopped (when the end of what it copied still matches), the result is checked for its full
/// size and flushed before it is moved into place, so `to` is never a cut-off file.
/// Returns how many bytes were already there from an earlier try.
pub(super) fn copy_resumable(from: &Path, to: &Path) -> std::io::Result<u64> {
    let size = std::fs::metadata(from)?.len();
    let part = PathBuf::from(format!("{}.part", to.display()));
    let mut start = 0;
    if let Ok(m) = std::fs::metadata(&part) {
        let have = m.len();
        if have > 0 && have <= size && same_tail(from, &part, have).unwrap_or(false) {
            start = have;
        } else {
            let _ = std::fs::remove_file(&part);
        }
    }
    let mut src = std::fs::File::open(from)?;
    src.seek(SeekFrom::Start(start))?;
    let mut dst = std::fs::OpenOptions::new().create(true).append(true).open(&part)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        // a failed write leaves a shorter `.part` holding only whole, correct bytes: the next try carries on
        dst.write_all(&buf[..n])?;
    }
    dst.sync_all()?;
    drop(dst);
    let got = std::fs::metadata(&part)?.len();
    if got != size {
        let _ = std::fs::remove_file(&part);
        return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, format!("copied {got} of {size} bytes")));
    }
    std::fs::rename(&part, to)?;
    Ok(start)
}

impl Remote for FolderRemote {
    fn get_named_root(&self, name: &str, known: Option<&str>) -> SResult<Got> {
        Ok(match self.read(&self.dir.join(name))? {
            None => Got::Missing,
            Some(b) => {
                let t = hash(&b);
                if known == Some(t.as_str()) {
                    Got::Same
                } else {
                    Got::Data(b, t)
                }
            }
        })
    }

    fn put_library(&self, bytes: &[u8], expect: Option<&str>) -> SResult<Put> {
        let d = &self.dir;
        let lease = match Lease::acquire(d, &self.device, &self.lease) {
            Ok(l) => l,
            Err(LeaseError::Busy(holder)) => {
                crate::diag::event("lease-busy", &format!("holder={holder}"));
                return Err(SyncError::new(ErrKind::Busy, crate::tr("Another device kept syncing at the same moment — trying again shortly.")));
            }
            Err(LeaseError::Io(e)) => {
                return Err(SyncError::new(ErrKind::Other, tf!("Can't lock sync folder: {e}", e = e)));
            }
        };
        if let Some(from) = &lease.took_over {
            crate::diag::event("lease-takeover", &format!("from={from} waited_ms={}", lease.waited.as_millis()));
        } else if lease.waited.as_millis() > 500 {
            crate::diag::event("lease-wait", &format!("waited_ms={}", lease.waited.as_millis()));
        }
        let path = d.join(LIBRARY_FILE);
        let now = self.read(&path)?;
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
        self.write(&path, bytes)?;
        Ok(Put::Done(hash(bytes)))
    }

    fn get_page(&self, id: u64) -> SResult<Option<Vec<u8>>> {
        self.read(&self.dir.join("pages").join(format!("{id}.json")))
    }

    fn put_page(&self, id: u64, bytes: &[u8]) -> SResult<()> {
        self.write(&self.dir.join("pages").join(format!("{id}.json")), bytes)
    }

    fn delete_page(&self, id: u64) -> SResult<()> {
        let _ = std::fs::remove_file(self.dir.join("pages").join(format!("{id}.json")));
        Ok(())
    }

    fn put_file(&self, name: &str, from: &Path) -> SResult<()> {
        let to = self.dir.join("files").join(name);
        let size = std::fs::metadata(from).map_err(|e| {
            let m = tf!("Couldn't read {name}: {e}", name = name, e = e);
            err(e, m)
        })?;
        // already there (a cut-off copy from an older version is replaced)
        if std::fs::metadata(&to).is_ok_and(|m| m.len() == size.len()) {
            return Ok(());
        }
        match io_retry(&self.backoff, "copy", || copy_resumable(from, &to)) {
            Ok(resumed) => {
                if resumed > 0 {
                    crate::diag::event("upload-resumed", &format!("file={name} from_byte={resumed} size={}", size.len()));
                }
                Ok(())
            }
            Err(e) => {
                let m = tf!("Couldn't copy {name}: {e}", name = name, e = e);
                Err(err(e, m))
            }
        }
    }

    fn remove_file(&self, name: &str) -> SResult<()> {
        let _ = std::fs::remove_file(self.dir.join("files").join(name));
        Ok(())
    }

    fn download_file(&self, name: &str, tmp: &Path) -> SResult<bool> {
        let from = self.dir.join("files").join(name);
        let Ok(m) = std::fs::metadata(&from) else { return Ok(false) };
        let copied = io_retry(&self.backoff, "copy", || std::fs::copy(&from, tmp)).map_err(|e| {
            let m = tf!("Couldn't copy {name}: {e}", name = name, e = e);
            err(e, m)
        })?;
        if copied != m.len() {
            return Err(SyncError::new(
                ErrKind::Offline,
                tf!("The download of {name} broke off: {e}", name = name, e = format!("{copied} of {} bytes", m.len())),
            ));
        }
        Ok(true)
    }

    fn can_trash(&self) -> bool {
        true
    }

    fn trash_blob(&self, area: Area, name: &str) -> SResult<()> {
        let (live, trash) = self.blob_paths(area, name);
        self.relocate(&live, &trash)
    }

    fn restore_blob(&self, area: Area, name: &str) -> SResult<bool> {
        let (live, trash) = self.blob_paths(area, name);
        if !trash.is_file() {
            return Ok(false);
        }
        if live.is_file() {
            // a copy is there again (a device uploaded it anew): that one stays, the trashed one goes
            let _ = std::fs::remove_file(&trash);
            return Ok(true);
        }
        self.relocate(&trash, &live)?;
        Ok(live.is_file())
    }

    fn list_trash(&self, area: Area) -> SResult<Option<Listing>> {
        self.list_dir(&self.dir.join(TRASH_DIR).join(area.dir()), true).map(Some)
    }

    fn purge_blob(&self, area: Area, name: &str) -> SResult<()> {
        let (_, trash) = self.blob_paths(area, name);
        let _ = std::fs::remove_file(trash);
        Ok(())
    }

    fn list(&self, area: Area) -> SResult<Option<Listing>> {
        self.list_dir(&self.dir.join(area.dir()), false).map(Some)
    }

    fn keeps_logs(&self) -> bool {
        true
    }

    fn get_log(&self, name: &str) -> SResult<Option<Vec<u8>>> {
        self.read(&self.dir.join(LOGS_DIR).join(name))
    }

    fn put_log(&self, name: &str, bytes: &[u8]) -> SResult<()> {
        // (write_atomic makes `logs/` the first time)
        self.write(&self.dir.join(LOGS_DIR).join(name), bytes)
    }

    fn list_logs(&self) -> SResult<Option<Listing>> {
        self.list_dir(&self.dir.join(LOGS_DIR), true).map(Some)
    }

    fn delete_log(&self, name: &str) -> SResult<()> {
        let _ = std::fs::remove_file(self.dir.join(LOGS_DIR).join(name));
        Ok(())
    }
}

impl FolderRemote {
    /// The files in `dir`, sorted. `may_be_missing`: no such folder is an empty one (the trash is made when first used).
    fn list_dir(&self, dir: &Path, may_be_missing: bool) -> SResult<Listing> {
        let read = io_retry(&self.backoff, "list", || std::fs::read_dir(dir).and_then(|d| d.collect::<std::io::Result<Vec<_>>>()));
        let entries = match read {
            Err(e) if may_be_missing && e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => {
                let m = tf!("Couldn't read the synced notes: {e}", e = e);
                return Err(err(e, m));
            }
            Ok(v) => v,
        };
        let mut out = vec![];
        for e in entries {
            let Ok(m) = e.metadata() else { continue };
            if m.is_file() {
                if let Some(name) = e.file_name().to_str() {
                    out.push((name.to_string(), Some(m.len())));
                }
            }
        }
        out.sort();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("ln-folder-{}", crate::model::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn copies_resume_after_a_break_and_never_leave_a_cut_off_file() {
        let d = tmp();
        let (from, to) = (d.join("rec.wav"), d.join("out.wav"));
        let data: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
        std::fs::write(&from, &data).unwrap();
        // an earlier copy broke off after 100 000 bytes: it carries on from there
        let part = d.join("out.wav.part");
        std::fs::write(&part, &data[..100_000]).unwrap();
        assert_eq!(copy_resumable(&from, &to).unwrap(), 100_000);
        assert_eq!(std::fs::read(&to).unwrap(), data);
        assert!(!part.exists());
        // a `.part` that doesn't match (another file, garbage written at its end) starts over
        std::fs::remove_file(&to).unwrap();
        let mut bad = data[..50_000].to_vec();
        bad.extend_from_slice(b"garbage");
        std::fs::write(&part, &bad).unwrap();
        assert_eq!(copy_resumable(&from, &to).unwrap(), 0);
        assert_eq!(std::fs::read(&to).unwrap(), data);
        // longer than the source: starts over too
        std::fs::remove_file(&to).unwrap();
        std::fs::write(&part, [data.clone(), vec![1, 2, 3]].concat()).unwrap();
        assert_eq!(copy_resumable(&from, &to).unwrap(), 0);
        assert_eq!(std::fs::read(&to).unwrap(), data);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_cut_off_shared_file_is_replaced_and_downloads_check_their_size() {
        let shared = tmp();
        let s = SyncSettings { via: super::super::Via::Folder, folder: shared.display().to_string(), ..Default::default() };
        let r = FolderRemote::connect(&s, "dev1", false).unwrap();
        let src = shared.join("src.pdf");
        std::fs::write(&src, vec![9u8; 5000]).unwrap();
        // an older version left a cut-off copy under the final name
        std::fs::write(shared.join("LeafNotes/files/1.pdf"), vec![9u8; 1200]).unwrap();
        r.put_file("1.pdf", &src).unwrap();
        assert_eq!(std::fs::read(shared.join("LeafNotes/files/1.pdf")).unwrap().len(), 5000);
        let out = shared.join("got.pdf");
        assert!(r.get_file("1.pdf", &out).unwrap());
        assert_eq!(std::fs::read(&out).unwrap().len(), 5000);
        assert!(!r.get_file("nope.pdf", &shared.join("nope.pdf")).unwrap());
        assert!(!shared.join("nope.pdf.part").exists());
        let _ = std::fs::remove_dir_all(shared);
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
