pub mod ai;
mod app;
mod audio;
mod biometric;
pub(crate) mod canvas;
mod chrome;
mod clip;
#[cfg(target_os = "android")]
mod droid;
mod export;
mod fields;
pub mod hw;
mod icons;
pub mod index;
mod locks;
pub mod math;
mod pointers;
pub mod rich;
mod settings;
mod share;
pub(crate) mod stylus;
mod sync_health;
mod transcribe;
mod updates;
mod vaultbak;
mod vector_pdf;
mod welcome;
// the keyboard bridge: the JNI glue is Android-only, the translation is tested everywhere
#[cfg(test)]
mod backup_tests;
#[cfg(test)]
mod crypto_kat_tests;
pub mod headless;
#[cfg(any(target_os = "android", test))]
mod ime;
// window insets and the soft keyboard as Android reports them, and when to show/hide it: the JNI glue is Android-only, the logic is tested everywhere
#[cfg(any(target_os = "android", test))]
mod insets;
#[cfg(test)]
mod manifest_tests;
#[cfg(test)]
mod migration_tests;
// the generator of those fixtures, compiled with the tests so it can't rot (it runs only from freeze.sh)
#[cfg(test)]
#[path = "../tools/fixtures/gen_fixture.rs"]
mod fixture_gen;
#[cfg(test)]
mod fixture_hook;
mod page_history;
/// The Android palm guard is plain logic; the desktop test build runs its unit tests from here.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../vendor/winit/src/platform_impl/android/palm.rs"]
mod palm_guard;
/// Recorded MotionEvent sequences replayed through the guard (src/palm_fixtures).
#[cfg(test)]
#[path = "palm_replay_tests.rs"]
mod palm_replay_tests;
mod safety;
mod saveworker;
#[cfg(any(target_os = "android", test))]
mod softkb;
pub(crate) mod state;

// The headless core lives in `leafnotes-core`; these re-exports keep every `crate::model::…` path working.
pub(crate) use icons::ti;
pub(crate) use leafnotes_core::i18n::tr;
pub use leafnotes_core::{attach, audio_sync, diag, i18n, jobs, leafbak, lru, model, storage, sync, tf, tfi, tiles, vault};
mod bg;
mod touch;
pub(crate) use bg::{bg, bg_handle, bg_with};
use state::*;
pub(crate) use touch::{TapExt, TOUCH_MIN};

/// Frames the window has drawn in a `--screenshot` run (none means the system isn't giving it any).
pub static SHOT_FRAMES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Files given on the command line, opened onto the page once the window is up.
pub static OPEN_AT_START: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
/// Android: something is pending, so the wake-up thread repaints the app regularly.
#[cfg(target_os = "android")]
static WAKE_FAST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Android: lifecycle flag so the wake-up thread exits cleanly when the activity stops.
#[cfg(target_os = "android")]
static ANDROID_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
mod keys;

use eframe::egui::{self, Color32, CornerRadius, Key, Modifiers, Pos2, Stroke as EStroke, Vec2};
use model::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

#[cfg(target_os = "android")]
pub use leafnotes_core::model::ANDROID_DATA;

const SETTINGS_FILE: &str = "ai-settings.json";
const PREFS_FILE: &str = "prefs.json";

pub(crate) fn c3(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}
pub(crate) fn c4(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}
/// The person's accent colour (teal unless changed in Settings).
static ACCENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x0F766E);
pub(crate) fn accent_base() -> Color32 {
    let v = ACCENT.load(std::sync::atomic::Ordering::Relaxed);
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// All tooltips go through `tip`: one without text would show as an empty bubble, so it's skipped.
pub(crate) trait Tip {
    fn tip(self, text: impl Into<egui::WidgetText>) -> Self;
}
impl Tip for egui::Response {
    fn tip(self, text: impl Into<egui::WidgetText>) -> Self {
        let text = text.into();
        let translated = tr(text.text()).to_string();
        if translated.trim().is_empty() {
            self
        } else if translated != text.text() {
            self.on_hover_text(translated)
        } else {
            self.on_hover_text(text)
        }
    }
}

pub(crate) fn accent(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        mix(accent_base(), Color32::WHITE, 0.45)
    } else {
        accent_base()
    }
}
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t)
}

/// Every window looks like Settings: a rounded card with a serif title.
#[allow(dead_code)]
pub(crate) fn window_frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::window(&ctx.global_style()).inner_margin(egui::Margin::same(16)).corner_radius(16)
}
#[allow(dead_code)]
pub(crate) fn window_title(t: impl Into<String>) -> egui::RichText {
    egui::RichText::new(t.into()).font(rich::serif(19.0))
}

pub const ACCENTS: [(&str, [u8; 3]); 6] = [
    ("Teal", [15, 118, 110]),
    ("Indigo", [67, 56, 202]),
    ("Coral", [214, 82, 62]),
    ("Forest", [21, 128, 61]),
    ("Plum", [147, 51, 134]),
    ("Slate", [51, 65, 85]),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum ZoomReq {
    By(f32),
    To(f32),
    FitWidth,
}

/// Which kind of input started the current gesture.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Input {
    Mouse,
    Finger,
    Pen,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Tab {
    Home,
    Insert,
    Draw,
    Ai,
    Study,
    View,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Tool {
    Type,
    Pen,
    Highlighter,
    Eraser,
    Lasso,
    Shape(Shape),
}

/// A formatting command from the ribbon, applied by the text note it targets.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Fmt {
    Wrap(&'static str),
    Prefix(&'static str),
    Heading(u8),
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Rewrite {
    Replace,
    Append,
}

/// How a chosen file goes onto the page.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Ins {
    Picture,
    Printout,
    Attach,
}

/// Settings that follow the person between sessions.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub(crate) struct Prefs {
    pub dark: bool,
    pub zoom: f32,
    pub show_nav: bool,
    pub show_ai: bool,
    pub ribbon_open: bool,
    pub pens: Vec<Pen>,
    pub pen: usize,
    pub stabilizer: f32,
    pub pressure_curve: f32,
    pub prompts: String,
    pub auto_backup: bool,
    pub last_backup: u64,
    pub snap_shapes: bool,
    pub snap_delay: f32,
    pub speed: f32,
    pub lock_after_min: u32,
    pub last_id: u64,
    pub views: HashMap<u64, [f32; 5]>,
    pub skip_version: String,
    pub last_page: HashMap<u64, u64>,
    pub recent_colors: Vec<[u8; 4]>,
    pub hl_color: [u8; 4],
    pub erase_partial: bool,
    pub eraser_size: f32,
    pub hl_width: f32,
    pub ink_ai: bool,
    pub last: (usize, usize, usize),
    pub follow_system: bool,
    pub accent: [u8; 3],
    pub note_size: f32,
    pub line: f32,
    pub serif: bool,
    pub new_paper: Paper,
    pub draw_mouse: bool,
    pub draw_finger: bool,
    pub pressure: bool,
    /// Draw the line a few milliseconds ahead of the pen (the display only).
    pub predict_ink: bool,
    pub straighten_hl: bool,
    pub scratch_out: bool,
    /// "Click empty paper to type": the person's own choice, or `None` if they never touched it (then the device decides, see
    /// `click_to_type`). Saved only once chosen, so a touch screen can start with it off while a mouse keeps it on.
    pub click_to_type_choice: Option<bool>,
    /// Read from settings files saved before the choice could be unset (they always wrote a plain on/off); `migrate` folds it in.
    #[serde(rename = "click_to_type", skip_serializing)]
    pub legacy_click_to_type: Option<bool>,
    pub auto_lists: bool,
    pub note_width: f32,
    pub favorites: Vec<u64>,
    pub recent: Vec<u64>,
    pub mic_ok: bool,
    pub pen_detect: bool,
    /// Palm rejection: milliseconds after the stylus last hovered or touched during which fingers are ignored (0 = only while it touches).
    pub palm_grace_ms: u32,
    /// A quick tap with two fingers undoes, with three redoes (on the page only).
    pub tap_undo: bool,
    pub lang: String,
    pub seen_version: String,
    pub high_contrast: bool,
    pub check_updates: bool,
    /// Touch screens (and short windows): one slim title row, no status bar, so the page gets the room.
    pub compact_chrome: bool,
    /// Compact chrome: the toolbar folds away after the first stroke or keystroke (the handle or the tab chip brings it back).
    pub ribbon_autohide: bool,
    /// Writing mode: every bar is hidden and the page fills the screen (a handle at the top brings them back).
    pub writing_mode: bool,
    /// Writing mode starts by itself after this many seconds of writing (0 = never).
    pub writing_auto_secs: u32,
    /// Where the last share from another app went (the share dialog starts there).
    pub share_dest: Option<share::Dest>,
    /// The left rail is folded down to icons.
    pub rail_collapsed: bool,
    /// The floating ink toolbar is on.
    pub ink_dock: bool,
    /// Which page edge it sits on.
    pub ink_dock_edge: chrome::ink_dock::Edge,
    /// It slides away while the pen writes.
    pub ink_autohide: bool,
    /// The capsule layout's tool bar sits at the bottom of the window (Apple Notes) instead of under the top bar.
    pub toolbar_bottom: bool,
    /// Five favourite pens: Bar 2 and the radial quick palette.
    pub pen_slots: chrome::pen_slots::Slots,
    /// Split view: the page shown beside the one in front (none: split view is off).
    pub split_with: Option<u64>,
    /// Split view: the share of the width the page in front takes (0.5 or 0.7, or wherever the divider was dragged).
    pub split_ratio: f32,
}

impl Prefs {
    /// Whether a tap or click on empty paper starts a note. An explicit choice always wins; otherwise a mouse clicks to type
    /// and a finger does not (it only drops focus), while a stylus tap still does. Notes still start from the Insert tab.
    pub(crate) fn click_to_type(&self, touch_ui: bool, stylus: bool) -> bool {
        self.click_to_type_choice.unwrap_or(!touch_ui || stylus)
    }

    /// Settings files from before the choice could be unset always held a plain `click_to_type`: `true` was the default
    /// and also what nearly everyone had, so it cannot show a choice; `false` can only have been chosen, and is kept.
    pub(crate) fn migrate(mut self) -> Self {
        if let Some(old) = self.legacy_click_to_type.take() {
            if self.click_to_type_choice.is_none() && !old {
                self.click_to_type_choice = Some(false);
            }
        }
        self
    }
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            dark: false,
            zoom: 1.0,
            show_nav: true,
            show_ai: false,
            ribbon_open: true,
            pens: default_pens(),
            pen: 0,
            stabilizer: 0.35,
            pressure_curve: 1.0,
            recent_colors: vec![],
            last_page: HashMap::new(),
            snap_shapes: true,
            snap_delay: 0.55,
            prompts: String::new(),
            auto_backup: true,
            last_backup: 0,
            speed: 1.0,
            lock_after_min: 10,
            skip_version: String::new(),
            last_id: 0,
            views: HashMap::new(),
            hl_color: [253, 224, 71, 120],
            erase_partial: true,
            eraser_size: 8.0,
            hl_width: 16.0,
            ink_ai: false,
            last: (0, 0, 0),
            follow_system: false,
            accent: [15, 118, 110],
            note_size: 15.0,
            line: 1.55,
            serif: true,
            new_paper: Paper::Plain,
            draw_mouse: false,
            draw_finger: false,
            pressure: true,
            predict_ink: true,
            straighten_hl: true,
            scratch_out: true,
            click_to_type_choice: None,
            legacy_click_to_type: None,
            auto_lists: true,
            note_width: 480.0,
            favorites: vec![],
            recent: vec![],
            mic_ok: false,
            pen_detect: false,
            palm_grace_ms: 500,
            tap_undo: true,
            lang: String::new(),
            seen_version: String::new(),
            high_contrast: false,
            check_updates: true,
            compact_chrome: true,
            ribbon_autohide: true,
            writing_mode: false,
            writing_auto_secs: 0,
            share_dest: None,
            rail_collapsed: false,
            ink_dock: true,
            ink_dock_edge: chrome::ink_dock::Edge::default(),
            ink_autohide: true,
            toolbar_bottom: false,
            pen_slots: chrome::pen_slots::default_slots(),
            split_with: None,
            split_ratio: 0.5,
        }
    }
}

/// A Google sign-in waiting for the browser: the address it opened, the result (refresh token, email), and where a pasted address goes.
pub(crate) type GoogleWait = (String, Receiver<Result<(String, String), String>>, std::sync::mpsc::Sender<String>);

/// The deck made from a page's notes (found again by this name to add more cards).
fn deck_name(title: &str) -> String {
    tf!("{title} — cards", title = title)
}

/// What copied ink puts on the clipboard (readable if pasted somewhere else), so Ctrl+V can paste it back.
const INK_MARK: &str = "(Leaf Notes drawing)";
fn is_ink_mark(t: &str) -> bool {
    let t = t.trim();
    t == INK_MARK || t == tr(INK_MARK)
}

/// `Page` has no `PartialEq`; its JSON is stable (no unordered maps inside).
pub(crate) fn same_page(a: &Page, b: &Page) -> bool {
    serde_json::to_vec(a).ok() == serde_json::to_vec(b).ok()
}

pub struct NotesApp {
    store: Store,
    st: St,
    nb: usize,
    sec: usize,
    pg: usize,
    screenshot: Option<PathBuf>,
    frames: u32,
    shot_requested: bool,
    shot_done: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(target_os = "android")]
    android: Option<android_activity::AndroidApp>,
    /// Android: when to show and hide the soft keyboard (focus changes, see softkb.rs).
    #[cfg(target_os = "android")]
    kb: softkb::Ctl,
    /// Android: the keyboard's composition state.
    #[cfg(target_os = "android")]
    ime: ime::Bridge,
    /// Android: the system bars were last drawn for a light (true) or dark app theme.
    #[cfg(target_os = "android")]
    bars_light: Option<bool>,
    /// Android: the system bars were last hidden (true) or shown (writing mode).
    #[cfg(target_os = "android")]
    immersive: Option<bool>,
    /// Android: which wake-up thread belongs to this app instance (0 = none started yet).
    #[cfg(target_os = "android")]
    ticker_gen: u32,
    /// Android: the notes were already written for the current pause (see `update`).
    #[cfg(target_os = "android")]
    bg_flushed: bool,
}

/// Set by the window-less drawing (`headless`): use only the fonts built into egui, never the machine's, so a
/// text-sized button has the same size on every computer and layout checks give the same numbers in CI.
pub(crate) static BUNDLED_FONTS_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Use the platform's own UI font (egui's as fallback), a bold face for **bold**, and math-capable fallbacks.
fn setup_fonts(ctx: &egui::Context) {
    if BUNDLED_FONTS_ONLY.load(std::sync::atomic::Ordering::Relaxed) {
        // egui's own fonts plus the icon font (bundled too), so window-less pictures show real icons, not boxes
        let mut defs = egui::FontDefinitions::default();
        icons::install(&mut defs);
        ctx.set_fonts(defs);
        rich::HAS_BOLD.store(false, std::sync::atomic::Ordering::Relaxed);
        rich::HAS_SERIF.store(false, std::sync::atomic::Ordering::Relaxed);
        return;
    }
    const REGULAR: &[&str] = &[
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "/system/fonts/Roboto-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/TTF/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
    ];
    const BOLD: &[&str] = &[
        "C:\\Windows\\Fonts\\segoeuib.ttf",
        "/system/fonts/Roboto-Bold.ttf",
        "/usr/share/fonts/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/TTF/NotoSans-Bold.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/google-noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    ];
    const MATH: &[&str] = &[
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "C:\\Windows\\Fonts\\seguisym.ttf",
        "/system/fonts/NotoSansSymbols-Regular-Subsetted.ttf",
    ];
    const MATH2: &[&str] = &[
        "/usr/share/fonts/noto/NotoSansMath-Regular.ttf",
        "/usr/share/fonts/TTF/NotoSansMath-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansMath-Regular.ttf",
        "C:\\Windows\\Fonts\\cambria.ttc",
        "/system/fonts/NotoSansMath-Regular.otf",
    ];
    let read = |paths: &[&str]| paths.iter().find_map(|p| std::fs::read(p).ok());
    let mut defs = egui::FontDefinitions::default();
    let mut prop = defs.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
    let add = |defs: &mut egui::FontDefinitions, name: &str, bytes: Vec<u8>| {
        defs.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
    };
    if let Some(b) = read(REGULAR) {
        add(&mut defs, "ui", b);
        prop.insert(0, "ui".into());
    }
    for (i, list) in [MATH, MATH2].iter().enumerate() {
        if let Some(b) = read(list) {
            let n = format!("math{i}");
            add(&mut defs, &n, b);
            prop.push(n);
        }
    }
    if let Some(b) = read(BOLD) {
        add(&mut defs, "bold", b);
        let mut fam = vec!["bold".to_string()];
        fam.extend(prop.iter().cloned());
        defs.families.insert(egui::FontFamily::Name("bold".into()), fam);
        rich::HAS_BOLD.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    const SERIF: &[&str] = &[
        "C:\\Windows\\Fonts\\georgia.ttf",
        "/system/fonts/NotoSerif-Regular.ttf",
        "/usr/share/fonts/noto/NotoSerif-Medium.ttf",
        "/usr/share/fonts/noto/NotoSerif-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSerif-Regular.ttf",
        "/usr/share/fonts/google-noto/NotoSerif-Regular.ttf",
        "/usr/share/fonts/TTF/DejaVuSerif.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
    ];
    if let Some(b) = read(SERIF) {
        add(&mut defs, "serif", b);
        let mut fam = vec!["serif".to_string()];
        fam.extend(prop.iter().cloned());
        defs.families.insert(egui::FontFamily::Name("serif".into()), fam);
        rich::HAS_SERIF.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    defs.families.insert(egui::FontFamily::Proportional, prop);
    icons::install(&mut defs);
    ctx.set_fonts(defs);
}

fn where_saved(path: &std::path::Path) -> String {
    if cfg!(target_os = "android") {
        "Downloads/Leaf Notes".into()
    } else {
        path.display().to_string()
    }
}

fn shared(path: &std::path::Path) {
    #[cfg(target_os = "android")]
    droid::share(path);
    let _ = path;
}

pub(crate) fn card(ui: &egui::Ui) -> egui::Frame {
    let v = ui.visuals();
    egui::Frame::new().fill(v.extreme_bg_color).corner_radius(14).stroke(v.widgets.noninteractive.bg_stroke).shadow(egui::Shadow {
        offset: [0, 2],
        blur: 14,
        spread: 0,
        color: Color32::from_black_alpha(if v.dark_mode { 70 } else { 14 }),
    })
}

pub(crate) fn apply_prefs(ctx: &egui::Context, p: &Prefs) {
    i18n::set(&p.lang);
    use std::sync::atomic::Ordering::Relaxed;
    ACCENT.store(u32::from_be_bytes([0, p.accent[0], p.accent[1], p.accent[2]]), Relaxed);
    rich::LINE_X100.store((p.line.clamp(1.2, 2.0) * 100.0) as u32, Relaxed);
    rich::USE_SERIF.store(p.serif, Relaxed);
    HIGH_CONTRAST.store(p.high_contrast, Relaxed);
    apply_theme(ctx, p.dark);
}

pub(crate) fn apply_theme(ctx: &egui::Context, dark: bool) {
    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    // the capsule layout's surfaces: ground, pane, bar and paper (see `chrome::palette`)
    let pal = chrome::palette(dark);
    if dark {
        v.panel_fill = pal.ground;
        v.window_fill = pal.paper;
        v.extreme_bg_color = pal.paper;
        v.faint_bg_color = Color32::from_rgb(45, 55, 50);
        v.code_bg_color = Color32::from_rgb(45, 55, 50);
        let a = mix(accent_base(), Color32::WHITE, 0.45);
        v.selection.bg_fill = mix(accent_base(), pal.ground, 0.55);
        v.selection.stroke = EStroke::new(1.0, a);
        v.hyperlink_color = a;
        v.widgets.hovered.weak_bg_fill = pal.hover;
        v.widgets.hovered.bg_stroke = EStroke::new(1.0, Color32::from_rgb(88, 104, 96));
        v.widgets.inactive.bg_fill = Color32::from_rgb(48, 58, 53);
        v.widgets.inactive.weak_bg_fill = Color32::from_rgb(46, 56, 51);
        v.widgets.noninteractive.bg_stroke = EStroke::new(1.0, Color32::from_rgb(62, 74, 68));
        v.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(214, 224, 218);
        v.widgets.inactive.fg_stroke.color = pal.text;
        v.weak_text_color = Some(pal.text2);
    } else {
        v.panel_fill = pal.ground;
        v.window_fill = Color32::WHITE;
        v.extreme_bg_color = Color32::WHITE;
        v.faint_bg_color = Color32::from_rgb(243, 247, 244);
        v.code_bg_color = Color32::from_rgb(240, 244, 241);
        v.selection.bg_fill = mix(accent_base(), Color32::WHITE, 0.82);
        v.selection.stroke = EStroke::new(1.0, accent_base());
        v.hyperlink_color = accent_base();
        v.widgets.hovered.weak_bg_fill = pal.hover;
        v.widgets.inactive.weak_bg_fill = Color32::from_rgb(236, 241, 237);
        v.widgets.noninteractive.bg_stroke = EStroke::new(1.0, Color32::from_rgb(221, 228, 223));
        v.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(38, 50, 44);
        v.widgets.inactive.fg_stroke.color = pal.text;
        v.weak_text_color = Some(pal.text2);
    }
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = CornerRadius::same(8);
    }
    v.widgets.inactive.bg_stroke = if dark { EStroke::new(1.0, Color32::from_rgb(62, 72, 74)) } else { EStroke::NONE };
    v.text_edit_bg_color = Some(if dark { Color32::from_rgb(30, 38, 34) } else { Color32::from_rgb(240, 244, 241) });
    v.window_corner_radius = CornerRadius::same(16);
    v.menu_corner_radius = CornerRadius::same(10);
    v.window_shadow = egui::Shadow { offset: [0, 10], blur: 32, spread: 0, color: Color32::from_black_alpha(if dark { 130 } else { 34 }) };
    v.popup_shadow = egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(if dark { 110 } else { 28 }) };
    v.window_stroke = EStroke::new(1.0, if dark { Color32::from_rgb(58, 70, 64) } else { Color32::from_rgb(221, 228, 223) });
    v.window_fill = v.extreme_bg_color;
    if HIGH_CONTRAST.load(std::sync::atomic::Ordering::Relaxed) {
        let (fg, weak, line) = if dark {
            (Color32::WHITE, Color32::from_gray(215), Color32::from_gray(160))
        } else {
            (Color32::BLACK, Color32::from_gray(45), Color32::from_gray(85))
        };
        v.override_text_color = Some(fg);
        v.weak_text_color = Some(weak);
        v.widgets.noninteractive.bg_stroke = EStroke::new(1.5, line);
        v.widgets.inactive.bg_stroke = EStroke::new(1.0, line);
        v.window_stroke = EStroke::new(1.5, line);
        v.selection.stroke = EStroke::new(2.0, v.selection.stroke.color);
    }
    ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
    ctx.set_visuals(v);
}

fn instance_lock() -> Result<Option<std::fs::File>, ()> {
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let Ok(f) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(".lock")) else {
        return Ok(None);
    };
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(std::fs::TryLockError::WouldBlock) => Err(()),
        Err(_) => Ok(None),
    }
}

/// Converted handwriting waiting for "replace", "keep both" or "cancel".
pub(crate) struct InkReview {
    pub math: bool,
    pub page: u64,
    pub strokes: Vec<u64>,
    pub at: [f32; 2],
    pub width: f32,
    pub text: String,
}

/// Ready-made pages: (name, paper, content in Markdown).
pub(crate) const TEMPLATES: [(&str, Paper, &str); 3] = [
    ("Lecture notes", Paper::Cornell, "## Key terms\n- \n\n## Notes\n\n\n## Questions\n- [ ] \n\n## Summary\n"),
    ("Problem set", Paper::Grid, "## Problems\n- [ ] 1.\n- [ ] 2.\n- [ ] 3.\n\n## Working\n"),
    ("Weekly plan", Paper::Plain, "## Monday\n- [ ] \n## Tuesday\n- [ ] \n## Wednesday\n- [ ] \n## Thursday\n- [ ] \n## Friday\n- [ ] \n## Weekend\n- [ ] \n"),
];

fn rec_marker(id: u64) -> PathBuf {
    data_dir().join("files").join(format!("{id}.rec.part"))
}

pub(crate) static HIGH_CONTRAST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Width threshold below which Nav and AI panes act as full-width drawers covering the canvas.
pub(crate) const DRAWER_COVER_W: f32 = 600.0;
/// Under this width (dp) the compact layout becomes the phone layout: title and page actions move into the title bar...
pub(crate) const PHONE_W: f32 = 600.0;
/// ...and under this height (a phone on its side, however wide).
pub(crate) const PHONE_LAND_H: f32 = 500.0;
/// How long the writing has to pause (seconds, after the last stroke ended or key was typed) before "Fold the toolbar while
/// writing" folds it. Longer than the lifts inside a line or between words (a few tenths of a second up to about a second,
/// which would have the toolbar blink away in the middle of a sentence), short enough that someone who has stopped to read
/// or think gets the whole page after a moment. A judgement call, not a measured value: tune it from the device run.
pub(crate) const RIBBON_FOLD_IDLE_SECS: f64 = 1.5;

impl NotesApp {
    pub fn new(cc: &eframe::CreationContext<'_>, screenshot: Option<PathBuf>) -> Self {
        setup_fonts(&cc.egui_ctx);
        let persist = screenshot.is_none();
        let instance = if persist { instance_lock() } else { Ok(None) };
        let (mut store, load_msg, store_ok) = if !persist {
            (sample(), None, false)
        } else {
            // Only the window that owns the notes folder replays a journal a crash left behind: a
            // second window must not touch files the first may be in the middle of saving.
            let loaded =
                if instance.is_ok() { storage::load_reporting(&data_dir()) } else { storage::load_read_only(&data_dir()).map(|l| (l, Default::default())) };
            match loaded {
                Ok((storage::Loaded::Fresh, _)) => (sample(), None, true),
                Ok((storage::Loaded::Store(s, damaged), rec)) if damaged.is_empty() => {
                    let note = rec.replayed().then(|| tf!("Leaf Notes closed unexpectedly last time. {n} unsaved change(s) were put back.", n = rec.txns));
                    (s, note, true)
                }
                Ok((storage::Loaded::Store(s, damaged), _)) => (
                    s,
                    Some(tfi!(
                        icons::WARNING,
                        "{n} page(s) couldn't be read and are shown empty: {list}. Older versions are in page menu › Page history.",
                        n = damaged.len(),
                        list = damaged.join(", ")
                    )),
                    true,
                ),
                Err(e) => (
                    sample(),
                    Some(tfi!(
                        icons::WARNING,
                        "Your notes couldn't be read ({e}). Nothing will be saved until this is fixed, so your files stay untouched.",
                        e = e
                    )),
                    false,
                ),
            }
        };
        model::rekey_study(&mut store);
        #[cfg(target_os = "android")]
        if persist {
            let _ = std::fs::remove_dir_all(data_dir().join("exports"));
        }
        // decrypted copies of locked-section attachments made for other apps never outlive a session
        if persist && instance.is_ok() {
            attach::clear_opened();
        }
        let (load_msg, store_ok) = if instance.is_err() {
            (Some(ti(icons::WARNING, "Leaf Notes is already open in another window. This window shows your notes but doesn't save them.").to_string()), false)
        } else {
            (load_msg, store_ok)
        };
        let mut ai: ai::AiSettings = if persist { load(SETTINGS_FILE).unwrap_or_default() } else { ai::AiSettings::default() };
        let fresh_install = persist && !data_dir().join(PREFS_FILE).exists() && !data_dir().join(storage::LIBRARY).exists();
        let p: Prefs = if persist { load::<Prefs>(PREFS_FILE).map(Prefs::migrate).unwrap_or_default() } else { Prefs::default() };
        let mut sync: sync::SyncSettings = if persist { load(sync::SYNC_FILE).unwrap_or_default() } else { Default::default() };
        if persist {
            ai.load_keys();
            keys::load("webdav-password", &mut sync.password);
            keys::load("google-token", &mut sync.google_token);
        }
        apply_prefs(&cc.egui_ctx, &p);
        cc.egui_ctx.all_styles_mut(|s| {
            s.spacing.item_spacing = Vec2::new(8.0, 6.0);
            s.spacing.button_padding = Vec2::new(10.0, 5.0);
            s.spacing.menu_margin = egui::Margin::same(8);
            s.spacing.interact_size.y = 26.0;
            s.spacing.window_margin = egui::Margin::same(16);
        });
        if (p.zoom - 1.0).abs() > 0.01 {
            cc.egui_ctx.set_zoom_factor(p.zoom.clamp(0.6, 2.5));
        }
        let (nb, sec, pg) = p.last;
        let st = St {
            ai,
            p,
            tab: Tab::Home,
            modals: ModalStack::default(),
            canvas: CanvasState::default(),
            nav: NavState::default(),
            jobs: JobsState::default(),
            audio: AudioState::default(),
            sync_st: SyncState::new(sync),
            locks: LockState::new(),
            cache: CacheState::default(),
            focus: None,
            undo: vec![],
            redo: vec![],
            dirty: false,
            since_save: 0.0,
            prev_t: 0.0,
            status: String::new(),
            status_age: 0.0,
            save_worker: (persist && store_ok).then(saveworker::SaveWorker::start),
            index: index::Index::load(persist && store_ok),
            full_save: true,
            full_at: 0.0,
            instance: instance.ok().flatten(),
            bars: [0.0; 4],
            kb: 0.0,
            picking_since: -1e9,
            opened_args: false,
            theme_dirty: false,
            persist: persist && store_ok,
        };
        let mut app = NotesApp {
            store,
            st,
            nb,
            sec,
            pg,
            screenshot,
            frames: 0,
            shot_requested: false,
            shot_done: Default::default(),
            #[cfg(target_os = "android")]
            android: None,
            #[cfg(target_os = "android")]
            kb: softkb::Ctl::default(),
            #[cfg(target_os = "android")]
            ime: ime::Bridge::default(),
            #[cfg(target_os = "android")]
            bars_light: None,
            #[cfg(target_os = "android")]
            immersive: None,
            #[cfg(target_os = "android")]
            ticker_gen: 0,
            #[cfg(target_os = "android")]
            bg_flushed: false,
        };
        app.clamp();
        #[cfg(target_os = "android")]
        droid_log(&format!(
            "notes loaded: {} notebook(s), {} page(s)",
            app.store.notebooks.len(),
            app.store.notebooks.iter().flat_map(|n| &n.sections).map(|s| s.pages.len()).sum::<usize>()
        ));
        app.st.dirty = app.st.persist;
        if let Some(m) = load_msg {
            app.st.say(m);
            app.st.status_age = -50.0;
        }
        app.st.audio.speed = app.st.p.speed.clamp(0.5, 2.0);
        if let Some((a, b, c)) = app.locate(app.st.p.last_id) {
            (app.nb, app.sec, app.pg) = (a, b, c);
        }
        for (id, v) in app.st.p.views.clone() {
            app.st.canvas.views.insert(id, egui::Rect::from_min_size(Pos2::new(v[0], v[1]), Vec2::new(v[2], v[3])));
            app.st.canvas.scales.insert(id, v[4].clamp(0.3, 4.0));
        }
        if app.st.persist {
            app.recover_recordings();
            app.greet(fresh_install);
            welcome::install_crash_hook();
            if let Some(path) = welcome::crash_reports().into_iter().next() {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                app.st.modals.push(ActiveModal::Crash { path, text });
            }
        }
        if app.st.persist && app.st.p.check_updates {
            app.st.jobs.update_rx = Some(updates::check(welcome::VERSION, app.st.p.skip_version.clone()));
        }
        if !persist {
            app.st.canvas.last_text = app.page().blocks.get(1).map(|b| b.id);
            app.st.jobs.ai_log = vec![
                (false, "Summarize this page".into()),
                (true, "**Fourier series** in three points:\n- Periodic signals are sums of sines and cosines\n- Coefficients: $a_n = \\frac{2}{T}\\int_0^T f(t)\\cos(n\\omega t)\\,dt$\n- A square wave uses only odd harmonics".into()),
            ];
        }
        app
    }

    #[cfg(target_os = "android")]
    pub fn with_android(mut self, app: android_activity::AndroidApp) -> Self {
        self.android = Some(app);
        self
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    if let Some(p) = app.internal_data_path() {
        let _ = ANDROID_DATA.set(p);
    }
    ANDROID_ACTIVE.store(true, std::sync::atomic::Ordering::Release);
    audio::set_activity(app.activity_as_ptr());
    // the core crate can't see the JNI bridge: it asks this function for the system language
    leafnotes_core::i18n::set_system_language_source(droid::language);
    droid_log("android_main: start");
    let options = eframe::NativeOptions { android_app: Some(app.clone()), ..Default::default() };
    // Returns once the activity is destroyed (winit leaves its loop on MainEvent::Destroy, eframe saves in on_exit and
    // drops the app). Android is waiting for exactly that in onDestroy: never block before returning from here.
    // The process outlives the activity, so the next activity runs android_main again in the same process.
    let r = eframe::run_native(
        "Leaf Notes",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.add_plugin(clip::Bridge::default());
            Ok(Box::new(NotesApp::new(cc, None).with_android(app)))
        }),
    );
    ANDROID_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
    audio::clear_activity();
    match r {
        Ok(()) => droid_log("android_main: done"),
        Err(e) => droid_log(&format!("android_main: the event loop ended with an error: {e}")),
    }
}

/// Android: a line in logcat (tag RustStdoutStderr, forwarded by android-activity) for lifecycle and save events.
#[cfg(target_os = "android")]
fn droid_log(msg: &str) {
    eprintln!("LeafNotes: {msg}");
}
