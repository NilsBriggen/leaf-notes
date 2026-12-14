//! The floating ink toolbar: a glass pill on one edge of the page with three quick pens, the other ink
//! tools and a flyout for colour, width and pen feel. While you write it slides out of the way; a tap on the
//! thin handle at its edge calls it back. Where it sits and how it behaves are plain functions, tested
//! without a screen.

use super::{glass, icon_btn, labelled_slider, segmented, swatch, PEN_COLORS};
use crate::canvas::ink_style::{self, Feel};
use crate::*;
use eframe::egui::{Align2, Area, FontId, Id, Order, Rect, RichText, Sense};

/// The page edge the toolbar sits on.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
pub(crate) enum Edge {
    Left,
    Right,
    Top,
    #[default]
    Bottom,
}

impl Edge {
    pub(crate) const ALL: [Edge; 4] = [Edge::Left, Edge::Top, Edge::Bottom, Edge::Right];

    fn name(self) -> &'static str {
        match self {
            Edge::Left => "Left",
            Edge::Right => "Right",
            Edge::Top => "Top",
            Edge::Bottom => "Bottom",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Edge::Left => icons::ARROW_LEFT,
            Edge::Right => icons::ARROW_RIGHT,
            Edge::Top => icons::ARROW_UP,
            Edge::Bottom => icons::ARROW_DOWN,
        }
    }
}

/// Space between buttons, padding inside the pill, width of a divider, and the gap to the page edge.
const GAP: f32 = 4.0;
const PAD: f32 = 8.0;
const SEP: f32 = 9.0;
const MARGIN: f32 = 12.0;
/// Buttons in the pill (type, three pens, highlighter, eraser, lasso, ruler, page background, options) and
/// dividers between groups.
const BUTTONS: usize = 10;
const DIVIDERS: usize = 4;
/// How long the pill takes to slide away or back (seconds).
const SLIDE: f32 = 0.16;
/// How far the pen must have been quiet for a tool change to count as the person's own choice (seconds).
const PEN_QUIET: f64 = 1.0;

/// A touch button is 48 points, a mouse one 44.
fn button(touch: bool) -> f32 {
    if touch {
        48.0
    } else {
        44.0
    }
}

/// The length of the pill along its edge for buttons of size `btn`.
pub(crate) fn length(btn: f32) -> f32 {
    BUTTONS as f32 * btn
        + DIVIDERS as f32 * SEP
        + (BUTTONS + DIVIDERS - 1) as f32 * GAP
        + 2.0 * (PAD + 1.0)
}

/// Where the pill lies: on which edge, and whether its buttons run top to bottom.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Plan {
    pub edge: Edge,
    pub vertical: bool,
}

/// The side edges stack the buttons; the top and bottom edges lay them in a row, unless the page is too
/// narrow for the row (a phone held upright): then the pill stands on the right edge instead.
pub(crate) fn plan(edge: Edge, canvas: Rect, btn: f32) -> Plan {
    match edge {
        Edge::Left | Edge::Right => Plan {
            edge,
            vertical: true,
        },
        Edge::Top | Edge::Bottom if canvas.width() >= length(btn) + 2.0 * MARGIN => Plan {
            edge,
            vertical: false,
        },
        Edge::Top | Edge::Bottom => Plan {
            edge: Edge::Right,
            vertical: true,
        },
    }
}

/// The point on the page the pill is pinned to, and which of its own points sits there.
pub(crate) fn anchor(edge: Edge, canvas: Rect) -> (Pos2, Align2) {
    let c = canvas.center();
    match edge {
        Edge::Bottom => (
            Pos2::new(c.x, canvas.bottom() - MARGIN),
            Align2::CENTER_BOTTOM,
        ),
        Edge::Top => (Pos2::new(c.x, canvas.top() + MARGIN), Align2::CENTER_TOP),
        Edge::Left => (Pos2::new(canvas.left() + MARGIN, c.y), Align2::LEFT_CENTER),
        Edge::Right => (
            Pos2::new(canvas.right() - MARGIN, c.y),
            Align2::RIGHT_CENTER,
        ),
    }
}

/// The handle that calls the pill back: the little bar you see, and the larger area that answers a tap.
pub(crate) fn handle(edge: Edge, canvas: Rect, touch: bool) -> (Rect, Rect) {
    let (len, thick) = (44.0, 5.0);
    let (hit_len, hit_depth) = if touch { (132.0, 40.0) } else { (96.0, 28.0) };
    let c = canvas.center();
    let inset = 4.0;
    let (bar, zone) = match edge {
        Edge::Bottom => (
            Rect::from_center_size(
                Pos2::new(c.x, canvas.bottom() - inset - thick / 2.0),
                Vec2::new(len, thick),
            ),
            Rect::from_center_size(
                Pos2::new(c.x, canvas.bottom() - hit_depth / 2.0),
                Vec2::new(hit_len, hit_depth),
            ),
        ),
        Edge::Top => (
            Rect::from_center_size(
                Pos2::new(c.x, canvas.top() + inset + thick / 2.0),
                Vec2::new(len, thick),
            ),
            Rect::from_center_size(
                Pos2::new(c.x, canvas.top() + hit_depth / 2.0),
                Vec2::new(hit_len, hit_depth),
            ),
        ),
        Edge::Left => (
            Rect::from_center_size(
                Pos2::new(canvas.left() + inset + thick / 2.0, c.y),
                Vec2::new(thick, len),
            ),
            Rect::from_center_size(
                Pos2::new(canvas.left() + hit_depth / 2.0, c.y),
                Vec2::new(hit_depth, hit_len),
            ),
        ),
        Edge::Right => (
            Rect::from_center_size(
                Pos2::new(canvas.right() - inset - thick / 2.0, c.y),
                Vec2::new(thick, len),
            ),
            Rect::from_center_size(
                Pos2::new(canvas.right() - hit_depth / 2.0, c.y),
                Vec2::new(hit_depth, hit_len),
            ),
        ),
    };
    (bar, zone)
}

/// Whether a tool leaves ink or works on it (the pill is for these).
pub(crate) fn is_ink_tool(t: Tool) -> bool {
    !matches!(t, Tool::Type)
}

/// What the toolbar needs to know each frame.
pub(crate) struct Tick {
    /// "Auto-hide while writing" is on.
    pub autohide: bool,
    /// The pen (or a lasso, an eraser) is working on the page right now.
    pub writing: bool,
    /// The handle was tapped.
    pub recall: bool,
    pub tool: Tool,
    /// No pen event for a moment: a changed tool is the person's choice, not the pen's own doing.
    pub pen_quiet: bool,
}

/// Whether the pill is out, and the bits of state that go with it.
#[derive(Clone, Debug)]
pub(crate) struct DockState {
    pub open: bool,
    pub flyout: bool,
    /// The page background picker is open.
    pub paper_open: bool,
    /// The background of the page in front (the app sets it each frame, for the picker to mark).
    pub paper_now: Paper,
    /// A background was chosen in the picker: the app puts it on the page (it holds the page).
    pub paper_pick: Option<Paper>,
    pub rect: Option<Rect>,
    /// The flyout's Delete button was pressed: the app removes the selected ink (it holds the page).
    pub delete: bool,
    last_tool: Tool,
}

impl Default for DockState {
    fn default() -> Self {
        Self {
            open: true,
            flyout: false,
            paper_open: false,
            paper_now: Paper::Plain,
            paper_pick: None,
            rect: None,
            delete: false,
            last_tool: Tool::Type,
        }
    }
}

impl DockState {
    /// Advance one frame.
    pub(crate) fn update(&mut self, f: &Tick) {
        if f.recall {
            self.open = true;
        } else if f.autohide && f.writing {
            self.open = false;
            self.flyout = false;
            self.paper_open = false;
        } else if f.tool != self.last_tool && f.pen_quiet && is_ink_tool(f.tool) {
            self.open = true;
        }
        self.last_tool = f.tool;
        if !is_ink_tool(f.tool) {
            self.flyout = false;
            self.paper_open = false;
        }
    }

    /// The pill is shown (rather than just the handle).
    pub(crate) fn pill_shown(&self, tool: Tool) -> bool {
        self.open && is_ink_tool(tool)
    }
}

/// The pen glyph for a kind of pen.
fn pen_glyph(k: PenKind) -> &'static str {
    match k {
        PenKind::Pencil => icons::PENCIL,
        _ => icons::PEN,
    }
}

/// A round tool button of `btn` points; `selected` tints it. `bar` draws a small stroke sample underneath.
fn tool_btn(
    ui: &mut egui::Ui,
    btn: f32,
    glyph: &str,
    tip: &str,
    selected: bool,
    ink: Option<(Color32, f32)>,
) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(btn), Sense::click());
    let v = ui.visuals();
    if selected {
        ui.painter()
            .rect_filled(rect, btn / 2.0, v.selection.bg_fill);
    } else if r.hovered() {
        ui.painter()
            .rect_filled(rect, btn / 2.0, v.widgets.hovered.weak_bg_fill);
    }
    let glyph_col = match ink {
        Some((c, _)) => c,
        None if selected => accent(ui),
        None => v.text_color(),
    };
    let up = if ink.is_some() { 4.0 } else { 0.0 };
    ui.painter().text(
        rect.center() - Vec2::new(0.0, up),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(20.0),
        glyph_col,
    );
    if let Some((c, w)) = ink {
        let h = w.clamp(1.5, 5.0);
        let at = rect.center() + Vec2::new(0.0, 12.0);
        ui.painter()
            .rect_filled(Rect::from_center_size(at, Vec2::new(16.0, h)), h / 2.0, c);
    }
    super::focus_ring(ui, &r, rect, btn / 2.0);
    let label = tr(tip);
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
    r.tip(tip)
}

/// The glass of the pill and the flyout: the app's glass, with a faint dark hairline on a light page, where
/// a white rim would vanish.
fn dock_glass(ui: &egui::Ui) -> egui::Frame {
    let mut frame = glass(ui);
    if !ui.visuals().dark_mode && !crate::HIGH_CONTRAST.load(std::sync::atomic::Ordering::Relaxed) {
        frame.stroke = EStroke::new(1.0, Color32::from_black_alpha(26));
    }
    frame
}

fn divider(ui: &mut egui::Ui, vertical: bool) {
    let (r, _) = ui.allocate_exact_size(
        if vertical {
            Vec2::new(SEP, 1.0)
        } else {
            Vec2::new(1.0, SEP)
        },
        Sense::hover(),
    );
    let col = ui.visuals().widgets.noninteractive.bg_stroke.color;
    let (a, b) = if vertical {
        (
            r.left_center() + Vec2::new(1.0, 0.0),
            r.right_center() - Vec2::new(1.0, 0.0),
        )
    } else {
        (
            r.center_top() + Vec2::new(0.0, 1.0),
            r.center_bottom() - Vec2::new(0.0, 1.0),
        )
    };
    ui.painter().line_segment([a, b], EStroke::new(1.0, col));
}

/// Draw the toolbar over the page area `canvas`. Call it after the page, every frame.
pub(crate) fn show(ctx: &egui::Context, st: &mut St, canvas: Rect) {
    if !st.p.ink_dock {
        return;
    }
    let touch = st.nav.touch_ui;
    let btn = button(touch);
    let now = ctx.input(|i| i.time);
    let tool = st.canvas.tool;
    let pointer = ctx.input(|i| i.pointer.latest_pos());
    let over_dock = pointer.is_some_and(|p| st.canvas.dock.rect.is_some_and(|r| r.contains(p)));
    let writing = st.canvas.current.is_some()
        || !st.canvas.lasso.is_empty()
        || st.canvas.moving
        || (tool == Tool::Eraser && ctx.input(|i| i.pointer.primary_down()) && !over_dock);
    let plan = plan(st.p.ink_dock_edge, canvas, btn);
    let (bar, zone) = handle(plan.edge, canvas, touch);

    // the handle: always there, ready to be tapped, but only shown when the pill is away
    let mut recall = false;
    let was_shown = st.canvas.dock.pill_shown(tool);
    let zone_id = Id::unique("ink-dock-handle");
    let t_shown = ctx.animate_bool_with_time(zone_id.with("slide"), was_shown, SLIDE);
    if t_shown < 0.999 {
        let reply = Area::new(zone_id)
            .order(Order::Foreground)
            .fixed_pos(zone.min)
            .constrain(false)
            .show(ctx, |ui| {
                let (rect, r) = ui.allocate_exact_size(zone.size(), Sense::click_and_drag());
                let v = ui.visuals();
                let k = (1.0 - t_shown) * if r.hovered() { 1.0 } else { 0.62 };
                let col = if v.dark_mode {
                    Color32::from_white_alpha((150.0 * k) as u8)
                } else {
                    Color32::from_black_alpha((120.0 * k) as u8)
                };
                let grow = if r.hovered() { 1.0 } else { 0.0 };
                let bar_here = bar.translate(rect.min - zone.min).expand(grow);
                ui.painter()
                    .rect_filled(bar_here, bar_here.size().min_elem() / 2.0, col);
                let label = tr("Show the pen toolbar");
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
                r.on_hover_text(label)
            });
        recall = reply.inner.clicked() || reply.inner.drag_started();
    }
    if recall && tool == Tool::Type {
        st.canvas.tool = Tool::Pen;
        st.p.pen = st.p.pen.min(st.p.pens.len().saturating_sub(1));
    }
    let pen_quiet = now - st.canvas.last_pen_at > PEN_QUIET;
    let autohide = st.p.ink_autohide;
    st.canvas.dock.update(&Tick {
        autohide,
        writing,
        recall,
        tool: st.canvas.tool,
        pen_quiet,
    });
    if st.canvas.dock.open && autohide && writing {
        // keep drawing while the slide runs
        ctx.request_repaint();
    }
    let shown = st.canvas.dock.pill_shown(st.canvas.tool);
    let t = ctx.animate_bool_with_time(zone_id.with("slide"), shown, SLIDE);
    if t <= 0.0 {
        st.canvas.dock.rect = None;
        return;
    }

    // the pill
    let (pos, pivot) = anchor(plan.edge, canvas);
    let slide = (1.0 - t) * 24.0;
    let shift = match plan.edge {
        Edge::Bottom => Vec2::new(0.0, slide),
        Edge::Top => Vec2::new(0.0, -slide),
        Edge::Left => Vec2::new(-slide, 0.0),
        Edge::Right => Vec2::new(slide, 0.0),
    };
    let dark = ctx.global_style().visuals.dark_mode;
    let area = Area::new(Id::unique("ink-dock"))
        .order(Order::Foreground)
        .pivot(pivot)
        .fixed_pos(pos + shift)
        .constrain(false)
        .interactable(t > 0.9)
        .show(ctx, |ui| {
            ui.set_opacity(t);
            let radius = ((btn + 2.0 * PAD) / 2.0) as u8;
            let frame = dock_glass(ui)
                .corner_radius(radius)
                .inner_margin(PAD as i8)
                .multiply_with_opacity(t);
            let out = frame.show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(GAP);
                if plan.vertical {
                    ui.vertical(|ui| buttons(ui, st, btn, plan));
                } else {
                    ui.horizontal(|ui| buttons(ui, st, btn, plan));
                }
            });
            // a thin bright line along the top of the glass, where light would catch the rim
            let r = out.response.rect;
            let rr = radius as f32;
            if !plan.vertical || r.height() > 2.0 * rr {
                let y = r.top() + 1.5;
                ui.painter().line_segment(
                    [
                        Pos2::new(r.left() + rr * 0.8, y),
                        Pos2::new(r.right() - rr * 0.8, y),
                    ],
                    EStroke::new(1.0, Color32::from_white_alpha(if dark { 34 } else { 190 })),
                );
            }
            out.response.rect
        });
    let pill = area.inner;
    st.canvas.dock.rect = Some(pill);
    if st.canvas.dock.flyout && st.canvas.dock.paper_open {
        // one sheet at a time: the one opened last stays
        st.canvas.dock.paper_open = false;
    }
    if st.canvas.dock.flyout && t > 0.9 {
        flyout(ctx, st, pill, plan, canvas);
    }
    if st.canvas.dock.paper_open && t > 0.9 {
        super::paper_picker::show(ctx, st, pill, plan, canvas);
    }
}

/// The buttons in the pill.
fn buttons(ui: &mut egui::Ui, st: &mut St, btn: f32, plan: Plan) {
    let dark = ui.visuals().dark_mode;
    let tool = st.canvas.tool;
    if tool_btn(ui, btn, icons::TEXT_AA, "Type", false, None).clicked() {
        st.canvas.tool = Tool::Type;
    }
    divider(ui, plan.vertical);
    for i in 0..st.p.pens.len().min(3) {
        let pen = st.p.pens[i];
        let sel = tool == Tool::Pen && st.p.pen == i;
        let col = c4(ink_style::display_color(pen.color, dark));
        let tip = tf!(
            "{name}, size {width}",
            name = tr(pen.kind.name()),
            width = format!("{:.1}", pen.width)
        );
        let r = tool_btn(
            ui,
            btn,
            pen_glyph(pen.kind),
            &tip,
            sel,
            Some((col, pen.width * 0.5)),
        );
        if r.clicked() {
            if sel {
                st.canvas.dock.flyout = !st.canvas.dock.flyout;
            } else {
                st.canvas.tool = Tool::Pen;
                st.p.pen = i;
                st.dirty = true;
            }
        }
    }
    divider(ui, plan.vertical);
    let hl = c4(st.p.hl_color).to_opaque();
    let r = tool_btn(
        ui,
        btn,
        icons::HIGHLIGHTER,
        "Highlighter (H): see-through colour over your notes",
        tool == Tool::Highlighter,
        Some((hl, st.p.hl_width * 0.2)),
    );
    if r.clicked() {
        if tool == Tool::Highlighter {
            st.canvas.dock.flyout = !st.canvas.dock.flyout;
        } else {
            st.canvas.tool = Tool::Highlighter;
        }
    }
    if tool_btn(
        ui,
        btn,
        icons::ERASER,
        "Eraser (E)",
        tool == Tool::Eraser,
        None,
    )
    .clicked()
    {
        if tool == Tool::Eraser {
            st.canvas.dock.flyout = !st.canvas.dock.flyout;
        } else {
            st.canvas.tool = Tool::Eraser;
        }
    }
    if tool_btn(
        ui,
        btn,
        icons::LASSO,
        "Select ink",
        tool == Tool::Lasso,
        None,
    )
    .clicked()
    {
        st.canvas.tool = Tool::Lasso;
    }
    divider(ui, plan.vertical);
    let ruler = st.canvas.ruler.on;
    if tool_btn(
        ui,
        btn,
        icons::RULER,
        "Ruler: draw along its edge; drag to move, knob to turn",
        ruler,
        None,
    )
    .clicked()
    {
        st.canvas.ruler.on = !ruler;
    }
    let paper = st.canvas.dock.paper_open;
    if tool_btn(ui, btn, icons::SQUARES_FOUR, "Page background", paper, None).clicked() {
        st.canvas.dock.paper_open = !paper;
        st.canvas.dock.flyout = false;
    }
    divider(ui, plan.vertical);
    let open = st.canvas.dock.flyout;
    if tool_btn(
        ui,
        btn,
        icons::COLOUR,
        "Colour, size and toolbar options",
        open,
        None,
    )
    .clicked()
    {
        st.canvas.dock.flyout = !open;
    }
}

/// Where a sheet that opens from the pill sits: against the pill, on the side facing into the page.
pub(super) fn sheet_anchor(plan: Plan, pill: Rect) -> (Pos2, Align2) {
    match plan.edge {
        Edge::Bottom => (
            Pos2::new(pill.center().x, pill.top() - 8.0),
            Align2::CENTER_BOTTOM,
        ),
        Edge::Top => (
            Pos2::new(pill.center().x, pill.bottom() + 8.0),
            Align2::CENTER_TOP,
        ),
        Edge::Left => (
            Pos2::new(pill.right() + 8.0, pill.center().y),
            Align2::LEFT_CENTER,
        ),
        Edge::Right => (
            Pos2::new(pill.left() - 8.0, pill.center().y),
            Align2::RIGHT_CENTER,
        ),
    }
}

/// The glass of a sheet you read on: more solid than the pill, so ink behind it does not show through.
pub(super) fn sheet_glass(ui: &egui::Ui) -> egui::Frame {
    let mut frame = dock_glass(ui).corner_radius(18).inner_margin(14);
    let [r, g, b, _] = frame.fill.to_srgba_unmultiplied();
    frame.fill = Color32::from_rgba_unmultiplied(r, g, b, 252);
    frame
}

/// Colour, width and feel of the tool in hand, and where the toolbar lives.
fn flyout(ctx: &egui::Context, st: &mut St, pill: Rect, plan: Plan, canvas: Rect) {
    let (pos, pivot) = sheet_anchor(plan, pill);
    let tool = st.canvas.tool;
    let width = (canvas.width() - 2.0 * MARGIN).clamp(220.0, 292.0);
    let area = Area::new(Id::unique("ink-dock-flyout"))
        .order(Order::Foreground)
        .pivot(pivot)
        .fixed_pos(pos)
        .constrain_to(canvas.shrink(MARGIN * 0.5))
        .show(ctx, |ui| {
            sheet_glass(ui).show(ui, |ui| {
                ui.set_width(width - 28.0);
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 10.0);
                let inner = ui.available_width();
                flyout_body(ui, st, tool, inner);
            });
        });
    let rect = area.response.rect;
    // a press anywhere else puts the flyout away again
    let pressed_elsewhere = ctx.input(|i| {
        i.pointer.any_pressed()
            && i.pointer
                .press_origin()
                .is_some_and(|p| !rect.contains(p) && !pill.contains(p))
    });
    if pressed_elsewhere {
        st.canvas.dock.flyout = false;
    }
}

fn flyout_body(ui: &mut egui::Ui, st: &mut St, tool: Tool, inner: f32) {
    let dark = ui.visuals().dark_mode;
    let before = (
        *st.pen(),
        st.p.hl_color,
        st.p.hl_width,
        st.p.eraser_size,
        st.p.erase_partial,
        st.p.pressure_curve,
    );
    match tool {
        Tool::Highlighter => {
            ui.horizontal_wrapped(|ui| {
                for c in [
                    [253, 224, 71, 120],
                    [134, 239, 172, 120],
                    [249, 168, 212, 120],
                    [125, 211, 252, 120],
                    [253, 186, 116, 120],
                    [196, 181, 253, 120],
                ] {
                    if swatch(ui, c, st.p.hl_color == c).clicked() {
                        st.p.hl_color = c;
                    }
                }
            });
            labelled_slider(
                ui,
                "Size",
                inner,
                &mut st.p.hl_width,
                6.0..=40.0,
                "How thick the highlighter is",
            );
        }
        Tool::Eraser => {
            let opts = [
                (
                    "Part of a stroke",
                    "Erases only where you rub, like a real eraser",
                ),
                ("Whole stroke", "Erases every stroke it touches, in one go"),
            ];
            if let Some(i) = segmented(ui, &opts, usize::from(!st.p.erase_partial)) {
                st.p.erase_partial = i == 0;
            }
            labelled_slider(
                ui,
                "Size",
                inner,
                &mut st.p.eraser_size,
                3.0..=40.0,
                "How big the eraser is",
            );
        }
        Tool::Lasso => {
            let n = st.canvas.selected.len();
            ui.add(
                egui::Label::new(
                    RichText::new(tr(if n == 0 {
                        "Draw a loop around ink to select it, then drag to move it."
                    } else {
                        "Drag the selection to move it, or delete it."
                    }))
                    .size(13.0),
                )
                .wrap(),
            );
            ui.add_enabled_ui(n > 0, |ui| {
                if ui.button(ti(icons::TRASH, "Delete selection")).clicked() {
                    st.canvas.dock.delete = true;
                }
            });
        }
        _ => {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                for c in PEN_COLORS {
                    // the swatch shows the colour the ink will have on this page
                    let shown = ink_style::display_color(c, dark);
                    let cur = st.pen().color == c;
                    if swatch(ui, shown, cur).clicked() {
                        st.pen().color = c;
                    }
                }
            });
            let mut w = st.pen().width;
            labelled_slider(ui, "Size", inner, &mut w, 0.5..=16.0, "Pen thickness");
            st.pen().width = w;
            if st.p.pressure {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Pressure")).size(11.0).weak());
                });
                let opts: Vec<(&str, &str)> =
                    Feel::ALL.iter().map(|f| (f.name(), f.tip())).collect();
                let cur = Feel::ALL
                    .iter()
                    .position(|f| *f == Feel::nearest(st.p.pressure_curve))
                    .unwrap_or(1);
                if let Some(i) = segmented(ui, &opts, cur) {
                    st.p.pressure_curve = Feel::ALL[i].gamma();
                }
            }
        }
    }
    ui.separator();
    if ui
        .checkbox(&mut st.p.ink_autohide, tr("Auto-hide while writing"))
        .on_hover_text(tr(
            "The toolbar slides away while the pen writes. Tap the thin bar at the edge to bring it back",
        ))
        .changed()
    {
        st.dirty = true;
    }
    ui.horizontal(|ui| {
        let (label, _) = ui.allocate_exact_size(Vec2::new(54.0, 44.0), Sense::hover());
        ui.painter().text(
            label.left_center(),
            Align2::LEFT_CENTER,
            tr("Dock to"),
            FontId::proportional(11.0),
            ui.visuals().weak_text_color(),
        );
        for e in Edge::ALL {
            let on = st.p.ink_dock_edge == e;
            if icon_btn(ui, e.icon(), e.name(), on).clicked() {
                st.p.ink_dock_edge = e;
                st.dirty = true;
            }
        }
    });
    let after = (
        *st.pen(),
        st.p.hl_color,
        st.p.hl_width,
        st.p.eraser_size,
        st.p.erase_partial,
        st.p.pressure_curve,
    );
    if after != before {
        st.dirty = true;
    }
}

#[cfg(test)]
/// The texts the toolbar and its settings show that reach the screen through a variable, where the scan in
/// `i18n` cannot see them.
pub(crate) fn indirect_texts() -> Vec<&'static str> {
    let mut v = vec![
        "Type",
        "Select ink",
        "Eraser (E)",
        "Highlighter (H): see-through colour over your notes",
        "Colour, size and toolbar options",
        "Pen thickness",
        "{name}, size {width}",
        "Show the pen toolbar",
        "Ruler: draw along its edge; drag to move, knob to turn",
        "Page background",
        "Pressure",
        "Size",
        "Dock to",
        "Delete selection",
        "Draw a loop around ink to select it, then drag to move it.",
        "Drag the selection to move it, or delete it.",
        "Floating pen toolbar",
        "A glass pill over the page with three quick pens, the highlighter, eraser and lasso.",
        "Auto-hide the pen toolbar",
        "It slides away while the pen writes; tap the thin bar at the page edge to bring it back.",
    ];
    for f in Feel::ALL {
        v.push(f.name());
        v.push(f.tip());
    }
    for e in Edge::ALL {
        v.push(e.name());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas() -> Rect {
        Rect::from_min_size(Pos2::new(100.0, 60.0), Vec2::new(1000.0, 700.0))
    }

    fn frame(autohide: bool, writing: bool, recall: bool, tool: Tool) -> Tick {
        Tick {
            autohide,
            writing,
            recall,
            tool,
            pen_quiet: true,
        }
    }

    #[test]
    fn writing_slides_the_toolbar_away_and_it_stays_away_until_recalled() {
        let mut d = DockState::default();
        d.update(&frame(true, false, false, Tool::Pen));
        assert!(d.open, "open before the first stroke");
        d.update(&frame(true, true, false, Tool::Pen));
        assert!(!d.open, "gone while the pen writes");
        for _ in 0..30 {
            d.update(&frame(true, false, false, Tool::Pen));
        }
        assert!(
            !d.open,
            "and it does not wander back by itself after the pen lifts"
        );
        d.update(&frame(true, false, true, Tool::Pen));
        assert!(d.open, "a tap on the edge handle calls it back");
        assert!(d.pill_shown(Tool::Pen));
    }

    #[test]
    fn with_auto_hide_off_the_toolbar_stays_while_writing() {
        let mut d = DockState::default();
        for _ in 0..5 {
            d.update(&frame(false, true, false, Tool::Pen));
        }
        assert!(d.open);
    }

    #[test]
    fn writing_puts_the_flyout_away() {
        let mut d = DockState {
            flyout: true,
            ..Default::default()
        };
        d.update(&frame(true, true, false, Tool::Pen));
        assert!(!d.flyout);
        d.flyout = true;
        d.update(&frame(false, true, false, Tool::Pen));
        assert!(d.flyout, "kept when the toolbar stays");
    }

    #[test]
    fn choosing_another_tool_elsewhere_brings_the_toolbar_back() {
        let mut d = DockState::default();
        d.update(&frame(true, true, false, Tool::Pen));
        assert!(!d.open);
        d.update(&frame(true, false, false, Tool::Pen));
        // the ribbon's eraser button
        d.update(&frame(true, false, false, Tool::Eraser));
        assert!(d.open);
    }

    #[test]
    fn the_pens_own_tool_changes_do_not_bring_it_back() {
        // the barrel button turns the pen into an eraser while the pen is on the glass, and back
        let mut d = DockState::default();
        d.update(&frame(true, true, false, Tool::Pen));
        let busy = |tool| Tick {
            pen_quiet: false,
            ..frame(true, false, false, tool)
        };
        d.update(&busy(Tool::Eraser));
        d.update(&busy(Tool::Pen));
        assert!(!d.open);
    }

    #[test]
    fn type_mode_shows_only_the_handle() {
        let mut d = DockState::default();
        d.update(&frame(true, false, false, Tool::Type));
        assert!(d.open);
        assert!(!d.pill_shown(Tool::Type), "no pill over typed notes");
        assert!(d.pill_shown(Tool::Highlighter));
        assert!(d.pill_shown(Tool::Lasso));
        assert!(!is_ink_tool(Tool::Type));
    }

    #[test]
    fn the_pill_lies_in_a_row_on_the_top_and_bottom_and_in_a_stack_on_the_sides() {
        let c = canvas();
        for e in [Edge::Top, Edge::Bottom] {
            let p = plan(e, c, 44.0);
            assert_eq!(
                p,
                Plan {
                    edge: e,
                    vertical: false
                }
            );
        }
        for e in [Edge::Left, Edge::Right] {
            let p = plan(e, c, 44.0);
            assert_eq!(
                p,
                Plan {
                    edge: e,
                    vertical: true
                }
            );
        }
    }

    #[test]
    fn a_page_too_narrow_for_the_row_gets_the_stack_on_the_right() {
        let phone = Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 700.0));
        assert!(length(48.0) + 2.0 * MARGIN > 360.0, "the row would not fit");
        let p = plan(Edge::Bottom, phone, 48.0);
        assert_eq!(
            p,
            Plan {
                edge: Edge::Right,
                vertical: true
            }
        );
        // and a landscape phone is wide enough
        let wide = Rect::from_min_size(Pos2::ZERO, Vec2::new(780.0, 360.0));
        assert!(!plan(Edge::Bottom, wide, 48.0).vertical);
    }

    #[test]
    fn the_stack_fits_a_short_page_with_room_to_spare() {
        // 10 buttons of 48 and the dividers: well under a 700 pt tall page
        assert!(length(48.0) < 700.0);
        assert!(length(44.0) < length(48.0));
    }

    #[test]
    fn the_pill_is_pinned_to_its_edge_and_centred_along_it() {
        let c = canvas();
        let (p, pivot) = anchor(Edge::Bottom, c);
        assert_eq!(p, Pos2::new(c.center().x, c.bottom() - MARGIN));
        assert_eq!(pivot, Align2::CENTER_BOTTOM);
        let (p, pivot) = anchor(Edge::Left, c);
        assert_eq!(p, Pos2::new(c.left() + MARGIN, c.center().y));
        assert_eq!(pivot, Align2::LEFT_CENTER);
        let (p, _) = anchor(Edge::Top, c);
        assert_eq!(p.y, c.top() + MARGIN);
        let (p, _) = anchor(Edge::Right, c);
        assert_eq!(p.x, c.right() - MARGIN);
    }

    #[test]
    fn the_handle_sits_on_the_edge_and_is_big_enough_to_tap() {
        let c = canvas();
        for e in Edge::ALL {
            for touch in [false, true] {
                let (bar, zone) = handle(e, c, touch);
                assert!(c.contains_rect(zone), "{e:?} zone is on the page");
                assert!(zone.contains_rect(bar), "{e:?} bar is inside its zone");
                let tap = zone.width().min(zone.height());
                assert!(tap >= if touch { 40.0 } else { 28.0 }, "{e:?} {touch}");
                assert!(zone.width().max(zone.height()) >= 96.0);
                // the zone touches the page edge it belongs to
                match e {
                    Edge::Bottom => assert_eq!(zone.bottom(), c.bottom()),
                    Edge::Top => assert_eq!(zone.top(), c.top()),
                    Edge::Left => assert_eq!(zone.left(), c.left()),
                    Edge::Right => assert_eq!(zone.right(), c.right()),
                }
            }
        }
    }

    #[test]
    fn the_edge_is_remembered_between_sessions() {
        let mut p = Prefs::default();
        assert!(p.ink_dock && p.ink_autohide, "on by default");
        assert_eq!(p.ink_dock_edge, Edge::Bottom);
        p.ink_dock_edge = Edge::Left;
        p.ink_autohide = false;
        let back: Prefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back.ink_dock_edge, Edge::Left);
        assert!(!back.ink_autohide);
        // a settings file from before the toolbar existed gets the defaults
        let old: Prefs = serde_json::from_str("{\"dark\":true}").unwrap();
        assert!(old.dark && old.ink_dock && old.ink_autohide);
        assert_eq!(old.ink_dock_edge, Edge::Bottom);
    }
}
