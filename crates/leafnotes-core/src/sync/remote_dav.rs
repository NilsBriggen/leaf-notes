//! WebDAV remote (Nextcloud…): `LeafNotes/` on the server, Basic auth.
use super::remote::{agent, Got, Put, Remote};
use super::settings::SyncSettings;
use super::url::validate_http_url;
use super::LIBRARY_FILE;
use crate::tf;
use std::io::Read;
use std::path::Path;

pub(super) struct DavRemote {
    agent: ureq::Agent,
    dir: String,
    auth: String,
}

impl DavRemote {
    pub(super) fn connect(s: &SyncSettings, quick: bool) -> Result<Self, String> {
        use base64::Engine;
        let url = s.url.trim().trim_end_matches('/');
        validate_http_url(url, s.allow_lan_http)?;
        let agent = agent(quick);
        let auth = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!(
                "{}:{}",
                s.user.trim(),
                s.password
            ))
        );
        let r = DavRemote {
            agent,
            dir: format!("{url}/LeafNotes/"),
            auth,
        };
        r.mkcol("")?;
        r.mkcol("files/")?;
        r.mkcol("pages/")?;
        Ok(r)
    }

    fn dav(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Vec<u8>>,
    ) -> Result<ureq::http::Response<ureq::Body>, String> {
        let DavRemote { agent, dir, auth } = self;
        let mut b = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{dir}{path}"))
            .header("authorization", auth.as_str());
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let r = match body {
            Some(data) => agent.run(b.body(data).map_err(|e| e.to_string())?),
            None => agent.run(b.body(()).map_err(|e| e.to_string())?),
        };
        let resp = r.map_err(|e| tf!("Couldn't reach the sync server: {e}", e = e))?;
        match resp.status().as_u16() {
            401 | 403 => {
                Err(crate::tr("The sync server refused the user name or password.").into())
            }
            507 => Err(crate::tr("The sync server is full.").into()),
            _ => Ok(resp),
        }
    }

    fn mkcol(&self, path: &str) -> Result<(), String> {
        let s = self.dav("MKCOL", path, &[], None)?.status().as_u16();
        match s {
            200..=299 | 301 | 405 => Ok(()),
            404 | 409 => {
                Err(crate::tr("The server address doesn't point to a folder on the server.").into())
            }
            _ => Err(tf!(
                "The sync server answered {s} when creating its folder.",
                s = s
            )),
        }
    }
}

impl Remote for DavRemote {
    fn get_named_root(&self, name: &str, known: Option<&str>) -> Result<Got, String> {
        let h: Vec<(&str, &str)> = known
            .map(|t| vec![("if-none-match", t)])
            .unwrap_or_default();
        let mut resp = self.dav("GET", name, &h, None)?;
        match resp.status().as_u16() {
            404 => Ok(Got::Missing),
            304 => Ok(Got::Same),
            200 => {
                let tag = resp
                    .headers()
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                let b = resp
                    .body_mut()
                    .with_config()
                    .limit(1 << 31)
                    .read_to_vec()
                    .map_err(|e| tf!("The download of the notes broke off: {e}", e = e))?;
                Ok(Got::Data(b, tag))
            }
            s => Err(tf!(
                "The sync server answered {s} when reading the notes.",
                s = s
            )),
        }
    }

    fn put_library(&self, bytes: &[u8], expect: Option<&str>) -> Result<Put, String> {
        let h: Vec<(&str, &str)> = match expect {
            None => vec![("if-none-match", "*")],
            Some("") => vec![],
            Some(t) => vec![("if-match", t)],
        };
        let resp = self.dav("PUT", LIBRARY_FILE, &h, Some(bytes.to_vec()))?;
        match resp.status().as_u16() {
            200..=299 => Ok(Put::Done(
                resp.headers()
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string(),
            )),
            412 => Ok(Put::Changed),
            s => Err(tf!(
                "The sync server answered {s} when saving the notes.",
                s = s
            )),
        }
    }

    fn get_page(&self, id: u64) -> Result<Option<Vec<u8>>, String> {
        let name = format!("{id}.json");
        let mut resp = self.dav("GET", &format!("pages/{name}"), &[], None)?;
        match resp.status().as_u16() {
            404 => Ok(None),
            200 => {
                let b = resp
                    .body_mut()
                    .with_config()
                    .limit(1 << 28)
                    .read_to_vec()
                    .map_err(|e| tf!("The download of the notes broke off: {e}", e = e))?;
                Ok(Some(b))
            }
            s => Err(tf!(
                "The sync server answered {s} when reading the notes.",
                s = s
            )),
        }
    }

    fn put_page(&self, id: u64, bytes: &[u8]) -> Result<(), String> {
        let name = format!("{id}.json");
        let s = self
            .dav("PUT", &format!("pages/{name}"), &[], Some(bytes.to_vec()))?
            .status()
            .as_u16();
        if (200..300).contains(&s) {
            Ok(())
        } else {
            Err(tf!(
                "The sync server answered {s} when saving the notes.",
                s = s
            ))
        }
    }

    fn delete_page(&self, id: u64) -> Result<(), String> {
        let name = format!("{id}.json");
        let _ = self.dav("DELETE", &format!("pages/{name}"), &[], None);
        Ok(())
    }

    fn put_file(&self, name: &str, from: &Path) -> Result<(), String> {
        let data = std::fs::read(from)
            .map_err(|e| tf!("Couldn't read {name}: {e}", name = name, e = e))?;
        let s = self
            .dav("PUT", &format!("files/{name}"), &[], Some(data))?
            .status()
            .as_u16();
        if (200..300).contains(&s) {
            Ok(())
        } else {
            Err(tf!(
                "The sync server answered {s} when uploading {name}.",
                s = s,
                name = name
            ))
        }
    }

    fn remove_file(&self, name: &str) -> Result<(), String> {
        let _ = self.dav("DELETE", &format!("files/{name}"), &[], None);
        Ok(())
    }

    fn download_file(&self, name: &str, tmp: &Path) -> Result<bool, String> {
        let resp = self.dav("GET", &format!("files/{name}"), &[], None)?;
        match resp.status().as_u16() {
            404 => Ok(false),
            200 => {
                let mut f = std::fs::File::create(tmp).map_err(|e| e.to_string())?;
                std::io::copy(&mut resp.into_body().into_reader().take(1 << 33), &mut f)
                    .map(|_| true)
                    .map_err(|e| tf!("The download of {name} broke off: {e}", name = name, e = e))
            }
            s => Err(tf!(
                "The sync server answered {s} when downloading {name}.",
                s = s,
                name = name
            )),
        }
    }
}
