//! The background autosave writer: one thread does the `fsync`, JSON serialisation, keyring writes
//! and daily backups so the UI frame loop never stalls. The disk format itself lives in
//! `leafnotes_core::storage`; this file only ties it to the app's settings and the keyring.
// A failed save must report an error, never abort the writer thread: no panicking calls outside tests.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable
    )
)]
use crate::model::{now_secs, Store};
use leafnotes_core::storage::{write_atomic, Saver};
use std::path::PathBuf;

/// Request sent to the background autosave writer thread.
pub(crate) struct SaveJob {
    pub dir: PathBuf,
    pub store: Store,
    pub front: Option<u64>,
    pub ai: crate::ai::AiSettings,
    pub prefs: crate::Prefs,
    pub sync: crate::sync::SyncSettings,
    pub backup_name: Option<String>,
}

enum WorkerMsg {
    Save(Box<SaveJob>),
    Flush(std::sync::mpsc::Sender<()>),
}

/// Dedicated background autosave writer thread so `fsync`, JSON serialization, keyring writes,
/// and daily backups never stall the UI frame loop.
pub(crate) struct SaveWorker {
    tx: std::sync::mpsc::Sender<WorkerMsg>,
    err_rx: std::sync::mpsc::Receiver<String>,
    backup_ok_rx: std::sync::mpsc::Receiver<u64>,
}

impl SaveWorker {
    pub(crate) fn start() -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<WorkerMsg>();
        let (err_tx, err_rx) = std::sync::mpsc::channel::<String>();
        let (bk_tx, backup_ok_rx) = std::sync::mpsc::channel::<u64>();
        let spawn_err = err_tx.clone();
        // a loop that lives as long as the app: a service thread, not a pool job
        let started = crate::jobs::spawn_service("save-worker", move || {
            let mut saver = Saver::default();
            while let Ok(msg) = rx.recv() {
                match msg {
                    WorkerMsg::Flush(ack) => {
                        let _ = ack.send(());
                    }
                    WorkerMsg::Save(mut job) => {
                        // Coalesce any queued Save jobs if multiple arrived while busy; keep Flush barriers in order.
                        let mut flushes = vec![];
                        while let Ok(next) = rx.try_recv() {
                            match next {
                                WorkerMsg::Save(mut newer) => {
                                    // Preserve full save (front == None) if either job requested one.
                                    let full = job.front.is_none() || newer.front.is_none();
                                    let bk = newer.backup_name.take().or(job.backup_name.take());
                                    job = newer;
                                    if full {
                                        job.front = None;
                                    }
                                    job.backup_name = bk;
                                }
                                WorkerMsg::Flush(ack) => flushes.push(ack),
                            }
                        }
                        let mut ai = job.ai;
                        ai.seal_keys();
                        let mut sy = job.sync;
                        sy.password = crate::keys::store("webdav-password", &sy.password);
                        sy.google_token = crate::keys::store("google-token", &sy.google_token);
                        let r = saver
                            .save_with(&job.dir, &job.store, job.front)
                            .and_then(|_| leafnotes_core::model::save("ai-settings.json", &ai))
                            .and_then(|_| leafnotes_core::model::save("prefs.json", &job.prefs))
                            .and_then(|_| leafnotes_core::model::save(crate::sync::SYNC_FILE, &sy));
                        match r {
                            Err(e) => {
                                let _ = err_tx.send(e.to_string());
                            }
                            Ok(()) => {
                                if let Some(name) = job.backup_name {
                                    let bdir = job.dir.join("backups");
                                    if let Ok(b) = serde_json::to_vec(&job.store) {
                                        if write_atomic(&bdir.join(format!("{name}.json")), &b)
                                            .is_ok()
                                        {
                                            let _ = bk_tx.send(now_secs());
                                            let mut old: Vec<_> = std::fs::read_dir(&bdir)
                                                .into_iter()
                                                .flatten()
                                                .flatten()
                                                .map(|e| e.path())
                                                .filter(|p| {
                                                    p.extension().is_some_and(|x| x == "json")
                                                })
                                                .collect();
                                            old.sort();
                                            for p in old.iter().rev().skip(7) {
                                                let _ = std::fs::remove_file(p);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        for ack in flushes {
                            let _ = ack.send(());
                        }
                    }
                }
            }
        });
        if let Err(e) = started {
            let _ = spawn_err.send(format!("Saving can't start ({e})"));
        }
        Self {
            tx,
            err_rx,
            backup_ok_rx,
        }
    }

    pub(crate) fn submit(&self, job: SaveJob) {
        let _ = self.tx.send(WorkerMsg::Save(Box::new(job)));
    }

    pub(crate) fn poll_error(&self) -> Option<String> {
        let mut last = None;
        while let Ok(e) = self.err_rx.try_recv() {
            last = Some(e);
        }
        last
    }

    pub(crate) fn poll_backup_done(&self) -> Option<u64> {
        let mut last = None;
        while let Ok(t) = self.backup_ok_rx.try_recv() {
            last = Some(t);
        }
        last
    }

    /// Block until all previously submitted saves have been flushed to disk.
    pub(crate) fn flush(&self) {
        let (ack_tx, ack_rx) = std::sync::mpsc::channel();
        if self.tx.send(WorkerMsg::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(std::time::Duration::from_secs(10));
        }
    }
}
