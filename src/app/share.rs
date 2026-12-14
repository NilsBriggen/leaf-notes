//! Putting what was shared onto the page the person chose.
use crate::share::{self, Dest, Item, ShareDraft};
use crate::state::ActiveModal;
use crate::*;

impl NotesApp {
    /// Where the open page is, as a destination.
    pub(crate) fn open_dest(&mut self) -> Dest {
        self.clamp();
        let n = &self.store.notebooks[self.nb];
        let s = &n.sections[self.sec];
        Dest {
            nb: n.id,
            sec: s.id,
            page: Some(s.pages[self.pg].id),
        }
    }

    /// Something was shared into the app: ask where it goes, starting from where the last share went. Another share
    /// arriving while the question is open (a second picture) joins it.
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) fn offer_share(&mut self, items: Vec<Item>) {
        if items.is_empty() {
            return;
        }
        if let Some(d) = self.st.modals.share_mut() {
            d.add(items);
            return;
        }
        let open = self.open_dest();
        let dest = share::resolve(&self.store, self.st.p.share_dest, open);
        self.st
            .modals
            .push(ActiveModal::Share(ShareDraft::new(items, dest)));
    }

    /// Put the draft's items on the chosen page (a new page when asked), go there and remember the choice.
    /// False (and a message) when the place is no longer there; the dialog then stays open with a new suggestion.
    pub(crate) fn commit_share(&mut self, d: &mut ShareDraft) -> bool {
        let Some(dest) = d.dest else { return false };
        let paper = self.st.p.new_paper;
        let Some((nb, sec, pg)) = share::add_page(&mut self.store, dest, d.title.trim(), paper)
        else {
            self.st
                .say("That place isn't there any more. Pick another.");
            let open = self.open_dest();
            d.dest = share::resolve(&self.store, None, open);
            return false;
        };
        let page_id = self.store.notebooks[nb].sections[sec].pages[pg].id;
        self.st.p.share_dest = Some(Dest {
            page: dest.page.map(|_| page_id),
            ..dest
        });
        self.go_to(nb, sec, pg);
        self.st.nav.focus_id = None;
        for it in d.take_items() {
            let temp = match it {
                Item::Link { url, title } => {
                    self.insert_link(url, title);
                    None
                }
                Item::Text(t) => {
                    self.insert_markdown(&t);
                    None
                }
                Item::Image { path, name } => {
                    self.insert_file_named(&path, Some(&name), Ins::Picture);
                    Some(path)
                }
                Item::File { path, name, how } => {
                    self.insert_file_named(&path, Some(&name), how);
                    Some(path)
                }
            };
            if let Some(p) = temp {
                let _ = std::fs::remove_file(p);
            }
        }
        self.st.canvas.editing = None;
        self.st.nav.focus_id = None;
        let title = self.page().title.clone();
        self.st.say(tf!(
            "Added to “{page}”.",
            page = if title.trim().is_empty() {
                tr("Untitled page").to_string()
            } else {
                title
            }
        ));
        true
    }

    /// A link block that shows what was shared (not open for editing: the keyboard stays down).
    fn insert_link(&mut self, url: String, title: String) {
        self.insert(Kind::Link { url, title });
        self.st.canvas.editing = None;
        self.st.nav.focus_id = None;
    }
}
