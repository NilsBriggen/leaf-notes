//! The dialog that opens when something is shared into the app: notebook, section, page (or a new page), then Add.
use super::sheet::{self, Reveal};
use crate::share::{self, Dest, ShareDraft};
use crate::touch::{self, TapExt};
use crate::*;
use eframe::egui::{Align, Atom, Layout, RichText};

/// A name that fits a chip: at most `max` characters.
fn short(s: &str, max: usize) -> String {
    let s = if s.trim().is_empty() {
        tr("Untitled page").to_string()
    } else {
        s.trim().to_string()
    };
    if s.chars().count() <= max {
        s
    } else {
        s.chars().take(max - 1).collect::<String>() + "…"
    }
}

/// A choice in a row of choices: 44 dp high on a touch layout.
fn chip(ui: &mut egui::Ui, text: &str, selected: bool, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        touch::button(RichText::new(text))
            .selected(selected)
            .corner_radius(10),
    )
}

/// What the title row and the Cancel / Add row take of the dialog, in dp (the part between them scrolls).
fn pinned(phone: bool) -> f32 {
    if phone {
        52.0 + 128.0
    } else {
        48.0 + 108.0
    }
}

impl NotesApp {
    /// One frame of the share dialog. Gives the draft back while it stays open; adding it to the notes or cancelling
    /// ends it (a cancelled draft's temporary files go with it, see `ShareDraft`'s `Drop`).
    ///
    /// The title row and the Cancel / Add row stay put; what is between them scrolls when the room is short (a phone
    /// with the keyboard up), so Add is always one tap away.
    pub(crate) fn share_window(
        &mut self,
        ctx: &egui::Context,
        mut d: ShareDraft,
    ) -> Option<ShareDraft> {
        let (mut add, mut cancel, mut vanished) = (false, false, false);
        let mut pick: Option<Dest> = None;
        let fit = sheet::Fit::of(ctx, &self.st);
        let store = &self.store;
        // with so little room that the title row and the buttons alone fill it (a phone on its side, keyboard up) the whole
        // dialog scrolls instead
        let base = sheet::Spec::new(500.0).margin(20);
        let tight = fit.max_h(&base) < pinned(fit.phone) + 120.0;
        let spec = if tight { base } else { base.no_scroll() };
        sheet::modal(ctx, fit, egui::Id::unique("share"), spec, |ui, room_h| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(tr("Add to a page"))
                        .font(rich::serif(22.0))
                        .color(ui.visuals().strong_text_color()),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            touch::button(RichText::new("✕").size(15.0)).frame_when_inactive(false),
                        )
                        .tip("Cancel")
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });
            ui.add_space(4.0);

            let place = d.dest.and_then(|dest| {
                let nb = store.notebooks.iter().find(|n| n.id == dest.nb)?;
                Some((dest, nb, nb.sections.iter().find(|s| s.id == dest.sec)?))
            });
            let Some((dest, nb, sec)) = place else {
                // nothing can be written to (every section is locked), or the place vanished under the dialog: ask again
                vanished = d.dest.is_some();
                ui.label(tr(
                    "Every section is locked. Unlock one first, then share again.",
                ));
                ui.add_space(8.0);
                if ui.add(touch::button(tr("Cancel"))).clicked() {
                    cancel = true;
                }
                return;
            };

            let middle_h = (room_h - pinned(fit.phone)).max(80.0);
            let mut middle = |ui: &mut egui::Ui| {
                // what is being added
                for it in d.items.iter().take(3) {
                    let (icon, line) = it.preview();
                    ui.add(
                        egui::Label::new(RichText::new(format!("{icon}  {line}")).weak())
                            .truncate(),
                    );
                }
                if d.items.len() > 3 {
                    ui.label(RichText::new(tf!("+ {n} more", n = d.items.len() - 3)).weak());
                }
                ui.add_space(8.0);

                ui.label(RichText::new(tr("Notebook")).small().weak());
                ui.horizontal_wrapped(|ui| {
                    for n in &store.notebooks {
                        let usable = n.sections.iter().find(|s| share::writable(s));
                        if chip(ui, &short(&n.name, 24), n.id == nb.id, usable.is_some()).clicked()
                            && n.id != nb.id
                        {
                            if let Some(s) = usable {
                                pick = Some(Dest {
                                    nb: n.id,
                                    sec: s.id,
                                    page: None,
                                });
                            }
                        }
                    }
                });
                ui.add_space(4.0);
                ui.label(RichText::new(tr("Section")).small().weak());
                ui.horizontal_wrapped(|ui| {
                    for s in &nb.sections {
                        let open = share::writable(s);
                        let label = if open {
                            short(&s.name, 24)
                        } else {
                            format!("🔒 {}", short(&s.name, 22))
                        };
                        if chip(ui, &label, s.id == sec.id, open).clicked() && s.id != sec.id {
                            pick = Some(Dest {
                                nb: nb.id,
                                sec: s.id,
                                page: None,
                            });
                        }
                    }
                });
                ui.add_space(4.0);
                ui.label(RichText::new(tr("Page")).small().weak());
                // The list is as tall for every section of the notebook, so tapping a section or a page never moves the
                // buttons under the finger: as tall as the longest one (at most what the room leaves)
                let row_h = touch::tap(30.0);
                let rows = nb
                    .sections
                    .iter()
                    .map(|s| 1 + share::target_pages(s).count())
                    .max()
                    .unwrap_or(1)
                    .max(4);
                let list_h = (rows as f32 * (row_h + ui.spacing().item_spacing.y))
                    .min((middle_h - 330.0).clamp(110.0, 260.0));
                egui::ScrollArea::vertical()
                    .id_salt("share-pages")
                    .min_scrolled_height(list_h)
                    .max_height(list_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let row = |ui: &mut egui::Ui, text: String, selected: bool| {
                            ui.add(
                                touch::button((RichText::new(text), Atom::grow()))
                                    .selected(selected)
                                    .corner_radius(8)
                                    .min_size(egui::vec2(ui.available_width(), row_h))
                                    .truncate(),
                            )
                        };
                        if row(ui, tr("＋  New page here").to_string(), dest.page.is_none())
                            .clicked()
                        {
                            pick = Some(Dest { page: None, ..dest });
                        }
                        for (_, p) in share::target_pages(sec) {
                            let text = format!(
                                "{}{}",
                                if p.level > 0 { "     ↳ " } else { "" },
                                short(&p.title, 60)
                            );
                            if row(ui, text, dest.page == Some(p.id)).clicked() {
                                pick = Some(Dest {
                                    page: Some(p.id),
                                    ..dest
                                });
                            }
                        }
                    });
                ui.add_space(6.0);
                // always there (greyed out for an existing page), so the dialog keeps its height
                ui.add_enabled_ui(dest.page.is_none(), |ui| {
                    let r = ui
                        .add(
                            egui::TextEdit::singleline(&mut d.title)
                                .id(egui::Id::unique("share-title"))
                                .hint_text(tr("Title of the new page"))
                                .desired_width(f32::INFINITY)
                                .min_tap(Vec2::new(0.0, 28.0)),
                        )
                        .reveal();
                    if r.changed() {
                        d.title_edited = true;
                    }
                });
            };
            if tight {
                middle(ui)
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("share-body")
                    .max_height(middle_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| middle(ui));
            }

            ui.add_space(6.0);
            let where_to = match dest
                .page
                .and_then(|id| sec.pages.iter().find(|p| p.id == id))
            {
                Some(p) => short(&p.title, 40),
                None => tr("a new page").to_string(),
            };
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "→  {}  ›  {}  ›  {}",
                        short(&nb.name, 24),
                        short(&sec.name, 24),
                        where_to
                    ))
                    .weak(),
                )
                .truncate(),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                let size = Vec2::new(w, touch::tap(32.0));
                if ui.add(touch::button(tr("Cancel")).min_size(size)).clicked() {
                    cancel = true;
                }
                if ui
                    .add(
                        touch::button(RichText::new(tr("Add")).color(Color32::WHITE))
                            .fill(accent_base())
                            .min_size(size),
                    )
                    .clicked()
                {
                    add = true;
                }
            });
        });
        // a tap beside the dialog does not throw the share away: only Cancel, ✕, Esc and Back do
        if cancel {
            return None;
        }
        if vanished {
            let open = self.open_dest();
            d.dest = share::resolve(&self.store, None, open);
        }
        if let Some(p) = pick {
            d.dest = Some(p);
            if p.page.is_none() && !d.title_edited {
                d.title = share::page_title(&d.items);
            }
        }
        if add && !self.commit_share(&mut d) {
            return Some(d);
        }
        if add {
            None
        } else {
            Some(d)
        }
    }
}
