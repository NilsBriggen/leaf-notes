//! Lecture recording and recovery.
use crate::*;

impl NotesApp {
    pub(crate) fn start_lecture(&mut self, record: bool) {
        if !self.new_page(None) {
            return;
        }
        self.page().title = format!("{} · {}", tr("Lecture"), chrome::short_date(now_secs()));
        self.st.nav.focus_id = None;
        if record && self.st.audio.recorder.is_none() {
            self.st.audio.rec_toggle = true;
        }
        self.st.say(if record {
            "New lecture page — recording starts once the microphone is allowed."
        } else {
            "New lecture page ready."
        });
    }

    pub(crate) fn cancel_capture(&mut self, msg: &str) {
        if let Some(c) = self.st.canvas.capture.take() {
            (self.st.p.show_nav, self.st.p.show_ai, self.st.p.ribbon_open) = c.keep;
            if let Some(v) = c.view {
                self.st.canvas.views.insert(c.page, v);
            }
            match c.scale {
                Some(s) => {
                    self.st.canvas.scales.insert(c.page, s);
                }
                None => {
                    self.st.canvas.scales.remove(&c.page);
                }
            }
            if !msg.is_empty() {
                self.st.say(msg);
            }
        }
    }

    pub(crate) fn toggle_record(&mut self) {
        if let Some((rec, pid, id, start)) = self.st.audio.recorder.take() {
            let file = rec
                .path
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_default();
            let r = rec.stop();
            #[cfg(target_os = "android")]
            droid::recording(false);
            match r {
                Ok(secs) => {
                    let _ = std::fs::remove_file(rec_marker(id));
                    if self.attach_recording(
                        pid,
                        Recording {
                            id,
                            file,
                            start,
                            secs,
                        },
                    ) {
                        self.st.say("Recording saved — press ▶ under the title, or tap a note to hear that moment.");
                    } else {
                        self.st.say("The page you recorded on was deleted, so the recording was kept on this page.");
                    }
                }
                Err(e) => {
                    self.st.say(format!("⚠ {e}"));
                    self.recover_recordings();
                }
            }
            return;
        }
        if !self.st.p.mic_ok {
            self.st.modals.push(ActiveModal::MicPrompt);
            return;
        }
        if !audio::mic_granted() {
            match audio::mic_request() {
                Ok(()) => { self.st.audio.mic_wait = Some(now_f()); self.st.say("Waiting for microphone permission…"); }
                Err(e) => self.st.say(tf!("⚠ Couldn't ask Android for the microphone ({e}). Allow it in the system settings under Apps ▸ Leaf Notes ▸ Permissions.", e = e)),
            }
            return;
        }
        let id = new_id();
        let dir = data_dir().join("files");
        let _ = std::fs::create_dir_all(&dir);
        match audio::Recorder::start(&dir.join(format!("{id}.wav"))) {
            Ok(r) => {
                let (pid, start) = (self.page().id, now_f());
                let _ = storage::write_atomic(
                    &rec_marker(id),
                    serde_json::json!({ "page": pid, "start": start })
                        .to_string()
                        .as_bytes(),
                );
                self.st.audio.recorder = Some((r, pid, id, start));
                #[cfg(target_os = "android")]
                droid::recording(true);
                self.st
                    .say("Recording — everything you write now is linked to this moment.");
            }
            Err(e) => self.st.say(format!("⚠ {e}")),
        }
    }

    pub(crate) fn attach_recording(&mut self, pid: u64, rec: Recording) -> bool {
        let found = self.find_page(pid).is_some();
        let on = if found { pid } else { self.page().id };
        for (i, p) in self.st.undo.iter_mut().chain(self.st.redo.iter_mut()) {
            if *i == on {
                p.recordings.push(rec.clone());
            }
        }
        if let Some(p) = self.find_page(on) {
            p.recordings.push(rec);
        }
        self.st.dirty = true;
        found
    }

    pub(crate) fn recover_recordings(&mut self) {
        let dir = data_dir().join("files");
        let mut found = 0;
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Some(id) = name
                .strip_suffix(".rec.part")
                .and_then(|n| n.parse::<u64>().ok())
            else {
                continue;
            };
            let m: serde_json::Value = std::fs::read(e.path())
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            let (pid, start) = (
                m["page"].as_u64().unwrap_or(0),
                m["start"].as_f64().unwrap_or(0.0),
            );
            if let Some(secs) = audio::finish_unfinished(&dir.join(format!("{id}.wav"))) {
                let known = self
                    .store
                    .notebooks
                    .iter()
                    .flat_map(|n| &n.sections)
                    .flat_map(|s| &s.pages)
                    .any(|p| p.recordings.iter().any(|r| r.id == id));
                if !known && secs > 0.0 {
                    self.attach_recording(
                        pid,
                        Recording {
                            id,
                            file: format!("{id}.wav"),
                            start,
                            secs,
                        },
                    );
                    found += 1;
                }
            }
            let _ = std::fs::remove_file(e.path());
        }
        if found > 0 {
            self.st.dirty = true;
            self.st
                .say(tf!("Recovered {n} unfinished recording(s).", n = found));
        }
    }
}
