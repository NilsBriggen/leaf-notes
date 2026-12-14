//! Google sign-in (OAuth with a loopback redirect) and access tokens for Drive.
use super::remote::{agent, offline_hint};
use super::url::{dec, enc};
use crate::tf;
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::time::Duration;

const GOOGLE_ID: &str = "304608478286-2n9iukrh6bg19fa0r7v21fhk3ru3kqm4.apps.googleusercontent.com";
const GOOGLE_SECRET: &str = match option_env!("LEAFNOTES_GOOGLE_SECRET") {
    Some(s) => s,
    None => "",
};
const SCOPE: &str = "https://www.googleapis.com/auth/drive.file openid email";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

pub fn google_ready() -> bool {
    !GOOGLE_SECRET.is_empty()
}

/// A short-lived access token from the saved sign-in.
pub(super) fn google_access(agent: &ureq::Agent, refresh: &str) -> Result<String, String> {
    let mut resp = agent
        .post(TOKEN_URL)
        .send_form([
            ("client_id", GOOGLE_ID),
            ("client_secret", GOOGLE_SECRET),
            ("refresh_token", refresh),
            ("grant_type", "refresh_token"),
        ])
        .map_err(|e| tf!("Couldn't reach Google: {e}", e = e))?;
    let v: Value = resp
        .body_mut()
        .read_json()
        .map_err(|e| tf!("Google sent an unexpected answer: {e}", e = e))?;
    match v["access_token"].as_str() {
        Some(t) => Ok(t.to_string()),
        None if v["error"] == "invalid_grant" => Err(crate::tr(
            "Your Google sign-in expired or was removed — sign in again in Settings ▸ Sync.",
        )
        .into()),
        None => Err(tf!(
            "Google refused the sign-in: {x}",
            x = v["error_description"]
                .as_str()
                .or(v["error"].as_str())
                .unwrap_or("unknown error")
        )),
    }
}

pub struct SignIn {
    listener: std::net::TcpListener,
    verifier: String,
    state: String,
    redirect: String,
    paste: std::sync::mpsc::Receiver<String>,
}

/// Start signing in: returns the address to open in the browser, and where a pasted address goes.
pub fn google_start() -> Result<(String, SignIn, std::sync::mpsc::Sender<String>), String> {
    use base64::Engine;
    use sha2::Digest;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|e| tf!("Couldn't start the sign-in: {e}", e = e))?;
    let redirect = format!(
        "http://127.0.0.1:{}",
        listener.local_addr().map_err(|e| e.to_string())?.port()
    );
    let rand = |n: usize| -> Result<String, String> {
        let mut b = vec![0u8; n];
        getrandom::fill(&mut b).map_err(|e| e.to_string())?;
        Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b))
    };
    let (verifier, state) = (rand(48)?, rand(16)?);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(verifier.as_bytes()));
    let url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={state}&access_type=offline&prompt=consent",
        enc(GOOGLE_ID),
        enc(&redirect),
        enc(SCOPE)
    );
    let (tx, paste) = std::sync::mpsc::channel();
    Ok((
        url,
        SignIn {
            listener,
            verifier,
            state,
            redirect,
            paste,
        },
        tx,
    ))
}

/// The code in an address Google sent back: Some(code) for this sign-in, None when it belongs to
/// another (a stray request, an old tab), an error when Google said no.
pub(super) fn redirect_code(address: &str, state: &str) -> Result<Option<String>, String> {
    let q: HashMap<String, String> = address
        .split_once('?')
        .map(|(_, q)| q)
        .unwrap_or("")
        .split(['&', '#'])
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_string(), dec(v)))
        .collect();
    if q.get("state").map(String::as_str) != Some(state) {
        return Ok(None);
    }
    match q.get("code") {
        Some(c) => Ok(Some(c.clone())),
        None => Err(
            if q.get("error").map(String::as_str) == Some("access_denied") {
                crate::tr("Sign-in was cancelled.").into()
            } else {
                crate::tr("Google didn't sign you in — try again.").into()
            },
        ),
    }
}

/// Read an HTTP request header block completely (looping until `\r\n\r\n` or limit),
/// avoiding truncation on fragmented loopback reads.
fn read_http_request(conn: &mut std::net::TcpStream) -> String {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    while buf.len() < 16_384 {
        match conn.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// Wait (up to 5 minutes) for the browser to come back, then trade the code for a lasting sign-in: (refresh token, email).
pub fn google_finish(s: SignIn) -> Result<(String, String), String> {
    use std::io::Write;
    let deadline = std::time::Instant::now() + Duration::from_secs(300);
    s.listener
        .set_nonblocking(true)
        .map_err(|e| e.to_string())?;
    let code = loop {
        if std::time::Instant::now() > deadline {
            return Err(crate::tr("Sign-in timed out — try again.").into());
        }
        let (mut conn, _) = match s.listener.accept() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                match s.paste.try_recv() {
                    Ok(address) => match redirect_code(address.trim(), &s.state)? {
                        Some(c) => break c,
                        None => {
                            return Err(crate::tr(
                                "That address is from another sign-in — sign in again.",
                            )
                            .into())
                        }
                    },
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        return Err(crate::tr("Sign-in was cancelled.").into())
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        let _ = conn.set_nonblocking(false);
        let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
        let req = read_http_request(&mut conn);
        let path = req.split_whitespace().nth(1).unwrap_or("");
        if !path.contains('?') {
            let _ = conn.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            continue;
        }
        let found = redirect_code(path, &s.state);
        let ok = matches!(found, Ok(Some(_)));
        let msg = if ok {
            "Signed in. You can close this tab and go back to Leaf Notes."
        } else {
            "Sign-in didn't finish. Go back to Leaf Notes and try again."
        };
        let page = format!(
            "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Leaf Notes</title><body style=\"font:18px sans-serif;margin:15vh auto;max-width:30em;text-align:center\"><h2>Leaf Notes</h2><p>{msg}</p>"
        );
        let _ = conn.write_all(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                page.len()
            )
            .as_bytes(),
        );
        if let Some(c) = found? {
            break c;
        }
    };
    let until = std::time::Instant::now() + Duration::from_secs(180);
    let ag = agent(false);
    let mut resp = loop {
        match ag.post(TOKEN_URL).send_form([
            ("client_id", GOOGLE_ID),
            ("client_secret", GOOGLE_SECRET),
            ("code", code.as_str()),
            ("code_verifier", s.verifier.as_str()),
            ("redirect_uri", s.redirect.as_str()),
            ("grant_type", "authorization_code"),
        ]) {
            Ok(r) => break r,
            Err(e) if std::time::Instant::now() >= until => {
                return Err(tf!("Couldn't reach Google: {e}", e = e) + offline_hint(&e));
            }
            Err(_) => {
                if matches!(
                    s.paste.try_recv(),
                    Err(std::sync::mpsc::TryRecvError::Disconnected)
                ) {
                    return Err(crate::tr("Sign-in was cancelled.").into());
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    };
    let v: Value = resp
        .body_mut()
        .read_json()
        .map_err(|e| tf!("Google sent an unexpected answer: {e}", e = e))?;
    let Some(refresh) = v["refresh_token"].as_str() else {
        return Err(tf!(
            "Google didn't sign you in: {x}",
            x = v["error_description"]
                .as_str()
                .or(v["error"].as_str())
                .unwrap_or("no lasting sign-in was given")
        ));
    };
    // Verify identity via Google's userinfo endpoint using the fresh access token (fallback to id_token email).
    let email = v["access_token"]
        .as_str()
        .and_then(|at| google_verified_email(&ag, at))
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| id_email(v["id_token"].as_str().unwrap_or("")));
    Ok((refresh.to_string(), email))
}

fn google_verified_email(agent: &ureq::Agent, access_token: &str) -> Option<String> {
    let req = ureq::http::Request::builder()
        .method("GET")
        .uri("https://openidconnect.googleapis.com/v1/userinfo")
        .header("authorization", format!("Bearer {access_token}"))
        .body(())
        .ok()?;
    let mut resp = agent.run(req).ok()?;
    if resp.status().as_u16() != 200 {
        return None;
    }
    let v: Value = resp.body_mut().read_json().ok()?;
    v["email"].as_str().map(String::from)
}

/// Forget the sign-in at Google too (best effort).
pub fn google_revoke(refresh: &str) {
    let _ = agent(true)
        .post("https://oauth2.googleapis.com/revoke")
        .send_form([("token", refresh)]);
}

/// The email inside Google's id token (fallback if userinfo request fails).
pub(super) fn id_email(jwt: &str) -> String {
    use base64::Engine;
    jwt.split('.')
        .nth(1)
        .and_then(|p| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(p.trim_end_matches('='))
                .ok()
        })
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["email"].as_str().map(String::from))
        .unwrap_or_default()
}
