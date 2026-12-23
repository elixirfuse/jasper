use super::super::state::{self, RemoteConfig, SyncSettings};
use super::*;

// What a session sees without a thread running, and what the status says.

/// The published status, without a thread: what the UI makes of each state.
#[test]
fn the_status_names_the_state_the_sync_is_in() {
    let shared = Shared::default();
    assert_eq!(shared.status().phase, "off", "nothing is set up");
    let settings = SyncSettings::new(RemoteConfig::Git {
        url: "/tmp/repo.git".into(),
        branch: "main".into(),
        mirror: true,
    })
    .unwrap();
    *shared.settings.lock().unwrap() = Some(settings);
    assert_eq!(shared.status().phase, "idle");
    shared.busy.store(true, Ordering::SeqCst);
    assert_eq!(shared.status().phase, "syncing");
    shared.busy.store(false, Ordering::SeqCst);
    shared.paused.store(true, Ordering::SeqCst);
    assert_eq!(shared.status().phase, "paused");
    *shared.last_error.lock().unwrap() = Some("offline".into());
    assert_eq!(
        shared.status().phase,
        "paused",
        "a pause outranks an old error"
    );
    shared.paused.store(false, Ordering::SeqCst);
    assert_eq!(shared.status().phase, "error");
}

#[test]
fn a_vault_with_no_thread_reports_nothing_running() {
    let slots = SyncSlots::default();
    assert_eq!(slots.status().phase, "off");
    assert!(slots.store().is_none());
    assert!(slots.devices().is_empty());
    assert!(slots.dir().is_none());
    // Saying something to no thread is not an error.
    slots.now();
    slots.pause(true);
    slots.approve(state::PAUSE_MASS_DELETION);
    slots.changed(&["notes/a.md"]);
}

// Threads, without a vault: `launch` runs any body the way `start` runs the
// loop, so the order threads leave and arrive in can be watched.

/// A body that notes when it started and ended, and stays until stopped.
fn body(
    events: &Arc<Mutex<Vec<&'static str>>>,
    started: &'static str,
    ended: &'static str,
    linger: Duration,
) -> impl FnOnce(Parts) + Send + 'static {
    let events = Arc::clone(events);
    move |parts: Parts| {
        events.lock().unwrap().push(started);
        while !parts.stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        // What a cycle in flight costs: the thread is told to stop and is
        // still busy, then saves its state on the way out.
        std::thread::sleep(linger);
        events.lock().unwrap().push(ended);
    }
}

fn wait_for(events: &Arc<Mutex<Vec<&'static str>>>, wanted: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !events.lock().unwrap().contains(&wanted) {
        assert!(Instant::now() < deadline, "never saw {wanted}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Switching remotes deletes the old state between a stop and a start. The
/// old thread saves its state as it leaves, so it must have left first.
#[test]
fn stopping_and_waiting_returns_only_once_the_thread_has_left() {
    let slots = SyncSlots::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    slots.launch(
        PathBuf::from("a"),
        body(&events, "start", "end", Duration::from_millis(150)),
    );
    wait_for(&events, "start");
    slots.stop_and_wait();
    assert_eq!(*events.lock().unwrap(), ["start", "end"]);
    assert!(slots.dir().is_none());
    // Nothing left to wait for: a second call returns at once.
    slots.stop_and_wait();
}

/// A vault never has two cycles at once: the next thread reads the state
/// only after the one before it has saved and gone.
#[test]
fn a_new_thread_waits_for_the_one_before_it() {
    let slots = SyncSlots::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    slots.launch(
        PathBuf::from("a"),
        body(
            &events,
            "first start",
            "first end",
            Duration::from_millis(150),
        ),
    );
    wait_for(&events, "first start");
    // Starting does not wait: the caller may be a window opening a vault.
    let asked = Instant::now();
    slots.launch(
        PathBuf::from("b"),
        body(&events, "second start", "second end", Duration::ZERO),
    );
    assert!(asked.elapsed() < Duration::from_millis(100), "start waited");
    assert_eq!(slots.dir(), Some(PathBuf::from("b")));
    wait_for(&events, "second start");
    slots.stop_and_wait();
    assert_eq!(
        *events.lock().unwrap(),
        ["first start", "first end", "second start", "second end"]
    );
}

/// The watcher reports every write, the app's own settings files included.
/// Only a file that syncs is a reason to look at the vault.
#[test]
fn only_a_file_that_syncs_wakes_the_thread() {
    let slots = SyncSlots::default();
    let (seen, changes) = std::sync::mpsc::channel();
    slots.launch(PathBuf::from("a"), move |parts: Parts| {
        while let Ok(message) = parts.receiver.recv_timeout(Duration::from_secs(10)) {
            match message {
                Message::Changed => seen.send(()).unwrap(),
                Message::Stop => break,
                _ => {}
            }
        }
    });
    slots.changed(&[".jasper/workspace.json", ".obsidian/app.json"]);
    slots.changed(&["jasper-sync/devices/a.json"]);
    assert!(
        changes.recv_timeout(Duration::from_millis(200)).is_err(),
        "a settings file woke the sync"
    );
    slots.changed(&[".jasper/workspace.json", "notes/a.md"]);
    assert!(changes.recv_timeout(Duration::from_secs(10)).is_ok());
    slots.stop_and_wait();
}

/// A cycle can last minutes, and the thread reads nothing until it ends.
/// What the user asks for meanwhile must not be crowded out by edits.
#[test]
fn a_pause_arrives_however_many_changes_came_before_it() {
    let slots = SyncSlots::default();
    let (cycle_ends, wait) = std::sync::mpsc::channel::<()>();
    let (seen, said) = std::sync::mpsc::channel();
    slots.launch(PathBuf::from("a"), move |parts: Parts| {
        wait.recv().unwrap();
        while let Ok(message) = parts.receiver.recv_timeout(Duration::from_secs(10)) {
            match message {
                Message::Changed => seen.send("changed").unwrap(),
                Message::Pause(true) => seen.send("pause").unwrap(),
                Message::Stop => break,
                _ => {}
            }
        }
    });
    for _ in 0..100 {
        slots.changed(&["notes/a.md"]);
    }
    slots.pause(true);
    cycle_ends.send(()).unwrap();
    let next = || said.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!([next(), next()], ["changed", "pause"]);
    // And the next change is news again.
    slots.changed(&["notes/a.md"]);
    assert_eq!(next(), "changed");
    slots.stop_and_wait();
}

/// The echo of a download is not news; the edit made right after it is.
#[test]
fn a_file_sync_wrote_is_passed_over_once_and_not_for_a_minute() {
    let slots = SyncSlots::default();
    let (seen, changes) = std::sync::mpsc::channel();
    let (ready, is_ready) = std::sync::mpsc::channel();
    slots.launch(PathBuf::from("a"), move |parts: Parts| {
        let written = ("notes/a.md".to_owned(), Instant::now());
        parts.own.lock().unwrap().push(written);
        ready.send(()).unwrap();
        while let Ok(message) = parts.receiver.recv_timeout(Duration::from_secs(10)) {
            match message {
                Message::Changed => seen.send(()).unwrap(),
                Message::Stop => break,
                _ => {}
            }
        }
    });
    is_ready.recv().unwrap();
    // One write can be reported as created and modified in one go.
    slots.changed(&["notes/a.md", "notes/a.md"]);
    assert!(changes.recv_timeout(Duration::from_millis(200)).is_err());
    slots.changed(&["notes/a.md"]);
    assert!(changes.recv_timeout(Duration::from_secs(10)).is_ok());
    slots.stop_and_wait();
}
