//! Shared folder remote (Dropbox, OneDrive, Syncthing…): plain files under `LeafNotes/`.
use super::lease::{Lease, LeaseConfig, LeaseError};
use super::remote::{hash, Area, Got, Listing, Put, Remote};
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

    fn list(&self, area: Area) -> SResult<Option<Listing>> {
        let dir = self.dir.join(area.dir());
        let entries = io_retry(&self.backoff, "list", || std::fs::read_dir(&dir).and_then(|d| d.collect::<std::io::Result<Vec<_>>>())).map_err(|e| {
            let m = tf!("Couldn't read the synced notes: {e}", e = e);
            err(e, m)
        })?;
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
        Ok(Some(out))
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
