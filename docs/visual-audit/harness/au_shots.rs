// Visual-audit screenshot harness (Kanban t_55783c81).
// NOT part of the app: it is `include!`d at the top of `mod clickthrough` in src/headless.rs while the shots are taken,
// so it can reuse the click-through Harness (private to that module). See docs/visual-audit/README.md.
//
//   LEAFNOTES_DATA=$TMPDIR/au-data AUDIT_OUT=docs/visual-audit/shots AUDIT_SCALE=1 \
//     cargo test --release --lib au_shots -- --ignored --nocapture
//
// AUDIT_SCALE=1   -> 1 px per dp (small files, the committed set)
// AUDIT_SCALE=hi  -> the device's real pixel density (Tab S11 2.0, phone 2.625, desktop 1.5), for looking at icons
// AUDIT_ONLY=a,b  -> only scenes whose name is listed;  AUDIT_DEV=tab-land,phone -> only those devices

type AuScene = (&'static str, fn(&mut Harness));

fn au_nodes(h: &Harness, label: &str) -> Vec<egui::Rect> {
    let mut v: Vec<egui::Rect> = h.nodes.values().filter(|(l, _)| l == label).map(|(_, r)| *r).collect();
    v.sort_by(|a, b| (a.top().round(), a.left()).partial_cmp(&(b.top().round(), b.left())).unwrap());
    v
}

fn au_tap(h: &mut Harness, p: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let touch = |phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos: p, force: None };
    h.run(vec![egui::Event::PointerMoved(p)]);
    h.run(vec![]);
    h.run(vec![]);
    if h.touch { h.run(vec![touch(egui::TouchPhase::Start), button(true)]); h.run(vec![touch(egui::TouchPhase::End), button(false)]); }
    else { h.run(vec![button(true)]); h.run(vec![button(false)]); }
    h.run(vec![]);
}

fn au_right(h: &mut Harness, p: egui::Pos2) {
    let b = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
    let touch = |phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos: p, force: None };
    h.run(vec![egui::Event::PointerMoved(p)]);
    // on a touch layout a mouse press would flip the whole UI to the desktop layout: send it as part of a touch
    if h.touch { h.run(vec![touch(egui::TouchPhase::Start), b(true)]); h.run(vec![touch(egui::TouchPhase::End), b(false)]); }
    else { h.run(vec![b(true)]); h.run(vec![b(false)]); }
    h.run(vec![]);
}

/// Tap the `n`-th (top-to-bottom, left-to-right) control with exactly this label; `n = usize::MAX` is the last one.
fn au_tap_nth(h: &mut Harness, label: &str, n: usize) -> bool {
    let v = au_nodes(h, label);
    let Some(r) = (if n == usize::MAX { v.last() } else { v.get(n) }).copied() else { eprintln!("AUDIT: no control {label:?}"); return false };
    au_tap(h, r.center());
    for _ in 0..4 { h.run(vec![]); }
    true
}

fn au_tap_label(h: &mut Harness, label: &str) -> bool { au_tap_nth(h, label, 0) }

fn au_right_label(h: &mut Harness, label: &str) -> bool {
    let v = au_nodes(h, label);
    let Some(r) = v.first().copied() else { eprintln!("AUDIT: no control {label:?} to right-click"); return false };
    au_right(h, r.center());
    for _ in 0..4 { h.run(vec![]); }
    true
}

/// Where on screen is a block of this kind? (accesskit bounds of blocks are page-relative, so probe by tapping down the
/// left side of the page until the tap starts editing a block that passes `want`.) Leaves nothing selected.
fn au_find_block(h: &mut Harness, want: fn(&crate::model::Kind) -> bool) -> Option<egui::Pos2> {
    let sheet = h.app.st.canvas.sheet;
    let mut y = sheet.top() + 40.0;
    while y < sheet.bottom() - 10.0 {
        for dx in [60.0, 140.0] {
            let p = egui::pos2(sheet.left() + dx, y);
            au_tap(h, p);
            if let Some(id) = h.app.st.canvas.editing {
                let hit = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].blocks.iter().find(|b| b.id == id).is_some_and(|b| want(&b.kind));
                if hit { return Some(p); }
            }
        }
        y += 14.0;
    }
    eprintln!("AUDIT: no block of the wanted kind found");
    None
}

fn au_note_bar_scene(h: &mut Harness) { au_note_scene(h, "A short note to open its menu from"); }

fn au_note_scene(h: &mut Harness, text: &str) {
    // A blank page with one note being edited: its floating bar (grip, width, More, delete) is drawn above it.
    // (Its "More" menu could not be opened headless: the press on the bar drops the focus first. Audited from the code.)
    h.app.new_page(None);
    for _ in 0..12 { h.run(vec![]); }
    let sheet = h.app.st.canvas.sheet;
    au_tap(h, egui::pos2(sheet.left() + 100.0, sheet.top() + 160.0));
    h.run(vec![egui::Event::Text(text.into())]);
    for _ in 0..6 { h.run(vec![]); }
    if h.app.st.canvas.editing.is_none() { eprintln!("AUDIT: no note was started"); }
}

fn au_lock_section(h: &mut Harness) {
    let (nb, sec) = (h.app.nb, h.app.sec);
    let s = &mut h.app.store.notebooks[nb].sections[sec];
    let ph = s.placeholder();
    s.pages = vec![ph];
    s.lock = Some(crate::model::Lock { v: 1, salt: String::new(), nonce: String::new(), data: String::new() });
    h.app.pg = 0;
}

fn au_scenes() -> Vec<AuScene> {
    let mut v: Vec<AuScene> = scenes();
    let have: Vec<&str> = v.iter().map(|s| s.0).collect();
    // dialogs the stock gallery lacks (id and opener come from the dialogs() list used by the fit test)
    for (name, _id, open) in dialogs() {
        let n: &'static str = match name { "bin" | "help" | "shortcuts" | "history" | "news" | "mic" | "sync-ask" | "crash" | "study" | "settings" | "settings-ai" | "settings-data" | "settings-sync" | "tour" | "tour-last" | "switcher" => continue, "lock" => "lock-prompt", o => o };
        if have.contains(&n) { continue; }
        v.push((n, open));
    }
    v.extend([
        // ---- page-level menus and popups ----
        ("menu-page-actions", (|h: &mut Harness| { au_tap_nth(h, "⋯", usize::MAX); }) as fn(&mut Harness)),
        ("menu-outline", |h| { au_tap_nth(h, "☰", usize::MAX); }),
        ("menu-newpage-nav", |h| { h.app.st.p.show_nav = true; h.run(vec![]); au_tap_nth(h, "▾", 0); }),
        ("menu-notebook", |h| { h.app.st.p.show_nav = true; h.run(vec![]); au_tap_nth(h, "Study", 0); }),
        ("ctx-page", |h| { h.app.st.p.show_nav = true; h.run(vec![]); au_right_label(h, "Week 2 — Convolution"); }),
        ("ctx-section", |h| { h.app.st.p.show_nav = true; h.run(vec![]); au_right_label(h, "Ideas"); }),
        ("note-bar", |h| au_note_bar_scene(h)),
        // ---- slash / link popups while typing ----
        ("popup-slash", |h| au_note_scene(h, "/")),
        ("popup-link", |h| au_note_scene(h, "[[")),
        ("block-editing-text", |h| { au_find_block(h, |k| matches!(k, crate::model::Kind::Text { .. })); for _ in 0..4 { h.run(vec![]); } }),
        ("home-nav-hidden", |h| { h.app.st.p.show_nav = false; }),
        ("ribbon-sheet", |h| { h.app.st.p.ribbon_open = true; h.run(vec![]); h.app.st.nav.ribbon_sheet = true; }),
        ("insert-menu", |h| { h.app.st.p.ribbon_open = true; for _ in 0..3 { h.run(vec![]); } au_tap_nth(h, "Insert", usize::MAX); }),
        // ---- assistant pane with a conversation ----
        ("ai-pane-chat", |h| {
            h.app.st.p.show_ai = true; h.app.st.p.show_nav = false;
            h.app.st.jobs.ai_log.push((false, "Summarize this page in a few bullet points.".into()));
            h.app.st.jobs.ai_log.push((true, "- A periodic signal is a sum of sines and cosines.\n- Even functions only need cosines, odd functions only sines.\n- Jumps cause the Gibbs overshoot.".into()));
            h.app.st.jobs.ai_log.push((false, "Explain Gibbs like I'm five.".into()));
            h.app.st.jobs.ai_log.push((true, "⚠ The AI service refused the key. Check it in Settings ▸ AI.".into()));
        }),
        // ---- the other tool strips ----
        ("tab-shape", |h| { h.app.st.tab = crate::Tab::Draw; h.app.st.canvas.tool = crate::Tool::Shape(crate::Shape::Arrow); h.app.st.p.ribbon_open = true; }),
        ("tab-draw-pen-popup", |h| { h.app.st.tab = crate::Tab::Draw; h.app.st.canvas.tool = crate::Tool::Pen; h.app.st.p.ribbon_open = true; for _ in 0..3 { h.run(vec![]); } au_tap_nth(h, "What the chosen pen writes like", 0); }),
        // ---- status bar ----
        ("status-tool-menu", |h| {
            let hit = h.nodes.values().find(|(l, _)| l.ends_with(" ▴")).map(|(_, r)| *r);
            if let Some(r) = hit { au_tap(h, r.center()); for _ in 0..4 { h.run(vec![]); } }
        }),
        ("toast-info", |h| { h.app.st.say("New lecture page ready."); }),
        ("toast-warn", |h| { h.app.st.say("⚠ Couldn't paste the picture: unsupported format."); }),
        ("status-focus-timer", |h| { h.app.st.focus = Some((crate::now_f() + 17.0 * 60.0, false)); }),
        ("status-update", |h| { h.app.st.jobs.update = Some(("v0.5.0".into(), "https://example.invalid/".into(), "notes".into())); }),
        ("status-sync-ok", |h| { h.app.st.persist = true; h.app.st.sync_st.settings.via = crate::sync::Via::Folder; h.app.st.sync_st.settings.folder = "/tmp/au-sync".into(); h.app.st.sync_st.ok = crate::now_secs().saturating_sub(120); }),
        ("status-sync-err", |h| { h.app.st.persist = true; h.app.st.sync_st.settings.via = crate::sync::Via::Folder; h.app.st.sync_st.settings.folder = "/tmp/au-sync".into(); h.app.st.sync_st.err = "Couldn't reach the server".into(); }),
        // ---- recording / playback ----
        ("lecture-recorded", |h| { lecture(h, false); }),
        ("lecture-playback", |h| { lecture(h, true); }),
        ("lecture-playback-open", |h| { lecture(h, true); au_tap_label(h, "Show playback controls"); for _ in 0..8 { h.run(vec![]); } }),
        ("lecture-recording-live", |h| {
            let (pid, id) = (h.app.page().id, crate::new_id());
            h.app.st.audio.recorder = Some((crate::audio::Recorder::silent(&std::env::temp_dir().join(format!("{id}.wav"))), pid, id, crate::now_f() - 754.0));
        }),
        ("lecture-classic-bar", |h| { h.app.st.p.compact_chrome = false; lecture(h, true); }),
        // ---- writing mode ----
        ("writing-mode", |h| { h.app.set_writing_mode(true); for _ in 0..8 { h.run(vec![]); } }),
        ("writing-mode-playback", |h| { lecture(h, true); h.app.set_writing_mode(true); for _ in 0..8 { h.run(vec![]); } }),
        // ---- other pages ----
        ("locked-page", |h| { au_lock_section(h); for _ in 0..4 { h.run(vec![]); } }),
        ("study-answer", |h| { h.app.start_review(); h.run(vec![]); key(h, egui::Key::Space, egui::Modifiers::NONE); }),
        ("blank-page", |h| { h.app.new_page(None); }),
        // ---- dark mode, the screens that carry the most chrome ----
        ("dark-home", |h| { h.app.st.p.dark = true; crate::apply_prefs(&h.ctx, &h.app.st.p); }),
        ("dark-nav-ai", |h| { h.app.st.p.dark = true; crate::apply_prefs(&h.ctx, &h.app.st.p); h.app.st.p.show_nav = true; h.app.st.p.show_ai = true; }),
        ("dark-tab-draw", |h| { h.app.st.p.dark = true; crate::apply_prefs(&h.ctx, &h.app.st.p); h.app.st.tab = crate::Tab::Draw; h.app.st.canvas.tool = crate::Tool::Pen; h.app.st.p.ribbon_open = true; }),
        ("dark-settings", |h| { h.app.st.p.dark = true; crate::apply_prefs(&h.ctx, &h.app.st.p); h.app.st.modals.open_settings(0); }),
        ("dark-study", |h| { h.app.st.p.dark = true; crate::apply_prefs(&h.ctx, &h.app.st.p); h.app.start_review(); }),
    ]);
    v
}

/// (tag, width dp, height dp, real density, touch layout)
const AU_DEVICES: [(&str, f32, f32, f32, bool); 4] = [
    ("tab-land", 1280.0, 800.0, 2.0, true), ("tab-port", 800.0, 1280.0, 2.0, true),
    ("phone", 411.0, 891.0, 2.625, true), ("desktop", 1440.0, 900.0, 1.5, false),
];

#[test]
#[ignore]
fn au_shots() {
    let _turn = crate::i18n::tests::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::path::PathBuf::from(std::env::var("AUDIT_OUT").unwrap_or("/tmp/au-shots".into()));
    std::fs::create_dir_all(&dir).unwrap();
    let hi = std::env::var("AUDIT_SCALE").is_ok_and(|s| s == "hi");
    let only = std::env::var("AUDIT_ONLY").unwrap_or_default();
    let devs = std::env::var("AUDIT_DEV").unwrap_or_default();
    let host_fonts = std::env::var("AUDIT_FONTS").is_ok_and(|s| s == "host");
    let mut done = 0;
    for (dev, w, hgt, ppp_hi, touch) in AU_DEVICES {
        if !devs.is_empty() && !devs.split(',').any(|d| d == dev) { continue; }
        for (name, scene) in au_scenes() {
            if !only.is_empty() && !only.split(',').any(|o| o == name) { continue; }
            let mut h = Harness::sized(egui::vec2(w, hgt), Some(if hi { ppp_hi } else { 1.0 }), touch);
            if host_fonts {
                crate::BUNDLED_FONTS_ONLY.store(false, std::sync::atomic::Ordering::Relaxed);
                crate::setup_fonts(&h.ctx);
            }
            crate::apply_prefs(&h.ctx, &h.app.st.p);
            for _ in 0..30 { h.run(vec![]); }
            scene(&mut h);
            for _ in 0..24 { h.run(vec![]); } // modal fade-in is 0.2 s
            h.shot(&dir.join(format!("{dev}-{name}.png")));
            done += 1;
        }
    }
    eprintln!("AUDIT: {done} shots in {}", dir.display());
}
