//! Undo and redo.
use crate::*;

impl NotesApp {
    pub(crate) fn undo(&mut self, redo: bool) -> bool {
        let here = self.page().id;
        loop {
            let stack = if redo {
                &mut self.st.redo
            } else {
                &mut self.st.undo
            };
            let popped = stack
                .iter()
                .rposition(|(id, _)| *id == here)
                .map(|i| stack.remove(i));
            let Some((id, mut old)) = popped else {
                self.st.say(if redo {
                    "Nothing to redo."
                } else {
                    "Nothing to undo."
                });
                return false;
            };
            let Some(p) = self.find_page(id) else {
                return false;
            };
            if same_page(p, &old) {
                continue;
            }
            old.title = p.title.clone();
            old.level = p.level;
            let cur = std::mem::replace(p, old);
            if redo {
                self.st.undo.push((id, cur))
            } else {
                self.st.redo.push((id, cur))
            }
            self.st.dirty = true;
            self.st.cache.derived_dirty = true;
            self.st.canvas.selected.clear();
            return true;
        }
    }
}

#[cfg(test)]
mod undo_tests {
    use super::*;
    #[test]
    fn going_to_a_new_empty_notebook_gives_it_a_page() {
        let mut app = crate::safety::tests::app();
        app.store.notebooks.push(Notebook {
            id: new_id(),
            name: "New".into(),
            color: [0, 0, 0],
            sections: vec![],
        });
        let last = app.store.notebooks.len() - 1;
        app.go_to(last, 0, 0);
        assert!(
            app.store.notebooks[app.nb].sections[app.sec]
                .pages
                .get(app.pg)
                .is_some(),
            "the side panel reads this right away"
        );
    }

    #[test]
    fn undo_keeps_recordings_and_skips_empty_steps() {
        let mut app = crate::safety::tests::app();
        let before = app.page().clone();
        app.st.snap(&before);
        app.st.snap(&before);
        assert_eq!(app.st.undo.len(), 1);
        let snap = app.page().clone();
        app.page().strokes.push(Stroke {
            id: 1,
            points: vec![[0.0, 0.0, 1.0]],
            color: [0, 0, 0, 255],
            width: 2.0,
            highlighter: false,
            pen: PenKind::Ballpoint,
            t: 0.0,
        });
        app.st.snap(&snap);
        let pid = app.page().id;
        assert!(app.attach_recording(
            pid,
            Recording {
                id: 9,
                file: "9.wav".into(),
                start: 0.0,
                secs: 1.0
            }
        ));
        assert!(app.undo(false), "takes back the stroke");
        assert_eq!(app.page().strokes.len(), before.strokes.len());
        assert!(
            app.page().recordings.iter().any(|r| r.id == 9),
            "the recording stays"
        );
        assert!(
            !app.undo(false),
            "the focus step changed nothing, so there's nothing left"
        );
        assert!(app.undo(true) && app.page().strokes.len() == before.strokes.len() + 1);
    }
}
