//! The headless core of Leaf Notes: everything that must be correct and testable without a window.
//!
//! - [`model`]: notebooks, sections, pages, strokes, the study deck and the on-disk data folder.
//! - [`storage`]: the library on disk (atomic writes, per-page files, history, recovery).
//! - [`sync`]: WebDAV, folder and Google Drive sync with a three-way merge.
//! - [`wal`]: the write-ahead journal that makes a save all-or-nothing, and its crash recovery.
//! - [`groupcommit`]: many saves in one flush (about 8 ms of batching).
//! - [`migrate`]: the version of every file format and the steps from each old version.
//! - [`audio_sync`]: strokes stamped with the audio clock; tapping ink seeks the recording.
//! - [`scroll`], [`tiles`], [`pressure`]: the continuous multi-page canvas, its tile requests and the memory-aware tile cache.
//! - [`reimport`]: page fingerprints and the remapping of ink when a PDF deck is replaced by a new version.
//! - [`search`]: the local search index, kept current from the journal, with deep links.
//! - [`vault`] (also exported as [`crypto`]): password-locked sections (Argon2id + AES-256-GCM).
//! - [`i18n`]: interface languages (`tr`, `tf!`).
//! - [`study_pack`] and [`anki`]: flashcards from lecture notes and their Anki (`.apkg`) export.
//!
//! This crate has no `egui`/`eframe` dependency, so `cargo test -p leafnotes-core` builds fast.
//!
//! Panicking calls (`unwrap`, `expect`, `panic!`, `unreachable!`) are denied in non-test code: a
//! failure in storage, sync or the vault must surface as a typed error, never abort a save.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unreachable))]

pub mod anki;
pub mod attach;
pub mod audio_sync;
pub mod diag;
pub mod error;
pub mod groupcommit;
pub mod i18n;
mod i18n_table;
pub mod icons;
pub mod jobs;
pub mod leafbak;
pub mod lines;
pub mod lru;
pub mod migrate;
pub mod model;
pub mod pressure;
pub mod reimport;
pub mod scroll;
pub mod search;
pub mod storage;
pub mod study_pack;
pub mod sync;
pub mod tiles;
pub mod vault;
pub mod wal;

/// The vault is the crypto layer; this is its descriptive name.
pub use vault as crypto;

pub use i18n::tr;
