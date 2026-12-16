//! Property tests for the per-page op log (oplog.rs), over random edits on three devices that are
//! offline from each other, exchange their device files in random orders and compact at random:
//!
//! - convergence: once every device has read every other device's file, all show the same page;
//! - commutativity: merging knowledge in any order shows the same page;
//! - idempotence: merging something with itself, or reading the same file again, changes nothing;
//! - zero data loss: every word anyone wrote is still on the page at the end (edits only add a
//!   unique marker `#m<n>#`; a device only deletes a paragraph without markers in its own view,
//!   so a paragraph another device wrote in meanwhile must come back; edits to the title add a
//!   marker too, so a title two devices changed at once must keep both);
//! - compaction never changes what the page shows, before or after the raw ops are dropped;
//! - point-in-time restore gives back exactly the page as it was at each moment.
use super::merge::canon;
use super::oplog::*;
use crate::model::*;
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

const NOTE: u64 = 1;
const DEVICES: [&str; 3] = ["aa01", "bb02", "cc03"];

fn text_block(id: u64, text: &str) -> Block {
    Block { id, pos: [10.0, id as f32 % 300.0], width: 300.0, tag: Default::default(), kind: Kind::Text { text: text.into(), heading: 0 }, t: 0.0 }
}

fn stroke(id: u64) -> Stroke {
    Stroke {
        id,
        points: vec![[1.0, 2.0, 0.5], [3.5, 4.25, 0.75]],
        color: [0, 0, 0, 255],
        width: 2.0,
        highlighter: false,
        pen: Default::default(),
        t: 0.0,
        audio: None,
    }
}

fn base_page() -> Page {
    Page {
        id: NOTE,
        created: 0,
        blocks: vec![text_block(10, "base"), text_block(11, "base"), text_block(12, "base")],
        strokes: vec![stroke(50)],
        ..Page::new("Lecture")
    }
}

/// The title and every paragraph: where each word anyone wrote must be at the end.
fn words(p: &Page) -> String {
    format!("{}\n{}", p.title, texts(p))
}

fn texts(p: &Page) -> String {
    p.blocks
        .iter()
        .filter_map(|b| match &b.kind {
            Kind::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Clone, Debug)]
enum Act {
    Append { dev: usize, b: usize },
    Add { dev: usize },
    Delete { dev: usize, b: usize },
    Stroke { dev: usize },
    Reorder { dev: usize },
    Retitle { dev: usize },
    Sync { dev: usize },
    Compact { dev: usize, trim: bool },
}

fn act() -> impl Strategy<Value = Act> {
    let d = 0..DEVICES.len();
    prop_oneof![
        4 => (d.clone(), 0..8usize).prop_map(|(dev, b)| Act::Append { dev, b }),
        2 => d.clone().prop_map(|dev| Act::Add { dev }),
        1 => (d.clone(), 0..8usize).prop_map(|(dev, b)| Act::Delete { dev, b }),
        1 => d.clone().prop_map(|dev| Act::Stroke { dev }),
        1 => d.clone().prop_map(|dev| Act::Reorder { dev }),
        1 => d.clone().prop_map(|dev| Act::Retitle { dev }),
        3 => d.clone().prop_map(|dev| Act::Sync { dev }),
        1 => (d, any::<bool>()).prop_map(|(dev, trim)| Act::Compact { dev, trim }),
    ]
}

struct Device {
    name: &'static str,
    log: NoteLog,
    page: Page,
    clock: Clock,
    next_id: u64,
}

struct World {
    devices: Vec<Device>,
    /// The shared copy: one file per device (what `file_for` gives).
    files: BTreeMap<&'static str, NoteLog>,
    now: u64,
    marker: u64,
    written: BTreeSet<String>,
}

impl World {
    fn new() -> Self {
        // the page as it was synced before 0.9: the first device records it, the others read that
        let mut first = Device { name: DEVICES[0], log: NoteLog::default(), page: base_page(), clock: Clock::default(), next_id: 1_000 };
        let ops = record(&first.log, NOTE, Some(&first.page), first.name, &mut first.clock, 1);
        for op in ops {
            first.log.insert(op);
        }
        let mut devices = vec![first];
        for (i, name) in DEVICES.iter().enumerate().skip(1) {
            let log = devices[0].log.clone();
            devices.push(Device { name, log, page: base_page(), clock: Clock::new(Hlc(1, 0)), next_id: 1_000 * (i as u64 + 1) * 1_000 });
        }
        World { devices, files: BTreeMap::new(), now: 10, marker: 0, written: BTreeSet::new() }
    }

    fn tick(&mut self) -> u64 {
        self.now += 7;
        self.now
    }

    /// Record the device's page (after an edit) into its log.
    fn commit(&mut self, dev: usize) {
        let now = self.tick();
        let d = &mut self.devices[dev];
        let ops = record(&d.log, NOTE, Some(&d.page), d.name, &mut d.clock, now);
        for op in ops {
            d.log.insert(op);
        }
        let back = page_of(&d.log.state(None), NOTE).expect("the log shows a page");
        assert_eq!(canon(&back), canon(&d.page), "recording must reproduce the page exactly");
    }

    fn publish(&mut self, dev: usize) {
        let d = &mut self.devices[dev];
        let seen = d.log.seen();
        d.log.acks.insert(d.name.to_string(), seen);
        self.files.insert(d.name, d.log.file_for(d.name));
    }

    fn sync(&mut self, dev: usize) {
        self.publish(dev);
        let files: Vec<NoteLog> = self.files.values().cloned().collect();
        let d = &mut self.devices[dev];
        for f in &files {
            d.log.ingest(f);
            d.clock.observe(f.max_hlc());
        }
        d.page = page_of(&d.log.state(None), NOTE).expect("a page after syncing");
    }

    fn apply(&mut self, a: &Act) {
        match *a {
            Act::Append { dev, b } => {
                let n = self.devices[dev].page.blocks.len();
                if n == 0 {
                    return;
                }
                self.marker += 1;
                let m = format!("#m{}#", self.marker);
                if let Kind::Text { text, .. } = &mut self.devices[dev].page.blocks[b % n].kind {
                    text.push_str(&m);
                    self.written.insert(m);
                }
                self.commit(dev);
            }
            Act::Add { dev } => {
                self.marker += 1;
                let m = format!("#m{}#", self.marker);
                let d = &mut self.devices[dev];
                d.next_id += 1;
                d.page.blocks.push(text_block(d.next_id, &m));
                self.written.insert(m);
                self.commit(dev);
            }
            Act::Delete { dev, b } => {
                let p = &mut self.devices[dev].page;
                if p.blocks.is_empty() {
                    return;
                }
                let i = b % p.blocks.len();
                if texts(&Page { blocks: vec![p.blocks[i].clone()], ..Page::new("") }).contains("#m") {
                    return;
                }
                p.blocks.remove(i);
                self.commit(dev);
            }
            Act::Stroke { dev } => {
                let d = &mut self.devices[dev];
                d.next_id += 1;
                let s = stroke(d.next_id);
                d.page.strokes.push(s);
                self.commit(dev);
            }
            Act::Reorder { dev } => {
                self.devices[dev].page.blocks.reverse();
                self.commit(dev);
            }
            Act::Retitle { dev } => {
                // a title is words a person typed: two devices renaming the page both keep theirs
                self.marker += 1;
                let m = format!("#m{}#", self.marker);
                self.devices[dev].page.title.push_str(&m);
                self.written.insert(m);
                self.commit(dev);
            }
            Act::Sync { dev } => self.sync(dev),
            Act::Compact { dev, trim } => {
                let now = self.tick();
                let d = &mut self.devices[dev];
                let before = canon(&page_of(&d.log.state(None), NOTE));
                let seen = d.log.seen();
                d.log.acks.insert(d.name.to_string(), seen);
                let f = d.log.acked_frontier();
                if let Some(s) = d.log.compact(&f, d.name, d.clock.tick(now)) {
                    d.log.snaps.insert(s.id(), s);
                    d.log.normalize();
                }
                if trim {
                    d.log.trim(None);
                }
                assert_eq!(canon(&page_of(&d.log.state(None), NOTE)), before, "compaction changed the page");
            }
        }
    }

    fn settle(&mut self) {
        for _ in 0..2 {
            for dev in 0..self.devices.len() {
                self.sync(dev);
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    #[test]
    fn offline_devices_converge_without_losing_a_word(acts in prop::collection::vec(act(), 1..48)) {
        let mut w = World::new();
        for a in &acts {
            w.apply(a);
        }
        w.settle();
        // convergence
        let first = canon(&w.devices[0].page);
        for d in &w.devices[1..] {
            prop_assert_eq!(&canon(&d.page), &first, "device {} differs", d.name);
        }
        // zero data loss
        let all = words(&w.devices[0].page);
        for m in &w.written {
            prop_assert!(all.contains(m.as_str()), "{} was lost: {}", m, all);
        }
        // settling the copies is stable: one round of records, then nothing more to record
        for dev in 0..w.devices.len() {
            w.commit(dev);
        }
        w.settle();
        for dev in 0..w.devices.len() {
            let d = &mut w.devices[dev];
            prop_assert_eq!(materialize(&d.log.state(None), NOTE).siblings, 0);
            let more = record(&d.log, NOTE, Some(&d.page), d.name, &mut d.clock.clone(), 1);
            prop_assert!(more.is_empty(), "{} still records {:?}", d.name, more);
        }
        let again = words(&w.devices[0].page);
        for m in &w.written {
            prop_assert!(again.contains(m.as_str()), "{} was lost while settling", m);
        }
        let first = canon(&w.devices[0].page);
        for d in &w.devices[1..] {
            prop_assert_eq!(&canon(&d.page), &first);
        }
    }

    #[test]
    fn merging_commutes_and_is_idempotent(acts in prop::collection::vec(act(), 1..40), order in Just((0..DEVICES.len()).collect::<Vec<usize>>()).prop_shuffle()) {
        let mut w = World::new();
        for a in &acts {
            w.apply(a);
        }
        let logs: Vec<NoteLog> = w.devices.iter().map(|d| d.log.clone()).collect();
        // a ∪ b shows what b ∪ a shows, for every pair
        for i in 0..logs.len() {
            for j in 0..logs.len() {
                let mut ab = logs[i].clone();
                ab.merge(&logs[j]);
                let mut ba = logs[j].clone();
                ba.merge(&logs[i]);
                prop_assert_eq!(canon(&page_of(&ab.state(None), NOTE)), canon(&page_of(&ba.state(None), NOTE)));
                prop_assert_eq!(&ab.ops, &ba.ops);
            }
        }
        // any order of all of them
        let mut fwd = NoteLog::default();
        for l in &logs {
            fwd.merge(l);
        }
        let mut shuffled = NoteLog::default();
        for &i in &order {
            shuffled.merge(&logs[i]);
        }
        prop_assert_eq!(canon(&page_of(&fwd.state(None), NOTE)), canon(&page_of(&shuffled.state(None), NOTE)));
        // idempotence
        let mut twice = fwd.clone();
        twice.merge(&fwd);
        for l in &logs {
            twice.ingest(l);
        }
        prop_assert_eq!(&twice.ops, &fwd.ops);
        prop_assert_eq!(&twice.snaps, &fwd.snaps);
        prop_assert_eq!(canon(&page_of(&twice.state(None), NOTE)), canon(&page_of(&fwd.state(None), NOTE)));
    }

    #[test]
    fn compaction_at_any_complete_frontier_changes_nothing(acts in prop::collection::vec(act(), 1..40), cut in prop::collection::vec(0u64..400, 3)) {
        let mut w = World::new();
        for a in &acts {
            w.apply(a);
        }
        let mut all = NoteLog::default();
        for d in &w.devices {
            all.merge(&d.log);
        }
        let want = canon(&page_of(&all.state(None), NOTE));
        // a frontier at or below what the union holds, cut at random per device
        let f: Vv = all.seen().into_iter().zip(cut.iter().cycle()).map(|((d, h), c)| (d, Hlc(h.0.min(*c), if h.0 <= *c { h.1 } else { u32::MAX }))).collect();
        if let Some(s) = all.compact(&f, "zz99", Hlc(u64::MAX / 2, 0)) {
            let mut c = all.clone();
            c.snaps.insert(s.id(), s);
            c.normalize();
            prop_assert_eq!(&canon(&page_of(&c.state(None), NOTE)), &want);
            c.trim(None);
            prop_assert_eq!(&canon(&page_of(&c.state(None), NOTE)), &want);
            // and once more on top (a second snapshot over the first)
            let f2 = c.seen();
            if let Some(s2) = c.compact(&f2, "zz99", Hlc(u64::MAX / 2, 1)) {
                c.snaps.insert(s2.id(), s2);
                c.normalize();
                c.trim(None);
                prop_assert_eq!(&canon(&page_of(&c.state(None), NOTE)), &want);
                prop_assert!(c.ops.is_empty());
            }
        }
    }

    #[test]
    fn point_in_time_restore_gives_back_each_moment(acts in prop::collection::vec(act(), 1..40)) {
        // one device's own timeline, with its own compactions
        let mut w = World::new();
        let mut moments: Vec<(u64, serde_json::Value)> = vec![(1, canon(&base_page()))];
        for a in &acts {
            let a = match a.clone() {
                Act::Append { b, .. } => Act::Append { dev: 0, b },
                Act::Add { .. } => Act::Add { dev: 0 },
                Act::Delete { b, .. } => Act::Delete { dev: 0, b },
                Act::Stroke { .. } => Act::Stroke { dev: 0 },
                Act::Reorder { .. } => Act::Reorder { dev: 0 },
                Act::Retitle { .. } => Act::Retitle { dev: 0 },
                Act::Sync { .. } => Act::Sync { dev: 0 },
                Act::Compact { trim, .. } => Act::Compact { dev: 0, trim },
            };
            w.apply(&a);
            moments.push((w.devices[0].clock.last().0, canon(&w.devices[0].page)));
        }
        let log = &w.devices[0].log;
        for (t, page) in &moments {
            if *t < log.history_from_ms {
                continue;
            }
            let back = page_of(&log.state(Some(*t)), NOTE);
            prop_assert_eq!(&canon(&back), page, "restore at {} differs", t);
        }
    }
}
