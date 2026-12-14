//! The headless core of Leaf Notes: everything that must be correct and testable without a window.
//!
//! - [`model`]: notebooks, sections, pages, strokes, the study deck and the on-disk data folder.
//! - [`storage`]: the library on disk (atomic writes, per-page files, history, recovery).
//! - [`sync`]: WebDAV, folder and Google Drive sync with a three-way merge.
//! - [`vault`] (also exported as [`crypto`]): password-locked sections (Argon2id + AES-256-GCM).
//! - [`i18n`]: interface languages (`tr`, `tf!`).
//!
//! This crate has no `egui`/`eframe` dependency, so `cargo test -p leafnotes-core` builds fast.
//!
//! Panicking calls (`unwrap`, `expect`, `panic!`, `unreachable!`) are denied in non-test code: a
//! failure in storage, sync or the vault must surface as a typed error, never abort a save.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable
    )
)]

pub mod error;
pub mod i18n;
mod i18n_table;
pub mod jobs;
pub mod lines;
pub mod lru;
pub mod model;
pub mod storage;
pub mod sync;
pub mod tiles;
pub mod vault;

/// The vault is the crypto layer; this is its descriptive name.
pub use vault as crypto;

pub use i18n::tr;
