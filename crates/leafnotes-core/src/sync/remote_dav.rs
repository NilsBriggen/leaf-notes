//! WebDAV remote (Nextcloud…): `LeafNotes/` on the server, Basic auth.
//!
//! Hardening:
//! - every request is retried with backoff when the connection drops or the server is busy
//!   (`retry.rs`); a refused password or a full server is reported at once;
//! - big attachments (≥ 10 MB) go up in chunks through Nextcloud/ownCloud's chunked upload, which
//!   keeps the chunks already sent: an upload that broke off carries on with the missing chunks in
//!   the next round. Other servers get the file under a temporary name, moved into place once
//!   complete, so no device ever downloads half a recording;
//! - downloads are checked against the size the server announced.
use super::remote::{agent, hash, save_download, Area, Got, Listing, Put, Remote, LOGS_DIR, TRASH_DIR};
use super::resume::{read_chunk, Chunking, Journal};
use super::retry::{passing_status, passing_transport, retry_after, skew, with_backoff, Backoff, ErrKind, SResult, Step, SyncError};
use super::settings::SyncSettings;
use super::url::validate_http_url;
use super::LIBRARY_FILE;
use crate::tf;
use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;

pub(super) struct DavRemote {
    agent: ureq::Agent,
    /// `https://server/…/LeafNotes/`
    dir: String,
    auth: String,
    /// Nextcloud/ownCloud: where chunked uploads go (`…/remote.php/dav/uploads/USER`).
    uploads: Option<String>,
    backoff: Backoff,
    chunking: Chunking,
    journal: Journal,
    skew: Cell<Option<i64>>,
}

/// What a request sends.
enum Body<'a> {
    Empty,
    Bytes(&'a [u8]),
    /// Streamed from the file (big attachments are never read into memory whole).
    File(&'a Path),
}

type Response = ureq::http::Response<ureq::Body>;

fn header(resp: &Response, name: &str) -> Option<String> {
    resp.headers().get(name).and_then(|v| v.to_str().ok()).map(String::from)
}

fn ok(s: u16) -> bool {
    (200..300).contains(&s)
}

/// Nextcloud and ownCloud addresses (`…/remote.php/dav/files/USER/…`) have a chunked-upload area.
fn uploads_url(url: &str) -> Option<String> {
    let i = url.find("/remote.php/dav/files/")?;
    let user = url[i + "/remote.php/dav/files/".len()..].split('/').next().filter(|u| !u.is_empty())?;
    Some(format!("{}/remote.php/dav/uploads/{user}", &url[..i]))
}

/// The local tag name of `tag` in `s`, with or without a namespace prefix: where its text starts.
fn after_tag(s: &str, local: &str) -> Option<usize> {
    [format!(":{local}>"), format!("<{local}>")].iter().filter_map(|t| s.find(t.as_str()).map(|i| i + t.len())).min()
}

/// File name → size from a PROPFIND answer (namespace prefixes vary between servers).
pub(super) fn propfind_sizes(xml: &str) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    for block in xml.split("response>") {
        let text = |tag: &str| after_tag(block, tag).and_then(|i| block[i..].split('<').next()).map(str::trim);
        let (Some(href), Some(len)) = (text("href"), text("getcontentlength")) else { continue };
        let Some(name) = href.trim_end_matches('/').rsplit('/').next().filter(|n| !n.is_empty()) else { continue };
        if let Ok(n) = len.parse() {
            out.insert(name.to_string(), n);
        }
    }
    out
}

impl DavRemote {
    pub(super) fn connect(s: &SyncSettings, journal: Journal, quick: bool) -> SResult<Self> {
        use base64::Engine;
        let url = s.url.trim().trim_end_matches('/');
        validate_http_url(url, s.allow_lan_http).map_err(|e| SyncError::new(ErrKind::Setup, e))?;
        let auth = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", s.user.trim(), s.password)));
        let r = DavRemote {
            agent: agent(quick),
            dir: format!("{url}/LeafNotes/"),
            auth,
            uploads: uploads_url(url),
            backoff: Backoff::normal(quick),
            chunking: Chunking::dav(),
            journal,
            skew: Cell::new(None),
        };
        r.mkcol("")?;
        r.mkcol("files/")?;
        r.mkcol("pages/")?;
        Ok(r)
    }

    /// One try of a request.
    fn once(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &Body) -> Step<Response> {
        let mut b = ureq::http::Request::builder().method(method).uri(url).header("authorization", self.auth.as_str());
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let sent = match body {
            Body::Empty => b.body(()).map(|r| self.agent.run(r)),
            Body::Bytes(d) => b.body(d.to_vec()).map(|r| self.agent.run(r)),
            Body::File(p) => match std::fs::File::open(p) {
                Ok(f) => b.body(f).map(|r| self.agent.run(r)),
                Err(e) => return Step::Fail(SyncError::new(super::retry::io_kind(&e), e.to_string())),
            },
        };
        let resp = match sent {
            Err(e) => return Step::Fail(SyncError::new(ErrKind::Setup, e.to_string())),
            Ok(Err(e)) if passing_transport(&e) => {
                return Step::Retry(SyncError::new(ErrKind::Offline, tf!("Couldn't reach the sync server: {e}", e = e)), None)
            }
            Ok(Err(e)) => return Step::Fail(SyncError::new(ErrKind::Setup, tf!("Couldn't reach the sync server: {e}", e = e))),
            Ok(Ok(r)) => r,
        };
        let date = header(&resp, "date");
        if let Some(s) = skew(date.as_deref()) {
            self.skew.set(Some(s));
        }
        match resp.status().as_u16() {
            401 | 403 => Step::Fail(SyncError::new(ErrKind::SignIn, crate::tr("The sync server refused the user name or password."))),
            507 => Step::Fail(SyncError::new(ErrKind::Full, crate::tr("The sync server is full."))),
            s if passing_status(s) => Step::Retry(
                SyncError::new(ErrKind::Offline, tf!("The sync server is busy ({s}) — trying again shortly.", s = s)),
                retry_after(header(&resp, "retry-after").as_deref(), date.as_deref()),
            ),
            _ => Step::Done(resp),
        }
    }

    /// A request to an absolute address, retried while it fails for a passing reason.
    fn dav_url(&self, method: &str, url: &str, headers: &[(&str, &str)], body: Body) -> SResult<Response> {
        with_backoff(&self.backoff, method, || self.once(method, url, headers, &body))
    }

    /// A request inside `LeafNotes/`.
    fn dav(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Body) -> SResult<Response> {
        self.dav_url(method, &format!("{}{path}", self.dir), headers, body)
    }

    fn mkcol(&self, path: &str) -> SResult<()> {
        let s = self.dav("MKCOL", path, &[], Body::Empty)?.status().as_u16();
        match s {
            200..=299 | 301 | 405 => Ok(()),
            404 | 409 => Err(SyncError::new(ErrKind::Setup, crate::tr("The server address doesn't point to a folder on the server."))),
            _ => Err(SyncError::new(ErrKind::Setup, tf!("The sync server answered {s} when creating its folder.", s = s))),
        }
    }

    /// `trash/`, `trash/pages/` and `trash/files/` (made when the trash is first used).
    fn make_trash(&self) -> SResult<()> {
        self.mkcol(&format!("{TRASH_DIR}/"))?;
        self.mkcol(&format!("{TRASH_DIR}/pages/"))?;
        self.mkcol(&format!("{TRASH_DIR}/files/"))
    }

    /// Move `from` to `to` (both relative to `LeafNotes/`; an existing `to` is replaced). A server
    /// without MOVE gets a copy (down, then up under the new name), then the delete: the old
    /// one is only deleted once the new one is there. `Ok(false)`: there is no `from`.
    fn relocate(&self, from: &str, to: &str) -> SResult<bool> {
        let dest = format!("{}{to}", self.dir);
        let st = self.dav("MOVE", from, &[("destination", &dest), ("overwrite", "T")], Body::Empty)?.status().as_u16();
        match st {
            s if ok(s) => return Ok(true),
            404 => return Ok(false),
            s => crate::diag::event("move-unavailable", &format!("status={s}")),
        }
        let tmp = std::env::temp_dir().join(format!("leafnotes-move-{}.tmp", crate::model::new_id()));
        let mut resp = self.dav("GET", from, &[], Body::Empty)?;
        match resp.status().as_u16() {
            404 => return Ok(false),
            200 => {}
            s => return Err(SyncError::new(ErrKind::Other, tf!("The sync server answered {s} when reading the notes.", s = s))),
        }
        let expect = header(&resp, "content-length").and_then(|v| v.trim().parse().ok());
        let r = save_download(resp.body_mut().as_reader(), &tmp, expect, from).and_then(|_| {
            let st = self.dav("PUT", to, &[], Body::File(&tmp))?.status().as_u16();
            if ok(st) {
                Ok(())
            } else {
                Err(SyncError::new(ErrKind::Other, tf!("The sync server answered {s} when saving the notes.", s = st)))
            }
        });
        let _ = std::fs::remove_file(&tmp);
        r?;
        let st = self.dav("DELETE", from, &[], Body::Empty)?.status().as_u16();
        if ok(st) || st == 404 {
            Ok(true)
        } else {
            Err(SyncError::new(ErrKind::Other, tf!("The sync server answered {s} when saving the notes.", s = st)))
        }
    }

    fn upload_failed(s: u16, name: &str) -> SyncError {
        SyncError::new(ErrKind::Other, tf!("The sync server answered {s} when uploading {name}.", s = s, name = name))
    }

    fn put_big(&self, name: &str, from: &Path, size: u64) -> SResult<()> {
        if self.journal.find(name, size).is_none() {
            self.journal.start(name, size, "");
        }
        let r = match &self.uploads {
            Some(u) => match self.put_chunked(u, name, from, size) {
                Ok(true) => Ok(()),
                Ok(false) => self.put_staged(name, from),
                Err(e) => Err(e),
            },
            None => self.put_staged(name, from),
        };
        if r.is_ok() {
            self.journal.done(name);
        }
        r
    }

    /// Nextcloud chunked upload (v2): chunks into an upload folder named after the file, then one
    /// MOVE assembles them in place. The folder keeps what arrived, so a later try only sends what's
    /// missing. Ok(false): the server has no chunked upload.
    fn put_chunked(&self, uploads: &str, name: &str, from: &Path, size: u64) -> SResult<bool> {
        let dest = format!("{}files/{name}", self.dir);
        let id = format!("leafnotes-{}", &hash(format!("{dest}\n{size}").as_bytes())[..16]);
        let dir = format!("{uploads}/{id}/");
        let total = size.to_string();
        let st = self.dav_url("MKCOL", &dir, &[("destination", &dest)], Body::Empty)?.status().as_u16();
        if !ok(st) && st != 405 {
            crate::diag::event("upload-chunked-unavailable", &format!("status={st}"));
            return Ok(false);
        }
        let have = if st == 405 { self.chunks_there(&dir)? } else { HashMap::new() };
        let (n, chunk) = (self.chunking.count(size), self.chunking.chunk);
        let mut resumed = 0;
        for i in 0..n {
            let off = i * chunk;
            let len = chunk.min(size - off);
            let cname = format!("{:05}", i + 1);
            if have.get(&cname) == Some(&len) {
                resumed += 1;
                continue;
            }
            let data =
                read_chunk(from, off, len).map_err(|e| SyncError::new(super::retry::io_kind(&e), tf!("Couldn't read {name}: {e}", name = name, e = e)))?;
            let st =
                self.dav_url("PUT", &format!("{dir}{cname}"), &[("destination", &dest), ("oc-total-length", &total)], Body::Bytes(&data))?.status().as_u16();
            if !ok(st) {
                return Err(Self::upload_failed(st, name));
            }
        }
        let st = self
            .dav_url("MOVE", &format!("{dir}.file"), &[("destination", &dest), ("overwrite", "T"), ("oc-total-length", &total)], Body::Empty)?
            .status()
            .as_u16();
        if !ok(st) {
            return Err(Self::upload_failed(st, name));
        }
        crate::diag::event("upload-chunked", &format!("file={name} chunks={n} resumed={resumed}"));
        Ok(true)
    }

    /// The chunks an earlier try left in an upload folder.
    fn chunks_there(&self, dir: &str) -> SResult<HashMap<String, u64>> {
        let q = br#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:"><d:prop><d:getcontentlength/></d:prop></d:propfind>"#;
        let mut resp = self.dav_url("PROPFIND", dir, &[("depth", "1"), ("content-type", "application/xml; charset=utf-8")], Body::Bytes(q))?;
        if resp.status().as_u16() != 207 {
            return Ok(HashMap::new());
        }
        let xml = resp.body_mut().read_to_string().map_err(|e| SyncError::new(ErrKind::Offline, tf!("Couldn't reach the sync server: {e}", e = e)))?;
        Ok(propfind_sizes(&xml))
    }

    /// Any WebDAV server: streamed up under a temporary name, then moved into place.
    fn put_staged(&self, name: &str, from: &Path) -> SResult<()> {
        let part = format!("files/{name}.part");
        let st = self.dav("PUT", &part, &[], Body::File(from))?.status().as_u16();
        if !ok(st) {
            return Err(Self::upload_failed(st, name));
        }
        let dest = format!("{}files/{name}", self.dir);
        let st = self.dav("MOVE", &part, &[("destination", &dest), ("overwrite", "T")], Body::Empty)?.status().as_u16();
        if ok(st) {
            return Ok(());
        }
        // a server without MOVE: straight to its place
        crate::diag::event("upload-move-unavailable", &format!("status={st}"));
        let _ = self.dav("DELETE", &part, &[], Body::Empty);
        let st = self.dav("PUT", &format!("files/{name}"), &[], Body::File(from))?.status().as_u16();
        if ok(st) {
            Ok(())
        } else {
            Err(Self::upload_failed(st, name))
        }
    }
}

fn read_body(resp: &mut Response, limit: u64) -> SResult<Vec<u8>> {
    let expect: Option<usize> = header(resp, "content-length").and_then(|v| v.trim().parse().ok());
    let b = resp
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| SyncError::new(ErrKind::Offline, tf!("The download of the notes broke off: {e}", e = e)))?;
    if expect.is_some_and(|n| n != b.len()) {
        return Err(SyncError::new(
            ErrKind::Offline,
            tf!("The download of the notes broke off: {e}", e = format!("{} of {} bytes", b.len(), expect.unwrap_or(0))),
        ));
    }
    Ok(b)
}

impl Remote for DavRemote {
    fn get_named_root(&self, name: &str, known: Option<&str>) -> SResult<Got> {
        let h: Vec<(&str, &str)> = known.map(|t| vec![("if-none-match", t)]).unwrap_or_default();
        let mut resp = self.dav("GET", name, &h, Body::Empty)?;
        match resp.status().as_u16() {
            404 => Ok(Got::Missing),
            304 => Ok(Got::Same),
            200 => {
                let tag = header(&resp, "etag").unwrap_or_default();
                let b = read_body(&mut resp, 1 << 31)?;
                Ok(Got::Data(b, tag))
            }
            s => Err(SyncError::new(ErrKind::Other, tf!("The sync server answered {s} when reading the notes.", s = s))),
        }
    }

    fn put_library(&self, bytes: &[u8], expect: Option<&str>) -> SResult<Put> {
        let h: Vec<(&str, &str)> = match expect {
            None => vec![("if-none-match", "*")],
            Some("") => vec![],
            Some(t) => vec![("if-match", t)],
        };
        let resp = self.dav("PUT", LIBRARY_FILE, &h, Body::Bytes(bytes))?;
        match resp.status().as_u16() {
            200..=299 => Ok(Put::Done(header(&resp, "etag").unwrap_or_default())),
            412 => Ok(Put::Changed),
            s => Err(SyncError::new(ErrKind::Other, tf!("The sync server answered {s} when saving the notes.", s = s))),
        }
    }

    fn get_page(&self, id: u64) -> SResult<Option<Vec<u8>>> {
        let mut resp = self.dav("GET", &format!("pages/{id}.json"), &[], Body::Empty)?;
        match resp.status().as_u16() {
            404 => Ok(None),
            200 => Ok(Some(read_body(&mut resp, 1 << 28)?)),
            s => Err(SyncError::new(ErrKind::Other, tf!("The sync server answered {s} when reading the notes.", s = s))),
        }
    }

    fn put_page(&self, id: u64, bytes: &[u8]) -> SResult<()> {
        let s = self.dav("PUT", &format!("pages/{id}.json"), &[], Body::Bytes(bytes))?.status().as_u16();
        if ok(s) {
            Ok(())
        } else {
            Err(SyncError::new(ErrKind::Other, tf!("The sync server answered {s} when saving the notes.", s = s)))
        }
    }

    fn delete_page(&self, id: u64) -> SResult<()> {
        let _ = self.dav("DELETE", &format!("pages/{id}.json"), &[], Body::Empty);
        Ok(())
    }

    fn put_file(&self, name: &str, from: &Path) -> SResult<()> {
        let size = std::fs::metadata(from).map_err(|e| SyncError::new(super::retry::io_kind(&e), tf!("Couldn't read {name}: {e}", name = name, e = e)))?.len();
        if size >= self.chunking.threshold {
            return self.put_big(name, from, size);
        }
        let data = std::fs::read(from).map_err(|e| SyncError::new(super::retry::io_kind(&e), tf!("Couldn't read {name}: {e}", name = name, e = e)))?;
        let s = self.dav("PUT", &format!("files/{name}"), &[], Body::Bytes(&data))?.status().as_u16();
        if ok(s) {
            Ok(())
        } else {
            Err(Self::upload_failed(s, name))
        }
    }

    fn remove_file(&self, name: &str) -> SResult<()> {
        let _ = self.dav("DELETE", &format!("files/{name}"), &[], Body::Empty);
        Ok(())
    }

    fn download_file(&self, name: &str, tmp: &Path) -> SResult<bool> {
        let resp = self.dav("GET", &format!("files/{name}"), &[], Body::Empty)?;
        match resp.status().as_u16() {
            404 => Ok(false),
            200 => {
                let expect = header(&resp, "content-length").and_then(|v| v.trim().parse().ok());
                save_download(resp.into_body().into_reader(), tmp, expect, name)
            }
            s => Err(SyncError::new(ErrKind::Other, tf!("The sync server answered {s} when downloading {name}.", s = s, name = name))),
        }
    }

    fn clock_skew(&self) -> Option<i64> {
        self.skew.get()
    }

    fn can_trash(&self) -> bool {
        true
    }

    fn trash_blob(&self, area: Area, name: &str) -> SResult<()> {
        self.make_trash()?;
        self.relocate(&format!("{}/{name}", area.dir()), &format!("{TRASH_DIR}/{}/{name}", area.dir())).map(|_| ())
    }

    fn restore_blob(&self, area: Area, name: &str) -> SResult<bool> {
        let (live, trash) = (format!("{}/{name}", area.dir()), format!("{TRASH_DIR}/{}/{name}", area.dir()));
        if !ok(self.dav("HEAD", &trash, &[], Body::Empty)?.status().as_u16()) {
            return Ok(false);
        }
        // a copy is there again (a device uploaded it anew): that one stays, the trashed one goes
        if ok(self.dav("HEAD", &live, &[], Body::Empty)?.status().as_u16()) {
            let st = self.dav("DELETE", &trash, &[], Body::Empty)?.status().as_u16();
            return if ok(st) || st == 404 {
                Ok(true)
            } else {
                Err(SyncError::new(ErrKind::Other, tf!("The sync server answered {s} when saving the notes.", s = st)))
            };
        }
        self.relocate(&trash, &live)
    }

    fn list_trash(&self, area: Area) -> SResult<Option<Listing>> {
        self.list_path(&format!("{TRASH_DIR}/{}/", area.dir()), area.dir(), true)
    }

    fn purge_blob(&self, area: Area, name: &str) -> SResult<()> {
        let _ = self.dav("DELETE", &format!("{TRASH_DIR}/{}/{name}", area.dir()), &[], Body::Empty);
        Ok(())
    }

    fn list(&self, area: Area) -> SResult<Option<Listing>> {
        self.list_path(&format!("{}/", area.dir()), area.dir(), false)
    }

    fn keeps_logs(&self) -> bool {
        true
    }

    fn get_log(&self, name: &str) -> SResult<Option<Vec<u8>>> {
        let mut resp = self.dav("GET", &format!("{LOGS_DIR}/{name}"), &[], Body::Empty)?;
        match resp.status().as_u16() {
            404 => Ok(None),
            200 => Ok(Some(read_body(&mut resp, 1 << 28)?)),
            s => Err(SyncError::new(ErrKind::Other, tf!("The sync server answered {s} when reading the notes.", s = s))),
        }
    }

    fn put_log(&self, name: &str, bytes: &[u8]) -> SResult<()> {
        let path = format!("{LOGS_DIR}/{name}");
        let mut s = self.dav("PUT", &path, &[], Body::Bytes(bytes))?.status().as_u16();
        // `logs/` isn't there yet (made when first needed, so older servers' set-up stays the same)
        if s == 404 || s == 409 {
            self.mkcol(&format!("{LOGS_DIR}/"))?;
            s = self.dav("PUT", &path, &[], Body::Bytes(bytes))?.status().as_u16();
        }
        if ok(s) {
            Ok(())
        } else {
            Err(SyncError::new(ErrKind::Other, tf!("The sync server answered {s} when saving the notes.", s = s)))
        }
    }

    fn list_logs(&self) -> SResult<Option<Listing>> {
        self.list_path(&format!("{LOGS_DIR}/"), LOGS_DIR, true)
    }

    fn delete_log(&self, name: &str) -> SResult<()> {
        let _ = self.dav("DELETE", &format!("{LOGS_DIR}/{name}"), &[], Body::Empty);
        Ok(())
    }
}

impl DavRemote {
    /// What is in the folder `path` (named `leaf`). `may_be_missing`: no such folder is an empty one.
    fn list_path(&self, path: &str, leaf: &str, may_be_missing: bool) -> SResult<Option<Listing>> {
        let q = br#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:"><d:prop><d:getcontentlength/></d:prop></d:propfind>"#;
        let mut resp = self.dav("PROPFIND", path, &[("depth", "1"), ("content-type", "application/xml; charset=utf-8")], Body::Bytes(q))?;
        match resp.status().as_u16() {
            207 => {}
            404 if may_be_missing => return Ok(Some(vec![])),
            // a server without PROPFIND can't be listed: nothing gets cleaned up
            405 | 501 => return Ok(None),
            s => return Err(SyncError::new(ErrKind::Other, tf!("The sync server answered {s} when reading the notes.", s = s))),
        }
        let xml = read_body(&mut resp, 1 << 28)?;
        let mut out: Vec<(String, Option<u64>)> = propfind_sizes(&String::from_utf8_lossy(&xml))
            .into_iter()
            .map(|(name, len)| (super::url::dec(&name), Some(len)))
            .filter(|(name, _)| name != leaf)
            .collect();
        out.sort();
        Ok(Some(out))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::mock_http::{serve, Reply, Req};
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::{Arc, Mutex};

    /// A small in-memory WebDAV server with Nextcloud's chunked upload, and ways to misbehave.
    #[derive(Default)]
    pub(in crate::sync) struct Dav {
        pub files: BTreeMap<String, Vec<u8>>,
        pub cols: BTreeSet<String>,
        /// "METHOD path" of every request that reached it.
        pub log: Vec<String>,
        /// Drop the next n connections without answering.
        pub drop_next: usize,
        /// Drop every n-th request (a flaky network all through a round).
        pub drop_every: usize,
        /// Drop every chunk upload numbered this or higher (an outage in the middle of a big upload).
        pub outage_from_chunk: Option<usize>,
        /// Answer 503 with `Retry-After: 0` this many times.
        pub busy: usize,
        /// Bytes the account may hold (507 above).
        pub quota: Option<usize>,
        /// Send this `Date` header.
        pub date: Option<String>,
        /// Refuse every request with 401.
        pub refuse: bool,
        /// Answer MOVE (other than a chunked upload's assembly) with 501: a server without it.
        pub no_move: bool,
    }

    fn etag(b: &[u8]) -> String {
        format!("\"{}\"", hash(b))
    }

    fn handle(d: &mut Dav, r: &Req, base: &str) -> Reply {
        d.log.push(format!("{} {}", r.method, r.path));
        if d.drop_next > 0 {
            d.drop_next -= 1;
            return Reply::Drop;
        }
        if d.drop_every > 0 && d.log.len().is_multiple_of(d.drop_every) {
            return Reply::Drop;
        }
        let mut extra: Vec<(String, String)> = d.date.iter().map(|v| ("date".to_string(), v.clone())).collect();
        if d.refuse {
            return Reply::status(401);
        }
        if d.busy > 0 {
            d.busy -= 1;
            extra.push(("retry-after".into(), "0".into()));
            return Reply::with(503, extra, vec![]);
        }
        let path = r.path.clone();
        let dest = r.header("destination").map(|v| v.trim_start_matches(base).to_string());
        match r.method.as_str() {
            "MKCOL" => {
                if d.cols.insert(path.trim_end_matches('/').to_string()) {
                    Reply::with(201, extra, vec![])
                } else {
                    Reply::with(405, extra, vec![])
                }
            }
            "PUT" => {
                let chunk_no = path.contains("/uploads/").then(|| path.rsplit('/').next().and_then(|n| n.parse::<usize>().ok())).flatten();
                if let (Some(n), Some(from)) = (chunk_no, d.outage_from_chunk) {
                    if n >= from {
                        return Reply::Drop;
                    }
                }
                let used: usize = d.files.iter().filter(|(k, _)| **k != path).map(|(_, v)| v.len()).sum();
                if d.quota.is_some_and(|q| used + r.body.len() > q) {
                    return Reply::with(507, extra, vec![]);
                }
                let cur = d.files.get(&path).map(|b| etag(b));
                if let Some(m) = r.header("if-match") {
                    if cur.as_deref() != Some(m) {
                        return Reply::with(412, extra, vec![]);
                    }
                }
                if r.header("if-none-match") == Some("*") && cur.is_some() {
                    return Reply::with(412, extra, vec![]);
                }
                extra.push(("etag".into(), etag(&r.body)));
                d.files.insert(path, r.body.clone());
                Reply::with(201, extra, vec![])
            }
            "HEAD" => Reply::with(if d.files.contains_key(&path) { 200 } else { 404 }, extra, vec![]),
            "GET" => match d.files.get(&path) {
                Some(b) => {
                    let t = etag(b);
                    if r.header("if-none-match") == Some(t.as_str()) {
                        return Reply::with(304, extra, vec![]);
                    }
                    extra.push(("etag".into(), t));
                    Reply::with(200, extra, b.clone())
                }
                None => Reply::with(404, extra, vec![]),
            },
            "PROPFIND" => {
                let dir = path.trim_end_matches('/').to_string() + "/";
                let mut xml = String::from(r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">"#);
                for (k, v) in d.files.range(dir.clone()..).take_while(|(k, _)| k.starts_with(&dir)) {
                    xml += &format!(
                        "<d:response><d:href>{k}</d:href><d:propstat><d:prop><d:getcontentlength>{}</d:getcontentlength></d:prop></d:propstat></d:response>",
                        v.len()
                    );
                }
                xml += "</d:multistatus>";
                Reply::with(207, extra, xml.into_bytes())
            }
            "MOVE" if d.no_move && !path.ends_with(".file") => Reply::with(501, extra, vec![]),
            "MOVE" => {
                let Some(dest) = dest else { return Reply::with(400, extra, vec![]) };
                if let Some(dir) = path.strip_suffix(".file") {
                    let parts: Vec<String> = d.files.keys().filter(|k| k.starts_with(dir)).cloned().collect();
                    let whole: Vec<u8> = parts.iter().flat_map(|k| d.files[k].clone()).collect();
                    if r.header("oc-total-length").and_then(|v| v.parse().ok()) != Some(whole.len()) {
                        return Reply::with(400, extra, vec![]);
                    }
                    for k in parts {
                        d.files.remove(&k);
                    }
                    d.cols.remove(dir.trim_end_matches('/'));
                    d.files.insert(dest, whole);
                } else {
                    let Some(b) = d.files.remove(&path) else { return Reply::with(404, extra, vec![]) };
                    d.files.insert(dest, b);
                }
                Reply::with(201, extra, vec![])
            }
            "DELETE" => {
                d.files.remove(&path);
                Reply::with(204, extra, vec![])
            }
            _ => Reply::with(405, extra, vec![]),
        }
    }

    /// A mock server; `nextcloud`: its address looks like Nextcloud's (chunked uploads).
    pub(in crate::sync) fn dav_server(nextcloud: bool) -> (Arc<Mutex<Dav>>, SyncSettings, super::super::mock_http::Server) {
        let state = Arc::new(Mutex::new(Dav::default()));
        let st = state.clone();
        let server = serve(move |r, base| handle(&mut st.lock().unwrap(), r, base));
        let url = if nextcloud { format!("{}/remote.php/dav/files/nils/", server.base) } else { format!("{}/dav/", server.base) };
        let s = SyncSettings { via: super::super::Via::WebDav, url, user: "nils".into(), password: "pw".into(), ..Default::default() };
        (state, s, server)
    }

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 31 % 253) as u8).collect()
    }

    fn tmp() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("ln-dav-{}", crate::model::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn finds_the_chunked_upload_area_and_reads_propfind() {
        assert_eq!(uploads_url("https://c.example/remote.php/dav/files/nils/Notes").as_deref(), Some("https://c.example/remote.php/dav/uploads/nils"));
        assert_eq!(uploads_url("https://c.example/dav"), None);
        assert_eq!(uploads_url("https://c.example/remote.php/dav/files/"), None);
        let xml = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:"><D:response><D:href>/up/x/</D:href><D:propstat><D:prop/></D:propstat></D:response>
            <D:response><D:href>/up/x/00001</D:href><D:propstat><D:prop><D:getcontentlength>65536</D:getcontentlength></D:prop></D:propstat></D:response>
            <response><href>/up/x/00002</href><propstat><prop><getcontentlength> 12 </getcontentlength></prop></propstat></response></D:multistatus>"#;
        let m = propfind_sizes(xml);
        assert_eq!(m.len(), 2);
        assert_eq!((m["00001"], m["00002"]), (65536, 12));
    }

    #[test]
    fn a_big_upload_that_broke_off_resumes_with_the_missing_chunks() {
        let (state, s, _srv) = dav_server(true);
        let home = tmp();
        let r = DavRemote::connect(&s, Journal::new(&home, s.target()), false).unwrap();
        let src = home.join("lecture.wav");
        let bytes = data(300_000); // 5 chunks of 64 KiB
        std::fs::write(&src, &bytes).unwrap();
        state.lock().unwrap().outage_from_chunk = Some(3);
        let e = r.put_file("1.wav", &src).unwrap_err();
        assert_eq!(e.kind, ErrKind::Offline, "{e}");
        assert_eq!(super::super::resume::unfinished(&home).len(), 1, "noted as unfinished");
        {
            let d = state.lock().unwrap();
            assert!(!d.files.contains_key("/remote.php/dav/files/nils/LeafNotes/files/1.wav"), "nothing half-done under the real name");
            assert_eq!(d.files.keys().filter(|k| k.contains("/uploads/")).count(), 2, "chunks 1 and 2 arrived");
        }
        // the next round: the outage is over; only chunks 3, 4 and 5 travel again
        let before = {
            let mut d = state.lock().unwrap();
            d.outage_from_chunk = None;
            d.log.len()
        };
        r.put_file("1.wav", &src).unwrap();
        let d = state.lock().unwrap();
        let puts: Vec<&String> = d.log[before..].iter().filter(|l| l.starts_with("PUT")).collect();
        assert_eq!(puts.len(), 3, "{puts:?}");
        assert!(puts.iter().all(|p| p.ends_with("00003") || p.ends_with("00004") || p.ends_with("00005")));
        assert_eq!(d.files["/remote.php/dav/files/nils/LeafNotes/files/1.wav"], bytes);
        assert!(!d.files.keys().any(|k| k.contains("/uploads/")), "the upload folder is gone");
        assert!(super::super::resume::unfinished(&home).is_empty());
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn other_servers_get_big_files_under_a_temporary_name_first() {
        let (state, s, _srv) = dav_server(false);
        let home = tmp();
        let r = DavRemote::connect(&s, Journal::none(), false).unwrap();
        let src = home.join("slides.pdf");
        let bytes = data(200_000);
        std::fs::write(&src, &bytes).unwrap();
        r.put_file("2.pdf", &src).unwrap();
        let d = state.lock().unwrap();
        assert_eq!(d.files["/dav/LeafNotes/files/2.pdf"], bytes);
        assert!(!d.files.contains_key("/dav/LeafNotes/files/2.pdf.part"));
        assert!(d.log.iter().any(|l| l == "PUT /dav/LeafNotes/files/2.pdf.part") && d.log.iter().any(|l| l == "MOVE /dav/LeafNotes/files/2.pdf.part"));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn passing_failures_retry_and_lasting_ones_report_their_kind() {
        let (state, s, _srv) = dav_server(false);
        let home = tmp();
        let r = DavRemote::connect(&s, Journal::none(), false).unwrap();
        // two dropped connections and a busy server: the page still goes up
        {
            let mut d = state.lock().unwrap();
            d.drop_next = 2;
            d.busy = 1;
        }
        r.put_page(7, b"{}").unwrap();
        assert_eq!(state.lock().unwrap().log.iter().filter(|l| l.ends_with("pages/7.json")).count(), 4);
        // a server that stays down: Offline, after the configured number of tries
        state.lock().unwrap().drop_next = 100;
        let before = state.lock().unwrap().log.len();
        assert_eq!(r.put_page(8, b"{}").unwrap_err().kind, ErrKind::Offline);
        assert_eq!(state.lock().unwrap().log.len() - before, Backoff::normal(false).tries as usize);
        // full: asked once, reported as such
        {
            let mut d = state.lock().unwrap();
            d.drop_next = 0;
            d.quota = Some(10);
        }
        let before = state.lock().unwrap().log.len();
        let src = home.join("pic.png");
        std::fs::write(&src, data(500)).unwrap();
        assert_eq!(r.put_file("3.png", &src).unwrap_err().kind, ErrKind::Full);
        assert_eq!(state.lock().unwrap().log.len() - before, 1);
        // a refused password isn't asked again either
        state.lock().unwrap().refuse = true;
        assert_eq!(r.get_page(1).unwrap_err().kind, ErrKind::SignIn);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn measures_the_servers_clock_without_trusting_it() {
        let (state, s, _srv) = dav_server(false);
        let r = DavRemote::connect(&s, Journal::none(), false).unwrap();
        // a server whose clock is 30 years behind: syncing works, the difference is only measured
        state.lock().unwrap().date = Some("Sun, 06 Nov 1994 08:49:37 GMT".into());
        r.put_page(1, b"{\"a\":1}").unwrap();
        assert_eq!(r.get_page(1).unwrap().unwrap(), b"{\"a\":1}");
        assert!(r.clock_skew().unwrap() < -900_000_000);
    }
}
