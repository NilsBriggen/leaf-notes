//! Google Drive remote: a "Leaf Notes" folder with "pages" and "files" subfolders.
//!
//! Hardening:
//! - every request is retried with backoff on dropped connections, 5xx answers and rate limits
//!   (429, and 403 `rateLimitExceeded`), honouring `Retry-After`; a full Drive or a refused
//!   sign-in is reported at once;
//! - big attachments (≥ 8 MB) go up as a resumable upload in 8 MB chunks. The session's address is
//!   kept in the upload journal, so an upload that broke off asks Drive how much arrived and sends
//!   only the rest, in this round or a later one (sessions last a week; an expired one starts over).
use super::oauth::google_access;
use super::remote::{agent_with, offline_hint, save_download, Area, Got, Listing, Put, Remote, LOGS_DIR, TRASH_DIR};
use super::resume::{read_chunk, Chunking, Journal};
use super::retry::{passing_status, passing_transport, retry_after, skew, with_backoff, Backoff, ErrKind, SResult, Step, SyncError};
use super::settings::SyncSettings;
use super::url::enc;
use super::LIBRARY_FILE;
use crate::tf;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;

const API: &str = "https://www.googleapis.com/drive/v3";
const UPLOAD: &str = "https://www.googleapis.com/upload/drive/v3/files";

type DriveFolderListing = HashMap<String, HashMap<String, (String, String)>>;
type Response = ureq::http::Response<ureq::Body>;

/// Google Drive: "Leaf Notes" root folder, plus its "pages" and "files" subfolders,
/// with a per-folder listing cache so a sync round uses ~1 list query per folder instead of N+1.
pub(super) struct DriveRemote {
    agent: ureq::Agent,
    token: String,
    folder: String,
    pages: String,
    files: String,
    listing: RefCell<DriveFolderListing>,
    /// The ids of `trash/pages` and `trash/files` once found (or made).
    trash: RefCell<HashMap<&'static str, String>>,
    /// The id of `logs` once found (or made: only when the first log goes up).
    logs: RefCell<Option<String>>,
    api: String,
    upload: String,
    backoff: Backoff,
    chunking: Chunking,
    journal: Journal,
    skew: Cell<Option<i64>>,
}

fn header(resp: &Response, name: &str) -> Option<String> {
    resp.headers().get(name).and_then(|v| v.to_str().ok()).map(String::from)
}

/// Where a resumable upload stands.
enum Upload {
    /// Bytes Drive has so far.
    At(u64),
    /// All there: the file's metadata.
    Finished(Value),
    /// The session expired.
    Gone,
}

/// The next byte Drive wants, from its `Range: bytes=0-N` (none: nothing arrived yet).
fn range_end(range: Option<&str>) -> u64 {
    range.and_then(|r| r.rsplit('-').next()).and_then(|n| n.trim().parse::<u64>().ok()).map_or(0, |n| n + 1)
}

impl DriveRemote {
    pub(super) fn connect(s: &SyncSettings, journal: Journal, quick: bool) -> SResult<Self> {
        let agent = agent_with(quick, 0);
        let token = google_access(&agent, &s.google_token)?;
        let mut r = Self::with(agent, token, API, UPLOAD, journal, quick);
        r.open_folders()?;
        Ok(r)
    }

    fn with(agent: ureq::Agent, token: String, api: &str, upload: &str, journal: Journal, quick: bool) -> Self {
        DriveRemote {
            agent,
            token,
            folder: String::new(),
            pages: String::new(),
            files: String::new(),
            listing: RefCell::new(HashMap::new()),
            trash: RefCell::new(HashMap::new()),
            logs: RefCell::new(None),
            api: api.into(),
            upload: upload.into(),
            backoff: Backoff::normal(quick),
            chunking: Chunking::drive(),
            journal,
            skew: Cell::new(None),
        }
    }

    fn open_folders(&mut self) -> SResult<()> {
        let folder = self.drive_folder("Leaf Notes", "root")?;
        let files = self.drive_folder("files", &folder)?;
        let pages = self.drive_folder("pages", &folder)?;
        (self.folder, self.pages, self.files) = (folder, pages, files);
        Ok(())
    }

    /// One try of a request. `raw`: the caller reads the status itself (upload sessions: 308, 404).
    fn once(&self, method: &str, url: &str, headers: &[(&str, &str)], body: Option<(&str, &[u8])>) -> Step<Response> {
        let mut b = ureq::http::Request::builder().method(method).uri(url).header("authorization", format!("Bearer {}", self.token));
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let sent = match body {
            Some((ct, data)) => b.header("content-type", ct).body(data.to_vec()).map(|r| self.agent.run(r)),
            None => b.body(()).map(|r| self.agent.run(r)),
        };
        let mut resp = match sent {
            Err(e) => return Step::Fail(SyncError::new(ErrKind::Other, e.to_string())),
            Ok(Err(e)) if passing_transport(&e) => {
                return Step::Retry(SyncError::new(ErrKind::Offline, tf!("Couldn't reach Google Drive: {e}", e = e) + offline_hint(&e)), None)
            }
            Ok(Err(e)) => return Step::Fail(SyncError::new(ErrKind::Setup, tf!("Couldn't reach Google Drive: {e}", e = e) + offline_hint(&e))),
            Ok(Ok(r)) => r,
        };
        let date = header(&resp, "date");
        if let Some(s) = skew(date.as_deref()) {
            self.skew.set(Some(s));
        }
        let wait = retry_after(header(&resp, "retry-after").as_deref(), date.as_deref());
        match resp.status().as_u16() {
            401 => Step::Fail(SyncError::new(ErrKind::SignIn, crate::tr("Google Drive refused the sign-in — sign in again in Settings › Sync."))),
            403 => {
                let v: Value = resp.body_mut().with_config().limit(1 << 16).read_json().unwrap_or(Value::Null);
                let reasons: Vec<&str> = v["error"]["errors"].as_array().into_iter().flatten().filter_map(|e| e["reason"].as_str()).collect();
                if reasons.iter().any(|r| matches!(*r, "rateLimitExceeded" | "userRateLimitExceeded")) {
                    Step::Retry(SyncError::new(ErrKind::Offline, crate::tr("Google Drive asks to slow down — trying again shortly.")), wait)
                } else if reasons.contains(&"storageQuotaExceeded") {
                    Step::Fail(SyncError::new(ErrKind::Full, crate::tr("Your Google Drive is full.")))
                } else {
                    Step::Fail(SyncError::new(
                        ErrKind::SignIn,
                        crate::tr("Google Drive refused access (is the Drive API on for this app, or is the Drive full?)."),
                    ))
                }
            }
            429 => Step::Retry(SyncError::new(ErrKind::Offline, crate::tr("Google Drive asks to slow down — trying again shortly.")), wait),
            s if passing_status(s) => Step::Retry(SyncError::new(ErrKind::Offline, tf!("Google Drive is busy ({s}) — trying again shortly.", s = s)), wait),
            _ => Step::Done(resp),
        }
    }

    fn gd_with(&self, method: &str, url: &str, headers: &[(&str, &str)], body: Option<(&str, &[u8])>) -> SResult<Response> {
        with_backoff(&self.backoff, method, || self.once(method, url, headers, body))
    }

    fn gd(&self, method: &str, url: &str, body: Option<(&str, Vec<u8>)>) -> SResult<Response> {
        let body = body.as_ref().map(|(ct, d)| (*ct, d.as_slice()));
        self.gd_with(method, url, &[], body)
    }

    fn json(&self, method: &str, url: &str, body: Option<Value>) -> SResult<Value> {
        let mut resp = self.gd(method, url, body.map(|v| ("application/json; charset=UTF-8", v.to_string().into_bytes())))?;
        let st = resp.status().as_u16();
        let v: Value = resp
            .body_mut()
            .read_json()
            .map_err(|e| SyncError::new(ErrKind::Offline, tf!("Google Drive sent an unexpected answer ({st}): {e}", st = st, e = e)))?;
        if (200..300).contains(&st) {
            Ok(v)
        } else {
            Err(SyncError::new(ErrKind::Other, tf!("Google Drive answered {st}: {x}", st = st, x = v["error"]["message"].as_str().unwrap_or(""))))
        }
    }

    /// Live lookup for a single file (used for optimistic concurrency check on `library.json`).
    fn drive_find_live(&self, name: &str, parent: &str) -> SResult<Option<(String, String)>> {
        let q = format!("name='{name}' and '{parent}' in parents and trashed=false");
        let v = self.json("GET", &format!("{}/files?q={}&orderBy=createdTime&fields=files(id,version)&pageSize=10&spaces=drive", self.api, enc(&q)), None)?;
        Ok(v["files"].get(0).map(|f| (f["id"].as_str().unwrap_or("").to_string(), f["version"].as_str().unwrap_or("").to_string())))
    }

    /// Batch-list all files in a Drive folder once (paginated) and cache them by name.
    fn drive_ensure_listed(&self, parent: &str) -> SResult<()> {
        let listing = &self.listing;
        if listing.borrow().contains_key(parent) {
            return Ok(());
        }
        let mut map = HashMap::new();
        let mut page_token: Option<String> = None;
        let q = format!("'{parent}' in parents and trashed=false");
        loop {
            let mut url =
                format!("{}/files?q={}&orderBy=createdTime&fields=nextPageToken,files(id,name,version)&pageSize=1000&spaces=drive", self.api, enc(&q));
            if let Some(tok) = &page_token {
                url.push_str("&pageToken=");
                url.push_str(&enc(tok));
            }
            let v = self.json("GET", &url, None)?;
            for f in v["files"].as_array().into_iter().flatten() {
                let (Some(name), Some(id)) = (f["name"].as_str(), f["id"].as_str()) else {
                    continue;
                };
                let ver = f["version"].as_str().unwrap_or("").to_string();
                // Keep oldest matching entry so every device picks the same file if duplicates ever exist.
                map.entry(name.to_string()).or_insert((id.to_string(), ver));
            }
            page_token = v["nextPageToken"].as_str().map(String::from).filter(|s| !s.is_empty());
            if page_token.is_none() {
                break;
            }
        }
        listing.borrow_mut().insert(parent.to_string(), map);
        Ok(())
    }

    fn drive_find_cached(&self, name: &str, parent: &str) -> SResult<Option<(String, String)>> {
        self.drive_ensure_listed(parent)?;
        Ok(self.listing.borrow().get(parent).and_then(|m| m.get(name)).cloned())
    }

    fn remember(&self, parent: &str, name: &str, v: &Value) {
        if let (Some(id), Some(m)) = (v["id"].as_str(), self.listing.borrow_mut().get_mut(parent)) {
            m.insert(name.to_string(), (id.to_string(), v["version"].as_str().unwrap_or("").to_string()));
        }
    }

    fn drive_delete_cached(&self, name: &str, parent: &str) -> SResult<()> {
        let Some((id, _)) = self.drive_find_cached(name, parent)? else { return Ok(()) };
        let _ = self.gd("DELETE", &format!("{}/files/{id}", self.api), None);
        if let Some(m) = self.listing.borrow_mut().get_mut(parent) {
            m.remove(name);
        }
        Ok(())
    }

    /// Delete a file and tell if that failed (unlike `drive_delete_cached`, which a clean-up of
    /// leftovers can afford to lose): a trashed copy that stays beside the one moved in would
    /// make two files of one name.
    fn drive_delete_strict(&self, name: &str, parent: &str) -> SResult<()> {
        // (looked up afresh: another device may have put a copy there since this round listed the folder)
        let Some((id, _)) = self.drive_find_live(name, parent)? else { return Ok(()) };
        let st = self.gd("DELETE", &format!("{}/files/{id}", self.api), None)?.status().as_u16();
        if !(200..300).contains(&st) && st != 404 {
            return Err(SyncError::new(ErrKind::Other, tf!("Google Drive answered {st}: {x}", st = st, x = name)));
        }
        if let Some(m) = self.listing.borrow_mut().get_mut(parent) {
            m.remove(name);
        }
        Ok(())
    }

    /// The live folder of an area.
    fn live_folder(&self, area: Area) -> &str {
        match area {
            Area::Pages => &self.pages,
            Area::Files => &self.files,
        }
    }

    /// `Leaf Notes/logs`; `create`: make it when it isn't there.
    fn logs_folder(&self, create: bool) -> SResult<Option<String>> {
        if let Some(id) = self.logs.borrow().as_ref() {
            return Ok(Some(id.clone()));
        }
        let id = if create {
            self.drive_folder(LOGS_DIR, &self.folder)?
        } else {
            match self.drive_find_live(LOGS_DIR, &self.folder)? {
                Some((id, _)) => id,
                None => return Ok(None),
            }
        };
        *self.logs.borrow_mut() = Some(id.clone());
        Ok(Some(id))
    }

    /// The trash folder of an area (`Leaf Notes/trash/pages`); `create`: make it when it isn't there.
    fn trash_folder(&self, area: Area, create: bool) -> SResult<Option<String>> {
        if let Some(id) = self.trash.borrow().get(area.dir()) {
            return Ok(Some(id.clone()));
        }
        let id = if create {
            let root = self.drive_folder(TRASH_DIR, &self.folder)?;
            self.drive_folder(area.dir(), &root)?
        } else {
            let Some((root, _)) = self.drive_find_live(TRASH_DIR, &self.folder)? else { return Ok(None) };
            let Some((id, _)) = self.drive_find_live(area.dir(), &root)? else { return Ok(None) };
            id
        };
        self.trash.borrow_mut().insert(area.dir(), id.clone());
        Ok(Some(id))
    }

    /// Move a file from one folder to another (Drive changes its parent: no copy, nothing sent
    /// again). A file of that name at the destination is replaced. `Ok(false)`: not in `from`.
    fn move_between(&self, name: &str, from: &str, to: &str) -> SResult<bool> {
        let Some((id, _)) = self.drive_find_live(name, from)? else { return Ok(false) };
        self.drive_delete_strict(name, to)?;
        let url = format!("{}/files/{id}?addParents={}&removeParents={}&fields=id,version", self.api, enc(to), enc(from));
        let v = self.json("PATCH", &url, Some(serde_json::json!({})))?;
        if let Some(m) = self.listing.borrow_mut().get_mut(from) {
            m.remove(name);
        }
        self.remember(to, name, &v);
        Ok(true)
    }

    /// A fresh listing of one folder (the round's cache for it is replaced). Where Drive holds two
    /// files of the same name, only the oldest is named: that is the one every device reads and deletes.
    fn list_folder(&self, parent: &str) -> SResult<Listing> {
        let q = format!("'{parent}' in parents and trashed=false");
        let mut map: HashMap<String, (String, String)> = HashMap::new();
        let mut out: Vec<(String, Option<u64>)> = vec![];
        let mut page_token: Option<String> = None;
        loop {
            let mut url =
                format!("{}/files?q={}&orderBy=createdTime&fields=nextPageToken,files(id,name,version,size)&pageSize=1000&spaces=drive", self.api, enc(&q));
            if let Some(tok) = &page_token {
                url.push_str("&pageToken=");
                url.push_str(&enc(tok));
            }
            let v = self.json("GET", &url, None)?;
            for f in v["files"].as_array().into_iter().flatten() {
                let (Some(name), Some(id)) = (f["name"].as_str(), f["id"].as_str()) else { continue };
                if map.contains_key(name) {
                    continue;
                }
                map.insert(name.to_string(), (id.to_string(), f["version"].as_str().unwrap_or("").to_string()));
                out.push((name.to_string(), f["size"].as_str().and_then(|s| s.parse().ok())));
            }
            page_token = v["nextPageToken"].as_str().map(String::from).filter(|s| !s.is_empty());
            if page_token.is_none() {
                break;
            }
        }
        self.listing.borrow_mut().insert(parent.to_string(), map);
        out.sort();
        Ok(out)
    }

    fn drive_folder(&self, name: &str, parent: &str) -> SResult<String> {
        if let Some((id, _)) = self.drive_find_live(name, parent)? {
            return Ok(id);
        }
        let v = self.json(
            "POST",
            &format!("{}/files?fields=id", self.api),
            Some(serde_json::json!({ "name": name, "mimeType": "application/vnd.google-apps.folder", "parents": [parent] })),
        )?;
        v["id"].as_str().map(String::from).ok_or(SyncError::new(ErrKind::Other, crate::tr("Google Drive didn't create the folder.")))
    }

    /// Open a resumable upload session: a new file, or new contents for `existing`. `size`: the
    /// whole length, when known up front.
    fn start_session(&self, existing: Option<&str>, name: &str, parent: &str, size: Option<u64>) -> SResult<String> {
        let up = &self.upload;
        let (method, url, meta) = match existing {
            Some(id) => ("PATCH", format!("{up}/{id}?uploadType=resumable&fields=id,version"), serde_json::json!({})),
            None => ("POST", format!("{up}?uploadType=resumable&fields=id,version"), serde_json::json!({ "name": name, "parents": [parent] })),
        };
        let len = size.map(|s| s.to_string());
        let h: Vec<(&str, &str)> = len.as_deref().map(|l| vec![("x-upload-content-length", l)]).unwrap_or_default();
        let resp = self.gd_with(method, &url, &h, Some(("application/json; charset=UTF-8", meta.to_string().as_bytes())))?;
        let st = resp.status().as_u16();
        match header(&resp, "location").filter(|_| st == 200) {
            Some(loc) => Ok(loc),
            None => Err(SyncError::new(ErrKind::Other, tf!("Google Drive answered {st} when starting the upload of {name}.", st = st, name = name))),
        }
    }

    /// Small contents in one go (pages, `library.json`).
    fn drive_upload(&self, existing: Option<&str>, name: &str, parent: &str, data: Vec<u8>) -> SResult<Value> {
        let loc = self.start_session(existing, name, parent, None)?;
        let mut resp = self.gd("PUT", &loc, Some(("application/octet-stream", data)))?;
        let st = resp.status().as_u16();
        if !(200..300).contains(&st) {
            return Err(SyncError::new(ErrKind::Other, tf!("Google Drive answered {st} when uploading {name}.", st = st, name = name)));
        }
        let v: Value = resp.body_mut().read_json().map_err(|e| SyncError::new(ErrKind::Offline, e.to_string()))?;
        self.remember(parent, name, &v);
        Ok(v)
    }

    fn finished(&self, mut resp: Response) -> SResult<Value> {
        resp.body_mut().read_json().map_err(|e| SyncError::new(ErrKind::Offline, e.to_string()))
    }

    /// Ask the session how much of `size` bytes arrived.
    fn upload_status(&self, loc: &str, name: &str, size: u64) -> SResult<Upload> {
        let range = format!("bytes */{size}");
        let resp = self.gd_with("PUT", loc, &[("content-range", &range)], Some(("application/octet-stream", &[])))?;
        match resp.status().as_u16() {
            200 | 201 => Ok(Upload::Finished(self.finished(resp)?)),
            308 => Ok(Upload::At(range_end(header(&resp, "range").as_deref()))),
            404 | 410 => Ok(Upload::Gone),
            st => Err(SyncError::new(ErrKind::Other, tf!("Google Drive answered {st} when uploading {name}.", st = st, name = name))),
        }
    }

    /// Send the rest of `from` to the session, one chunk at a time. A chunk that doesn't arrive is
    /// sent again from wherever Drive says it stands (with backoff); a lasting failure keeps the
    /// session for the next round.
    fn send_chunks(&self, loc: &str, name: &str, from: &Path, size: u64) -> SResult<Upload> {
        let mut fails = 0;
        let mut at = match self.upload_status(loc, name, size)? {
            Upload::At(n) => n,
            other => return Ok(other),
        };
        if at > 0 {
            crate::diag::event("upload-resumed", &format!("file={name} from_byte={at} size={size}"));
        }
        loop {
            let len = self.chunking.chunk.min(size - at);
            let data =
                read_chunk(from, at, len).map_err(|e| SyncError::new(super::retry::io_kind(&e), tf!("Couldn't read {name}: {e}", name = name, e = e)))?;
            let range = format!("bytes {at}-{}/{size}", at + len - 1);
            match self.once("PUT", loc, &[("content-range", &range)], Some(("application/octet-stream", &data))) {
                Step::Done(resp) => match resp.status().as_u16() {
                    200 | 201 => return Ok(Upload::Finished(self.finished(resp)?)),
                    308 => {
                        at = range_end(header(&resp, "range").as_deref());
                        fails = 0;
                    }
                    404 | 410 => return Ok(Upload::Gone),
                    st => return Err(SyncError::new(ErrKind::Other, tf!("Google Drive answered {st} when uploading {name}.", st = st, name = name))),
                },
                Step::Fail(e) => return Err(e),
                Step::Retry(e, wait) => {
                    fails += 1;
                    if fails >= self.backoff.tries {
                        return Err(e);
                    }
                    std::thread::sleep(wait.unwrap_or_else(|| self.backoff.delay(fails - 1, 0.5)).min(self.backoff.max));
                    crate::diag::event("retry-net", &format!("step=upload-chunk try={} {}", fails + 1, e.msg));
                    // where does it stand now? (part of the chunk may have arrived)
                    match self.upload_status(loc, name, size)? {
                        Upload::At(n) => at = n,
                        other => return Ok(other),
                    }
                }
            }
            if at >= size {
                // all sent, but no final answer: ask once more
                return self.upload_status(loc, name, size);
            }
        }
    }

    /// A big attachment, in chunks, resuming a session an earlier round left.
    fn put_big(&self, name: &str, from: &Path, size: u64) -> SResult<()> {
        let mut session = self.journal.find(name, size).map(|u| u.session).filter(|s| !s.is_empty());
        for _ in 0..2 {
            let loc = match session.take() {
                Some(l) => l,
                None => {
                    let l = self.start_session(None, name, &self.files, Some(size))?;
                    self.journal.start(name, size, &l);
                    l
                }
            };
            match self.send_chunks(&loc, name, from, size)? {
                Upload::Finished(v) => {
                    self.remember(&self.files, name, &v);
                    self.journal.done(name);
                    return Ok(());
                }
                Upload::Gone => {
                    crate::diag::event("upload-session-expired", &format!("file={name}"));
                    self.journal.done(name);
                }
                Upload::At(_) => return Err(SyncError::new(ErrKind::Offline, tf!("Google Drive answered {st} when uploading {name}.", st = 308, name = name))),
            }
        }
        Err(SyncError::new(ErrKind::Offline, tf!("Google Drive answered {st} when uploading {name}.", st = 404, name = name)))
    }
}

impl Remote for DriveRemote {
    fn get_named_root(&self, name: &str, known: Option<&str>) -> SResult<Got> {
        match self.drive_find_live(name, &self.folder)? {
            None => Ok(Got::Missing),
            Some((_, v)) if known == Some(v.as_str()) => Ok(Got::Same),
            Some((id, v)) => {
                let mut resp = self.gd("GET", &format!("{}/files/{id}?alt=media", self.api), None)?;
                if resp.status().as_u16() != 200 {
                    return Err(SyncError::new(ErrKind::Other, tf!("Google Drive answered {status} when reading the notes.", status = resp.status())));
                }
                let b = resp
                    .body_mut()
                    .with_config()
                    .limit(1 << 31)
                    .read_to_vec()
                    .map_err(|e| SyncError::new(ErrKind::Offline, tf!("The download of the notes broke off: {e}", e = e)))?;
                Ok(Got::Data(b, v))
            }
        }
    }

    fn put_library(&self, bytes: &[u8], expect: Option<&str>) -> SResult<Put> {
        let folder = &self.folder;
        let now = self.drive_find_live(LIBRARY_FILE, folder)?;
        if now.as_ref().map(|(_, v)| v.as_str()) != expect {
            return Ok(Put::Changed);
        }
        let meta = self.drive_upload(now.as_ref().map(|(id, _)| id.as_str()), LIBRARY_FILE, folder, bytes.to_vec())?;
        Ok(Put::Done(meta["version"].as_str().unwrap_or("").to_string()))
    }

    fn get_page(&self, id: u64) -> SResult<Option<Vec<u8>>> {
        let name = format!("{id}.json");
        let Some((fid, _)) = self.drive_find_cached(&name, &self.pages)? else { return Ok(None) };
        let mut resp = self.gd("GET", &format!("{}/files/{fid}?alt=media", self.api), None)?;
        if resp.status().as_u16() != 200 {
            return Err(SyncError::new(ErrKind::Other, tf!("Google Drive answered {status} when reading the notes.", status = resp.status())));
        }
        let b = resp
            .body_mut()
            .with_config()
            .limit(1 << 28)
            .read_to_vec()
            .map_err(|e| SyncError::new(ErrKind::Offline, tf!("The download of the notes broke off: {e}", e = e)))?;
        Ok(Some(b))
    }

    fn put_page(&self, id: u64, bytes: &[u8]) -> SResult<()> {
        let name = format!("{id}.json");
        let existing = self.drive_find_cached(&name, &self.pages)?;
        self.drive_upload(existing.as_ref().map(|(fid, _)| fid.as_str()), &name, &self.pages, bytes.to_vec()).map(|_| ())
    }

    fn delete_page(&self, id: u64) -> SResult<()> {
        let name = format!("{id}.json");
        self.drive_delete_cached(&name, &self.pages)
    }

    fn put_file(&self, name: &str, from: &Path) -> SResult<()> {
        if self.drive_find_cached(name, &self.files)?.is_some() {
            return Ok(());
        }
        let size = std::fs::metadata(from).map_err(|e| SyncError::new(super::retry::io_kind(&e), tf!("Couldn't read {name}: {e}", name = name, e = e)))?.len();
        if size >= self.chunking.threshold {
            return self.put_big(name, from, size);
        }
        let data = std::fs::read(from).map_err(|e| SyncError::new(super::retry::io_kind(&e), tf!("Couldn't read {name}: {e}", name = name, e = e)))?;
        self.drive_upload(None, name, &self.files, data).map(|_| ())
    }

    fn remove_file(&self, name: &str) -> SResult<()> {
        self.drive_delete_cached(name, &self.files)
    }

    fn download_file(&self, name: &str, tmp: &Path) -> SResult<bool> {
        let Some((id, _)) = self.drive_find_cached(name, &self.files)? else { return Ok(false) };
        let resp = self.gd("GET", &format!("{}/files/{id}?alt=media", self.api), None)?;
        if resp.status().as_u16() != 200 {
            return Err(SyncError::new(ErrKind::Other, tf!("Google Drive answered {status} when downloading {name}.", status = resp.status(), name = name)));
        }
        let expect = header(&resp, "content-length").and_then(|v| v.trim().parse().ok());
        save_download(resp.into_body().into_reader(), tmp, expect, name)
    }

    fn clock_skew(&self) -> Option<i64> {
        self.skew.get()
    }

    fn can_trash(&self) -> bool {
        true
    }

    fn trash_blob(&self, area: Area, name: &str) -> SResult<()> {
        let Some(to) = self.trash_folder(area, true)? else { return Ok(()) };
        self.move_between(name, self.live_folder(area), &to).map(|_| ())
    }

    fn restore_blob(&self, area: Area, name: &str) -> SResult<bool> {
        let Some(trash) = self.trash_folder(area, false)? else { return Ok(false) };
        let live = self.live_folder(area);
        if self.drive_find_live(name, &trash)?.is_none() {
            return Ok(false);
        }
        if self.drive_find_live(name, live)?.is_some() {
            // a copy is there again (a device uploaded it anew): that one stays, the trashed one goes
            self.drive_delete_strict(name, &trash)?;
            return Ok(true);
        }
        self.move_between(name, &trash, live)
    }

    fn list_trash(&self, area: Area) -> SResult<Option<Listing>> {
        match self.trash_folder(area, false)? {
            Some(f) => self.list_folder(&f).map(Some),
            None => Ok(Some(vec![])),
        }
    }

    fn purge_blob(&self, area: Area, name: &str) -> SResult<()> {
        match self.trash_folder(area, false)? {
            Some(f) => self.drive_delete_strict(name, &f),
            None => Ok(()),
        }
    }

    fn list(&self, area: Area) -> SResult<Option<Listing>> {
        self.list_folder(self.live_folder(area)).map(Some)
    }

    fn keeps_logs(&self) -> bool {
        true
    }

    fn get_log(&self, name: &str) -> SResult<Option<Vec<u8>>> {
        let Some(folder) = self.logs_folder(false)? else { return Ok(None) };
        let Some((fid, _)) = self.drive_find_cached(name, &folder)? else { return Ok(None) };
        let mut resp = self.gd("GET", &format!("{}/files/{fid}?alt=media", self.api), None)?;
        if resp.status().as_u16() != 200 {
            return Err(SyncError::new(ErrKind::Other, tf!("Google Drive answered {status} when reading the notes.", status = resp.status())));
        }
        let b = resp
            .body_mut()
            .with_config()
            .limit(1 << 28)
            .read_to_vec()
            .map_err(|e| SyncError::new(ErrKind::Offline, tf!("The download of the notes broke off: {e}", e = e)))?;
        Ok(Some(b))
    }

    fn put_log(&self, name: &str, bytes: &[u8]) -> SResult<()> {
        let Some(folder) = self.logs_folder(true)? else { return Ok(()) };
        let existing = self.drive_find_cached(name, &folder)?;
        self.drive_upload(existing.as_ref().map(|(fid, _)| fid.as_str()), name, &folder, bytes.to_vec()).map(|_| ())
    }

    fn list_logs(&self) -> SResult<Option<Listing>> {
        match self.logs_folder(false)? {
            Some(f) => self.list_folder(&f).map(Some),
            None => Ok(Some(vec![])),
        }
    }

    fn delete_log(&self, name: &str) -> SResult<()> {
        match self.logs_folder(false)? {
            Some(f) => self.drive_delete_cached(name, &f),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::mock_http::{serve, Reply, Req};
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Just enough of Drive's resumable upload protocol, with ways to misbehave.
    #[derive(Default)]
    struct Drive {
        /// session id → (total size, bytes so far)
        sessions: HashMap<String, (u64, Vec<u8>)>,
        done: HashMap<String, Vec<u8>>,
        log: Vec<String>,
        /// Drop chunk uploads from this byte offset on (an outage mid-upload).
        outage_from: Option<u64>,
        /// Drop the next n chunk uploads (a flaky network).
        drop_chunks: usize,
        /// Sessions that have expired.
        expired: Vec<String>,
        /// Answer with this 403 reason.
        refuse: Option<&'static str>,
        /// Only keep half of the next chunk (a connection that broke after part of it arrived), then drop.
        tear_next: bool,
    }

    fn handle(d: &mut Drive, r: &Req, base: &str) -> Reply {
        d.log.push(format!("{} {}{}", r.method, r.path, r.header("content-range").map(|c| format!(" [{c}]")).unwrap_or_default()));
        if let Some(reason) = d.refuse {
            let body = serde_json::json!({ "error": { "errors": [{ "reason": reason }], "message": reason } }).to_string();
            return Reply::with(403, vec![], body.into_bytes());
        }
        if r.method == "POST" && r.path == "/upload" {
            let id = format!("s{}", d.sessions.len() + d.done.len() + 1);
            let size: u64 = r.header("x-upload-content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
            d.sessions.insert(id.clone(), (size, vec![]));
            return Reply::with(200, vec![("location".into(), format!("{base}/session/{id}"))], vec![]);
        }
        let Some(id) = r.path.strip_prefix("/session/").map(String::from) else { return Reply::status(404) };
        if d.expired.contains(&id) {
            return Reply::status(404);
        }
        let Some((size, got)) = d.sessions.get_mut(&id) else { return Reply::status(404) };
        let cr = r.header("content-range").unwrap_or("");
        let range = |got: &Vec<u8>| if got.is_empty() { vec![] } else { vec![("range".to_string(), format!("bytes=0-{}", got.len() - 1))] };
        if cr.starts_with("bytes */") {
            return Reply::with(308, range(got), vec![]);
        }
        let start: u64 = cr.trim_start_matches("bytes ").split('-').next().and_then(|v| v.parse().ok()).unwrap_or(u64::MAX);
        if d.outage_from.is_some_and(|o| start >= o) {
            return Reply::Drop;
        }
        if d.drop_chunks > 0 {
            d.drop_chunks -= 1;
            return Reply::Drop;
        }
        if start != got.len() as u64 {
            return Reply::status(400);
        }
        if d.tear_next {
            d.tear_next = false;
            got.extend_from_slice(&r.body[..r.body.len() / 2]);
            return Reply::Drop;
        }
        got.extend_from_slice(&r.body);
        if got.len() as u64 == *size {
            let (_, all) = d.sessions.remove(&id).unwrap();
            d.done.insert(id.clone(), all);
            return Reply::with(200, vec![], serde_json::json!({ "id": format!("file-{id}"), "version": "1" }).to_string().into_bytes());
        }
        Reply::with(308, range(got), vec![])
    }

    fn drive(home: &Path) -> (Arc<Mutex<Drive>>, DriveRemote, super::super::mock_http::Server) {
        let state = Arc::new(Mutex::new(Drive::default()));
        let st = state.clone();
        let server = serve(move |r, base| handle(&mut st.lock().unwrap(), r, base));
        let mut r = DriveRemote::with(
            agent_with(false, 0),
            "tok".into(),
            &format!("{}/api", server.base),
            &format!("{}/upload", server.base),
            Journal::new(home, "google:t".into()),
            false,
        );
        r.files = "files-folder".into();
        r.listing.borrow_mut().insert("files-folder".into(), HashMap::new());
        (state, r, server)
    }

    fn tmp() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("ln-drive-{}", crate::model::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 17 % 241) as u8).collect()
    }

    #[test]
    fn big_uploads_go_in_chunks_and_survive_a_flaky_network() {
        let home = tmp();
        let (state, r, _srv) = drive(&home);
        let src = home.join("rec.wav");
        let bytes = data(330_000); // 6 chunks of 64 KiB
        std::fs::write(&src, &bytes).unwrap();
        {
            let mut d = state.lock().unwrap();
            d.drop_chunks = 2;
            d.tear_next = false;
        }
        r.put_file("9.wav", &src).unwrap();
        let d = state.lock().unwrap();
        assert_eq!(d.done.values().next().unwrap(), &bytes);
        assert!(super::super::resume::unfinished(&home).is_empty());
        assert!(r.drive_find_cached("9.wav", "files-folder").unwrap().is_some(), "listed afterwards");
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_chunk_cut_off_halfway_is_resent_from_where_drive_stands() {
        let home = tmp();
        let (state, r, _srv) = drive(&home);
        let src = home.join("rec.wav");
        let bytes = data(200_000);
        std::fs::write(&src, &bytes).unwrap();
        state.lock().unwrap().tear_next = true;
        r.put_file("9.wav", &src).unwrap();
        assert_eq!(state.lock().unwrap().done.values().next().unwrap(), &bytes);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn an_upload_that_broke_off_resumes_in_the_next_round() {
        let home = tmp();
        let (state, r, _srv) = drive(&home);
        let src = home.join("rec.wav");
        let bytes = data(330_000);
        std::fs::write(&src, &bytes).unwrap();
        state.lock().unwrap().outage_from = Some(3 * 65_536);
        assert_eq!(r.put_file("9.wav", &src).unwrap_err().kind, ErrKind::Offline);
        assert_eq!(super::super::resume::unfinished(&home).len(), 1, "the session is kept");
        let before = {
            let mut d = state.lock().unwrap();
            d.outage_from = None;
            d.log.len()
        };
        // a new round (a new connection to Drive) picks the session up again
        let mut r2 = DriveRemote::with(agent_with(false, 0), "tok".into(), &r.api, &r.upload, Journal::new(&home, "google:t".into()), false);
        r2.files = "files-folder".into();
        r2.listing.borrow_mut().insert("files-folder".into(), HashMap::new());
        r2.put_file("9.wav", &src).unwrap();
        let d = state.lock().unwrap();
        let sent: Vec<&String> = d.log[before..].iter().filter(|l| l.contains("[bytes ") && !l.contains("*/")).collect();
        assert_eq!(sent.len(), 3, "only the last three chunks travel again: {sent:?}");
        assert!(!d.log[before..].iter().any(|l| l.starts_with("POST")), "no new session");
        assert_eq!(d.done.values().next().unwrap(), &bytes);
        assert!(super::super::resume::unfinished(&home).is_empty());
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn an_expired_session_starts_over_and_quota_or_rate_limits_are_told_apart() {
        let home = tmp();
        let (state, r, _srv) = drive(&home);
        let src = home.join("rec.wav");
        let bytes = data(150_000);
        std::fs::write(&src, &bytes).unwrap();
        r.journal.start("9.wav", 150_000, &format!("{}/session/old", r.upload.trim_end_matches("/upload")));
        state.lock().unwrap().expired.push("old".into());
        r.put_file("9.wav", &src).unwrap();
        assert_eq!(state.lock().unwrap().done.values().next().unwrap(), &bytes);

        state.lock().unwrap().refuse = Some("storageQuotaExceeded");
        let src2 = home.join("b.wav");
        std::fs::write(&src2, data(1000)).unwrap();
        let before = state.lock().unwrap().log.len();
        assert_eq!(r.put_file("10.wav", &src2).unwrap_err().kind, ErrKind::Full);
        assert_eq!(state.lock().unwrap().log.len() - before, 1, "a full Drive isn't asked again");
        state.lock().unwrap().refuse = Some("userRateLimitExceeded");
        let before = state.lock().unwrap().log.len();
        assert_eq!(r.put_file("10.wav", &src2).unwrap_err().kind, ErrKind::Offline);
        assert_eq!(state.lock().unwrap().log.len() - before, Backoff::normal(false).tries as usize, "rate limits are retried");
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn reads_drives_range_header() {
        assert_eq!(range_end(Some("bytes=0-65535")), 65_536);
        assert_eq!(range_end(None), 0);
        assert_eq!(range_end(Some("garbage")), 0);
    }

    /// A folder tree like Drive's: files and folders with a parent, listed by `'ID' in parents`, moved
    /// by `addParents`/`removeParents`.
    #[derive(Default)]
    struct Tree {
        /// id → (name, parent, bytes)
        nodes: std::collections::BTreeMap<String, (String, String, Vec<u8>)>,
        next: usize,
        log: Vec<String>,
    }

    fn param(query: &str, key: &str) -> Option<String> {
        query.split('&').find_map(|kv| kv.strip_prefix(&format!("{key}=")).map(super::super::url::dec))
    }

    fn tree_handler(t: &mut Tree, r: &Req) -> Reply {
        t.log.push(format!("{} {} {}", r.method, r.path, super::super::url::dec(&r.query)));
        let json = |v: Value| Reply::with(200, vec![], v.to_string().into_bytes());
        match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/api/files") => {
                let q = param(&r.query, "q").unwrap_or_default();
                let quoted: Vec<&str> = q.split('\'').skip(1).step_by(2).collect();
                let parent = quoted.last().unwrap_or(&"").to_string();
                let name = q.starts_with("name='").then(|| quoted[0].to_string());
                let files: Vec<Value> = t
                    .nodes
                    .iter()
                    .filter(|(_, (n, p, _))| *p == parent && name.as_ref().is_none_or(|x| x == n))
                    .map(|(id, (n, _, b))| serde_json::json!({ "id": id, "name": n, "version": "1", "size": b.len().to_string() }))
                    .collect();
                json(serde_json::json!({ "files": files }))
            }
            ("POST", "/api/files") => {
                let v: Value = serde_json::from_slice(&r.body).unwrap();
                t.next += 1;
                let id = format!("n{}", t.next);
                t.nodes.insert(id.clone(), (v["name"].as_str().unwrap().into(), v["parents"][0].as_str().unwrap().into(), vec![]));
                json(serde_json::json!({ "id": id }))
            }
            ("PATCH", p) if p.starts_with("/api/files/") => {
                let id = p.trim_start_matches("/api/files/");
                let (add, remove) = (param(&r.query, "addParents"), param(&r.query, "removeParents"));
                match t.nodes.get_mut(id) {
                    Some(n) if remove.as_deref() == Some(n.1.as_str()) => {
                        n.1 = add.unwrap();
                        json(serde_json::json!({ "id": id, "version": "2" }))
                    }
                    _ => Reply::status(404),
                }
            }
            ("DELETE", p) if p.starts_with("/api/files/") => {
                t.nodes.remove(p.trim_start_matches("/api/files/"));
                Reply::status(204)
            }
            _ => Reply::status(404),
        }
    }

    #[test]
    fn drive_moves_blobs_to_a_trash_folder_and_back_by_changing_their_parent() {
        let state = Arc::new(Mutex::new(Tree::default()));
        {
            let mut t = state.lock().unwrap();
            for (id, name, parent, bytes) in [("f1", "a.png", "files", &b"picture"[..]), ("p1", "7.json", "pages", &b"{}"[..])] {
                t.nodes.insert(id.into(), (name.into(), parent.into(), bytes.to_vec()));
            }
        }
        let st = state.clone();
        let server = serve(move |r, _| tree_handler(&mut st.lock().unwrap(), r));
        let home = tmp();
        let mut r =
            DriveRemote::with(agent_with(false, 0), "tok".into(), &format!("{}/api", server.base), &format!("{}/upload", server.base), Journal::none(), false);
        (r.folder, r.pages, r.files) = ("root".into(), "pages".into(), "files".into());
        assert!(r.can_trash());
        let parents = |name: &str| -> Vec<String> { state.lock().unwrap().nodes.values().filter(|(n, _, _)| n == name).map(|(_, p, _)| p.clone()).collect() };

        // nothing trashed yet: an empty trash, and looking doesn't make folders
        assert_eq!(r.list_trash(Area::Files).unwrap().unwrap(), vec![]);
        assert!(!r.restore_blob(Area::Files, "a.png").unwrap());
        assert!(!state.lock().unwrap().nodes.values().any(|(n, _, _)| n == "trash"));

        // trashing makes trash/files on first use and changes the parent: no copy, no upload
        r.trash_blob(Area::Files, "a.png").unwrap();
        let trash_files = parents("a.png");
        assert_eq!(trash_files.len(), 1);
        assert_ne!(trash_files[0], "files");
        {
            let t = state.lock().unwrap();
            assert!(t.nodes.values().any(|(n, p, _)| n == "trash" && p == "root"), "trash/ made");
            assert!(!t.log.iter().any(|l| l.starts_with("POST /upload")), "nothing uploaded");
            assert_eq!(t.nodes["f1"].2, b"picture", "the same file, moved");
        }
        assert!(r.list(Area::Files).unwrap().unwrap().is_empty(), "not in the live listing");
        assert_eq!(r.list_trash(Area::Files).unwrap().unwrap(), vec![("a.png".to_string(), Some(7))]);

        // back
        assert!(r.restore_blob(Area::Files, "a.png").unwrap());
        assert_eq!(parents("a.png"), vec!["files".to_string()]);
        assert!(r.list_trash(Area::Files).unwrap().unwrap().is_empty());

        // a live copy is there again while an older one sits in the trash: the live one stays
        r.trash_blob(Area::Files, "a.png").unwrap();
        state.lock().unwrap().nodes.insert("f2".into(), ("a.png".into(), "files".into(), b"new".to_vec()));
        assert!(r.restore_blob(Area::Files, "a.png").unwrap());
        {
            let t = state.lock().unwrap();
            assert_eq!(t.nodes.values().filter(|(n, _, _)| n == "a.png").count(), 1, "the trashed copy was deleted");
            assert_eq!(t.nodes["f2"].2, b"new");
        }

        // a trashed copy of the same name is replaced by the next one that comes in (never two of one name)
        r.trash_blob(Area::Files, "a.png").unwrap();
        state.lock().unwrap().nodes.insert("f3".into(), ("a.png".into(), "files".into(), b"newer".to_vec()));
        r.trash_blob(Area::Files, "a.png").unwrap();
        assert_eq!(state.lock().unwrap().nodes.values().filter(|(n, _, _)| n == "a.png").count(), 1);
        assert_eq!(state.lock().unwrap().nodes["f3"].2, b"newer");

        // pages have their own trash folder, and the final delete removes the file
        r.trash_blob(Area::Pages, "7.json").unwrap();
        assert_eq!(r.list_trash(Area::Pages).unwrap().unwrap().len(), 1);
        r.purge_blob(Area::Files, "a.png").unwrap();
        assert!(r.list_trash(Area::Files).unwrap().unwrap().is_empty());
        assert!(!state.lock().unwrap().nodes.values().any(|(n, _, _)| n == "a.png"));
        let _ = std::fs::remove_dir_all(home);
    }
}
