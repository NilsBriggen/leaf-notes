//! The write-ahead journal: a save of several files (changed pages, the library, deleted pages)
//! either happens completely or not at all, even if the battery dies or Android kills the app in
//! the middle of it.
//!
//! # How a save goes
//! 1. All changes of the save are appended to `journal.wal` as **one transaction**
//!    (`BEGIN`, one `PUT`/`DELETE` per file, `COMMIT`) and flushed to the disk. Until the `COMMIT`
//!    record is on the disk, no note file has been touched.
//! 2. Only then are the files written (each one atomically: temporary file, flush, rename).
//! 3. The journal is emptied (a checkpoint).
//!
//! # How a start goes
//! [`recover`] reads the journal. A transaction that has its `COMMIT` is **replayed** (every change
//! is a whole file, so replaying one that was already applied changes nothing). Whatever follows
//! the last `COMMIT` (a transaction that was still being written, a record cut in half, bytes that
//! fail their checksum) is **discarded**, because nothing of it reached the note files. The
//! discarded bytes are kept in `journal.wal.discarded` for repair by hand. So after a crash the
//! notes are either as before the save or as after it, never half of each.
//!
//! # File format (version 1)
//! ```text
//! header   "LNWAL" 0x01 0x00 0x00                       (8 bytes)
//! record   len:u32le  crc32(payload):u32le  payload     (repeated)
//! payload  tag:u8 …    1 BEGIN  txid:u64le
//!                      2 PUT    path_len:u16le path data…
//!                      3 DELETE path_len:u16le path
//!                      4 COMMIT txid:u64le n_ops:u32le
//! ```
//! The journal may only touch `library.json`, `pages/<id>.json` and `history/<id>.jsonl`: a damaged
//! or hostile journal can't make the app write anywhere else. Parsing never panics and never
//! allocates more than the journal file is long.
use crate::error::WalError;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// The journal's file name inside the notes folder.
pub const JOURNAL: &str = "journal.wal";
/// Where bytes the journal couldn't use are kept.
const DISCARDED: &str = "journal.wal.discarded";
/// The journal format this app writes and reads.
pub const WAL_VERSION: u8 = 1;
const MAGIC: &[u8; 5] = b"LNWAL";
/// Bytes of the journal header: `LNWAL`, the format version, two reserved bytes.
pub const HEADER_LEN: usize = 8;
/// The journal header as written by this version.
pub const HEADER: [u8; HEADER_LEN] = [b'L', b'N', b'W', b'A', b'L', WAL_VERSION, 0, 0];
const RECORD_HEAD: usize = 8;
/// One record (one file's content) may be this big; a bigger length means damage.
const MAX_RECORD: usize = 256 << 20;
/// Most bytes of an unusable tail that are kept for repair by hand.
const KEEP_DISCARDED: usize = 16 << 20;

const T_BEGIN: u8 = 1;
const T_PUT: u8 = 2;
const T_DELETE: u8 = 3;
const T_COMMIT: u8 = 4;

/// One change of a transaction: a whole file's new content, or a file to remove. Paths are
/// relative to the notes folder, with `/` as separator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Put { path: String, data: Vec<u8> },
    Delete { path: String },
}

impl Op {
    pub fn put(path: impl Into<String>, data: Vec<u8>) -> Op {
        Op::Put { path: path.into(), data }
    }
    pub fn delete(path: impl Into<String>) -> Op {
        Op::Delete { path: path.into() }
    }
    fn path(&self) -> &str {
        match self {
            Op::Put { path, .. } | Op::Delete { path } => path,
        }
    }
}

/// A transaction that reached its `COMMIT`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Txn {
    pub id: u64,
    pub ops: Vec<Op>,
}

/// What follows the last complete transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    /// Nothing: the journal ended after a `COMMIT`.
    Clean,
    /// A transaction or record that stops short: the normal sign of a crash while writing.
    Torn,
    /// Bytes that fail their checksum or make no sense.
    Corrupt(&'static str),
}

/// The result of reading a journal: the complete transactions and what was left over.
#[derive(Debug, PartialEq, Eq)]
pub struct Parsed {
    pub txns: Vec<Txn>,
    /// Bytes up to the end of the last complete transaction (header included).
    pub valid_len: usize,
    pub tail: Tail,
}

/// What [`recover`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Recovery {
    /// Complete transactions that were replayed.
    pub txns: usize,
    /// Files written or removed by the replay.
    pub files: usize,
    /// Bytes of an unfinished or damaged tail that were thrown away (kept in `journal.wal.discarded`).
    pub discarded_bytes: usize,
    /// The tail was damaged, not just cut short.
    pub corrupt: bool,
    /// Leftover temporary files of interrupted writes that were removed.
    pub tmp_removed: usize,
}

impl Recovery {
    /// True when a crash left saved changes that this start put back.
    pub fn replayed(&self) -> bool {
        self.txns > 0
    }
}

const fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}
static CRC_TABLE: [u32; 256] = crc_table();

/// CRC-32 (IEEE 802.3, the one of zip and PNG).
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in bytes {
        c = CRC_TABLE[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

/// A path the journal may write: `library.json`, `pages/<id>.json` or `history/<id>.jsonl`.
pub fn path_allowed(path: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit());
    if path == crate::storage::LIBRARY {
        return true;
    }
    if let Some(id) = path.strip_prefix("pages/").and_then(|r| r.strip_suffix(".json")) {
        return digits(id);
    }
    if let Some(id) = path.strip_prefix("history/").and_then(|r| r.strip_suffix(".jsonl")) {
        return digits(id);
    }
    false
}

fn resolve(dir: &Path, rel: &str) -> Result<PathBuf, WalError> {
    if !path_allowed(rel) {
        return Err(WalError::BadPath(rel.chars().take(80).collect()));
    }
    Ok(rel.split('/').fold(dir.to_path_buf(), |p, c| p.join(c)))
}

fn record(out: &mut Vec<u8>, payload: &[u8]) -> Result<(), WalError> {
    if payload.len() > MAX_RECORD {
        return Err(WalError::TooBig(payload.len()));
    }
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&crc32(payload).to_le_bytes());
    out.extend_from_slice(payload);
    Ok(())
}

/// The bytes of one transaction: `BEGIN`, its changes, `COMMIT` (without the file header).
pub fn encode_txn(id: u64, ops: &[Op]) -> Result<Vec<u8>, WalError> {
    let mut out = Vec::new();
    let mut p = vec![T_BEGIN];
    p.extend_from_slice(&id.to_le_bytes());
    record(&mut out, &p)?;
    for op in ops {
        let path = op.path();
        resolve(Path::new(""), path)?;
        let mut p = vec![if matches!(op, Op::Put { .. }) { T_PUT } else { T_DELETE }];
        p.extend_from_slice(&(path.len() as u16).to_le_bytes());
        p.extend_from_slice(path.as_bytes());
        if let Op::Put { data, .. } = op {
            p.extend_from_slice(data);
        }
        record(&mut out, &p)?;
    }
    let mut p = vec![T_COMMIT];
    p.extend_from_slice(&id.to_le_bytes());
    p.extend_from_slice(&(ops.len() as u32).to_le_bytes());
    record(&mut out, &p)?;
    Ok(out)
}

/// What one record says.
enum Rec {
    Begin(u64),
    Op(Op),
    Commit(u64, u32),
}

fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, rest) = (b.get(..n)?, b.get(n..)?);
    *b = rest;
    Some(head)
}
fn take_u64(b: &mut &[u8]) -> Option<u64> {
    take(b, 8)?.try_into().ok().map(u64::from_le_bytes)
}
fn take_u32(b: &mut &[u8]) -> Option<u32> {
    take(b, 4)?.try_into().ok().map(u32::from_le_bytes)
}
fn take_path(b: &mut &[u8]) -> Option<String> {
    let n = take(b, 2)?.try_into().ok().map(u16::from_le_bytes)?;
    let s = std::str::from_utf8(take(b, n as usize)?).ok()?;
    path_allowed(s).then(|| s.to_string())
}

fn parse_record(payload: &[u8]) -> Result<Rec, &'static str> {
    let mut b = payload;
    let tag = take(&mut b, 1).and_then(|t| t.first().copied());
    match tag {
        Some(T_BEGIN) => take_u64(&mut b).map(Rec::Begin).ok_or("short BEGIN"),
        Some(T_PUT) => {
            let path = take_path(&mut b).ok_or("bad path")?;
            Ok(Rec::Op(Op::Put { path, data: b.to_vec() }))
        }
        Some(T_DELETE) => {
            let path = take_path(&mut b).ok_or("bad path")?;
            if !b.is_empty() {
                return Err("DELETE with data");
            }
            Ok(Rec::Op(Op::Delete { path }))
        }
        Some(T_COMMIT) => {
            let id = take_u64(&mut b).ok_or("short COMMIT")?;
            let n = take_u32(&mut b).ok_or("short COMMIT")?;
            Ok(Rec::Commit(id, n))
        }
        _ => Err("unknown record"),
    }
}

/// Read a journal. Never panics, whatever the bytes are. A journal from a newer app is an error
/// (it must not be thrown away); everything else damaged is reported in [`Parsed::tail`].
pub fn parse(bytes: &[u8]) -> Result<Parsed, WalError> {
    let none = |tail| Parsed { txns: vec![], valid_len: 0, tail };
    if bytes.is_empty() {
        return Ok(none(Tail::Clean));
    }
    if bytes.len() < HEADER_LEN {
        // a header cut short is what a crash during the very first write leaves
        return Ok(none(if HEADER.starts_with(bytes) { Tail::Torn } else { Tail::Corrupt("bad header") }));
    }
    if bytes.get(..MAGIC.len()) != Some(&MAGIC[..]) {
        return Ok(none(Tail::Corrupt("bad header")));
    }
    let version = bytes.get(MAGIC.len()).copied().unwrap_or(0);
    if version > WAL_VERSION {
        return Err(WalError::Newer { found: version, supported: WAL_VERSION });
    }
    if version == 0 {
        return Ok(none(Tail::Corrupt("bad header")));
    }
    let mut txns = Vec::new();
    let mut pos = HEADER_LEN;
    let mut committed_end = HEADER_LEN;
    let mut open: Option<(u64, Vec<Op>)> = None;
    let tail = loop {
        let rest = bytes.get(pos..).unwrap_or_default();
        if rest.is_empty() {
            break if open.is_some() { Tail::Torn } else { Tail::Clean };
        }
        let Some(head) = rest.get(..RECORD_HEAD) else {
            break Tail::Torn;
        };
        let len = head.get(..4).and_then(|x| x.try_into().ok()).map(u32::from_le_bytes).unwrap_or(0) as usize;
        let crc = head.get(4..8).and_then(|x| x.try_into().ok()).map(u32::from_le_bytes).unwrap_or(0);
        if len > MAX_RECORD {
            break Tail::Corrupt("record too long");
        }
        let Some(payload) = rest.get(RECORD_HEAD..RECORD_HEAD + len) else {
            break Tail::Torn;
        };
        if crc32(payload) != crc {
            break Tail::Corrupt("checksum mismatch");
        }
        let rec = match parse_record(payload) {
            Ok(r) => r,
            Err(why) => break Tail::Corrupt(why),
        };
        pos += RECORD_HEAD + len;
        match (rec, open.take()) {
            (Rec::Begin(id), None) => open = Some((id, vec![])),
            (Rec::Op(op), Some((id, mut ops))) => {
                ops.push(op);
                open = Some((id, ops));
            }
            (Rec::Commit(cid, n), Some((id, ops))) => {
                if cid != id || n as usize != ops.len() {
                    break Tail::Corrupt("COMMIT does not match its transaction");
                }
                txns.push(Txn { id, ops });
                committed_end = pos;
            }
            _ => break Tail::Corrupt("records out of order"),
        }
    };
    Ok(Parsed { txns, valid_len: committed_end, tail })
}

/// One thread at a time reads or writes the journal.
fn guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // a panic elsewhere must not stop saving: the journal on disk is the truth, not this flag
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Write the changes to the note files (each atomically). Returns how many files it touched.
pub fn apply(dir: &Path, ops: &[Op]) -> Result<usize, WalError> {
    for op in ops {
        match op {
            Op::Put { path, data } => crate::storage::write_atomic(&resolve(dir, path)?, data)?,
            Op::Delete { path } => match std::fs::remove_file(resolve(dir, path)?) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            },
        }
    }
    Ok(ops.len())
}

fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    let _ = dir;
}

/// Append bytes to the journal (creating it with its header) and flush them to the disk.
fn append(dir: &Path, rec: &[u8]) -> Result<(), WalError> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(JOURNAL);
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&path)?;
    let len = f.metadata()?.len();
    let fresh = len < HEADER_LEN as u64;
    if fresh {
        f.set_len(0)?;
        f.write_all(&HEADER)?;
    } else {
        f.seek(SeekFrom::End(0))?;
    }
    f.write_all(rec)?;
    f.sync_all()?;
    if fresh {
        sync_dir(dir);
    }
    Ok(())
}

/// Empty the journal once its transactions are in the files.
fn checkpoint(dir: &Path) -> Result<(), WalError> {
    let f = std::fs::OpenOptions::new().write(true).open(dir.join(JOURNAL))?;
    f.set_len(HEADER_LEN as u64)?;
    f.sync_all()?;
    Ok(())
}

/// Remove leftovers of writes that were cut off (`*.tmp` next to the note files).
fn sweep_tmp(dir: &Path) -> usize {
    let mut n = 0;
    for d in [dir.to_path_buf(), dir.join("pages"), dir.join("history")] {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let is_tmp = e.path().extension().is_some_and(|x| x == "tmp");
            if is_tmp && e.file_type().is_ok_and(|t| t.is_file()) && std::fs::remove_file(e.path()).is_ok() {
                n += 1;
            }
        }
    }
    n
}

fn recover_locked(dir: &Path) -> Result<Recovery, WalError> {
    let mut rep = Recovery::default();
    let path = dir.join(JOURNAL);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
    };
    let parsed = parse(&bytes)?;
    for t in &parsed.txns {
        rep.files += apply(dir, &t.ops)?;
        rep.txns += 1;
        notify(dir, &t.ops);
    }
    let header_ok = parsed.valid_len >= HEADER_LEN;
    let used = if header_ok { parsed.valid_len } else { 0 };
    // a journal that is only a (possibly cut) header has nothing to discard
    let tail = bytes.get(used..).unwrap_or_default();
    if (header_ok && !tail.is_empty()) || (!header_ok && matches!(parsed.tail, Tail::Corrupt(_))) {
        rep.discarded_bytes = tail.len();
        rep.corrupt = matches!(parsed.tail, Tail::Corrupt(_));
        let keep = tail.get(..tail.len().min(KEEP_DISCARDED)).unwrap_or_default();
        let _ = crate::storage::write_atomic(&dir.join(DISCARDED), keep);
    }
    if bytes != HEADER {
        if header_ok && bytes.len() > HEADER_LEN {
            checkpoint(dir)?;
        } else if !bytes.is_empty() {
            crate::storage::write_atomic(&path, &HEADER)?;
        }
    }
    Ok(rep)
}

/// Put back what a crash left in the journal. Call this once at start, before loading the notes,
/// and only while this process holds the notes folder (no other window may be saving).
pub fn recover(dir: &Path) -> Result<Recovery, WalError> {
    let _g = guard();
    let mut rep = recover_locked(dir)?;
    rep.tmp_removed = sweep_tmp(dir);
    Ok(rep)
}

/// Make `ops` durable as one transaction: journal first, then the files, then empty the journal.
/// If it fails after the journal was written, the transaction stays in the journal and the next
/// [`commit`] or [`recover`] finishes it.
pub fn commit(dir: &Path, ops: &[Op]) -> Result<(), WalError> {
    if ops.is_empty() {
        return Ok(());
    }
    let _g = guard();
    settle_locked(dir)?;
    append(dir, &encode_txn(crate::model::new_id(), ops)?)?;
    #[cfg(test)]
    if let Some(crash) = CRASH.get() {
        // the process "dies" here: the journal is flushed, the files are as far as `crash` says
        let done = match crash {
            Crash::AfterJournal => 0,
            Crash::AfterFiles(n) => n.min(ops.len()),
        };
        apply(dir, ops.get(..done).unwrap_or_default())?;
        return Err(std::io::Error::other("simulated crash").into());
    }
    apply(dir, ops)?;
    checkpoint(dir)?;
    notify(dir, ops);
    Ok(())
}

/// Whether `ops` could go into a transaction: every path allowed, every change small enough for a
/// record. [`commit`] fails the same way; this lets a caller that batches many callers' changes
/// (see `groupcommit`) refuse one bad submission without spoiling the others.
pub fn validate(ops: &[Op]) -> Result<(), WalError> {
    for op in ops {
        resolve(Path::new(""), op.path())?;
        if let Op::Put { path, data } = op {
            if data.len() + path.len() + 3 > MAX_RECORD {
                return Err(WalError::TooBig(data.len()));
            }
        }
    }
    Ok(())
}

/// A transaction that went through, as the change stream shows it.
#[derive(Clone, Debug)]
pub struct Committed {
    /// The notes folder it was committed in.
    pub dir: PathBuf,
    pub ops: std::sync::Arc<Vec<Op>>,
}

struct Listener {
    id: u64,
    dir: PathBuf,
    tx: std::sync::mpsc::SyncSender<Committed>,
    lagged: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

static LISTENERS: std::sync::Mutex<Vec<Listener>> = std::sync::Mutex::new(Vec::new());

/// How many committed transactions a [`Stream`] may fall behind before it is told it lost some.
const STREAM_DEPTH: usize = 256;

/// Tell the streams of this folder about a transaction that is complete (journalled, in its files
/// and checkpointed, or replayed by recovery). Never blocks: a stream that has fallen too far
/// behind is marked [`Stream::lagged`] instead, so a slow reader can't slow down saving.
fn notify(dir: &Path, ops: &[Op]) {
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::TrySendError;
    let mut ls = LISTENERS.lock().unwrap_or_else(|e| e.into_inner());
    if ls.is_empty() {
        return;
    }
    let shared = std::sync::Arc::new(ops.to_vec());
    ls.retain(|l| {
        if l.dir != dir {
            return true;
        }
        match l.tx.try_send(Committed { dir: dir.to_path_buf(), ops: shared.clone() }) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                l.lagged.store(true, Ordering::Release);
                true
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    });
}

/// The stream of transactions committed in one notes folder by this process: what the search index
/// follows, so it indexes exactly what the saves wrote, without reading the files again.
/// Dropping the stream unsubscribes it.
pub struct Stream {
    rx: std::sync::mpsc::Receiver<Committed>,
    lagged: std::sync::Arc<std::sync::atomic::AtomicBool>,
    id: u64,
}

impl Stream {
    /// The next transaction, if one is waiting.
    pub fn try_next(&self) -> Option<Committed> {
        self.rx.try_recv().ok()
    }

    /// Wait up to `d` for the next transaction.
    pub fn next_timeout(&self, d: std::time::Duration) -> Option<Committed> {
        self.rx.recv_timeout(d).ok()
    }

    /// True (once) if transactions were missed because this stream wasn't read fast enough: the
    /// reader must rebuild from the files.
    pub fn lagged(&self) -> bool {
        self.lagged.swap(false, std::sync::atomic::Ordering::AcqRel)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        LISTENERS.lock().unwrap_or_else(|e| e.into_inner()).retain(|l| l.id != self.id);
    }
}

/// Follow the transactions committed (or replayed) in `dir` from now on.
pub fn stream(dir: &Path) -> Stream {
    let (tx, rx) = std::sync::mpsc::sync_channel(STREAM_DEPTH);
    let lagged = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let id = crate::model::new_id();
    LISTENERS.lock().unwrap_or_else(|e| e.into_inner()).push(Listener { id, dir: dir.to_path_buf(), tx, lagged: lagged.clone() });
    Stream { rx, lagged, id }
}

/// Test hook: where the next [`commit`] on this thread stops, as if the process were killed.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(crate) enum Crash {
    /// After the journal is on the disk, before any file is written.
    AfterJournal,
    /// After this many files were written, before the journal is emptied.
    AfterFiles(usize),
}
#[cfg(test)]
thread_local! {
    pub(crate) static CRASH: std::cell::Cell<Option<Crash>> = const { std::cell::Cell::new(None) };
}

/// Finish what an earlier failed commit left in the journal, so a new transaction never lands
/// behind an old one that is still waiting (or behind a header that is damaged).
pub fn settle(dir: &Path) -> Result<(), WalError> {
    let _g = guard();
    settle_locked(dir)
}

fn settle_locked(dir: &Path) -> Result<(), WalError> {
    match std::fs::read(dir.join(JOURNAL)) {
        Ok(b) if b != HEADER && !b.is_empty() => recover_locked(dir).map(|_| ()),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Test hook: the journal part of a commit without the writing of the files, which is what a crash
/// right after the journal was flushed looks like.
#[cfg(test)]
pub(crate) fn journal_only(dir: &Path, ops: &[Op]) -> Result<(), WalError> {
    let _g = guard();
    settle_locked(dir)?;
    append(dir, &encode_txn(crate::model::new_id(), ops)?)
}

#[cfg(test)]
mod tests;
