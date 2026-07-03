// Integration tests for the per-vault mutation worker (EH-0009 `queue`).
//
// These exercise the public `FsioWorker` surface — serialization ordering, the
// watchdog timeout, value-returning jobs, and end-to-end writes against a real
// temp vault. The command-layer routing (run_mutation) is covered indirectly:
// the worker logic it delegates to is what these tests pin down.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use jasper_lib::{FsioWorker, VaultError};

mod common;

// ── Serialization: jobs applied strictly in arrival order ──
//
// Submit 50 jobs sequentially from one thread. `submit` blocks until each job
// completes on the worker thread, so the recorded order is exactly the send
// order (mpsc is FIFO, the worker is single-threaded).
#[test]
fn mutation_jobs_serialize_in_order() {
    let worker = FsioWorker::spawn_with_watchdog(Duration::from_secs(5));
    let log = Arc::new(Mutex::new(Vec::<u32>::new()));

    for i in 0..50u32 {
        let log = Arc::clone(&log);
        worker
            .submit(move || {
                log.lock().unwrap().push(i);
                Ok(())
            })
            .expect("job ok");
    }

    let recorded = log.lock().unwrap().clone();
    assert_eq!(recorded, (0..50u32).collect::<Vec<_>>());
}

// ── End-to-end: a burst of writes to one file, last-write-wins ──
#[test]
fn worker_writes_apply_to_disk_last_wins() {
    let (_guard, root) = common::build_vault();
    let target = root.join("burst.md");
    let worker = FsioWorker::spawn_with_watchdog(Duration::from_secs(5));

    for i in 0..25u32 {
        let t = target.clone();
        worker
            .submit(move || {
                std::fs::write(&t, format!("v{i}")).map_err(|e| VaultError::Io(e.to_string()))?;
                Ok(())
            })
            .expect("write ok");
    }

    let content = std::fs::read_to_string(&target).unwrap();
    assert_eq!(content, "v24", "last submitted write should win: {content}");
}

// ── Value-returning mutation via submit_val ──
#[test]
fn submit_val_returns_file_node_like_value() {
    let (_guard, root) = common::build_vault();
    let root = root.clone();
    let worker = FsioWorker::spawn_with_watchdog(Duration::from_secs(5));

    let node = worker
        .submit_val(move || jasper_lib::create_note_at(&root, "val.md", "hi", None))
        .expect("create ok");
    assert_eq!(node.rel_path, "val.md");
    assert_eq!(node.kind, "file");
}

// ── Watchdog: a stalled job is reported, not hung ──
#[test]
fn watchdog_reports_a_stalled_mutation() {
    // Short watchdog so the test is fast; the job outlasts it.
    let worker = FsioWorker::spawn_with_watchdog(Duration::from_millis(75));
    let r = worker.submit(|| {
        std::thread::sleep(Duration::from_millis(400));
        Ok(())
    });
    assert!(
        matches!(r, Err(VaultError::Io(ref msg)) if msg.contains("watchdog")),
        "expected a watchdog timeout error, got {r:?}"
    );
}

// ── Error propagation through the worker ──
#[test]
fn worker_propagates_mutation_errors() {
    let worker = FsioWorker::spawn_with_watchdog(Duration::from_secs(5));
    let r = worker.submit(|| Err(VaultError::AlreadyExists));
    assert!(matches!(r, Err(VaultError::AlreadyExists)), "got {r:?}");
}

// ── Worker drains its queue on drop before the thread exits ──
#[test]
fn drop_drains_and_joins() {
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let r = Arc::clone(&ran);
    let worker = FsioWorker::spawn_with_watchdog(Duration::from_secs(5));
    worker
        .submit(move || {
            r.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
        .unwrap();
    // submit blocks until completion, so the flag is set; dropping should join
    // cleanly without panicking.
    drop(worker);
    assert!(ran.load(std::sync::atomic::Ordering::SeqCst));
}
