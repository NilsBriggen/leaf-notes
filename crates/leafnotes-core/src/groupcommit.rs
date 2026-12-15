//! Group commit: many small saves, one disk flush.
//!
//! A [`wal::commit`] costs at least one `fsync` of the journal and one per file written, and that
//! is what a save is made of. When several parts of the app save at nearly the same moment (the
//! page the pen is writing on, an attachment, a sync that pulled a page, the transcript landing)
//! each paying its own flush is wasted: [`GroupCommit`] collects the submissions of a short
//! window (about 8 ms, [`DEFAULT_WINDOW`]) and writes them as **one** journal transaction.
//!
//! How it works, with no thread of its own: the first caller to arrive becomes the *leader*. It
//! sleeps for the window (or until [`MAX_BATCH`] submissions have gathered), then takes everything
//! that arrived, merges it and commits it. The callers who arrived meanwhile are *followers*: they
//! wait for the leader's result. Everyone's call returns only when the batch is on the disk, so the
//! durability promise of [`wal::commit`] is unchanged: when `commit` returns, a crash cannot lose it.
//!
//! **Merging.** Changes to the same file are collapsed to the last one submitted (each change is a
//! whole file, so the earlier ones would be overwritten anyway); the batch keeps the order in which
//! the surviving changes were submitted. A put followed by a delete of the same file is a delete.
//! A batch is one transaction: all of it or none of it after a crash, like any other.
//!
//! **Errors.** A submission the journal would refuse (a path it may not touch, a change that is too
//! big) is refused before it joins a batch, so it can't spoil anyone else's save. If the disk
//! itself fails, every caller of that batch gets the error and nothing of it is believed saved.
use crate::error::WalError;
use crate::wal::{self, Op};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long the leader waits for company.
pub const DEFAULT_WINDOW: Duration = Duration::from_millis(8);
/// A batch of this many submissions is written at once, without waiting out the window.
pub const MAX_BATCH: usize = 64;

/// What the committer has done so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GroupStats {
    /// Journal transactions written (each is one flush of the journal).
    pub batches: u64,
    /// Calls to [`GroupCommit::commit`] that were written.
    pub submissions: u64,
    /// Changes submitted, before merging.
    pub ops_in: u64,
    /// Changes written, after merging.
    pub ops_out: u64,
    /// The largest number of submissions one batch held.
    pub largest_batch: u64,
}

/// The result of one batch, shared by everyone in it.
struct Outcome {
    result: Mutex<Option<Result<(), String>>>,
    done: Condvar,
}

impl Outcome {
    fn new() -> Arc<Self> {
        Arc::new(Outcome { result: Mutex::new(None), done: Condvar::new() })
    }

    fn finish(&self, r: Result<(), String>) {
        *self.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        self.done.notify_all();
    }

    fn wait(&self) -> Result<(), String> {
        let mut g = self.result.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(r) = g.clone() {
                return r;
            }
            g = self.done.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }
}

struct State {
    /// What has arrived since the last batch was taken, in arrival order.
    queue: Vec<Vec<Op>>,
    /// Who will hear about the batch being gathered now.
    outcome: Arc<Outcome>,
    /// Someone is already waiting out the window.
    leader: bool,
}

/// A committer for one notes folder. Share it (`Arc`) between everything that saves there.
pub struct GroupCommit {
    dir: PathBuf,
    window: Duration,
    state: Mutex<State>,
    /// Wakes the leader early when the batch is full.
    full: Condvar,
    batches: AtomicU64,
    submissions: AtomicU64,
    ops_in: AtomicU64,
    ops_out: AtomicU64,
    largest: AtomicU64,
}

/// Collapse changes to the same file to the last one, keeping the surviving changes in the order
/// they were submitted. A put followed by a delete (or the reverse) of one file leaves the later.
pub fn coalesce(batches: Vec<Vec<Op>>) -> Vec<Op> {
    let all: Vec<Op> = batches.into_iter().flatten().collect();
    let mut last: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (i, op) in all.iter().enumerate() {
        let path = match op {
            Op::Put { path, .. } | Op::Delete { path } => path.clone(),
        };
        last.insert(path, i);
    }
    all.into_iter()
        .enumerate()
        .filter(|(i, op)| {
            let path = match op {
                Op::Put { path, .. } | Op::Delete { path } => path,
            };
            last.get(path) == Some(i)
        })
        .map(|(_, op)| op)
        .collect()
}

impl GroupCommit {
    /// A committer for `dir` that gathers for [`DEFAULT_WINDOW`].
    pub fn new(dir: &Path) -> Self {
        Self::with_window(dir, DEFAULT_WINDOW)
    }

    pub fn with_window(dir: &Path, window: Duration) -> Self {
        GroupCommit {
            dir: dir.to_path_buf(),
            window,
            state: Mutex::new(State { queue: vec![], outcome: Outcome::new(), leader: false }),
            full: Condvar::new(),
            batches: AtomicU64::new(0),
            submissions: AtomicU64::new(0),
            ops_in: AtomicU64::new(0),
            ops_out: AtomicU64::new(0),
            largest: AtomicU64::new(0),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn window(&self) -> Duration {
        self.window
    }

    pub fn stats(&self) -> GroupStats {
        GroupStats {
            batches: self.batches.load(Ordering::Relaxed),
            submissions: self.submissions.load(Ordering::Relaxed),
            ops_in: self.ops_in.load(Ordering::Relaxed),
            ops_out: self.ops_out.load(Ordering::Relaxed),
            largest_batch: self.largest.load(Ordering::Relaxed),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Make `ops` durable, together with whatever else is submitted within the window. Returns when
    /// the batch containing them is on the disk (journal flushed, files written, journal emptied).
    pub fn commit(&self, ops: Vec<Op>) -> Result<(), WalError> {
        if ops.is_empty() {
            return Ok(());
        }
        wal::validate(&ops)?;
        let (outcome, lead) = {
            let mut s = self.lock();
            s.queue.push(ops);
            let lead = !s.leader;
            s.leader = true;
            if s.queue.len() >= MAX_BATCH {
                self.full.notify_all();
            }
            (s.outcome.clone(), lead)
        };
        if !lead {
            return outcome.wait().map_err(|e| WalError::Io(std::io::Error::other(e)));
        }
        // the leader: wait for company, take the batch, write it
        let batch = {
            let deadline = Instant::now() + self.window;
            let mut s = self.lock();
            while s.queue.len() < MAX_BATCH {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                s = self.full.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
            }
            // from here on new arrivals start the next batch, with a leader of their own
            s.leader = false;
            s.outcome = Outcome::new();
            std::mem::take(&mut s.queue)
        };
        let submissions = batch.len() as u64;
        let ops_in: u64 = batch.iter().map(|b| b.len() as u64).sum();
        let merged = coalesce(batch);
        let ops_out = merged.len() as u64;
        let r = wal::commit(&self.dir, &merged);
        if r.is_ok() {
            self.batches.fetch_add(1, Ordering::Relaxed);
            self.submissions.fetch_add(submissions, Ordering::Relaxed);
            self.ops_in.fetch_add(ops_in, Ordering::Relaxed);
            self.ops_out.fetch_add(ops_out, Ordering::Relaxed);
            self.largest.fetch_max(submissions, Ordering::Relaxed);
        }
        outcome.finish(r.as_ref().map(|_| ()).map_err(|e| e.to_string()));
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("ln-group-{}", crate::model::new_id()));
        std::fs::create_dir_all(d.join("pages")).unwrap();
        d
    }

    fn page(n: u64) -> String {
        format!("pages/{n}.json")
    }

    fn read(d: &Path, rel: &str) -> Option<Vec<u8>> {
        std::fs::read(d.join(rel)).ok()
    }

    #[test]
    fn coalescing_keeps_the_last_change_to_a_file_in_submission_order() {
        let merged = coalesce(vec![
            vec![Op::put(page(1), vec![1]), Op::put(page(2), vec![1])],
            vec![Op::put(page(1), vec![2])],
            vec![Op::delete(page(2)), Op::put(page(3), vec![3])],
        ]);
        assert_eq!(merged, vec![Op::put(page(1), vec![2]), Op::delete(page(2)), Op::put(page(3), vec![3])]);
        assert_eq!(coalesce(vec![vec![Op::delete(page(1))], vec![Op::put(page(1), vec![9])]]), vec![Op::put(page(1), vec![9])]);
        assert!(coalesce(vec![]).is_empty());
    }

    #[test]
    fn a_lone_save_waits_about_one_window_and_is_on_disk_when_it_returns() {
        let d = tmp();
        let g = GroupCommit::with_window(&d, Duration::from_millis(30));
        let t = Instant::now();
        g.commit(vec![Op::put(page(1), b"hello".to_vec())]).unwrap();
        assert!(t.elapsed() >= Duration::from_millis(30), "the leader waited for company");
        assert_eq!(read(&d, &page(1)).unwrap(), b"hello", "durable before commit returned");
        assert_eq!(g.stats(), GroupStats { batches: 1, submissions: 1, ops_in: 1, ops_out: 1, largest_batch: 1 });
        // the journal was emptied again (a checkpoint)
        assert_eq!(std::fs::read(d.join(wal::JOURNAL)).unwrap(), wal::HEADER);
        // nothing to save costs nothing
        let t = Instant::now();
        g.commit(vec![]).unwrap();
        assert!(t.elapsed() < Duration::from_millis(20));
        assert_eq!(g.stats().batches, 1);
    }

    #[test]
    fn saves_at_the_same_moment_share_one_flush() {
        let d = tmp();
        let g = Arc::new(GroupCommit::with_window(&d, Duration::from_millis(400)));
        let n = 12u64;
        let go = Arc::new(Barrier::new(n as usize));
        let handles: Vec<_> = (0..n)
            .map(|i| {
                let (g, go) = (g.clone(), go.clone());
                std::thread::spawn(move || {
                    go.wait();
                    g.commit(vec![Op::put(page(i), vec![i as u8; 10])])
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap().unwrap();
        }
        for i in 0..n {
            assert_eq!(read(&d, &page(i)).unwrap(), vec![i as u8; 10], "page {i} is on disk");
        }
        let s = g.stats();
        assert_eq!(s.submissions, n);
        assert!(s.batches < n, "{n} saves took {} journal flushes", s.batches);
        assert!(s.largest_batch > 1);
        assert_eq!(s.ops_out, n);
    }

    #[test]
    fn the_same_page_saved_twice_in_a_batch_ends_as_the_later_save() {
        let d = tmp();
        let g = Arc::new(GroupCommit::with_window(&d, Duration::from_millis(300)));
        let first = {
            let g = g.clone();
            std::thread::spawn(move || g.commit(vec![Op::put(page(1), b"v1".to_vec()), Op::put(page(2), b"keep".to_vec())]))
        };
        // arrives while the leader is still waiting: a follower
        std::thread::sleep(Duration::from_millis(60));
        g.commit(vec![Op::put(page(1), b"v2".to_vec())]).unwrap();
        first.join().unwrap().unwrap();
        assert_eq!(read(&d, &page(1)).unwrap(), b"v2");
        assert_eq!(read(&d, &page(2)).unwrap(), b"keep");
        let s = g.stats();
        assert_eq!((s.batches, s.submissions, s.ops_in, s.ops_out), (1, 2, 3, 2));
    }

    #[test]
    fn a_batch_is_one_transaction_in_the_journal() {
        // what the journal holds for a batch is what recovery replays: one BEGIN..COMMIT with the merged changes
        let d = tmp();
        let merged = coalesce(vec![vec![Op::put(page(1), vec![1; 5])], vec![Op::put(page(2), vec![2; 5])], vec![Op::put(page(1), vec![3; 5])]]);
        wal::journal_only(&d, &merged).unwrap();
        let parsed = wal::parse(&std::fs::read(d.join(wal::JOURNAL)).unwrap()).unwrap();
        assert_eq!(parsed.txns.len(), 1);
        assert_eq!(parsed.txns[0].ops.len(), 2);
        // a crash right here, then a start: the whole batch comes back
        let rep = wal::recover(&d).unwrap();
        assert_eq!((rep.txns, rep.files), (1, 2));
        assert_eq!(read(&d, &page(1)).unwrap(), vec![3; 5]);
        assert_eq!(read(&d, &page(2)).unwrap(), vec![2; 5]);
    }

    #[test]
    fn a_save_the_journal_would_refuse_does_not_spoil_the_batch() {
        let d = tmp();
        let g = Arc::new(GroupCommit::with_window(&d, Duration::from_millis(100)));
        let good = {
            let g = g.clone();
            std::thread::spawn(move || g.commit(vec![Op::put(page(1), b"fine".to_vec())]))
        };
        std::thread::sleep(Duration::from_millis(20));
        let bad = g.commit(vec![Op::put("../../etc/passwd", b"x".to_vec())]);
        assert!(matches!(bad, Err(WalError::BadPath(_))), "{bad:?}");
        good.join().unwrap().unwrap();
        assert_eq!(read(&d, &page(1)).unwrap(), b"fine");
        assert_eq!(g.stats().submissions, 1, "only the good one was written");
    }

    #[test]
    fn a_disk_failure_reaches_everyone_in_the_batch() {
        // the notes folder is a file: nothing can be written there
        let d = tmp();
        let blocked = d.join("not-a-folder");
        std::fs::write(&blocked, b"x").unwrap();
        let g = Arc::new(GroupCommit::with_window(&blocked, Duration::from_millis(150)));
        let a = {
            let g = g.clone();
            std::thread::spawn(move || g.commit(vec![Op::put(page(1), vec![1])]))
        };
        std::thread::sleep(Duration::from_millis(30));
        let b = g.commit(vec![Op::put(page(2), vec![2])]);
        let a = a.join().unwrap();
        assert!(a.is_err() && b.is_err(), "{a:?} {b:?}");
        assert_eq!(g.stats().batches, 0, "a failed batch is not counted as written");
        // and the committer still works for the next batch
        let g2 = GroupCommit::with_window(&d, Duration::from_millis(1));
        g2.commit(vec![Op::put(page(1), vec![1])]).unwrap();
    }

    #[test]
    fn a_full_batch_does_not_wait_out_the_window() {
        let d = tmp();
        let g = Arc::new(GroupCommit::with_window(&d, Duration::from_secs(30)));
        let go = Arc::new(Barrier::new(MAX_BATCH));
        let t = Instant::now();
        let hs: Vec<_> = (0..MAX_BATCH as u64)
            .map(|i| {
                let (g, go) = (g.clone(), go.clone());
                std::thread::spawn(move || {
                    go.wait();
                    g.commit(vec![Op::put(page(i), vec![1])])
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap().unwrap();
        }
        assert!(t.elapsed() < Duration::from_secs(20), "waited {:?} for a window that should have been cut short", t.elapsed());
        assert_eq!(g.stats().submissions, MAX_BATCH as u64);
    }

    #[test]
    fn many_threads_many_rounds_lose_nothing() {
        let d = tmp();
        let g = Arc::new(GroupCommit::with_window(&d, Duration::from_millis(3)));
        let hs: Vec<_> = (0..8u64)
            .map(|t| {
                let g = g.clone();
                std::thread::spawn(move || {
                    for round in 0..10u64 {
                        g.commit(vec![Op::put(page(t), vec![round as u8; 8])]).unwrap();
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        for t in 0..8 {
            assert_eq!(read(&d, &page(t)).unwrap(), vec![9u8; 8], "each page ends at its thread's last save");
        }
        assert_eq!(g.stats().submissions, 80);
    }

    #[test]
    fn a_saver_commits_through_the_group() {
        use crate::model::{Notebook, Page, Section, Store};
        let d = tmp();
        let g = Arc::new(GroupCommit::with_window(&d, Duration::from_millis(5)));
        let mut p = Page::new("through the group");
        p.blocks.push(crate::model::block(10.0, 10.0, 300.0, crate::model::Kind::Text { text: "grouped".into(), heading: 0 }));
        let pid = p.id;
        let store = Store {
            notebooks: vec![Notebook {
                id: 1,
                name: "n".into(),
                color: [0, 0, 0],
                sections: vec![Section { id: 2, name: "s".into(), color: [0, 0, 0], pages: vec![p], lock: None, locked_files: vec![] }],
            }],
            trash: vec![],
            study: Default::default(),
        };
        let mut saver = crate::storage::Saver::default();
        saver.set_group_commit(g.clone());
        saver.save(&d, &store).unwrap();
        assert!(g.stats().batches >= 1);
        match crate::storage::load(&d).unwrap() {
            crate::storage::Loaded::Store(s, damaged) => {
                assert!(damaged.is_empty());
                assert_eq!(s.notebooks[0].sections[0].pages[0].id, pid);
                assert!(s.notebooks[0].sections[0].pages[0].plain_text().contains("grouped"));
            }
            crate::storage::Loaded::Fresh => panic!("saved notes are not fresh"),
        }
    }
}
