//! Big attachments (PDFs, recordings) go up in chunks, and an upload that broke off carries on
//! where it stopped instead of starting over.
//!
//! How it resumes depends on the place: Google Drive keeps a resumable upload session (its address
//! is kept in this journal), Nextcloud and ownCloud keep the chunks already sent in an upload
//! folder whose name follows from the file (so nothing needs remembering), and a shared folder keeps
//! the partly copied `.part` file. The journal (`sync-uploads.json` in the data folder) lists the
//! uploads still under way, for resuming and for the Sync health panel.
use crate::storage::{set_private_perms, write_atomic};
use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const JOURNAL_FILE: &str = "sync-uploads.json";
/// Google keeps an upload session for a week; one older than this starts over.
const MAX_AGE_SECS: u64 = 6 * 86_400;

/// Sizes for chunked uploads.
#[derive(Clone, Copy, Debug)]
pub(super) struct Chunking {
    /// Files at least this big go up in chunks.
    pub threshold: u64,
    /// Bytes per chunk.
    pub chunk: u64,
}

impl Chunking {
    /// Google Drive: chunks must be a multiple of 256 KiB.
    pub(super) fn drive() -> Self {
        if cfg!(test) {
            return Self::test();
        }
        Self { threshold: 8 << 20, chunk: 8 << 20 }
    }

    /// Nextcloud chunked upload v2: chunks of 5 MB to 5 GB (only the last may be smaller).
    pub(super) fn dav() -> Self {
        if cfg!(test) {
            return Self::test();
        }
        Self { threshold: 10 << 20, chunk: 10 << 20 }
    }

    pub(super) fn test() -> Self {
        Self { threshold: 96 << 10, chunk: 64 << 10 }
    }

    /// How many chunks a file of `size` bytes takes.
    pub(super) fn count(&self, size: u64) -> u64 {
        size.div_ceil(self.chunk).max(1)
    }
}

/// Read `len` bytes at `offset` of a file.
pub(super) fn read_chunk(path: &Path, offset: u64, len: u64) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::with_capacity(len as usize);
    f.take(len).read_to_end(&mut buf)?;
    if buf.len() as u64 != len {
        return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the file got shorter while it was being sent"));
    }
    Ok(buf)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Unfinished {
    /// Where the notes sync to (`SyncSettings::target`).
    pub target: String,
    pub name: String,
    pub size: u64,
    /// The provider's handle to resume with (Google Drive: the session address), or empty.
    #[serde(default)]
    pub session: String,
    /// When it started (this device's clock: only compared with itself).
    pub started: u64,
}

#[derive(Serialize, Deserialize, Default)]
struct JournalFile {
    #[serde(default)]
    uploads: Vec<Unfinished>,
}

/// The uploads under way for one sync target.
pub(super) struct Journal {
    path: Option<PathBuf>,
    target: String,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn load(path: &Path) -> JournalFile {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Every unfinished upload this device knows of (all targets).
pub fn unfinished(home: &Path) -> Vec<Unfinished> {
    load(&home.join(JOURNAL_FILE)).uploads
}

impl Journal {
    pub(super) fn new(home: &Path, target: String) -> Self {
        Self { path: Some(home.join(JOURNAL_FILE)), target }
    }

    /// A journal that keeps nothing.
    #[cfg(test)]
    pub(super) fn none() -> Self {
        Self { path: None, target: String::new() }
    }

    fn edit(&self, f: impl FnOnce(&mut Vec<Unfinished>)) {
        let Some(path) = &self.path else { return };
        let mut j = load(path);
        f(&mut j.uploads);
        let now = now_secs();
        j.uploads.retain(|u| now.saturating_sub(u.started) < MAX_AGE_SECS && u.started <= now + 86_400);
        if let Ok(b) = serde_json::to_vec(&j) {
            if write_atomic(path, &b).is_ok() {
                set_private_perms(path);
            }
        }
    }

    /// The upload of `name` (`size` bytes) under way, if any (and not too old to resume).
    pub(super) fn find(&self, name: &str, size: u64) -> Option<Unfinished> {
        let now = now_secs();
        load(self.path.as_ref()?)
            .uploads
            .into_iter()
            .find(|u| u.target == self.target && u.name == name && u.size == size && now.saturating_sub(u.started) < MAX_AGE_SECS)
    }

    /// Note an upload as under way (replacing an older note for the same file).
    pub(super) fn start(&self, name: &str, size: u64, session: &str) {
        let u = Unfinished { target: self.target.clone(), name: name.into(), size, session: session.into(), started: now_secs() };
        self.edit(|v| {
            v.retain(|x| !(x.target == u.target && x.name == u.name));
            v.push(u);
        });
    }

    /// The upload of `name` is done (or can't be resumed).
    pub(super) fn done(&self, name: &str) {
        let t = self.target.clone();
        self.edit(|v| v.retain(|x| !(x.target == t && x.name == name)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_keeps_one_entry_per_file_and_target() {
        let home = std::env::temp_dir().join(format!("ln-journal-{}", crate::model::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let a = Journal::new(&home, "a".into());
        let b = Journal::new(&home, "b".into());
        a.start("1.wav", 100, "s1");
        a.start("1.wav", 100, "s2");
        b.start("1.wav", 100, "other");
        assert_eq!(a.find("1.wav", 100).unwrap().session, "s2");
        assert!(a.find("1.wav", 101).is_none(), "another size is another file");
        assert_eq!(unfinished(&home).len(), 2);
        a.done("1.wav");
        assert!(a.find("1.wav", 100).is_none());
        assert_eq!(b.find("1.wav", 100).unwrap().session, "other");
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn reads_exact_chunks() {
        let dir = std::env::temp_dir().join(format!("ln-chunk-{}", crate::model::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("f");
        std::fs::write(&p, (0..=255u8).collect::<Vec<_>>()).unwrap();
        assert_eq!(read_chunk(&p, 250, 6).unwrap(), vec![250, 251, 252, 253, 254, 255]);
        assert!(read_chunk(&p, 250, 7).is_err(), "a short read is an error, never a short chunk");
        let c = Chunking { threshold: 10, chunk: 4 };
        assert_eq!((c.count(0), c.count(4), c.count(5), c.count(9)), (1, 1, 2, 3));
        let _ = std::fs::remove_dir_all(dir);
    }
}
