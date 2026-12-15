//! The Study pack: flashcards proposed from the page in front (its star flags with the ink and the recording
//! around them, and its card-like notes), kept as a deck (SM-2 spaced repetition) or exported to Anki.

use crate::*;
use eframe::egui::{Align, Layout, Rect, RichText, Sense};
use leafnotes_core::{anki, study_pack};

/// The proposal, while the dialog is open.
pub(crate) struct PackDraft {
    pub page: u64,
    pub title: String,
    pub cards: Vec<study_pack::PackCard>,
    pub keep: Vec<bool>,
}

/// Ink pictures in the deck and in the Anki export are at most this wide or tall.
const INK_PX: u32 = 720;

/// Paint `strokes` scaled to fit `rect` (a thumbnail of a flag's ink).
pub(crate) fn ink_thumb(ui: &egui::Ui, rect: Rect, strokes: &[&Stroke]) {
    let p = super::pal(ui);
    ui.painter().rect_filled(rect, 8.0, p.paper);
    ui.painter().rect_stroke(rect, 8.0, EStroke::new(1.0, p.div), egui::StrokeKind::Inside);
    let (mut lo, mut hi) = (Pos2::new(f32::MAX, f32::MAX), Pos2::new(f32::MIN, f32::MIN));
    for q in strokes.iter().flat_map(|s| s.points.iter()) {
        lo = lo.min(Pos2::new(q[0], q[1]));
        hi = hi.max(Pos2::new(q[0], q[1]));
    }
    if lo.x > hi.x {
        return;
    }
    let inner = rect.shrink(8.0);
    let k = (inner.width() / (hi.x - lo.x).max(1.0)).min(inner.height() / (hi.y - lo.y).max(1.0)).min(1.5);
    let off = inner.center() - Pos2::new((lo.x + hi.x) / 2.0, (lo.y + hi.y) / 2.0).to_vec2() * k;
    let painter = ui.painter_at(rect);
    let dark = ui.visuals().dark_mode;
    for s in strokes {
        let scaled = Stroke { points: s.points.iter().map(|q| [q[0] * k, q[1] * k, q[2]]).collect(), width: (s.width * k).max(0.8), ..(*s).clone() };
        crate::canvas::paint_stroke_as(&painter, &scaled, off, crate::canvas::ink_style::stroke_color(s, dark, false));
    }
}

/// A WAV of `clip` (16-bit mono), cut from its recording.
fn clip_wav(clip: &Clip) -> Option<Vec<u8>> {
    let path = files_path(&clip.file);
    let samples = crate::audio::load_wav(&path).ok()?;
    let rate = 16_000.0;
    let a = ((clip.from * rate) as usize).min(samples.len());
    let z = ((clip.to * rate) as usize).clamp(a, samples.len());
    (z > a).then(|| crate::audio::wav_bytes(&samples[a..z], rate as u32))
}

/// A file name made from a page title (no characters file systems refuse).
pub(crate) fn file_stem(title: &str) -> String {
    let t = title.trim();
    let t = if t.is_empty() { "Untitled page" } else { t };
    t.replace(['/', '\\', ':', '?', '*', '"', '<', '>', '|'], "-")
}

impl NotesApp {
    /// Open the Study pack of the page in front.
    pub(crate) fn open_study_pack(&mut self) {
        let page = self.page().clone();
        if page.kind != PageKind::Notes {
            self.st.say("Open a page of notes to make a study pack from it.");
            return;
        }
        let cards = study_pack::study_pack(&page);
        if cards.is_empty() {
            self.st.say("Nothing to study here yet: star a note (Important) or mark moments while recording, or write “term :: meaning”.");
            return;
        }
        let title = if page.title.trim().is_empty() { tr("Untitled page").to_string() } else { page.title.clone() };
        let keep = vec![true; cards.len()];
        self.st.modals.push(ActiveModal::StudyPack(PackDraft { page: page.id, title, cards, keep }));
    }

    /// Keep the chosen cards as a deck next to the page (the ink pictures go into `files/`). Returns how many were added.
    pub(crate) fn pack_to_deck(&mut self, d: &PackDraft) -> usize {
        let Some(page) = self.find_page(d.page).map(|p| p.clone()) else {
            return 0;
        };
        let dir = self.st.locks.files_dir.clone().unwrap_or_else(|| data_dir().join("files"));
        let _ = std::fs::create_dir_all(&dir);
        let mut out: Vec<DeckCard> = vec![];
        for (c, _) in d.cards.iter().zip(&d.keep).filter(|(_, k)| **k) {
            let mut dc = DeckCard::new(&c.front, &c.back);
            dc.src = Some(c.key(d.page));
            if !c.ink.is_empty() {
                let strokes: Vec<&Stroke> = page.strokes.iter().filter(|s| c.ink.contains(&s.id)).collect();
                if let Some(png) = study_pack::ink_png(&strokes, INK_PX) {
                    let name = format!("{}.png", new_id());
                    if storage::write_atomic(&dir.join(&name), &png).is_ok() {
                        dc.img = Some(name);
                    }
                }
            }
            dc.clip = c.clip.clone();
            out.push(dc);
        }
        if out.is_empty() {
            return 0;
        }
        let name = deck_name(&d.title);
        let Some((nb, sec, _)) = self.locate(d.page) else {
            return 0;
        };
        let section = &mut self.store.notebooks[nb].sections[sec];
        if let Some(deck) = section.pages.iter_mut().find(|p| p.kind == PageKind::Deck && p.title == name) {
            let snap = deck.clone();
            deck.cards.retain(|c| !c.front.trim().is_empty() || !c.back.trim().is_empty());
            let before = deck.cards.len();
            for c in out {
                // a card of this pack is known by what it was made from (two flags' cards can read the same);
                // a card someone wrote into the deck by hand, by its question
                let known = deck.cards.iter().any(|x| match &x.src {
                    Some(s) => Some(s) == c.src.as_ref(),
                    None => x.front.trim() == c.front.trim() && card_key(&c.front) == *c.src.as_deref().unwrap_or(""),
                });
                if !known {
                    deck.cards.push(c);
                }
            }
            let n = deck.cards.len().saturating_sub(before);
            self.st.snap(&snap);
            n
        } else {
            let n = out.len();
            let at = section.pages.iter().position(|p| p.id == d.page).map_or(section.pages.len(), |i| i + 1);
            section.pages.insert(at, Page { kind: PageKind::Deck, cards: out, ..Page::new(&name) });
            self.st.dirty = true;
            self.st.cache.derived_dirty = true;
            n
        }
    }

    /// The chosen cards as Anki cards and their media (ink pictures, recording clips).
    pub(crate) fn pack_to_anki(&mut self, d: &PackDraft) -> (Vec<anki::AnkiCard>, Vec<anki::Media>) {
        let page = self.find_page(d.page).map(|p| p.clone());
        // the deck this pack was kept as: its cards studied here carry their progress into Anki
        let name = deck_name(&d.title);
        let kept: Vec<(String, u64)> = self
            .locate(d.page)
            .and_then(|(nb, sec, _)| self.store.notebooks[nb].sections[sec].pages.iter().find(|p| p.kind == PageKind::Deck && p.title == name))
            .map(|deck| deck.cards.iter().filter_map(|c| Some((c.src.clone()?, c.id))).collect())
            .unwrap_or_default();
        let mut cards = vec![];
        let mut media = vec![];
        for (c, _) in d.cards.iter().zip(&d.keep).filter(|(_, k)| **k) {
            // stable and one per card: Anki's GUID, and the media names, so a second export updates the same notes
            let key = c.key(d.page);
            let mut front = anki::html(&c.front);
            let mut back = anki::html(&c.back);
            if let Some(p) = &page {
                if !c.ink.is_empty() {
                    let strokes: Vec<&Stroke> = p.strokes.iter().filter(|s| c.ink.contains(&s.id)).collect();
                    if let Some(png) = study_pack::ink_png(&strokes, INK_PX) {
                        let name = format!("leafnotes-{key}-ink.png");
                        front.push_str("<br>");
                        front.push_str(&anki::img_tag(&name));
                        media.push(anki::Media { name, bytes: png });
                    }
                }
            }
            if let Some(wav) = c.clip.as_ref().and_then(clip_wav) {
                let name = format!("leafnotes-{key}-clip.wav");
                back.push_str("<br>");
                back.push_str(&anki::sound_tag(&name));
                media.push(anki::Media { name, bytes: wav });
            }
            let studied_here = kept.iter().find(|(s, _)| *s == key).and_then(|(_, id)| self.store.study.get(&format!("card{id}")));
            let state = studied_here.or_else(|| self.store.study.get(&key)).copied();
            cards.push(anki::AnkiCard { key, front, back, state });
        }
        (cards, media)
    }

    /// Write the chosen cards to an Anki package at `path`.
    pub(crate) fn export_pack_to(&mut self, d: &PackDraft, path: &std::path::Path) -> Result<usize, String> {
        let (cards, media) = self.pack_to_anki(d);
        if cards.is_empty() {
            return Err(tr("Pick at least one card.").to_string());
        }
        anki::write_apkg(path, &format!("Leaf Notes::{}", d.title), &cards, &media, now_secs())
    }

    pub(crate) fn study_pack_window(&mut self, ctx: &egui::Context, mut d: PackDraft) -> Option<PackDraft> {
        let mut close = false;
        let (mut make, mut export) = (false, false);
        let page = self.find_page(d.page).map(|p| p.clone());
        let fit = super::sheet::Fit::of(ctx, &self.st);
        let kept = d.keep.iter().filter(|k| **k).count();
        let flags = d.cards.iter().filter(|c| c.flag.is_some()).count();
        let modal = super::sheet::modal(ctx, fit, egui::Id::unique("study-pack"), super::sheet::Spec::new(720.0).no_scroll(), |ui, max_h| {
            let p = super::pal(ui);
            ui.horizontal(|ui| {
                ui.label(RichText::new(icons::STACK).size(22.0).color(accent(ui)));
                ui.label(RichText::new(tr("Study pack")).font(rich::serif(24.0)).color(ui.visuals().strong_text_color()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(crate::touch::button(RichText::new(icons::CLOSE).size(16.0)).frame_when_inactive(false)).tip("Close").clicked() {
                        close = true;
                    }
                });
            });
            ui.label(
                RichText::new(tf!(
                    "{n} cards from “{title}”: {f} from your star flags, {t} from your notes.",
                    n = d.cards.len(),
                    title = d.title,
                    f = flags,
                    t = d.cards.len() - flags
                ))
                .color(p.text2),
            );
            ui.add_space(8.0);
            let list_h = (max_h - 190.0).max(140.0);
            egui::ScrollArea::vertical().id_salt("study-pack-list").max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                for (i, c) in d.cards.iter().enumerate() {
                    let on = d.keep[i];
                    let frame = egui::Frame::new()
                        .fill(if on { p.paper } else { p.pane })
                        .stroke(EStroke::new(1.0, if on { p.div } else { p.hair }))
                        .corner_radius(12)
                        .inner_margin(egui::Margin::symmetric(10, 8));
                    frame.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let mut k = on;
                            if ui.add(egui::Checkbox::without_text(&mut k)).tip("Keep this card").changed() {
                                d.keep[i] = k;
                            }
                            // the ink of a flag, or what the card comes from
                            let (thumb, _) = ui.allocate_exact_size(Vec2::new(112.0, 68.0), Sense::hover());
                            match &page {
                                Some(pg) if !c.ink.is_empty() => {
                                    let strokes: Vec<&Stroke> = pg.strokes.iter().filter(|s| c.ink.contains(&s.id)).collect();
                                    ink_thumb(ui, thumb, &strokes);
                                }
                                _ => {
                                    ui.painter().rect_filled(thumb, 8.0, p.hover);
                                    let (icon, col) =
                                        if c.flag.is_some() { (icons::STAR_FILL, Color32::from_rgb(202, 138, 4)) } else { (icons::CARDS, p.text2) };
                                    ui.painter().text(thumb.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(22.0), col);
                                }
                            }
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 4.0).max(120.0));
                                let colors = rich::Colors::from(ui, accent(ui));
                                let strong = rich::Colors { text: colors.strong, ..rich::Colors::from(ui, accent(ui)) };
                                let _ = rich::view(ui, &c.front, 15.0, 0, &strong);
                                let back: String = c.back.chars().take(220).collect();
                                let dim = rich::Colors { text: p.text2, ..colors };
                                let _ = rich::view(ui, &back, 13.0, 0, &dim);
                                if c.at.is_none() && c.clip.is_none() && c.ink.is_empty() {
                                    return;
                                }
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 10.0;
                                    if let Some(at) = c.at {
                                        ui.label(
                                            RichText::new(format!("{}  {}", icons::STAR_FILL, study_pack::mmss(at)))
                                                .size(12.0)
                                                .color(Color32::from_rgb(202, 138, 4)),
                                        );
                                    }
                                    if let Some(k) = &c.clip {
                                        ui.label(
                                            RichText::new(tfi!(icons::WAVEFORM, "{len} s of the recording", len = format!("{:.0}", k.to - k.from)))
                                                .size(12.0)
                                                .color(p.ink),
                                        );
                                    }
                                    if !c.ink.is_empty() {
                                        ui.label(RichText::new(ti(icons::IMAGE, "Ink picture")).size(12.0).color(p.ink));
                                    }
                                });
                            });
                        });
                    });
                }
            });
            ui.add_space(10.0);
            ui.label(
                RichText::new(tr("Spaced repetition (SM-2): a card you know comes back after 1 day, then 6, then about 2.5 times longer each time."))
                    .size(12.0)
                    .color(p.text2),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let make_label = tf!("Make deck ({n})", n = kept);
                    if ui
                        .add_enabled(
                            kept > 0,
                            crate::touch::button(RichText::new(make_label).color(Color32::WHITE)).fill(accent_base()).min_tap(Vec2::new(0.0, 40.0)),
                        )
                        .tip("Keep the cards as a deck next to this page and study them here")
                        .clicked()
                    {
                        make = true;
                    }
                    if ui
                        .add_enabled(kept > 0, crate::touch::button(ti(icons::EXPORT, "Export to Anki (.apkg)")).min_tap(Vec2::new(0.0, 40.0)))
                        .tip("An Anki package with the ink pictures and the recording clips, for Anki or AnkiDroid")
                        .clicked()
                    {
                        export = true;
                    }
                    if ui.add(crate::touch::button(tr("Cancel")).frame_when_inactive(false).min_tap(Vec2::new(0.0, 40.0))).clicked() {
                        close = true;
                    }
                });
            });
        });
        if make {
            let n = self.pack_to_deck(&d);
            self.st.say(tf!("Added {n} card(s) to “{deck}”.", n = n, deck = deck_name(&d.title)));
            return None;
        }
        if export {
            let name = format!("{}.apkg", file_stem(&d.title));
            if let Some(path) = self.ask_save_path(&name, "apkg") {
                match self.export_pack_to(&d, &path) {
                    Ok(n) => {
                        shared(&path);
                        self.st.say(tf!("Exported {n} card(s) for Anki to {out}", n = n, out = where_saved(&path)));
                    }
                    Err(e) => self.st.warn(tf!("Export failed: {e}", e = e)),
                }
                return None;
            }
        }
        if close || modal.should_close() {
            None
        } else {
            Some(d)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_title_makes_a_safe_file_name() {
        assert_eq!(super::file_stem(" Signals: 3/4 "), "Signals- 3-4");
        assert_eq!(super::file_stem(""), "Untitled page");
    }
}
