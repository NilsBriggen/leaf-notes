#[test]
#[ignore]
fn au_probe() {
    let _turn = crate::i18n::tests::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for touch in [true, false] {
        let mut h = Harness::sized(egui::vec2(1280.0, 800.0), Some(1.0), touch);
        for _ in 0..30 { h.run(vec![]); }
        let sheet = h.app.st.canvas.sheet;
        eprintln!("PROBE touch={touch} sheet={sheet:?} tool={:?} input={:?}", h.app.st.canvas.tool, h.app.st.canvas.input);
        let mut y = sheet.top() + 40.0;
        while y < sheet.bottom() - 10.0 {
            let p = egui::pos2(sheet.left() + 60.0, y);
            au_tap(&mut h, p);
            eprintln!("PROBE y={y:.0} editing={:?} popup={}", h.app.st.canvas.editing, h.app.st.modals.is_empty());
            y += 30.0;
        }
    }
}
