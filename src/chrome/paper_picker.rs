//! The page background picker: a sheet of frosted glass that opens from the pen toolbar, with a small sample
//! of each background. Choosing one puts it on the page in front (one undo step) and closes the sheet.

use super::ink_dock::{self, Plan};
use crate::canvas::paper;
use crate::*;
use eframe::egui::{Align2, Area, FontId, Id, Order, Rect, RichText, Sense};

/// Tiles per row, and the gap between them.
const COLUMNS: usize = 3;
const GAP: f32 = 8.0;
/// Height of a tile's sample compared with its width, and room for the label under it.
const ASPECT: f32 = 0.68;
const LABEL: f32 = 20.0;

/// The width of one tile on a sheet `inner` wide: a sample big enough to read, and a touch target of 44 or more.
pub(crate) fn tile_size(inner: f32) -> Vec2 {
    let w = ((inner - GAP * (COLUMNS as f32 - 1.0)) / COLUMNS as f32).clamp(64.0, 96.0);
    Vec2::new(w, (w * ASPECT).max(44.0))
}

pub(super) fn show(ctx: &egui::Context, st: &mut St, pill: Rect, plan: Plan, canvas: Rect) {
    let (pos, pivot) = ink_dock::sheet_anchor(plan, pill);
    let current = st.canvas.dock.paper_now;
    let mut pick = None;
    let width = (canvas.width() - 24.0).clamp(220.0, 316.0);
    let area = Area::new(Id::unique("paper-picker"))
        .order(Order::Foreground)
        .pivot(pivot)
        .fixed_pos(pos)
        .constrain_to(canvas.shrink(6.0))
        .show(ctx, |ui| {
            ink_dock::sheet_glass(ui).show(ui, |ui| {
                ui.set_width(width - 28.0);
                ui.spacing_mut().item_spacing = Vec2::new(GAP, 6.0);
                ui.label(
                    RichText::new(tr("Page background"))
                        .size(13.0)
                        .strong()
                        .color(ui.visuals().text_color()),
                );
                let tile = tile_size(ui.available_width());
                let pal = paper::Palette::of(ui);
                for row in PAPERS.chunks(COLUMNS) {
                    ui.horizontal(|ui| {
                        for (p, ..) in row {
                            if let Some(p) = tile_ui(ui, *p, *p == current, tile, &pal) {
                                pick = Some(p);
                            }
                        }
                    });
                }
            });
        });
    if let Some(p) = pick {
        st.canvas.dock.paper_pick = Some(p);
        st.canvas.dock.paper_open = false;
    }
    // a press anywhere else puts the sheet away again
    let rect = area.response.rect;
    let pressed_elsewhere = ctx.input(|i| {
        i.pointer.any_pressed()
            && i.pointer
                .press_origin()
                .is_some_and(|p| !rect.contains(p) && !pill.contains(p))
    });
    if pressed_elsewhere {
        st.canvas.dock.paper_open = false;
    }
}

/// One background: a sample on the page surface and its name. Returns it when tapped.
fn tile_ui(
    ui: &mut egui::Ui,
    p: Paper,
    selected: bool,
    tile: Vec2,
    pal: &paper::Palette,
) -> Option<Paper> {
    let (rect, r) = ui.allocate_exact_size(Vec2::new(tile.x, tile.y + LABEL), Sense::click());
    let sample = Rect::from_min_size(rect.min, tile);
    let v = ui.visuals();
    let acc = accent(ui);
    let painter = ui.painter();
    painter.rect_filled(sample, 8.0, v.extreme_bg_color);
    paper::paint_preview(
        &painter.with_clip_rect(sample.shrink(1.0)),
        sample.shrink(1.0),
        p,
        pal,
    );
    let rim = if selected {
        EStroke::new(2.0, acc)
    } else if r.hovered() {
        EStroke::new(1.5, v.text_color().gamma_multiply(0.55))
    } else {
        v.widgets.noninteractive.bg_stroke
    };
    painter.rect_stroke(sample, 8.0, rim, egui::StrokeKind::Inside);
    painter.text(
        Pos2::new(rect.center().x, rect.bottom() - 2.0),
        Align2::CENTER_BOTTOM,
        tr(paper::name(p)),
        FontId::proportional(11.0),
        if selected { acc } else { v.text_color() },
    );
    let label = tr(paper::name(p));
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
    let r = r.on_hover_text(tr(paper::tip(p)));
    r.clicked().then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_stay_big_enough_to_hit_on_every_width() {
        for inner in [200.0, 260.0, 288.0, 400.0] {
            let t = tile_size(inner);
            assert!(t.x >= 64.0 && t.x <= 96.0, "{inner}: {t:?}");
            assert!(t.y >= 44.0, "{inner}: {t:?}");
            assert!(
                (t.y + LABEL).min(t.x) >= 44.0,
                "a 44 point target either way at {inner}"
            );
        }
    }

    #[test]
    fn three_tiles_and_their_gaps_fit_the_sheet() {
        let inner = 288.0;
        let t = tile_size(inner);
        assert!(t.x * COLUMNS as f32 + GAP * (COLUMNS as f32 - 1.0) <= inner + 0.01);
    }

    #[test]
    fn six_backgrounds_make_two_rows_of_three() {
        assert_eq!(PAPERS.len(), 6);
        let rows: Vec<usize> = PAPERS.chunks(COLUMNS).map(|r| r.len()).collect();
        assert_eq!(rows, vec![3, 3]);
    }
}
