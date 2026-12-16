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
    History(Box<crate::page_history::PageHistory>),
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
    /// Save or restore an encrypted `.leafbak` backup: its password, and its job while it runs.
    Leafbak(crate::vaultbak::BackupPrompt),
    /// Flashcards proposed from the page in front (star flags and card-like notes), to keep or export to Anki.
    StudyPack(chrome::study_pack::PackDraft),
}

impl ActiveModal {
    fn tag(&self) -> u8 {
        match self {
            Self::Settings { .. } => 0,
            Self::SyncAsk { .. } => 1,
            Self::History(_) => 2,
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
            Self::Leafbak(_) => 19,
            Self::StudyPack(_) => 20,
        }
    }

    /// True for dialogs that require an explicit answer and must not be dismissed by Esc/Back.
    pub(crate) fn blocks_escape(&self) -> bool {
        match self {
            Self::SyncAsk { .. } => true,
            // a backup or restore that is running finishes (or fails) in its dialog
            Self::Leafbak(p) => p.busy(),
            _ => false,
        }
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

    /// Keep only the modals `keep` says yes to (the others are dropped, and with them what they hold).
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) fn retain(&mut self, keep: impl FnMut(&ActiveModal) -> bool) {
        self.stack.retain(keep);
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

    /// Is the page history on top?
    pub(crate) fn has_history(&self) -> bool {
        matches!(self.stack.last(), Some(ActiveModal::History(_)))
    }

    #[allow(dead_code)]
    pub(crate) fn has_study(&self) -> bool {
        self.stack.iter().any(|m| matches!(m, ActiveModal::Study(_)))
    }

    /// Dismiss the topmost modal on Esc/Back. Returns true if a modal was present
    /// (whether dismissed or blocking dismissal like `SyncAsk` or a busy `LockPrompt`).
    pub(crate) fn handle_escape(&mut self, lock_busy: bool) -> bool {
        let Some(top) = self.stack.last() else {
            return false;
        };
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
    /// How flat the pen is held (0 upright, 1 lying down), when the device says; none for mouse and fingers.
    pub tilt: Option<f32>,
    /// The floating ink toolbar: out or away, flyout open.
    pub dock: crate::chrome::ink_dock::DockState,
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
    /// Kind of every contact on the screen, and the shield that keeps fingers out of a pen stroke.
    pub pointers: crate::pointers::Pointers,
    /// Where each finger of the current gesture landed, when the last one did, and whether
    /// every landing so far was a plain tap candidate (on the page, nothing open, pen away).
    pub gesture_pts: Vec<Pos2>,
    pub gesture_last_down: f64,
    pub gesture_ok: bool,
    /// The page area as drawn last frame (None when the page isn't showing).
    pub rect: Option<egui::Rect>,
    /// When a finger tap last undid (or redid, true) something, for the toast's button.
    pub tap_undone: Option<(f64, bool)>,
    /// Fingers on the screen, watched for a two-finger tap (undo) or a three-finger tap (redo).
    pub taps: crate::canvas::gestures::TapTracker,
    /// The ruler laid on the page.
    pub ruler: crate::canvas::ruler::Ruler,
    /// Where the pen has been lately, to draw the line a little ahead of it.
    pub trace: crate::canvas::predict::Trace,
    /// Each page's zoom.
    pub scales: HashMap<u64, f32>,
    /// Palm rejection, and the pen turning into an eraser (eraser end or side button).
    pub stylus: crate::stylus::Stylus,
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
    /// The radial quick palette is open around this screen point (and since when).
    pub radial: Option<(Pos2, f64)>,
    /// A barrel-button press of the S Pen that may still be a tap (it opens the radial palette).
    pub barrel: crate::chrome::pen_slots::BarrelTap,
    /// A press on one of the favourite pen slots, until it lifts.
    pub slot_press: Option<crate::chrome::pen_slots::SlotPress>,
    /// Ink replay: this page (id) shows its ink as it was at this moment (Unix s); `None` shows all of it.
    pub replay: Option<(u64, f64)>,
    /// Height of the replay strip under the page as last drawn (the audio pill floats above it).
    pub strip_h: f32,
    /// A note of the split view's second page being dragged onto the page as a linked snippet.
    pub snippet: Option<crate::canvas::split::Snippet>,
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
            tilt: None,
            dock: Default::default(),
            editing: None,
            typing_at_start: false,
            canvas_avail: Vec2::ZERO,
            typing_kb: false,
            typed: false,
            sel_press: None,
            pointers: Default::default(),
            gesture_pts: vec![],
            gesture_last_down: 0.0,
            gesture_ok: false,
            rect: None,
            tap_undone: None,
            taps: Default::default(),
            ruler: Default::default(),
            trace: Default::default(),
            scales: HashMap::new(),
            stylus: crate::stylus::Stylus::default(),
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
            radial: None,
            barrel: Default::default(),
            slot_press: None,
            replay: None,
            strip_h: 0.0,
            snippet: None,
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
    /// Counts the pause after the last stroke before the toolbar folds by itself.
    pub fold: crate::chrome::fold_timer::FoldTimer,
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
    /// The capsule layout (every screen but a phone): two bars on top, the three panes under them.
    pub v2: bool,
    /// The search overlay over the middle of the window is open.
    pub spotlight: bool,
    /// The ink tool in hand before switching to Type (the Pen pill brings it back).
    pub last_ink: Option<crate::Tool>,
    /// Notebooks folded shut in the sidebar, by id.
    pub folded: Vec<u64>,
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
            fold: Default::default(),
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
            v2: false,
            spotlight: false,
            last_ink: None,
            folded: vec![],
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

impl AudioState {
    /// Where on the audio clock the pen is right now, if a recording of `page` is running: what
    /// a stroke started at this moment is stamped with (tapping it later seeks to exactly here).
    pub(crate) fn stamp(&self, page: u64) -> Option<leafnotes_core::audio_sync::AudioStamp> {
        let (rec, pid, id, _) = self.recorder.as_ref()?;
        (*pid == page).then(|| leafnotes_core::audio_sync::AudioStamp::from_frames(*id, rec.frames(), audio::RATE))
    }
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
    /// Running sync: the notes as they were sent, and the job that will hold its result.
    pub rx: Option<(Store, jobs::JobHandle<Result<sync::Outcome, sync::SyncError>>)>,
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
    /// Sync health › Pages in the shared copy's trash.
    pub shared_trash: crate::sync_health::SharedTrash,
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
            shared_trash: Default::default(),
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
    /// Fingerprint unlock (Android key store; nothing on the desktop). See biometric.rs.
    pub bio: Box<dyn crate::biometric::BioStore>,
    /// The section on screen is closed and opens with a fingerprint: the unlock box offers it.
    pub bio_here: bool,
    /// Its fingerprint button was pressed this frame.
    pub bio_go: bool,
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
            bio: crate::biometric::platform(),
            bio_here: false,
            bio_go: false,
        }
    }
}

impl Drop for LockState {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.unlock_pw);
        crate::attach::set_keys(self.ring, []);
    }
}

/// Decodes pictures and PDF printout pages on the job runner so opening image-heavy pages never
/// stalls the UI. A decode whose picture has scrolled away is cancelled instead of finishing for
/// nobody, and a picture on screen is decoded before one that was only near it.
pub(crate) struct ImageLoader {
    pending: HashMap<String, PendingImage>,
}

/// One decode in flight and when the page last asked for it.
struct PendingImage {
    job: jobs::JobHandle<Option<egui::ColorImage>>,
    asked: f64,
}

/// How long a request may go unrepeated before its decode is cancelled (the page asks every frame
/// while the picture is near the screen).
const IMAGE_REQUEST_TTL: f64 = 1.0;

/// Decode a picture file to an `egui` image of at most 4096 px on its long side.
fn decode_image(path: &std::path::Path, cancel: &jobs::CancelToken) -> Option<egui::ColorImage> {
    if cancel.is_cancelled() {
        return None;
    }
    let mut img = crate::attach::image(path)?;
    if cancel.is_cancelled() {
        return None;
    }
    if img.width().max(img.height()) > 4096 {
        img = img.resize(4096, 4096, image::imageops::FilterType::Triangle);
    }
    let img = img.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()))
}

impl ImageLoader {
    fn new() -> Self {
        Self { pending: HashMap::new() }
    }
}

/// A decoded picture in the texture cache. `tex` is `None` for a file that can't be decoded
/// (remembered so it isn't tried again every frame).
pub(crate) struct TexEntry {
    pub tex: Option<TextureHandle>,
    /// RGBA bytes the texture holds.
    pub bytes: usize,
    /// Last time the picture was near the screen.
    pub used: f64,
}

impl lru::Weighted for TexEntry {
    fn weight(&self) -> usize {
        self.bytes
    }
}

/// Memory the decoded pictures may hold (64 MiB on a phone, 128 MiB on a desktop).
pub(crate) const VRAM_BUDGET: usize = if cfg!(target_os = "android") { 64 * 1024 * 1024 } else { 128 * 1024 * 1024 };

/// Derived caches (backlinks, search hits, switcher hits, textures).
pub(crate) struct CacheState {
    pub page_titles: Vec<String>,
    pub backlinks: Vec<(String, (usize, usize, usize))>,
    /// The same pages with where they live and the line that links here (the backlinks panel).
    pub backlink_rows: Vec<chrome::backlinks::Backlink>,
    pub backlinks_for: u64,
    pub open_tasks_n: usize,
    pub due_now: usize,
    pub derived_at: f64,
    pub derived_dirty: bool,
    pub search_cache: Option<(String, u8, f64, Vec<chrome::SearchHit>)>,
    pub switch_cache: Option<(String, Vec<chrome::SwitchHit>)>,
    /// Decoded pictures, least recently used first out, capped at [`VRAM_BUDGET`] bytes.
    pub textures: lru::LruCache<String, TexEntry>,
    /// Picture decodes in flight (lazily created on the first request).
    pub image_loader: Option<ImageLoader>,
    pub conflict_pair: Option<(u64, u64)>,
}

impl Default for CacheState {
    fn default() -> Self {
        Self {
            page_titles: vec![],
            backlinks: vec![],
            backlink_rows: vec![],
            backlinks_for: 0,
            open_tasks_n: 0,
            due_now: 0,
            derived_at: -10.0,
            derived_dirty: true,
            search_cache: None,
            switch_cache: None,
            textures: lru::LruCache::new(VRAM_BUDGET),
            image_loader: None,
            conflict_pair: None,
        }
    }
}

impl CacheState {
    /// Ask for a picture to be decoded. Call it every frame the picture is near the screen: that
    /// keeps the request alive, and a request that isn't repeated is cancelled by `poll_images`.
    pub(crate) fn request_image(&mut self, file: String, path: PathBuf, now: f64) {
        let loader = self.image_loader.get_or_insert_with(ImageLoader::new);
        if let Some(p) = loader.pending.get_mut(&file) {
            p.asked = now;
            return;
        }
        let job = bg_handle(jobs::Lane::Compute, jobs::Priority::High, move |cancel| decode_image(&path, cancel));
        if let Some(job) = job {
            loader.pending.insert(file, PendingImage { job, asked: now });
        }
    }

    pub(crate) fn poll_images(&mut self, ctx: &egui::Context, now: f64) {
        let mut uploaded = false;
        if let Some(loader) = &mut self.image_loader {
            let mut done: Vec<(String, Option<egui::ColorImage>)> = vec![];
            let mut cancel: Vec<String> = vec![];
            for (file, p) in &loader.pending {
                match p.job.poll() {
                    jobs::JobPoll::Pending if now - p.asked > IMAGE_REQUEST_TTL => {
                        cancel.push(file.clone());
                    }
                    jobs::JobPoll::Pending => {}
                    jobs::JobPoll::Done(ci) => done.push((file.clone(), ci)),
                    // cancelled, refused or crashed: nothing to show, and no later request is blocked
                    jobs::JobPoll::Failed(_) => done.push((file.clone(), None)),
                }
            }
            for file in cancel {
                if let Some(p) = loader.pending.remove(&file) {
                    p.job.cancel();
                }
            }
            for (file, ci) in done {
                loader.pending.remove(&file);
                match ci {
                    Some(ci) => {
                        let bytes = ci.size[0].saturating_mul(ci.size[1]).saturating_mul(4);
                        let tex = ctx.load_texture(file.clone(), ci, egui::TextureOptions::LINEAR);
                        self.textures.insert_unbounded(file, TexEntry { tex: Some(tex), bytes, used: now });
                    }
                    None => {
                        if files_path(&file).exists() {
                            self.textures.insert_unbounded(file, TexEntry { tex: None, bytes: 0, used: now });
                        }
                    }
                }
                uploaded = true;
            }
            if !loader.pending.is_empty() {
                ctx.request_repaint_after(std::time::Duration::from_millis(40));
            }
        }
        if uploaded {
            ctx.request_repaint();
        }
        // Bounded cache: forget pictures idle for 5 minutes, then evict the least recently used
        // beyond the byte budget, sparing anything that was near the screen in the last second.
        self.textures.retain(|_, e| now - e.used < 300.0);
        self.textures.trim_where(|_, e| e.bytes > 0 && now - e.used >= 1.0);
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
    pub save_worker: Option<saveworker::SaveWorker>,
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

    /// Say something that went wrong: the status line shows it with a warning mark, in the warning colour.
    pub(crate) fn warn(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        self.say(crate::icons::warned(tr(&m)));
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

#[cfg(test)]
mod image_cache_tests {
    use super::*;

    fn entry(bytes: usize, used: f64) -> TexEntry {
        TexEntry { tex: None, bytes, used }
    }

    #[test]
    fn the_picture_cache_keeps_to_its_byte_budget_and_spares_pictures_in_use() {
        let ctx = egui::Context::default();
        let mut c = CacheState::default();
        let third = VRAM_BUDGET / 3 + 1;
        // four pictures, each a third of the budget: the budget holds two
        for (i, name) in ["a", "b", "c", "d"].into_iter().enumerate() {
            c.textures.insert_unbounded(name.into(), entry(third, 100.0 + i as f64));
        }
        // "d" was near the screen half a second ago: it stays, and so does the newest of the rest
        c.poll_images(&ctx, 100.0 + 3.0 + 0.5);
        assert!(c.textures.bytes() <= VRAM_BUDGET, "{}", c.textures.bytes());
        assert!(c.textures.contains(&"d".to_string()), "in use: spared");
        assert!(!c.textures.contains(&"a".to_string()), "oldest goes first");
        assert_eq!(c.textures.len(), 2);
    }

    #[test]
    fn pictures_idle_for_five_minutes_are_forgotten() {
        let ctx = egui::Context::default();
        let mut c = CacheState::default();
        c.textures.insert_unbounded("old".into(), entry(10, 0.0));
        c.textures.insert_unbounded("new".into(), entry(10, 290.0));
        c.poll_images(&ctx, 301.0);
        assert!(!c.textures.contains(&"old".to_string()));
        assert!(c.textures.contains(&"new".to_string()));
    }

    #[test]
    fn a_picture_is_decoded_on_the_runner_and_ends_up_in_the_cache() {
        let ctx = egui::Context::default();
        let dir = std::env::temp_dir().join(format!("leafnotes-img-{}", new_id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("p.png");
        image::RgbaImage::from_pixel(8, 4, image::Rgba([1, 2, 3, 255])).save(&path).expect("png");
        let mut c = CacheState::default();
        let mut now = 0.0;
        for _ in 0..500 {
            c.request_image("p.png".into(), path.clone(), now);
            c.poll_images(&ctx, now);
            if c.textures.contains(&"p.png".to_string()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            now += 0.01;
        }
        let e = c.textures.peek(&"p.png".to_string()).expect("decoded");
        assert!(e.tex.is_some());
        assert_eq!(e.bytes, 8 * 4 * 4);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_request_nobody_repeats_is_dropped() {
        let ctx = egui::Context::default();
        let mut c = CacheState::default();
        // asked once and never again (the picture scrolled away): whatever the decode did, nothing stays pending
        c.request_image("gone.png".into(), PathBuf::from("/nonexistent/gone.png"), 0.0);
        std::thread::sleep(std::time::Duration::from_millis(100));
        c.poll_images(&ctx, 5.0);
        let loader = c.image_loader.as_ref().expect("loader");
        assert!(loader.pending.is_empty(), "finished or cancelled, never stuck");
        assert!(c.textures.is_empty(), "a file that doesn't exist is not remembered");
    }
}
