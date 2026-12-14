//! `NotesApp` behaviour, split by topic. The struct and `NotesApp::new` stay in `lib.rs`;
//! every file here adds another `impl NotesApp` block (or the eframe frame loop).

mod assistant;
mod export;
mod frame;
mod import;
mod input;
mod pages;
mod recording;
mod save;
mod share;
mod study;
mod undo;
