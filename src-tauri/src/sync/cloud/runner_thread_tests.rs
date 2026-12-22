use super::*;

// The loop's own pieces, each on its own.

#[test]
fn failures_back_off_for_longer_each_time_up_to_a_limit() {
    let waits: Vec<Duration> = (1..=8).map(backoff).collect();
    assert!(
        waits[0] >= BACKOFF_BASE && waits[0] < BACKOFF_BASE * 2,
        "{waits:?}"
    );
    // Each step is longer than the one before, up to the cap.
    assert!(
        waits[..6].windows(2).all(|pair| pair[0] < pair[1]),
        "{waits:?}"
    );
    assert!(
        waits.iter().all(|wait| *wait <= BACKOFF_MAX * 3 / 2),
        "{waits:?}"
    );
    assert!(
        waits[6] >= BACKOFF_MAX && waits[7] >= BACKOFF_MAX,
        "at the cap"
    );
}

#[test]
fn a_cycle_counts_as_touching_when_a_file_moved() {
    let idle = Outcome::Ran(engine::CycleReport::default());
    let report = engine::CycleReport {
        downloaded: 2,
        ..engine::CycleReport::default()
    };
    assert!(!report_touched(&idle));
    assert!(report_touched(&Outcome::Ran(report)));
    // No file moved, but the base did: losing that undoes a later deletion.
    assert!(report_touched(&Outcome::Ran(engine::CycleReport {
        agreed: 1,
        ..engine::CycleReport::default()
    })));
    assert!(!report_touched(&Outcome::Paused(state::PAUSE_EMPTY_VAULT)));
    assert!(!report_touched(&Outcome::Failed {
        message: "x".into(),
        transient: true
    }));
}

#[test]
fn the_mark_follows_the_log_and_the_base() {
    let mut state = SyncState::default();
    let before = mark(&state);
    assert_eq!(mark(&state), before, "nothing moved");
    state.log(10, "error", None, Some("boom".into()));
    assert_ne!(mark(&state), before, "a log line is worth saving");
    let before = mark(&state);
    state.log(20, "error", None, Some("boom".into()));
    assert_ne!(
        mark(&state),
        before,
        "the same line again is still a new failure"
    );
    let before = mark(&state);
    state.base.insert(
        "a.md".into(),
        state::BaseEntry {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
            hash: String::new(),
            mtime: 0,
            deleted: false,
            dev: "0000000000000001".into(),
            lsize: 0,
            lmtime: 0,
            synced_ms: 0,
            origin: None,
        },
    );
    assert_ne!(mark(&state), before, "a path was synced");
}

#[test]
fn what_the_thread_starts_with() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        matches!(load(dir.path()), Ok(None)),
        "never set up is not a failure"
    );
    let settings = SyncSettings::new(RemoteConfig::Git {
        url: "/tmp/repo.git".into(),
        branch: "main".into(),
        mirror: true,
    })
    .unwrap();
    state::save_config(dir.path(), &settings).unwrap();
    let Ok(Some((loaded, _))) = load(dir.path()) else {
        panic!("settings that were just saved should load");
    };
    assert_eq!(loaded, settings);
    std::fs::write(state::state_path(dir.path()), b"{nope").unwrap();
    assert!(load(dir.path()).is_err(), "a state that cannot be read");
    std::fs::write(state::config_path(dir.path()), b"{nope").unwrap();
    assert!(load(dir.path()).is_err(), "settings that cannot be read");
}
