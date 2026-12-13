//! Per-vault mutation serialization worker with a 60s watchdog.
//!
//! Mirrors Obsidian's file-adapter `queue(fn)`: every mutating op (write,
//! create, rename, delete) funnels through a single background thread that
//! drains jobs **strictly in arrival order**, so concurrent mutations can't
//! race the filesystem (e.g. a rapid editor save overlapping a watcher
//! reindex). Each job is wrapped in a watchdog: if it doesn't complete within
//! the timeout (60s in production), the caller gets an error and isn't blocked
//! forever — matching Obsidian's `wc(kill, 60000, true)`.
//!
//! Reads are NOT serialized; they stay direct on the calling thread (matches
//! Obsidian, where only mutations queue).
//!
//! ## Design
//! - One background thread drains an [`mpsc`] channel of [`Job`]s.
//! - Each job carries a type-erased closure (`Box<dyn FnOnce>`) and a reply
//!   channel. The worker runs the closure, then sends the result back.
//! - [`FsioWorker::submit`] blocks on the reply with a `recv_timeout` equal to
//!   the watchdog duration. A timed-out caller drops its receiver; the late
//!   result send is silently ignored (mpsc `send` returns `Err`).
//! - [`FsioWorker::submit_val`] wraps a value-producing closure: it side-channels
//!   the value through a second mpsc, reusing the watchdog on `submit`. Since
//!   the value is sent *before* the unit result, it's already buffered when
//!   `submit` returns `Ok`, so retrieval is immediate via `try_recv`.
//!
//! ## Testability
//! The watchdog is injected via [`FsioWorker::spawn_with_watchdog`] so tests
//! use a short timeout instead of waiting 60s.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::fsio::VaultError;

/// Default watchdog: a mutation that hasn't finished in 60s is reported as
/// failed to the caller (the underlying fs op may still complete late).
pub const WATCHDOG: Duration = Duration::from_secs(60);

/// A single serialized mutation: a type-erased closure, a reply channel, and
/// a "started" signal so the caller knows when this job began executing (#36).
struct Job {
    run: Box<dyn FnOnce() -> Result<(), VaultError> + Send + 'static>,
    reply: mpsc::Sender<Result<(), VaultError>>,
    started: mpsc::Sender<()>,
}

/// Cheap, `Clone`-able handle to a running worker's submission channel.
///
/// Exists so a caller only needs to hold whatever lock guards the
/// `FsioWorker` (e.g. `AppState`'s `Mutex<Option<FsioWorker>>`) just long
/// enough to clone this handle out, not for the full duration of the
/// blocking `submit`/`submit_val` wait below. Cloning a `mpsc::Sender` is a
/// cheap, lock-free operation, so `submit`/`submit_val` never need to touch
/// the outer lock again once they have a handle.
#[derive(Clone)]
pub struct WorkerHandle {
    tx: mpsc::Sender<Job>,
    watchdog: Duration,
    running: RunningSince,
}

/// When the job the worker is executing right now started (`None` while
/// idle). Written only by the worker thread, so it can never be left set
/// after the job really finished.
type RunningSince = Arc<Mutex<Option<Instant>>>;

/// True while the running job has outlived the watchdog (a stalled network
/// mount). Every job queued behind it would wait a full watchdog only to be
/// skipped, so submitters fail fast instead: without this, vault teardown's
/// four back-to-back flushes froze the app for about four minutes.
fn is_wedged(running: &RunningSince, watchdog: Duration) -> bool {
    running
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|t| t.elapsed() >= watchdog)
}

impl WorkerHandle {
    /// Submit a mutation (returning `()`) and block until it completes or the
    /// watchdog fires. Jobs run strictly in submission order.
    ///
    /// The watchdog clock starts when the job *begins executing* (after the
    /// worker signals it has started), not at submission time (#36). This
    /// confines a timeout to the actually-slow job instead of poisoning every
    /// mutation queued behind it.
    pub fn submit<F>(&self, run: F) -> Result<(), VaultError>
    where
        F: FnOnce() -> Result<(), VaultError> + Send + 'static,
    {
        if is_wedged(&self.running, self.watchdog) {
            return Err(VaultError::Io(
                "watchdog: an earlier file mutation is still stuck; try again later".into(),
            ));
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        let (started_tx, started_rx) = mpsc::channel();
        let job = Job {
            run: Box::new(run),
            reply: reply_tx,
            started: started_tx,
        };
        self.tx
            .send(job)
            .map_err(|_| VaultError::Io("mutation worker dropped job".into()))?;
        // Wait for the worker to dequeue this job and signal it started,
        // bounded by the watchdog so a wedged earlier job cannot hang
        // subsequent submitters forever.
        match started_rx.recv_timeout(self.watchdog) {
            Ok(()) => {}
            Err(RecvTimeoutError::Timeout) => {
                return Err(VaultError::Io(
                    "watchdog: file mutation timed out waiting in queue".into(),
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(VaultError::Io("mutation worker disconnected".into()));
            }
        }
        // Now start the watchdog clock — only actual execution time counts.
        match reply_rx.recv_timeout(self.watchdog) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => Err(VaultError::Io(
                "watchdog: file mutation exceeded the time limit".into(),
            )),
            Err(RecvTimeoutError::Disconnected) => {
                Err(VaultError::Io("mutation worker disconnected".into()))
            }
        }
    }

    /// Submit a mutation that produces a value `T`. The watchdog (on
    /// [`submit`][Self::submit]) covers the execution; the value is retrieved
    /// immediately after since it was sent before the unit result.
    pub fn submit_val<T, F>(&self, run: F) -> Result<T, VaultError>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, VaultError> + Send + 'static,
    {
        let (val_tx, val_rx) = mpsc::channel();
        let unit_run = move || {
            let val = run()?;
            // If the caller timed out and dropped val_rx, this Err is ignored.
            let _ = val_tx.send(val);
            Ok(())
        };
        self.submit(unit_run)?;
        // The job ran successfully; the value was sent before submit returned
        // Ok, so it's already buffered in the channel.
        val_rx
            .try_recv()
            .map_err(|e| VaultError::Io(format!("mutation worker: result channel lost: {e}")))
    }
}

/// Handle to the mutation worker. Cloneable senders allow multiple command
/// handlers to submit concurrently; the worker serializes their execution.
///
/// On [`Drop`], the sender is taken (closing the channel) and the worker
/// thread is joined, ensuring no mutation is left half-run at vault close.
pub struct FsioWorker {
    tx: Option<mpsc::Sender<Job>>,
    join: Option<std::thread::JoinHandle<()>>,
    watchdog: Duration,
    running: RunningSince,
}

impl FsioWorker {
    /// Spawn a worker with the default 60s watchdog.
    pub fn spawn() -> Self {
        Self::spawn_with_watchdog(WATCHDOG)
    }

    /// Spawn a worker with a custom watchdog (used by tests to avoid a 60s wait).
    pub fn spawn_with_watchdog(watchdog: Duration) -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        let running: RunningSince = Arc::default();
        let worker_running = Arc::clone(&running);
        let join = std::thread::Builder::new()
            .name("jasper-fsio-worker".into())
            .spawn(move || {
                // Drain jobs serially. When all senders drop, `rx` iterates
                // to exhaustion and the thread exits cleanly.
                //
                // `catch_unwind` keeps a panicking job from taking the whole
                // worker thread down with it: without it, the thread would
                // exit, drop `rx`, and every future `submit`/`submit_val` call
                // would fail for the rest of the session with a generic
                // "mutation worker dropped job" error and no recovery.
                for job in rx {
                    // Signal the submitter that this job has started executing
                    // so it only counts execution time against the watchdog (#36).
                    // If the submitter already timed out waiting in the queue,
                    // skip running the stale mutation.
                    if job.started.send(()).is_err() {
                        continue;
                    }
                    *worker_running.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some(Instant::now());
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job.run))
                        .unwrap_or_else(|payload| {
                            let msg = payload
                                .downcast_ref::<&str>()
                                .map(|s| s.to_string())
                                .or_else(|| payload.downcast_ref::<String>().cloned())
                                .unwrap_or_else(|| "mutation job panicked".into());
                            Err(VaultError::Io(msg))
                        });
                    *worker_running.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    // A timed-out caller has already dropped its receiver; the
                    // late send is harmless (Err, ignored).
                    let _ = job.reply.send(result);
                }
            })
            .expect("spawn fsio worker thread");
        Self {
            tx: Some(tx),
            join: Some(join),
            watchdog,
            running,
        }
    }

    /// Cheap clone of the submission channel, safe to hold outside whatever
    /// lock guards this `FsioWorker` — see [`WorkerHandle`]. `tx` is `Some`
    /// for the entire lifetime of a live `FsioWorker` (it's only taken in
    /// `Drop`), so this never fails on a value reachable via `&self`.
    pub fn handle(&self) -> WorkerHandle {
        WorkerHandle {
            tx: self
                .tx
                .clone()
                .expect("FsioWorker::handle called on a live (non-dropped) worker"),
            watchdog: self.watchdog,
            running: Arc::clone(&self.running),
        }
    }

    /// Submit a mutation (returning `()`) and block until it completes or the
    /// watchdog fires. Jobs run strictly in submission order.
    pub fn submit<F>(&self, run: F) -> Result<(), VaultError>
    where
        F: FnOnce() -> Result<(), VaultError> + Send + 'static,
    {
        self.handle().submit(run)
    }

    /// Submit a mutation that produces a value `T`. The watchdog (on
    /// [`submit`][Self::submit]) covers the execution; the value is retrieved
    /// immediately after since it was sent before the unit result.
    pub fn submit_val<T, F>(&self, run: F) -> Result<T, VaultError>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, VaultError> + Send + 'static,
    {
        self.handle().submit_val(run)
    }
}

impl Drop for FsioWorker {
    fn drop(&mut self) {
        // Drop the sender first so the worker's `for job in rx` loop ends
        // after draining the queue, then join to ensure clean shutdown.
        self.tx.take();
        if let Some(join) = self.join.take() {
            // A wedged job (e.g. a stalled network-mounted vault) can leave
            // the worker thread stuck forever inside `(job.run)()` — Rust has
            // no way to forcibly interrupt a running OS thread. `join()` alone
            // would then block THIS call forever, which callers reach while
            // holding `AppState::mutator` locked (see `run_mutation`/vault
            // switching in lib.rs), freezing the whole app.
            //
            // Bound the wait: forward the join onto a detached thread and wait
            // for it here with a timeout. If the worker thread is genuinely
            // wedged, that forwarding thread (and the wedged worker) leak
            // harmlessly instead of blocking us.
            let (done_tx, done_rx) = mpsc::channel();
            // ponytail: cap Drop shutdown at a short grace, NOT the full 60s job
            // watchdog — a vault switch holds AppState::mutator across this Drop,
            // so waiting the whole watchdog would freeze the UI on every switch
            // past a wedged worker. The leak is unavoidable (no way to kill a
            // running thread); this only bounds how long WE block. Upgrade path:
            // a cancellable job runtime if wedged network vaults become common.
            const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);
            let cap = self.watchdog.min(SHUTDOWN_GRACE);
            let _ = std::thread::Builder::new()
                .name("jasper-fsio-worker-join".into())
                .spawn(move || {
                    let _ = join.join();
                    let _ = done_tx.send(());
                });
            if done_rx.recv_timeout(cap).is_err() {
                // Make the leak visible instead of silent: a wedged worker means
                // its captured closure, root, and all queued jobs stay alive.
                eprintln!(
                    "[fsio-worker] worker did not shut down within {cap:?}; leaking it \
                     (a job is likely wedged on a stalled/network-mounted vault)"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    // ── Serialization: jobs run strictly in arrival order ──
    #[test]
    fn jobs_run_in_submission_order() {
        let worker = FsioWorker::spawn_with_watchdog(Duration::from_secs(5));
        let order = Arc::new(Mutex::new(Vec::<usize>::new()));

        for i in 0..20 {
            let order = Arc::clone(&order);
            worker
                .submit(move || {
                    order.lock().unwrap().push(i);
                    Ok(())
                })
                .expect("job should succeed");
        }

        let recorded = order.lock().unwrap().clone();
        assert_eq!(
            recorded,
            (0..20).collect::<Vec<_>>(),
            "jobs must run in exact submission order"
        );
    }

    // ── Value-returning mutation ──
    #[test]
    fn submit_val_returns_the_value() {
        let worker = FsioWorker::spawn_with_watchdog(Duration::from_secs(5));
        let node: PathBuf = worker
            .submit_val(|| Ok(PathBuf::from("Notes/Welcome.md")))
            .expect("value should come back");
        assert_eq!(node, PathBuf::from("Notes/Welcome.md"));
    }

    // ── Error propagation ──
    #[test]
    fn submit_propagates_errors() {
        let worker = FsioWorker::spawn_with_watchdog(Duration::from_secs(5));
        let r = worker.submit(|| Err(VaultError::NotFound));
        assert!(matches!(r, Err(VaultError::NotFound)), "got {r:?}");
    }

    // ── Watchdog timeout ──
    #[test]
    fn watchdog_times_out_a_stalled_job() {
        // 50ms watchdog; the job sleeps 500ms, so it must time out.
        let worker = FsioWorker::spawn_with_watchdog(Duration::from_millis(50));
        let r = worker.submit(|| {
            std::thread::sleep(Duration::from_millis(500));
            Ok(())
        });
        assert!(
            matches!(r, Err(VaultError::Io(ref msg)) if msg.contains("watchdog")),
            "expected watchdog timeout error, got {r:?}"
        );
    }

    // ── Burst to the same path: last-write-wins ──
    #[test]
    fn burst_writes_to_same_file_last_write_wins() {
        let worker = FsioWorker::spawn_with_watchdog(Duration::from_secs(5));
        let dir = std::env::temp_dir().join(format!(
            "jasper_worker_burst_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("same.md");

        for i in 0..50u32 {
            let t = target.clone();
            worker
                .submit(move || {
                    std::fs::write(&t, i.to_string()).map_err(|e| VaultError::Io(e.to_string()))?;
                    Ok(())
                })
                .expect("burst write");
        }

        let content = std::fs::read_to_string(&target).unwrap();
        assert_eq!(content, "49", "last write should win: got {content}");
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── Drop cleanly stops the worker ──
    #[test]
    fn drop_stops_the_worker_thread() {
        let counter = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&counter);
        let worker = FsioWorker::spawn_with_watchdog(Duration::from_secs(5));
        worker
            .submit(move || {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .unwrap();
        drop(worker);
        // After drop the thread has exited; submitting through a dropped worker
        // isn't possible (tx is taken), but we can assert the counter advanced.
        assert_eq!(counter.load(Ordering::SeqCst), 1);
    }

    // ── Queue wait timeout when an earlier job stalls ──
    #[test]
    fn queue_wait_times_out_and_skips_abandoned_job() {
        let worker = FsioWorker::spawn_with_watchdog(Duration::from_millis(50));
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let handle1 = worker.tx.as_ref().unwrap().clone();
        let w1 = WorkerHandle {
            tx: handle1,
            watchdog: Duration::from_millis(50),
            running: Arc::clone(&worker.running),
        };
        let t1 = std::thread::spawn(move || {
            w1.submit(move || {
                let _ = entered_tx.send(());
                let _ = release_rx.recv_timeout(Duration::from_secs(2));
                Ok(())
            })
        });
        entered_rx.recv().unwrap();

        let second_ran = Arc::new(AtomicUsize::new(0));
        let second_ran_bg = Arc::clone(&second_ran);
        let start = std::time::Instant::now();
        let res = worker.submit(move || {
            second_ran_bg.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
        assert!(
            matches!(res, Err(VaultError::Io(ref msg)) if msg.contains("watchdog")),
            "expected queue watchdog timeout, got {res:?}"
        );
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "queue wait took too long: {:?}",
            start.elapsed()
        );

        let _ = release_tx.send(());
        let _ = t1.join().unwrap();
        // t1's submit returned at the watchdog, so the stalled job may still be
        // finishing; until it does, submits fail fast (see `is_wedged`).
        let idle_by = std::time::Instant::now() + Duration::from_secs(2);
        while worker.running.lock().unwrap().is_some() && std::time::Instant::now() < idle_by {
            std::thread::yield_now();
        }
        // Flush a third job to ensure the worker finished draining job 2.
        worker.submit(|| Ok(())).unwrap();
        assert_eq!(
            second_ran.load(Ordering::SeqCst),
            0,
            "abandoned second job must be skipped after queue timeout"
        );
    }

    // ── A wedged job makes later submits fail fast, then recovers ──
    #[test]
    fn submit_fails_fast_while_a_job_is_wedged() {
        let watchdog = Duration::from_millis(100);
        let worker = FsioWorker::spawn_with_watchdog(watchdog);
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let stuck = worker.submit(move || {
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
            Ok(())
        });
        assert!(matches!(stuck, Err(VaultError::Io(ref m)) if m.contains("watchdog")));

        // The stuck job is past the watchdog: four teardown-style flushes
        // must not each wait out a full watchdog in the queue.
        let start = std::time::Instant::now();
        for _ in 0..4 {
            assert!(worker.submit(|| Ok(())).is_err());
        }
        assert!(
            start.elapsed() < watchdog,
            "submits waited behind a wedged job: {:?}",
            start.elapsed()
        );

        // Once it finishes, the worker accepts work again.
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while is_wedged(&worker.running, watchdog) {
            assert!(std::time::Instant::now() < deadline, "never un-wedged");
            std::thread::sleep(Duration::from_millis(5));
        }
        worker
            .submit(|| Ok(()))
            .expect("worker recovers after the job ends");
    }

    // Local Mutex import alias to avoid pulling std::sync::Mutex into the test
    // module namespace twice (it's used for the order vector).
    use std::sync::Mutex;
}
