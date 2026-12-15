//! The bounded job runner: background work with a fixed number of threads, a bounded queue,
//! priorities and cancellation.
//!
//! Every piece of background work in the app (decoding a picture, reading handwriting, exporting,
//! syncing, asking the AI, locking a section…) goes through a [`JobRunner`] instead of its own
//! `std::thread::spawn`. That gives three guarantees the raw threads never had:
//!
//! - **Bounded**: at most `workers` jobs run at once and at most `queue` wait. When the queue is
//!   full, a new job either pushes out a waiting job of lower priority or is refused with
//!   [`JobError::QueueFull`]; nothing grows without limit.
//! - **Prioritised**: the highest [`Priority`] runs first, jobs of equal priority in the order they
//!   were submitted (a picture on screen beats a background index run).
//! - **Cancellable**: every job gets a [`CancelToken`]. A job cancelled while it still waits never
//!   runs; a running job sees the token turn and stops at its next check.
//!
//! A [`JobHandle`] is how the caller (usually the UI thread, once per frame) gets the result back
//! without blocking: [`JobHandle::poll`]. Dropping a handle does **not** cancel the job: fire and
//! forget stays possible, cancelling is always explicit.
//!
//! Long-lived loops that own a device or a channel for the whole run of the app (the save worker,
//! the audio writer) are not jobs: they would pin a worker forever. They start through
//! [`spawn_service`], so the app has one audited place that creates threads.
//!
//! **Time** comes from a [`Clock`]. A job that has to wait (a back-off, a poll loop) sleeps through
//! [`CancelToken::sleep`], which reads its runner's clock and wakes early on cancellation. The app's
//! runners use [`SystemClock`]; tests hand a runner a `FakeClock` (feature `test-support`) and move
//! time forward themselves, so no test depends on how fast the machine happens to be.
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// How often a sleeping job looks at its cancel flag (the flag has no way to wake a sleeper).
const STOP_POLL: Duration = Duration::from_millis(2);

/// Where a runner and its jobs get the time from.
pub trait Clock: Send + Sync {
    /// Time since this clock started. Never goes back.
    fn now(&self) -> Duration;
    /// Block until [`Clock::now`] reaches `deadline` (true) or `stop` says so (false, checked first).
    fn sleep_until(&self, deadline: Duration, stop: &dyn Fn() -> bool) -> bool;
}

/// The real, monotonic clock.
#[derive(Debug)]
pub struct SystemClock {
    start: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self { start: Instant::now() }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn sleep_until(&self, deadline: Duration, stop: &dyn Fn() -> bool) -> bool {
        loop {
            if stop() {
                return false;
            }
            let now = self.now();
            if now >= deadline {
                return true;
            }
            std::thread::sleep((deadline - now).min(STOP_POLL));
        }
    }
}

/// The one system clock every default token and runner shares.
fn system_clock() -> Arc<dyn Clock> {
    static SYSTEM: OnceLock<Arc<SystemClock>> = OnceLock::new();
    SYSTEM.get_or_init(|| Arc::new(SystemClock::new())).clone()
}

/// A clock that only moves when a test says so: [`FakeClock::advance`]. Jobs sleeping on it stay
/// asleep, however slow or loaded the machine is, until the test moves time past their deadline.
#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
pub struct FakeClock {
    state: Mutex<FakeState>,
    tick: Condvar,
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
struct FakeState {
    now: Duration,
    sleepers: usize,
}

#[cfg(any(test, feature = "test-support"))]
impl FakeClock {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn lock(&self) -> MutexGuard<'_, FakeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Move time forward by `d` and wake every sleeper whose deadline has come.
    pub fn advance(&self, d: Duration) {
        self.lock().now += d;
        self.tick.notify_all();
    }

    /// Threads sleeping on this clock right now.
    pub fn sleepers(&self) -> usize {
        self.lock().sleepers
    }

    /// Wait until at least `n` threads sleep on this clock. `limit` (real time) only bounds a test
    /// that is already broken: false when it ran out.
    pub fn wait_for_sleepers(&self, n: usize, limit: Duration) -> bool {
        let give_up = Instant::now() + limit;
        let mut st = self.lock();
        while st.sleepers < n {
            let left = give_up.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            st = self.tick.wait_timeout(st, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        true
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Clock for FakeClock {
    fn now(&self) -> Duration {
        self.lock().now
    }

    fn sleep_until(&self, deadline: Duration, stop: &dyn Fn() -> bool) -> bool {
        let mut st = self.lock();
        st.sleepers += 1;
        self.tick.notify_all();
        let reached = loop {
            if stop() {
                break false;
            }
            if st.now >= deadline {
                break true;
            }
            // `advance` wakes us at once; the timeout only lets a cancel through (the flag can't notify)
            st = self.tick.wait_timeout(st, STOP_POLL).unwrap_or_else(PoisonError::into_inner).0;
        };
        st.sleepers -= 1;
        drop(st);
        self.tick.notify_all();
        reached
    }
}

/// How soon a job should run. Higher runs first; equal priorities run in submission order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Priority {
    /// Housekeeping nobody waits for (index runs, file clean-up).
    Low,
    /// Work the person asked for and will wait on (an export, a sync).
    Normal,
    /// Work for something on screen right now (a picture scrolling into view).
    High,
}

/// A shared "stop" flag. Cloning gives another view of the same flag. It also carries the clock of
/// the runner the job runs on, for [`CancelToken::sleep`].
#[derive(Clone)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
    clock: Arc<dyn Clock>,
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::from_flag(Arc::new(AtomicBool::new(false)))
    }
}

impl std::fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CancelToken").field("cancelled", &self.is_cancelled()).finish_non_exhaustive()
    }
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// A token over an existing flag (the AI jobs already hand an `Arc<AtomicBool>` to the UI).
    pub fn from_flag(flag: Arc<AtomicBool>) -> Self {
        Self { flag, clock: system_clock() }
    }

    /// The same flag, telling time by `clock`.
    pub fn with_clock(self, clock: Arc<dyn Clock>) -> Self {
        Self { flag: self.flag, clock }
    }

    /// The underlying flag, for code that takes an `&AtomicBool`.
    pub fn flag(&self) -> Arc<AtomicBool> {
        self.flag.clone()
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }

    /// The time on this token's clock.
    pub fn now(&self) -> Duration {
        self.clock.now()
    }

    /// Sleep for `d` on this token's clock, waking early when cancelled. True when the whole time
    /// passed, false when cancelled (a job then returns instead of going on).
    pub fn sleep(&self, d: Duration) -> bool {
        let deadline = self.clock.now().saturating_add(d);
        self.clock.sleep_until(deadline, &|| self.is_cancelled())
    }
}

/// Why a job has no result.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum JobError {
    /// Cancelled before it ran, or it stopped at a cancellation check.
    #[error("the job was cancelled")]
    Cancelled,
    /// The queue is full and nothing in it is less important than this job.
    #[error("too many background jobs are waiting")]
    QueueFull,
    /// A more important job took this one's place in a full queue.
    #[error("the job was replaced by a more important one")]
    Evicted,
    /// The job panicked; the worker thread survived. Carries the panic message.
    #[error("the job crashed: {0}")]
    Panicked(String),
    /// The runner was shut down before the job could run.
    #[error("the job runner has shut down")]
    ShutDown,
    /// The operating system would not start a worker thread.
    #[error("couldn't start a worker thread: {0}")]
    Spawn(String),
    /// The result of this job was already taken by an earlier `poll`.
    #[error("the result was already taken")]
    Taken,
}

/// What [`JobHandle::poll`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum JobPoll<T> {
    /// Still waiting or running.
    Pending,
    /// Finished with a value (taken: later polls say [`JobError::Taken`]).
    Done(T),
    /// Never produced a value.
    Failed(JobError),
}

/// The caller's end of a submitted job.
pub struct JobHandle<T> {
    token: CancelToken,
    rx: Receiver<Result<T, JobError>>,
    /// The result was handed out. Later polls say [`JobError::Taken`] from then on, at once: the
    /// worker may still hold the sender for a moment after sending, so the channel alone would say
    /// "pending" until it lets go.
    taken: Cell<bool>,
}

impl<T> JobHandle<T> {
    /// Ask the job to stop. A job that has not started will not start.
    pub fn cancel(&self) {
        self.token.cancel();
    }

    pub fn token(&self) -> &CancelToken {
        &self.token
    }

    fn got(&self, r: Result<T, JobError>) -> JobPoll<T> {
        self.taken.set(true);
        match r {
            Ok(v) => JobPoll::Done(v),
            Err(e) => JobPoll::Failed(e),
        }
    }

    /// Non-blocking: the result if the job has finished.
    pub fn poll(&self) -> JobPoll<T> {
        if self.taken.get() {
            return JobPoll::Failed(JobError::Taken);
        }
        match self.rx.try_recv() {
            Ok(r) => self.got(r),
            Err(TryRecvError::Empty) => JobPoll::Pending,
            Err(TryRecvError::Disconnected) => JobPoll::Failed(JobError::Taken),
        }
    }

    /// Wait for the result (never on the UI thread).
    pub fn join(self) -> Result<T, JobError> {
        if self.taken.get() {
            return Err(JobError::Taken);
        }
        self.rx.recv().unwrap_or(Err(JobError::Taken))
    }

    /// Wait up to `d` for the result; `Pending` if it isn't there yet.
    pub fn wait(&self, d: Duration) -> JobPoll<T> {
        if self.taken.get() {
            return JobPoll::Failed(JobError::Taken);
        }
        match self.rx.recv_timeout(d) {
            Ok(r) => self.got(r),
            Err(RecvTimeoutError::Timeout) => JobPoll::Pending,
            Err(RecvTimeoutError::Disconnected) => JobPoll::Failed(JobError::Taken),
        }
    }
}

/// A queued job with its result channel erased: `run(None)` executes it, `run(Some(e))` reports
/// that it never will.
struct Queued {
    priority: Priority,
    seq: u64,
    token: CancelToken,
    run: Box<dyn FnOnce(Option<JobError>) + Send>,
}

#[derive(Default)]
struct State {
    queue: Vec<Queued>,
    /// Worker threads alive.
    workers: usize,
    /// Of those, the ones waiting for work.
    idle: usize,
    shutdown: bool,
    seq: u64,
}

struct Shared {
    name: String,
    max_workers: usize,
    queue_cap: usize,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
    wake: Condvar,
    submitted: AtomicU64,
    completed: AtomicU64,
    cancelled: AtomicU64,
    panicked: AtomicU64,
    rejected: AtomicU64,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Counters of one runner (for tests and the log).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunnerStats {
    pub queued: usize,
    pub workers: usize,
    pub submitted: u64,
    pub completed: u64,
    /// Jobs that never ran or stopped because they were cancelled or replaced.
    pub cancelled: u64,
    pub panicked: u64,
    pub rejected: u64,
}

/// A fixed-size pool of worker threads over a bounded priority queue.
pub struct JobRunner {
    shared: Arc<Shared>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
}

impl JobRunner {
    /// `workers` threads (started on demand, at least 1) and room for `queue` waiting jobs (at least 1).
    pub fn new(name: &str, workers: usize, queue: usize) -> Self {
        Self::with_clock(name, workers, queue, system_clock())
    }

    /// Like [`JobRunner::new`], with the clock its jobs sleep on ([`CancelToken::sleep`]).
    pub fn with_clock(name: &str, workers: usize, queue: usize, clock: Arc<dyn Clock>) -> Self {
        Self {
            shared: Arc::new(Shared {
                name: name.to_string(),
                max_workers: workers.max(1),
                queue_cap: queue.max(1),
                clock,
                state: Mutex::new(State::default()),
                wake: Condvar::new(),
                submitted: AtomicU64::new(0),
                completed: AtomicU64::new(0),
                cancelled: AtomicU64::new(0),
                panicked: AtomicU64::new(0),
                rejected: AtomicU64::new(0),
            }),
            threads: Mutex::new(Vec::new()),
        }
    }

    /// Submit a job with a fresh cancellation token.
    pub fn submit<T, F>(&self, priority: Priority, job: F) -> Result<JobHandle<T>, JobError>
    where
        T: Send + 'static,
        F: FnOnce(&CancelToken) -> T + Send + 'static,
    {
        self.submit_with(priority, CancelToken::new(), job)
    }

    /// Submit a job that watches an existing token (so the UI's own cancel flag keeps working).
    pub fn submit_with<T, F>(&self, priority: Priority, token: CancelToken, job: F) -> Result<JobHandle<T>, JobError>
    where
        T: Send + 'static,
        F: FnOnce(&CancelToken) -> T + Send + 'static,
    {
        let (tx, rx): (Sender<Result<T, JobError>>, _) = channel();
        let shared = self.shared.clone();
        // the job tells time by this runner's clock; the flag stays the caller's
        let job_token = token.clone().with_clock(self.shared.clock.clone());
        let run = Box::new(move |skip: Option<JobError>| {
            if let Some(e) = skip {
                shared.cancelled.fetch_add(1, Ordering::Relaxed);
                let _ = tx.send(Err(e));
                return;
            }
            if job_token.is_cancelled() {
                shared.cancelled.fetch_add(1, Ordering::Relaxed);
                let _ = tx.send(Err(JobError::Cancelled));
                return;
            }
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&job_token)));
            match r {
                Ok(v) => {
                    shared.completed.fetch_add(1, Ordering::Relaxed);
                    let _ = tx.send(Ok(v));
                }
                Err(p) => {
                    shared.panicked.fetch_add(1, Ordering::Relaxed);
                    let _ = tx.send(Err(JobError::Panicked(panic_text(p.as_ref()))));
                }
            }
        });
        self.enqueue(Queued { priority, seq: 0, token: token.clone(), run })?;
        Ok(JobHandle { token, rx, taken: Cell::new(false) })
    }

    fn enqueue(&self, mut job: Queued) -> Result<(), JobError> {
        let mut dropped: Vec<(Queued, JobError)> = Vec::new();
        let result = {
            let mut st = self.shared.lock();
            if st.shutdown {
                Err(JobError::ShutDown)
            } else {
                if st.queue.len() >= self.shared.queue_cap {
                    // cancelled jobs only wait for their turn to be skipped: free their places first
                    let mut i = 0;
                    while i < st.queue.len() {
                        if st.queue[i].token.is_cancelled() {
                            dropped.push((st.queue.remove(i), JobError::Cancelled));
                        } else {
                            i += 1;
                        }
                    }
                }
                if st.queue.len() >= self.shared.queue_cap {
                    // the least important waiting job, the newest of those
                    let weakest = st.queue.iter().enumerate().min_by_key(|(_, q)| (q.priority, std::cmp::Reverse(q.seq))).map(|(i, q)| (i, q.priority));
                    match weakest {
                        Some((i, p)) if p < job.priority => {
                            dropped.push((st.queue.remove(i), JobError::Evicted));
                        }
                        _ => {}
                    }
                }
                if st.queue.len() >= self.shared.queue_cap {
                    self.shared.rejected.fetch_add(1, Ordering::Relaxed);
                    Err(JobError::QueueFull)
                } else {
                    st.seq += 1;
                    job.seq = st.seq;
                    st.queue.push(job);
                    self.shared.submitted.fetch_add(1, Ordering::Relaxed);
                    // more waiting jobs than idle workers: add a worker (up to the limit)
                    let need_worker = st.queue.len() > st.idle && st.workers < self.shared.max_workers;
                    if need_worker {
                        st.workers += 1;
                    }
                    drop(st);
                    if need_worker {
                        self.start_worker()
                    } else {
                        self.shared.wake.notify_one();
                        Ok(())
                    }
                }
            }
        };
        // tell the pushed-out jobs outside the lock
        for (q, why) in dropped {
            (q.run)(Some(why));
        }
        result
    }

    fn start_worker(&self) -> Result<(), JobError> {
        let shared = self.shared.clone();
        let n = shared.lock().workers;
        let spawned = std::thread::Builder::new().name(format!("leafnotes-{}-{n}", self.shared.name)).spawn(move || worker(shared));
        match spawned {
            Ok(h) => {
                self.threads.lock().unwrap_or_else(PoisonError::into_inner).push(h);
                Ok(())
            }
            Err(e) => {
                let mut st = self.shared.lock();
                st.workers = st.workers.saturating_sub(1);
                // other workers will still pick the job up; with none at all it would wait forever
                if st.workers == 0 {
                    let stuck: Vec<Queued> = std::mem::take(&mut st.queue);
                    drop(st);
                    for q in stuck {
                        (q.run)(Some(JobError::Spawn(e.to_string())));
                    }
                    Err(JobError::Spawn(e.to_string()))
                } else {
                    drop(st);
                    self.shared.wake.notify_one();
                    Ok(())
                }
            }
        }
    }

    pub fn stats(&self) -> RunnerStats {
        let st = self.shared.lock();
        RunnerStats {
            queued: st.queue.len(),
            workers: st.workers,
            submitted: self.shared.submitted.load(Ordering::Relaxed),
            completed: self.shared.completed.load(Ordering::Relaxed),
            cancelled: self.shared.cancelled.load(Ordering::Relaxed),
            panicked: self.shared.panicked.load(Ordering::Relaxed),
            rejected: self.shared.rejected.load(Ordering::Relaxed),
        }
    }

    pub fn max_workers(&self) -> usize {
        self.shared.max_workers
    }

    pub fn queue_capacity(&self) -> usize {
        self.shared.queue_cap
    }
}

impl Drop for JobRunner {
    /// Stop taking jobs, tell the waiting ones they will not run, and wait for the running ones.
    fn drop(&mut self) {
        let waiting: Vec<Queued> = {
            let mut st = self.shared.lock();
            st.shutdown = true;
            std::mem::take(&mut st.queue)
        };
        self.shared.wake.notify_all();
        for q in waiting {
            (q.run)(Some(JobError::ShutDown));
        }
        let threads: Vec<_> = self.threads.lock().unwrap_or_else(PoisonError::into_inner).drain(..).collect();
        for t in threads {
            let _ = t.join();
        }
    }
}

fn worker(shared: Arc<Shared>) {
    loop {
        let job = {
            let mut st = shared.lock();
            loop {
                if st.shutdown {
                    st.workers = st.workers.saturating_sub(1);
                    return;
                }
                // highest priority first, then the oldest
                let best = st.queue.iter().enumerate().max_by_key(|(_, q)| (q.priority, std::cmp::Reverse(q.seq))).map(|(i, _)| i);
                if let Some(i) = best {
                    break st.queue.remove(i);
                }
                st.idle += 1;
                st = shared.wake.wait(st).unwrap_or_else(PoisonError::into_inner);
                st.idle = st.idle.saturating_sub(1);
            }
        };
        (job.run)(None);
    }
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_else(|| "unknown panic".into())
}

/// Which pool a job belongs to. Slow waiting (network, an AI answer, Argon2id) must not hold up
/// the short work a screen is waiting on, so they get separate workers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lane {
    /// Short CPU work: decoding pictures, handwriting, exports, the index.
    Compute,
    /// Long or waiting work: sync, AI, transcripts, update checks, key derivation.
    Io,
}

/// The app-wide runner of a lane (created on first use, lives until the process ends).
pub fn global(lane: Lane) -> &'static JobRunner {
    static COMPUTE: OnceLock<JobRunner> = OnceLock::new();
    static IO: OnceLock<JobRunner> = OnceLock::new();
    match lane {
        Lane::Compute => COMPUTE.get_or_init(|| {
            let cpus = std::thread::available_parallelism().map_or(2, |n| n.get());
            JobRunner::new("compute", cpus.clamp(2, 4), 256)
        }),
        Lane::Io => IO.get_or_init(|| JobRunner::new("io", 6, 64)),
    }
}

/// Submit to the app-wide runner of `lane`.
pub fn spawn<T, F>(lane: Lane, priority: Priority, job: F) -> Result<JobHandle<T>, JobError>
where
    T: Send + 'static,
    F: FnOnce(&CancelToken) -> T + Send + 'static,
{
    global(lane).submit(priority, job)
}

/// Like [`spawn`], watching an existing token.
pub fn spawn_with<T, F>(lane: Lane, priority: Priority, token: CancelToken, job: F) -> Result<JobHandle<T>, JobError>
where
    T: Send + 'static,
    F: FnOnce(&CancelToken) -> T + Send + 'static,
{
    global(lane).submit_with(priority, token, job)
}

/// A named thread for a loop that lives as long as the app or a recording (it would pin a worker
/// of the pool for good). This is the only place besides the pool that starts threads.
pub fn spawn_service<T, F>(name: &str, f: F) -> std::io::Result<std::thread::JoinHandle<T>>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    std::thread::Builder::new().name(format!("leafnotes-{name}")).spawn(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc::sync_channel;

    /// A job that blocks until `release` is sent: pins a worker so the queue can be filled.
    fn blocker(r: &JobRunner, p: Priority) -> (JobHandle<()>, Sender<()>, Receiver<()>) {
        let (rel_tx, rel_rx) = channel::<()>();
        let (started_tx, started_rx) = channel::<()>();
        let h = r
            .submit(p, move |_| {
                let _ = started_tx.send(());
                let _ = rel_rx.recv();
            })
            .expect("submit blocker");
        (h, rel_tx, started_rx)
    }

    fn wait_done<T>(h: &JobHandle<T>) -> JobPoll<T> {
        h.wait(Duration::from_secs(10))
    }

    #[test]
    fn runs_a_job_and_returns_its_value() {
        let r = JobRunner::new("t", 2, 8);
        let h = r.submit(Priority::Normal, |_| 6 * 7).expect("submit");
        assert_eq!(h.join(), Ok(42));
        assert_eq!(r.stats().completed, 1);
    }

    #[test]
    fn a_job_cancelled_while_waiting_never_runs() {
        let r = JobRunner::new("t", 1, 8);
        let (b, release, started) = blocker(&r, Priority::Normal);
        started.recv().expect("blocker started");
        let ran = Arc::new(AtomicBool::new(false));
        let ran2 = ran.clone();
        let h = r.submit(Priority::Normal, move |_| ran2.store(true, Ordering::SeqCst)).expect("submit");
        h.cancel();
        release.send(()).expect("release");
        assert_eq!(wait_done(&b), JobPoll::Done(()));
        assert_eq!(h.join(), Err(JobError::Cancelled));
        assert!(!ran.load(Ordering::SeqCst), "a cancelled job must not run");
        assert_eq!(r.stats().cancelled, 1);
    }

    #[test]
    fn a_running_job_sees_the_token_and_stops() {
        // the fake clock never moves: the job's sleep can only end through the cancel
        let clock = FakeClock::new();
        let r = JobRunner::with_clock("t", 1, 8, clock.clone());
        let h = r
            .submit(Priority::Normal, move |cancel| {
                let mut ticks = 0u32;
                while cancel.sleep(Duration::from_millis(1)) {
                    ticks += 1;
                }
                if cancel.is_cancelled() {
                    Err(JobError::Cancelled)
                } else {
                    Ok(ticks)
                }
            })
            .expect("submit");
        assert!(clock.wait_for_sleepers(1, Duration::from_secs(10)), "the job is asleep");
        h.cancel();
        match wait_done(&h) {
            JobPoll::Done(Err(JobError::Cancelled)) => {}
            other => panic!("expected the job to notice the cancel, got {other:?}"),
        }
    }

    #[test]
    fn dropping_the_handle_does_not_cancel() {
        let r = JobRunner::new("t", 1, 8);
        let (tx, rx) = channel::<u32>();
        let h = r
            .submit(Priority::Normal, move |c| {
                let _ = tx.send(if c.is_cancelled() { 0 } else { 1 });
            })
            .expect("submit");
        drop(h);
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(1));
    }

    #[test]
    fn an_existing_flag_works_as_the_token() {
        let r = JobRunner::new("t", 1, 8);
        let flag = Arc::new(AtomicBool::new(false));
        let h = r.submit_with(Priority::Normal, CancelToken::from_flag(flag.clone()), |c| c.is_cancelled()).expect("submit");
        assert_eq!(h.join(), Ok(false));
        flag.store(true, Ordering::SeqCst);
        let h = r.submit_with(Priority::Normal, CancelToken::from_flag(flag), |_| 1).expect("submit");
        assert_eq!(h.join(), Err(JobError::Cancelled));
    }

    #[test]
    fn higher_priority_runs_first_and_equal_priority_in_order() {
        let r = JobRunner::new("t", 1, 16);
        let (b, release, started) = blocker(&r, Priority::High);
        started.recv().expect("started");
        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let mut handles = vec![];
        for (name, p) in [("low", Priority::Low), ("normal-1", Priority::Normal), ("high", Priority::High), ("normal-2", Priority::Normal)] {
            let order = order.clone();
            handles.push(r.submit(p, move |_| order.lock().unwrap_or_else(PoisonError::into_inner).push(name)).expect("submit"));
        }
        release.send(()).expect("release");
        assert_eq!(wait_done(&b), JobPoll::Done(()));
        for h in handles {
            assert!(matches!(wait_done(&h), JobPoll::Done(())));
        }
        let got = order.lock().unwrap_or_else(PoisonError::into_inner).clone();
        assert_eq!(got, ["high", "normal-1", "normal-2", "low"]);
    }

    #[test]
    fn never_more_jobs_run_at_once_than_workers() {
        // every job sleeps on the fake clock, so all three workers are busy at the same moment
        // (no luck involved), and none can finish before the test moves time on
        let clock = FakeClock::new();
        let r = JobRunner::with_clock("t", 3, 64, clock.clone());
        let (now, peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let hs: Vec<_> = (0..24)
            .map(|_| {
                let (now, peak) = (now.clone(), peak.clone());
                r.submit(Priority::Normal, move |c| {
                    let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(n, Ordering::SeqCst);
                    c.sleep(Duration::from_millis(5));
                    now.fetch_sub(1, Ordering::SeqCst);
                })
                .expect("submit")
            })
            .collect();
        for round in 0..8 {
            assert!(clock.wait_for_sleepers(3, Duration::from_secs(10)), "round {round}: three jobs running");
            assert_eq!(clock.sleepers(), 3, "round {round}: never a fourth");
            assert_eq!(now.load(Ordering::SeqCst), 3);
            clock.advance(Duration::from_millis(5));
            // the three finish before the next three are counted
            let done = 3 * (round as u64 + 1);
            assert!(wait_until(|| r.stats().completed == done), "round {round}: the sleepers finished");
        }
        for h in hs {
            assert!(matches!(wait_done(&h), JobPoll::Done(())));
        }
        assert_eq!(peak.load(Ordering::SeqCst), 3, "all three workers ran at once, never more");
        assert!(r.stats().workers <= 3);
    }

    /// Wait (bounded, real time) until `f` holds: only a broken test runs into the limit.
    fn wait_until(f: impl Fn() -> bool) -> bool {
        let give_up = std::time::Instant::now() + Duration::from_secs(10);
        while !f() {
            if std::time::Instant::now() > give_up {
                return false;
            }
            std::thread::yield_now();
        }
        true
    }

    #[test]
    fn a_full_queue_refuses_equal_priority_but_replaces_a_weaker_job() {
        let r = JobRunner::new("t", 1, 2);
        let (b, release, started) = blocker(&r, Priority::Normal);
        started.recv().expect("started");
        let first = r.submit(Priority::Normal, |_| 1).expect("room");
        let second = r.submit(Priority::Normal, |_| 2).expect("room");
        // full, and nothing waiting is weaker: equal priority is refused
        assert_eq!(r.submit(Priority::Normal, |_| 3).err(), Some(JobError::QueueFull));
        assert_eq!(r.submit(Priority::Low, |_| 3).err(), Some(JobError::QueueFull));
        assert_eq!(r.stats().rejected, 2);
        // a high job pushes out the weakest waiting job, the newest of the weakest (the second)
        let high = r.submit(Priority::High, |_| 4).expect("replaces a normal job");
        assert_eq!(second.join(), Err(JobError::Evicted));
        assert_eq!(r.stats().queued, 2);
        release.send(()).expect("release");
        assert_eq!(wait_done(&b), JobPoll::Done(()));
        assert_eq!(high.join(), Ok(4));
        assert_eq!(first.join(), Ok(1));
    }

    #[test]
    fn a_normal_job_replaces_a_waiting_low_one() {
        let r = JobRunner::new("t", 1, 1);
        let (b, release, started) = blocker(&r, Priority::Normal);
        started.recv().expect("started");
        let low = r.submit(Priority::Low, |_| 1).expect("room");
        let normal = r.submit(Priority::Normal, |_| 2).expect("replaces low");
        assert_eq!(low.join(), Err(JobError::Evicted));
        release.send(()).expect("release");
        assert_eq!(wait_done(&b), JobPoll::Done(()));
        assert_eq!(normal.join(), Ok(2));
    }

    #[test]
    fn cancelled_jobs_give_their_place_to_new_ones() {
        let r = JobRunner::new("t", 1, 2);
        let (b, release, started) = blocker(&r, Priority::Normal);
        started.recv().expect("started");
        let a = r.submit(Priority::Normal, |_| 1).expect("room");
        let c = r.submit(Priority::Normal, |_| 2).expect("room");
        a.cancel();
        c.cancel();
        let d = r.submit(Priority::Normal, |_| 3).expect("the cancelled jobs' places are free");
        assert_eq!(a.join(), Err(JobError::Cancelled));
        assert_eq!(c.join(), Err(JobError::Cancelled));
        release.send(()).expect("release");
        assert_eq!(wait_done(&b), JobPoll::Done(()));
        assert_eq!(d.join(), Ok(3));
    }

    #[test]
    fn a_panicking_job_reports_and_the_worker_survives() {
        let r = JobRunner::new("t", 1, 8);
        let h = r.submit(Priority::Normal, |_| -> u32 { panic!("boom") }).expect("submit");
        match h.join() {
            Err(JobError::Panicked(m)) => assert!(m.contains("boom"), "{m}"),
            other => panic!("expected a panic report, got {other:?}"),
        }
        let h = r.submit(Priority::Normal, |_| 5).expect("submit");
        assert_eq!(h.join(), Ok(5), "the single worker must still run jobs");
        assert_eq!(r.stats().panicked, 1);
    }

    #[test]
    fn polling_twice_says_the_result_was_taken() {
        let r = JobRunner::new("t", 1, 4);
        let h = r.submit(Priority::Normal, |_| 1).expect("submit");
        assert_eq!(wait_done(&h), JobPoll::Done(1));
        assert_eq!(h.poll(), JobPoll::Failed(JobError::Taken));
    }

    #[test]
    fn dropping_the_runner_cancels_waiting_jobs_and_waits_for_running_ones() {
        // The running job sleeps on a fake clock, so it is still running when the runner is dropped
        // (with a real timeout it could finish first, and the worker then ran the "waiting" job).
        let clock = FakeClock::new();
        let r = JobRunner::with_clock("t", 1, 4, clock.clone());
        let (done_tx, done_rx) = sync_channel::<bool>(4);
        let _running = r
            .submit(Priority::Normal, move |c| {
                let slept = c.sleep(Duration::from_secs(1));
                let _ = done_tx.send(slept);
            })
            .expect("submit");
        assert!(clock.wait_for_sleepers(1, Duration::from_secs(10)), "the running job is asleep");
        let waiting = r.submit(Priority::Normal, |_| 1).expect("submit");
        let dropper = std::thread::spawn(move || drop(r));
        // the drop tells the waiting job first...
        assert_eq!(waiting.join(), Err(JobError::ShutDown));
        // ...and then waits for the running one, which can't finish before time moves on
        assert_eq!(done_rx.try_recv(), Err(TryRecvError::Empty));
        assert!(!dropper.is_finished(), "the drop waits for the running job");
        clock.advance(Duration::from_secs(1));
        dropper.join().expect("the drop returns once the running job is done");
        assert_eq!(done_rx.try_recv(), Ok(true), "the running job ran to its end");
    }

    #[test]
    fn a_taken_result_stays_taken_for_wait_and_join_too() {
        let r = JobRunner::new("t", 1, 4);
        let h = r.submit(Priority::Normal, |_| 7).expect("submit");
        assert_eq!(wait_done(&h), JobPoll::Done(7));
        assert_eq!(h.wait(Duration::ZERO), JobPoll::Failed(JobError::Taken));
        assert_eq!(h.join(), Err(JobError::Taken));
    }

    #[test]
    fn the_fake_clock_only_moves_when_told_and_a_cancel_ends_a_sleep() {
        let clock = FakeClock::new();
        let token = CancelToken::new().with_clock(clock.clone());
        assert_eq!(token.now(), Duration::ZERO);
        let t2 = token.clone();
        let sleeper = std::thread::spawn(move || t2.sleep(Duration::from_secs(60)));
        assert!(clock.wait_for_sleepers(1, Duration::from_secs(10)));
        clock.advance(Duration::from_secs(59));
        assert!(!sleeper.is_finished(), "a second short");
        assert_eq!(clock.sleepers(), 1);
        clock.advance(Duration::from_secs(1));
        assert_eq!(sleeper.join().ok(), Some(true), "the whole minute passed");
        assert_eq!(token.now(), Duration::from_secs(60));

        let t3 = token.clone();
        let sleeper = std::thread::spawn(move || t3.sleep(Duration::from_secs(60)));
        assert!(clock.wait_for_sleepers(1, Duration::from_secs(10)));
        token.cancel();
        assert_eq!(sleeper.join().ok(), Some(false), "cancelled, not slept");
        assert!(!token.sleep(Duration::from_secs(1)), "a cancelled token doesn't sleep at all");
        assert_eq!(clock.sleepers(), 0);
    }

    #[test]
    fn the_system_clock_sleeps_and_wakes_on_cancel() {
        let token = CancelToken::new();
        let before = token.now();
        assert!(token.sleep(Duration::from_millis(3)));
        assert!(token.now() >= before + Duration::from_millis(3));
        let t2 = token.clone();
        let sleeper = std::thread::spawn(move || t2.sleep(Duration::from_secs(3600)));
        token.cancel();
        assert_eq!(sleeper.join().ok(), Some(false), "an hour's sleep ends with the cancel");
    }

    #[test]
    fn a_runner_hands_its_clock_to_jobs_even_with_the_callers_token() {
        let clock = FakeClock::new();
        clock.advance(Duration::from_secs(5));
        let r = JobRunner::with_clock("t", 1, 4, clock.clone());
        let flag = Arc::new(AtomicBool::new(false));
        let h = r.submit_with(Priority::Normal, CancelToken::from_flag(flag), |c| c.now()).expect("submit");
        assert_eq!(h.join(), Ok(Duration::from_secs(5)));
    }

    #[test]
    fn the_global_lanes_are_separate_pools() {
        let a = global(Lane::Compute) as *const JobRunner;
        let b = global(Lane::Io) as *const JobRunner;
        assert_ne!(a, b);
        let h = spawn(Lane::Io, Priority::Normal, |_| 9).expect("submit");
        assert_eq!(h.join(), Ok(9));
        let s = spawn_service("test-service", || 3).expect("thread");
        assert_eq!(s.join().ok(), Some(3));
    }
}
