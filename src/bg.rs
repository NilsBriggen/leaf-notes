//! App-side shorthand over the core job runner (`leafnotes_core::jobs`).
//!
//! The UI starts work and reads the answer from its own channel or handle on a later frame, so
//! most call sites don't need the [`jobs::JobHandle`]. When the runner refuses a job (its queue
//! is full) the closure is dropped, which also drops the sender the UI is waiting on: the UI's
//! existing "the worker went away" branch then reports it, and the refusal is logged here.
use crate::jobs::{self, CancelToken, JobHandle, Lane, Priority};

/// Run `f` on the app's job runner; the result goes wherever `f` sends it.
pub(crate) fn bg<F>(lane: Lane, priority: Priority, f: F)
where
    F: FnOnce(&CancelToken) + Send + 'static,
{
    if let Err(e) = jobs::spawn(lane, priority, f) {
        eprintln!("background job not started: {e}");
    }
}

/// Like [`bg`] for a job the UI can already cancel through a flag it holds.
pub(crate) fn bg_with<F>(lane: Lane, priority: Priority, token: CancelToken, f: F)
where
    F: FnOnce(&CancelToken) + Send + 'static,
{
    if let Err(e) = jobs::spawn_with(lane, priority, token, f) {
        eprintln!("background job not started: {e}");
    }
}

/// Run `f` and keep the handle, to poll its value later or cancel it. `None` if refused.
pub(crate) fn bg_handle<T, F>(lane: Lane, priority: Priority, f: F) -> Option<JobHandle<T>>
where
    T: Send + 'static,
    F: FnOnce(&CancelToken) -> T + Send + 'static,
{
    match jobs::spawn(lane, priority, f) {
        Ok(h) => Some(h),
        Err(e) => {
            eprintln!("background job not started: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                rust_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// Every thread of the app starts through the job runner (`jobs.rs`): a raw `thread::spawn`
    /// or `thread::Builder` in non-test code is unbounded, can't be cancelled and has no priority.
    /// Code after the file's top-level `#[cfg(test)]` is test code and may spawn what it likes.
    #[test]
    fn no_raw_threads_outside_the_job_runner() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = vec![];
        rust_files(&root.join("src"), &mut files);
        rust_files(&root.join("crates/leafnotes-core/src"), &mut files);
        assert!(files.len() > 30, "found only {} source files", files.len());
        let mut offenders = vec![];
        for f in files {
            if f.ends_with("crates/leafnotes-core/src/jobs.rs") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&f) else {
                continue;
            };
            for (i, line) in text.lines().enumerate() {
                if line.starts_with("#[cfg(test)]") {
                    break;
                }
                let code = line.split("//").next().unwrap_or("");
                if code.contains("thread::spawn(") || code.contains("thread::Builder") {
                    offenders.push(format!("{}:{}", f.display(), i + 1));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "raw threads (use jobs::spawn / jobs::spawn_service): {offenders:#?}"
        );
    }
}
