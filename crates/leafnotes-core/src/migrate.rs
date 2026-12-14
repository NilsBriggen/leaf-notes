//! Versioned file formats and the way forward from each old version.
//!
//! Every format that is saved to disk or shared names its version, and an app that meets a version
//! it doesn't know refuses it instead of guessing:
//!
//! | what                       | where the version is           | now | older files |
//! |----------------------------|--------------------------------|-----|-------------|
//! | library (`library.json`)   | `"schema"` key                 | 2   | no key = 1  |
//! | page (`pages/<id>.json`)   | `"schema"` key                 | 2   | no key = 1  |
//! | locked section             | `lock.v` and `lock.kdf.kdf_v`  | 1/1 | `v` 0 = PBKDF2 (see `vault`) |
//! | journal (`journal.wal`)    | byte 6 of the header           | 1   | (see `wal`) |
//! | sync copy (`library.json` on the server) | `"format"` key   | 2   | (see `sync`) |
//!
//! Older apps ignore the `schema` key, so a file written by this version still opens in 0.4–0.6.
//!
//! # Moving forward
//! A file is read as plain JSON first only to find its `schema`. A file at the current version is
//! then read directly into the model. An older one goes through [`LIBRARY_STEPS`] / [`PAGE_STEPS`]:
//! one function per version, applied in order (`steps[0]` turns version 1 into 2, and so on) on the
//! JSON value, and only then is it read into the model. The result is saved in the current format
//! with the next save. A newer file is an error, never silently loaded: loading it would drop what
//! it holds and the next save would overwrite it.
//!
//! To add a version: bump the constant, append one step, add the old format as a fixture to the
//! tests. `steps_cover_every_version` fails until all three agree.
use crate::error::FormatError;
use crate::model::{Page, Store, TrashItem};
use serde_json::Value;

/// Key that holds a file's format version.
pub const SCHEMA_KEY: &str = "schema";
/// What a file without a `schema` key is: everything written before 0.7.0.
pub const LEGACY_SCHEMA: u32 = 1;
/// The library format this app writes.
pub const LIBRARY_SCHEMA: u32 = 2;
/// The page format this app writes.
pub const PAGE_SCHEMA: u32 = 2;

/// One step of a migration: bring the JSON value from version `n` to `n + 1`.
type Step = fn(&mut Value) -> Result<(), FormatError>;

/// `LIBRARY_STEPS[n - 1]` turns a library of version `n` into version `n + 1`.
const LIBRARY_STEPS: &[Step] = &[library_v1_to_v2];
/// `PAGE_STEPS[n - 1]` turns a page of version `n` into version `n + 1`.
const PAGE_STEPS: &[Step] = &[page_v1_to_v2];

/// A struct's fields plus its `schema`, written as one JSON object.
#[derive(serde::Serialize)]
struct Versioned<'a, T: serde::Serialize> {
    schema: u32,
    #[serde(flatten)]
    inner: &'a T,
}

/// A library as saved today.
pub fn encode_library(store: &Store) -> Result<Vec<u8>, serde_json::Error> {
    if trashed_pages(store).all(is_finite) {
        return encode(store, LIBRARY_SCHEMA);
    }
    let mut clean = store.clone();
    for t in &mut clean.trash {
        match &mut t.item {
            TrashItem::Page { page, .. } => sanitize(page),
            TrashItem::Section { section, .. } => section.pages.iter_mut().for_each(sanitize),
            TrashItem::Notebook(n) => n
                .sections
                .iter_mut()
                .flat_map(|s| s.pages.iter_mut())
                .for_each(sanitize),
        }
    }
    encode(&clean, LIBRARY_SCHEMA)
}

/// A page as saved today.
pub fn encode_page(page: &Page) -> Result<Vec<u8>, serde_json::Error> {
    if is_finite(page) {
        return encode(page, PAGE_SCHEMA);
    }
    let mut clean = page.clone();
    sanitize(&mut clean);
    encode(&clean, PAGE_SCHEMA)
}

fn encode<T: serde::Serialize>(v: &T, schema: u32) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(&Versioned { schema, inner: v })
}

fn trashed_pages(store: &Store) -> impl Iterator<Item = &Page> {
    store.trash.iter().flat_map(|t| -> Vec<&Page> {
        match &t.item {
            TrashItem::Page { page, .. } => vec![page],
            TrashItem::Section { section, .. } => section.pages.iter().collect(),
            TrashItem::Notebook(n) => n.sections.iter().flat_map(|s| &s.pages).collect(),
        }
    })
}

/// JSON has no NaN or infinity: `serde_json` writes `null`, which no number field reads back, so
/// one bad number from a pen driver would make the whole page unreadable. True when none are in `p`.
fn is_finite(p: &Page) -> bool {
    p.strokes.iter().all(|s| {
        s.width.is_finite()
            && s.t.is_finite()
            && s.points.iter().all(|q| q.iter().all(|v| v.is_finite()))
    }) && p
        .blocks
        .iter()
        .all(|b| b.pos.iter().all(|v| v.is_finite()) && b.width.is_finite() && b.t.is_finite())
        && p.recordings
            .iter()
            .all(|r| r.start.is_finite() && r.secs.is_finite())
}

/// Make `p` writable: drop pen points that aren't numbers (and strokes left with none), and read any
/// other number that isn't one as zero. Losing a point is better than losing the page.
fn sanitize(p: &mut Page) {
    let fix32 = |v: &mut f32, to: f32| {
        if !v.is_finite() {
            *v = to;
        }
    };
    let fix64 = |v: &mut f64| {
        if !v.is_finite() {
            *v = 0.0;
        }
    };
    for s in &mut p.strokes {
        s.points.retain(|q| q.iter().all(|v| v.is_finite()));
        fix32(&mut s.width, 1.0);
        fix64(&mut s.t);
    }
    p.strokes.retain(|s| !s.points.is_empty());
    for b in &mut p.blocks {
        b.pos.iter_mut().for_each(|v| fix32(v, 0.0));
        fix32(&mut b.width, 0.0);
        fix64(&mut b.t);
    }
    for r in &mut p.recordings {
        fix64(&mut r.start);
        fix32(&mut r.secs, 0.0);
    }
}

/// The version a `schema` value names (none = [`LEGACY_SCHEMA`]).
fn schema_from(v: Option<&Value>) -> Result<u32, FormatError> {
    match v {
        None => Ok(LEGACY_SCHEMA),
        Some(n) => match n.as_u64() {
            Some(0) | None => Err(FormatError::BadSchema),
            Some(n) => Ok(u32::try_from(n).unwrap_or(u32::MAX)),
        },
    }
}

/// The version a JSON file names (none = [`LEGACY_SCHEMA`]).
pub fn schema_of(v: &Value) -> Result<u32, FormatError> {
    schema_from(v.get(SCHEMA_KEY))
}

/// Bring `v` up to `current` with `steps`. Returns whether anything changed.
fn migrate(v: &mut Value, steps: &[Step], current: u32) -> Result<bool, FormatError> {
    if !v.is_object() {
        return Err(FormatError::BadSchema);
    }
    let found = schema_of(v)?;
    if found > current {
        return Err(FormatError::Newer {
            found,
            supported: current,
        });
    }
    if found == current {
        return Ok(false);
    }
    for step in steps
        .iter()
        .skip(found as usize - 1)
        .take((current - found) as usize)
    {
        step(v)?;
    }
    if let Some(o) = v.as_object_mut() {
        o.insert(SCHEMA_KEY.into(), current.into());
    }
    Ok(true)
}

/// Only the version of a file, without building anything: cheap even for a big page.
fn peek(bytes: &[u8]) -> Result<u32, FormatError> {
    #[derive(serde::Deserialize)]
    struct Head {
        #[serde(default)]
        schema: Option<Value>,
    }
    let head: Head = serde_json::from_slice(bytes)?;
    schema_from(head.schema.as_ref())
}

fn decode<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    steps: &[Step],
    current: u32,
) -> Result<(T, bool), FormatError> {
    let found = peek(bytes)?;
    if found > current {
        return Err(FormatError::Newer {
            found,
            supported: current,
        });
    }
    if found == current {
        return Ok((serde_json::from_slice(bytes)?, false));
    }
    let mut v: Value = serde_json::from_slice(bytes)?;
    migrate(&mut v, steps, current)?;
    Ok((serde_json::from_value(v)?, true))
}

/// Read a library of any version this app knows. The flag says it was migrated (so the next save
/// writes it in the current format).
pub fn decode_library(bytes: &[u8]) -> Result<(Store, bool), FormatError> {
    decode(bytes, LIBRARY_STEPS, LIBRARY_SCHEMA)
}

/// Read a page file of any version this app knows.
pub fn decode_page(bytes: &[u8]) -> Result<(Page, bool), FormatError> {
    decode(bytes, PAGE_STEPS, PAGE_SCHEMA)
}

/// A stroke with no points is nothing to keep (and nothing a pen could have drawn).
fn drop_empty_strokes(page: &mut Value) {
    if let Some(strokes) = page.get_mut("strokes").and_then(Value::as_array_mut) {
        strokes.retain(|s| {
            s.get("points")
                .and_then(Value::as_array)
                .is_some_and(|p| !p.is_empty())
        });
    }
}

fn page_v1_to_v2(v: &mut Value) -> Result<(), FormatError> {
    drop_empty_strokes(v);
    Ok(())
}

/// Version 2 of the library: the lists the rest of the app counts on are always there, and pages
/// waiting in Recently deleted get the same treatment as page files.
fn library_v1_to_v2(v: &mut Value) -> Result<(), FormatError> {
    let step = |why| FormatError::Step { to: 2, why };
    let o = v
        .as_object_mut()
        .ok_or_else(|| step("library is not an object"))?;
    if !o.get("notebooks").is_some_and(Value::is_array) {
        return Err(step("no list of notebooks"));
    }
    o.entry("trash").or_insert_with(|| Value::Array(vec![]));
    o.entry("study")
        .or_insert_with(|| Value::Object(Default::default()));
    let pages_of = |section: &mut Value| {
        if let Some(pages) = section.get_mut("pages").and_then(Value::as_array_mut) {
            pages.iter_mut().for_each(drop_empty_strokes);
        }
    };
    if let Some(trash) = o.get_mut("trash").and_then(Value::as_array_mut) {
        for t in trash {
            let Some(item) = t.get_mut("item") else {
                continue;
            };
            if let Some(page) = item.get_mut("Page").and_then(|p| p.get_mut("page")) {
                drop_empty_strokes(page);
            }
            if let Some(section) = item.get_mut("Section").and_then(|s| s.get_mut("section")) {
                pages_of(section);
            }
            if let Some(nb) = item.get_mut("Notebook") {
                if let Some(sections) = nb.get_mut("sections").and_then(Value::as_array_mut) {
                    sections.iter_mut().for_each(pages_of);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
