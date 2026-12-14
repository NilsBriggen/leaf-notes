//! Where and how this device syncs: the saved settings.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
pub enum Via {
    #[default]
    Off,
    Folder,
    WebDav,
    Google,
}

#[derive(Clone, Serialize, Deserialize, Default, PartialEq, Debug)]
pub struct SyncSettings {
    pub via: Via,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: String,
    /// Google Drive: the long-lived sign-in (refresh token) and whose Drive it is.
    #[serde(default)]
    pub google_token: String,
    #[serde(default)]
    pub google_email: String,
    /// Recordings bigger than this many MB stay on this device (0: no limit), for small data plans and quotas.
    #[serde(default)]
    pub max_recording_mb: u32,
    /// Explicit opt-in to allow unencrypted `http://` on a non-loopback private LAN / `.local` host.
    #[serde(default)]
    pub allow_lan_http: bool,
}

impl SyncSettings {
    pub fn on(&self) -> bool {
        match self.via {
            Via::Off => false,
            Via::Folder => !self.folder.trim().is_empty(),
            Via::WebDav => !self.url.trim().is_empty(),
            Via::Google => !self.google_token.is_empty(),
        }
    }
    /// Where the notes go; the base only counts for the same place.
    pub(super) fn target(&self) -> String {
        match self.via {
            Via::Folder => self.folder.trim().into(),
            Via::WebDav => format!("{}@{}", self.user.trim(), self.url.trim()),
            Via::Google => format!("google:{}", self.google_email),
            Via::Off => String::new(),
        }
    }
}

/// How a device that already has notes joins a sync location that already has notes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum First {
    Merge,
    UseShared,
}
