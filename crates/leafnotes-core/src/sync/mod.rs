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

mod merge;
mod oauth;
#[cfg(test)]
mod proptests;
mod remote;
mod remote_dav;
mod remote_drive;
mod remote_folder;
mod run;
mod settings;
#[cfg(test)]
mod tests;
mod url;

mod lease;
pub(crate) use lease::device_id;

pub use merge::dedupe;
pub use merge::merge;
pub use oauth::{google_finish, google_ready, google_revoke, google_start, SignIn};
pub use run::{is_cancelled, run, run_cancellable, same, Outcome, PendingBase, CANCELLED};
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
