//! Application UI and runtime state, decomposed into focused sub-structs
//! plus a unified `ModalStack` and separated AI / background job channels.

use crate::*;
use eframe::egui::{self, Pos2, TextureHandle, Vec2};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

/// Streaming or final output from an AI job.
#[allow(dead_code)]
pub(crate) enum AiEvent {
    Delta(String),
    Done(Result<String, String>),
}

/// An in-flight AI task (chat, rewrite, equation, flashcards, test, or AI handwriting).
pub(crate) struct AiJob {
    pub kind: AiJobKind,
    pub rx: Receiver<AiEvent>,
    pub cancel: Arc<AtomicBool>,
    /// Index into `JobsState::ai_log` for streaming chat messages.
    pub chat_idx: Option<usize>,
}

pub(crate) enum AiJobKind {
    Chat,
    Ink { math: bool, page: u64, strokes: Vec<u64>, at: [f32; 2], width: f32 },
    Rewrite { page: u64, block: u64, mode: Rewrite },
    Equation { page: u64 },
    Test,
    Cards { title: String },
}

/// A non-AI background task (offline handwriting, PDF printout, PDF/Markdown export, etc.).
/// Completely separate from `AiJob` so clicking AI "Stop" never kills PDF printouts or exports.
pub(crate) struct BgJob {
    pub kind: BgJobKind,
    pub rx: Receiver<Result<String, String>>,
}

pub(crate) enum BgJobKind {
    Printout { page: u64 },
    OfflineInk { math: bool, page: u64, strokes: Vec<u64>, at: [f32; 2], width: f32 },
    Note,
}

/// Every blocking dialog / modal in the app lives on a single stack.
/// Opening a sub-dialog from inside Settings (e.g. Trash, Shortcuts, Restore)
/// pushes on top; Esc / Android Back pops one layer back to the previous modal.
pub(crate) enum ActiveModal {
    Settings {
        tab: u8,
    },
    SyncAsk {
        pages: usize,
    },
    History {
        page: u64,
        versions: Vec<(u64, Page)>,
        sel: usize,
    },
    Compare {
        orig: u64,
        copy: u64,
    },
    LockPrompt(locks::LockPrompt),
    Tour {
        step: u8,
        fresh: bool,
    },
    News,
    Help,
    Crash {
        path: PathBuf,
        text: String,
    },
    Switcher {
        query: String,
        sel: usize,
    },
    Study(chrome::Study),
    MicPrompt,
    RestoreAsk {
        path: PathBuf,
        parsed: Option<Store>,
    },
    InkReview(InkReview),
    TranscribeAsk {
        rec_id: u64,
    },
    DropPdf {
        path: PathBuf,
    },
    Trash,
    Shortcuts,
    /// Something was shared into the app: where should it go?
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    Share(crate::share::ShareDraft),
}

impl ActiveModal {
    fn tag(&self) -> u8 {
        match self {
            Self::Settings { .. } => 0,
            Self::SyncAsk { .. } => 1,
            Self::History { .. } => 2,
            Self::Compare { .. } => 3,
            Self::LockPrompt(_) => 4,
            Self::Tour { .. } => 5,
            Self::News => 6,
            Self::Help => 7,
            Self::Crash { .. } => 8,
            Self::Switcher { .. } => 9,
            Self::Study(_) => 10,
            Self::MicPrompt => 11,
            Self::RestoreAsk { .. } => 12,
            Self::InkReview(_) => 13,
            Self::TranscribeAsk { .. } => 14,
            Self::DropPdf { .. } => 15,
            Self::Trash => 16,
            Self::Shortcuts => 17,
            Self::Share(_) => 18,
        }
    }

    /// True for dialogs that require an explicit answer and must not be dismissed by Esc/Back.
    pub(crate) fn blocks_escape(&self) -> bool {
        matches!(self, Self::SyncAsk { .. })
    }
}

#[derive(Default)]
pub(crate) struct ModalStack {
    stack: Vec<ActiveModal>,
}

impl ModalStack {
    pub(crate) fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }

    #[allow(dead_code)]
    pub(crate) fn top(&self) -> Option<&ActiveModal> {
        self.stack.last()
    }

    pub(crate) fn pop(&mut self) -> Option<ActiveModal> {
        self.stack.pop()
    }

    /// Push a modal on top; if the same modal kind is already in the stack, replace/bring it to top.
    pub(crate) fn push(&mut self, modal: ActiveModal) {
        let t = modal.tag();
        self.stack.retain(|m| m.tag() != t);
        self.stack.push(modal);
    }

    /// Toggle a simple modal: if it's currently on top, pop it; otherwise push it.
    pub(crate) fn toggle(&mut self, modal: ActiveModal) {
        if self.stack.last().is_some_and(|m| m.tag() == modal.tag()) {
            self.stack.pop();
        } else {
            self.push(modal);
        }
    }

    pub(crate) fn open_settings(&mut self, tab: u8) {
        if let Some(ActiveModal::Settings { tab: cur }) = self.stack.last_mut() {
            *cur = tab;
        } else {
            self.push(ActiveModal::Settings { tab });
        }
    }

    pub(crate) fn toggle_settings(&mut self, tab: u8) {
        if matches!(self.stack.last(), Some(ActiveModal::Settings { .. })) {
            self.stack.pop();
        } else {
            self.open_settings(tab);
        }
    }

    pub(crate) fn has_settings(&self) -> bool {
        self.stack.iter().any(|m| matches!(m, ActiveModal::Settings { .. }))
    }

    pub(crate) fn has_sync_ask(&self) -> bool {
        self.stack.iter().any(|m| matches!(m, ActiveModal::SyncAsk { .. }))
    }

    #[allow(dead_code)]
    pub(crate) fn has_tour(&self) -> bool {
        self.stack.iter().any(|m| matches!(m, ActiveModal::Tour { .. }))
    }

    #[allow(dead_code)]
    pub(crate) fn has_help(&self) -> bool {
        self.stack.iter().any(|m| matches!(m, ActiveModal::Help))
    }

    pub(crate) fn has_trash(&self) -> bool {
        self.stack.iter().any(|m| matches!(m, ActiveModal::Trash))
    }

    /// The share dialog's draft, if it is open (anything shared meanwhile joins it).
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) fn share_mut(&mut self) -> Option<&mut crate::share::ShareDraft> {
        self.stack.iter_mut().find_map(|m| if let ActiveModal::Share(d) = m { Some(d) } else { None })
    }

    pub(crate) fn has_shortcuts(&self) -> bool {
        self.stack.iter().any(|m| matches!(m, ActiveModal::Shortcuts))
    }

    pub(crate) fn has_switcher(&self) -> bool {
        self.stack.iter().any(|m| matches!(m, ActiveModal::Switcher { .. }))
    }

    #[allow(dead_code)]
    pub(crate) fn has_study(&self) -> bool {
        self.stack.iter().any(|m| matches!(m, ActiveModal::Study(_)))
    }

    /// Dismiss the topmost modal on Esc/Back. Returns true if a modal was present
    /// (whether dismissed or blocking dismissal like `SyncAsk` or a busy `LockPrompt`).
    pub(crate) fn handle_escape(&mut self, lock_busy: bool) -> bool {
        let Some(top) = self.stack.last() else { return false };
        let blocked = top.blocks_escape() || (lock_busy && matches!(top, ActiveModal::LockPrompt(_)));
        if !blocked {
            self.stack.pop();
        }
        true
    }
}

/// Canvas interaction, ink, viewport, and block editing state.
pub(crate) struct CanvasState {
    pub tool: Tool,
    pub current: Option<Stroke>,
    pub anchor: Option<[f32; 2]>,
    pub lasso: Vec<Pos2>,
    pub selected: Vec<u64>,
    pub moving: bool,
    pub force: Option<f32>,
    pub frame_force: Option<f32>,
    pub editing: Option<u64>,
    /// Touch layout, and some text field had keyboard focus when this frame began (before a tap in the frame could let
    /// go of it). A tap on empty paper in such a frame only ends the typing and hides the keyboard; it does not start
    /// a new note (that takes the next tap). With a mouse, clicking empty paper while typing still starts a note.
    pub typing_at_start: bool,
    /// Size of the page area last frame (to notice the on-screen keyboard taking room).
    pub canvas_avail: Vec2,
    /// Typing a note with the on-screen keyboard up: the toolbar and page header step aside.
    pub typing_kb: bool,
    /// A text note was typed into this frame (the compact toolbar folds away on the first keystroke).
    pub typed: bool,
    /// Where a press on a selection's buttons began (touch forgets it by the time the finger lifts).
    pub sel_press: Option<Pos2>,
    /// Fingers on the screen now (where each started), and the current touch gesture:
    /// (began, most fingers, any moved, when the first finger lifted).
    pub fingers: HashMap<u64, Pos2>,
    /// Kind of every contact on the screen, and the shield that keeps fingers out of a pen stroke.
    pub pointers: crate::pointers::Pointers,
    pub gesture: (f64, usize, bool, f64),
    /// Where each finger of the current gesture landed, when the last one did, and whether
    /// every landing so far was a plain tap candidate (on the page, nothing open, pen away).
    pub gesture_pts: Vec<Pos2>,
    pub gesture_last_down: f64,
    pub gesture_ok: bool,
    /// The page area as drawn last frame (None when the page isn't showing).
    pub rect: Option<egui::Rect>,
    /// When a finger tap last undid (or redid, true) something, for the toast's button.
    pub tap_undone: Option<(f64, bool)>,
    /// Each page's zoom.
    pub scales: HashMap<u64, f32>,
    /// Tool to restore after erasing with stylus eraser end or side button.
    pub tool_before_erase: Option<Tool>,
    pub restore_tool: bool,
    pub last_text: Option<u64>,
    pub fmt: Option<Fmt>,
    pub input: Input,
    /// Timestamp (`egui::InputState::time`) of the most recent stylus touch event, to ignore
    /// synthetic mouse pointer-button events arriving on adjacent frames.
    pub last_pen_at: f64,
    /// A pen tool is selected but this input (mouse/finger) doesn't draw: it works as usual instead.
    pub ink_pass: bool,
    /// True when the current status toast is the lasso selection prompt (cleared when selection clears).
    pub status_is_sel: bool,
    /// Saved canvas zoom before opening Nav on narrow (`600..1000 px`) viewports, restored on close.
    pub pre_nav_scale: Option<(u64, f32)>,
    /// Where the page's writing area was drawn last frame (points); the layout tests read it.
    pub sheet: egui::Rect,
    pub mouse_hint: bool,
    /// Visible part of each page's canvas (zoom and pan), in page coordinates.
    pub views: HashMap<u64, egui::Rect>,
    pub pan: Vec2,
    pub zoom_req: Option<ZoomReq>,
    pub zoom_now: f32,
    /// Where (and since when) the pen has been holding still — a hold snaps the shape.
    pub still: (Pos2, f64),
    pub snapped: bool,
    /// Resizing (0) or rotating (1) the selected ink, around this point.
    pub xform: Option<(u8, Pos2)>,
    /// The "/" menu or "[[" page list open in a text note.
    pub popup: Option<canvas::Popup>,
    pub open_link: Option<String>,
    pub insert_below: Option<(u64, Kind)>,
    /// Whole-page PDF export in progress (photographed tile by tile).
    pub capture: Option<canvas::Capture>,
    pub want_snap: bool,
    /// Where a text note was clicked to start editing it (in page coordinates).
    pub click_at: Option<(u64, Pos2)>,
    /// Take an undo step from `press_page` at the end of this frame.
    pub snap_press: bool,
    pub press_page: Option<Page>,
    /// A printed PDF page unpinned to be moved or resized.
    pub unpinned: Option<u64>,
    /// Ink copied or cut with the lasso, ready to paste.
    pub ink_clip: Vec<Stroke>,
    /// Search words to scroll to on the page just opened from a search result.
    pub find_text: Option<String>,
    /// A note to turn into a flashcard (front, back), from its menu.
    pub make_card: Option<(String, String)>,
    /// A tap on a printed PDF page: start a note there (screen position).
    pub note_at: Option<Pos2>,
    pub heights: HashMap<u64, f32>,
}

impl Default for CanvasState {
    fn default() -> Self {
        Self {
            tool: Tool::Type,
            current: None,
            anchor: None,
            lasso: vec![],
            selected: vec![],
            moving: false,
            force: None,
            frame_force: None,
            editing: None,
            typing_at_start: false,
            canvas_avail: Vec2::ZERO,
            typing_kb: false,
            typed: false,
            sel_press: None,
            fingers: HashMap::new(),
            pointers: Default::default(),
            gesture: (0.0, 0, false, 0.0),
            gesture_pts: vec![],
            gesture_last_down: 0.0,
            gesture_ok: false,
            rect: None,
            tap_undone: None,
            scales: HashMap::new(),
            tool_before_erase: None,
            restore_tool: false,
            last_text: None,
            fmt: None,
            input: Input::Mouse,
            last_pen_at: -10.0,
            ink_pass: false,
            status_is_sel: false,
            pre_nav_scale: None,
            sheet: egui::Rect::NOTHING,
            mouse_hint: false,
            views: HashMap::new(),
            pan: Vec2::ZERO,
            zoom_req: None,
            zoom_now: 1.0,
            still: (Pos2::ZERO, 0.0),
            snapped: false,
            xform: None,
            popup: None,
            open_link: None,
            insert_below: None,
            capture: None,
            want_snap: false,
            click_at: None,
            snap_press: false,
            press_page: None,
            unpinned: None,
            ink_clip: vec![],
            find_text: None,
            make_card: None,
            note_at: None,
            heights: HashMap::new(),
        }
    }
}

/// Navigation, responsive breakpoints, search, rename, and focus state.
pub(crate) struct NavState {
    /// A narrow window or phone: side panels fold away after picking a page.
    pub narrow: bool,
    /// The screen is short (a phone on its side): the toolbar starts folded away.
    pub short: bool,
    /// Last input was touch: bigger buttons and spacing.
    pub touch_ui: bool,
    /// Compact chrome: one slim title row and no status bar (touch screens and short windows, unless turned off in Settings).
    pub compact: bool,
    /// Compact chrome on a screen under 600 dp wide: the page title and the page actions live in the title bar.
    pub phone: bool,
    /// Compact chrome was on last frame (to notice it switching, which folds or restores the toolbar).
    pub was_compact: bool,
    /// What `ribbon_open` was on the desktop layout: compact chrome starts the toolbar folded and never saves that.
    pub desktop_ribbon: bool,
    /// The phone's "More" bottom sheet (every toolbar tab) is open.
    pub ribbon_sheet: bool,
    /// A stroke was being drawn last frame (the toolbar folds away when it ends, never mid-stroke).
    pub was_inking: bool,
    /// Writing mode: the side panels as they were before it hid them (restored when it ends).
    pub wm_saved: Option<(bool, bool)>,
    /// Writing mode by itself: when the current stretch of writing began, and when it last showed signs of life.
    pub write_since: Option<f64>,
    pub write_last: f64,
    /// A page action picked in the title bar's menu, carried out after the page is drawn.
    pub page_action: Option<crate::canvas::PageAction>,
    /// The all-tasks list is showing in the page column.
    pub tasks: bool,
    pub search: String,
    /// Explicit full-text search panel open (used when the title-bar search bar collapses to an icon).
    pub search_open: bool,
    /// Whether the title bar is currently showing the compact search icon instead of the inline pill.
    pub search_icon_mode: bool,
    /// Where search looks: 0 everywhere, 1 this notebook, 2 this section.
    pub search_scope: u8,
    pub tag_filter: Option<Tag>,
    /// Active inline rename: `(panel_tag, item_id, buffer)`.
    pub rename: Option<(u8, u64, String)>,
    pub commit_rename: bool,
    /// Item id queued for deletion from inside a context menu.
    pub pending_delete: Option<u64>,
    /// Pages visited before (back) and after (forward) the open one, by id.
    pub nav_back: Vec<u64>,
    pub nav_fwd: Vec<u64>,
    pub navigating: bool,
    /// Scroll the page list to the open page.
    pub reveal: bool,
    /// When something was last moved to Recently deleted (an Undo button shows for a few seconds).
    pub undo_delete: Option<f64>,
    pub focus_id: Option<egui::Id>,
    /// Page title as it was when its field got focus (to update `[[links]]` on blur).
    pub title_was: Option<String>,
}

impl Default for NavState {
    fn default() -> Self {
        Self {
            narrow: false,
            short: false,
            touch_ui: false,
            compact: false,
            phone: false,
            was_compact: false,
            desktop_ribbon: true,
            ribbon_sheet: false,
            was_inking: false,
            wm_saved: None,
            write_since: None,
            write_last: 0.0,
            page_action: None,
            tasks: false,
            search: String::new(),
            search_open: false,
            search_icon_mode: false,
            search_scope: 0,
            tag_filter: None,
            rename: None,
            commit_rename: false,
            pending_delete: None,
            nav_back: vec![],
            nav_fwd: vec![],
            navigating: false,
            reveal: true,
            undo_delete: None,
            focus_id: None,
            title_was: None,
        }
    }
}

/// Progress or final result from a background audio transcription job.
pub(crate) enum TranscribeEvent {
    Progress(usize, usize),
    Done(Result<Vec<(f32, String)>, String>),
}

/// Background jobs: AI requests, non-AI jobs (printout/export/offline ink), transcription, updates.
#[derive(Default)]
pub(crate) struct JobsState {
    pub ai_jobs: Vec<AiJob>,
    pub bg_jobs: Vec<BgJob>,
    pub ai_prompt: String,
    pub eq_prompt: String,
    pub ai_log: Vec<(bool, String)>,
    pub test_result: Option<Result<String, String>>,
    /// Insert the next AI answer below the note last written in.
    pub insert_near: bool,
    /// Transcript in progress: `(page, recording start, cancel token, event rx)`.
    pub transcribe: Option<(u64, f64, Arc<AtomicBool>, Receiver<TranscribeEvent>)>,
    /// `(chunks_done, chunks_total)` for the running transcription.
    pub transcribe_progress: Option<(usize, usize)>,
    pub transcribe_req: Option<u64>,
    /// Newer release: `(version, url, notes)`, and the running check.
    pub update: Option<(String, String, String)>,
    pub update_rx: Option<Receiver<crate::updates::UpdateResult>>,
    pub update_manual: bool,
}

impl JobsState {
    pub(crate) fn ai_busy(&self) -> bool {
        !self.ai_jobs.is_empty()
    }
    pub(crate) fn bg_busy(&self) -> bool {
        !self.bg_jobs.is_empty()
    }
    pub(crate) fn cancel_ai(&mut self) {
        for j in &self.ai_jobs {
            j.cancel.store(true, Ordering::Relaxed);
        }
        self.ai_jobs.clear();
    }
}

/// Audio recording and playback state.
pub(crate) struct AudioState {
    /// Recording in progress: recorder, page id, recording id, start time.
    pub recorder: Option<(audio::Recorder, u64, u64, f64)>,
    pub rec_toggle: bool,
    pub player: Option<audio::Player>,
    /// Page id and title of the currently loaded player (for global mini-player bar).
    pub player_page: Option<(u64, String)>,
    /// "Tap notes to jump": clicking a note or ink plays the recording from that moment.
    pub listen: bool,
    /// Playback speed of recordings (1.0 = normal).
    pub speed: f32,
    /// Waiting for Android's microphone permission dialog (since when).
    pub mic_wait: Option<f64>,
    pub jump: Option<f64>,
    pub recordings_span: Option<(f64, f64)>,
    pub fade_after: Option<(f64, f64, f64)>,
    /// Touch layout: the audio pill is opened up (scrubber, skip, speed, more).
    pub pill_open: bool,
    /// Touch layout: how far up from the bottom of the page the audio pill reaches, in dp (messages float above it).
    pub pill_lift: f32,
}

impl Default for AudioState {
    fn default() -> Self {
        Self {
            recorder: None,
            rec_toggle: false,
            player: None,
            player_page: None,
            listen: true,
            speed: 1.0,
            mic_wait: None,
            jump: None,
            recordings_span: None,
            fade_after: None,
            pill_open: false,
            pill_lift: 0.0,
        }
    }
}

/// Sync settings, active sync channel, and Google OAuth sign-in state.
pub(crate) struct SyncState {
    pub settings: sync::SyncSettings,
    /// Running sync: the notes as they were sent, and where its result arrives.
    pub rx: Option<(Store, Receiver<Result<sync::Outcome, sync::SyncError>>)>,
    /// When the last sync started (or may next retry), wall-clock seconds.
    pub at: f64,
    pub ok: u64,
    pub err: String,
    /// What kind of failure `err` is (sign-in, full, offline…).
    pub kind: Option<sync::ErrKind>,
    /// Failed rounds in a row, and when the next try is due after one (backing off).
    pub fails: u32,
    pub retry_at: Option<f64>,
    pub pending: bool,
    pub now: bool,
    pub google_rx: Option<GoogleWait>,
    pub google_paste: String,
    /// Saves so far, and at the start of the running sync round.
    pub saves: u64,
    pub sync_saves: u64,
    /// The Sync health panel's figures (when worked out), and where fresh ones arrive.
    pub health: Option<(f64, sync::Queue, sync::Health)>,
    pub health_rx: Option<Receiver<(sync::Queue, sync::Health)>>,
    /// Verify & repair or the clean-up, running (sync waits for it), and the last one's result.
    pub maint_rx: Option<Receiver<MaintDone>>,
    pub maint: Option<MaintDone>,
}

/// Upkeep of the shared copy asked for in Sync health.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MaintAsk {
    /// Check only (attachment sizes from the listing).
    Check,
    /// Check every attachment byte for byte and put back what is missing or damaged.
    Repair,
    /// Replace a damaged library.json with one built from this device's notes.
    Rebuild,
    /// Remove pages and files nothing uses (after their week of grace).
    CleanUp,
}

/// What upkeep of the shared copy came back with.
pub(crate) enum MaintDone {
    Verify(Result<sync::VerifyReport, sync::SyncError>),
    CleanUp(Result<sync::GcReport, sync::SyncError>),
}

impl SyncState {
    pub(crate) fn new(settings: sync::SyncSettings) -> Self {
        Self {
            settings,
            rx: None,
            at: 0.0,
            ok: 0,
            err: String::new(),
            kind: None,
            fails: 0,
            retry_at: None,
            pending: false,
            now: false,
            google_rx: None,
            google_paste: String::new(),
            saves: 0,
            sync_saves: 0,
            health: None,
            health_rx: None,
            maint_rx: None,
            maint: None,
        }
    }
}

pub(crate) type UnlockOutcome = Result<(String, vault::Key, Vec<Page>, Option<Lock>), String>;
pub(crate) type LockOutcome = Result<(String, vault::Key, Lock, Vec<String>), String>;

/// Background Argon2id lock / unlock operation so key derivation never stalls the UI thread.
pub(crate) enum PendingLockOp {
    Unlock {
        section: u64,
        /// `(salt, key, decrypted_pages, optional_upgraded_v1_lock)`
        rx: Receiver<UnlockOutcome>,
    },
    Lock {
        section: u64,
        /// `(salt, key, sealed_lock, attachment names after encrypting them)`
        rx: Receiver<LockOutcome>,
    },
}

/// Locked section keys, seal cache, and idle auto-relock timer.
pub(crate) struct LockState {
    /// `(salt, key)` of locked sections opened in this session (memory only).
    pub keys: HashMap<u64, (String, vault::Key)>,
    /// Sealed form of each opened locked section, and the pages hash it was made from.
    pub seal_cache: HashMap<u64, (u64, Lock)>,
    pub unlock_pw: String,
    pub unlock_err: String,
    pub pending: Option<PendingLockOp>,
    /// When the person last did something (opened locked sections close after idle timeout).
    pub last_input: f64,
    /// This window's entry in the attachment key ring (attach.rs).
    pub ring: u64,
    /// Attachments folder for an app that isn't saved to the data folder (tests).
    pub files_dir: Option<PathBuf>,
}

impl LockState {
    pub(crate) fn new() -> Self {
        Self {
            keys: HashMap::new(),
            seal_cache: HashMap::new(),
            unlock_pw: String::new(),
            unlock_err: String::new(),
            pending: None,
            last_input: now_f(),
            ring: new_id(),
            files_dir: None,
        }
    }
}

impl Drop for LockState {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.unlock_pw);
        crate::attach::set_keys(self.ring, []);
    }
}

/// Background image / PDF-page decoder thread so opening image-heavy pages never stalls the UI.
pub(crate) struct ImageLoader {
    req_tx: std::sync::mpsc::Sender<(String, PathBuf)>,
    res_rx: Receiver<(String, Option<egui::ColorImage>)>,
    pub in_flight: std::collections::HashSet<String>,
}

impl ImageLoader {
    fn start() -> Self {
        let (req_tx, req_rx) = std::sync::mpsc::channel::<(String, PathBuf)>();
        let (res_tx, res_rx) = std::sync::mpsc::channel::<(String, Option<egui::ColorImage>)>();
        std::thread::spawn(move || {
            while let Ok((file, path)) = req_rx.recv() {
                let ci = (|| -> Option<egui::ColorImage> {
                    let mut img = crate::attach::image(&path)?;
                    if img.width().max(img.height()) > 4096 {
                        img = img.resize(4096, 4096, image::imageops::FilterType::Triangle);
                    }
                    let img = img.to_rgba8();
                    Some(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()))
                })();
                if res_tx.send((file, ci)).is_err() {
                    break;
                }
            }
        });
        Self { req_tx, res_rx, in_flight: std::collections::HashSet::new() }
    }
}

/// Derived caches (backlinks, search hits, switcher hits, textures).
pub(crate) struct CacheState {
    pub page_titles: Vec<String>,
    pub backlinks: Vec<(String, (usize, usize, usize))>,
    pub backlinks_for: u64,
    pub open_tasks_n: usize,
    pub due_now: usize,
    pub derived_at: f64,
    pub derived_dirty: bool,
    pub search_cache: Option<(String, u8, f64, Vec<chrome::SearchHit>)>,
    pub switch_cache: Option<(String, Vec<chrome::SwitchHit>)>,
    /// Decoded pictures: `(texture_handle, rgba_bytes, last_used_time)`.
    pub textures: HashMap<String, (Option<TextureHandle>, usize, f64)>,
    /// Background image decoder thread (lazily spawned on first image request).
    pub image_loader: Option<ImageLoader>,
    pub conflict_pair: Option<(u64, u64)>,
}

impl Default for CacheState {
    fn default() -> Self {
        Self {
            page_titles: vec![],
            backlinks: vec![],
            backlinks_for: 0,
            open_tasks_n: 0,
            due_now: 0,
            derived_at: -10.0,
            derived_dirty: true,
            search_cache: None,
            switch_cache: None,
            textures: HashMap::new(),
            image_loader: None,
            conflict_pair: None,
        }
    }
}

impl CacheState {
    pub(crate) fn request_image(&mut self, file: String, path: PathBuf) {
        let loader = self.image_loader.get_or_insert_with(ImageLoader::start);
        if loader.in_flight.insert(file.clone()) {
            let _ = loader.req_tx.send((file, path));
        }
    }

    pub(crate) fn poll_images(&mut self, ctx: &egui::Context, now: f64) {
        let mut uploaded = false;
        if let Some(loader) = &mut self.image_loader {
            while let Ok((file, ci)) = loader.res_rx.try_recv() {
                loader.in_flight.remove(&file);
                match ci {
                    Some(ci) => {
                        let bytes = ci.size[0].saturating_mul(ci.size[1]).saturating_mul(4);
                        let tex = ctx.load_texture(file.clone(), ci, egui::TextureOptions::LINEAR);
                        self.textures.insert(file, (Some(tex), bytes, now));
                    }
                    None => {
                        if files_path(&file).exists() {
                            self.textures.insert(file, (None, 0, now));
                        }
                    }
                }
                uploaded = true;
            }
            if !loader.in_flight.is_empty() {
                ctx.request_repaint_after(std::time::Duration::from_millis(40));
            }
        }
        if uploaded {
            ctx.request_repaint();
        }
        // Bounded VRAM LRU cache: evict entries idle > 300s, and cap total RGBA bytes (64 MiB mobile, 128 MiB desktop).
        self.textures.retain(|_, (_, _, used)| now - *used < 300.0);
        const VRAM_BUDGET: usize = if cfg!(target_os = "android") { 64 * 1024 * 1024 } else { 128 * 1024 * 1024 };
        let mut total: usize = self.textures.values().map(|(_, b, _)| *b).sum();
        if total > VRAM_BUDGET {
            let mut order: Vec<(String, f64, usize)> =
                self.textures.iter().filter(|(_, (_, b, used))| *b > 0 && now - *used >= 1.0).map(|(k, (_, b, used))| (k.clone(), *used, *b)).collect();
            order.sort_by(|a, b| a.1.total_cmp(&b.1));
            for (k, _, b) in order {
                if total <= VRAM_BUDGET {
                    break;
                }
                self.textures.remove(&k);
                total = total.saturating_sub(b);
            }
        }
    }
}

/// Everything except the notebooks themselves, so page and UI state can be borrowed together.
pub(crate) struct St {
    pub ai: ai::AiSettings,
    pub p: Prefs,
    pub tab: Tab,
    pub modals: ModalStack,
    pub canvas: CanvasState,
    pub nav: NavState,
    pub jobs: JobsState,
    pub audio: AudioState,
    pub sync_st: SyncState,
    pub locks: LockState,
    pub cache: CacheState,
    /// Focus timer: when the current period ends, and whether it's a break.
    pub focus: Option<(f64, bool)>,
    pub undo: Vec<(u64, Page)>,
    pub redo: Vec<(u64, Page)>,
    pub dirty: bool,
    pub since_save: f32,
    /// Time of the previous frame (for the save timer).
    pub prev_t: f64,
    pub status: String,
    pub status_age: f32,
    /// Dedicated background autosave writer thread (present when `persist` is true).
    pub save_worker: Option<storage::SaveWorker>,
    /// Text read from handwriting and PDFs, for search.
    pub index: index::Index,
    /// Compare every page at the next save (after changes elsewhere than the page in front).
    pub full_save: bool,
    pub full_at: f64,
    /// Held while this window owns the data folder (see `instance_lock`).
    #[allow(dead_code)]
    pub instance: Option<std::fs::File>,
    /// Android's status and navigation bars, display cutout and soft keyboard (top, bottom, left, right) in points.
    pub bars: [f32; 4],
    /// How tall the soft keyboard is, in points (0: none, or one that floats and takes no room). Always 0 off Android.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub kb: f32,
    /// When the Android file picker was opened.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub picking_since: f64,
    pub opened_args: bool,
    pub theme_dirty: bool,
    pub persist: bool,
}

impl St {
    /// Whether a tap on empty paper starts a note right now (see `Prefs::click_to_type`).
    pub(crate) fn click_to_type(&self) -> bool {
        self.p.click_to_type(self.nav.touch_ui, self.canvas.input == Input::Pen)
    }

    /// Remember the page before a change so Undo can bring it back.
    pub(crate) fn snap(&mut self, page: &Page) {
        if self.undo.iter().rev().find(|(id, _)| *id == page.id).is_some_and(|(_, p)| same_page(p, page)) {
            self.dirty = true;
            self.cache.derived_dirty = true;
            return;
        }
        self.undo.push((page.id, page.clone()));
        if self.undo.len() > 80 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
        self.cache.derived_dirty = true;
    }

    pub(crate) fn say(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        self.status = tr(&m).to_string();
        self.status_age = 0.0;
        self.canvas.status_is_sel = false;
    }

    pub(crate) fn clear_selection(&mut self) {
        self.canvas.selected.clear();
        if self.canvas.status_is_sel {
            self.status.clear();
            self.canvas.status_is_sel = false;
        }
    }

    /// The chosen pen (there is always at least one).
    pub(crate) fn pen(&mut self) -> &mut Pen {
        if self.p.pens.is_empty() {
            self.p.pens = default_pens();
        }
        self.p.pen = self.p.pen.min(self.p.pens.len() - 1);
        &mut self.p.pens[self.p.pen]
    }
}
