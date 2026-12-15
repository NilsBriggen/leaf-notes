//! `.leafbak`: the whole notes folder as one encrypted file, under a password of its own.
//!
//! The plain notes never touch the disk on the way: files are read, framed and encrypted in memory
//! chunk by chunk, and only ciphertext is written (to a temporary name beside the target, renamed
//! when complete). A restore authenticates the entire file first and only then writes anything.
//!
//! # Format, version 1
//!
//! ```text
//! header      64 bytes  "LEAFBAK\0", version (1), kdf_v (1 = Argon2id 0x13), 2 zero bytes,
//!                       m_kib, t_cost, p_cost (u32 LE), salt (16), nonce prefix (8),
//!                       chunk size (u32 LE, a power of two from 4 KiB to 1 MiB), 12 zero bytes
//! key check   32 bytes  HKDF-SHA256(master, info = "key-check" ‖ header)
//! chunks                AES-256-GCM of the payload in `chunk size` pieces (the last one shorter, maybe
//!                       empty), each followed by its 16-byte tag
//! ```
//!
//! `master` is Argon2id(password, salt) with the header's cost (range-checked before any memory is
//! allocated, see [`KdfParams::validate`]). The chunk key is HKDF-SHA256(master, info = "payload" ‖
//! header). Chunk `i` uses nonce `prefix ‖ i (u32 BE)` and AAD `header ‖ i (u64 LE) ‖ last (u8)`, so
//! chunks can't be reordered, dropped, duplicated or cut off at a chunk boundary, and the header
//! can't be edited, without a tag failing. The key check tells a wrong password apart from a
//! damaged file (and commits the file to one key; GCM alone doesn't).
//!
//! The payload is a sequence of records: a manifest (`3`, u32 LE length, JSON), then one record per
//! file (`1`, u16 LE name length, name, u64 LE size, bytes), then the end (`2`, u64 LE file count).
//! Names are relative, `/`-separated, and checked again on restore: nothing can be written outside
//! the folder being restored into.
use crate::error::VaultError;
use crate::model::KdfParams;
use crate::vault::{self, cipher, Key};
use aes_gcm::aead::AeadInOut;
use aes_gcm::Aes256Gcm;
use base64::Engine;
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

/// File name extension of an encrypted backup.
pub const EXTENSION: &str = "leafbak";
const MAGIC: &[u8; 8] = b"LEAFBAK\0";
/// The format version this app writes and reads.
pub const VERSION: u8 = 1;
const HEADER: usize = 64;
const CHECK: usize = 32;
const TAG: usize = 16;
const CHUNK: u32 = 64 * 1024;
const CHUNK_RANGE: std::ops::RangeInclusive<u32> = 4096..=(1 << 20);

const REC_FILE: u8 = 1;
const REC_END: u8 = 2;
const REC_MANIFEST: u8 = 3;
const MAX_NAME: usize = 1024;
const MAX_MANIFEST: u32 = 64 * 1024;
const MAX_FILES: u64 = 10_000_000;

/// The cost a backup's key is derived with: dearer than a section lock's (a backup file is made
/// rarely and may sit on a cloud drive for years), still fine on a phone. 64 MiB, 3 passes, 1 lane.
pub const BACKUP_KDF: KdfParams = KdfParams { kdf_v: vault::KDF_ARGON2ID_V1, m_kib: 64 * 1024, t_cost: 3, p_cost: 1 };

/// Folders of the notes folder that are not part of a backup: older backups, exported files, the
/// decrypted copies handed to other apps (`opened`), logs and files still arriving.
const SKIP_DIRS: &[&str] = &["backups", "exports", "opened", "logs", "incoming", "restored"];
/// Files that belong to this device and this run, not to the notes: the open lock, the crash journal
/// (empty after the flush that precedes a backup), this device's sync bookkeeping (merge base, health,
/// resumable uploads, clean-up state), the search index (rebuilt from the pages), and the AI and sync
/// settings, which hold API keys, the WebDAV password and the Google token in plain text where
/// there's no keyring. A restore never reads any of these, so leaving them out loses nothing.
const SKIP_FILES: &[&str] = &[
    ".lock",
    "journal.wal",
    "journal.wal.discarded",
    ".sync.lease",
    "sync.json",
    "sync-base.json",
    "sync-health.json",
    "sync-uploads.json",
    "sync-gc.json",
    "search-index.json",
    "ai-settings.json",
];

/// Why a backup couldn't be written, checked or restored.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("This isn't a Leaf Notes backup.")]
    NotABackup,
    #[error("This backup was made by a newer version of Leaf Notes.")]
    Newer,
    #[error("Wrong password for this backup.")]
    WrongPassword,
    /// A tag failed, the file ends too early or goes on after its end, or a record makes no sense.
    #[error("This backup is damaged or was changed after it was made.")]
    Damaged,
    #[error("This backup holds a file name that isn't allowed: {0}")]
    UnsafeName(String),
    #[error("Restore into an empty folder: {0} already has files in it.")]
    TargetNotEmpty(PathBuf),
    #[error("{0} changed while the backup was being made. Try again.")]
    Changed(String),
    #[error("A backup needs a password.")]
    NoPassword,
    #[error("{0}")]
    Vault(#[from] VaultError),
    #[error("{0}")]
    Io(#[from] io::Error),
}

impl From<BackupError> for String {
    fn from(e: BackupError) -> String {
        e.to_string()
    }
}

/// What the backup says about itself (written first, inside the encryption).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    /// Version of the app that made it.
    pub app: String,
    /// When, in seconds since 1970.
    pub created: u64,
    pub files: u64,
    pub bytes: u64,
}

/// How much a backup or restore moved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub files: u64,
    pub bytes: u64,
}

// ---------- the header and the keys ----------

struct Header {
    bytes: [u8; HEADER],
    params: KdfParams,
    salt: [u8; 16],
    prefix: [u8; 8],
    chunk: u32,
}

fn u32_at(b: &[u8; HEADER], at: usize) -> u32 {
    let mut x = [0u8; 4];
    x.copy_from_slice(&b[at..at + 4]);
    u32::from_le_bytes(x)
}

impl Header {
    fn new(params: KdfParams, chunk: u32) -> Result<Header, BackupError> {
        params.validate()?;
        let mut salt = [0u8; 16];
        let mut prefix = [0u8; 8];
        getrandom::fill(&mut salt).map_err(|e| VaultError::Random(e.to_string()))?;
        getrandom::fill(&mut prefix).map_err(|e| VaultError::Random(e.to_string()))?;
        let mut b = [0u8; HEADER];
        b[..8].copy_from_slice(MAGIC);
        b[8] = VERSION;
        b[9] = params.kdf_v;
        b[12..16].copy_from_slice(&params.m_kib.to_le_bytes());
        b[16..20].copy_from_slice(&params.t_cost.to_le_bytes());
        b[20..24].copy_from_slice(&params.p_cost.to_le_bytes());
        b[24..40].copy_from_slice(&salt);
        b[40..48].copy_from_slice(&prefix);
        b[48..52].copy_from_slice(&chunk.to_le_bytes());
        Ok(Header { bytes: b, params, salt, prefix, chunk })
    }

    /// Check a header read from a file before any key is derived: it comes from a file that may be
    /// anything, so every field is range-checked (the cost bounds the memory Argon2id will take).
    fn parse(b: [u8; HEADER]) -> Result<Header, BackupError> {
        if &b[..8] != MAGIC {
            return Err(BackupError::NotABackup);
        }
        if b[8] > VERSION {
            return Err(BackupError::Newer);
        }
        if b[8] != VERSION || b[10..12] != [0, 0] || b[52..].iter().any(|&x| x != 0) {
            return Err(BackupError::Damaged);
        }
        let params = KdfParams { kdf_v: b[9], m_kib: u32_at(&b, 12), t_cost: u32_at(&b, 16), p_cost: u32_at(&b, 20) };
        match params.validate() {
            Ok(()) => {}
            Err(VaultError::Newer) => return Err(BackupError::Newer),
            Err(_) => return Err(BackupError::Damaged),
        }
        let chunk = u32_at(&b, 48);
        if !CHUNK_RANGE.contains(&chunk) || !chunk.is_power_of_two() {
            return Err(BackupError::Damaged);
        }
        let mut salt = [0u8; 16];
        salt.copy_from_slice(&b[24..40]);
        let mut prefix = [0u8; 8];
        prefix.copy_from_slice(&b[40..48]);
        Ok(Header { bytes: b, params, salt, prefix, chunk })
    }

    /// The chunk key and the key check, from the password.
    fn keys(&self, password: &str) -> Result<(Key, Zeroizing<[u8; CHECK]>), BackupError> {
        let salt = base64::engine::general_purpose::STANDARD.encode(self.salt);
        let master = vault::derive_key_with(password, &salt, &self.params)?;
        let (mut prk, hk) = Hkdf::<Sha256>::extract(Some(b"leafnotes-leafbak-v1"), master.as_bytes());
        prk.as_mut_slice().zeroize();
        let key = Key::derive_with(|k| hk.expand_multi_info(&[b"payload".as_slice(), &self.bytes], k)).map_err(|_| BackupError::Damaged)?;
        let mut check = Zeroizing::new([0u8; CHECK]);
        hk.expand_multi_info(&[b"key-check".as_slice(), &self.bytes], &mut check[..]).map_err(|_| BackupError::Damaged)?;
        Ok((key, check))
    }

    fn nonce(&self, i: u64) -> Result<[u8; 12], BackupError> {
        let i = u32::try_from(i).map_err(|_| BackupError::Damaged)?;
        let mut n = [0u8; 12];
        n[..8].copy_from_slice(&self.prefix);
        n[8..].copy_from_slice(&i.to_be_bytes());
        Ok(n)
    }

    fn aad(&self, i: u64, last: bool) -> Vec<u8> {
        let mut a = Vec::with_capacity(HEADER + 9);
        a.extend_from_slice(&self.bytes);
        a.extend_from_slice(&i.to_le_bytes());
        a.push(last as u8);
        a
    }
}

/// Equal without an early exit (the key check is compared against what a password gives).
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ---------- the encrypted stream ----------

/// Encrypts what is written to it, one chunk at a time. The plain chunk lives in one buffer that is
/// never reallocated and is scrubbed after every chunk and when dropped.
struct ChunkWriter<W: Write> {
    out: W,
    header: Header,
    aead: Aes256Gcm,
    buf: Zeroizing<Vec<u8>>,
    index: u64,
}

impl<W: Write> ChunkWriter<W> {
    fn new(mut out: W, header: Header, password: &str) -> Result<Self, BackupError> {
        let (key, check) = header.keys(password)?;
        out.write_all(&header.bytes)?;
        out.write_all(&check[..])?;
        let cap = header.chunk as usize + TAG;
        Ok(ChunkWriter { out, aead: cipher(&key), buf: Zeroizing::new(Vec::with_capacity(cap)), header, index: 0 })
    }

    fn seal(&mut self, last: bool) -> Result<(), BackupError> {
        let nonce = self.header.nonce(self.index)?;
        let aad = self.header.aad(self.index, last);
        self.aead.encrypt_in_place((&nonce).into(), &aad, &mut *self.buf).map_err(|_| VaultError::Encrypt)?;
        self.out.write_all(&self.buf)?;
        self.buf.zeroize();
        self.buf.clear();
        self.index += 1;
        Ok(())
    }

    fn put(&mut self, mut data: &[u8]) -> Result<(), BackupError> {
        let chunk = self.header.chunk as usize;
        while !data.is_empty() {
            // a full chunk is sealed only once more data follows: the last chunk must be marked last
            if self.buf.len() == chunk {
                self.seal(false)?;
            }
            let n = (chunk - self.buf.len()).min(data.len());
            self.buf.extend_from_slice(&data[..n]);
            data = &data[n..];
        }
        Ok(())
    }

    fn finish(mut self) -> Result<W, BackupError> {
        self.seal(true)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// Decrypts and authenticates a backup, one chunk at a time. Hands out plain bytes only from chunks
/// whose tag held; a file that stops at a chunk boundary fails because that chunk isn't marked last.
struct ChunkReader<R: Read> {
    inner: R,
    header: Header,
    aead: Aes256Gcm,
    buf: Zeroizing<Vec<u8>>,
    pos: usize,
    index: u64,
    /// One byte read ahead to learn whether the chunk just read was the last.
    peek: Option<u8>,
    done: bool,
}

/// Read until `buf` is full or the input ends; how much was read.
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

impl<R: Read> ChunkReader<R> {
    fn open(mut inner: R, password: &str) -> Result<Self, BackupError> {
        let mut hb = [0u8; HEADER];
        if read_full(&mut inner, &mut hb)? < HEADER {
            return Err(BackupError::NotABackup);
        }
        let header = Header::parse(hb)?;
        let mut stored = [0u8; CHECK];
        if read_full(&mut inner, &mut stored)? < CHECK {
            return Err(BackupError::Damaged);
        }
        let (key, check) = header.keys(password)?;
        if !same(&stored, &check[..]) {
            return Err(BackupError::WrongPassword);
        }
        let cap = header.chunk as usize + TAG;
        Ok(ChunkReader { inner, aead: cipher(&key), buf: Zeroizing::new(Vec::with_capacity(cap)), header, pos: 0, index: 0, peek: None, done: false })
    }

    /// Decrypt the next chunk into `buf`. False when the last chunk has been used up already.
    fn next_chunk(&mut self) -> Result<bool, BackupError> {
        if self.done {
            return Ok(false);
        }
        let full = self.header.chunk as usize + TAG;
        self.buf.zeroize();
        self.buf.clear();
        self.buf.resize(full, 0);
        let mut n = 0;
        if let Some(b) = self.peek.take() {
            self.buf[0] = b;
            n = 1;
        }
        n += read_full(&mut self.inner, &mut self.buf[n..])?;
        let last = if n < full {
            true
        } else {
            let mut one = [0u8; 1];
            match read_full(&mut self.inner, &mut one)? {
                0 => true,
                _ => {
                    self.peek = Some(one[0]);
                    false
                }
            }
        };
        if n < TAG {
            return Err(BackupError::Damaged);
        }
        self.buf.truncate(n);
        let nonce = self.header.nonce(self.index)?;
        let aad = self.header.aad(self.index, last);
        self.aead.decrypt_in_place((&nonce).into(), &aad, &mut *self.buf).map_err(|_| BackupError::Damaged)?;
        self.index += 1;
        self.pos = 0;
        self.done = last;
        Ok(true)
    }

    /// Fill `out` exactly from the decrypted stream.
    fn take(&mut self, out: &mut [u8]) -> Result<(), BackupError> {
        let mut at = 0;
        while at < out.len() {
            if self.pos == self.buf.len() && !self.next_chunk()? {
                return Err(BackupError::Damaged);
            }
            let n = (self.buf.len() - self.pos).min(out.len() - at);
            out[at..at + n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
            self.pos += n;
            at += n;
        }
        Ok(())
    }

    /// The stream must end exactly here: no plain bytes and no chunks after the end record.
    fn expect_end(&mut self) -> Result<(), BackupError> {
        if self.pos != self.buf.len() {
            return Err(BackupError::Damaged);
        }
        if !self.done {
            // the stream ended in plain terms right at a chunk's end: the next chunk must be the last
            // and empty (an empty stream's only chunk), and it is still authenticated
            self.next_chunk()?;
            if !self.buf.is_empty() || !self.done {
                return Err(BackupError::Damaged);
            }
        }
        if self.peek.is_some() {
            return Err(BackupError::Damaged);
        }
        let mut one = [0u8; 1];
        if read_full(&mut self.inner, &mut one)? != 0 {
            return Err(BackupError::Damaged);
        }
        Ok(())
    }

    fn u8(&mut self) -> Result<u8, BackupError> {
        let mut b = [0u8; 1];
        self.take(&mut b)?;
        Ok(b[0])
    }

    fn u16(&mut self) -> Result<u16, BackupError> {
        let mut b = [0u8; 2];
        self.take(&mut b)?;
        Ok(u16::from_le_bytes(b))
    }

    fn u32(&mut self) -> Result<u32, BackupError> {
        let mut b = [0u8; 4];
        self.take(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    fn u64(&mut self) -> Result<u64, BackupError> {
        let mut b = [0u8; 8];
        self.take(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }
}

// ---------- which files ----------

/// A name as it is stored: relative, `/`-separated, no empty, `.` or `..` parts, nothing a
/// file system could read as a drive, a root or a second separator.
pub fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.contains(['\\', ':', '\0'])
        && name.split('/').all(|c| !c.is_empty() && c != "." && c != ".." && !c.chars().any(char::is_control))
}

/// The files of the notes folder `dir` a backup holds, as relative names, sorted. Only regular
/// files: symbolic links are not followed, so a backup can't pull in something outside the folder.
pub fn vault_files(dir: &Path) -> io::Result<Vec<String>> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) -> io::Result<()> {
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
            let t = e.file_type()?;
            let full = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if t.is_dir() {
                if rel.is_empty() && SKIP_DIRS.contains(&name.as_str()) {
                    continue;
                }
                walk(&e.path(), &full, out)?;
            } else if t.is_file() {
                let skip = (rel.is_empty() && SKIP_FILES.contains(&name.as_str()))
                    || name.ends_with(".tmp")
                    || name.ends_with(".part")
                    || name.ends_with(&format!(".{EXTENSION}"));
                if !skip && safe_name(&full) {
                    out.push(full);
                }
            }
        }
        Ok(())
    }
    let mut out = vec![];
    walk(dir, "", &mut out)?;
    out.sort();
    Ok(out)
}

// ---------- writing ----------

/// Write a backup of `names` (relative to `dir`) to `out`.
pub fn write_archive<W: Write>(out: W, dir: &Path, names: &[String], password: &str, params: &KdfParams) -> Result<Summary, BackupError> {
    write_archive_chunked(out, dir, names, password, params, CHUNK).map(|(s, _)| s)
}

fn write_archive_chunked<W: Write>(out: W, dir: &Path, names: &[String], password: &str, params: &KdfParams, chunk: u32) -> Result<(Summary, W), BackupError> {
    if password.is_empty() {
        return Err(BackupError::NoPassword);
    }
    let mut sizes = Vec::with_capacity(names.len());
    for n in names {
        if !safe_name(n) {
            return Err(BackupError::UnsafeName(n.clone()));
        }
        sizes.push(std::fs::symlink_metadata(dir.join(n))?.len());
    }
    let manifest =
        Manifest { app: env!("CARGO_PKG_VERSION").to_string(), created: crate::model::now_secs(), files: names.len() as u64, bytes: sizes.iter().sum() };
    let mut w = ChunkWriter::new(out, Header::new(*params, chunk)?, password)?;
    let m = serde_json::to_vec(&manifest).map_err(VaultError::from)?;
    w.put(&[REC_MANIFEST])?;
    w.put(&(m.len() as u32).to_le_bytes())?;
    w.put(&m)?;
    let mut buf = Zeroizing::new(vec![0u8; 64 * 1024]);
    for (name, &len) in names.iter().zip(&sizes) {
        let mut f = std::fs::File::open(dir.join(name))?;
        w.put(&[REC_FILE])?;
        w.put(&(name.len() as u16).to_le_bytes())?;
        w.put(name.as_bytes())?;
        w.put(&len.to_le_bytes())?;
        let mut left = len;
        while left > 0 {
            let want = (buf.len() as u64).min(left) as usize;
            let got = read_full(&mut f, &mut buf[..want])?;
            if got == 0 {
                return Err(BackupError::Changed(name.clone()));
            }
            w.put(&buf[..got])?;
            left -= got as u64;
        }
        // grew since it was measured: the size in the record would be wrong
        if f.read(&mut buf[..1])? != 0 {
            return Err(BackupError::Changed(name.clone()));
        }
    }
    w.put(&[REC_END])?;
    w.put(&(names.len() as u64).to_le_bytes())?;
    let out = w.finish()?;
    Ok((Summary { files: manifest.files, bytes: manifest.bytes }, out))
}

/// Back up the notes folder `dir` to `dst` (replaced if it exists). Only ciphertext is written: to
/// a temporary file next to `dst`, renamed over it once complete, removed if anything goes wrong.
pub fn export(dir: &Path, dst: &Path, password: &str, params: &KdfParams) -> Result<Summary, BackupError> {
    let names = vault_files(dir)?;
    let parent = dst.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let tmp = dst.with_extension(format!("{}.tmp", crate::model::new_id()));
    let done = (|| {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let f = o.open(&tmp)?;
        let (s, w) = write_archive_chunked(io::BufWriter::new(f), dir, &names, password, params, CHUNK)?;
        w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&tmp, dst)?;
        Ok(s)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

// ---------- reading ----------

/// Read the records of a backup: the manifest, then every file to `sink` (name, size, reader of
/// exactly that many plain bytes). The whole stream, its end and its counts are checked.
fn read_archive<R: Read>(
    src: R,
    password: &str,
    mut sink: impl FnMut(&str, u64, &mut dyn FnMut(&mut [u8]) -> Result<usize, BackupError>) -> Result<(), BackupError>,
) -> Result<Manifest, BackupError> {
    let mut r = ChunkReader::open(src, password)?;
    if r.u8()? != REC_MANIFEST {
        return Err(BackupError::Damaged);
    }
    let mlen = r.u32()?;
    if mlen > MAX_MANIFEST {
        return Err(BackupError::Damaged);
    }
    let mut m = vec![0u8; mlen as usize];
    r.take(&mut m)?;
    let manifest: Manifest = serde_json::from_slice(&m).map_err(|_| BackupError::Damaged)?;
    if manifest.files > MAX_FILES {
        return Err(BackupError::Damaged);
    }
    let (mut files, mut bytes) = (0u64, 0u64);
    loop {
        match r.u8()? {
            REC_FILE => {
                let nlen = r.u16()? as usize;
                if nlen == 0 || nlen > MAX_NAME {
                    return Err(BackupError::Damaged);
                }
                let mut nb = vec![0u8; nlen];
                r.take(&mut nb)?;
                let name = String::from_utf8(nb).map_err(|_| BackupError::Damaged)?;
                if !safe_name(&name) {
                    return Err(BackupError::UnsafeName(name));
                }
                let len = r.u64()?;
                files += 1;
                bytes = bytes.checked_add(len).ok_or(BackupError::Damaged)?;
                if files > manifest.files || bytes > manifest.bytes {
                    return Err(BackupError::Damaged);
                }
                let mut left = len;
                let mut pull = |out: &mut [u8]| -> Result<usize, BackupError> {
                    let n = (out.len() as u64).min(left) as usize;
                    r.take(&mut out[..n])?;
                    left -= n as u64;
                    Ok(n)
                };
                sink(&name, len, &mut pull)?;
                // whatever the sink didn't want is still read (and authenticated)
                let mut rest = Zeroizing::new(vec![0u8; 64 * 1024]);
                while pull(&mut rest[..])? > 0 {}
            }
            REC_END => {
                if r.u64()? != files || files != manifest.files || bytes != manifest.bytes {
                    return Err(BackupError::Damaged);
                }
                r.expect_end()?;
                return Ok(manifest);
            }
            _ => return Err(BackupError::Damaged),
        }
    }
}

/// Check a backup from start to end with `password` without writing anything.
pub fn verify(src: &Path, password: &str) -> Result<Manifest, BackupError> {
    let f = io::BufReader::new(std::fs::File::open(src)?);
    read_archive(f, password, |_, _, _| Ok(()))
}

/// Restore a backup into `target`, a folder that doesn't exist yet or is empty. The whole backup is
/// authenticated first; only then are files written. If writing fails half way, what was written
/// is removed again, so `target` holds either the whole backup or nothing.
pub fn restore(src: &Path, password: &str, target: &Path) -> Result<Summary, BackupError> {
    let existed = target.exists();
    if existed && std::fs::read_dir(target)?.next().is_some() {
        return Err(BackupError::TargetNotEmpty(target.to_path_buf()));
    }
    let manifest = verify(src, password)?;
    std::fs::create_dir_all(target)?;
    let mut summary = Summary::default();
    let f = io::BufReader::new(std::fs::File::open(src)?);
    let res = read_archive(f, password, |name, _len, pull| {
        let path = target.join(name);
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        let mut o = std::fs::OpenOptions::new();
        // never over an existing file (a name twice in one backup is damage)
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut out = o.open(&path).map_err(|e| if e.kind() == io::ErrorKind::AlreadyExists { BackupError::Damaged } else { e.into() })?;
        let mut buf = Zeroizing::new(vec![0u8; 64 * 1024]);
        loop {
            let n = pull(&mut buf[..])?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            summary.bytes += n as u64;
        }
        out.sync_all()?;
        summary.files += 1;
        Ok(())
    });
    match res {
        Ok(m) if m == manifest => Ok(summary),
        other => {
            // the file changed between the check and the restore: nothing of it stays
            if existed {
                if let Ok(rd) = std::fs::read_dir(target) {
                    for e in rd.flatten() {
                        let p = e.path();
                        let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
                    }
                }
            } else {
                let _ = std::fs::remove_dir_all(target);
            }
            Err(other.err().unwrap_or(BackupError::Damaged))
        }
    }
}

#[cfg(test)]
mod tests;
