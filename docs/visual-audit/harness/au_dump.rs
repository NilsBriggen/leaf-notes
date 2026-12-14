// Harness phase 0: list every control the accessibility tree knows. AUDIT_DEV=tab-land AUDIT_SCENE=tab-draw
#[test]
#[ignore]
fn au_dump() {
    let _turn = crate::i18n::tests::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let which = std::env::var("AUDIT_DEV").unwrap_or("tab-land".into());
    let (w, hh, ppp, touch) = match which.as_str() { "tab-land" => (1280.0, 800.0, 2.0, true), "tab-port" => (800.0, 1280.0, 2.0, true), "phone" => (411.0, 891.0, 2.625, true), _ => (1440.0, 900.0, 1.0, false) };
    let mut h = Harness::sized(egui::vec2(w, hh), Some(ppp), touch);
    for _ in 0..30 { h.run(vec![]); }
    if let Ok(s) = std::env::var("AUDIT_SCENE") {
        if let Some((_, f)) = au_scenes().into_iter().find(|(n, _)| *n == s) { f(&mut h); for _ in 0..20 { h.run(vec![]); } }
    }
    eprintln!("SHEET {:?}", h.app.st.canvas.sheet);
    let mut v: Vec<_> = h.controls.values().filter(|c| !c.1.is_empty() && c.1 != "Page block").collect();
    v.sort_by(|a, b| (a.2.top().round(), a.2.left()).partial_cmp(&(b.2.top().round(), b.2.left())).unwrap());
    for (role, label, r) in v { eprintln!("CTL {role:?} {label:?} [{:.0},{:.0} {:.0}x{:.0}]", r.left(), r.top(), r.width(), r.height()); }
}
