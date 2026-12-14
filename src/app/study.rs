//! Flashcard decks.
use crate::*;

impl NotesApp {
    pub(crate) fn new_deck(&mut self, title: &str, cards: Vec<(String, String)>) {
        if !self.section_open_for_writing() {
            return;
        }
        let mut p = deck_page(title);
        if !cards.is_empty() {
            p.cards = cards.iter().map(|(f, b)| DeckCard::new(f, b)).collect();
        }
        let first = p.cards[0].id;
        let sec = self.section();
        sec.pages.push(p);
        let at = sec.pages.len() - 1;
        let (nb, s) = (self.nb, self.sec);
        self.go_to(nb, s, at);
        self.st.nav.focus_id = Some(if cards.is_empty() {
            egui::Id::unique("page-title")
        } else {
            egui::Id::unique(("cardf", first))
        });
    }

    pub(crate) fn deck_from_notes(&mut self) {
        let page = self.page();
        let title = if page.title.trim().is_empty() {
            tr("Untitled page").to_string()
        } else {
            page.title.clone()
        };
        let cards: Vec<(String, String)> = flashcards(page)
            .into_iter()
            .map(|c| (c.front, c.back))
            .collect();
        if cards.is_empty() {
            self.st.say("No card-like notes found here (questions, “term :: meaning”, highlights, headings or tables). Try “With AI”, or start a new deck.");
            return;
        }
        let name = deck_name(&title);
        if let Some(d) = self
            .section()
            .pages
            .iter_mut()
            .find(|p| p.kind == PageKind::Deck && p.title == name)
        {
            let (before, snap) = (d.cards.len(), d.clone());
            for (f, b) in cards {
                if !d.cards.iter().any(|c| c.front.trim() == f.trim()) {
                    d.cards.push(DeckCard::new(&f, &b));
                }
            }
            let n = d.cards.len() - before;
            self.st.snap(&snap);
            self.st.say(tf!(
                "Added {n} new card(s) to “{deck}”.",
                n = n,
                deck = name
            ));
            return;
        }
        let n = cards.len();
        self.new_deck(&name, cards);
        self.st.say(tf!(
            "Suggested {n} cards — edit or delete any you don't want, then press Study.",
            n = n
        ));
    }

    pub(crate) fn add_card(&mut self, front: String, back: String) {
        let title = {
            let t = self.page().title.clone();
            if t.trim().is_empty() {
                tr("Untitled page").to_string()
            } else {
                t
            }
        };
        let name = deck_name(&title);
        let sealed = self.section().sealed();
        let found = self
            .section()
            .pages
            .iter_mut()
            .find(|p| p.kind == PageKind::Deck && p.title == name);
        match found {
            Some(d) => {
                let snap = d.clone();
                d.cards.push(DeckCard::new(&front, &back));
                self.st.snap(&snap);
            }
            None if !sealed => {
                let (pg, sec) = (self.pg, self.section());
                let deck = Page {
                    kind: PageKind::Deck,
                    cards: vec![DeckCard::new(&front, &back)],
                    ..Page::new(&name)
                };
                sec.pages.insert((pg + 1).min(sec.pages.len()), deck);
            }
            None => return,
        }
        self.st.dirty = true;
        self.st.cache.derived_dirty = true;
        self.st.say(tf!("Added a card to “{deck}”.", deck = name));
    }

    pub(crate) fn ai_cards(&mut self) {
        let page = self.page();
        let title = if page.title.trim().is_empty() {
            "Untitled page".to_string()
        } else {
            page.title.clone()
        };
        let text = page.plain_text();
        if text.split_whitespace().count() < 8 {
            self.st.say("Write a few notes on this page first.");
            return;
        }
        self.st.say("Writing flashcards…");
        self.start_ai_job(
            AiJobKind::Cards { title },
            &format!("You write short, clear study flashcards.{}", crate::i18n::reply_hint()),
            format!("Write 6 to 12 flashcards from these notes. One per line, exactly in the form: question :: answer\nKeep answers short. Use $...$ for maths. No numbering, no other text.\n\n{text}"),
            None,
            None,
        );
    }
}
