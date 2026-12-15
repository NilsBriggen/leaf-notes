//! The page: title, paper, free-placed notes, ink layer, deck editor, and audio bar.

mod audio_bar;
mod audio_pill;
mod blocks;
pub(crate) mod brush;
mod deck;
pub(crate) mod gestures;
mod ink;
pub(crate) mod ink_style;
pub(crate) mod lasso;
pub(crate) mod paper;
mod popup;
pub(crate) mod predict;
pub(crate) mod ruler;
pub(crate) mod scrubber;
pub(crate) mod shapes;
pub(crate) mod split;
pub(crate) mod taper;

pub(crate) use audio_bar::{audio_bar, jump_to, jump_to_target, playback_moment};
pub(crate) use audio_pill::{audio_pill, recording_pill};
pub(crate) use blocks::{block_ui, BlockAction};
pub(crate) use deck::deck_view;
pub(crate) use ink::{ink_input, paint_prediction, paint_stroke, paint_stroke_as, selection_bounds, selection_handles, trail};
pub(crate) use popup::Popup;

use crate::chrome::format_date;
use crate::*;
use eframe::egui::{Align2, FontId, Rect, RichText, Sense};

pub(crate) enum PageAction {
    Export,
    Copy,
    Delete,
    Duplicate,
    History,
    Unlock(String),
    Go(usize, usize, usize),
    Nav(bool),
    ToggleFav,
    Study,
    Pdf(bool),
    /// The page as a picture on A4 pages (screen capture).
    PdfPicture,
    Retitled(String),
    /// Hide every bar (writing mode).
    Writing,
    /// Show this page beside the one in front (split view).
    Beside(u64),
    /// Flashcards from this page: the Study pack.
    StudyPack,
}

/// The headings (and printout page starts) of a page as `(y, text)`, top to bottom.
pub(crate) fn outline(page: &Page) -> Vec<(f32, String)> {
    let mut heads: Vec<(f32, String)> = page
        .blocks
        .iter()
        .flat_map(|b| match &b.kind {
            Kind::Text { text, heading } if *heading > 0 => {
                vec![(b.pos[1], text.lines().next().unwrap_or("").to_string())]
            }
            Kind::Text { text, .. } => text
                .lines()
                .enumerate()
                .filter(|(_, l)| matches!(rich::classify(l).0, rich::LineKind::Heading(_)))
                .map(|(i, l)| (b.pos[1] + i as f32 * 22.0, l.trim_start_matches(['#', ' ']).to_string()))
                .collect(),
            Kind::Image { file } => printout_page_num(file).map(|n| vec![(b.pos[1] + 30.0, tf!("Page {n}", n = n))]).unwrap_or_default(),
            _ => vec![],
        })
        .filter(|(_, t)| !t.trim().is_empty())
        .collect();
    heads.sort_by(|a, b| a.0.total_cmp(&b.0));
    heads
}

/// The entries of the outline menu: pick one to scroll the page to that heading.
pub(crate) fn outline_items(ui: &mut egui::Ui, page_id: u64, heads: &[(f32, String)], st: &mut St) {
    ui.label(RichText::new(tr("ON THIS PAGE")).size(10.5).weak());
    for (y, t) in heads {
        if ui.button(t).clicked() {
            let v = st.canvas.views.get(&page_id).copied().unwrap_or(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0)));
            st.canvas.views.insert(page_id, v.translate(Vec2::new(-v.left(), y - 30.0 - v.top())));
            ui.close();
        }
    }
}

/// The page actions menu (duplicate, history, export, delete…). `linked_from` adds the pages that link here
/// (the compact layout has no room for that row under the title).
pub(crate) fn page_menu(ui: &mut egui::Ui, page: &Page, st: &mut St, linked_from: &[(String, (usize, usize, usize))]) -> Option<PageAction> {
    let mut action = None;
    if !linked_from.is_empty() {
        ui.label(RichText::new(ti(icons::ARROW_LEFT, "Linked from")).size(10.5).weak());
        for (title, at) in linked_from {
            let t = if title.trim().is_empty() { tr("Untitled page") } else { title.as_str() };
            if ui.button(t).clicked() {
                action = Some(PageAction::Go(at.0, at.1, at.2));
                ui.close();
            }
        }
        ui.separator();
    }
    if ui.button(ti(icons::COPY, "Duplicate page")).clicked() {
        action = Some(PageAction::Duplicate);
        ui.close();
    }
    if ui.button(ti(icons::CLOCK, "Page history…")).clicked() {
        action = Some(PageAction::History);
        ui.close();
    }
    if ui.button(ti(icons::COPY, "Copy as Markdown")).clicked() {
        action = Some(PageAction::Copy);
        ui.close();
    }
    if crate::export::printout_source(page, &|id| st.canvas.heights.get(&id).copied()).is_some() {
        if ui.button(ti(icons::DOWNLOAD, "Export printout with notes (PDF)…")).tip("The original PDF pages, with your ink and typed notes on top").clicked() {
            action = Some(PageAction::Pdf(false));
            ui.close();
        }
        if ui
            .button(ti(icons::DOWNLOAD, "Export whole page as PDF…"))
            .tip("Crisp vector ink and real text, with the imported PDF pages' own text kept")
            .clicked()
        {
            action = Some(PageAction::Pdf(true));
            ui.close();
        }
    } else if ui.button(ti(icons::DOWNLOAD, "Export as PDF…")).tip("Crisp vector ink and real text, with the title, on A4 pages").clicked() {
        action = Some(PageAction::Pdf(true));
        ui.close();
    }
    if ui
        .button(ti(icons::DOWNLOAD, "Export as picture (PDF)…"))
        .tip("A picture of the page as it looks on screen, on A4 pages (keeps maths and every alphabet)")
        .clicked()
    {
        action = Some(PageAction::PdfPicture);
        ui.close();
    }
    if ui.button(ti(icons::EXPORT, "Export as Markdown…")).clicked() {
        action = Some(PageAction::Export);
        ui.close();
    }
    if page.kind == PageKind::Deck && ui.button(ti(icons::PLAY, "Study this deck")).clicked() {
        action = Some(PageAction::Study);
        ui.close();
    }
    if page.kind == PageKind::Notes
        && ui.button(ti(icons::STACK, "Study pack…")).tip("Flashcards from this page's star flags and notes, as a deck or for Anki").clicked()
    {
        action = Some(PageAction::StudyPack);
        ui.close();
    }
    if page.kind == PageKind::Notes {
        ui.separator();
        ui.menu_button(ti(icons::SQUARES_FOUR, "Page background"), |ui| {
            for (p, icon, name) in PAPERS {
                if ui.selectable_label(page.paper == p, format!("{icon}  {}", tr(name))).clicked() {
                    st.canvas.dock.paper_pick = Some(p);
                    ui.close();
                }
            }
        });
        ui.menu_button(ti(icons::FIT_WIDTH, "Zoom"), |ui| {
            for (label, z) in
                [("Zoom in", ZoomReq::By(1.25)), ("Zoom out", ZoomReq::By(1.0 / 1.25)), ("Actual size", ZoomReq::To(1.0)), ("Fit width", ZoomReq::FitWidth)]
            {
                if ui.button(tr(label)).clicked() {
                    st.canvas.zoom_req = Some(z);
                    ui.close();
                }
            }
        });
    }
    if ui
        .button(ti(icons::FOCUS, "Writing mode"))
        .tip("Hide every bar and write on the full screen (Esc, F11 or the handle at the top brings them back)")
        .clicked()
    {
        action = Some(PageAction::Writing);
        ui.close();
    }
    ui.separator();
    if ui.button(RichText::new(ti(icons::TRASH, "Delete page")).color(crate::chrome::danger_color(ui))).clicked() {
        action = Some(PageAction::Delete);
        ui.close();
    }
    action
}

/// Whole-page PDF export in progress: the page is shown tile by tile at a fixed zoom and each
/// tile is photographed (so the PDF looks exactly like the page, maths and all).
pub(crate) struct Capture {
    pub page: u64,
    pub content: Rect,
    pub k: u32,
    pub tiles: Vec<image::RgbaImage>,
    pub wait: u8,
    pub rx: Option<std::sync::mpsc::Receiver<std::sync::Arc<egui::ColorImage>>>,
    pub path: std::path::PathBuf,
    pub title: String,
    pub keep: (bool, bool, bool),
    pub view: Option<Rect>,
    /// the page zoom before the capture, put back afterwards
    pub scale: Option<f32>,
}

impl Capture {
    /// Tile size in page units for a viewport of `avail` points: as wide as the content, up to 2× zoom.
    pub(crate) fn scale(&self, avail: Vec2) -> f32 {
        (avail.x / self.content.width()).clamp(0.4, 2.0)
    }
    pub fn done(&self) -> bool {
        self.wait == u8::MAX
    }
}

/// What a block of the page is called in the accessibility tree: what sits inside one is page content (drawn at
/// the page's zoom), not chrome.
pub(crate) const PAGE_BLOCK: &str = "Page block";

/// True if `file` is a rendered PDF printout page (`<stem>-page<N>.png`).
pub(crate) fn printout_page_num(file: &str) -> Option<u32> {
    file.strip_suffix(".png").and_then(|f| f.rsplit_once("-page")).and_then(|(_, n)| n.parse::<u32>().ok())
}

/// The page's own buttons, laid out right to left: the page menu, the outline (two headings or more) and the star.
fn head_buttons(ui: &mut egui::Ui, page: &mut Page, st: &mut St, backlinks: &[(String, (usize, usize, usize))], fav: bool) -> Option<PageAction> {
    let mut action = None;
    let v2 = st.nav.v2 && !st.p.writing_mode;
    let btn = |ui: &mut egui::Ui, icon: &str, size: f32, col: Option<Color32>, tip: &str| -> egui::Response {
        if v2 {
            let r = crate::chrome::cap_btn(ui, if col.is_some() { "" } else { icon }, tip, false);
            if let Some(c) = col {
                ui.painter().text(r.rect.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(20.0), c);
            }
            r
        } else {
            ui.add(crate::touch::button(RichText::new(icon).size(size).color(col.unwrap_or(ui.visuals().text_color()))).frame_when_inactive(false)).tip(tip)
        }
    };
    let m = btn(ui, icons::MORE, 18.0, None, "Page actions");
    let heads = outline(page);
    if heads.len() >= 2 {
        let o = btn(ui, icons::MENU, 16.0, None, "Outline — jump to a heading");
        egui::Popup::menu(&o).show(|ui| outline_items(ui, page.id, &heads, st));
    }
    let star_col = if fav {
        Color32::from_rgb(202, 138, 4)
    } else if v2 {
        crate::chrome::pal(ui).text
    } else {
        ui.visuals().weak_text_color()
    };
    let star =
        btn(ui, if fav { icons::STAR_FILL } else { icons::STAR }, 18.0, Some(star_col), if fav { "Remove from favourites" } else { "Add to favourites" });
    if star.clicked() {
        action = Some(PageAction::ToggleFav);
    }
    egui::Popup::menu(&m).show(|ui| {
        let more: &[(String, (usize, usize, usize))] = if st.nav.compact || st.p.writing_mode { backlinks } else { &[] };
        if let Some(a) = page_menu(ui, page, st, more) {
            action = Some(a);
        }
    });
    action
}

pub(crate) fn page_view(
    ui: &mut egui::Ui,
    page: &mut Page,
    st: &mut St,
    crumb: &str,
    backlinks: &[(String, (usize, usize, usize))],
    fav: bool,
    study: &std::collections::HashMap<String, CardState>,
) -> Option<PageAction> {
    let mut action = None;
    let v2 = st.nav.v2 && !st.p.writing_mode;
    let edge = |shown: bool| if shown || v2 { 0 } else { 14 };
    let touch = st.nav.touch_ui;
    let ml: i8 = if v2 {
        44
    } else if st.nav.narrow {
        20
    } else {
        40
    };
    crate::card(ui)
        .inner_margin(egui::Margin {
            left: ml,
            right: if v2 { 16 } else { 12 },
            top: if v2 {
                6
            } else if touch {
                8
            } else {
                10
            },
            bottom: 0,
        })
        .outer_margin(egui::Margin { left: edge(st.p.show_nav), right: edge(st.p.show_ai), top: 0, bottom: if v2 { 0 } else { 6 } })
        .show(ui, |ui| {
            let head_top = ui.cursor().top();
            // Phone layout: the title lives in the title bar (and the page actions in its menu), so no header here.
            let head = !(st.canvas.typing_kb && page.kind == PageKind::Notes) && !st.nav.phone;
            if head && v2 {
                // the capsule layout: the date, links and page buttons sit on the title's row (below)
            } else if head && !((st.nav.compact || st.p.writing_mode) && page.kind != PageKind::Locked) {
                ui.horizontal_wrapped(|ui| {
                    if !touch {
                        if !st.nav.nav_back.is_empty()
                            && ui
                                .add(crate::touch::button(RichText::new(icons::CARET_LEFT).size(12.0)).frame_when_inactive(false))
                                .tip("Back to the page before (Alt+←)")
                                .clicked()
                        {
                            action = Some(PageAction::Nav(true));
                        }
                        if !st.nav.nav_fwd.is_empty()
                            && ui
                                .add(crate::touch::button(RichText::new(icons::CARET_RIGHT).size(12.0)).frame_when_inactive(false))
                                .tip("Forward (Alt+→)")
                                .clicked()
                        {
                            action = Some(PageAction::Nav(false));
                        }
                    }
                    ui.add(egui::Label::new(RichText::new(crumb.to_uppercase()).size(10.5).color(accent(ui)).extra_letter_spacing(1.2)).truncate());
                    if page.kind == PageKind::Locked {
                        return;
                    }
                    if !touch {
                        ui.label(RichText::new(format!("·  {}", format_date(page.created, true))).size(11.0).weak());
                    }
                    if !backlinks.is_empty() {
                        ui.add_space(10.0);
                        ui.label(RichText::new(ti(icons::ARROW_LEFT, "Linked from")).size(11.0).weak());
                        for (title, at) in backlinks {
                            let t = if title.trim().is_empty() { tr("Untitled page") } else { title.as_str() };
                            if ui
                                .add(crate::touch::button(RichText::new(t).size(11.0).color(accent(ui))).corner_radius(9).min_tap(Vec2::new(0.0, 18.0)))
                                .clicked()
                            {
                                action = Some(PageAction::Go(at.0, at.1, at.2));
                            }
                        }
                    }
                });
            }
            if page.kind == PageKind::Locked {
                if let Some(pw) = locked_view(ui, st) {
                    action = Some(PageAction::Unlock(pw));
                }
                ui.set_min_size(ui.available_size());
                return;
            }
            if head {
                ui.horizontal(|ui| {
                    if v2 {
                        // one 48 dp row: the title sits on the same centre line as the date, star and page menu
                        ui.set_min_height(crate::chrome::CAP_H);
                    }
                    let size = if v2 {
                        26.0
                    } else if touch {
                        20.0
                    } else {
                        24.0
                    };
                    // the capsule layout keeps the title to the 620 dp reading measure; it wraps rather than run under the buttons
                    let w = if v2 { (ui.available_width() - 250.0).clamp(200.0, 620.0) } else { (ui.available_width() - 110.0).clamp(160.0, 680.0) };
                    let title_edit = egui::TextEdit::multiline(&mut page.title)
                        .desired_rows(1)
                        .id(egui::Id::unique("page-title"))
                        .font(rich::serif(size))
                        .text_color(ui.visuals().strong_text_color())
                        .frame(egui::Frame::NONE)
                        .hint_text(RichText::new(tr("Untitled page")).font(rich::serif(size)))
                        .desired_width(w)
                        .margin(egui::Margin::symmetric(0, if touch && !v2 { 9 } else { 0 }))
                        .min_tap(Vec2::ZERO);
                    let r = if v2 {
                        // centred on the 48 dp row a serif title sits high (its box has room for descenders):
                        // 4 dp lower lines its capitals up with the centre of the date, the star and the page menu
                        ui.vertical(|ui| {
                            ui.add_space(8.0);
                            ui.add(title_edit)
                        })
                        .inner
                    } else {
                        ui.add(title_edit)
                    };
                    if st.nav.focus_id == Some(r.id) {
                        r.request_focus();
                        st.nav.focus_id = None;
                    }
                    if r.changed() {
                        st.dirty = true;
                        st.cache.derived_dirty = true;
                    }
                    if r.gained_focus() {
                        st.nav.title_was = Some(page.title.clone());
                    }
                    if r.lost_focus() {
                        if let Some(old) = st.nav.title_was.take().filter(|o| o.trim() != page.title.trim()) {
                            action = Some(PageAction::Retitled(old));
                        }
                    }
                    let enter = page.title.contains('\n');
                    if enter {
                        page.title.retain(|c| c != '\n' && c != '\r');
                        r.surrender_focus();
                    }
                    if enter && page.blocks.is_empty() {
                        let b = block(24.0, 8.0, st.p.note_width, Kind::Text { text: String::new(), heading: 0 });
                        st.nav.focus_id = Some(egui::Id::unique(("ed", b.id)));
                        st.canvas.editing = Some(b.id);
                        page.blocks.push(b);
                    }
                    if !v2 {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if let Some(a) = head_buttons(ui, page, st, backlinks, fav) {
                                action = Some(a);
                            }
                        });
                    } else {
                        // right to left: the page's buttons, what links here, when it was made
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            if let Some(a) = head_buttons(ui, page, st, backlinks, fav) {
                                action = Some(a);
                            }
                            let p = crate::chrome::pal(ui);
                            if !backlinks.is_empty() {
                                let r = crate::chrome::cap_btn(ui, icons::LINK, "Linked from", false);
                                // how many pages link here, on the button
                                let n = backlinks.len().min(99).to_string();
                                let g = ui.painter().layout_no_wrap(n, crate::chrome::bold(10.0), Color32::WHITE);
                                let badge = Rect::from_center_size(r.rect.center() + Vec2::new(10.0, -10.0), Vec2::new((g.size().x + 8.0).max(16.0), 16.0));
                                ui.painter().rect_filled(badge, 8.0, accent_base());
                                ui.painter().galley(badge.center() - g.size() / 2.0, g, Color32::WHITE);
                                let rows = st.cache.backlink_rows.clone();
                                egui::Popup::menu(&r).show(|ui| match crate::chrome::backlinks::backlinks_panel(ui, &rows, &page.title) {
                                    Some(crate::chrome::backlinks::BacklinkAction::Open(at)) => {
                                        action = Some(PageAction::Go(at.0, at.1, at.2));
                                        ui.close();
                                    }
                                    Some(crate::chrome::backlinks::BacklinkAction::Beside(id)) => {
                                        action = Some(PageAction::Beside(id));
                                        ui.close();
                                    }
                                    None => {}
                                });
                            }
                            ui.add_space(8.0);
                            ui.label(RichText::new(crate::chrome::panes::when(page.created, crate::now_secs())).size(13.0).color(p.text2));
                        });
                    }
                });
            }
            if page.kind == PageKind::Deck {
                ui.add_space(14.0);
                if deck_view(ui, page, st, study) {
                    action = Some(PageAction::Study);
                }
                return;
            }
            audio_bar(ui, page, st);
            ui.add_space(if st.nav.compact || st.p.writing_mode { 2.0 } else { 6.0 });
            let (y, full) = (ui.cursor().top(), ui.max_rect());
            ui.painter().hline((full.left() - ml as f32)..=(full.right() + 12.0), y, EStroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color));
            ui.add_space(1.0);
            let head = Rect::from_x_y_ranges((full.left() - ml as f32)..=(full.right() + 12.0), head_top..=y);
            if (st.canvas.input != Input::Mouse || st.p.draw_mouse)
                && matches!(st.canvas.tool, Tool::Pen | Tool::Highlighter | Tool::Shape(_))
                && !ui.ctx().egui_is_using_pointer()
                && !egui::Popup::is_any_open(ui.ctx())
                && ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary) && i.pointer.press_origin().is_some_and(|p| head.contains(p)))
            {
                st.say("The page title is up here. Ink goes on the paper below the line.");
            }
            let r = ui.available_rect_before_wrap();
            // the ink replay strip sits under the paper when the page has a timeline (timed ink or a recording)
            let strip =
                page.kind == PageKind::Notes && st.canvas.capture.is_none() && !st.nav.phone && r.height() > 240.0 && scrubber::timeline(page, 8).is_some();
            let strip_h = if strip { scrubber::STRIP_H + 4.0 } else { 0.0 };
            st.canvas.strip_h = strip_h;
            if !strip && st.canvas.replay.is_some_and(|(id, _)| id == page.id) {
                st.canvas.replay = None;
            }
            let mut sheet = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(Rect::from_min_max(Pos2::new(r.left() - ml as f32, r.top()), Pos2::new(r.right() + 12.0, r.bottom() - 10.0 - strip_h))),
            );
            ui.advance_cursor_after_rect(r);
            if strip {
                let sr = Rect::from_min_max(Pos2::new(r.left() - ml as f32 + 8.0, r.bottom() - 6.0 - strip_h), Pos2::new(r.right() + 4.0, r.bottom() - 10.0));
                if let Some(scrubber::StripAction::ScrollTo(y)) = scrubber::replay_strip(ui, sr, page, st) {
                    if let Some(v) = st.canvas.views.get(&page.id).copied() {
                        st.canvas.views.insert(page.id, v.translate(Vec2::new(0.0, (y - 60.0).max(0.0) - v.top())));
                    }
                }
            }
            let ui = &mut sheet;
            let avail = ui.available_size();
            let outer = Rect::from_min_size(ui.cursor().min, avail);
            st.canvas.rect = Some(outer);
            st.canvas.sheet = outer;
            let mut view = st.canvas.views.get(&page.id).copied().unwrap_or(Rect::from_min_size(Pos2::ZERO, avail));
            let content_right =
                page.blocks.iter().map(|b| b.pos[0] + b.width).chain(page.strokes.iter().flat_map(|s| s.points.iter().map(|p| p[0]))).fold(0.0, f32::max);
            let mut scale = st.canvas.scales.get(&page.id).copied().unwrap_or_else(|| {
                if avail.x < 600.0 && content_right > avail.x - 12.0 {
                    (avail.x / (content_right + 16.0)).clamp(0.42, 1.0)
                } else {
                    1.0
                }
            });
            // On narrow desktop/tablet (600..1000 px), auto-fit canvas zoom when Nav squeezes avail.x below content width,
            // and restore the prior zoom once Nav closes so 2-column pages aren't hard-clipped.
            let nav_squeezed = st.nav.narrow && st.p.show_nav && avail.x >= 120.0 && content_right > avail.x - 12.0;
            if nav_squeezed {
                let fit = (avail.x / (content_right + 16.0)).clamp(0.42, 1.0);
                if st.canvas.pre_nav_scale.is_none() && scale > fit + 0.02 {
                    st.canvas.pre_nav_scale = Some((page.id, scale));
                    scale = fit;
                }
            } else if let Some((pid, prev)) = st.canvas.pre_nav_scale.take() {
                if pid == page.id {
                    scale = prev;
                }
            }
            if let Some(c) = st.canvas.capture.as_mut().filter(|c| c.page == page.id && !c.done()) {
                let s = c.scale(avail);
                let th = avail.y / s;
                view = Rect::from_min_size(Pos2::new(c.content.left(), c.content.top() + c.k as f32 * th), avail / s);
                scale = s;
                st.canvas.pan = Vec2::ZERO;
                st.canvas.zoom_req = None;
                let ctx = ui.ctx().clone();
                let mut capture_failed = false;
                let recv = c.rx.as_ref().map(|rx| rx.try_recv());
                if let Some(Ok(img)) = recv {
                    let ppp = ctx.pixels_per_point();
                    let remaining = (c.content.bottom() - view.top()) * s;
                    let crop = Rect::from_min_size(outer.min, Vec2::new(outer.width(), outer.height().min(remaining)));
                    let (x0, y0) = ((crop.left() * ppp).max(0.0) as u32, (crop.top() * ppp).max(0.0) as u32);
                    let (w, h) = (
                        ((crop.width() * ppp).max(0.0) as u32).min((img.size[0] as u32).saturating_sub(x0)),
                        ((crop.height() * ppp).max(0.0) as u32).min((img.size[1] as u32).saturating_sub(y0)),
                    );
                    let full = image::RgbaImage::from_raw(img.size[0] as u32, img.size[1] as u32, img.as_raw().to_vec());
                    if let Some(full) = full {
                        if w > 0 && h > 0 {
                            c.tiles.push(image::imageops::crop_imm(&full, x0, y0, w, h).to_image());
                        }
                    }
                    c.rx = None;
                    c.wait = 0;
                    c.k += 1;
                    if c.content.top() + c.k as f32 * th >= c.content.bottom() {
                        c.wait = u8::MAX;
                    }
                } else if matches!(recv, Some(Err(std::sync::mpsc::TryRecvError::Disconnected))) {
                    capture_failed = true;
                } else if c.rx.is_none() {
                    c.wait += 1;
                    if c.wait > 3 {
                        let (tx, rx) = std::sync::mpsc::channel();
                        ctx.request_screenshot(move |img| {
                            let _ = tx.send(img);
                        });
                        c.rx = Some(rx);
                    }
                }
                if capture_failed {
                    if let Some(c) = st.canvas.capture.take() {
                        (st.p.show_nav, st.p.show_ai, st.p.ribbon_open) = c.keep;
                        if let Some(v) = c.view {
                            st.canvas.views.insert(c.page, v);
                        }
                        match c.scale {
                            Some(sc) => {
                                st.canvas.scales.insert(c.page, sc);
                            }
                            None => {
                                st.canvas.scales.remove(&c.page);
                            }
                        }
                        st.warn("PDF export failed because the screenshot was interrupted.");
                    }
                }
                ctx.request_repaint();
            }
            if st.canvas.pan != Vec2::ZERO {
                view = view.translate(-std::mem::take(&mut st.canvas.pan));
            }
            if let Some(q) = st.canvas.find_text.take() {
                let hit = page
                    .blocks
                    .iter()
                    .filter(|b| match &b.kind {
                        Kind::Text { text, .. } => text.to_lowercase().contains(&q),
                        k => k.summary().to_lowercase().contains(&q),
                    })
                    .min_by(|a, b| a.pos[1].total_cmp(&b.pos[1]));
                if let Some(b) = hit {
                    view = view.translate(Vec2::new(0.0, (b.pos[1] - 40.0).max(0.0) - view.top()));
                }
            }
            if !ui.ctx().egui_wants_keyboard_input() {
                let (up, down) = ui.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::PageUp), i.consume_key(Modifiers::NONE, Key::PageDown)));
                if up || down {
                    view = view.translate(Vec2::new(0.0, if down { 1.0 } else { -1.0 } * view.height() * 0.85));
                    if view.top() < 0.0 {
                        view = view.translate(Vec2::new(0.0, -view.top()));
                    }
                }
            }
            if let Some(z) = st.canvas.zoom_req.take() {
                let cur = scale;
                let target = match z {
                    ZoomReq::By(f) => cur * f,
                    ZoomReq::To(t) => t,
                    ZoomReq::FitWidth => {
                        let right = page
                            .blocks
                            .iter()
                            .map(|b| b.pos[0] + b.width)
                            .chain(page.strokes.iter().flat_map(|s| s.points.iter().map(|p| p[0])))
                            .fold(400.0, f32::max);
                        view = Rect::from_min_size(Pos2::new(0.0, view.top()), view.size());
                        avail.x / (right + 40.0)
                    }
                }
                .clamp(0.3, 4.0);
                if !matches!(z, ZoomReq::FitWidth) {
                    view = Rect::from_center_size(view.center(), avail / target);
                }
                scale = target;
            }
            view = Rect::from_min_size(view.min, avail / scale);
            if avail.y < st.canvas.canvas_avail.y - 1.0 {
                if let Some(b) = st.canvas.editing.and_then(|id| page.blocks.iter().find(|b| b.id == id)) {
                    let h = st.canvas.heights.get(&b.id).copied().unwrap_or(40.0).min(view.height() * 0.6);
                    if b.pos[1] + h > view.bottom() - 10.0 {
                        view = view.translate(Vec2::new(0.0, b.pos[1] + h - view.bottom() + 24.0));
                    }
                    if b.pos[1] < view.top() {
                        view = view.translate(Vec2::new(0.0, b.pos[1] - view.top() - 24.0));
                    }
                }
            }
            st.canvas.canvas_avail = avail;
            egui::Scene::new().zoom_range(0.3..=4.0).max_inner_size(Vec2::splat(75_000.0)).show(ui, &mut view, |ui| canvas(ui, page, st));
            view = view.translate(Vec2::new((-view.left()).max(0.0), (-view.top()).max(0.0)));
            // Subtle right-edge scroll indicator when page content extends below the visible canvas.
            if st.canvas.capture.is_none() && avail.y > 80.0 {
                let content_bottom = page
                    .blocks
                    .iter()
                    .map(|b| b.pos[1] + st.canvas.heights.get(&b.id).copied().unwrap_or(40.0))
                    .chain(page.strokes.iter().flat_map(|s| s.points.iter().map(|p| p[1])))
                    .fold(0.0, f32::max)
                    + 24.0;
                let total_h = content_bottom.max(view.bottom());
                if content_bottom > view.bottom() + 16.0 || view.top() > 8.0 {
                    let frac = (view.height() / total_h.max(1.0)).clamp(0.12, 0.95);
                    let pos = (view.top() / (total_h - view.height()).max(1.0)).clamp(0.0, 1.0);
                    let track_h = (outer.height() - 16.0).max(20.0);
                    let thumb_h = (track_h * frac).max(24.0);
                    let thumb_y = outer.top() + 8.0 + (track_h - thumb_h) * pos;
                    let thumb = Rect::from_min_size(Pos2::new(outer.right() - 7.0, thumb_y), Vec2::new(4.0, thumb_h));
                    let col = if ui.visuals().dark_mode { Color32::from_white_alpha(55) } else { Color32::from_black_alpha(45) };
                    ui.painter().rect_filled(thumb, 2.0, col);
                }
            }
            // Guard against tiny squeezed viewports (e.g. phone nav open) corrupting the saved zoom scale.
            if avail.x >= 120.0 {
                scale = (avail.x / view.width().max(1.0)).clamp(0.3, 4.0);
                st.canvas.scales.insert(page.id, scale);
                st.canvas.zoom_now = scale;
                st.canvas.views.insert(page.id, view);
            }
        });
    action
}

fn canvas(ui: &mut egui::Ui, page: &mut Page, st: &mut St) {
    let mut extent = Vec2::new(900.0, 700.0);
    for b in &page.blocks {
        extent = extent.max(Vec2::new(b.pos[0] + b.width, b.pos[1] + st.canvas.heights.get(&b.id).copied().unwrap_or(40.0)) + Vec2::splat(320.0));
    }
    for s in &page.strokes {
        for p in &s.points {
            extent = extent.max(Vec2::new(p[0], p[1]) + Vec2::splat(320.0));
        }
    }
    let view = st.canvas.views.get(&page.id).copied().unwrap_or(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 900.0)));
    let size = extent.max(view.max.to_vec2() + Vec2::splat(200.0));
    let (rect, bg) = ui.allocate_exact_size(size, Sense::click());
    let o = rect.min;
    let pal = paper::Palette::of(ui);
    let clip = ui.clip_rect();
    paper::paint(ui.painter(), &paper::marks(page.paper, rect, clip, &pal));
    let auto_pen = st.canvas.tool == Tool::Type && !st.p.draw_finger && (st.p.pen_detect || st.canvas.input == Input::Pen);
    let to_page = ui.ctx().layer_transform_from_global(ui.layer_id()).unwrap_or_default();
    let pressed_at = ui.input(|i| i.pointer.press_origin().filter(|_| i.pointer.button_pressed(egui::PointerButton::Primary))).map(|q| to_page * q);
    // a middle click on the paper opens the radial quick palette of the favourite pens there
    if let Some(q) = ui.input(|i| i.pointer.interact_pos().filter(|_| i.pointer.button_clicked(egui::PointerButton::Middle))) {
        if rect.contains(to_page * q) && ui.clip_rect().contains(to_page * q) {
            st.canvas.radial = Some((q, ui.input(|i| i.time)));
        }
    }
    if auto_pen
        && st.canvas.input == Input::Pen
        && !egui::Popup::is_any_open(ui.ctx())
        && pressed_at.is_some_and(|p| ui.clip_rect().contains(p) && rect.contains(p))
    {
        st.canvas.tool = Tool::Pen;
        st.canvas.editing = None;
        st.say(ti(icons::PENCIL, "Picked up your pen. Choose Type in the toolbar to type again."));
    }
    let makes_ink = matches!(st.canvas.tool, Tool::Pen | Tool::Highlighter | Tool::Shape(_));
    let allowed = crate::stylus::role(st.canvas.input, st.p.draw_finger, st.p.draw_mouse) == crate::stylus::Role::Ink;
    st.canvas.ink_pass = (makes_ink && !allowed) || st.canvas.tool == Tool::Type && auto_pen;
    // Clear active text focus when a drawing tool is armed so Attempt 1 over any block draws immediately.
    if st.canvas.tool != Tool::Type && !st.canvas.ink_pass {
        st.canvas.editing = None;
        st.canvas.popup = None;
    }
    if st.canvas.tool != Tool::Lasso && !st.canvas.selected.is_empty() {
        st.clear_selection();
    }
    ruler::input(ui, o, view, st);
    let paper_click = if st.canvas.ink_pass { ink_input(ui, rect, page, st) } else { None };
    let clicked = bg.clicked() || paper_click.is_some();
    let click_pos = paper_click.or_else(|| bg.interact_pointer_pos());
    let typing = st.canvas.tool == Tool::Type || st.canvas.ink_pass;
    let heard = (clicked && typing && st.audio.listen && !page.recordings.is_empty()).then_some(click_pos).flatten().and_then(|p| {
        let q = p - o.to_vec2();
        // the stroke under the finger (the topmost one that was written during a recording), and the moment it was written at
        audio_sync::tap_to_seek(page, [q.x, q.y], 12.0).map(|(_, target)| target)
    });
    if let Some(target) = heard {
        jump_to_target(page, st, target);
    } else if clicked && typing && st.canvas.typing_at_start {
        // A tap on empty paper (or just beside a note) while a field has the keyboard: let go of the field. Nothing else
        // starts, or the cursor would only move to a new note and the keyboard would stay; the next tap starts one.
        st.canvas.editing = None;
        st.canvas.popup = None;
        st.nav.focus_id = None;
        ui.memory_mut(|m| m.stop_text_input());
    } else if clicked && typing && st.click_to_type() {
        let near = click_pos.and_then(|p| {
            let q = p - o.to_vec2();
            page.blocks
                .iter()
                .rev()
                .find(|b| {
                    matches!(b.kind, Kind::Text { .. })
                        && Rect::from_min_size(Pos2::new(b.pos[0], b.pos[1]), Vec2::new(b.width, st.canvas.heights.get(&b.id).copied().unwrap_or(30.0)))
                            .expand2(Vec2::new(8.0, 18.0))
                            .contains(q)
                })
                .map(|b| b.id)
        });
        if let Some(id) = near {
            st.canvas.editing = Some(id);
            st.nav.focus_id = Some(egui::Id::unique(("ed", id)));
        } else if let Some(p) = click_pos {
            let (x, mut y) = ((p.x - o.x - 4.0).max(0.0), (p.y - o.y - 16.0).max(0.0));
            if matches!(page.paper, Paper::Ruled | Paper::Cornell) {
                y = ((y - 8.0) / 28.0).round().max(0.0) * 28.0 + 8.0;
            }
            let w = st.canvas.views.get(&page.id).map_or(st.p.note_width, |v| st.p.note_width.min(v.right() - x - 12.0).max(160.0));
            let b = block(x, y, w, Kind::Text { text: String::new(), heading: 0 });
            st.nav.focus_id = Some(egui::Id::unique(("ed", b.id)));
            st.canvas.editing = Some(b.id);
            page.blocks.push(b);
        }
    }
    if page.blocks.is_empty() && page.strokes.is_empty() {
        let hint = tr(if !st.click_to_type() && st.nav.v2 {
            "Pick Type in the top bar to add a note, or Pen to write. Type / for tables, maths and more."
        } else if !st.click_to_type() {
            "Add a note from the Insert tab, or pick the pen to write. Type / for tables, maths and more."
        } else if st.nav.touch_ui {
            "Tap anywhere to type, or pick the pen to write. Type / for tables, maths and more."
        } else {
            "Click anywhere to type, or pick the pen to write. Type / for tables, maths and more."
        });
        let g =
            ui.painter().layout(hint.to_string(), FontId::proportional(14.0), ui.visuals().weak_text_color(), (ui.clip_rect().right() - o.x - 56.0).max(160.0));
        ui.painter().galley(o + Vec2::new(28.0, 24.0), g, ui.visuals().weak_text_color());
    }
    let later = playback_moment(page, st);
    // ink replay: what was written after the replay moment fades out
    let replay_at = st.canvas.replay.filter(|(id, _)| *id == page.id).map(|(_, t)| t);
    let replayed_out = |t: f64| replay_at.is_some_and(|at| !scrubber::written_by(t, at));
    let mut remove = None;
    let mut dup = None;
    let mut changed = false;
    let key_change = ui.input(|i| {
        i.events.iter().any(|e| {
            matches!(e, egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. }
                if *key == Key::Tab || (modifiers.alt && matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown)))
        })
    });
    if ui.input(|i| i.pointer.any_pressed()) || key_change {
        st.canvas.press_page = Some(page.clone());
    }
    let siblings: Vec<(u64, Rect)> = page
        .blocks
        .iter()
        .map(|b| {
            let h = st.canvas.heights.get(&b.id).copied().unwrap_or(40.0);
            (b.id, Rect::from_min_size(o + Vec2::new(b.pos[0], b.pos[1]), Vec2::new(b.width, h)))
        })
        .collect();
    for pictures in [true, false] {
        if !pictures {
            let dark = ui.visuals().dark_mode;
            for s in page.strokes.iter().filter(|s| s.highlighter) {
                let mut col = ink_style::stroke_color(s, dark, false);
                if replayed_out(s.t) {
                    col[3] = (col[3] as f32 * scrubber::REPLAY_FADE) as u8;
                }
                paint_stroke_as(&ui.painter_at(rect), s, o, col);
            }
        }
        for b in page.blocks.iter_mut().filter(|b| matches!(b.kind, Kind::Image { .. }) == pictures) {
            match block_ui(ui, b, st, o, &siblings) {
                BlockAction::Delete => remove = Some(b.id),
                BlockAction::Duplicate => dup = Some(b.id),
                BlockAction::Unpin => st.canvas.unpinned = Some(b.id),
                BlockAction::Card => {
                    let text = match &b.kind {
                        Kind::Text { text, .. } => text.clone(),
                        Kind::Math { src } => format!("${src}$"),
                        k => k.summary(),
                    };
                    let (f, back) =
                        text.split_once("::").map_or((text.trim().to_string(), String::new()), |(f, b)| (f.trim().to_string(), b.trim().to_string()));
                    st.canvas.make_card = Some((f, back));
                }
                BlockAction::Changed => changed = true,
                BlockAction::Rotated => {
                    changed = true;
                    st.canvas.snap_press = true;
                }
                BlockAction::None => {}
            }
        }
    }
    if st.canvas.want_snap {
        st.canvas.want_snap = false;
        st.snap(page);
    }
    if let Some(p) = st.canvas.note_at.take() {
        let (x, y) = ((p.x - o.x - 4.0).max(0.0), (p.y - o.y - 16.0).max(0.0));
        let b = block(x, y, st.p.note_width.min(360.0), Kind::Text { text: String::new(), heading: 0 });
        st.nav.focus_id = Some(egui::Id::unique(("ed", b.id)));
        st.canvas.editing = Some(b.id);
        page.blocks.push(b);
    }
    if std::mem::take(&mut st.canvas.snap_press) {
        if let Some(before) = st.canvas.press_page.take().filter(|b| b.id == page.id) {
            st.snap(&before);
        }
    }
    if let Some((after, kind)) = st.canvas.insert_below.take() {
        if let Some(b) = page.blocks.iter().find(|b| b.id == after) {
            let h = st.canvas.heights.get(&after).copied().unwrap_or(40.0);
            let nb = block(b.pos[0], b.pos[1] + h + 16.0, b.width, kind);
            st.nav.focus_id = Some(egui::Id::unique(("ed", nb.id)));
            st.canvas.editing = Some(nb.id);
            st.snap(page);
            page.blocks.push(nb);
        }
    }
    if let Some(id) = remove {
        let empty_text = page.blocks.iter().any(|b| b.id == id && matches!(&b.kind, Kind::Text { text, .. } if text.trim().is_empty()));
        if !empty_text {
            st.snap(page);
        }
        page.blocks.retain(|b| b.id != id);
        changed = true;
    }
    if let Some(id) = dup {
        st.snap(page);
        if let Some(b) = page.blocks.iter().find(|b| b.id == id) {
            let h = st.canvas.heights.get(&id).copied().unwrap_or(40.0);
            let mut c = b.clone();
            c.id = new_id();
            c.pos[1] += h + 18.0;
            page.blocks.push(c);
        }
    }
    if changed {
        st.dirty = true;
        st.cache.derived_dirty = true;
    }

    let painter = ui.painter_at(rect);
    let pictures: Vec<Rect> = if ui.visuals().dark_mode {
        page.blocks
            .iter()
            .filter(|b| matches!(b.kind, Kind::Image { .. }))
            .map(|b| Rect::from_min_size(Pos2::new(b.pos[0], b.pos[1]), Vec2::new(b.width, st.canvas.heights.get(&b.id).copied().unwrap_or(b.width * 1.3))))
            .collect()
    } else {
        vec![]
    };
    let dark = ui.visuals().dark_mode;
    // The colour a stroke is painted in on this page. The stroke itself keeps the colour it was drawn with.
    let shown = |s: &Stroke| -> [u8; 4] {
        let over_picture = s.points.get(s.points.len() / 2).is_some_and(|p| pictures.iter().any(|q| q.contains(Pos2::new(p[0], p[1]))));
        ink_style::stroke_color(s, dark, over_picture)
    };
    for s in page.strokes.iter().filter(|s| !s.highlighter) {
        let mut col = shown(s);
        if replayed_out(s.t) {
            col[3] = (col[3] as f32 * scrubber::REPLAY_FADE) as u8;
        } else if later.as_ref().is_some_and(|f| f(s.t)) {
            col[3] = (col[3] as f32 * 0.22) as u8;
        }
        paint_stroke_as(&painter, s, o, col);
    }
    if let Some(s) = &st.canvas.current {
        paint_stroke_as(&painter, s, o, shown(s));
    }
    ruler::paint(ui, &painter, o, st);
    if st.canvas.tool == Tool::Eraser {
        st.canvas.selected.clear();
    }
    st.canvas.selected.retain(|id| page.strokes.iter().any(|s| s.id == *id));
    if let Some(r) = selection_bounds(page, &st.canvas.selected).filter(|_| st.canvas.capture.is_none()) {
        let r = r.translate(o.to_vec2()).expand(6.0);
        let acc = accent(ui);
        for side in [[r.left_top(), r.right_top()], [r.right_top(), r.right_bottom()], [r.right_bottom(), r.left_bottom()], [r.left_bottom(), r.left_top()]] {
            painter.add(egui::Shape::dashed_line(&side, EStroke::new(1.2, acc), 5.0, 4.0));
        }
        painter.text(
            r.left_top() - Vec2::new(0.0, 4.0),
            Align2::LEFT_BOTTOM,
            tf!("{selected_n} selected · drag to move, corner to resize, knob to rotate", selected_n = st.canvas.selected.len()),
            FontId::proportional(11.0),
            acc,
        );
    }
    if st.canvas.lasso.len() > 1 {
        painter.add(egui::Shape::dashed_line(&st.canvas.lasso.iter().map(|p| *p + o.to_vec2()).collect::<Vec<_>>(), EStroke::new(1.5, accent(ui)), 6.0, 4.0));
    }
    if st.canvas.tool != Tool::Type && !st.canvas.ink_pass {
        ink_input(ui, rect, page, st);
        // The pen's latest points came in after the ink above was painted: draw them now, and the line a
        // little ahead of the pen, so the ink keeps up with it instead of trailing a frame behind.
        let now = ui.input(|i| i.time);
        if let (Some(s), true) = (&st.canvas.current, st.p.predict_ink) {
            let ahead = if st.canvas.ruler.along.is_none() && st.canvas.trace.fresh(now) {
                st.canvas.trace.predict(predict::LEAD, 28.0 / st.canvas.zoom_now.max(0.1))
            } else {
                vec![]
            };
            paint_prediction(&painter, s, o, shown(s), &ahead);
        }
    }
    if st.canvas.tool == Tool::Lasso {
        selection_handles(ui, o, page, st);
    }
}

/// A locked section: the password field. Returns the password when Unlock is pressed.
fn locked_view(ui: &mut egui::Ui, st: &mut St) -> Option<String> {
    let busy = matches!(st.locks.pending, Some(PendingLockOp::Unlock { .. }));
    let mut go = false;
    ui.add_space(60.0);
    ui.vertical_centered(|ui| {
        ui.set_max_width(380.0);
        ui.label(RichText::new(icons::LOCK).size(46.0));
        ui.label(RichText::new(tr("This section is locked")).font(crate::rich::serif(24.0)).color(ui.visuals().strong_text_color()));
        ui.label(RichText::new(tr("Its pages are encrypted. Enter the password to open them.")).weak());
        ui.add_space(10.0);
        let show_id = egui::Id::unique("unlock-show");
        let mut show = ui.data(|d| d.get_temp::<bool>(show_id)).unwrap_or(false);
        let pw_id = crate::locks::unlock_pw_id();
        let r = ui
            .horizontal(|ui| {
                let r = crate::chrome::sheet::Reveal::reveal(ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut st.locks.unlock_pw).id(pw_id).password(!show).hint_text(tr("Password")).desired_width(250.0),
                ));
                // egui keeps clones of what is typed in an undo history: drop them every frame
                crate::fields::scrub_undo(ui.ctx(), pw_id);
                if ui
                    .add_enabled(!busy, crate::touch::button(if show { icons::EYE_SLASH } else { icons::EYE }).frame_when_inactive(false))
                    .tip(if show { "Hide the password" } else { "Show the password" })
                    .clicked()
                {
                    show ^= true;
                }
                r
            })
            .inner;
        ui.data_mut(|d| d.insert_temp(show_id, show));
        if !busy && ui.memory(|m| m.focused().is_none()) {
            r.request_focus();
        }
        if !busy && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            go = true;
        }
        if !st.locks.unlock_err.is_empty() {
            ui.label(RichText::new(&st.locks.unlock_err).color(crate::chrome::danger_color(ui)));
        }
        ui.add_space(6.0);
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("Unlocking…"));
            });
        } else if ui.add(crate::touch::button(RichText::new(tr("Unlock")).color(Color32::WHITE)).fill(accent_base()).min_tap(Vec2::new(140.0, 34.0))).clicked()
        {
            go = true;
        }
        if !busy && st.locks.bio_here {
            ui.add_space(4.0);
            if ui.add(crate::touch::button(ti(icons::LOCK, "Unlock with fingerprint")).min_tap(Vec2::new(140.0, 34.0))).clicked() {
                st.locks.bio_go = true;
            }
        }
    });
    go.then(|| std::mem::take(&mut st.locks.unlock_pw))
}

/// The notes folder in the file manager (desktop only: Android has no such button).
#[cfg(not(target_os = "android"))]
pub(crate) fn open_path(p: &std::path::Path) {
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    open_path_named(p, &name);
}

/// Open an attachment in another app. One of an opened locked section is encrypted on disk: the
/// other app gets a decrypted copy, which goes again once no locked section is open.
pub(crate) fn open_attachment(file: &str, display: &str) {
    let p = crate::model::files_path(file);
    if !opens_elsewhere(file, true) {
        return;
    }
    let name = if display.trim().is_empty() { crate::attach::plain_name(file) } else { display.to_string() };
    match crate::attach::for_other_app(&p, &name) {
        Ok(q) => open_path_named(&q, &name),
        Err(_) => open_path_named(&p, &name),
    }
}

/// Whether "Open" may hand this attachment to another app. Not an encrypted one on Android: Android
/// opens files through a copy in Downloads, which would leave it there unencrypted for good.
/// `look`: also read the file's header (a picture turned in a locked section keeps a plain-looking name).
pub(crate) fn opens_elsewhere(file: &str, look: bool) -> bool {
    if !cfg!(target_os = "android") {
        return true;
    }
    !(crate::attach::is_sealed_name(file) || look && crate::attach::sealed_with(&crate::model::files_path(file)).is_some())
}

/// Why "Open" is greyed out for a locked section's file on Android.
pub(crate) const NO_OPEN_ELSEWHERE: &str =
    "Files of a locked section stay inside Leaf Notes on Android: opening them elsewhere would leave an unencrypted copy in Downloads.";

pub(crate) fn open_path_named(p: &std::path::Path, name: &str) {
    #[cfg(target_os = "linux")]
    {
        let _ = name;
        let _ = std::process::Command::new("xdg-open").arg(p).spawn();
    }
    #[cfg(windows)]
    {
        let _ = name;
        let _ = std::process::Command::new("explorer").arg(p).spawn();
    }
    #[cfg(target_os = "android")]
    crate::droid::open(p, name);
    #[cfg(not(any(target_os = "linux", windows, target_os = "android")))]
    {
        let _ = (p, name);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lasso_and_snippets() {
        use eframe::egui::pos2;
        let sq = [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 10.0), pos2(0.0, 10.0)];
        assert!(super::lasso::point_in_poly(pos2(5.0, 5.0), &sq));
        assert!(!super::lasso::point_in_poly(pos2(15.0, 5.0), &sq));
        let mut t = String::from("x + ");
        assert_eq!(super::blocks::insert_snippet(&mut t, 4, 4, r"\frac{}{}"), (10, 10));
        assert_eq!(t, r"x + \frac{}{}");
    }
}
