//! Google Drive remote: a "Leaf Notes" folder with "pages" and "files" subfolders.
use super::oauth::google_access;
use super::remote::{agent, offline_hint, Got, Put, Remote};
use super::settings::SyncSettings;
use super::url::enc;
use super::LIBRARY_FILE;
use crate::tf;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

const API: &str = "https://www.googleapis.com/drive/v3";

type DriveFolderListing = HashMap<String, HashMap<String, (String, String)>>;

/// Google Drive: "Leaf Notes" root folder, plus its "pages" and "files" subfolders,
/// with a per-folder listing cache so a sync round uses ~1 list query per folder instead of N+1.
pub(super) struct DriveRemote {
    agent: ureq::Agent,
    token: String,
    folder: String,
    pages: String,
    files: String,
    listing: RefCell<DriveFolderListing>,
}

impl DriveRemote {
    pub(super) fn connect(s: &SyncSettings, quick: bool) -> Result<Self, String> {
        let agent = agent(quick);
        let token = google_access(&agent, &s.google_token)?;
        let mut r = DriveRemote {
            agent,
            token,
            folder: String::new(),
            pages: String::new(),
            files: String::new(),
            listing: RefCell::new(HashMap::new()),
        };
        let folder = r.drive_folder("Leaf Notes", "root")?;
        let files = r.drive_folder("files", &folder)?;
        let pages = r.drive_folder("pages", &folder)?;
        (r.folder, r.pages, r.files) = (folder, pages, files);
        Ok(r)
    }

    fn gd(
        &self,
        method: &str,
        url: &str,
        body: Option<(&str, Vec<u8>)>,
    ) -> Result<ureq::http::Response<ureq::Body>, String> {
        let DriveRemote { agent, token, .. } = self;
        let b = ureq::http::Request::builder()
            .method(method)
            .uri(url)
            .header("authorization", format!("Bearer {token}", token = token));
        let r = match body {
            Some((ct, data)) => agent.run(
                b.header("content-type", ct)
                    .body(data)
                    .map_err(|e| e.to_string())?,
            ),
            None => agent.run(b.body(()).map_err(|e| e.to_string())?),
        };
        let resp =
            r.map_err(|e| tf!("Couldn't reach Google Drive: {e}", e = e) + offline_hint(&e))?;
        match resp.status().as_u16() {
            401 => Err(crate::tr("Google Drive refused the sign-in — sign in again in Settings ▸ Sync.").into()),
            403 => Err(crate::tr("Google Drive refused access (is the Drive API on for this app, or is the Drive full?).").into()),
            429 => Err(crate::tr("Google Drive asks to slow down — trying again shortly.").into()),
            _ => Ok(resp),
        }
    }

    fn json(&self, method: &str, url: &str, body: Option<Value>) -> Result<Value, String> {
        let mut resp = self.gd(
            method,
            url,
            body.map(|v| {
                (
                    "application/json; charset=UTF-8",
                    v.to_string().into_bytes(),
                )
            }),
        )?;
        let st = resp.status().as_u16();
        let v: Value = resp.body_mut().read_json().map_err(|e| {
            tf!(
                "Google Drive sent an unexpected answer ({st}): {e}",
                st = st,
                e = e
            )
        })?;
        if (200..300).contains(&st) {
            Ok(v)
        } else {
            Err(tf!(
                "Google Drive answered {st}: {x}",
                st = st,
                x = v["error"]["message"].as_str().unwrap_or("")
            ))
        }
    }

    /// Live lookup for a single file (used for optimistic concurrency check on `library.json`).
    fn drive_find_live(
        &self,
        name: &str,
        parent: &str,
    ) -> Result<Option<(String, String)>, String> {
        let q = format!("name='{name}' and '{parent}' in parents and trashed=false");
        let v = self.json(
            "GET",
            &format!("{API}/files?q={}&orderBy=createdTime&fields=files(id,version)&pageSize=10&spaces=drive", enc(&q)),
            None,
        )?;
        Ok(v["files"].get(0).map(|f| {
            (
                f["id"].as_str().unwrap_or("").to_string(),
                f["version"].as_str().unwrap_or("").to_string(),
            )
        }))
    }

    /// Batch-list all files in a Drive folder once (paginated) and cache them by name.
    fn drive_ensure_listed(&self, parent: &str) -> Result<(), String> {
        let listing = &self.listing;
        if listing.borrow().contains_key(parent) {
            return Ok(());
        }
        let mut map = HashMap::new();
        let mut page_token: Option<String> = None;
        let q = format!("'{parent}' in parents and trashed=false");
        loop {
            let mut url = format!(
                "{API}/files?q={}&orderBy=createdTime&fields=nextPageToken,files(id,name,version)&pageSize=1000&spaces=drive",
                enc(&q)
            );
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
            page_token = v["nextPageToken"]
                .as_str()
                .map(String::from)
                .filter(|s| !s.is_empty());
            if page_token.is_none() {
                break;
            }
        }
        listing.borrow_mut().insert(parent.to_string(), map);
        Ok(())
    }

    fn drive_find_cached(
        &self,
        name: &str,
        parent: &str,
    ) -> Result<Option<(String, String)>, String> {
        self.drive_ensure_listed(parent)?;
        Ok(self
            .listing
            .borrow()
            .get(parent)
            .and_then(|m| m.get(name))
            .cloned())
    }

    fn drive_delete_cached(&self, name: &str, parent: &str) -> Result<(), String> {
        let Some((id, _)) = self.drive_find_cached(name, parent)? else {
            return Ok(());
        };
        let _ = self.gd("DELETE", &format!("{API}/files/{id}"), None);
        if let Some(m) = self.listing.borrow_mut().get_mut(parent) {
            m.remove(name);
        }
        Ok(())
    }

    fn drive_folder(&self, name: &str, parent: &str) -> Result<String, String> {
        if let Some((id, _)) = self.drive_find_live(name, parent)? {
            return Ok(id);
        }
        let v = self.json(
            "POST",
            &format!("{API}/files?fields=id"),
            Some(serde_json::json!({ "name": name, "mimeType": "application/vnd.google-apps.folder", "parents": [parent] })),
        )?;
        v["id"]
            .as_str()
            .map(String::from)
            .ok_or(crate::tr("Google Drive didn't create the folder.").into())
    }

    /// Resumable upload (works for any size): a new file, or new contents for `existing`.
    fn drive_upload(
        &self,
        existing: Option<&str>,
        name: &str,
        parent: &str,
        data: Vec<u8>,
    ) -> Result<Value, String> {
        let up = "https://www.googleapis.com/upload/drive/v3/files";
        let (method, url, meta) = match existing {
            Some(id) => (
                "PATCH",
                format!("{up}/{id}?uploadType=resumable&fields=id,version"),
                serde_json::json!({}),
            ),
            None => (
                "POST",
                format!("{up}?uploadType=resumable&fields=id,version"),
                serde_json::json!({ "name": name, "parents": [parent] }),
            ),
        };
        let resp = self.gd(
            method,
            &url,
            Some((
                "application/json; charset=UTF-8",
                meta.to_string().into_bytes(),
            )),
        )?;
        let st = resp.status().as_u16();
        let loc = resp
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(String::from);
        let Some(loc) = loc.filter(|_| st == 200) else {
            return Err(tf!(
                "Google Drive answered {st} when starting the upload of {name}.",
                st = st,
                name = name
            ));
        };
        let mut resp = self.gd("PUT", &loc, Some(("application/octet-stream", data)))?;
        let st = resp.status().as_u16();
        if !(200..300).contains(&st) {
            return Err(tf!(
                "Google Drive answered {st} when uploading {name}.",
                st = st,
                name = name
            ));
        }
        let v: Value = resp.body_mut().read_json().map_err(|e| e.to_string())?;
        if let (Some(id), Some(m)) = (v["id"].as_str(), self.listing.borrow_mut().get_mut(parent)) {
            m.insert(
                name.to_string(),
                (
                    id.to_string(),
                    v["version"].as_str().unwrap_or("").to_string(),
                ),
            );
        }
        Ok(v)
    }
}

impl Remote for DriveRemote {
    fn get_named_root(&self, name: &str, known: Option<&str>) -> Result<Got, String> {
        match self.drive_find_live(name, &self.folder)? {
            None => Ok(Got::Missing),
            Some((_, v)) if known == Some(v.as_str()) => Ok(Got::Same),
            Some((id, v)) => {
                let mut resp = self.gd("GET", &format!("{API}/files/{id}?alt=media"), None)?;
                if resp.status().as_u16() != 200 {
                    return Err(tf!(
                        "Google Drive answered {status} when reading the notes.",
                        status = resp.status()
                    ));
                }
                let b = resp
                    .body_mut()
                    .with_config()
                    .limit(1 << 31)
                    .read_to_vec()
                    .map_err(|e| tf!("The download of the notes broke off: {e}", e = e))?;
                Ok(Got::Data(b, v))
            }
        }
    }

    fn put_library(&self, bytes: &[u8], expect: Option<&str>) -> Result<Put, String> {
        let folder = &self.folder;
        let now = self.drive_find_live(LIBRARY_FILE, folder)?;
        if now.as_ref().map(|(_, v)| v.as_str()) != expect {
            return Ok(Put::Changed);
        }
        let meta = self.drive_upload(
            now.as_ref().map(|(id, _)| id.as_str()),
            LIBRARY_FILE,
            folder,
            bytes.to_vec(),
        )?;
        Ok(Put::Done(
            meta["version"].as_str().unwrap_or("").to_string(),
        ))
    }

    fn get_page(&self, id: u64) -> Result<Option<Vec<u8>>, String> {
        let name = format!("{id}.json");
        let Some((fid, _)) = self.drive_find_cached(&name, &self.pages)? else {
            return Ok(None);
        };
        let mut resp = self.gd("GET", &format!("{API}/files/{fid}?alt=media"), None)?;
        if resp.status().as_u16() != 200 {
            return Err(tf!(
                "Google Drive answered {status} when reading the notes.",
                status = resp.status()
            ));
        }
        let b = resp
            .body_mut()
            .with_config()
            .limit(1 << 28)
            .read_to_vec()
            .map_err(|e| tf!("The download of the notes broke off: {e}", e = e))?;
        Ok(Some(b))
    }

    fn put_page(&self, id: u64, bytes: &[u8]) -> Result<(), String> {
        let name = format!("{id}.json");
        let existing = self.drive_find_cached(&name, &self.pages)?;
        self.drive_upload(
            existing.as_ref().map(|(fid, _)| fid.as_str()),
            &name,
            &self.pages,
            bytes.to_vec(),
        )
        .map(|_| ())
    }

    fn delete_page(&self, id: u64) -> Result<(), String> {
        let name = format!("{id}.json");
        self.drive_delete_cached(&name, &self.pages)
    }

    fn put_file(&self, name: &str, from: &Path) -> Result<(), String> {
        if self.drive_find_cached(name, &self.files)?.is_some() {
            return Ok(());
        }
        let data = std::fs::read(from)
            .map_err(|e| tf!("Couldn't read {name}: {e}", name = name, e = e))?;
        self.drive_upload(None, name, &self.files, data).map(|_| ())
    }

    fn remove_file(&self, name: &str) -> Result<(), String> {
        self.drive_delete_cached(name, &self.files)
    }

    fn download_file(&self, name: &str, tmp: &Path) -> Result<bool, String> {
        let Some((id, _)) = self.drive_find_cached(name, &self.files)? else {
            return Ok(false);
        };
        let resp = self.gd("GET", &format!("{API}/files/{id}?alt=media"), None)?;
        if resp.status().as_u16() != 200 {
            return Err(tf!(
                "Google Drive answered {status} when downloading {name}.",
                status = resp.status(),
                name = name
            ));
        }
        let mut f = std::fs::File::create(tmp).map_err(|e| e.to_string())?;
        std::io::copy(&mut resp.into_body().into_reader().take(1 << 33), &mut f)
            .map(|_| true)
            .map_err(|e| tf!("The download of {name} broke off: {e}", name = name, e = e))
    }
}
