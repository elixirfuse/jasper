use std::collections::BTreeMap;

use super::super::io::direct::DirectIo;
use super::super::keys::SyncFilter;
use super::super::ulid;
use super::*;

const A: &str = "0123456789abcdef";
const B: &str = "fedcba9876543210";
const NOW: u64 = 10_000_000;

fn stat(rel: &str, size: u64, mtime: u64) -> LocalStat {
    LocalStat {
        rel: rel.into(),
        size,
        mtime_ms: mtime,
    }
}

fn base(id: &str) -> BaseEntry {
    BaseEntry {
        id: id.into(),
        hash: hash_hex(b"base"),
        mtime: 10,
        deleted: false,
        dev: A.into(),
        lsize: 4,
        lmtime: 10,
        synced_ms: 0,
        origin: None,
    }
}

fn remote(id: &str) -> RemoteEntry {
    RemoteEntry {
        id: id.into(),
        hash: hash_hex(b"remote"),
        mtime: 20,
        deleted: false,
        dev: B.into(),
    }
}

fn merge_of(id: &str) -> Action {
    Action::Merge {
        base: Origin {
            id: id.into(),
            dev: A.into(),
            hash: hash_hex(b"base"),
        },
    }
}

fn changed(mtime: u64) -> Local {
    Local::Changed {
        stat: stat("a.md", 5, mtime),
        hash: None,
    }
}

#[test]
fn classify_reads_a_file_only_when_it_could_have_changed() {
    assert_eq!(classify(None, None, 100, NOW, false), Local::Missing);
    // Gone, with a live base: deleted here.
    assert_eq!(
        classify(None, Some(&base("v1")), 100, NOW, false),
        Local::Missing
    );
    // Same size and time as when last synced: unchanged, never read.
    let b = base("v1");
    let same = stat("a.md", b.lsize, b.lmtime);
    assert_eq!(
        classify(Some(&same), Some(&b), 100, NOW, false),
        Local::Unchanged
    );
    // A resurrected file is a change even at the same size and time.
    let mut tomb = base("v1");
    tomb.deleted = true;
    let changed = Local::Changed {
        stat: same.clone(),
        hash: None,
    };
    assert_eq!(classify(Some(&same), Some(&tomb), 100, NOW, false), changed);
    // Never synced.
    assert_eq!(classify(Some(&same), None, 100, NOW, false), changed);
}

#[test]
fn classify_leaves_alone_what_is_being_written_or_too_large() {
    let old = stat("a.md", 5, NOW - 60_000);
    assert_eq!(
        classify(Some(&old), None, 100, NOW, false),
        changed(NOW - 60_000)
    );
    for mtime in [NOW, NOW - 1, NOW - FLUX_WINDOW_MS + 1] {
        assert_eq!(
            classify(Some(&stat("a.md", 5, mtime)), None, 100, NOW, false),
            Local::InFlux,
            "{mtime}"
        );
    }
    // Still "now" even when the user asked for a sync right away.
    assert_eq!(
        classify(Some(&stat("a.md", 5, NOW)), None, 100, NOW, true),
        Local::InFlux
    );
    // A clock ahead of this device's is not a file in flux.
    assert_eq!(
        classify(
            Some(&stat("a.md", 5, NOW + 3_600_000)),
            None,
            100,
            NOW,
            false
        ),
        changed(NOW + 3_600_000)
    );
    assert_eq!(
        classify(Some(&stat("a.md", 101, 1)), None, 100, NOW, false),
        Local::TooLarge { size: 101 }
    );
}

#[test]
fn classify_throttles_a_file_that_changed_right_after_a_sync() {
    let mut b = base("v1");
    b.synced_ms = NOW - 2_000;
    // Small file: a 10 second wait.
    assert_eq!(
        classify(
            Some(&stat("a.md", 5, NOW - 60_000)),
            Some(&b),
            100,
            NOW,
            false
        ),
        Local::Held
    );
    assert_eq!(
        classify(
            Some(&stat("a.md", 5, NOW - 60_000)),
            Some(&b),
            100,
            NOW,
            true
        ),
        changed(NOW - 60_000),
        "forced"
    );
    // Deleting it right after a sync waits too.
    assert_eq!(classify(None, Some(&b), 100, NOW, false), Local::Held);
    b.synced_ms = NOW - 10_000;
    assert_eq!(
        classify(
            Some(&stat("a.md", 5, NOW - 60_000)),
            Some(&b),
            100,
            NOW,
            false
        ),
        changed(NOW - 60_000)
    );
    // Synced while the clock was days ahead: that is not a moment ago.
    b.synced_ms = NOW + 3 * 24 * 60 * 60 * 1000;
    let edited = stat("a.md", 5, NOW - 60_000);
    assert_eq!(
        classify(Some(&edited), Some(&b), 100, NOW, false),
        changed(NOW - 60_000)
    );
    assert_eq!(classify(None, Some(&b), 100, NOW, false), Local::Missing);
    // A big file waits 30 seconds.
    b.synced_ms = NOW - 25_000;
    assert_eq!(
        classify(
            Some(&stat("a.md", 500_000, NOW - 60_000)),
            Some(&b),
            100_000_000,
            NOW,
            false
        ),
        Local::Held
    );
}

#[test]
fn when_the_remote_did_not_change_the_local_file_decides() {
    let b = base("v1");
    let t = remote("v1");
    assert_eq!(
        decide("a.md", &Local::Unchanged, Some(&b), Some(&t)),
        Action::Nothing
    );
    assert_eq!(
        decide("a.md", &Local::Missing, Some(&b), Some(&t)),
        Action::Tombstone { prev: "v1".into() }
    );
    assert_eq!(
        decide("a.md", &changed(5), Some(&b), Some(&t)),
        Action::Upload {
            prev: Some("v1".into()),
            prev_path: None
        }
    );
    assert_eq!(decide("a.md", &Local::Missing, None, None), Action::Nothing);
    assert_eq!(
        decide("a.md", &changed(5), None, None),
        Action::Upload {
            prev: None,
            prev_path: None
        }
    );
    // Nothing is done about a file that could not be read.
    assert_eq!(
        decide("a.md", &Local::Unreadable("x".into()), None, None),
        Action::Nothing
    );
    assert_eq!(
        decide("a.md", &Local::TooLarge { size: 9 }, None, None),
        Action::Nothing
    );
}

#[test]
fn a_remote_change_is_taken_when_the_local_file_did_not_change() {
    let b = base("v1");
    let r = remote("v2");
    assert_eq!(
        decide("a.md", &Local::Unchanged, Some(&b), Some(&r)),
        Action::Download
    );
    // No base yet (a new device): the remote version arrives.
    assert_eq!(
        decide("a.md", &Local::Unchanged, None, Some(&r)),
        Action::Download
    );
    // Deleted here while it was edited there: the edit wins.
    assert_eq!(
        decide("a.md", &Local::Missing, Some(&b), Some(&r)),
        Action::Download
    );
}

#[test]
fn a_remote_deletion_removes_an_untouched_file_but_not_an_edited_one() {
    let b = base("v1");
    let mut gone = remote("v2");
    gone.deleted = true;
    gone.hash.clear();
    assert_eq!(
        decide("a.md", &Local::Unchanged, Some(&b), Some(&gone)),
        Action::DeleteLocal
    );
    assert_eq!(
        decide("a.md", &Local::Missing, Some(&b), Some(&gone)),
        Action::Agree
    );
    assert_eq!(
        decide("a.md", &changed(5), Some(&b), Some(&gone)),
        Action::Upload {
            prev: Some("v2".into()),
            prev_path: None
        },
        "a local edit brings the file back"
    );
    // Deleted on both devices at once.
    let mut mine = base("v2");
    mine.deleted = true;
    assert_eq!(
        decide("a.md", &Local::Missing, Some(&mine), Some(&gone)),
        Action::Nothing
    );
}

#[test]
fn both_changed_merges_markdown_and_falls_back_elsewhere() {
    let b = base("v1");
    let r = remote("v2");
    assert_eq!(
        decide("a.md", &changed(5), Some(&b), Some(&r)),
        merge_of("v1")
    );
    // Same text on both sides: nothing to transfer.
    let same = Local::Changed {
        stat: stat("a.md", 5, 5),
        hash: Some(r.hash.clone()),
    };
    assert_eq!(decide("a.md", &same, Some(&b), Some(&r)), Action::Agree);
    // Not Markdown, or no earlier version to merge against.
    assert_eq!(
        decide("a.png", &changed(5), Some(&b), Some(&r)),
        Action::BothChanged
    );
    assert_eq!(
        decide("a.canvas", &changed(5), Some(&b), Some(&r)),
        Action::BothChanged
    );
    assert_eq!(
        decide("a.md", &changed(5), None, Some(&r)),
        Action::BothChanged
    );
    let mut tomb = base("v1");
    tomb.deleted = true;
    assert_eq!(
        decide("a.md", &changed(5), Some(&tomb), Some(&r)),
        Action::BothChanged
    );
}

#[test]
fn a_remote_that_lost_everything_gets_the_local_copy_back() {
    let b = base("v1");
    // The remote was wiped or replaced: every base entry is now unbacked.
    assert_eq!(
        decide("a.md", &Local::Unchanged, Some(&b), None),
        Action::Upload {
            prev: None,
            prev_path: None
        }
    );
    assert_eq!(
        decide("a.md", &Local::Missing, Some(&b), None),
        Action::Nothing
    );
}

fn dir() -> (tempfile::TempDir, DirectIo) {
    let tmp = tempfile::tempdir().unwrap();
    let io = DirectIo::new(tmp.path(), "Notes");
    (tmp, io)
}

fn base_map(entries: &[(&str, &str, &str, bool)]) -> BTreeMap<String, BaseEntry> {
    entries
        .iter()
        .map(|(path, id, content, deleted)| {
            (
                path.to_string(),
                BaseEntry {
                    id: id.to_string(),
                    hash: hash_hex(content.as_bytes()),
                    mtime: 1,
                    deleted: *deleted,
                    dev: A.into(),
                    lsize: content.len() as u64,
                    lmtime: 1,
                    synced_ms: 0,
                    origin: None,
                },
            )
        })
        .collect()
}

fn put(io: &DirectIo, rel: &str, text: &str, age_ms: u64) {
    let mtime = ulid::now_ms().unwrap() - age_ms;
    io.put(rel, text.as_bytes(), Some(mtime)).unwrap();
}

/// `build` with the limits every planner test uses.
fn plan_for(
    io: &DirectIo,
    filter: &SyncFilter,
    base: &BTreeMap<String, BaseEntry>,
    view: &RemoteView,
    scan: &[LocalStat],
) -> Plan {
    build(&PlanInput {
        io,
        filter,
        base,
        remote: view,
        scan,
        max_bytes: 1 << 20,
        now_ms: ulid::now_ms().unwrap(),
        forced: false,
    })
}

fn item<'a>(plan: &'a Plan, path: &str) -> Option<&'a Planned> {
    plan.items.iter().find(|i| i.path == path)
}

#[test]
fn building_a_plan_freezes_filtered_paths_and_reads_only_what_it_must() {
    let (_tmp, io) = dir();
    put(&io, "a.md", "local", 60_000);
    put(&io, "Templates/t.md", "tmpl", 60_000);
    std::fs::create_dir_all(io.root.join(".jasper")).unwrap();
    put(&io, ".hidden.md", "secret", 60_000);

    let mut filter = SyncFilter::default();
    filter.excluded_folders.insert("templates".into());
    let base = base_map(&[
        (
            "Templates/t.md",
            "01ARZ3NDEKTSV4RRFFQ69G5FAV",
            "tmpl",
            false,
        ),
        ("a.md", "01ARZ3NDEKTSV4RRFFQ69G5FAV", "older", false),
    ]);
    let mut view = RemoteView::default();
    view.entries
        .insert("a.md".into(), remote("01ARZ3NDEKTSV4RRFFQ69G5FAW"));
    view.entries.insert(
        ".jasper/plugins/evil.js".into(),
        remote("01ARZ3NDEKTSV4RRFFQ69G5FAW"),
    );
    let scan = io.scan(&filter).unwrap();
    assert_eq!(
        scan.iter().map(|s| s.rel.as_str()).collect::<Vec<_>>(),
        ["a.md"],
        "the scan already skips excluded folders"
    );

    // A base entry (or a remote entry) for a path the filter no longer allows
    // is still in the union the plan walks: it must be skipped there too.
    let plan = plan_for(&io, &filter, &base, &view, &scan);
    let paths: Vec<&str> = plan.items.iter().map(|i| i.path.as_str()).collect();
    assert_eq!(paths, ["a.md"], "excluded and hidden paths are not planned");
    assert!(
        matches!(&item(&plan, "a.md").unwrap().action, Action::Merge { base } if base.id == "01ARZ3NDEKTSV4RRFFQ69G5FAV"),
        "merged against the version both started from"
    );
    // The base entry of an excluded path is left alone for other devices.
    assert!(base.contains_key("Templates/t.md"));
    assert!(!plan.retry_soon);
}

#[test]
fn the_same_text_from_both_devices_needs_no_merge() {
    let (_tmp, io) = dir();
    put(&io, "a.md", "same", 60_000);
    let base = base_map(&[("a.md", "01ARZ3NDEKTSV4RRFFQ69G5FAV", "old", false)]);
    let mut view = RemoteView::default();
    let mut r = remote("01ARZ3NDEKTSV4RRFFQ69G5FAW");
    r.hash = hash_hex(b"same");
    view.entries.insert("a.md".into(), r);
    let scan = io.scan(&SyncFilter::default()).unwrap();
    let plan = plan_for(&io, &SyncFilter::default(), &base, &view, &scan);
    assert_eq!(item(&plan, "a.md").unwrap().action, Action::Agree);
    assert!(matches!(
        item(&plan, "a.md").unwrap().local,
        Local::Changed { hash: Some(_), .. }
    ));
}

#[test]
fn a_file_that_cannot_be_read_is_left_for_the_next_cycle() {
    let (_tmp, io) = dir();
    // The scan saw a file; by the time it is read there is a folder there.
    std::fs::create_dir_all(io.root.join("dir/a.md")).unwrap();
    let scan = vec![stat("dir/a.md", 1, ulid::now_ms().unwrap() - 60_000)];
    let mut view = RemoteView::default();
    view.entries
        .insert("dir/a.md".into(), remote("01ARZ3NDEKTSV4RRFFQ69G5FAV"));
    let plan = plan_for(&io, &SyncFilter::default(), &BTreeMap::new(), &view, &scan);
    let planned = item(&plan, "dir/a.md").unwrap();
    assert!(matches!(planned.local, Local::Unreadable(_)), "{planned:?}");
    assert_eq!(planned.action, Action::Nothing);
}

#[test]
fn a_rename_links_the_new_file_to_the_old_history() {
    let (_tmp, io) = dir();
    put(&io, "Notes/new name.md", "same text", 60_000);
    put(&io, "empty.md", "", 60_000);
    let base = base_map(&[
        (
            "Notes/old name.md",
            "01ARZ3NDEKTSV4RRFFQ69G5FAV",
            "same text",
            false,
        ),
        ("was-empty.md", "01ARZ3NDEKTSV4RRFFQ69G5FAW", "", false),
    ]);
    // The remote still holds the old paths, as this device last wrote them.
    let mut view = RemoteView::default();
    view.entries.insert(
        "Notes/old name.md".into(),
        remote("01ARZ3NDEKTSV4RRFFQ69G5FAV"),
    );
    view.entries
        .insert("was-empty.md".into(), remote("01ARZ3NDEKTSV4RRFFQ69G5FAW"));
    let scan = io.scan(&SyncFilter::default()).unwrap();
    let plan = plan_for(&io, &SyncFilter::default(), &base, &view, &scan);
    assert_eq!(
        item(&plan, "Notes/old name.md").unwrap().action,
        Action::Tombstone {
            prev: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into()
        }
    );
    assert_eq!(
        item(&plan, "Notes/new name.md").unwrap().action,
        Action::Upload {
            prev: Some("01ARZ3NDEKTSV4RRFFQ69G5FAV".into()),
            prev_path: Some("Notes/old name.md".into())
        }
    );
    // An empty file matches every other empty file: not evidence of a rename.
    assert_eq!(
        item(&plan, "empty.md").unwrap().action,
        Action::Upload {
            prev: None,
            prev_path: None
        }
    );
}

#[test]
fn nothing_is_hashed_when_nothing_was_deleted() {
    let (_tmp, io) = dir();
    put(&io, "a.md", "one", 60_000);
    put(&io, "b.md", "two", 60_000);
    let scan = io.scan(&SyncFilter::default()).unwrap();
    let plan = plan_for(
        &io,
        &SyncFilter::default(),
        &BTreeMap::new(),
        &RemoteView::default(),
        &scan,
    );
    for path in ["a.md", "b.md"] {
        assert!(
            matches!(
                item(&plan, path).unwrap().local,
                Local::Changed { hash: None, .. }
            ),
            "not read while planning"
        );
    }
}
