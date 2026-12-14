use super::*;
use crate::model::{sample, Page, Stroke};
use serde_json::json;

fn as_json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap()
}

/// A page with one real stroke and one stroke that has no points.
fn page_with_ink() -> Page {
    let mut p = Page::new("Ink");
    let stroke = |points: Vec<[f32; 3]>| {
        let mut s: Stroke = serde_json::from_value(json!({
            "id": 1, "points": [], "color": [0, 0, 0, 255], "width": 2.0, "highlighter": false
        }))
        .unwrap();
        s.points = points;
        s
    };
    p.strokes
        .push(stroke(vec![[1.0, 2.0, 0.5], [3.0, 4.0, 0.7]]));
    p.strokes.push(stroke(vec![]));
    p
}

#[test]
fn steps_cover_every_version() {
    // bumping a constant without adding the step (or the other way round) fails here
    assert_eq!(LIBRARY_STEPS.len() as u32, LIBRARY_SCHEMA - LEGACY_SCHEMA);
    assert_eq!(PAGE_STEPS.len() as u32, PAGE_SCHEMA - LEGACY_SCHEMA);
}

#[test]
fn format_versions_are_pinned() {
    // changing any of these is a format change: add a migration and a fixture, then update this
    assert_eq!((LEGACY_SCHEMA, LIBRARY_SCHEMA, PAGE_SCHEMA), (1, 2, 2));
    assert_eq!(crate::wal::WAL_VERSION, 1);
    assert_eq!(crate::vault::V_ARGON2, 1);
    assert_eq!(crate::vault::KDF_ARGON2ID_V1, 1);
}

#[test]
fn what_is_saved_names_its_version_and_reads_back_unchanged() {
    let store = sample();
    let bytes = encode_library(&store).unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v[SCHEMA_KEY], LIBRARY_SCHEMA);
    let (back, migrated) = decode_library(&bytes).unwrap();
    assert!(!migrated);
    assert_eq!(as_json(&back), as_json(&store));
    let page = page_with_ink();
    let bytes = encode_page(&page).unwrap();
    let (back, migrated) = decode_page(&bytes).unwrap();
    assert!(!migrated);
    assert_eq!(as_json(&back), as_json(&page));
}

#[test]
fn an_older_app_still_reads_what_this_one_saves() {
    // 0.4 to 0.6 deserialise straight into the model and ignore keys they don't know
    let bytes = encode_library(&sample()).unwrap();
    assert!(serde_json::from_slice::<Store>(&bytes).is_ok());
    let bytes = encode_page(&page_with_ink()).unwrap();
    assert!(serde_json::from_slice::<Page>(&bytes).is_ok());
}

#[test]
fn files_from_before_0_7_0_are_version_1_and_move_forward() {
    // what 0.6.0 wrote: the model itself, no `schema`
    let original = sample();
    let old = serde_json::to_vec(&original).unwrap();
    assert_eq!(peek(&old).unwrap(), LEGACY_SCHEMA);
    let (store, migrated) = decode_library(&old).unwrap();
    assert!(migrated);
    assert_eq!(as_json(&store), as_json(&original));
    // and a page
    let old = serde_json::to_vec(&page_with_ink()).unwrap();
    let (page, migrated) = decode_page(&old).unwrap();
    assert!(migrated);
    assert_eq!(
        page.strokes.len(),
        1,
        "the stroke with no points is dropped"
    );
    assert_eq!(
        page.strokes[0].points,
        vec![[1.0, 2.0, 0.5], [3.0, 4.0, 0.7]]
    );
    // saved again, it is current and stays put
    let (again, migrated) = decode_page(&encode_page(&page).unwrap()).unwrap();
    assert!(!migrated && as_json(&again) == as_json(&page));
}

#[test]
fn a_library_written_by_0_4_without_optional_lists_is_completed() {
    let old = br#"{"notebooks":[]}"#;
    let (store, migrated) = decode_library(old).unwrap();
    assert!(migrated && store.trash.is_empty() && store.study.is_empty());
    let mut v: Value = serde_json::from_slice(old).unwrap();
    migrate(&mut v, LIBRARY_STEPS, LIBRARY_SCHEMA).unwrap();
    assert_eq!(
        v,
        json!({"notebooks": [], "trash": [], "study": {}, "schema": 2})
    );
}

#[test]
fn pages_waiting_in_recently_deleted_are_migrated_too() {
    let ink = serde_json::to_value(page_with_ink()).unwrap();
    let mut v = json!({
        "notebooks": [],
        "trash": [
            {"label": "p", "deleted": 1, "item": {"Page": {"notebook": 1, "section": 2, "page": ink.clone()}}},
            {"label": "s", "deleted": 1, "item": {"Section": {"notebook": 1, "section": {
                "id": 2, "name": "s", "color": [1, 2, 3], "pages": [ink.clone()]}}}},
            {"label": "n", "deleted": 1, "item": {"Notebook": {"id": 1, "name": "n", "color": [1, 2, 3],
                "sections": [{"id": 2, "name": "s", "color": [1, 2, 3], "pages": [ink]}]}}},
        ]
    });
    migrate(&mut v, LIBRARY_STEPS, LIBRARY_SCHEMA).unwrap();
    let strokes = |p: &Value| p["strokes"].as_array().unwrap().len();
    assert_eq!(strokes(&v["trash"][0]["item"]["Page"]["page"]), 1);
    assert_eq!(
        strokes(&v["trash"][1]["item"]["Section"]["section"]["pages"][0]),
        1
    );
    assert_eq!(
        strokes(&v["trash"][2]["item"]["Notebook"]["sections"][0]["pages"][0]),
        1
    );
    // and the result still reads as a library
    assert!(serde_json::from_value::<Store>(v).is_ok());
}

#[test]
fn migrating_twice_is_the_same_as_once() {
    let mut once = serde_json::to_value(page_with_ink()).unwrap();
    assert!(migrate(&mut once, PAGE_STEPS, PAGE_SCHEMA).unwrap());
    let mut twice = once.clone();
    assert!(!migrate(&mut twice, PAGE_STEPS, PAGE_SCHEMA).unwrap());
    assert_eq!(once, twice);
}

#[test]
fn a_newer_file_is_refused_not_guessed_at() {
    for newer in [3u64, 99, u32::MAX as u64, u64::MAX] {
        let lib = format!(r#"{{"schema":{newer},"notebooks":[]}}"#);
        assert!(matches!(
            decode_library(lib.as_bytes()),
            Err(FormatError::Newer { supported: 2, .. })
        ));
        let page = format!(r#"{{"schema":{newer},"id":1}}"#);
        assert!(matches!(
            decode_page(page.as_bytes()),
            Err(FormatError::Newer { supported: 2, .. })
        ));
    }
    // the refusal comes before anything is read into the model: unknown future fields don't matter
    assert!(matches!(
        decode_page(br#"{"schema":3,"id":"not even a number","blocks":{"future":true}}"#),
        Err(FormatError::Newer { found: 3, .. })
    ));
}

#[test]
fn a_schema_that_is_not_a_version_is_refused() {
    for bad in ["0", "-1", "1.5", "\"2\"", "null", "true", "[]", "{}", "1e3"] {
        let page = format!(
            r#"{{"schema":{bad},"id":1,"title":"t","created":1,"blocks":[],"strokes":[]}}"#
        );
        assert!(
            matches!(decode_page(page.as_bytes()), Err(FormatError::BadSchema)),
            "{bad}"
        );
    }
}

#[test]
fn things_that_are_not_files_of_ours_are_errors_not_panics() {
    for junk in [
        &b""[..],
        b"{",
        b"[]",
        b"null",
        b"42",
        b"\"x\"",
        b"\xff\xfe",
        b"{\"schema\":1}",
        b"{\"notebooks\":3}",
    ] {
        assert!(decode_library(junk).is_err(), "{junk:?}");
        assert!(decode_page(junk).is_err(), "{junk:?}");
    }
    // a migration step that meets the wrong shape says so
    let mut v = json!({"notebooks": 5});
    assert!(matches!(
        migrate(&mut v, LIBRARY_STEPS, LIBRARY_SCHEMA),
        Err(FormatError::Step { to: 2, .. })
    ));
    let mut v = json!([1, 2]);
    assert!(migrate(&mut v, PAGE_STEPS, PAGE_SCHEMA).is_err());
}

#[test]
fn lock_headers_are_checked_before_any_key_is_made() {
    use crate::model::{KdfParams, Lock};
    use crate::vault::{inspect, V_ARGON2, V_PBKDF2};
    let good = Lock {
        v: V_ARGON2,
        salt: "AAECAwQFBgcICQoLDA0ODw==".into(),
        nonce: "9HLh+/FmWANFR8Ut".into(),
        data: "x".repeat(40),
        kdf: Some(KdfParams::CURRENT),
    };
    assert!(inspect(&good).is_ok());
    let mut headerless = good.clone();
    headerless.kdf = None;
    assert_eq!(
        inspect(&headerless).unwrap().kdf,
        Some(KdfParams::LEGACY_V1)
    );
    let mut v0 = good.clone();
    v0.v = V_PBKDF2;
    v0.kdf = None;
    assert_eq!(inspect(&v0).unwrap().kdf, None);
    let bad = |f: &dyn Fn(&mut Lock)| {
        let mut l = good.clone();
        f(&mut l);
        inspect(&l).unwrap_err().to_string()
    };
    assert!(bad(&|l| l.v = 2).contains("newer version"));
    assert!(bad(&|l| l.salt = "!!".into()).contains("damaged"));
    assert!(bad(&|l| l.salt = "AAEC".into()).contains("damaged"));
    assert!(bad(&|l| l.nonce = "AAEC".into()).contains("damaged"));
    assert!(bad(&|l| l.data = "short".into()).contains("damaged"));
    assert!(bad(&|l| l.kdf.as_mut().unwrap().m_kib = u32::MAX).contains("aren't supported"));
    assert!(bad(&|l| l.kdf.as_mut().unwrap().t_cost = 0).contains("aren't supported"));
    assert!(bad(&|l| l.kdf.as_mut().unwrap().kdf_v = 9).contains("newer version"));
    assert!(
        bad(&|l| l.v = V_PBKDF2).contains("damaged"),
        "a PBKDF2 lock has no Argon2id header"
    );
}

#[test]
fn numbers_json_cannot_hold_never_make_a_page_unreadable() {
    let mut p = page_with_ink();
    p.strokes[0].points.push([f32::NAN, 1.0, 1.0]);
    p.strokes[0].points.push([1.0, f32::INFINITY, 1.0]);
    p.strokes[0].width = f32::NAN;
    p.strokes.push({
        let mut s = p.strokes[0].clone();
        s.points = vec![[f32::NEG_INFINITY, 0.0, 0.0]];
        s
    });
    p.blocks.push(crate::model::block(
        f32::NAN,
        2.0,
        f32::INFINITY,
        crate::model::Kind::Text {
            text: "kept".into(),
            heading: 0,
        },
    ));
    let (back, _) = decode_page(&encode_page(&p).unwrap()).expect("page still reads");
    assert_eq!(
        back.strokes.len(),
        1,
        "the stroke with only bad points goes, the empty one too"
    );
    assert_eq!(
        back.strokes[0].points,
        vec![[1.0, 2.0, 0.5], [3.0, 4.0, 0.7]]
    );
    assert_eq!(back.strokes[0].width, 1.0);
    assert_eq!(back.blocks[0].pos, [0.0, 2.0]);
    // the same for a page in Recently deleted
    let mut store = sample();
    store.trash.push(crate::model::Trashed {
        label: "x".into(),
        deleted: 1,
        item: crate::model::TrashItem::Page {
            notebook: 1,
            section: 2,
            page: p,
        },
        at: None,
    });
    assert!(decode_library(&encode_library(&store).unwrap()).is_ok());
}
