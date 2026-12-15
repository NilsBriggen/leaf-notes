//! Split view: a second page beside the one in front (a PDF printout next to the notes on it, or two notes).
//!
//! * The page in front stays fully editable; the second page is for reading, with its own scroll and zoom
//!   (kept per page, so swapping the two keeps both where they were).
//! * The divider drags anywhere from 30 % to 75 %, snaps to 50/50 and 70/30, and a double tap swaps between
//!   those two. The pane's header has the same two presets, a page picker, Swap and Close.
//! * Drag any note, equation, table or picture of the second page onto the page in front: it lands there as a
//!   linked snippet (a copy with a `[[link]]` back to where it came from, which also shows in the backlinks).

use crate::*;
use eframe::egui::{Align, Align2, FontId, Layout, Rect, RichText, Sense};

/// Width of the divider's grab zone.
pub(crate) const DIVIDER_W: f32 = 16.0;
/// The two widths the page in front snaps to.
pub(crate) const PRESETS: [f32; 2] = [0.5, 0.7];
pub(crate) const MIN_RATIO: f32 = 0.3;
pub(crate) const MAX_RATIO: f32 = 0.75;
/// Narrower than this, split view waits (the page alone fills the room).
pub(crate) const MIN_SPLIT_W: f32 = 700.0;

/// A dragged divider position, kept in range and snapped to a preset when close to one.
pub(crate) fn snap_ratio(r: f32) -> f32 {
    let r = r.clamp(MIN_RATIO, MAX_RATIO);
    PRESETS.into_iter().find(|p| (r - p).abs() < 0.025).unwrap_or(r)
}

/// The other preset (a double tap on the divider).
pub(crate) fn next_preset(r: f32) -> f32 {
    if (r - PRESETS[0]).abs() < 0.01 {
        PRESETS[1]
    } else {
        PRESETS[0]
    }
}

/// The page in front, the divider and the second page, left to right.
pub(crate) fn split_rects(area: Rect, ratio: f32) -> (Rect, Rect, Rect) {
    let w = (area.width() - DIVIDER_W).max(0.0);
    let lw = (w * ratio.clamp(MIN_RATIO, MAX_RATIO)).round();
    let left = Rect::from_min_size(area.min, Vec2::new(lw, area.height()));
    let div = Rect::from_min_size(Pos2::new(left.right(), area.top()), Vec2::new(DIVIDER_W, area.height()));
    let right = Rect::from_min_max(Pos2::new(div.right(), area.top()), area.max);
    (left, div, right)
}

/// Where a screen point falls on the page in front (its writing area `outer` shows `view` of the page).
pub(crate) fn to_page(screen: Pos2, outer: Rect, view: Rect) -> Option<[f32; 2]> {
    if !outer.contains(screen) || view.width() <= 0.0 {
        return None;
    }
    let scale = outer.width() / view.width();
    Some([view.min.x + (screen.x - outer.min.x) / scale, view.min.y + (screen.y - outer.min.y) / scale])
}

/// A note of the second page on its way to the page in front.
#[derive(Clone)]
pub(crate) struct Snippet {
    /// The page it comes from and its title (the link back).
    pub from: u64,
    pub title: String,
    pub kind: Kind,
    pub width: f32,
}

/// What a snippet dropped at `at` (page coordinates) becomes: a copy of the note and, under it, a `[[link]]` back
/// to its page. Text notes get the link inside them, under the quoted text.
pub(crate) fn snippet_blocks(kind: &Kind, title: &str, at: [f32; 2], width: f32, link_h: f32) -> Vec<Block> {
    let link = (!title.trim().is_empty()).then(|| format!("[[{}]]", title.trim()));
    let x = at[0].max(0.0);
    let y = at[1].max(0.0);
    match kind {
        Kind::Text { text, .. } => {
            let quoted: Vec<String> = text.lines().map(|l| if l.trim().is_empty() { ">".to_string() } else { format!("> {l}") }).collect();
            let mut t = quoted.join("\n");
            if let Some(l) = link {
                t.push('\n');
                t.push_str(&l);
            }
            vec![block(x, y, width.clamp(160.0, 520.0), Kind::Text { text: t, heading: 0 })]
        }
        other => {
            let w = match other {
                Kind::Image { .. } => width.clamp(120.0, 640.0),
                _ => width.clamp(160.0, 520.0),
            };
            let mut v = vec![];
            if let Some(l) = link {
                v.push(block(x, y, w.min(360.0), Kind::Text { text: l, heading: 0 }));
            }
            let dy = if v.is_empty() { 0.0 } else { link_h };
            v.push(block(x, y + dy, w, other.clone()));
            v
        }
    }
}

/// What the second page's header asked for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum SplitAction {
    Close,
    Swap,
    Show(u64),
    Ratio(f32),
}

/// The picture of an image file, decoded on the job runner (a spinner meanwhile). `None` while loading or missing.
pub(crate) fn texture(ui: &egui::Ui, st: &mut St, file: &str) -> Option<egui::TextureHandle> {
    let now = ui.input(|i| i.time);
    if let Some(e) = st.cache.textures.get_mut(&file.to_string()) {
        e.used = now;
        return e.tex.clone();
    }
    if files_path(file).exists() {
        st.cache.request_image(file.to_string(), files_path(file), now);
    }
    None
}

/// The second page, read-only, in its own scroll and zoom; notes can be dragged out of it.
fn reference_canvas(ui: &mut egui::Ui, page: &Page, st: &mut St) {
    let mut extent = Vec2::new(700.0, 600.0);
    for b in &page.blocks {
        extent = extent.max(Vec2::new(b.pos[0] + b.width, b.pos[1] + st.canvas.heights.get(&b.id).copied().unwrap_or(40.0)) + Vec2::splat(120.0));
    }
    for s in &page.strokes {
        for p in &s.points {
            extent = extent.max(Vec2::new(p[0], p[1]) + Vec2::splat(120.0));
        }
    }
    let (rect, _) = ui.allocate_exact_size(extent, Sense::hover());
    let o = rect.min;
    let pal = crate::canvas::paper::Palette::of(ui);
    crate::canvas::paper::paint(ui.painter(), &crate::canvas::paper::marks(page.paper, rect, ui.clip_rect(), &pal));
    let dark = ui.visuals().dark_mode;
    let painter = ui.painter_at(rect);
    for s in page.strokes.iter().filter(|s| s.highlighter) {
        crate::canvas::paint_stroke_as(&painter, s, o, crate::canvas::ink_style::stroke_color(s, dark, false));
    }
    let colors = rich::Colors::from(ui, accent(ui));
    let base = st.p.note_size;
    let dragging = st.canvas.snippet.as_ref().map(|s| s.from == page.id).unwrap_or(false);
    for b in &page.blocks {
        let h = st.canvas.heights.get(&b.id).copied().unwrap_or(40.0);
        let at = Rect::from_min_size(o + Vec2::new(b.pos[0], b.pos[1]), Vec2::new(b.width, h));
        if !ui.is_rect_visible(at.expand(200.0)) {
            continue;
        }
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(at.min, Vec2::new(b.width, 100_000.0))).id_salt(("ref", b.id)));
        child.set_width(b.width);
        match &b.kind {
            Kind::Text { text, heading } => {
                let _ = rich::view(&mut child, text, base, *heading, &colors);
            }
            Kind::Math { src } => {
                crate::math::math_label(&mut child, src, base * 1.2);
            }
            Kind::Image { file } => match texture(&child, st, file) {
                Some(t) => {
                    let s = t.size_vec2();
                    let size = Vec2::new(b.width, b.width * s.y / s.x.max(1.0));
                    let (r, _) = child.allocate_exact_size(size, Sense::hover());
                    child.painter().image(t.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                }
                None => {
                    let (r, _) = child.allocate_exact_size(Vec2::new(b.width, h.max(b.width * 1.3)), Sense::hover());
                    child.painter().rect_filled(r, 8.0, child.visuals().faint_bg_color);
                }
            },
            k => {
                child.label(RichText::new(k.summary()).size(base));
            }
        }
        let used = child.min_rect();
        st.canvas.heights.insert(b.id, used.height().max(18.0));
        // a whole note is the handle: press and drag it onto the page in front
        let handle = Rect::from_min_size(at.min, Vec2::new(b.width, used.height().max(18.0)));
        let r = ui.interact(handle, ui.scope_id().with(("snip", b.id)), Sense::drag());
        let what: String = b.kind.summary().chars().take(60).collect();
        let label = tf!("Drag onto your page as a linked snippet: {text}", text = what);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        if r.hovered() && !dragging {
            ui.painter().rect_stroke(handle.expand(4.0), 6.0, EStroke::new(1.0, accent(ui).gamma_multiply(0.5)), egui::StrokeKind::Outside);
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if r.drag_started() {
            st.canvas.snippet = Some(Snippet { from: page.id, title: page.title.clone(), kind: b.kind.clone(), width: b.width });
        }
    }
    for s in page.strokes.iter().filter(|s| !s.highlighter) {
        crate::canvas::paint_stroke_as(&painter, s, o, crate::canvas::ink_style::stroke_color(s, dark, false));
    }
}

/// The second page of split view: its header (page picker, 50/50 and 70/30, Swap, Close) over the page itself.
/// `pages`: every page that can be shown, as (id, title, notebook › section).
pub(crate) fn split_pane(ui: &mut egui::Ui, page: &Page, st: &mut St, pages: &[(u64, String, String)], ratio: f32) -> Option<SplitAction> {
    let mut act = None;
    let p = crate::chrome::pal(ui);
    crate::card(ui).inner_margin(egui::Margin { left: 12, right: 8, top: 6, bottom: 0 }).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ui.horizontal(|ui| {
            ui.set_min_height(crate::chrome::CAP_H);
            let title = if page.title.trim().is_empty() { tr("Untitled page").to_string() } else { page.title.clone() };
            let pick = ui
                .add(
                    crate::touch::button(RichText::new(format!("{}  {title}  {}", icons::COLUMNS, icons::CARET_DOWN)).size(16.0).color(p.text))
                        .frame_when_inactive(false)
                        .min_tap(Vec2::new(0.0, crate::chrome::CAP_H - 4.0)),
                )
                .tip("Show another page here");
            egui::Popup::menu(&pick).show(|ui| {
                ui.set_min_width(260.0);
                ui.set_max_height(420.0);
                ui.spacing_mut().interact_size.y = crate::touch::tap(30.0);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let mut last = "";
                    for (id, t, path) in pages {
                        if path != last {
                            ui.label(RichText::new(path).size(11.0).color(p.text2));
                            last = path;
                        }
                        let t = if t.trim().is_empty() { tr("Untitled page") } else { t.as_str() };
                        if ui.selectable_label(*id == page.id, t).clicked() {
                            act = Some(SplitAction::Show(*id));
                            ui.close();
                        }
                    }
                });
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if crate::chrome::cap_btn(ui, icons::CLOSE, "Close split view", false).clicked() {
                    act = Some(SplitAction::Close);
                }
                if crate::chrome::cap_btn(ui, icons::SWAP, "Swap: bring this page to the front to write on it", false).clicked() {
                    act = Some(SplitAction::Swap);
                }
                ui.add_space(6.0);
                // 70/30 and 50/50: a small segmented pill
                for (r, label) in [(PRESETS[1], "70 / 30"), (PRESETS[0], "50 / 50")] {
                    let on = (ratio - r).abs() < 0.01;
                    if crate::chrome::cap_pill(ui, None, label, on).tip("Divide the width like this").clicked() {
                        act = Some(SplitAction::Ratio(r));
                    }
                }
            });
        });
        let (y, full) = (ui.cursor().top(), ui.max_rect());
        ui.painter().hline((full.left() - 12.0)..=(full.right() + 8.0), y, EStroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color));
        ui.add_space(1.0);
        let r = ui.available_rect_before_wrap();
        let area = Rect::from_min_max(Pos2::new(r.left() - 12.0, r.top()), Pos2::new(r.right() + 8.0, r.bottom() - 10.0));
        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(area).id_salt("split-body"));
        ui.advance_cursor_after_rect(r);
        let avail = area.size();
        let content_right =
            page.blocks.iter().map(|b| b.pos[0] + b.width).chain(page.strokes.iter().flat_map(|s| s.points.iter().map(|q| q[0]))).fold(400.0, f32::max);
        let mut view = st.canvas.views.get(&page.id).copied().unwrap_or_else(|| {
            let fit = (avail.x / (content_right + 24.0)).clamp(0.3, 1.0);
            Rect::from_min_size(Pos2::ZERO, avail / fit)
        });
        egui::Scene::new().zoom_range(0.3..=4.0).max_inner_size(Vec2::splat(75_000.0)).show(&mut body, &mut view, |ui| reference_canvas(ui, page, st));
        view = view.translate(Vec2::new((-view.left()).max(0.0), (-view.top()).max(0.0)));
        if avail.x >= 120.0 {
            st.canvas.views.insert(page.id, view);
            st.canvas.scales.insert(page.id, (avail.x / view.width().max(1.0)).clamp(0.3, 4.0));
        }
        if page.blocks.is_empty() && page.strokes.is_empty() {
            body.painter().text(area.center(), Align2::CENTER_CENTER, tr("This page is empty."), FontId::proportional(14.0), p.text2);
        }
    });
    act
}

/// The divider between the two pages: drag it, or double-tap it for the other preset. Returns the new ratio.
pub(crate) fn divider(ui: &mut egui::Ui, rect: Rect, full: Rect, ratio: f32) -> Option<f32> {
    let r = ui.interact(rect, egui::Id::unique("split-divider"), Sense::click_and_drag());
    let p = crate::chrome::pal(ui);
    let hot = r.hovered() || r.dragged();
    if hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    let grip = Rect::from_center_size(rect.center(), Vec2::new(if hot { 6.0 } else { 4.0 }, 44.0));
    ui.painter().rect_filled(grip, 3.0, if hot { accent(ui) } else { p.text2.gamma_multiply(0.6) });
    let label = tr("Split view divider: drag to resize, double-tap for 50/50 or 70/30");
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Splitter, true, label));
    let r = r.on_hover_text(label);
    if r.double_clicked() {
        return Some(next_preset(ratio));
    }
    if r.dragged() {
        if let Some(x) = r.interact_pointer_pos().map(|q| q.x) {
            return Some(snap_ratio((x - full.left()) / full.width().max(1.0)));
        }
    }
    None
}

/// The note being dragged, under the finger (drawn above everything).
pub(crate) fn paint_ghost(ctx: &egui::Context, sn: &Snippet, at: Pos2) {
    let dark = ctx.global_style().visuals.dark_mode;
    let p = crate::chrome::palette(dark);
    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("snippet-ghost"));
    let painter = ctx.layer_painter(layer);
    let text = match &sn.kind {
        Kind::Image { .. } => ti(icons::IMAGE, "Picture"),
        Kind::Math { .. } => ti(icons::SIGMA, "Equation"),
        k => {
            let s = k.summary();
            let mut t: String = s.chars().take(60).collect();
            if s.chars().count() > 60 {
                t.push('…');
            }
            t
        }
    };
    let g = painter.layout(text, FontId::proportional(13.0), p.text, 260.0);
    let size = g.size() + Vec2::new(24.0, 34.0);
    let r = Rect::from_min_size(at + Vec2::new(12.0, 12.0), size);
    painter.add(egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(if dark { 120 } else { 40 }) }.as_shape(r, 12));
    painter.rect_filled(r, 12.0, p.paper);
    painter.rect_stroke(r, 12.0, EStroke::new(1.5, accent_base()), egui::StrokeKind::Inside);
    painter.text(r.min + Vec2::new(12.0, 8.0), Align2::LEFT_TOP, ti(icons::LINK, "Linked snippet"), FontId::proportional(11.0), p.ink);
    painter.galley(r.min + Vec2::new(12.0, 24.0), g, p.text);
}

impl NotesApp {
    /// Split view on (with the page visited before, or the next one) or off.
    pub(crate) fn toggle_split(&mut self) {
        if self.st.p.split_with.take().is_some() {
            self.st.canvas.snippet = None;
            self.st.dirty = true;
            return;
        }
        let here = self.page().id;
        let (nb, sec, pg) = (self.nb, self.sec, self.pg);
        let pages = &self.store.notebooks[nb].sections[sec].pages;
        let usable = |p: &Page| p.id != here && p.kind != PageKind::Locked;
        let before = self.st.nav.nav_back.iter().rev().copied().find(|id| *id != here && self.locate(*id).is_some());
        let next = pages.iter().skip(pg + 1).chain(pages.iter().take(pg).rev()).find(|p| usable(p)).map(|p| p.id);
        match before.or(next) {
            Some(id) => self.show_beside(id),
            None => self.st.say("Add a second page to see two side by side."),
        }
    }

    /// Show page `id` beside the one in front.
    pub(crate) fn show_beside(&mut self, id: u64) {
        if id == self.page().id {
            return;
        }
        self.st.p.split_with = Some(id);
        if !(0.29..=0.76).contains(&self.st.p.split_ratio) {
            self.st.p.split_ratio = PRESETS[0];
        }
        self.st.dirty = true;
    }

    /// Bring the second page to the front (the page in front goes beside it).
    pub(crate) fn swap_split(&mut self) {
        let Some(other) = self.st.p.split_with else {
            return;
        };
        let here = self.page().id;
        if let Some((a, b, c)) = self.locate(other) {
            self.go_to(a, b, c);
            self.st.p.split_with = Some(here);
            self.st.dirty = true;
        }
    }

    /// Every page split view can show, as (id, title, notebook › section).
    pub(crate) fn split_choices(&self) -> Vec<(u64, String, String)> {
        let mut v = vec![];
        for n in &self.store.notebooks {
            for s in &n.sections {
                if s.sealed() {
                    continue;
                }
                for p in &s.pages {
                    v.push((p.id, p.title.clone(), format!("{} › {}", n.name, s.name)));
                }
            }
        }
        v
    }

    /// A snippet dragged out of the second page let go of at `at` (screen): onto the page in front, as a copy
    /// with a link back. Pictures get a file of their own (a locked section's file would be renamed under it).
    pub(crate) fn drop_snippet(&mut self, sn: Snippet, at: Pos2) {
        let id = self.page().id;
        let (Some(outer), Some(view)) = (self.st.canvas.rect, self.st.canvas.views.get(&id).copied()) else {
            return;
        };
        let Some(spot) = to_page(at, outer, view) else {
            return;
        };
        if !self.section_open_for_writing() {
            return;
        }
        let kind = match &sn.kind {
            Kind::Image { file } => {
                let to = format!("{}.png", new_id());
                let copied = crate::attach::image(&files_path(file)).is_some_and(|img| {
                    let mut png = Vec::new();
                    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).is_ok() && storage::write_atomic(&files_path(&to), &png).is_ok()
                });
                if !copied {
                    self.st.warn("Couldn't copy that picture.");
                    return;
                }
                Kind::Image { file: to }
            }
            k => k.clone(),
        };
        let blocks = snippet_blocks(&kind, &sn.title, spot, sn.width, 30.0);
        let page = self.page();
        let snap = page.clone();
        page.blocks.extend(blocks);
        self.st.snap(&snap);
        let title = if sn.title.trim().is_empty() { tr("Untitled page").to_string() } else { sn.title.clone() };
        self.st.say(tf!("Linked snippet from “{title}” added.", title = title));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_divider_snaps_to_its_presets_and_stays_in_range() {
        assert_eq!(snap_ratio(0.51), 0.5);
        assert_eq!(snap_ratio(0.69), 0.7);
        assert_eq!(snap_ratio(0.6), 0.6);
        assert_eq!(snap_ratio(0.05), MIN_RATIO);
        assert_eq!(snap_ratio(0.99), MAX_RATIO);
        assert_eq!(next_preset(0.5), 0.7);
        assert_eq!(next_preset(0.7), 0.5);
        assert_eq!(next_preset(0.62), 0.5);
    }

    #[test]
    fn the_two_panes_and_the_divider_share_the_width() {
        let area = Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(1016.0, 600.0));
        let (l, d, r) = split_rects(area, 0.5);
        assert_eq!(l.width(), 500.0);
        assert_eq!(d.width(), DIVIDER_W);
        assert_eq!(r.width(), 500.0);
        assert_eq!(l.left(), area.left());
        assert_eq!(r.right(), area.right());
        let (l, _, r) = split_rects(area, 0.7);
        assert_eq!(l.width(), 700.0);
        assert_eq!(r.width(), 300.0);
    }

    #[test]
    fn a_drop_point_maps_onto_the_page_in_front() {
        let outer = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(400.0, 300.0));
        // zoomed to 2x, scrolled to (50, 80)
        let view = Rect::from_min_size(Pos2::new(50.0, 80.0), Vec2::new(200.0, 150.0));
        assert_eq!(to_page(Pos2::new(300.0, 250.0), outer, view), Some([150.0, 155.0]));
        assert_eq!(to_page(Pos2::new(20.0, 250.0), outer, view), None, "dropped beside the page");
    }

    #[test]
    fn a_snippet_is_a_copy_with_a_link_back() {
        let t = Kind::Text { text: "Nyquist rate\n\nis 2B".into(), heading: 0 };
        let v = snippet_blocks(&t, "Signals lecture 3", [40.0, 60.0], 480.0, 28.0);
        assert_eq!(v.len(), 1);
        match &v[0].kind {
            Kind::Text { text, .. } => assert_eq!(text, "> Nyquist rate\n>\n> is 2B\n[[Signals lecture 3]]"),
            _ => panic!("a text note"),
        }
        assert_eq!(v[0].pos, [40.0, 60.0]);

        let img = Kind::Image { file: "p-page2.png".into() };
        let v = snippet_blocks(&img, "Slides", [10.0, 20.0], 900.0, 28.0);
        assert_eq!(v.len(), 2, "the link above the picture");
        assert!(matches!(&v[0].kind, Kind::Text { text, .. } if text == "[[Slides]]"));
        assert!(matches!(&v[1].kind, Kind::Image { .. }));
        assert_eq!(v[1].pos, [10.0, 48.0]);
        assert_eq!(v[1].width, 640.0, "a big page shrinks to fit");

        let v = snippet_blocks(&Kind::Math { src: "x^2".into() }, "  ", [0.0, 0.0], 300.0, 28.0);
        assert_eq!(v.len(), 1, "an untitled page has nothing to link to");
    }
}
