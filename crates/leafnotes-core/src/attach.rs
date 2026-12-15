//! Pictures, PDFs and recordings of locked sections, encrypted on disk (and so in every sync target).
//!
//! Key hierarchy (the same one the page JSON uses, one level further down):
//! password ──Argon2id──▶ section key (vault.rs) ──HKDF-SHA256(info = "file-key" ‖ section salt)──▶ file key.
//! Sections sharing a password and salt (a page deleted from a locked section goes to the bin as its
//! own one-page locked section) share the file key, so their files open with either.
//!
//! File format `LNENC` v1, built for streaming and seeking (multi-hour recordings play from disk):
//! - header, 40 bytes: `"LNENC"`, version `1`, key id (8), nonce prefix (8), chunk size (u32 LE),
//!   plain length (u64 LE), 6 zero bytes;
//! - then the plain bytes in chunks of `chunk size` (the last one shorter; an empty file still has one
//!   empty chunk), each sealed with AES-256-GCM and followed by its 16-byte tag.
//!
//! Chunk `i` uses nonce `prefix ‖ i (u32 BE)` and AAD `header ‖ i (u32 LE) ‖ last (u8)`: chunks can't
//! be swapped, dropped, truncated or moved to another file without the tag check failing.
//!
//! An encrypted file's name carries the key id in its stem (`123.png` → `123_e<16 hex>.png`), so names
//! stay unique per key, a PDF and its printed pages (`123-page2.png`) keep their shared stem, and taking a
//! lock off a section turns the names back into the plain ones.
use crate::model::{collect_page_files, new_id, Kind, Page};
use crate::vault::cipher;
use crate::vault::Key;
use aes_gcm::aead::AeadInOut;
use aes_gcm::Aes256Gcm;
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use zeroize::{Zeroize, Zeroizing};

const MAGIC: &[u8; 5] = b"LNENC";
const VERSION: u8 = 1;
const HEADER: usize = 40;
const CHUNK: u32 = 64 * 1024;
const TAG: usize = 16;
const MARK: &str = "_e";

/// First 8 bytes of a SHA-256 over the file key: tells which key a file needs without revealing it.
pub type KeyId = [u8; 8];

/// The file key of a locked section: derived from its section key and salt.
// HKDF-SHA256 can give up to 255 x 32 bytes: asking it for 32 can't fail, so the `expect` below never fires.
#[allow(clippy::expect_used)]
pub fn file_key(section_key: &Key, lock_salt: &str) -> Key {
    let (mut prk, hkdf) = Hkdf::<Sha256>::extract(Some(b"leafnotes-attachments-v1"), section_key.as_bytes());
    // `extract` hands the pseudorandom key out as well: scrub our copy. The `Hkdf` is the keyed HMAC state,
    // scrubbed when it drops at the end of this function (sha2's `zeroize` feature, see Cargo.toml).
    prk.as_mut_slice().zeroize();
    let info = [b"file-key".as_slice(), lock_salt.as_bytes()];
    // derived straight into the key's own (scrubbed) buffer: no copy of it left on the stack
    Key::derive_with(|k| hkdf.expand_multi_info(&info, k)).expect("HKDF-SHA256 gives 32 bytes")
}

pub fn key_id(k: &Key) -> KeyId {
    // the hasher has seen the key: it is scrubbed when dropped (sha2's `zeroize` feature)
    let mut h = Sha256::new();
    h.update(b"leafnotes-attachment-key-id\0");
    h.update(k.as_bytes());
    let mut d = h.finalize();
    let mut id = [0u8; 8];
    id.copy_from_slice(&d[..8]);
    d.as_mut_slice().zeroize();
    id
}

fn hex(id: &KeyId) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------- the keys of opened locked sections (memory only) ----------

/// File keys of the locked sections open right now, per owner (each window's app state is one owner,
/// so tests running side by side never see each other's keys). Background readers (pictures, audio,
/// PDF printing) look keys up here by the key id in a file's header.
static RING: Mutex<Vec<(u64, KeyId, Key)>> = Mutex::new(Vec::new());

/// Replace the keys `owner` has open.
pub fn set_keys(owner: u64, keys: impl IntoIterator<Item = Key>) {
    let mut ring = RING.lock().unwrap_or_else(|e| e.into_inner());
    ring.retain(|(o, ..)| *o != owner);
    for k in keys {
        let id = key_id(&k);
        if !ring.iter().any(|(o, i, _)| *o == owner && *i == id) {
            ring.push((owner, id, k));
        }
    }
}

fn lookup(id: &KeyId) -> Option<Key> {
    RING.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(_, i, _)| i == id).map(|(.., k)| k.clone())
}

fn nonce(prefix: &[u8; 8], i: u64) -> io::Result<[u8; 12]> {
    let i = u32::try_from(i).map_err(|_| io::Error::other("attachment too large"))?;
    let mut n = [0u8; 12];
    n[..8].copy_from_slice(prefix);
    n[8..].copy_from_slice(&i.to_be_bytes());
    Ok(n)
}

/// `N` bytes of the header from `at`. The header is a fixed-size array and every caller names a range
/// inside it, so this never panics.
fn field<const N: usize>(header: &[u8; HEADER], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    out.copy_from_slice(&header[at..at + N]);
    out
}

fn aad(header: &[u8; HEADER], i: u64, last: bool) -> Vec<u8> {
    let mut a = Vec::with_capacity(HEADER + 5);
    a.extend_from_slice(header);
    a.extend_from_slice(&(i as u32).to_le_bytes());
    a.push(last as u8);
    a
}

fn chunks(len: u64, chunk: u64) -> u64 {
    len.div_ceil(chunk).max(1)
}

// ---------- reading ----------

/// Decrypting reader with random access: holds one decrypted chunk (scrubbed when dropped).
pub struct SealedReader<R> {
    inner: R,
    key: Aes256Gcm,
    header: [u8; HEADER],
    prefix: [u8; 8],
    chunk: u64,
    len: u64,
    pos: u64,
    buf: Zeroizing<Vec<u8>>,
    loaded: Option<u64>,
}

impl<R: Read + Seek> SealedReader<R> {
    fn new(mut inner: R, header: [u8; HEADER]) -> io::Result<Self> {
        if &header[..5] != MAGIC || header[5] != VERSION {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not an encrypted attachment of this version"));
        }
        let id: KeyId = field(&header, 6);
        let prefix: [u8; 8] = field(&header, 14);
        let chunk = u32::from_le_bytes(field(&header, 22)) as u64;
        let len = u64::from_le_bytes(field(&header, 26));
        if chunk == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "damaged attachment"));
        }
        let key = lookup(&id).ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "this file belongs to a locked section"))?;
        let want = HEADER as u64 + len + chunks(len, chunk) * TAG as u64;
        if inner.seek(SeekFrom::End(0))? != want {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "damaged attachment (wrong length)"));
        }
        Ok(Self { inner, key: cipher(&key), header, prefix, chunk, len, pos: 0, buf: Zeroizing::new(Vec::new()), loaded: None })
    }

    /// Length of the plain contents.
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn load(&mut self, i: u64) -> io::Result<()> {
        let n = chunks(self.len, self.chunk);
        let plain = self.chunk.min(self.len.saturating_sub(i * self.chunk)) as usize;
        self.loaded = None;
        self.buf.clear();
        self.buf.resize(plain + TAG, 0);
        self.inner.seek(SeekFrom::Start(HEADER as u64 + i * (self.chunk + TAG as u64)))?;
        self.inner.read_exact(&mut self.buf)?;
        let aad = aad(&self.header, i, i + 1 == n);
        // in place: the tag is cut off on success; on failure `loaded` stays `None` and the buffer (scrubbed on drop) is reused
        let nonce = nonce(&self.prefix, i)?;
        self.key
            .decrypt_in_place((&nonce).into(), &aad, &mut *self.buf)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the encrypted attachment is damaged or was changed"))?;
        self.loaded = Some(i);
        Ok(())
    }
}

impl<R: Read + Seek> Read for SealedReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || out.is_empty() {
            return Ok(0);
        }
        let i = self.pos / self.chunk;
        if self.loaded != Some(i) {
            self.load(i)?;
        }
        let off = (self.pos - i * self.chunk) as usize;
        let n = out.len().min(self.buf.len() - off);
        out[..n].copy_from_slice(&self.buf[off..off + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for SealedReader<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let p = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = p.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        Ok(self.pos)
    }
}

/// An attachment opened for reading: plain, or encrypted with the key of an opened locked section.
pub enum Attachment {
    Plain(std::fs::File),
    Sealed(Box<SealedReader<std::fs::File>>),
}

impl Attachment {
    /// Length of the (plain) contents.
    pub fn len(&self) -> io::Result<u64> {
        match self {
            Attachment::Plain(f) => f.metadata().map(|m| m.len()),
            Attachment::Sealed(r) => Ok(r.len()),
        }
    }

    pub fn is_sealed(&self) -> bool {
        matches!(self, Attachment::Sealed(_))
    }

    pub fn is_empty(&self) -> io::Result<bool> {
        self.len().map(|n| n == 0)
    }
}

impl Read for Attachment {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Attachment::Plain(f) => f.read(buf),
            Attachment::Sealed(r) => r.read(buf),
        }
    }
}

impl Seek for Attachment {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match self {
            Attachment::Plain(f) => f.seek(to),
            Attachment::Sealed(r) => r.seek(to),
        }
    }
}

fn read_header(f: &mut std::fs::File) -> io::Result<Option<[u8; HEADER]>> {
    let mut h = [0u8; HEADER];
    let mut got = 0;
    while got < HEADER {
        match f.read(&mut h[got..])? {
            0 => break,
            n => got += n,
        }
    }
    Ok((got == HEADER && &h[..5] == MAGIC).then_some(h))
}

/// Open an attachment for reading, decrypting it when it's encrypted (its section must be open).
pub fn open(path: &Path) -> io::Result<Attachment> {
    let mut f = std::fs::File::open(path)?;
    match read_header(&mut f)? {
        Some(h) => Ok(Attachment::Sealed(Box::new(SealedReader::new(f, h)?))),
        None => {
            f.seek(SeekFrom::Start(0))?;
            Ok(Attachment::Plain(f))
        }
    }
}

/// The whole (plain) contents of an attachment, in a buffer that is scrubbed when dropped (allocated
/// at its final size up front, so it is never reallocated with plain bytes in it).
pub fn read(path: &Path) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut a = open(path)?;
    let mut out = Zeroizing::new(Vec::with_capacity(a.len().unwrap_or(0).min(1 << 30) as usize));
    a.read_to_end(&mut out)?;
    Ok(out)
}

/// Which key an encrypted attachment needs (None: a plain file, or not readable).
pub fn sealed_with(path: &Path) -> Option<KeyId> {
    let mut f = std::fs::File::open(path).ok()?;
    read_header(&mut f).ok().flatten().map(|h| field(&h, 6))
}

/// Decode a picture attachment (plain or encrypted).
pub fn image(path: &Path) -> Option<image::DynamicImage> {
    image::ImageReader::new(io::BufReader::new(open(path).ok()?)).with_guessed_format().ok()?.decode().ok()
}

/// Width and height of a picture attachment without decoding it all.
pub fn image_dimensions(path: &Path) -> Option<(u32, u32)> {
    image::ImageReader::new(io::BufReader::new(open(path).ok()?)).with_guessed_format().ok()?.into_dimensions().ok()
}

// ---------- writing ----------

fn temp_beside(dst: &Path) -> PathBuf {
    let name = dst.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    // a leading dot: sync and the file clean-up never pick up a half-written file
    dst.with_file_name(format!(".{name}.{}.tmp", new_id()))
}

fn private_file(path: &Path) -> io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

/// Write `from` (plain, or encrypted with an open key) to `dst`, encrypted with `key`. Atomic.
pub fn encrypt_file(from: &Path, dst: &Path, key: &Key) -> io::Result<()> {
    let input = open(from)?;
    let len = input.len()?;
    seal_into(input, len, dst, key)
}

/// Encrypt `len` bytes from `input` with `key` into `dst`, through a temporary file renamed into
/// place: `dst` is either complete or untouched. `input` is closed before the rename (Windows can't
/// replace a file that is open, which matters when encrypting a file in place).
fn seal_into<R: Read>(mut input: R, len: u64, dst: &Path, key: &Key) -> io::Result<()> {
    let mut header = [0u8; HEADER];
    header[..5].copy_from_slice(MAGIC);
    header[5] = VERSION;
    header[6..14].copy_from_slice(&key_id(key));
    let mut prefix = [0u8; 8];
    getrandom::fill(&mut prefix).map_err(|e| io::Error::other(e.to_string()))?;
    header[14..22].copy_from_slice(&prefix);
    header[22..26].copy_from_slice(&CHUNK.to_le_bytes());
    header[26..34].copy_from_slice(&len.to_le_bytes());
    let k = cipher(key);
    let tmp = temp_beside(dst);
    let written = (|| {
        let mut out = io::BufWriter::new(private_file(&tmp)?);
        out.write_all(&header)?;
        let n = chunks(len, CHUNK as u64);
        let mut buf = Zeroizing::new(Vec::with_capacity(CHUNK as usize + TAG));
        for i in 0..n {
            let plain = (CHUNK as u64).min(len - i * CHUNK as u64) as usize;
            buf.clear();
            buf.resize(plain, 0);
            input.read_exact(&mut buf)?;
            let aad = aad(&header, i, i + 1 == n);
            k.encrypt_in_place((&nonce(&prefix, i)?).into(), &aad, &mut *buf).map_err(|_| io::Error::other("encryption failed"))?;
            out.write_all(&buf)?;
        }
        out.into_inner().map_err(|e| e.into_error())?.sync_all()
    })();
    drop(input);
    let done = written.and_then(|_| std::fs::rename(&tmp, dst));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Write the plain contents of `from` (an encrypted attachment whose key is open) to `dst`. Atomic.
pub fn decrypt_file(from: &Path, dst: &Path) -> io::Result<()> {
    let mut input = open(from)?;
    let tmp = temp_beside(dst);
    let written = (|| {
        let mut out = private_file(&tmp)?;
        io::copy(&mut input, &mut out)?;
        out.sync_all()
    })();
    drop(input);
    let done = written.and_then(|_| std::fs::rename(&tmp, dst));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Write `bytes` to `path`, encrypted with the open key `like` when given (printing an encrypted PDF
/// gives encrypted page pictures, and their plain bytes never touch the disk), plain otherwise. Atomic.
pub fn write_like(path: &Path, bytes: &[u8], like: Option<KeyId>) -> io::Result<()> {
    match like {
        None => crate::storage::write_atomic(path, bytes),
        Some(id) => {
            let key = lookup(&id).ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "this file belongs to a locked section"))?;
            seal_into(bytes, bytes.len() as u64, path, &key)
        }
    }
}

// ---------- names ----------

/// `(stem, rest)`: `123-page2.png` → `("123", "-page2.png")`, `123.pdf` → `("123", ".pdf")`.
fn split(name: &str) -> (&str, &str) {
    name.split_at(name.find(['.', '-']).unwrap_or(name.len()))
}

/// The stem without its key mark (`123_e0011…ff` → `123`).
fn base_stem(stem: &str) -> &str {
    match stem.rfind(MARK) {
        Some(i) if stem.len() - i - MARK.len() == 16 && stem[i + MARK.len()..].bytes().all(|b| b.is_ascii_hexdigit()) => &stem[..i],
        _ => stem,
    }
}

/// The name of `name` encrypted with key `id`.
pub fn sealed_name(name: &str, id: &KeyId) -> String {
    let (stem, rest) = split(name);
    format!("{}{MARK}{}{rest}", base_stem(stem), hex(id))
}

/// The name an encrypted attachment gets back when its section's lock is taken off.
pub fn plain_name(name: &str) -> String {
    let (stem, rest) = split(name);
    format!("{}{rest}", base_stem(stem))
}

/// True when the name says it's encrypted (the file itself is the authority: see `sealed_with`).
pub fn is_sealed_name(name: &str) -> bool {
    let (stem, _) = split(name);
    base_stem(stem).len() != stem.len()
}

/// Point every attachment reference in `pages` at its new name.
pub fn rename_refs<'a>(pages: impl IntoIterator<Item = &'a mut Page>, map: &HashMap<String, String>) {
    if map.is_empty() {
        return;
    }
    for p in pages {
        for b in &mut p.blocks {
            if let Kind::Image { file } | Kind::File { file, .. } = &mut b.kind {
                if let Some(n) = map.get(file.as_str()) {
                    *file = n.clone();
                }
            }
        }
        for r in &mut p.recordings {
            if let Some(n) = map.get(&r.file) {
                r.file = n.clone();
            }
        }
        for c in &mut p.cards {
            for f in c.img.iter_mut().chain(c.clip.as_mut().map(|k| &mut k.file)) {
                if let Some(n) = map.get(f.as_str()) {
                    *f = n.clone();
                }
            }
        }
    }
}

/// Encrypt every attachment of `pages` that isn't yet encrypted with `key` (in the folder `files`),
/// and point the pages at the encrypted copies. `busy`: a file still being written (a recording).
/// Returns `old name → new name`; the old files stay until the notes naming the new ones are saved
/// (the caller removes them then). Missing files and files that fail are left as they are.
pub fn seal_page_files(pages: &mut [Page], files: &Path, key: &Key, busy: Option<&str>) -> HashMap<String, String> {
    let id = key_id(key);
    let mut map = HashMap::new();
    for f in collect_page_files(pages) {
        let new = sealed_name(&f, &id);
        // named for this key: only ever written encrypted (no disk access needed on every save)
        if busy == Some(f.as_str()) || new == f {
            continue;
        }
        let path = files.join(&f);
        if !path.is_file() || sealed_with(&path) == Some(id) || encrypt_file(&path, &files.join(&new), key).is_err() {
            continue;
        }
        map.insert(f, new);
    }
    rename_refs(pages.iter_mut(), &map);
    map
}

/// Take the encryption off every attachment of `pages` (their section's key must be open), pointing
/// the pages at the plain copies. Returns `old name → new name`.
pub fn unseal_page_files(pages: &mut [Page], files: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for f in collect_page_files(pages) {
        let path = files.join(&f);
        if sealed_with(&path).is_none() {
            continue;
        }
        let new = plain_name(&f);
        if decrypt_file(&path, &files.join(&new)).is_err() || new == f {
            continue;
        }
        map.insert(f, new);
    }
    rename_refs(pages.iter_mut(), &map);
    map
}

/// Plain copies left behind once their encrypted counterparts exist: `123.png` when a locked
/// section lists `123_e….png` and nothing in `referenced` still names `123.png`.
pub fn stale_plaintexts(locked_files: impl IntoIterator<Item = impl AsRef<str>>, referenced: &HashSet<String>) -> Vec<String> {
    let mut out: Vec<String> = locked_files
        .into_iter()
        .filter(|f| is_sealed_name(f.as_ref()))
        .map(|f| plain_name(f.as_ref()))
        .filter(|p| !referenced.contains(p) && crate::model::safe_name(p))
        .collect();
    out.sort();
    out.dedup();
    out
}

// ---------- opening in another app ----------

/// Where decrypted copies for other apps go (emptied when a section is locked again and at start).
pub fn opened_dir() -> PathBuf {
    crate::model::data_dir().join("opened")
}

/// A path another app can open: the file itself when plain, else a decrypted copy in `opened_dir()`
/// named `display` (so the other app sees the right kind of file).
pub fn for_other_app(path: &Path, display: &str) -> io::Result<PathBuf> {
    if sealed_with(path).is_none() {
        return Ok(path.to_path_buf());
    }
    let dir = opened_dir().join(new_id().to_string());
    std::fs::create_dir_all(&dir)?;
    let clean: String = display.chars().map(|c| if c.is_alphanumeric() || " ._-()".contains(c) { c } else { '_' }).collect();
    let fallback = path.file_name().map(|n| plain_name(&n.to_string_lossy())).unwrap_or_else(|| "file".into());
    let to = dir.join(if clean.trim().trim_start_matches('.').is_empty() { fallback } else { clean });
    decrypt_file(path, &to)?;
    Ok(to)
}

/// Remove the decrypted copies made for other apps.
pub fn clear_opened() {
    let _ = std::fs::remove_dir_all(opened_dir());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ln-attach-{tag}-{}", new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn test_key(seed: u8) -> Key {
        Key::from_bytes([seed; 32])
    }

    #[test]
    fn encrypts_streams_and_seeks() {
        let d = tmp("rt");
        let owner = new_id();
        let fk = file_key(&test_key(7), "c2FsdA==");
        set_keys(owner, [fk.clone()]);
        for len in [0usize, 1, 100, CHUNK as usize - 1, CHUNK as usize, CHUNK as usize + 1, 3 * CHUNK as usize + 17] {
            let plain: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
            std::fs::write(d.join("p.bin"), &plain).unwrap();
            encrypt_file(&d.join("p.bin"), &d.join("e.bin"), &fk).unwrap();
            let raw = std::fs::read(d.join("e.bin")).unwrap();
            assert_eq!(raw.len(), HEADER + len + chunks(len as u64, CHUNK as u64) as usize * TAG);
            if len >= 16 {
                assert!(!raw.windows(16).any(|w| w == &plain[..16]), "no plain bytes on disk");
            }
            assert_eq!(*read(&d.join("e.bin")).unwrap(), plain, "len {len}");
            let mut a = open(&d.join("e.bin")).unwrap();
            assert!(a.is_sealed() && a.len().unwrap() == len as u64);
            for at in [len / 2, len.saturating_sub(3), 0] {
                a.seek(SeekFrom::Start(at as u64)).unwrap();
                let mut b = vec![];
                a.read_to_end(&mut b).unwrap();
                assert_eq!(b, plain[at..], "seek to {at} of {len}");
            }
            assert_eq!(a.seek(SeekFrom::End(0)).unwrap(), len as u64);
        }
        // in place, and back to plain
        std::fs::write(d.join("x.wav"), b"RIFF----WAVE").unwrap();
        encrypt_file(&d.join("x.wav"), &d.join("x.wav"), &fk).unwrap();
        assert!(sealed_with(&d.join("x.wav")).is_some());
        decrypt_file(&d.join("x.wav"), &d.join("y.wav")).unwrap();
        assert_eq!(std::fs::read(d.join("y.wav")).unwrap(), b"RIFF----WAVE");
        // plain files read as they are
        assert!(!open(&d.join("y.wav")).unwrap().is_sealed());
        set_keys(owner, []);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn locked_without_key_and_tamper_evident() {
        let d = tmp("tamper");
        let owner = new_id();
        let fk = file_key(&test_key(9), "s1");
        set_keys(owner, [fk.clone()]);
        let plain: Vec<u8> = (0..(2 * CHUNK as usize + 5)).map(|i| i as u8).collect();
        std::fs::write(d.join("p"), &plain).unwrap();
        encrypt_file(&d.join("p"), &d.join("e"), &fk).unwrap();
        let good = std::fs::read(d.join("e")).unwrap();
        // a flipped bit in the middle chunk, a dropped last chunk, swapped chunks: all refused
        let mut flipped = good.clone();
        flipped[HEADER + CHUNK as usize + TAG + 9] ^= 1;
        std::fs::write(d.join("f"), &flipped).unwrap();
        let mut f = open(&d.join("f")).unwrap();
        f.seek(SeekFrom::Start(CHUNK as u64 + 3)).unwrap();
        assert!(f.read(&mut [0u8; 8]).is_err());
        std::fs::write(d.join("t"), &good[..good.len() - 5 - TAG]).unwrap();
        assert!(open(&d.join("t")).is_err(), "truncated");
        let c = CHUNK as usize + TAG;
        let mut swapped = good[..HEADER].to_vec();
        swapped.extend_from_slice(&good[HEADER + c..HEADER + 2 * c]);
        swapped.extend_from_slice(&good[HEADER..HEADER + c]);
        swapped.extend_from_slice(&good[HEADER + 2 * c..]);
        std::fs::write(d.join("s"), &swapped).unwrap();
        assert!(read(&d.join("s")).is_err(), "reordered chunks");
        // the header is authenticated too: a changed length is caught
        let mut hdr = good.clone();
        hdr[26] ^= 1;
        std::fs::write(d.join("h"), &hdr).unwrap();
        assert!(read(&d.join("h")).is_err());
        // another key can't open it, and once the section closes nothing can
        set_keys(owner, [file_key(&test_key(10), "s1")]);
        assert_eq!(open(&d.join("e")).err().map(|e| e.kind()), Some(io::ErrorKind::PermissionDenied));
        set_keys(owner, []);
        assert!(read(&d.join("e")).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn key_hierarchy_and_names() {
        let (a, b) = (test_key(1), test_key(2));
        assert_eq!(file_key(&a, "s").as_bytes(), file_key(&a, "s").as_bytes(), "the same section opens its files on every device");
        assert_ne!(file_key(&a, "s").as_bytes(), file_key(&a, "t").as_bytes(), "a new salt: a new key");
        assert_ne!(file_key(&a, "s").as_bytes(), file_key(&b, "s").as_bytes());
        assert_ne!(file_key(&a, "s").as_bytes(), a.as_bytes(), "never the section key itself");
        let id = key_id(&file_key(&a, "s"));
        let n = sealed_name("123.png", &id);
        assert!(is_sealed_name(&n) && crate::model::safe_name(&n) && n.ends_with(".png"));
        assert_eq!(plain_name(&n), "123.png");
        assert_eq!(sealed_name(&n, &id), n, "stable");
        let pdf = sealed_name("123.pdf", &id);
        let page = sealed_name("123-page2.png", &id);
        assert_eq!(page, format!("{}-page2.png", pdf.trim_end_matches(".pdf")), "a PDF and its printed pages keep one stem");
        assert_eq!(
            page.strip_suffix(".png").and_then(|f| f.rsplit_once("-page")).and_then(|(_, n)| n.parse::<u32>().ok()),
            Some(2),
            "the page number of a printed page still reads off its sealed name"
        );
        assert!(!is_sealed_name("123.png") && !is_sealed_name("a_e12.png"));
        let other = sealed_name(&n, &key_id(&file_key(&b, "s")));
        assert!(other != n && plain_name(&other) == "123.png", "another key: another name");
        let refd: HashSet<String> = ["9.png".to_string()].into();
        assert_eq!(stale_plaintexts([n.as_str(), "9.png", &sealed_name("9.png", &id)], &refd), vec!["123.png".to_string()]);
    }

    #[test]
    fn seals_and_unseals_page_files() {
        let d = tmp("pages");
        let owner = new_id();
        let fk = file_key(&test_key(3), "salt");
        set_keys(owner, [fk.clone()]);
        std::fs::write(d.join("1.png"), b"picture bytes").unwrap();
        std::fs::write(d.join("2.pdf"), b"%PDF secret").unwrap();
        std::fs::write(d.join("3.wav"), b"RIFF audio").unwrap();
        let mut p = Page::new("x");
        p.blocks.push(crate::model::block(0.0, 0.0, 10.0, Kind::Image { file: "1.png".into() }));
        p.blocks.push(crate::model::block(0.0, 0.0, 10.0, Kind::File { file: "2.pdf".into(), name: "Notes.pdf".into(), size: 11 }));
        p.blocks.push(crate::model::block(0.0, 0.0, 10.0, Kind::Image { file: "missing.png".into() }));
        p.recordings.push(crate::model::Recording { id: 5, file: "3.wav".into(), start: 0.0, secs: 1.0 });
        let mut pages = vec![p];
        let map = seal_page_files(&mut pages, &d, &fk, Some("3.wav"));
        assert_eq!(map.len(), 2, "the busy recording and the missing picture wait");
        let files = collect_page_files(&pages);
        for f in files.iter().filter(|f| *f != "3.wav" && *f != "missing.png") {
            assert!(is_sealed_name(f) && sealed_with(&d.join(f)).is_some(), "{f}");
            assert!(!String::from_utf8_lossy(&std::fs::read(d.join(f)).unwrap()).contains("secret"));
        }
        assert!(seal_page_files(&mut pages, &d, &fk, None).contains_key("3.wav"), "once the recording is done");
        assert!(seal_page_files(&mut pages, &d, &fk, None).is_empty(), "nothing twice");
        let pdf = collect_page_files(&pages).into_iter().find(|f| f.ends_with(".pdf")).unwrap();
        assert_eq!(read(&d.join(&pdf)).unwrap()[..], b"%PDF secret"[..]);
        // a decrypted copy for another app keeps the display name
        let other = for_other_app(&d.join(&pdf), "Notes.pdf").unwrap();
        assert!(other.ends_with("Notes.pdf") && std::fs::read(&other).unwrap() == b"%PDF secret");
        let _ = std::fs::remove_dir_all(other.parent().unwrap());
        // the lock comes off: plain files under the plain names again
        let back = unseal_page_files(&mut pages, &d);
        assert_eq!(back.len(), 3);
        let mut names = collect_page_files(&pages);
        names.sort();
        assert_eq!(names, ["1.png", "2.pdf", "3.wav", "missing.png"]);
        assert_eq!(std::fs::read(d.join("2.pdf")).unwrap(), b"%PDF secret");
        set_keys(owner, []);
        let _ = std::fs::remove_dir_all(d);
    }
}
