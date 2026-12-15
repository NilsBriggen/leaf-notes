//! Sync between devices through a shared folder (Dropbox, OneDrive, Syncthing…),
//! a WebDAV server (Nextcloud…), or Google Drive.
//!
//! Incremental per-page format (`FORMAT = 2`):
//! - `LeafNotes/library.json` holds notebook/section metadata, page stubs, locked sections,
//!   trash, study progress, `page_hashes`, and the synced `files` list.
//! - `LeafNotes/pages/{id}.json` holds each individual non-locked page (only changed pages are
//!   uploaded or downloaded).
//! - `LeafNotes/files/{name}` holds referenced pictures, PDFs, and recordings.
//!
//! Seamless one-time migration: if a remote only has legacy v1 `LeafNotes/notes.json`, it is read,
//! merged, and written out in v2 format.
//!
//! Hardening (0.6.0): failures carry a kind and passing ones are retried with backoff (retry.rs),
//! big attachments go up in chunks that resume (resume.rs), the Sync health panel reads what each
//! round records (health.rs), and faults.rs breaks every call of a round in every way it can fail.
//!
//! Upkeep (0.7.0): a clean-up removes pages and files nothing refers to after a week's grace, and
//! Verify & repair checks every blob the shared copy names and puts back what it can (maint.rs;
//! the runbook is docs/recovery.md).

#[cfg(test)]
mod faults;
mod health;
mod history;
mod logsync;
mod maint;
mod merge;
#[cfg(test)]
mod mock_http;
mod oauth;
pub mod oplog;
#[cfg(test)]
mod oplog_props;
#[cfg(test)]
mod oplog_rounds;
#[cfg(test)]
mod proptests;
mod remote;
mod remote_dav;
mod remote_drive;
mod remote_folder;
mod resume;
mod retry;
mod run;
mod settings;
#[cfg(test)]
mod tests;
mod url;

mod lease;
pub(crate) use lease::device_id;

pub use health::{load as health, summary as health_summary, Health};
pub use history::{
    from_shared_trash, history, history_in, insert_restored, local_log, page_at, page_in, restore_at, shared_history, shared_log, shared_page_at, shared_trash,
    History, RestorePoint,
};
pub use maint::{clean_up, finding_text, verify, verify_summary, Check, Finding, Fix, GcReport, Problem, VerifyReport, GC_GRACE_SECS, STALE_DEVICE_MS};
pub use merge::dedupe;
pub use merge::merge;
pub use oauth::{google_finish, google_ready, google_revoke, google_start, SignIn};
pub use resume::Unfinished;
pub use retry::{next_try_secs, ErrKind, SyncError};
pub use run::{is_cancelled, queue, run, run_cancellable, same, Outcome, PendingBase, Queue, CANCELLED};
pub use settings::{First, SyncSettings, Via};
pub use url::{is_loopback_host, is_private_lan_host, is_unencrypted_lan_url, validate_http_url};

pub const SYNC_FILE: &str = "sync.json";
const BASE_FILE: &str = "sync-base.json";
const LIBRARY_FILE: &str = "library.json";
const LEGACY_NOTES: &str = "notes.json";
/// Format version:
/// - 1: monolithic `LeafNotes/notes.json`
/// - 2: incremental `LeafNotes/library.json` + `LeafNotes/pages/{id}.json`
const FORMAT: u64 = 2;
