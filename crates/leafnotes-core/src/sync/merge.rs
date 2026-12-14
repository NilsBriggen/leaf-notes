//! Three-way merge of whole notebooks.
use crate::model::*;
use crate::tf;
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

/// Three-way merge of whole notebooks. Lists of things with an `id` merge item by item in O(N);
/// a page changed on both sides in the same spot is kept twice ("… (other device)").
pub fn merge(base: &Store, local: &Store, remote: &Store) -> Result<Store, String> {
    let (b, l, r) = (canon(base), canon(local), canon(remote));
    if l == b || l == r {
        let mut s = remote.clone();
        tidy(&mut s);
        return Ok(s);
    }
    if r == b {
        let mut s = local.clone();
        tidy(&mut s);
        return Ok(s);
    }
    let v = mv(&b, &l, &r, false, None).unwrap_or(l);
    let mut s: Store = serde_json::from_value(v).map_err(|e| {
        tf!(
            "Couldn't combine the changes ({e}); nothing was changed.",
            e = e
        )
    })?;
    tidy(&mut s);
    dedupe(&mut s);
    Ok(s)
}

pub(super) fn tidy(s: &mut Store) {
    rescue_locked(s);
    rekey_study(s);
}

fn reid_page_contents(p: &mut Page) {
    for b in &mut p.blocks {
        b.id = new_id();
    }
    for st in &mut p.strokes {
        st.id = new_id();
    }
    for c in &mut p.cards {
        c.id = new_id();
    }
    for r in &mut p.recordings {
        r.id = new_id();
    }
}

/// A section locked on one device while another still wrote in it comes out of the merge holding the
/// lock and plain pages, and saving would drop those pages (nobody has a key for them). Move them into
/// their own plain section next to it instead.
fn rescue_locked(s: &mut Store) {
    for n in &mut s.notebooks {
        let mut i = 0;
        while i < n.sections.len() {
            let sec = &mut n.sections[i];
            if sec.lock.is_some() && sec.pages.iter().any(|p| p.kind != PageKind::Locked) {
                let mut pages: Vec<Page> = std::mem::take(&mut sec.pages)
                    .into_iter()
                    .filter(|p| p.kind != PageKind::Locked)
                    .collect();
                sec.pages = vec![sec.placeholder()];
                for p in &mut pages {
                    p.id = new_id();
                    p.other_of = None;
                    reid_page_contents(p);
                }
                let copy = Section {
                    id: new_id(),
                    name: format!("{} (other device)", sec.name),
                    color: sec.color,
                    pages,
                    lock: None,
                    locked_files: vec![],
                };
                n.sections.insert(i + 1, copy);
                i += 1;
            }
            i += 1;
        }
    }
}

/// `strict`: inside a page, where a clash means the page is kept twice (`Err`); elsewhere this device's value wins.
/// `field`: the parent object key (used for explicit typed handling of `study`, `trash`, `pages`, `sections`).
fn mv(b: &Value, l: &Value, r: &Value, strict: bool, field: Option<&str>) -> Result<Value, ()> {
    if l == r || r == b {
        return Ok(l.clone());
    }
    if l == b {
        return Ok(r.clone());
    }
    match (l, r) {
        // Explicit handling for `Store::study` map: each entry is a `CardState { bx, due }`, atomic per card.
        (Value::Object(lo), Value::Object(ro)) if field == Some("study") => {
            let empty = Map::new();
            let bo = b.as_object().unwrap_or(&empty);
            let mut out = Map::new();
            for k in lo.keys().chain(ro.keys().filter(|k| !lo.contains_key(*k))) {
                match (bo.get(k), lo.get(k), ro.get(k)) {
                    (Some(bv), Some(lv), Some(rv)) => {
                        let pick = if lv == bv { rv } else { lv };
                        out.insert(k.clone(), pick.clone());
                    }
                    (None, Some(lv), Some(_)) => {
                        out.insert(k.clone(), lv.clone());
                    }
                    (Some(bv), Some(v), None) | (Some(bv), None, Some(v)) => {
                        if v != bv {
                            out.insert(k.clone(), v.clone());
                        }
                    }
                    (None, Some(v), None) | (None, None, Some(v)) => {
                        out.insert(k.clone(), v.clone());
                    }
                    _ => {}
                }
            }
            Ok(Value::Object(out))
        }
        (Value::Object(lo), Value::Object(ro)) => {
            let empty = Map::new();
            let bo = b.as_object().unwrap_or(&empty);
            let mut out = Map::new();
            for k in lo.keys().chain(ro.keys().filter(|k| !lo.contains_key(*k))) {
                match (bo.get(k), lo.get(k), ro.get(k)) {
                    (bv, Some(lv), Some(rv)) => {
                        out.insert(
                            k.clone(),
                            mv(bv.unwrap_or(&Value::Null), lv, rv, strict, Some(k.as_str()))?,
                        );
                    }
                    // removed on one side: gone, unless the other side changed it (then keep the change)
                    (Some(bv), Some(v), None) | (Some(bv), None, Some(v)) => {
                        if v != bv {
                            if strict {
                                return Err(());
                            }
                            out.insert(k.clone(), v.clone());
                        }
                    }
                    (None, Some(v), None) | (None, None, Some(v)) => {
                        out.insert(k.clone(), v.clone());
                    }
                    _ => {}
                }
            }
            Ok(Value::Object(out))
        }
        (Value::Array(la), Value::Array(ra)) if ids(la) && ids(ra) => {
            let empty = vec![];
            Ok(Value::Array(merge_ids(
                b.as_array().filter(|a| ids(a)).unwrap_or(&empty),
                la,
                ra,
                strict,
                field,
            )?))
        }
        // `Store::trash` list (no numeric `id`s): keep what either side added, drop what either side removed.
        (Value::Array(la), Value::Array(ra)) if !strict && field == Some("trash") => {
            let empty = vec![];
            let ba = b.as_array().unwrap_or(&empty);
            let mut out: Vec<Value> = la
                .iter()
                .filter(|v| !ba.contains(v) || ra.contains(v))
                .cloned()
                .collect();
            out.extend(
                ra.iter()
                    .filter(|v| !ba.contains(v) && !la.contains(v))
                    .cloned(),
            );
            Ok(Value::Array(out))
        }
        // `Section::locked_files` manifest (string set): union of both sides so no attachment is lost.
        (Value::Array(la), Value::Array(ra)) if !strict && field == Some("locked_files") => {
            let mut seen = HashSet::new();
            let mut out = vec![];
            for v in la.iter().chain(ra.iter()) {
                if let Some(s) = v.as_str() {
                    if seen.insert(s.to_string()) {
                        out.push(v.clone());
                    }
                }
            }
            Ok(Value::Array(out))
        }
        _ => {
            if strict {
                Err(())
            } else {
                Ok(l.clone())
            }
        }
    }
}

fn id_of(v: &Value) -> Option<u64> {
    v.get("id").and_then(Value::as_u64)
}
fn ids(a: &[Value]) -> bool {
    a.iter().all(|v| id_of(v).is_some())
}

/// Linear-time O(|l| + |r|) three-way merge for ID-keyed arrays (notebooks, sections, pages, blocks, strokes, cards, recordings).
fn merge_ids(
    b: &[Value],
    l: &[Value],
    r: &[Value],
    strict: bool,
    field: Option<&str>,
) -> Result<Vec<Value>, ()> {
    let bm: HashMap<u64, &Value> = b.iter().filter_map(|v| Some((id_of(v)?, v))).collect();
    let rm: HashMap<u64, &Value> = r.iter().filter_map(|v| Some((id_of(v)?, v))).collect();
    let lm: HashMap<u64, &Value> = l.iter().filter_map(|v| Some((id_of(v)?, v))).collect();
    let is_sections = field == Some("sections");
    let is_pages = field == Some("pages");

    let mut kept = Vec::with_capacity(l.len());
    let mut kept_ids = HashSet::with_capacity(l.len());
    for lv in l {
        let i = id_of(lv).unwrap_or_default();
        match (bm.get(&i), rm.get(&i)) {
            (bv, Some(rv)) => {
                let bv = bv.copied().unwrap_or(&Value::Null);
                // A locked section's pages are one encrypted blob: if changed on both sides, keep both.
                let lock = |v: &Value| v.get("lock").cloned().unwrap_or(Value::Null);
                if is_sections
                    && lock(lv) != lock(bv)
                    && lock(rv) != lock(bv)
                    && lock(lv) != lock(rv)
                {
                    kept.push(lv.clone());
                    kept_ids.insert(i);
                    let copy = section_copy(rv);
                    if let Some(cid) = id_of(&copy) {
                        kept_ids.insert(cid);
                    }
                    kept.push(copy);
                    continue;
                }
                if is_pages {
                    match mv(bv, lv, rv, true, None) {
                        Ok(v) => {
                            kept.push(v);
                            kept_ids.insert(i);
                        }
                        Err(()) => {
                            kept.push(lv.clone());
                            kept_ids.insert(i);
                            let copy = conflict_copy(rv);
                            if let Some(cid) = id_of(&copy) {
                                kept_ids.insert(cid);
                            }
                            kept.push(copy);
                        }
                    }
                } else {
                    kept.push(mv(bv, lv, rv, strict, None)?);
                    kept_ids.insert(i);
                }
            }
            (Some(bv), None) => {
                if lv != *bv {
                    kept.push(lv.clone());
                    kept_ids.insert(i);
                }
            }
            (None, None) => {
                kept.push(lv.clone());
                kept_ids.insert(i);
            }
        }
    }

    // Collect remote-only additions/re-creations keyed by their nearest preceding item already in `kept`.
    let mut front: Vec<Value> = vec![];
    let mut after: HashMap<u64, Vec<Value>> = HashMap::new();
    let mut last_anchor: Option<u64> = None;
    for rv in r {
        let i = id_of(rv).unwrap_or_default();
        if kept_ids.contains(&i) {
            last_anchor = Some(i);
            continue;
        }
        if lm.contains_key(&i) {
            continue;
        }
        if bm.get(&i).is_some_and(|bv| *bv == rv) {
            continue;
        }
        match last_anchor {
            Some(anchor) => after.entry(anchor).or_default().push(rv.clone()),
            None => front.push(rv.clone()),
        }
    }

    let mut out =
        Vec::with_capacity(kept.len() + front.len() + after.values().map(Vec::len).sum::<usize>());
    out.extend(front);
    for v in kept {
        let i = id_of(&v).unwrap_or_default();
        out.push(v);
        if let Some(extra) = after.remove(&i) {
            out.extend(extra);
        }
    }
    Ok(out)
}

/// The other device's version of a locked section that both changed, as its own section.
fn section_copy(v: &Value) -> Value {
    let mut c = v.clone();
    let id = new_id();
    c["id"] = id.into();
    c["name"] = format!("{} (other device)", c["name"].as_str().unwrap_or("")).into();
    if let Some(p) = c["pages"].as_array_mut().and_then(|a| a.first_mut()) {
        p["id"] = id.into();
    }
    c
}

/// The other device's version of a page that both changed, as its own page with fresh inner IDs.
fn conflict_copy(v: &Value) -> Value {
    let mut c = v.clone();
    c["other_of"] = c["id"].clone();
    c["id"] = new_id().into();
    let t = c["title"].as_str().unwrap_or("").to_string();
    c["title"] = format!(
        "{} (other device)",
        if t.trim().is_empty() {
            "Untitled page"
        } else {
            &t
        }
    )
    .into();
    for list in ["blocks", "strokes", "cards", "recordings"] {
        if let Some(a) = c[list].as_array_mut() {
            for x in a {
                x["id"] = new_id().into();
            }
        }
    }
    c
}

/// Give every notebook, section, page, and duplicated page's inner items their own unique ID.
pub fn dedupe(s: &mut Store) {
    let mut seen = HashSet::new();
    for n in &mut s.notebooks {
        if !seen.insert(n.id) {
            n.id = new_id();
        }
        for sec in &mut n.sections {
            if !seen.insert(sec.id) {
                sec.id = new_id();
            }
            let sid = sec.id;
            for p in &mut sec.pages {
                if p.kind == PageKind::Locked {
                    p.id = sid;
                } else if !seen.insert(p.id) {
                    p.id = new_id();
                    reid_page_contents(p);
                }
            }
        }
    }
}

/// Floats and maps compare reliably only after a round trip through JSON text.
pub(super) fn canon<T: Serialize>(v: &T) -> Value {
    serde_json::to_vec(v)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}
