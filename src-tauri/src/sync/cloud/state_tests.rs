use super::super::tables::TableEntry;
use super::*;

fn git(url: &str) -> RemoteConfig {
    RemoteConfig::Git {
        url: url.to_owned(),
        branch: "main".into(),
        mirror: true,
    }
}

fn webdav(url: &str) -> RemoteConfig {
    RemoteConfig::WebDav {
        url: url.to_owned(),
        username: String::new(),
    }
}

fn normalized(mut remote: RemoteConfig) -> RemoteConfig {
    remote.normalize().expect("should be accepted");
    remote
}

#[test]
fn git_addresses_that_are_accepted() {
    for url in [
        "https://github.com/user/private-notes.git",
        "ssh://git@github.com/user/notes.git",
        "git@github.com:user/notes.git",
        "file:///srv/git/notes.git",
        "/srv/git/notes.git",
        "C:/Users/me/notes.git",
        "C:\\Users\\me\\notes.git",
        // A local path may contain spaces; a URL may not.
        "/srv/my repo/notes.git",
    ] {
        assert_eq!(normalized(git(url)).url(), url, "{url}");
    }
    // Surrounding whitespace and a trailing slash are trimmed.
    assert_eq!(
        normalized(git("  https://github.com/u/r.git/ ")).url(),
        "https://github.com/u/r.git"
    );
}

#[test]
fn git_addresses_that_are_refused() {
    for url in [
        "",
        "   ",
        "git://github.com/u/r.git",
        "http://github.com/u/r.git",
        "ext::sh -c hostname",
        "fd::/dev/tcp/host/80",
        "-rf",
        "notes.git",
        "relative/notes.git",
        "github.com:u/r.git",
        "https://user:token@github.com/u/r.git",
        "https://github.com/u/r repo.git",
        "https://github.com/u/r\n.git",
    ] {
        assert!(git(url).normalize().is_err(), "{url:?} must be refused");
    }
    assert!(git(&format!("/{}", "a".repeat(MAX_URL_LEN)))
        .normalize()
        .is_err());
}

#[test]
fn branch_names_cannot_be_mistaken_for_options_or_revisions() {
    for good in [
        "main",
        "master",
        "release/2026",
        "feature/a-b_c",
        "refs/heads/main",
    ] {
        let mut remote = git("https://github.com/u/r.git");
        if let RemoteConfig::Git { branch, .. } = &mut remote {
            *branch = good.to_owned();
        }
        let normalized = normalized(remote);
        assert_eq!(normalized.url(), "https://github.com/u/r.git");
        let RemoteConfig::Git { branch, .. } = normalized else {
            panic!("git")
        };
        assert_eq!(branch, good.trim_start_matches("refs/heads/"));
    }
    for bad in [
        "", "  ", "@", "-x", "a..b", "a b", "x.lock", "@{1", "/a", "a/", "a.", "a//b", "a~1", "a^",
        "a:b", "a?b", "a*b", "a[b", "a\\b",
    ] {
        let mut remote = git("https://github.com/u/r.git");
        if let RemoteConfig::Git { branch, .. } = &mut remote {
            *branch = bad.to_owned();
        }
        assert!(
            remote.normalize().is_err(),
            "branch {bad:?} must be refused"
        );
    }
}

#[test]
fn webdav_addresses() {
    let ok = normalized(webdav(
        "https://cloud.example.com/remote.php/dav/files/me/Jasper/",
    ));
    assert_eq!(
        ok.url(),
        "https://cloud.example.com/remote.php/dav/files/me/Jasper"
    );
    assert_eq!(ok.label(), "Jasper");
    for url in [
        "http://127.0.0.1:8080/dav",
        "http://localhost:8080/",
        "http://[::1]:8080/dav",
    ] {
        assert!(webdav(url).normalize().is_ok(), "{url} (loopback http)");
        assert!(!normalized(webdav(url)).is_plain_http(), "{url}");
    }
    for url in [
        "",
        "http://cloud.example.com/dav",
        "https://user:secret@cloud.example.com/dav",
        "https://user@cloud.example.com/dav",
        "https://cloud.example.com/dav?token=x",
        "https://cloud.example.com/dav#frag",
        "ftp://cloud.example.com/dav",
        "not a url",
        "https:///dav",
        "https://[::1",
        "-x",
    ] {
        assert!(webdav(url).normalize().is_err(), "{url:?} must be refused");
    }
    assert!(!normalized(webdav("https://cloud.example.com/dav")).is_plain_http());
}

#[test]
fn remote_labels_and_kinds() {
    assert_eq!(
        normalized(git("git@github.com:user/notes.git")).label(),
        "notes"
    );
    assert_eq!(normalized(webdav("https://host/")).label(), "host");
    assert_eq!(git("x").kind(), "git");
    assert_eq!(webdav("x").kind(), "webdav");
}

#[test]
fn new_settings_get_a_device_id_and_defaults() {
    let s = SyncSettings::new(git("/tmp/nope/repo.git")).unwrap();
    assert!(is_device_id(&s.device_id));
    assert_eq!(s.conflict, ConflictPolicy::Merge);
    assert_eq!((s.max_file_mb, s.history_days, s.poll_secs), (100, 90, 30));
    assert!(!s.paused && s.pause_reason.is_none());
    assert!(SyncSettings::new(git("git://x/y")).is_err());
}

#[test]
fn settings_are_clamped_to_sane_ranges() {
    let mut s = SyncSettings::new(git("/tmp/nope/repo.git")).unwrap();
    s.max_file_mb = 100_000;
    s.history_days = 99_999;
    s.poll_secs = 1;
    s.device_name = "   ".into();
    s.filter.excluded_folders = ["Templates", "bad/../x"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    s.normalize().unwrap();
    assert_eq!(
        s.max_file_mb, 100,
        "cannot exceed the vault binary read cap"
    );
    assert_eq!(s.history_days, 3650);
    assert_eq!(s.poll_secs, 5);
    assert_eq!(s.device_name, "Jasper");
    assert_eq!(s.filter.excluded_folders.len(), 1);

    s.max_file_mb = 0;
    s.history_days = 0;
    s.poll_secs = 999_999;
    s.device_name = "d".repeat(MAX_DEVICE_NAME + 5);
    s.normalize().unwrap();
    assert_eq!((s.max_file_mb, s.history_days, s.poll_secs), (1, 0, 600));
    assert_eq!(
        s.device_name, "Jasper",
        "an over-long name falls back to the default"
    );

    // A reason without a pause is meaningless.
    s.pause_reason = Some("stale".into());
    s.normalize().unwrap();
    assert!(s.pause_reason.is_none());

    s.device_id = "NOT HEX".into();
    assert!(s.normalize().is_err());
}

#[test]
fn config_file_round_trip_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(load_config(dir.path()).unwrap(), None);
    let s = SyncSettings::new(webdav("http://127.0.0.1:8080/dav")).unwrap();
    save_config(dir.path(), &s).unwrap();
    assert_eq!(load_config(dir.path()).unwrap(), Some(s));

    std::fs::write(config_path(dir.path()), "{not json").unwrap();
    assert!(matches!(
        load_config(dir.path()),
        Err(StateError::Corrupt("config", _))
    ));
    // A corrupt config must never read as "not set up": that would make the
    // engine treat a long-synced vault as a brand-new device.

    std::fs::write(
        config_path(dir.path()),
        vec![b' '; MAX_CONFIG_BYTES as usize + 1],
    )
    .unwrap();
    assert!(matches!(
        load_config(dir.path()),
        Err(StateError::Corrupt("config", _))
    ));

    std::fs::write(config_path(dir.path()), br#"{"kind":"ftp"}"#).unwrap();
    assert!(matches!(
        load_config(dir.path()),
        Err(StateError::Corrupt("config", _))
    ));
}

#[test]
fn state_file_round_trip_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(load_state(dir.path()).unwrap(), SyncState::default());
    let mut state = SyncState::default();
    state.base.insert(
        "a.md".into(),
        base_entry("01ARZ3NDEKTSV4RRFFQ69G5FAV", false),
    );
    state.mine.insert(
        "b.md".into(),
        TableEntry {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
            hash: "a".repeat(64),
            mtime: 3,
            deleted: false,
        },
    );
    state.joined = true;
    state.log(10, "synced", None, None);
    save_state(dir.path(), &state).unwrap();
    assert_eq!(load_state(dir.path()).unwrap(), state);

    std::fs::write(state_path(dir.path()), "[[[[").unwrap();
    assert!(matches!(
        load_state(dir.path()),
        Err(StateError::Corrupt("state", _))
    ));
}

fn base_entry(id: &str, deleted: bool) -> BaseEntry {
    BaseEntry {
        id: id.to_owned(),
        hash: if deleted {
            String::new()
        } else {
            "a".repeat(64)
        },
        mtime: 1,
        deleted,
        dev: "0123456789abcdef".into(),
        lsize: 1,
        lmtime: 1,
        synced_ms: 1,
        origin: None,
    }
}

#[test]
fn state_is_sanitized_on_load() {
    let mut state = SyncState::default();
    state.base.insert(
        ".jasper/plugins/x/main.js".into(),
        base_entry("01ARZ3NDEKTSV4RRFFQ69G5FAV", false),
    );
    state.base.insert(
        "ok.md".into(),
        base_entry("01ARZ3NDEKTSV4RRFFQ69G5FAV", false),
    );
    state
        .base
        .insert("bad-id.md".into(), base_entry("nope", false));
    let mut bad_dev = base_entry("01ARZ3NDEKTSV4RRFFQ69G5FAV", false);
    bad_dev.dev = "../../etc".into();
    state.base.insert("bad-dev.md".into(), bad_dev);
    state.mine.insert(
        "ok2.md".into(),
        TableEntry {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
            hash: "a".repeat(64),
            mtime: 0,
            deleted: false,
        },
    );
    // A tombstone that claims a hash, or a live entry without one.
    state.mine.insert(
        "x.md".into(),
        TableEntry {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
            hash: "a".repeat(64),
            mtime: 0,
            deleted: true,
        },
    );
    state.mine.insert(
        ".hidden.md".into(),
        TableEntry {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
            hash: String::new(),
            mtime: 0,
            deleted: true,
        },
    );
    state.sanitize();
    assert_eq!(state.base.keys().collect::<Vec<_>>(), vec!["ok.md"]);
    assert_eq!(state.mine.keys().collect::<Vec<_>>(), vec!["ok2.md"]);
}

#[test]
fn log_dedupes_truncates_and_stays_bounded() {
    let mut state = SyncState::default();
    state.log(1, "downloaded", Some("a.md"), None);
    state.log(2, "downloaded", Some("a.md"), None);
    state.log(3, "download-failed", Some("a.md"), None);
    state.log(4, "downloaded", Some("b.md"), None);
    assert_eq!(state.log.len(), 3, "only exact repeats collapse");
    assert_eq!(
        state.log.front().unwrap().ts,
        2,
        "a repeat refreshes the timestamp"
    );
    assert!(
        state.log.front().unwrap().path.as_deref() == Some("a.md")
            && !state.log.front().unwrap().error
    );
    assert!(
        state.log.get(1).unwrap().error,
        "a failed action is an error line"
    );

    state.log(5, "error", None, Some("x".repeat(1_000)));
    assert!(state.log.back().unwrap().error);
    assert_eq!(
        state
            .log
            .back()
            .unwrap()
            .detail
            .as_deref()
            .map(str::chars)
            .map(|c| c.count()),
        Some(300)
    );
    // Compared as it is kept: a long error repeats like a short one.
    let lines = state.log.len();
    state.log(6, "error", None, Some("x".repeat(1_000)));
    assert_eq!(state.log.len(), lines);

    for i in 0..(MAX_LOG_ENTRIES + 25) {
        state.log(i as u64, "synced", None, Some(format!("entry {i}")));
    }
    assert_eq!(state.log.len(), MAX_LOG_ENTRIES);
    // 4 earlier entries + 25 of the numbered ones were pushed out.
    assert_eq!(
        state.log.front().unwrap().detail.as_deref(),
        Some("entry 25")
    );
    assert_eq!(
        state.log.get(1).unwrap().detail.as_deref(),
        Some("entry 26")
    );
}

#[test]
fn an_approval_covers_one_guard_and_expires() {
    let state = SyncState {
        approved: Some(Approval {
            guard: PAUSE_EMPTY_VAULT.into(),
            until_ms: 1_000,
        }),
        ..SyncState::default()
    };
    assert!(state.approves(PAUSE_EMPTY_VAULT, 999));
    assert!(
        !state.approves(PAUSE_EMPTY_VAULT, 1_000),
        "expires at the deadline"
    );
    assert!(
        !state.approves(PAUSE_MASS_DELETION, 999),
        "other guards still trip"
    );
}

#[test]
fn unknown_pause_reasons_fall_back_to_error() {
    let mut s = SyncSettings::new(git("/tmp/nope/repo.git")).unwrap();
    s.paused = true;
    s.pause_reason = Some("whatever an older build wrote".into());
    s.normalize().unwrap();
    assert_eq!(s.pause_reason.as_deref(), Some(PAUSE_ERROR));
    assert!([
        PAUSE_USER,
        PAUSE_EMPTY_VAULT,
        PAUSE_MASS_DELETION,
        PAUSE_ERROR
    ]
    .iter()
    .all(|r| PAUSE_REASONS.contains(r)));
}

#[test]
fn the_wire_shape_the_settings_panel_sends() {
    // The panel builds these objects itself, so their tags are the contract.
    let git: RemoteConfig = serde_json::from_str(
        r#"{"kind":"git","url":"https://example.com/notes.git","branch":"main","mirror":false}"#,
    )
    .unwrap();
    assert!(matches!(git, RemoteConfig::Git { mirror: false, .. }));
    let dav: RemoteConfig = serde_json::from_str(
        r#"{"kind":"web-dav","url":"https://example.com/dav","username":"alice"}"#,
    )
    .unwrap();
    assert_eq!(dav.kind(), "webdav");
    let filter: SyncFilter = serde_json::from_str(
        r#"{"excluded_folders":["Private/"],"types":{"image":true,"audio":true,"video":true,"pdf":true,"other":false}}"#,
    )
    .unwrap();
    assert_eq!(filter.excluded_folders.len(), 1);
    assert!(filter.types.image && !filter.types.other);
    assert_eq!(
        serde_json::to_string(&ConflictPolicy::ConflictFile).unwrap(),
        r#""conflict-file""#
    );
}

#[test]
fn a_count_adds_to_the_line_before_it_and_never_replaces_it() {
    let mut state = SyncState::default();
    state.log_count(1, "uploaded", 5);
    state.log_count(2, "uploaded", 1);
    assert_eq!(state.log.len(), 1);
    let last = state.log.back().unwrap();
    assert_eq!((last.count, last.ts), (Some(6), 2));
    state.log_count(3, "downloaded", 2);
    state.log_count(4, "uploaded", 3);
    let counts: Vec<_> = state.log.iter().map(|e| e.count).collect();
    assert_eq!(counts, [Some(6), Some(2), Some(3)]);
}
