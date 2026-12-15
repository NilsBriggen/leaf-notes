//! A tiny HTTP/1.1 server for tests of the WebDAV and Google Drive remotes: one request per
//! connection (`Connection: close`), a handler that sees every request, and the means to drop a
//! connection without answering (a network that goes away mid-sync).
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub(super) struct Req {
    pub method: String,
    /// The path, without the query.
    pub path: String,
    /// The query string (after `?`), as sent.
    pub query: String,
    /// Lower-case names.
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl Req {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

pub(super) enum Reply {
    Send {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    /// Close the connection without an answer.
    Drop,
}

impl Reply {
    pub fn with(status: u16, headers: Vec<(String, String)>, body: Vec<u8>) -> Self {
        Reply::Send { status, headers, body }
    }

    pub fn status(status: u16) -> Self {
        Reply::Send { status, headers: vec![], body: vec![] }
    }
}

pub(super) struct Server {
    /// `http://127.0.0.1:PORT`
    pub base: String,
    stop: Arc<AtomicBool>,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn read_request(c: &mut TcpStream) -> Option<Req> {
    c.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    let mut buf = vec![];
    let mut chunk = [0u8; 16 << 10];
    let head_end = loop {
        let n = c.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?.to_string(), first.next()?.to_string());
    let headers: HashMap<String, String> =
        lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        let n = c.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    let (path, query) = target.split_once('?').map_or((target.clone(), String::new()), |(p, q)| (p.to_string(), q.to_string()));
    Some(Req { method, path, query, headers, body })
}

fn answer(c: &mut TcpStream, status: u16, headers: &[(String, String)], body: &[u8]) {
    let mut head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (k, v) in headers {
        head += &format!("{k}: {v}\r\n");
    }
    head += "\r\n";
    let _ = c.write_all(head.as_bytes());
    let _ = c.write_all(body);
    let _ = c.flush();
    // half-close and drain, so the client reads the whole answer before the socket goes (Windows resets otherwise)
    let _ = c.shutdown(std::net::Shutdown::Write);
    let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
    let mut drain = [0u8; 256];
    while let Ok(n) = c.read(&mut drain) {
        if n == 0 {
            break;
        }
    }
}

/// Serve on a free local port until the returned `Server` is dropped. The handler also gets the
/// server's base address (for `Location` and `Destination` headers).
// This whole module is test-only (see sync/mod.rs); the marker also tells the raw-thread scan in bg.rs
// that what follows is test code.
#[cfg(test)]
pub(super) fn serve(mut handler: impl FnMut(&Req, &str) -> Reply + Send + 'static) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let stop = Arc::new(AtomicBool::new(false));
    let (stop2, base2) = (stop.clone(), base.clone());
    std::thread::spawn(move || {
        for c in listener.incoming() {
            if stop2.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut c) = c else { continue };
            let Some(req) = read_request(&mut c) else { continue };
            match handler(&req, &base2) {
                Reply::Send { status, headers, body } => answer(&mut c, status, &headers, &body),
                Reply::Drop => {
                    let _ = c.shutdown(std::net::Shutdown::Both);
                }
            }
        }
    });
    Server { base, stop, port }
}
