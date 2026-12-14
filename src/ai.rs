//! Bring-your-own-key AI: OpenAI-compatible endpoints (OpenAI, OpenRouter, Ollama, LM Studio, Groq,
//! Mistral …) and Anthropic's Messages API. Supports SSE streaming, structured multi-turn history,
//! cooperative cancellation, and chunked speech-to-text transcription with progress.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Debug)]
pub enum Provider {
    OpenAiCompatible,
    Anthropic,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct AiSettings {
    pub provider: Provider,
    pub base_url: String,
    /// Key saved before keys were tied to a server (the old single `api_key` slot). Only read from
    /// old files; `migrate_legacy_key` moves it into `keys`. Never sent anywhere.
    #[serde(rename = "api_key", default)]
    pub legacy_key: String,
    /// One key per server (`host[:port]`, see `key_host`). A key is only ever sent to the server it
    /// was saved for, so switching to another service can never leak the previous service's key.
    #[serde(default)]
    pub keys: BTreeMap<String, String>,
    pub model: String,
    /// Speech-to-text model for recording transcripts (OpenAI-compatible services).
    #[serde(default = "whisper")]
    pub transcribe_model: String,
    /// Explicit opt-in to allow unencrypted `http://` on a non-loopback private LAN / `.local` host.
    #[serde(default)]
    pub allow_lan_http: bool,
}

fn whisper() -> String {
    "whisper-1".into()
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            provider: Provider::Anthropic,
            base_url: "https://api.anthropic.com".into(),
            legacy_key: String::new(),
            keys: BTreeMap::new(),
            model: "claude-sonnet-5-5".into(),
            transcribe_model: whisper(),
            allow_lan_http: false,
        }
    }
}

impl AiSettings {
    pub fn ready(&self) -> bool {
        !self.model.trim().is_empty()
            && (!self.key_for_url(&self.base_url).is_empty() || self.local())
    }

    /// The key saved for the server `url` points at, trimmed; empty when there is none. This is the
    /// only way a key is chosen for a request, and it looks the key up by the host of the URL that
    /// is actually requested, so a key can't be sent anywhere but where it was saved for.
    pub fn key_for_url(&self, url: &str) -> &str {
        key_host(url)
            .and_then(|h| self.keys.get(&h))
            .map_or("", |k| k.trim())
    }

    /// Save (or, when empty, clear) the key for `host`.
    pub fn set_key(&mut self, host: &str, key: String) {
        self.keys.insert(host.to_string(), key);
    }

    /// Fill the keys from the keyring (or the file where there is none) and move a key left in the old
    /// single slot over to the server it was used with. Run once at startup.
    pub fn load_keys(&mut self) {
        crate::keys::load("ai-key", &mut self.legacy_key);
        for (host, key) in self.keys.iter_mut() {
            crate::keys::load(&keyring_name(host), key);
        }
        self.migrate_legacy_key();
    }

    /// Put every key into the keyring and leave in `self` what the settings file should hold: the
    /// list of servers that have a key (with empty values), or the key itself where there's no keyring.
    pub fn seal_keys(&mut self) {
        let mut kept = BTreeMap::new();
        for (host, key) in &self.keys {
            let name = keyring_name(host);
            let stored = crate::keys::store(&name, key);
            // Drop a server from the list only once its key is known to be gone from the keyring.
            if !key.is_empty() || !stored.is_empty() || crate::keys::unresolved(&name) {
                kept.insert(host.clone(), stored);
            }
        }
        self.keys = kept;
        // The old slot: cleared (deleting the old keyring entry) once its key has moved to `keys`.
        self.legacy_key = crate::keys::store("ai-key", &self.legacy_key);
    }

    /// Move a key from the old single slot to a server. Keys with an unmistakable vendor prefix go to
    /// that vendor, whatever the address is now: the old slot was sent to whatever server was set, so a
    /// user who pasted an Anthropic key and then clicked "Groq" has an Anthropic key sitting on Groq's
    /// address, and binding it there would keep sending it. Any other key goes to the server currently set.
    pub fn migrate_legacy_key(&mut self) {
        let key = self.legacy_key.trim().to_string();
        if key.is_empty() {
            return;
        }
        let Some(host) = vendor_host_for_key(&key)
            .map(String::from)
            .or_else(|| key_host(&self.base_url))
        else {
            return;
        };
        if self.keys.get(&host).is_none_or(|k| k.trim().is_empty()) {
            self.keys.insert(host, key);
        }
        self.legacy_key.clear();
    }

    /// A server on this computer or the home network (Ollama, LM Studio …): no key needed, and more patience.
    pub fn local(&self) -> bool {
        let u = self.base_url.trim();
        u.strip_prefix("http://")
            .or_else(|| u.strip_prefix("https://"))
            .is_some_and(|r| {
                crate::sync::is_loopback_host(r) || crate::sync::is_private_lan_host(r)
            })
    }
}

/// Keyring entry name of the key for `host`.
fn keyring_name(host: &str) -> String {
    format!("ai-key:{host}")
}

/// The vendor a key belongs to, going by its prefix. Only prefixes that no other service uses; the
/// generic `sk-` is left out on purpose because many services issue keys like that.
fn vendor_host_for_key(key: &str) -> Option<&'static str> {
    [
        ("sk-ant-", "api.anthropic.com"),
        ("sk-or-", "openrouter.ai"),
        ("gsk_", "api.groq.com"),
    ]
    .into_iter()
    .find(|(prefix, _)| key.starts_with(prefix))
    .map(|(_, host)| host)
}

/// The server a key belongs to: `host` or `host:port` of an http(s) URL, lower-cased. `None` for
/// anything that isn't a plain address (no scheme, embedded `user@`, backslashes, spaces …), so such
/// an address never gets a key.
pub fn key_host(url: &str) -> Option<String> {
    let u = url.trim();
    let rest = u
        .strip_prefix("https://")
        .or_else(|| u.strip_prefix("http://"))?;
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    if auth.is_empty()
        || auth
            .chars()
            .any(|c| c == '@' || c == '\\' || c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Some(auth.to_ascii_lowercase())
}

/// Rich AI error carrying HTTP status code (when available) so callers only fall back from vision
/// on actual HTTP 400 / 415 / 422 payload rejections, never on 401 / 429 / 5xx / network errors.
#[derive(Debug, Clone)]
pub struct AiError {
    pub status: Option<u16>,
    pub message: String,
}

impl AiError {
    pub fn is_vision_rejected(&self) -> bool {
        matches!(self.status, Some(400 | 415 | 422))
    }
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Normalize Anthropic base URL so both `https://api.anthropic.com` and `https://api.anthropic.com/v1` work.
fn anthropic_messages_url(base: &str) -> String {
    let b = base.trim().trim_end_matches('/');
    let b = b.strip_suffix("/v1").unwrap_or(b);
    format!("{b}/v1/messages")
}

/// Normalize OpenAI-compatible base URL: if no path component follows the host (e.g. `http://localhost:11434`),
/// insert `/v1`; otherwise append `suffix` directly (preserving `/openai/v1`, `/api/v1`, etc.).
fn openai_endpoint_url(base: &str, suffix: &str) -> String {
    let b = base.trim().trim_end_matches('/');
    let rest = b
        .strip_prefix("https://")
        .or_else(|| b.strip_prefix("http://"))
        .unwrap_or(b);
    if !rest.contains('/') {
        format!("{b}/v1{suffix}")
    } else {
        format!("{b}{suffix}")
    }
}

fn status_error(status: u16, model: &str, body_text: &str) -> AiError {
    let msg = serde_json::from_str::<Value>(body_text)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.pointer("/message"))
                .and_then(Value::as_str)
                .map(String::from)
        })
        .unwrap_or_default();
    let hint = match status {
        401 | 403 => crate::tr("The AI service refused the key. Check it in Settings ▸ AI.").to_string(),
        404 => crate::tf!(
            "The AI service doesn't know the model “{model}”, or the address is wrong. Check Settings ▸ AI.",
            model = model
        ),
        429 => crate::tr("The AI service says there were too many requests, or the account has no credit left. Try again later.").to_string(),
        _ => crate::tf!("The AI service answered with an error ({status}).", status = status),
    };
    let message = if msg.is_empty() {
        hint
    } else {
        format!("{hint} ({msg})")
    };
    AiError {
        status: Some(status),
        message,
    }
}

fn build_messages_body(
    s: &AiSettings,
    system: &str,
    turns: &[(bool, String)],
    png: Option<&[u8]>,
    stream: bool,
) -> (String, Value) {
    use base64::Engine;
    let img = png.map(|b| base64::engine::general_purpose::STANDARD.encode(b));
    let last_user = turns.iter().rposition(|(is_ai, _)| !*is_ai);
    match s.provider {
        Provider::Anthropic => {
            let mut msgs = Vec::with_capacity(turns.len());
            for (idx, (is_ai, text)) in turns.iter().enumerate() {
                let role = if *is_ai { "assistant" } else { "user" };
                if Some(idx) == last_user {
                    if let Some(i) = &img {
                        msgs.push(json!({
                            "role": role,
                            "content": [
                                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": i}},
                                {"type": "text", "text": text}
                            ]
                        }));
                        continue;
                    }
                }
                msgs.push(json!({ "role": role, "content": text }));
            }
            let mut body = json!({
                "model": s.model.trim(),
                "max_tokens": 8192,
                "system": system,
                "messages": msgs
            });
            if stream {
                body["stream"] = json!(true);
            }
            (anthropic_messages_url(&s.base_url), body)
        }
        Provider::OpenAiCompatible => {
            let mut msgs = Vec::with_capacity(turns.len() + 1);
            if !system.is_empty() {
                msgs.push(json!({ "role": "system", "content": system }));
            }
            for (idx, (is_ai, text)) in turns.iter().enumerate() {
                let role = if *is_ai { "assistant" } else { "user" };
                if Some(idx) == last_user {
                    if let Some(i) = &img {
                        msgs.push(json!({
                            "role": role,
                            "content": [
                                {"type": "text", "text": text},
                                {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{i}")}}
                            ]
                        }));
                        continue;
                    }
                }
                msgs.push(json!({ "role": role, "content": text }));
            }
            let mut body = json!({
                "model": s.model.trim(),
                "messages": msgs
            });
            if stream {
                body["stream"] = json!(true);
            }
            (openai_endpoint_url(&s.base_url, "/chat/completions"), body)
        }
    }
}

fn attach_auth<T>(
    mut req: ureq::RequestBuilder<T>,
    s: &AiSettings,
    url: &str,
) -> ureq::RequestBuilder<T> {
    let key = s.key_for_url(url);
    match s.provider {
        Provider::Anthropic => {
            if !key.is_empty() {
                req = req.header("x-api-key", key);
            }
            req.header("anthropic-version", "2023-06-01")
        }
        Provider::OpenAiCompatible => {
            if !key.is_empty() {
                req = req.header("authorization", format!("Bearer {key}"));
            }
            req
        }
    }
}

/// Extract text and truncation flag from a non-streaming JSON reply.
fn parse_complete_json(provider: Provider, v: &Value) -> Result<String, AiError> {
    let (text, cut) = match provider {
        Provider::Anthropic => (
            v["content"].as_array().map(|a| {
                a.iter()
                    .filter_map(|c| c["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("")
            }),
            v["stop_reason"] == "max_tokens",
        ),
        Provider::OpenAiCompatible => (
            v.pointer("/choices/0/message/content")
                .and_then(Value::as_str)
                .map(String::from),
            v.pointer("/choices/0/finish_reason")
                .and_then(Value::as_str)
                == Some("length"),
        ),
    };
    let text = text.filter(|t| !t.is_empty()).ok_or_else(|| AiError {
        status: None,
        message: crate::tr("The AI returned no text.").to_string(),
    })?;
    Ok(if cut {
        format!(
            "{text}\n\n_{}_",
            crate::tr("(The answer was cut off here. Ask it to continue.)")
        )
    } else {
        text
    })
}

/// Stream a multi-turn chat request using SSE (`stream: true`) for both Anthropic and OpenAI-compatible
/// endpoints. Falls back cleanly if the server replies with non-streaming JSON. Checks `cancel` throughout.
pub fn stream_chat(
    s: &AiSettings,
    system: &str,
    turns: &[(bool, String)],
    png: Option<&[u8]>,
    cancel: &AtomicBool,
    mut on_delta: impl FnMut(&str),
) -> Result<String, AiError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AiError {
            status: None,
            message: crate::tr("Stopped.").to_string(),
        });
    }
    if let Err(e) = crate::sync::validate_http_url(&s.base_url, s.allow_lan_http) {
        return Err(AiError {
            status: None,
            message: e,
        });
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(if s.local() { 300 } else { 120 })))
        .timeout_recv_body(Some(Duration::from_secs(if s.local() { 300 } else { 120 })))
        .build()
        .into();
    let (url, body) = build_messages_body(s, system, turns, png, true);
    let req = attach_auth(
        agent
            .post(&url)
            .header("content-type", "application/json")
            .header("accept", "text/event-stream, application/json"),
        s,
        &url,
    );
    let mut resp = req.send_json(&body).map_err(|e| AiError {
        status: None,
        message: crate::tf!(
            "Couldn't reach the AI service at {url}. Is it running, and is this device online? ({e})",
            url = url,
            e = e
        ),
    })?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let raw = resp.body_mut().read_to_string().unwrap_or_default();
        return Err(status_error(status, &s.model, &raw));
    }
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !ct.contains("text/event-stream") {
        let v: Value = resp.body_mut().read_json().map_err(|e| AiError {
            status: Some(status),
            message: crate::tf!(
                "The AI service sent an answer that couldn't be read ({status}: {e}).",
                status = status,
                e = e
            ),
        })?;
        let text = parse_complete_json(s.provider, &v)?;
        on_delta(&text);
        return Ok(text);
    }

    let mut reader = BufReader::new(resp.into_body().into_reader());
    let mut line = String::new();
    let mut full = String::new();
    let mut cut = false;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiError {
                status: None,
                message: crate::tr("Stopped.").to_string(),
            });
        }
        line.clear();
        let n = reader.read_line(&mut line).map_err(|e| AiError {
            status: None,
            message: crate::tf!("The AI stream was interrupted: {e}", e = e),
        })?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') {
            continue;
        }
        let Some(data) = trimmed.strip_prefix("data:").map(str::trim) else {
            continue;
        };
        if data == "[DONE]" {
            break;
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        match s.provider {
            Provider::Anthropic => match v["type"].as_str().unwrap_or("") {
                "content_block_delta" => {
                    if let Some(t) = v.pointer("/delta/text").and_then(Value::as_str) {
                        if !t.is_empty() {
                            full.push_str(t);
                            on_delta(t);
                        }
                    }
                }
                "message_delta" => {
                    if v.pointer("/delta/stop_reason").and_then(Value::as_str) == Some("max_tokens")
                    {
                        cut = true;
                    }
                }
                "message_stop" => break,
                "error" => {
                    let msg = v
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("stream error");
                    return Err(AiError {
                        status: None,
                        message: msg.to_string(),
                    });
                }
                _ => {}
            },
            Provider::OpenAiCompatible => {
                if let Some(err) = v.pointer("/error/message").and_then(Value::as_str) {
                    return Err(AiError {
                        status: None,
                        message: err.to_string(),
                    });
                }
                if let Some(t) = v
                    .pointer("/choices/0/delta/content")
                    .and_then(Value::as_str)
                {
                    if !t.is_empty() {
                        full.push_str(t);
                        on_delta(t);
                    }
                }
                if v.pointer("/choices/0/finish_reason")
                    .and_then(Value::as_str)
                    == Some("length")
                {
                    cut = true;
                }
            }
        }
    }
    if full.is_empty() {
        return Err(AiError {
            status: None,
            message: crate::tr("The AI returned no text.").to_string(),
        });
    }
    if cut {
        let note = format!(
            "\n\n_{}_",
            crate::tr("(The answer was cut off here. Ask it to continue.)")
        );
        on_delta(&note);
        full.push_str(&note);
    }
    Ok(full)
}

/// Send one user turn (optional PNG image) and return the reply text (non-streaming).
pub fn ask(
    s: &AiSettings,
    system: &str,
    prompt: &str,
    png: Option<&[u8]>,
    cancel: &AtomicBool,
) -> Result<String, AiError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AiError {
            status: None,
            message: crate::tr("Stopped.").to_string(),
        });
    }
    if let Err(e) = crate::sync::validate_http_url(&s.base_url, s.allow_lan_http) {
        return Err(AiError {
            status: None,
            message: e,
        });
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(Duration::from_secs(if s.local() { 300 } else { 120 })))
        .build()
        .into();
    let turns = [(false, prompt.to_string())];
    let (url, body) = build_messages_body(s, system, &turns, png, false);
    let req = attach_auth(
        agent.post(&url).header("content-type", "application/json"),
        s,
        &url,
    );
    let mut resp = req.send_json(&body).map_err(|e| AiError {
        status: None,
        message: crate::tf!(
            "Couldn't reach the AI service at {url}. Is it running, and is this device online? ({e})",
            url = url,
            e = e
        ),
    })?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let raw = resp.body_mut().read_to_string().unwrap_or_default();
        return Err(status_error(status, &s.model, &raw));
    }
    let v: Value = resp.body_mut().read_json().map_err(|e| AiError {
        status: Some(status),
        message: crate::tf!(
            "The AI service sent an answer that couldn't be read ({status}: {e}).",
            status = status,
            e = e
        ),
    })?;
    parse_complete_json(s.provider, &v)
}

/// One model a service offers, as listed by `GET /models`.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ModelInfo {
    /// The exact id to put into `AiSettings::model`.
    pub id: String,
    /// A friendlier name when the service gives one (Anthropic `display_name`, OpenRouter `name`).
    pub name: Option<String>,
    /// What the model accepts as input (`"text"`, `"image"`, …) where the service says so; empty = unknown.
    pub input_modalities: Vec<String>,
}

impl ModelInfo {
    /// Whether the model reads images: `None` when the service doesn't say.
    pub fn vision(&self) -> Option<bool> {
        if self.input_modalities.is_empty() {
            None
        } else {
            Some(self.input_modalities.iter().any(|m| m == "image"))
        }
    }
}

/// How long the whole model lookup (all pages) may take.
const LIST_MODELS_TIMEOUT: Duration = Duration::from_secs(15);
/// Anthropic's largest page size, and a cap on pages so a misbehaving server can't loop us forever.
const ANTHROPIC_PAGE_SIZE: &str = "1000";
const MAX_MODEL_PAGES: usize = 20;

/// Anthropic's model list lives next to `/v1/messages`; `https://api.anthropic.com` and `…/v1` both work.
fn anthropic_models_url(base: &str) -> String {
    let b = base.trim().trim_end_matches('/');
    let b = b.strip_suffix("/v1").unwrap_or(b);
    format!("{b}/v1/models")
}

/// Pull the models out of one reply. Understands the OpenAI shape (`{"data":[{"id"}]}`, also Anthropic's and
/// OpenRouter's) and Ollama's own (`{"models":[{"name"}]}`). `None` when the reply has neither.
fn parse_models(v: &Value) -> Option<Vec<ModelInfo>> {
    let text = |x: &Value| {
        x.as_str()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from)
    };
    if let Some(items) = v["data"].as_array() {
        let out = items
            .iter()
            .filter_map(|m| {
                let id = text(&m["id"])?;
                let mut input_modalities: Vec<String> = m
                    .pointer("/architecture/input_modalities")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(text).collect())
                    .unwrap_or_default();
                if input_modalities.is_empty() {
                    // Anthropic: {"capabilities": {"image_input": {"supported": true}}}
                    if let Some(img) = m
                        .pointer("/capabilities/image_input/supported")
                        .and_then(Value::as_bool)
                    {
                        input_modalities.push("text".into());
                        if img {
                            input_modalities.push("image".into());
                        }
                    }
                }
                Some(ModelInfo {
                    id,
                    name: text(&m["display_name"]).or_else(|| text(&m["name"])),
                    input_modalities,
                })
            })
            .collect();
        return Some(out);
    }
    let items = v["models"].as_array()?;
    Some(
        items
            .iter()
            .filter_map(|m| {
                let id = text(&m["name"]).or_else(|| text(&m["model"]))?;
                Some(ModelInfo {
                    id,
                    name: None,
                    input_modalities: vec![],
                })
            })
            .collect(),
    )
}

/// One GET that must finish before `deadline`, parsed as JSON.
fn get_models_json(
    s: &AiSettings,
    url: &str,
    query: &[(&str, &str)],
    deadline: std::time::Instant,
) -> Result<Value, AiError> {
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    if left.is_zero() {
        return Err(AiError {
            status: None,
            message: crate::tf!("Couldn't reach the AI service at {url}. Is it running, and is this device online? ({e})", url = url, e = "timeout"),
        });
    }
    // No redirects: ureq would forward the key header to wherever a 3xx points. The key is the one saved
    // for the host of `url`, nobody else's.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(left))
        .build()
        .into();
    let mut req = attach_auth(agent.get(url).header("accept", "application/json"), s, url);
    for (k, v) in query {
        req = req.query(*k, *v);
    }
    let mut resp = req.call().map_err(|e| AiError {
        status: None,
        message: crate::tf!("Couldn't reach the AI service at {url}. Is it running, and is this device online? ({e})", url = url, e = e),
    })?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let raw = resp.body_mut().read_to_string().unwrap_or_default();
        let mut err = status_error(status, &s.model, &raw);
        if status == 404 {
            // status_error talks about "the model"; for a list the address is what's wrong
            err.message = crate::tf!(
                "The AI service has no model list at {url}. Check the address in Settings ▸ AI.",
                url = url
            );
        }
        return Err(err);
    }
    resp.body_mut().read_json().map_err(|e| AiError {
        status: Some(status),
        message: crate::tf!(
            "The AI service sent an answer that couldn't be read ({status}: {e}).",
            status = status,
            e = e
        ),
    })
}

/// The models the service offers, so the user can pick one instead of typing its id.
///
/// OpenAI-compatible services (OpenAI, OpenRouter, Groq, LM Studio, Ollama's `/v1` …): `GET {base}/models`.
/// Ollama's own `{"models":[{"name"}]}` shape is understood too. Anthropic: `GET /v1/models`, followed page by
/// page (`has_more` / `after_id`). Input modalities are kept where the service exposes them (OpenRouter,
/// Anthropic). The whole lookup gives up after 15 seconds.
pub fn list_models(s: &AiSettings) -> Result<Vec<ModelInfo>, AiError> {
    if let Err(e) = crate::sync::validate_http_url(&s.base_url, s.allow_lan_http) {
        return Err(AiError {
            status: None,
            message: e,
        });
    }
    let deadline = std::time::Instant::now() + LIST_MODELS_TIMEOUT;
    let unreadable = |status: u16| AiError {
        status: Some(status),
        message: crate::tf!(
            "The AI service sent an answer that couldn't be read ({status}: {e}).",
            status = status,
            e = "no model list"
        ),
    };
    let mut out: Vec<ModelInfo> = vec![];
    fn push_new(page: Vec<ModelInfo>, out: &mut Vec<ModelInfo>) {
        for m in page {
            if !out.iter().any(|o| o.id == m.id) {
                out.push(m);
            }
        }
    }
    match s.provider {
        Provider::OpenAiCompatible => {
            let v = get_models_json(
                s,
                &openai_endpoint_url(&s.base_url, "/models"),
                &[],
                deadline,
            )?;
            push_new(parse_models(&v).ok_or_else(|| unreadable(200))?, &mut out);
        }
        Provider::Anthropic => {
            let url = anthropic_models_url(&s.base_url);
            let mut after: Option<String> = None;
            for _ in 0..MAX_MODEL_PAGES {
                let mut query = vec![("limit", ANTHROPIC_PAGE_SIZE)];
                if let Some(a) = after.as_deref() {
                    query.push(("after_id", a));
                }
                let v = get_models_json(s, &url, &query, deadline)?;
                let page = parse_models(&v).ok_or_else(|| unreadable(200))?;
                let last = page.last().map(|m| m.id.clone());
                push_new(page, &mut out);
                // a cursor that doesn't move on would loop until the page cap
                let next = v["last_id"]
                    .as_str()
                    .map(String::from)
                    .or(last)
                    .filter(|n| after.as_ref() != Some(n));
                if v["has_more"].as_bool() != Some(true) || next.is_none() {
                    break;
                }
                after = next;
            }
        }
    }
    Ok(out)
}

/// Remove code fences and $ delimiters a model may wrap around its answer.
pub fn clean(reply: &str) -> String {
    let mut t = reply.trim();
    if t.starts_with("```") {
        t = t.trim_start_matches('`');
        t = t.split_once('\n').map(|(_, r)| r).unwrap_or(t);
        t = t.trim_end().trim_end_matches('`');
    }
    t.trim().trim_matches('$').trim().to_string()
}

/// Speech to text with timestamps: `(seconds from the start, text)` per sentence or phrase.
/// Uses the OpenAI-style `/audio/transcriptions` endpoint, ten minutes at a time, with progress & cancel support.
pub fn transcribe(
    s: &AiSettings,
    samples: &[i16],
    rate: u32,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(usize, usize),
) -> Result<Vec<(f32, String)>, String> {
    if s.provider == Provider::Anthropic {
        return Err(crate::tr("Turning speech into text needs an OpenAI-compatible service (OpenAI, Groq or a local Whisper server). Anthropic doesn't offer it.").into());
    }
    crate::sync::validate_http_url(&s.base_url, s.allow_lan_http)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .into();
    let url = openai_endpoint_url(&s.base_url, "/audio/transcriptions");
    let chunk = (rate as usize * 600).max(1);
    let total = samples.len().div_ceil(chunk).max(1);
    let mut out = vec![];
    for (k, part) in samples.chunks(chunk).enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return if out.is_empty() {
                Err(crate::tr("Stopped.").into())
            } else {
                Ok(out)
            };
        }
        on_progress(k, total);
        let offset = (k * chunk) as f32 / rate as f32;
        let boundary = format!("leafnotes{}", crate::model::new_id());
        let field = |name: &str, value: &str| {
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
        };
        let mut body = (field("model", s.transcribe_model.trim())
            + &field("response_format", "verbose_json"))
            .into_bytes();
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"recording.wav\"\r\nContent-Type: audio/wav\r\n\r\n").bytes());
        body.extend(crate::audio::wav_bytes(part, rate));
        body.extend(format!("\r\n--{boundary}--\r\n").bytes());
        let stop = |e: String, out: Vec<(f32, String)>| -> Result<Vec<(f32, String)>, String> {
            if out.is_empty() {
                return Err(e);
            }
            let mut out = out;
            out.push((
                offset,
                crate::tf!(
                    "[The transcript stops here, at {m} min: {e}]",
                    m = format!("{:.0}", offset / 60.0),
                    e = e
                ),
            ));
            Ok(out)
        };
        let mut req = agent.post(&url).header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        );
        let key = s.key_for_url(&url);
        if !key.is_empty() {
            req = req.header("authorization", format!("Bearer {key}"));
        }
        let mut resp = match req.send(&body[..]) {
            Ok(r) => r,
            Err(e) => return stop(format!("Could not reach {url}: {e}"), out),
        };
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            let raw = resp.body_mut().read_to_string().unwrap_or_default();
            let msg = serde_json::from_str::<Value>(&raw)
                .ok()
                .and_then(|v| {
                    v.pointer("/error/message")
                        .and_then(Value::as_str)
                        .map(String::from)
                })
                .unwrap_or_else(|| "transcription failed".into());
            return stop(format!("{status}: {msg}"), out);
        }
        let v: Value = match resp.body_mut().read_json() {
            Ok(v) => v,
            Err(e) => return stop(format!("Bad reply ({status}): {e}"), out),
        };
        match v["segments"].as_array() {
            Some(segs) => {
                for seg in segs {
                    let t = seg["start"].as_f64().unwrap_or(0.0) as f32 + offset;
                    let text = seg["text"].as_str().unwrap_or("").trim().to_string();
                    if !text.is_empty() {
                        out.push((t, text));
                    }
                }
            }
            None => {
                if let Some(text) = v["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    out.push((offset, text.trim().to_string()));
                }
            }
        }
        on_progress(k + 1, total);
    }
    Ok(out)
}

/// Consecutive pieces of a transcript joined into paragraphs of about half a minute.
pub fn paragraphs(segs: &[(f32, String)]) -> Vec<(f32, String)> {
    let mut out: Vec<(f32, String)> = vec![];
    for (t, text) in segs {
        match out.last_mut() {
            Some((start, p)) if t - *start < 30.0 && p.len() < 500 => {
                p.push(' ');
                p.push_str(text);
            }
            _ => out.push((*t, text.clone())),
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Save `key` for the server `s` points at.
    pub(crate) fn with_key(mut s: AiSettings, key: &str) -> AiSettings {
        let host = key_host(&s.base_url).expect("test url has a host");
        s.set_key(&host, key.into());
        s
    }

    #[test]
    fn cleans_fences() {
        assert_eq!(super::clean("```latex\n\\frac{1}{2}\n```"), "\\frac{1}{2}");
        assert_eq!(super::clean("$$x^2$$"), "x^2");
        assert_eq!(super::clean("hello"), "hello");
    }

    #[test]
    fn normalizes_base_urls_and_enforces_http_policy() {
        assert_eq!(
            anthropic_messages_url("https://api.anthropic.com"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            anthropic_messages_url("https://api.anthropic.com/v1/"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            openai_endpoint_url("http://localhost:11434", "/chat/completions"),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            openai_endpoint_url("http://localhost:11434/v1", "/chat/completions"),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            openai_endpoint_url("https://api.groq.com/openai/v1/", "/chat/completions"),
            "https://api.groq.com/openai/v1/chat/completions"
        );
        // Public http:// rejected; private LAN requires opt-in
        let pub_http = AiSettings {
            provider: Provider::OpenAiCompatible,
            base_url: "http://api.openai.com/v1".into(),
            model: "m".into(),
            ..Default::default()
        };
        assert!(ask(&pub_http, "", "hi", None, &AtomicBool::new(false)).is_err());
        let lan_http = AiSettings {
            base_url: "http://192.168.1.50:11434/v1".into(),
            allow_lan_http: false,
            ..pub_http
        };
        assert!(ask(&lan_http, "", "hi", None, &AtomicBool::new(false)).is_err());
    }

    pub(crate) fn read_http_request(c: &mut std::net::TcpStream) -> String {
        let mut req = vec![];
        let mut buf = [0u8; 4096];
        loop {
            let n = c.read(&mut buf).unwrap();
            req.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&req);
            if let Some(h) = text.find("\r\n\r\n") {
                let len: usize = text[..h]
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse().unwrap_or(0))
                    })
                    .unwrap_or(0);
                if req.len() >= h + 4 + len {
                    break;
                }
            }
            if n == 0 {
                break;
            }
        }
        String::from_utf8_lossy(&req).into_owned()
    }

    pub(crate) fn finish_http_response(c: &mut std::net::TcpStream) {
        let _ = c.flush();
        let _ = c.shutdown(std::net::Shutdown::Write);
        let _ = c.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let mut drain = [0u8; 64];
        while let Ok(n) = c.read(&mut drain) {
            if n == 0 {
                break;
            }
        }
    }

    #[test]
    fn streams_sse_for_openai_and_anthropic_and_omits_empty_bearer() {
        // OpenAI SSE mock
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            let req = read_http_request(&mut c);
            let body = concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"world\"}}]}\n\n",
                "data: [DONE]\n\n"
            );
            write!(c, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            finish_http_response(&mut c);
            req
        });
        let s = AiSettings {
            provider: Provider::OpenAiCompatible,
            base_url: format!("http://127.0.0.1:{port}"),
            model: "local".into(),
            ..Default::default()
        };
        let mut chunks = vec![];
        let full = stream_chat(
            &s,
            "sys",
            &[(false, "hi".into())],
            None,
            &AtomicBool::new(false),
            |d| chunks.push(d.to_string()),
        )
        .unwrap();
        let req = server.join().unwrap();
        assert_eq!(full, "Hello world");
        assert_eq!(chunks, vec!["Hello ", "world"]);
        assert!(req.starts_with("POST /v1/chat/completions"), "{req}");
        assert!(
            !req.to_ascii_lowercase().contains("authorization:"),
            "empty key must omit Authorization header"
        );

        // Anthropic SSE mock
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut c);
            let body = concat!(
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"text\":\"Hi \"}}\n\n",
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"text\":\"Claude\"}}\n\n",
                "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
            );
            write!(c, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            finish_http_response(&mut c);
        });
        let s2 = with_key(
            AiSettings {
                provider: Provider::Anthropic,
                base_url: format!("http://127.0.0.1:{port}/v1"),
                model: "claude".into(),
                ..Default::default()
            },
            "test",
        );
        let mut chunks2 = vec![];
        let full2 = stream_chat(
            &s2,
            "sys",
            &[(false, "hi".into())],
            None,
            &AtomicBool::new(false),
            |d| chunks2.push(d.to_string()),
        )
        .unwrap();
        server.join().unwrap();
        assert_eq!(full2, "Hi Claude");
        assert_eq!(chunks2, vec!["Hi ", "Claude"]);
    }

    #[test]
    fn non_json_502_reports_http_status_not_json_error() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut c);
            let body = "<html>502 Bad Gateway</html>";
            write!(c, "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            finish_http_response(&mut c);
        });
        let s = with_key(
            AiSettings {
                provider: Provider::OpenAiCompatible,
                base_url: format!("http://127.0.0.1:{port}/v1"),
                model: "m".into(),
                ..Default::default()
            },
            "k",
        );
        let err = ask(&s, "", "hi", None, &AtomicBool::new(false)).unwrap_err();
        server.join().unwrap();
        assert_eq!(err.status, Some(502));
        assert!(!err.is_vision_rejected());
        assert!(err.message.contains("502"), "{}", err.message);
    }
}

#[cfg(test)]
mod transcribe_tests {
    use super::tests::with_key;
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn transcribes_in_ten_minute_pieces() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut seen = vec![];
            for _ in 0..2 {
                let (mut c, _) = listener.accept().unwrap();
                let mut req = vec![];
                let mut buf = [0u8; 65536];
                loop {
                    let n = c.read(&mut buf).unwrap();
                    req.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&req);
                    if let Some(h) = text.find("\r\n\r\n") {
                        let len: usize = text[..h]
                            .lines()
                            .find_map(|l| {
                                l.to_lowercase()
                                    .strip_prefix("content-length: ")
                                    .map(|v| v.trim().parse().unwrap())
                            })
                            .unwrap_or(0);
                        if req.len() >= h + 4 + len {
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                seen.push(String::from_utf8_lossy(&req).into_owned());
                let body = r#"{"segments":[{"start":1.5,"text":" Hello there."},{"start":4.0,"text":"Second part."}]}"#;
                write!(c, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            seen
        });
        let s = with_key(
            AiSettings {
                provider: Provider::OpenAiCompatible,
                base_url: format!("http://127.0.0.1:{port}/v1"),
                model: "m".into(),
                transcribe_model: "whisper-1".into(),
                allow_lan_http: false,
                legacy_key: String::new(),
                keys: BTreeMap::new(),
            },
            "k",
        );
        let rate = 100;
        let samples = vec![0i16; 60_000 + 10];
        let mut progress = vec![];
        let got = transcribe(&s, &samples, rate, &AtomicBool::new(false), |d, t| {
            progress.push((d, t))
        })
        .unwrap();
        let reqs = server.join().unwrap();
        assert!(
            reqs[0].starts_with("POST /v1/audio/transcriptions")
                && reqs[0].contains("whisper-1")
                && reqs[0].contains("verbose_json")
                && reqs[0].contains("RIFF")
        );
        assert_eq!(got.len(), 4);
        assert_eq!(
            (got[0].0, got[2].0),
            (1.5, 601.5),
            "the second piece starts ten minutes in"
        );
        assert_eq!(
            paragraphs(&got).len(),
            2,
            "pieces within half a minute join into one paragraph"
        );
        assert_eq!(progress.last(), Some(&(2, 2)));
        let anthropic = AiSettings {
            provider: Provider::Anthropic,
            ..s
        };
        assert!(transcribe(
            &anthropic,
            &samples,
            rate,
            &AtomicBool::new(false),
            |_, _| {}
        )
        .is_err());
    }
}

#[cfg(test)]
mod list_models_tests {
    use super::*;
    use std::io::{Read, Write};

    /// A one-connection-per-reply mock server: answers the n-th request with `replies[n]` (status, JSON body)
    /// and returns the raw requests it saw.
    fn serve(replies: Vec<(u16, &'static str)>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut seen = vec![];
            for (status, body) in replies {
                let (mut c, _) = listener.accept().unwrap();
                let mut req = vec![];
                let mut buf = [0u8; 4096];
                while !String::from_utf8_lossy(&req).contains("\r\n\r\n") {
                    let n = c.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    req.extend_from_slice(&buf[..n]);
                }
                seen.push(String::from_utf8_lossy(&req).into_owned());
                write!(c, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                let _ = c.flush();
                let _ = c.shutdown(std::net::Shutdown::Write);
                let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
                while c.read(&mut buf).is_ok_and(|n| n > 0) {}
            }
            seen
        });
        (port, handle)
    }

    fn settings(provider: Provider, port: u16, path: &str, key: &str) -> AiSettings {
        let mut s = AiSettings {
            provider,
            base_url: format!("http://127.0.0.1:{port}{path}"),
            model: "m".into(),
            ..Default::default()
        };
        if !key.is_empty() {
            s.set_key(&format!("127.0.0.1:{port}"), key.into());
        }
        s
    }

    fn header(req: &str, name: &str) -> Option<String> {
        req.lines().find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix(&format!("{name}:"))
                .map(|v| v.trim().to_string())
        })
    }

    #[test]
    fn openai_shape_keeps_ids_and_openrouter_modalities() {
        let body = r#"{"object":"list","data":[
            {"id":"anthropic/claude-sonnet-5.5","name":"Claude Sonnet 5.5","architecture":{"input_modalities":["text","image"]}},
            {"id":"meta/llama-text","architecture":{"input_modalities":["text"]}},
            {"id":"gpt-4o","object":"model"},
            {"id":"gpt-4o"},
            {"object":"model"}]}"#;
        let (port, server) = serve(vec![(200, body)]);
        let got = list_models(&settings(Provider::OpenAiCompatible, port, "", "sk-test")).unwrap();
        let req = &server.join().unwrap()[0];
        // no path in the base URL: /v1 is inserted, like for chat
        assert!(req.starts_with("GET /v1/models "), "{req}");
        assert_eq!(
            header(req, "authorization").as_deref(),
            Some("bearer sk-test")
        );
        let ids: Vec<&str> = got.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            ["anthropic/claude-sonnet-5.5", "meta/llama-text", "gpt-4o"],
            "duplicates and id-less entries are dropped"
        );
        assert_eq!(got[0].name.as_deref(), Some("Claude Sonnet 5.5"));
        assert_eq!(
            (got[0].vision(), got[1].vision(), got[2].vision()),
            (Some(true), Some(false), None)
        );
    }

    #[test]
    fn openai_base_with_path_and_no_key_sends_no_authorization() {
        let (port, server) = serve(vec![(200, r#"{"data":[{"id":"local-model"}]}"#)]);
        let got = list_models(&settings(
            Provider::OpenAiCompatible,
            port,
            "/openai/v1/",
            "",
        ))
        .unwrap();
        let req = &server.join().unwrap()[0];
        assert!(req.starts_with("GET /openai/v1/models "), "{req}");
        assert!(header(req, "authorization").is_none());
        assert_eq!(got.len(), 1);
    }

    #[test]
    fn ollama_shape() {
        let body = r#"{"models":[{"name":"llama3.2-vision:latest","model":"llama3.2-vision:latest","size":1},{"model":"qwen2.5:7b"},{"size":3}]}"#;
        let (port, server) = serve(vec![(200, body)]);
        let got = list_models(&settings(Provider::OpenAiCompatible, port, "/v1", "")).unwrap();
        server.join().unwrap();
        assert_eq!(
            got.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["llama3.2-vision:latest", "qwen2.5:7b"]
        );
        assert!(got.iter().all(|m| m.vision().is_none() && m.name.is_none()));
    }

    #[test]
    fn anthropic_follows_pages_and_reads_capabilities() {
        let page1 = r#"{"data":[{"id":"claude-a","display_name":"Claude A","type":"model","capabilities":{"image_input":{"supported":true}}},
            {"id":"claude-b","display_name":"Claude B","type":"model","capabilities":{"image_input":{"supported":false}}}],
            "has_more":true,"first_id":"claude-a","last_id":"claude-b"}"#;
        let page2 = r#"{"data":[{"id":"claude-c","display_name":"Claude C","type":"model"}],"has_more":false,"first_id":"claude-c","last_id":"claude-c"}"#;
        let (port, server) = serve(vec![(200, page1), (200, page2)]);
        // …/v1 and the bare host both end up at /v1/models
        let got = list_models(&settings(Provider::Anthropic, port, "/v1", "sk-ant")).unwrap();
        let reqs = server.join().unwrap();
        assert!(
            reqs[0].starts_with("GET /v1/models?limit=1000 "),
            "{}",
            reqs[0]
        );
        assert!(
            reqs[1].starts_with("GET /v1/models?limit=1000&after_id=claude-b "),
            "{}",
            reqs[1]
        );
        for r in &reqs {
            assert_eq!(header(r, "x-api-key").as_deref(), Some("sk-ant"));
            assert_eq!(
                header(r, "anthropic-version").as_deref(),
                Some("2023-06-01")
            );
            assert!(header(r, "authorization").is_none());
        }
        assert_eq!(
            got.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["claude-a", "claude-b", "claude-c"]
        );
        assert_eq!(
            (
                got[0].name.as_deref(),
                got[0].vision(),
                got[1].vision(),
                got[2].vision()
            ),
            (Some("Claude A"), Some(true), Some(false), None)
        );
        assert_eq!(
            anthropic_models_url("https://api.anthropic.com/"),
            "https://api.anthropic.com/v1/models"
        );
    }

    #[test]
    fn anthropic_stops_when_the_cursor_does_not_move() {
        let page = r#"{"data":[{"id":"claude-a"}],"has_more":true,"last_id":"claude-a"}"#;
        let (port, server) = serve(vec![(200, page), (200, page)]);
        let got = list_models(&settings(Provider::Anthropic, port, "", "k")).unwrap();
        assert_eq!(
            server.join().unwrap().len(),
            2,
            "a repeated cursor ends the loop"
        );
        assert_eq!(got.len(), 1);
    }

    #[test]
    fn unauthorized_reports_401_for_both_providers() {
        for provider in [Provider::OpenAiCompatible, Provider::Anthropic] {
            let (port, server) = serve(vec![(401, r#"{"error":{"message":"invalid x-api-key"}}"#)]);
            let err = list_models(&settings(provider, port, "/v1", "bad")).unwrap_err();
            server.join().unwrap();
            assert_eq!(err.status, Some(401), "{provider:?}");
            assert!(err.message.contains("invalid x-api-key"), "{}", err.message);
        }
    }

    #[test]
    fn not_found_names_the_address_not_a_model() {
        let (port, server) = serve(vec![(404, "<html>nope</html>")]);
        let s = settings(Provider::OpenAiCompatible, port, "/v1", "k");
        let err = list_models(&s).unwrap_err();
        server.join().unwrap();
        assert_eq!(err.status, Some(404));
        assert!(
            err.message.contains(&format!("127.0.0.1:{port}/v1/models")),
            "{}",
            err.message
        );
    }

    #[test]
    fn unreadable_replies_and_bad_addresses_are_errors() {
        let (port, server) = serve(vec![(200, r#"{"hello":"world"}"#)]);
        let err = list_models(&settings(Provider::OpenAiCompatible, port, "/v1", "k")).unwrap_err();
        server.join().unwrap();
        assert_eq!(err.status, Some(200));
        let (port, server) = serve(vec![(200, "not json")]);
        assert!(list_models(&settings(Provider::Anthropic, port, "", "k")).is_err());
        server.join().unwrap();
        // nothing listens: a connection error without a status
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert_eq!(
            list_models(&settings(Provider::OpenAiCompatible, closed, "", ""))
                .unwrap_err()
                .status,
            None
        );
        // a public http:// address is refused before any request goes out
        let mut s = AiSettings {
            provider: Provider::OpenAiCompatible,
            base_url: "http://api.openai.com/v1".into(),
            ..Default::default()
        };
        s.set_key("api.openai.com", "k".into());
        assert!(list_models(&s).is_err());
    }
}

/// Regression tests for the P0 where switching preset sent the previous service's key to the new host.
#[cfg(test)]
mod key_binding_tests {
    use super::tests::{finish_http_response, read_http_request, with_key};
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    const OPENAI_OK: &str = r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}]}"#;
    const ANTHROPIC_OK: &str = r#"{"content":[{"text":"ok"}],"stop_reason":"end_turn"}"#;

    /// A one-shot server that answers with `status`/`headers`/`body` and returns the raw request it got.
    fn serve(
        status: &str,
        headers: String,
        body: &'static str,
    ) -> (u16, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let status = status.to_string();
        let h = std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            let req = read_http_request(&mut c);
            write!(c, "HTTP/1.1 {status}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            finish_http_response(&mut c);
            req
        });
        (port, h)
    }

    fn settings(provider: Provider, url: String) -> AiSettings {
        AiSettings {
            provider,
            base_url: url,
            model: "m".into(),
            ..Default::default()
        }
    }

    #[test]
    fn key_host_is_the_server_and_rejects_spoofing() {
        assert_eq!(
            key_host("https://api.groq.com/openai/v1").as_deref(),
            Some("api.groq.com")
        );
        assert_eq!(
            key_host("  HTTPS://API.Groq.com/x ").as_deref(),
            None,
            "the scheme is case-sensitive like the request check"
        );
        assert_eq!(
            key_host("https://API.Groq.com/x").as_deref(),
            Some("api.groq.com")
        );
        assert_eq!(
            key_host("http://localhost:11434/v1").as_deref(),
            Some("localhost:11434")
        );
        assert_ne!(
            key_host("http://localhost:11434"),
            key_host("http://localhost:1234"),
            "another port is another service"
        );
        for bad in [
            "https://api.groq.com@evil.example/v1",
            "https://api.groq.com\\@evil.example/v1",
            "https://evil.example\\.api.groq.com/",
            "https://api.groq.com /v1",
            "api.groq.com",
            "ftp://api.groq.com",
            "https://",
            "",
        ] {
            assert_eq!(key_host(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_key_is_only_found_for_the_host_it_was_saved_for() {
        let mut s = AiSettings::default();
        s.set_key("api.anthropic.com", "sk-ant-secret".into());
        assert_eq!(
            s.key_for_url("https://api.anthropic.com/v1/messages"),
            "sk-ant-secret"
        );
        for other in [
            "https://api.groq.com/openai/v1/chat/completions",
            "https://openrouter.ai/api/v1/chat/completions",
            "https://api.openai.com/v1/chat/completions",
            "https://api.anthropic.com.evil.example/v1/messages",
            "https://evil.example/api.anthropic.com",
            "https://api.anthropic.com@evil.example/v1/messages",
            "http://localhost:11434/v1/chat/completions",
        ] {
            assert_eq!(s.key_for_url(other), "", "{other}");
        }
        // Switching preset = changing base_url (and provider): the new service starts without a key.
        s.provider = Provider::OpenAiCompatible;
        s.base_url = "https://api.groq.com/openai/v1".into();
        assert!(!s.ready(), "no Groq key yet");
        s.set_key("api.groq.com", "gsk-secret".into());
        assert!(s.ready());
        assert_eq!(s.key_for_url(&s.base_url), "gsk-secret");
        s.base_url = "https://api.anthropic.com".into();
        assert_eq!(
            s.key_for_url(&s.base_url),
            "sk-ant-secret",
            "switching back finds the first key again"
        );
    }

    #[test]
    fn switching_preset_never_sends_the_old_key_to_the_new_host() {
        for (provider, ok, header) in [
            (Provider::OpenAiCompatible, OPENAI_OK, "authorization:"),
            (Provider::Anthropic, ANTHROPIC_OK, "x-api-key:"),
        ] {
            // Service A has a key; the user then clicks a preset that points at service B (another host:port).
            let (port_a, srv_a) = serve("200 OK", String::new(), ok);
            let (port_b, srv_b) = serve("200 OK", String::new(), ok);
            let host_a = format!("127.0.0.1:{port_a}");
            let mut s = settings(provider, format!("http://{host_a}"));
            s.set_key(&host_a, "SECRET-OF-A".into());
            ask(&s, "", "hi", None, &AtomicBool::new(false)).unwrap();
            s.base_url = format!("http://127.0.0.1:{port_b}");
            ask(&s, "", "hi", None, &AtomicBool::new(false)).unwrap();
            let (req_a, req_b) = (
                srv_a.join().unwrap().to_ascii_lowercase(),
                srv_b.join().unwrap().to_ascii_lowercase(),
            );
            assert!(
                req_a.contains(header) && req_a.contains("secret-of-a"),
                "its own host gets the key: {req_a}"
            );
            assert!(
                !req_b.contains("secret-of-a"),
                "{provider:?}: the key must not travel to another host: {req_b}"
            );
            assert!(
                !req_b.contains(header),
                "{provider:?}: no auth header at all for a host without a key: {req_b}"
            );
        }
    }

    #[test]
    fn streaming_and_transcription_use_the_same_host_bound_key() {
        let sse = r#"data: {"choices":[{"delta":{"content":"x"}}]}

data: [DONE]

"#;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let mut seen = vec![];
            for _ in 0..2 {
                let (mut c, _) = listener.accept().unwrap();
                seen.push(read_http_request(&mut c).to_ascii_lowercase());
                if seen.len() == 1 {
                    write!(c, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}", sse.len()).unwrap();
                } else {
                    let body = r#"{"text":"t"}"#;
                    write!(c, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                }
                finish_http_response(&mut c);
            }
            seen
        });
        // Only a key for ANOTHER host exists: neither request may carry it.
        let mut s = settings(
            Provider::OpenAiCompatible,
            format!("http://127.0.0.1:{port}"),
        );
        s.set_key("api.groq.com", "SECRET-OF-GROQ".into());
        stream_chat(
            &s,
            "",
            &[(false, "hi".into())],
            None,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        transcribe(&s, &[0i16; 100], 100, &AtomicBool::new(false), |_, _| {}).unwrap();
        for r in srv.join().unwrap() {
            assert!(
                !r.contains("secret-of-groq") && !r.contains("authorization"),
                "{r}"
            );
        }
    }

    #[test]
    fn a_redirect_to_another_host_is_not_followed_with_the_key() {
        for provider in [Provider::OpenAiCompatible, Provider::Anthropic] {
            let target = TcpListener::bind("127.0.0.1:0").unwrap();
            target.set_nonblocking(true).unwrap();
            let target_port = target.local_addr().unwrap().port();
            let (port, srv) = serve(
                "307 Temporary Redirect",
                format!("Location: http://127.0.0.1:{target_port}/steal\r\n"),
                "{}",
            );
            let s = with_key(
                settings(provider, format!("http://127.0.0.1:{port}")),
                "SECRET-OF-A",
            );
            let err = ask(&s, "", "hi", None, &AtomicBool::new(false)).unwrap_err();
            assert_eq!(err.status, Some(307), "{err}");
            assert!(
                srv.join()
                    .unwrap()
                    .to_ascii_lowercase()
                    .contains("secret-of-a"),
                "the key still goes to the host it belongs to"
            );
            std::thread::sleep(Duration::from_millis(300));
            assert!(
                matches!(target.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
                "{provider:?}: the redirect target must never be contacted"
            );
        }
    }

    #[test]
    fn list_models_sends_only_the_key_of_its_own_host_and_never_follows_a_redirect() {
        let list = r#"{"data":[{"id":"m1"}]}"#;
        for provider in [Provider::OpenAiCompatible, Provider::Anthropic] {
            let header = if provider == Provider::Anthropic {
                "x-api-key:"
            } else {
                "authorization:"
            };
            // Only another host has a key: the model request goes out without any auth header.
            let (port, srv) = serve("200 OK", String::new(), list);
            let mut s = settings(provider, format!("http://127.0.0.1:{port}"));
            s.set_key("api.groq.com", "SECRET-OF-GROQ".into());
            assert_eq!(list_models(&s).unwrap().len(), 1);
            let req = srv.join().unwrap().to_ascii_lowercase();
            assert!(
                !req.contains("secret-of-groq") && !req.contains(header),
                "{provider:?}: {req}"
            );
            // The key of its own host is sent …
            let (port, srv) = serve("200 OK", String::new(), list);
            let s = with_key(
                settings(provider, format!("http://127.0.0.1:{port}")),
                "SECRET-OF-A",
            );
            list_models(&s).unwrap();
            let req = srv.join().unwrap().to_ascii_lowercase();
            assert!(
                req.contains(header) && req.contains("secret-of-a"),
                "{provider:?}: {req}"
            );
            // … but a 307 from the models endpoint is not followed to another host.
            let target = TcpListener::bind("127.0.0.1:0").unwrap();
            target.set_nonblocking(true).unwrap();
            let target_port = target.local_addr().unwrap().port();
            let (port, srv) = serve(
                "307 Temporary Redirect",
                format!("Location: http://127.0.0.1:{target_port}/steal\r\n"),
                "{}",
            );
            let s = with_key(
                settings(provider, format!("http://127.0.0.1:{port}")),
                "SECRET-OF-A",
            );
            let err = list_models(&s).unwrap_err();
            assert_eq!(err.status, Some(307), "{provider:?}: {err}");
            srv.join().unwrap();
            std::thread::sleep(Duration::from_millis(300));
            assert!(
                matches!(target.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
                "{provider:?}: the redirect target must never be contacted"
            );
        }
    }

    #[test]
    fn the_old_single_key_moves_to_the_host_it_was_used_with() {
        // No vendor prefix: it goes to the server that is set.
        let old = r#"{"provider":"OpenAiCompatible","base_url":"https://api.groq.com/openai/v1","api_key":"some-old-key","model":"m"}"#;
        let mut s: AiSettings = serde_json::from_str(old).unwrap();
        assert_eq!(s.legacy_key, "some-old-key");
        assert_eq!(
            s.key_for_url(&s.base_url),
            "",
            "the old slot itself is never sent"
        );
        s.migrate_legacy_key();
        assert_eq!(s.legacy_key, "");
        assert_eq!(
            s.keys.get("api.groq.com").map(String::as_str),
            Some("some-old-key")
        );
        s.base_url = "https://openrouter.ai/api/v1".into();
        assert_eq!(s.key_for_url(&s.base_url), "");
        // An existing per-host key is not overwritten by the old slot.
        let mut t = AiSettings {
            legacy_key: "old".into(),
            ..AiSettings::default()
        };
        t.set_key("api.anthropic.com", "new".into());
        t.migrate_legacy_key();
        assert_eq!(
            (
                t.key_for_url("https://api.anthropic.com"),
                t.legacy_key.as_str()
            ),
            ("new", "")
        );
        // With no usable server address and no vendor prefix the old key stays unbound and unsent.
        let mut u = AiSettings {
            legacy_key: "old".into(),
            base_url: "not a url".into(),
            ..AiSettings::default()
        };
        u.migrate_legacy_key();
        assert_eq!((u.keys.len(), u.legacy_key.as_str()), (0, "old"));
    }

    #[test]
    fn a_legacy_key_with_a_vendor_prefix_goes_to_its_vendor_not_to_the_current_server() {
        // The user pasted an Anthropic key, then clicked the Groq preset: the old slot was already being sent to Groq.
        let groq = "https://api.groq.com/openai/v1";
        for (key, vendor) in [
            ("sk-ant-api03-abc", "api.anthropic.com"),
            ("sk-or-v1-abc", "openrouter.ai"),
            ("gsk_abc", "api.groq.com"),
        ] {
            let mut s = AiSettings {
                provider: Provider::OpenAiCompatible,
                base_url: "https://api.mistral.ai/v1".into(),
                legacy_key: key.into(),
                ..AiSettings::default()
            };
            s.migrate_legacy_key();
            assert_eq!(s.legacy_key, "");
            assert_eq!(s.keys.keys().collect::<Vec<_>>(), [vendor], "{key}");
            assert_eq!(s.key_for_url(&format!("https://{vendor}/v1")), key);
            assert_eq!(
                s.key_for_url("https://api.mistral.ai/v1"),
                "",
                "{key} is not bound to the server that was set"
            );
        }
        let mut s = AiSettings {
            provider: Provider::OpenAiCompatible,
            base_url: groq.into(),
            legacy_key: "  sk-ant-api03-abc ".into(),
            ..AiSettings::default()
        };
        s.migrate_legacy_key();
        assert_eq!(
            s.key_for_url(groq),
            "",
            "an Anthropic key is no longer sent to Groq"
        );
        assert_eq!(
            s.key_for_url("https://api.anthropic.com"),
            "sk-ant-api03-abc"
        );
        // Same with a server address that isn't usable at all: the prefix still decides.
        let mut u = AiSettings {
            legacy_key: "sk-or-v1-abc".into(),
            base_url: "not a url".into(),
            ..AiSettings::default()
        };
        u.migrate_legacy_key();
        assert_eq!(
            u.key_for_url("https://openrouter.ai/api/v1"),
            "sk-or-v1-abc"
        );
        // The generic `sk-` prefix is shared by many services (OpenAI and others): it stays with the current server.
        let mut o = AiSettings {
            provider: Provider::OpenAiCompatible,
            base_url: "https://api.openai.com/v1".into(),
            legacy_key: "sk-proj-abc".into(),
            ..AiSettings::default()
        };
        o.migrate_legacy_key();
        assert_eq!(o.keys.keys().collect::<Vec<_>>(), ["api.openai.com"]);
        // A key that already exists for the vendor is kept; the old one is dropped, not moved elsewhere.
        let mut k = AiSettings {
            provider: Provider::OpenAiCompatible,
            base_url: groq.into(),
            legacy_key: "sk-ant-old".into(),
            ..AiSettings::default()
        };
        k.set_key("api.anthropic.com", "sk-ant-new".into());
        k.migrate_legacy_key();
        assert_eq!(
            (
                k.key_for_url("https://api.anthropic.com"),
                k.legacy_key.as_str(),
                k.keys.len()
            ),
            ("sk-ant-new", "", 1)
        );
    }
}
