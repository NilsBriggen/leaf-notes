//! The `[[backlinks]]` panel: every page that links to the one in front, with the line that links here, where it
//! lives, and a way to open it, here or beside this page (split view).

use crate::*;
use eframe::egui::{Align2, FontId, Rect, RichText, Sense};

/// A page that links here.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Backlink {
    pub id: u64,
    pub title: String,
    /// `Notebook › Section`.
    pub path: String,
    /// The line with the link in it.
    pub line: String,
    pub at: (usize, usize, usize),
}

/// Every page of `store` other than `here` whose notes link to the page titled `title` (`[[title]]`, any case).
pub(crate) fn backlinks(store: &Store, here: (usize, usize, usize), title: &str) -> Vec<Backlink> {
    let t = title.trim().to_lowercase();
    if t.is_empty() {
        return vec![];
    }
    let needle = format!("[[{t}]]");
    let mut out = vec![];
    for (a, n) in store.notebooks.iter().enumerate() {
        for (b, s) in n.sections.iter().enumerate() {
            for (c, p) in s.pages.iter().enumerate() {
                if (a, b, c) == here {
                    continue;
                }
                let lines = p.blocks.iter().flat_map(|bl| match &bl.kind {
                    Kind::Text { text, .. } => text.lines().map(str::to_string).collect::<Vec<_>>(),
                    Kind::Checklist { items } => items.iter().map(|(_, x)| x.clone()).collect(),
                    _ => vec![],
                });
                let hit = lines.into_iter().find(|l| l.to_lowercase().contains(&needle));
                if let Some(line) = hit {
                    let line = line.trim().trim_start_matches(['>', '-', '*', ' ']).trim().to_string();
                    let mut short: String = line.chars().take(140).collect();
                    if line.chars().count() > 140 {
                        short.push('…');
                    }
                    out.push(Backlink { id: p.id, title: p.title.clone(), path: format!("{} › {}", n.name, s.name), line: short, at: (a, b, c) });
                }
            }
        }
    }
    out
}

/// What a row of the panel asked for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum BacklinkAction {
    Open((usize, usize, usize)),
    Beside(u64),
}

/// The panel's rows (inside a popup or sheet): title, where it lives, the line that links here; tap to open, the
/// columns button to open it beside this page.
pub(crate) fn backlinks_panel(ui: &mut egui::Ui, links: &[Backlink], here_title: &str) -> Option<BacklinkAction> {
    let p = super::pal(ui);
    let mut act = None;
    ui.set_width(340.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(icons::LINK).size(15.0).color(accent(ui)));
        ui.label(RichText::new(tf!("Linked from {n} page(s)", n = links.len())).font(super::bold(14.0)).color(p.text));
    });
    ui.label(RichText::new(tf!("Pages with [[{title}]] in their notes.", title = here_title.trim())).size(12.0).color(p.text2));
    ui.add_space(4.0);
    egui::ScrollArea::vertical().id_salt("backlinks").max_height(360.0).auto_shrink([false, true]).show(ui, |ui| {
        for l in links {
            let h = 68.0;
            let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::click());
            let beside = Rect::from_min_size(Pos2::new(rect.right() - 48.0, rect.top() + (h - 48.0) / 2.0), Vec2::splat(48.0));
            let rb = ui.interact(beside, ui.scope_id().with(("beside", l.id)), Sense::click());
            if r.hovered() && !rb.hovered() {
                ui.painter().rect_filled(rect, 10.0, p.hover);
            }
            let x = rect.left() + 10.0;
            let w = rect.width() - 10.0 - 52.0;
            let title = if l.title.trim().is_empty() { tr("Untitled page").to_string() } else { l.title.clone() };
            let fit = |text: String, font: FontId| {
                let g = ui.painter().layout_no_wrap(text.clone(), font.clone(), p.text);
                if g.size().x <= w {
                    return text;
                }
                let mut s: String = text.clone();
                while !s.is_empty() && ui.painter().layout_no_wrap(format!("{s}…"), font.clone(), p.text).size().x > w {
                    s.pop();
                }
                format!("{s}…")
            };
            ui.painter().text(Pos2::new(x, rect.top() + 8.0), Align2::LEFT_TOP, fit(title.clone(), super::bold(14.0)), super::bold(14.0), p.text);
            ui.painter().text(
                Pos2::new(x, rect.top() + 27.0),
                Align2::LEFT_TOP,
                fit(l.path.clone(), FontId::proportional(11.5)),
                FontId::proportional(11.5),
                p.text2,
            );
            ui.painter().text(
                Pos2::new(x, rect.top() + 44.0),
                Align2::LEFT_TOP,
                fit(l.line.clone(), FontId::proportional(12.5)),
                FontId::proportional(12.5),
                p.ink,
            );
            if rb.hovered() {
                ui.painter().circle_filled(beside.center(), super::CAP_DISC, p.sel);
            }
            ui.painter().text(beside.center(), Align2::CENTER_CENTER, icons::COLUMNS, FontId::proportional(18.0), if rb.hovered() { p.ink } else { p.text2 });
            let open = tf!("Open “{title}”", title = title);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &open));
            let side = tr("Open it beside this page (split view)");
            rb.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, side));
            if rb.on_hover_text(side).clicked() {
                act = Some(BacklinkAction::Beside(l.id));
            } else if r.clicked() {
                act = Some(BacklinkAction::Open(l.at));
            }
        }
    });
    act
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backlinks_find_the_line_that_links_here_in_any_case() {
        let mut s = sample();
        let target = s.notebooks[0].sections[0].pages[0].title.clone();
        let mut p = Page::new("Exam prep");
        p.blocks.push(block(0.0, 0.0, 300.0, Kind::Text { text: format!("intro\n- see [[{}]] for the proof", target.to_uppercase()), heading: 0 }));
        s.notebooks[0].sections[0].pages.push(p);
        let n = s.notebooks[0].sections[0].pages.len();
        let links = backlinks(&s, (0, 0, 0), &target);
        let l = links.iter().find(|l| l.title == "Exam prep").expect("found");
        assert_eq!(l.line, format!("see [[{}]] for the proof", target.to_uppercase()));
        assert_eq!(l.at, (0, 0, n - 1));
        assert!(l.path.contains(" › "));
        assert!(backlinks(&s, (0, 0, 0), "  ").is_empty(), "an untitled page has no links");
    }
}
