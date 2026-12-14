//! What the Sync health panel shows: each sync round leaves a short record of how it went in
//! `sync-health.json` (in the data folder), next to the diagnostics log.
//!
//! The times are this device's own clock (when it last synced, as it saw it); nothing here is
//! compared with another machine's clock. Messages are the ones the app already shows; the export
//! goes through the same redaction as the log.
use super::retry::ErrKind;
use crate::storage::write_atomic;
use serde::{Deserialize, Serialize};
use std::path::Path;

const HEALTH_FILE: &str = "sync-health.json";

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Health {
    /// Provider of the last round (`folder`, `webdav`, `google-drive`).
    #[serde(default)]
    pub via: String,
    /// When the last round finished well, and when one was last tried (Unix seconds, this device).
    #[serde(default)]
    pub last_ok: u64,
    #[serde(default)]
    pub last_try: u64,
    /// How long the last round took.
    #[serde(default)]
    pub last_ms: u64,
    /// Rounds in a row that failed.
    #[serde(default)]
    pub fails: u32,
    /// The last round's failure, if it failed.
    #[serde(default)]
    pub kind: Option<ErrKind>,
    #[serde(default)]
    pub error: String,
    /// Files sent and fetched by the last good round.
    #[serde(default)]
    pub up: usize,
    #[serde(default)]
    pub down: usize,
    /// Attachments the last round couldn't move (they go next time).
    #[serde(default)]
    pub failed_files: Vec<String>,
    /// Network retries during the last round.
    #[serde(default)]
    pub retries: u32,
    /// Conflict copies the last round made.
    #[serde(default)]
    pub conflicts: usize,
    /// How far the server's clock was ahead of this device's (seconds), if it said.
    #[serde(default)]
    pub skew_secs: Option<i64>,
}

pub fn load(home: &Path) -> Health {
    std::fs::read(home.join(HEALTH_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub(super) fn save(home: &Path, h: &Health) {
    if let Ok(b) = serde_json::to_vec_pretty(h) {
        let p = home.join(HEALTH_FILE);
        if write_atomic(&p, &b).is_ok() {
            crate::storage::set_private_perms(&p);
        }
    }
}

/// A short summary for the diagnostics report (redacted there).
pub fn summary(home: &Path) -> String {
    let h = load(home);
    let mut s = format!(
        "Last good round: {} · last try: {} ({} ms) · failed rounds in a row: {} · retries: {} · up {} / down {} · conflict copies: {}\n",
        h.last_ok, h.last_try, h.last_ms, h.fails, h.retries, h.up, h.down, h.conflicts
    );
    if let Some(k) = h.kind {
        s += &format!("Last failure ({k:?}): {}\n", h.error);
    }
    if !h.failed_files.is_empty() {
        s += &format!("Files waiting after a failure: {}\n", h.failed_files.len());
    }
    if let Some(k) = h.skew_secs {
        s += &format!("Server clock vs this device: {k:+} s\n");
    }
    let open = super::resume::unfinished(home);
    if !open.is_empty() {
        s += &format!("Unfinished uploads: {}\n", open.len());
    }
    s
}
