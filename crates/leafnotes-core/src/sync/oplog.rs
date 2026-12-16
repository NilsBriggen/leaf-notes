//! Per-page op log (0.9.0): a CRDT-lite under the WebDAV / folder / Drive sync, no server of our own.
//!
//! Every change to a page becomes an append-only op `{deviceId, hlc, opType, payload}` on one key
//! of the page: `page` (the page exists), `f/<field>` (title, paper, …), `<list>/<id>` (one block,
//! stroke, card or recording) or `o/<list>` (an explicit order of a list). `hlc` is a hybrid logical
//! clock (wall milliseconds, counter), so `(hlc, deviceId)` is unique and totally ordered. Each op
//! names the ops of its key it replaces (`prev`, the heads this device saw).
//!
//! **Merge is set union.** What a page looks like is a pure function of the set of ops, so two
//! devices that hold the same ops show the same page, whatever order the ops arrived in, however
//! often each arrived (convergence, commutativity, idempotence). Per key:
//!
//! - the heads are the ops no other op replaces;
//! - a field or an order takes the head with the greatest `(hlc, deviceId)`; for a field a person
//!   types ([`TEXT_FIELDS`]: the title), every other head with a *different* value is kept on the
//!   page as a heading block of its own below everything else (on a flashcard deck, which shows
//!   only its cards: as a card at the end of the deck, empty back), so two devices that renamed the
//!   page offline both keep their title; the next device that records the page settles the field and
//!   turns the copy into an ordinary block or card. The other fields (paper, level, kind, created,
//!   `other_of`) are settings, not words, and the greatest head wins;
//! - a list item takes that head too, and every other head with a *different* value is kept beside
//!   it as its own item with an id derived from the op (two devices that wrote the same paragraph
//!   offline both keep their text: nothing written is lost); the next device that records the page
//!   settles the item and the copy into two ordinary items;
//! - a removal only wins over the values it saw: an edit made meanwhile on another device stays
//!   (add wins).
//!
//! **Snapshots.** A snapshot summarises every op up to a frontier (a version vector): the ops still
//! in force under it, the replaced ops that point past it, and when each item was first written
//! (its place in the list). Ops at or below a snapshot's frontier that it doesn't keep are replaced.
//! A device only compacts up to the frontier *every* device with a log of the page has acknowledged
//! (each device file carries the device's version vector), so every device already holds the raw
//! ops it drops; the snapshot travels in the same file as the shorter log, so a device that joins
//! later is complete too. Compacting never changes what the page looks like (tested).
//!
//! **History.** Without the ops after a moment `t`, the same function gives the page as it was at
//! `t`: point-in-time restore (see history.rs).
use super::merge::canon;
use crate::model::{Block, DeckCard, Kind, Page, PageKind, Tag};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The lists of a page whose items have their own ids.
pub const LISTS: [&str; 4] = ["blocks", "strokes", "cards", "recordings"];
/// The key that says the page exists.
pub const PAGE_KEY: &str = "page";
/// A sibling block (kept beside the one that won) sits this far below it.
const SIBLING_DROP: f32 = 40.0;
/// The fields of a page that hold words a person typed: a value that lost is kept on the page.
pub const TEXT_FIELDS: [&str; 1] = ["title"];
/// Where a kept field value goes: this far from the left, as wide as this.
const FIELD_COPY_X: f32 = 24.0;
const FIELD_COPY_WIDTH: f32 = 336.0;

/// Hybrid logical clock: (wall clock in ms, counter). Ordered by wall time, then counter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Hlc(pub u64, pub u32);

impl Hlc {
    pub fn wall_ms(self) -> u64 {
        self.0
    }
}

/// A device's clock: never goes back, and moves past every op it has seen.
#[derive(Clone, Copy, Debug, Default)]
pub struct Clock {
    last: Hlc,
}

impl Clock {
    pub fn new(last: Hlc) -> Self {
        Clock { last }
    }

    pub fn last(&self) -> Hlc {
        self.last
    }

    pub fn observe(&mut self, h: Hlc) {
        if h > self.last {
            self.last = h;
        }
    }

    pub fn tick(&mut self, now_ms: u64) -> Hlc {
        self.last = if now_ms > self.last.0 {
            Hlc(now_ms, 0)
        } else if self.last.1 == u32::MAX {
            Hlc(self.last.0 + 1, 0)
        } else {
            Hlc(self.last.0, self.last.1 + 1)
        };
        self.last
    }
}

/// `(hlc, deviceId)`: unique per op, and the order every device agrees on.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OpId(pub Hlc, pub String);

/// A version vector: per device, the greatest hlc.
pub type Vv = BTreeMap<String, Hlc>;

/// `id` is at or below the frontier `vv`.
pub fn covers(vv: &Vv, id: &OpId) -> bool {
    vv.get(&id.1).is_some_and(|h| id.0 <= *h)
}

/// Every entry of `a` is at or below `b`'s.
pub fn vv_le(a: &Vv, b: &Vv) -> bool {
    a.iter().all(|(d, h)| b.get(d).is_some_and(|x| h <= x))
}

fn vv_join(v: &mut Vv, d: &str, h: Hlc) {
    let e = v.entry(d.to_string()).or_default();
    if h > *e {
        *e = h;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpType {
    Put,
    Remove,
}

/// One change to one key of a page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Op {
    pub device_id: String,
    pub hlc: Hlc,
    pub op_type: OpType,
    pub key: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub payload: Value,
    /// The ops of this key this one replaces (the heads its device saw).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prev: Vec<OpId>,
}

impl Op {
    pub fn id(&self) -> OpId {
        OpId(self.hlc, self.device_id.clone())
    }

    fn is_put(&self) -> bool {
        self.op_type == OpType::Put
    }
}

/// Everything up to `frontier`, summarised.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Who made it and when (with `at`, its id).
    pub by: String,
    pub at: Hlc,
    pub frontier: Vv,
    /// The latest wall time in the frontier: the snapshot is history from this moment on.
    pub as_of_ms: u64,
    /// The ops at or below the frontier still in force (by no op at or below it replaced).
    pub ops: Vec<Op>,
    /// Ops above the frontier that ops at or below it replace.
    #[serde(default)]
    pub superseded: BTreeSet<OpId>,
    /// When each item was first written (its place in its list), for the ops it summarises.
    #[serde(default)]
    pub born: BTreeMap<String, OpId>,
}

impl Snapshot {
    pub fn id(&self) -> OpId {
        OpId(self.at, self.by.clone())
    }
}

/// What a device knows about one page: ops, snapshots and the other devices' acknowledgements.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "LogData", into = "LogData")]
pub struct NoteLog {
    pub ops: BTreeMap<OpId, Op>,
    pub snaps: BTreeMap<OpId, Snapshot>,
    /// Per device, the version vector it acknowledged (holds everything at or below).
    pub acks: BTreeMap<String, Vv>,
    /// History before this moment was compacted here: no exact restore point before it.
    pub history_from_ms: u64,
}

#[derive(Serialize, Deserialize)]
struct LogData {
    #[serde(default)]
    ops: Vec<Op>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    snaps: Vec<Snapshot>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    acks: BTreeMap<String, Vv>,
    #[serde(default, skip_serializing_if = "is_zero")]
    history_from_ms: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl From<LogData> for NoteLog {
    fn from(d: LogData) -> Self {
        let mut l = NoteLog { acks: d.acks, history_from_ms: d.history_from_ms, ..Default::default() };
        for op in d.ops {
            l.insert(op);
        }
        for s in d.snaps {
            l.snaps.entry(s.id()).or_insert(s);
        }
        l.normalize();
        l
    }
}

impl From<NoteLog> for LogData {
    fn from(l: NoteLog) -> Self {
        LogData { ops: l.ops.into_values().collect(), snaps: l.snaps.into_values().collect(), acks: l.acks, history_from_ms: l.history_from_ms }
    }
}

/// The page's keys after merging: per key its heads (greatest id first), and when each item was first written.
#[derive(Clone, Debug, Default)]
pub struct State {
    pub keys: BTreeMap<String, Vec<Op>>,
    pub born: BTreeMap<String, OpId>,
}

impl State {
    fn heads(&self, key: &str) -> Vec<OpId> {
        self.keys.get(key).map(|h| h.iter().map(Op::id).collect()).unwrap_or_default()
    }

    fn puts(&self, key: &str) -> Vec<&Op> {
        self.keys.get(key).map(|h| h.iter().filter(|o| o.is_put()).collect()).unwrap_or_default()
    }

    pub fn alive(&self) -> bool {
        !self.puts(PAGE_KEY).is_empty()
    }
}

impl NoteLog {
    /// Add one op; false if it was already here.
    pub fn insert(&mut self, op: Op) -> bool {
        let id = op.id();
        if self.ops.contains_key(&id) {
            return false;
        }
        self.ops.insert(id, op);
        true
    }

    /// Set union with `other` (ops, snapshots, acknowledgements).
    pub fn merge(&mut self, other: &NoteLog) {
        for (id, op) in &other.ops {
            self.ops.entry(id.clone()).or_insert_with(|| op.clone());
        }
        for (id, s) in &other.snaps {
            self.snaps.entry(id.clone()).or_insert_with(|| s.clone());
        }
        for (d, vv) in &other.acks {
            let mine = self.acks.entry(d.clone()).or_default();
            for (k, h) in vv {
                vv_join(mine, k, *h);
            }
        }
        self.history_from_ms = self.history_from_ms.max(other.history_from_ms);
        self.normalize();
    }

    /// [`merge`](Self::merge) of what another device sent: a snapshot that covers ops this device
    /// never held raw moves the earliest exact restore point up to it.
    pub fn ingest(&mut self, other: &NoteLog) {
        let raw = self.raw_seen();
        for s in other.snaps.values() {
            if !self.snaps.contains_key(&s.id()) && !vv_le(&s.frontier, &raw) {
                self.history_from_ms = self.history_from_ms.max(s.as_of_ms);
            }
        }
        self.merge(other);
    }

    /// Drop the snapshots another one makes redundant (its frontier is at or above theirs). Where
    /// raw history was already dropped here, exact restore points then start at the one that stays.
    pub fn normalize(&mut self) {
        let all: Vec<(OpId, Vv, u64)> = self.snaps.values().map(|s| (s.id(), s.frontier.clone(), s.as_of_ms)).collect();
        let mut from = self.history_from_ms;
        self.snaps.retain(|id, s| {
            let by = all.iter().filter(|(oid, f, _)| oid != id && vv_le(&s.frontier, f) && (!vv_le(f, &s.frontier) || oid > id)).map(|x| x.2).max();
            if let Some(as_of) = by {
                if from > 0 {
                    from = from.max(as_of);
                }
            }
            by.is_none()
        });
        self.history_from_ms = from;
    }

    /// Per device, the greatest hlc this log holds raw.
    pub fn raw_seen(&self) -> Vv {
        let mut v = Vv::new();
        for id in self.ops.keys() {
            vv_join(&mut v, &id.1, id.0);
        }
        v
    }

    /// Per device, how far this log is complete (raw ops and snapshots).
    pub fn seen(&self) -> Vv {
        let mut v = self.raw_seen();
        for s in self.snaps.values() {
            for (d, h) in &s.frontier {
                vv_join(&mut v, d, *h);
            }
            for op in &s.ops {
                vv_join(&mut v, &op.device_id, op.hlc);
            }
        }
        v
    }

    /// The greatest hlc anywhere in the log.
    pub fn max_hlc(&self) -> Hlc {
        self.seen().values().copied().max().unwrap_or_default()
    }

    /// The frontier every device that acknowledged this page has reached (empty: none).
    pub fn acked_frontier(&self) -> Vv {
        let mut it = self.acks.values();
        let Some(first) = it.next() else { return Vv::new() };
        let mut f = first.clone();
        for a in it {
            f.retain(|d, h| match a.get(d) {
                Some(x) => {
                    *h = (*h).min(*x);
                    true
                }
                None => false,
            });
        }
        f
    }

    fn snap_dead(snaps: &[&Snapshot], id: &OpId) -> bool {
        snaps.iter().any(|s| s.superseded.contains(id) || (covers(&s.frontier, id) && !s.ops.iter().any(|o| o.id() == *id)))
    }

    /// The merged state; `at`: as it was at that moment (ms), from the ops and snapshots of then.
    pub fn state(&self, at: Option<u64>) -> State {
        let snaps: Vec<&Snapshot> = self.snaps.values().filter(|s| at.is_none_or(|t| s.as_of_ms <= t)).collect();
        let then = |op: &Op| at.is_none_or(|t| op.hlc.0 <= t);
        let mut present: BTreeMap<OpId, &Op> = BTreeMap::new();
        for op in self.ops.values().chain(snaps.iter().flat_map(|s| s.ops.iter())) {
            if then(op) {
                present.entry(op.id()).or_insert(op);
            }
        }
        let mut dead: BTreeSet<&OpId> = present.values().flat_map(|o| o.prev.iter()).collect();
        for s in &snaps {
            dead.extend(s.superseded.iter());
        }
        let mut st = State::default();
        for s in &snaps {
            for (k, id) in &s.born {
                min_born(&mut st.born, k, id);
            }
        }
        for (id, op) in &present {
            if op.is_put() {
                min_born(&mut st.born, &op.key, id);
            }
            if dead.contains(id) || Self::snap_dead(&snaps, id) {
                continue;
            }
            st.keys.entry(op.key.clone()).or_default().push((*op).clone());
        }
        for heads in st.keys.values_mut() {
            heads.sort_by_key(|o| std::cmp::Reverse(o.id()));
        }
        st
    }

    /// A snapshot of everything at or below `f` (made by `by` at `at`), or None when there is
    /// nothing new to summarise. Only sound when this log is complete up to `f` (see `seen`).
    pub fn compact(&self, f: &Vv, by: &str, at: Hlc) -> Option<Snapshot> {
        if f.is_empty() || self.snaps.values().any(|s| vv_le(f, &s.frontier)) {
            return None;
        }
        let all: Vec<&Snapshot> = self.snaps.values().collect();
        let dominated: Vec<&Snapshot> = all.iter().copied().filter(|s| vv_le(&s.frontier, f)).collect();
        let mut present: BTreeMap<OpId, &Op> = BTreeMap::new();
        for op in self.ops.values().chain(all.iter().flat_map(|s| s.ops.iter())) {
            present.entry(op.id()).or_insert(op);
        }
        let covered: Vec<&Op> = present.values().copied().filter(|o| covers(f, &o.id())).collect();
        if covered.is_empty() {
            return None;
        }
        let replaced: BTreeSet<&OpId> = covered.iter().flat_map(|o| o.prev.iter()).collect();
        let ops: Vec<Op> = covered.iter().filter(|o| !replaced.contains(&o.id()) && !Self::snap_dead(&all, &o.id())).map(|o| (*o).clone()).collect();
        let mut superseded: BTreeSet<OpId> = replaced.into_iter().filter(|r| !covers(f, r)).cloned().collect();
        superseded.extend(dominated.iter().flat_map(|s| s.superseded.iter()).filter(|r| !covers(f, r)).cloned());
        let mut born = BTreeMap::new();
        for s in &dominated {
            for (k, id) in &s.born {
                min_born(&mut born, k, id);
            }
        }
        for o in covered.iter().filter(|o| o.is_put()) {
            min_born(&mut born, &o.key, &o.id());
        }
        let as_of_ms = f.values().map(|h| h.0).max().unwrap_or(0);
        Some(Snapshot { by: by.to_string(), at, frontier: f.clone(), as_of_ms, ops, superseded, born })
    }

    /// Drop raw ops a snapshot here covers, if written before `older_than_ms` (None: all of them).
    /// Returns how many went.
    pub fn trim(&mut self, older_than_ms: Option<u64>) -> usize {
        let snaps: Vec<(Vv, u64)> = self.snaps.values().map(|s| (s.frontier.clone(), s.as_of_ms)).collect();
        let before = self.ops.len();
        let mut from = self.history_from_ms;
        self.ops.retain(|id, _| {
            let old = older_than_ms.is_none_or(|t| id.0 .0 < t);
            match snaps.iter().find(|(f, _)| covers(f, id)) {
                Some((_, as_of)) if old => {
                    from = from.max(*as_of);
                    false
                }
                _ => true,
            }
        });
        self.history_from_ms = from;
        before - self.ops.len()
    }

    /// The ops of one device, without those a snapshot here covers up to an acknowledged frontier
    /// (every device holds those already), plus the snapshots: what that device's file holds.
    pub fn file_for(&self, device: &str) -> NoteLog {
        let acked = self.acked_frontier();
        let done: Vec<&Vv> = self.snaps.values().map(|s| &s.frontier).filter(|f| vv_le(f, &acked)).collect();
        let ops = self.ops.iter().filter(|(id, _)| id.1 == device && !done.iter().any(|f| covers(f, id))).map(|(id, o)| (id.clone(), o.clone())).collect();
        let mut acks = BTreeMap::new();
        acks.insert(device.to_string(), self.acks.get(device).cloned().unwrap_or_else(|| self.seen()));
        NoteLog { ops, snaps: self.snaps.clone(), acks, history_from_ms: 0 }
    }
}

fn min_born(born: &mut BTreeMap<String, OpId>, key: &str, id: &OpId) {
    match born.get_mut(key) {
        Some(b) if *b <= *id => {}
        Some(b) => *b = id.clone(),
        None => {
            born.insert(key.to_string(), id.clone());
        }
    }
}

/// `blocks/17` → ("blocks", 17).
pub fn split_list_key(key: &str) -> Option<(&'static str, u64)> {
    let (l, id) = key.split_once('/')?;
    let l = LISTS.iter().find(|x| **x == l)?;
    Some((l, id.parse().ok()?))
}

fn list_key(l: &str, id: u64) -> String {
    format!("{l}/{id}")
}

/// The id of the copy kept for a losing value of a list item (the same on every device).
pub fn sibling_id(key: &str, op: &OpId) -> u64 {
    let h = format!("{key}|{}|{}|{}", op.0 .0, op.0 .1, op.1).bytes().fold(0xcbf29ce484222325u64, |h, x| (h ^ x as u64).wrapping_mul(0x100000001b3));
    // below 2^53 (ids go through JSON as numbers), above anything `new_id` hands out soon
    (h & ((1u64 << 52) - 1)) | (1u64 << 52)
}

/// Payloads of `puts` (greatest id first) without repeats, with the op each came from.
fn distinct(puts: &[&Op]) -> Vec<(OpId, Value)> {
    let mut out: Vec<(OpId, Value)> = vec![];
    for o in puts {
        if !out.iter().any(|(_, v)| *v == o.payload) {
            out.push((o.id(), o.payload.clone()));
        }
    }
    out
}

/// The page this state shows (as JSON), whether it exists, and how many sibling copies it holds.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub page: Option<Value>,
    pub alive: bool,
    pub siblings: usize,
    /// Fields (title, paper, …) that two devices set to different values at once: only one value
    /// can be shown, so the other is lost unless something keeps it (see logsync.rs).
    pub field_conflicts: usize,
}

pub fn materialize(st: &State, note: u64) -> Shown {
    let mut obj = Map::new();
    let mut shown = Shown { alive: st.alive(), ..Default::default() };
    let mut orders: HashMap<&str, HashMap<u64, usize>> = HashMap::new();
    // per list: (place in the explicit order, first written, id, values)
    type Group = (usize, Option<OpId>, u64, Vec<Value>);
    let mut groups: HashMap<&str, Vec<Group>> = HashMap::new();
    let real: BTreeSet<&str> = st.keys.iter().filter(|(_, h)| h.iter().any(|o| o.is_put())).map(|(k, _)| k.as_str()).collect();
    // values of text fields that lost: (block id, text), kept as blocks below everything
    let mut field_copies: Vec<(u64, String)> = vec![];
    for (key, heads) in &st.keys {
        let puts: Vec<&Op> = heads.iter().filter(|o| o.is_put()).collect();
        let Some(w) = puts.first() else { continue };
        if key == PAGE_KEY {
            continue;
        }
        if let Some(f) = key.strip_prefix("f/") {
            if !TEXT_FIELDS.contains(&f) && distinct(&puts).len() > 1 {
                shown.field_conflicts += 1;
            }
            obj.insert(f.to_string(), w.payload.clone());
            if TEXT_FIELDS.contains(&f) {
                for (oid, v) in distinct(&puts).into_iter().skip(1) {
                    let sid = sibling_id(key, &oid);
                    // already settled into a block (or, on a deck, a card) of its own
                    if ["blocks", "cards"].iter().any(|l| real.contains(list_key(l, sid).as_str())) {
                        continue;
                    }
                    if let Some(s) = v.as_str().filter(|s| !s.trim().is_empty()) {
                        shown.siblings += 1;
                        field_copies.push((sid, s.to_string()));
                    }
                }
            }
        } else if let Some(l) = key.strip_prefix("o/") {
            let ids = w.payload.as_array().map(|a| a.iter().filter_map(Value::as_u64).collect::<Vec<u64>>()).unwrap_or_default();
            let l = LISTS.iter().copied().find(|x| *x == l).unwrap_or("");
            let m = orders.entry(l).or_default();
            for (i, id) in ids.into_iter().enumerate() {
                m.entry(id).or_insert(i);
            }
        } else if let Some((l, id)) = split_list_key(key) {
            let vals = distinct(&puts);
            let mut out = vec![];
            for (i, (oid, v)) in vals.into_iter().enumerate() {
                if i == 0 {
                    out.push(with_id(v, id, None));
                    continue;
                }
                let sid = sibling_id(key, &oid);
                // already settled into an item of its own (by a device that saw this one)
                if real.contains(list_key(l, sid).as_str()) {
                    continue;
                }
                shown.siblings += 1;
                out.push(with_id(v, sid, (l == "blocks").then_some(SIBLING_DROP)));
            }
            groups.entry(l).or_default().push((usize::MAX, st.born.get(key).cloned(), id, out));
        }
    }
    if st.keys.is_empty() {
        return shown;
    }
    for l in LISTS {
        let mut gs = groups.remove(l).unwrap_or_default();
        if let Some(o) = orders.get(l) {
            for g in &mut gs {
                g.0 = o.get(&g.2).copied().unwrap_or(usize::MAX);
            }
        }
        gs.sort_by(|a, b| (a.0, &a.1, a.2).cmp(&(b.0, &b.1, b.2)));
        obj.insert(l.to_string(), Value::Array(gs.into_iter().flat_map(|g| g.3).collect()));
    }
    if !field_copies.is_empty() {
        let deck = obj.get("kind").and_then(|k| serde_json::from_value::<PageKind>(k.clone()).ok()) == Some(PageKind::Deck);
        let mut y = lowest(&obj);
        if deck {
            // a deck page shows only its cards: the copy is a card at the end of the deck, with an
            // empty back so it isn't studied until someone gives it one
            if let Some(Value::Array(cards)) = obj.get_mut("cards") {
                for (sid, text) in field_copies {
                    cards.push(canon(&DeckCard { id: sid, front: text, back: String::new(), img: None, clip: None, src: None }));
                }
            }
        } else if let Some(Value::Array(blocks)) = obj.get_mut("blocks") {
            for (sid, text) in field_copies {
                y += SIBLING_DROP;
                let b = Block { id: sid, pos: [FIELD_COPY_X, y], width: FIELD_COPY_WIDTH, tag: Tag::None, kind: Kind::Text { text, heading: 1 }, t: 0.0 };
                blocks.push(canon(&b));
            }
        }
    }
    obj.insert("id".into(), note.into());
    shown.page = Some(Value::Object(obj));
    shown
}

/// The greatest y any block or stroke of the page (as JSON) starts at (0: none).
fn lowest(page: &Map<String, Value>) -> f32 {
    let items = |l: &str| page.get(l).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut y = 0.0f64;
    for b in items("blocks") {
        y = y.max(b.get("pos").and_then(|p| p.get(1)).and_then(Value::as_f64).unwrap_or(0.0));
    }
    for s in items("strokes") {
        for p in s.get("points").and_then(Value::as_array).into_iter().flatten() {
            y = y.max(p.get(1).and_then(Value::as_f64).unwrap_or(0.0));
        }
    }
    y as f32
}

fn with_id(mut v: Value, id: u64, drop_y: Option<f32>) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.insert("id".into(), id.into());
        if let Some(dy) = drop_y {
            if let Some(y) = o.get_mut("pos").and_then(|p| p.get_mut(1)) {
                let moved = y.as_f64().unwrap_or(0.0) as f32 + dy;
                *y = serde_json::to_value(moved).unwrap_or(Value::Null);
            }
        }
    }
    v
}

/// The page a state shows, as a `Page` (None: no ops, or they don't make a page).
pub fn page_of(st: &State, note: u64) -> Option<Page> {
    materialize(st, note).page.and_then(|v| serde_json::from_value(v).ok())
}

/// A page's fields (all but `id` and the lists), and its lists' items by id, in order.
type Parts = (BTreeMap<String, Value>, BTreeMap<&'static str, Vec<(u64, Value)>>);

/// `page` taken apart.
fn decompose(page: &Page) -> Parts {
    let Value::Object(mut obj) = canon(page) else { return Default::default() };
    obj.remove("id");
    let mut lists = BTreeMap::new();
    for l in LISTS {
        let items = match obj.remove(l) {
            Some(Value::Array(a)) => a.into_iter().filter_map(|v| Some((v.get("id")?.as_u64()?, v))).collect(),
            _ => vec![],
        };
        lists.insert(l, items);
    }
    (obj.into_iter().collect(), lists)
}

/// The ops that turn what `log` shows into `target` (None: the page was deleted), from `device`.
/// Afterwards the log shows exactly `target` (tested).
pub fn record(log: &NoteLog, note: u64, target: Option<&Page>, device: &str, clock: &mut Clock, now_ms: u64) -> Vec<Op> {
    let st = log.state(None);
    let mut ops: Vec<Op> = vec![];
    let mut mk = |ops: &mut Vec<Op>, op_type: OpType, key: String, payload: Value, prev: Vec<OpId>| {
        ops.push(Op { device_id: device.to_string(), hlc: clock.tick(now_ms), op_type, key, payload, prev });
    };
    let Some(page) = target else {
        if st.alive() {
            mk(&mut ops, OpType::Remove, PAGE_KEY.into(), Value::Null, st.heads(PAGE_KEY));
        }
        return ops;
    };
    if !st.alive() {
        mk(&mut ops, OpType::Put, PAGE_KEY.into(), Value::Null, st.heads(PAGE_KEY));
    }
    let (fields, lists) = decompose(page);
    let mut names: BTreeSet<String> = fields.keys().cloned().collect();
    names.extend(st.keys.keys().filter_map(|k| k.strip_prefix("f/").map(String::from)));
    for n in names {
        let key = format!("f/{n}");
        let puts = st.puts(&key);
        let won = puts.first().map(|o| o.payload.clone());
        // a text field two devices changed at once: settle it (its copy is a block of the target now)
        let settle = TEXT_FIELDS.contains(&n.as_str()) && distinct(&puts).len() > 1;
        match (fields.get(&n), won) {
            (Some(t), Some(w)) if *t == w && !settle => {}
            (Some(t), _) => mk(&mut ops, OpType::Put, key.clone(), t.clone(), st.heads(&key)),
            (None, Some(_)) => mk(&mut ops, OpType::Remove, key.clone(), Value::Null, st.heads(&key)),
            (None, None) => {}
        }
    }
    for l in LISTS {
        let target_items: BTreeMap<u64, &Value> = lists.get(l).map(|v| v.iter().map(|(id, x)| (*id, x)).collect()).unwrap_or_default();
        let mut handled: BTreeSet<u64> = BTreeSet::new();
        let prefix = format!("{l}/");
        let keys: Vec<(String, u64)> = st.keys.keys().filter(|k| k.starts_with(&prefix)).filter_map(|k| Some((k.clone(), split_list_key(k)?.1))).collect();
        for (key, id) in keys {
            let puts = st.puts(&key);
            if puts.is_empty() {
                continue;
            }
            let vals = distinct(&puts);
            handled.insert(id);
            if vals.len() > 1 {
                // settle the value that won and the copies into ordinary items
                match target_items.get(&id) {
                    Some(t) => mk(&mut ops, OpType::Put, key.clone(), (*t).clone(), st.heads(&key)),
                    None => mk(&mut ops, OpType::Remove, key.clone(), Value::Null, st.heads(&key)),
                }
                for (oid, _) in &vals[1..] {
                    let sid = sibling_id(&key, oid);
                    let skey = list_key(l, sid);
                    if !handled.insert(sid) || !st.puts(&skey).is_empty() {
                        continue;
                    }
                    if let Some(t) = target_items.get(&sid) {
                        mk(&mut ops, OpType::Put, skey.clone(), (*t).clone(), st.heads(&skey));
                    }
                }
                continue;
            }
            match target_items.get(&id) {
                Some(t) if **t == vals[0].1 => {}
                Some(t) => mk(&mut ops, OpType::Put, key.clone(), (*t).clone(), st.heads(&key)),
                None => mk(&mut ops, OpType::Remove, key.clone(), Value::Null, st.heads(&key)),
            }
        }
        for (id, t) in &target_items {
            if !handled.contains(id) {
                let key = list_key(l, *id);
                mk(&mut ops, OpType::Put, key.clone(), (*t).clone(), st.heads(&key));
            }
        }
    }
    // the order of each list, where adding the items didn't already give it
    let mut after = log.clone();
    for op in &ops {
        after.insert(op.clone());
    }
    let shown = materialize(&after.state(None), note).page.unwrap_or(Value::Null);
    for l in LISTS {
        let got: Vec<u64> = shown.get(l).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.get("id")?.as_u64()).collect()).unwrap_or_default();
        let want: Vec<u64> = lists.get(l).map(|v| v.iter().map(|(id, _)| *id).collect()).unwrap_or_default();
        if got != want {
            let key = format!("o/{l}");
            mk(&mut ops, OpType::Put, key.clone(), want.into(), st.heads(&key));
        }
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{block, Kind};

    fn text(p: &mut Page, s: &str) -> u64 {
        let b = block(0.0, 0.0, 200.0, Kind::Text { text: s.into(), heading: 0 });
        let id = b.id;
        p.blocks.push(b);
        id
    }

    fn shown(l: &NoteLog, note: u64) -> Option<Page> {
        page_of(&l.state(None), note)
    }

    #[test]
    fn recording_a_page_and_reading_it_back_gives_the_same_page() {
        let mut p = Page::new("Lecture 1");
        p.id = 7;
        text(&mut p, "hello");
        text(&mut p, "world");
        let mut log = NoteLog::default();
        let mut c = Clock::default();
        for op in record(&log, 7, Some(&p), "aa", &mut c, 1000) {
            log.insert(op);
        }
        assert_eq!(canon(&shown(&log, 7).unwrap()), canon(&p));
        // nothing changed: nothing recorded
        assert!(record(&log, 7, Some(&p), "aa", &mut c, 2000).is_empty());
        // reorder: one order op
        p.blocks.reverse();
        let ops = record(&log, 7, Some(&p), "aa", &mut c, 3000);
        assert_eq!(ops.len(), 1, "{ops:?}");
        for op in ops {
            log.insert(op);
        }
        assert_eq!(canon(&shown(&log, 7).unwrap()), canon(&p));
    }

    #[test]
    fn two_devices_writing_the_same_paragraph_offline_both_keep_their_text() {
        let mut p = Page::new("Notes");
        p.id = 1;
        let b = text(&mut p, "base");
        let mut log = NoteLog::default();
        let mut ca = Clock::default();
        for op in record(&log, 1, Some(&p), "aa", &mut ca, 10) {
            log.insert(op);
        }
        let (mut a, mut bl) = (log.clone(), log.clone());
        let mut pa = p.clone();
        let mut pb = p.clone();
        if let Kind::Text { text, .. } = &mut pa.blocks[0].kind {
            text.push_str(" from A");
        }
        if let Kind::Text { text, .. } = &mut pb.blocks[0].kind {
            text.push_str(" from B");
        }
        let mut cb = Clock::default();
        for op in record(&a.clone(), 1, Some(&pa), "aa", &mut ca, 20) {
            a.insert(op);
        }
        for op in record(&bl.clone(), 1, Some(&pb), "bb", &mut cb, 20) {
            bl.insert(op);
        }
        let mut ab = a.clone();
        ab.merge(&bl);
        let mut ba = bl.clone();
        ba.merge(&a);
        let (x, y) = (shown(&ab, 1).unwrap(), shown(&ba, 1).unwrap());
        assert_eq!(canon(&x), canon(&y));
        let all = x.plain_text();
        assert!(all.contains("base from A") && all.contains("base from B"), "{all}");
        assert_eq!(x.blocks.len(), 2);
        assert!(x.blocks.iter().any(|z| z.id == b));
        // settling: recording the merged page turns the copy into an ordinary block, and stays put
        let mut settled = ab.clone();
        for op in record(&ab, 1, Some(&x), "aa", &mut ca, 30) {
            settled.insert(op);
        }
        assert_eq!(materialize(&settled.state(None), 1).siblings, 0);
        assert_eq!(canon(&shown(&settled, 1).unwrap()), canon(&x));
        assert!(record(&settled, 1, Some(&x), "aa", &mut ca, 40).is_empty());
    }

    #[test]
    fn two_devices_renaming_the_same_page_offline_both_keep_their_title() {
        let mut p = Page::new("page 101");
        p.id = 4;
        text(&mut p, "base");
        let mut log = NoteLog::default();
        let mut ca = Clock::default();
        for op in record(&log, 4, Some(&p), "aa", &mut ca, 10) {
            log.insert(op);
        }
        let (mut a, mut bl) = (log.clone(), log.clone());
        let mut pa = p.clone();
        pa.title.push_str(" WORD-FROM-A");
        let mut pb = p.clone();
        pb.title.push_str(" WORD-FROM-B");
        let mut cb = Clock::default();
        for op in record(&a.clone(), 4, Some(&pa), "aa", &mut ca, 20) {
            a.insert(op);
        }
        for op in record(&bl.clone(), 4, Some(&pb), "bb", &mut cb, 20) {
            bl.insert(op);
        }
        let mut ab = a.clone();
        ab.merge(&bl);
        let mut ba = bl.clone();
        ba.merge(&a);
        let (x, y) = (shown(&ab, 4).unwrap(), shown(&ba, 4).unwrap());
        assert_eq!(canon(&x), canon(&y));
        // the greatest (hlc, device) is the title; the other title is a heading below everything
        assert_eq!(x.title, "page 101 WORD-FROM-B");
        let copy = x.blocks.last().unwrap();
        assert!(matches!(&copy.kind, Kind::Text { text, heading: 1 } if text == "page 101 WORD-FROM-A"), "{:?}", x.plain_text());
        assert!(copy.pos[1] > x.blocks[0].pos[1]);
        assert_eq!(x.blocks.len(), 2);
        assert_eq!(materialize(&ab.state(None), 4).siblings, 1);
        // settling: recording the merged page turns the copy into an ordinary block, and stays put
        let mut settled = ab.clone();
        for op in record(&ab, 4, Some(&x), "aa", &mut ca, 30) {
            settled.insert(op);
        }
        assert_eq!(materialize(&settled.state(None), 4).siblings, 0);
        assert_eq!(canon(&shown(&settled, 4).unwrap()), canon(&x));
        assert!(record(&settled, 4, Some(&x), "aa", &mut ca, 40).is_empty());
        // B, which hasn't seen the settling yet, settles too: both agree, the copy isn't doubled
        let mut other = ba.clone();
        for op in record(&ba, 4, Some(&y), "bb", &mut cb, 31) {
            other.insert(op);
        }
        other.merge(&settled);
        settled.merge(&other);
        let (s1, s2) = (shown(&settled, 4).unwrap(), shown(&other, 4).unwrap());
        assert_eq!(canon(&s1), canon(&s2));
        assert_eq!(s1.title, "page 101 WORD-FROM-B");
        assert_eq!(s1.blocks.iter().filter(|b| matches!(&b.kind, Kind::Text { text, .. } if text == "page 101 WORD-FROM-A")).count(), 1);
        assert_eq!(materialize(&settled.state(None), 4).siblings, 0);
    }

    #[test]
    fn a_delete_only_wins_over_what_it_saw() {
        let mut p = Page::new("P");
        p.id = 2;
        text(&mut p, "keep me");
        let mut log = NoteLog::default();
        let mut c = Clock::default();
        for op in record(&log, 2, Some(&p), "aa", &mut c, 1) {
            log.insert(op);
        }
        let (mut a, mut b) = (log.clone(), log.clone());
        let mut pa = p.clone();
        pa.blocks.clear();
        for op in record(&a.clone(), 2, Some(&pa), "aa", &mut c, 5) {
            a.insert(op);
        }
        let mut pb = p.clone();
        if let Kind::Text { text, .. } = &mut pb.blocks[0].kind {
            text.push_str(" and this");
        }
        let mut cb = Clock::default();
        for op in record(&b.clone(), 2, Some(&pb), "bb", &mut cb, 6) {
            b.insert(op);
        }
        a.merge(&b);
        assert!(shown(&a, 2).unwrap().plain_text().contains("keep me and this"));
    }

    #[test]
    fn the_clock_never_goes_back_and_moves_past_what_it_saw() {
        let mut c = Clock::default();
        let a = c.tick(100);
        let b = c.tick(50);
        assert!(b > a);
        c.observe(Hlc(500, 3));
        assert!(c.tick(200) > Hlc(500, 3));
        let mut d = Clock::new(Hlc(9, u32::MAX));
        assert_eq!(d.tick(1), Hlc(10, 0));
    }

    #[test]
    fn the_log_reads_back_from_json() {
        let mut p = Page::new("J");
        p.id = 3;
        text(&mut p, "x");
        let mut log = NoteLog::default();
        let mut c = Clock::default();
        for op in record(&log, 3, Some(&p), "aa", &mut c, 1) {
            log.insert(op);
        }
        log.acks.insert("aa".into(), log.seen());
        let s = log.compact(&log.acked_frontier(), "aa", c.tick(2)).unwrap();
        log.snaps.insert(s.id(), s);
        let json = serde_json::to_string(&log).unwrap();
        assert!(json.contains("\"deviceId\":\"aa\"") && json.contains("\"opType\":\"put\""), "{json}");
        let back: NoteLog = serde_json::from_str(&json).unwrap();
        assert_eq!(back, log);
    }
}
