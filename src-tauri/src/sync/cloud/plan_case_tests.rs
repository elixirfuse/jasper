//! Names that differ only in letter case. On macOS and Windows `Note.md` and
//! `note.md` are one file: writing the second overwrites the first, and the
//! next scan sees only one, so the other is tombstoned on every device.

use std::collections::BTreeMap;

use super::super::io::direct::DirectIo;
use super::super::keys::SyncFilter;
use super::super::ulid;
use super::*;

const B: &str = "fedcba9876543210";

fn on_disk(rel: &str) -> LocalStat {
    // Matches `synced` below, so the planner sees it as unchanged.
    LocalStat {
        rel: rel.into(),
        size: 4,
        mtime_ms: 1,
    }
}

fn synced(id: &str) -> BaseEntry {
    BaseEntry {
        id: id.into(),
        hash: hash_hex(b"base"),
        mtime: 1,
        deleted: false,
        dev: B.into(),
        lsize: 4,
        lmtime: 1,
        synced_ms: 0,
        origin: None,
    }
}

fn live(id: &str, deleted: bool) -> RemoteEntry {
    RemoteEntry {
        id: id.into(),
        hash: hash_hex(b"remote"),
        mtime: 2,
        deleted,
        dev: B.into(),
    }
}

const ID1: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
const ID2: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAW";
const ID3: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAX";

fn plan(base: &[(&str, &str)], remote: &[(&str, &str, bool)], scan: &[&str]) -> Plan {
    let tmp = tempfile::tempdir().unwrap();
    let io = DirectIo::new(tmp.path(), "Notes");
    let base: BTreeMap<String, BaseEntry> = base
        .iter()
        .map(|(p, id)| (p.to_string(), synced(id)))
        .collect();
    let mut view = RemoteView::default();
    for (p, id, deleted) in remote {
        view.entries.insert(p.to_string(), live(id, *deleted));
    }
    let scan: Vec<LocalStat> = scan.iter().map(|p| on_disk(p)).collect();
    build(&PlanInput {
        io: &io,
        filter: &SyncFilter::default(),
        base: &base,
        remote: &view,
        scan: &scan,
        max_bytes: 1 << 20,
        now_ms: ulid::now_ms().unwrap(),
        forced: false,
    })
}

fn action(plan: &Plan, path: &str) -> Action {
    plan.items
        .iter()
        .find(|i| i.path == path)
        .map(|i| i.action.clone())
        .unwrap_or_else(|| panic!("{path} not planned: {plan:?}"))
}

fn clash(with: &str) -> Action {
    Action::NameClash {
        with: with.to_owned(),
    }
}

#[test]
fn a_download_never_lands_on_a_file_that_differs_only_in_case() {
    let p = plan(
        &[("Note.md", ID1)],
        &[("Note.md", ID1, false), ("note.md", ID2, false)],
        &["Note.md"],
    );
    assert_eq!(action(&p, "Note.md"), Action::Nothing);
    assert_eq!(action(&p, "note.md"), clash("Note.md"));
}

#[test]
fn of_two_new_remote_files_that_differ_in_case_only_one_is_written() {
    let p = plan(&[], &[("A.md", ID1, false), ("a.md", ID2, false)], &[]);
    assert_eq!(action(&p, "A.md"), Action::Download);
    assert_eq!(action(&p, "a.md"), clash("A.md"));
    // Folders collide the same way.
    let p = plan(
        &[],
        &[("Dir/x.md", ID1, false), ("dir/y.md", ID2, false)],
        &[],
    );
    assert_eq!(action(&p, "Dir/x.md"), Action::Download);
    assert_eq!(action(&p, "dir/y.md"), clash("Dir"));
}

#[test]
fn a_rename_across_case_still_goes_through() {
    // Another device renamed Note.md to note.md: a deletion plus a new file.
    let p = plan(
        &[("Note.md", ID1)],
        &[("Note.md", ID3, true), ("note.md", ID2, false)],
        &["Note.md"],
    );
    assert_eq!(action(&p, "Note.md"), Action::DeleteLocal);
    assert_eq!(action(&p, "note.md"), Action::Download);
}

#[test]
fn a_file_hidden_by_a_case_twin_is_not_deleted_everywhere() {
    // Before this guard, `note.md` was downloaded over `Note.md`. The scan
    // now shows only `Note.md`, and `note.md` looks deleted here.
    let p = plan(
        &[("Note.md", ID1), ("note.md", ID2)],
        &[("Note.md", ID1, false), ("note.md", ID2, false)],
        &["Note.md"],
    );
    assert_eq!(action(&p, "note.md"), clash("Note.md"));
}

#[test]
fn a_case_sensitive_vault_keeps_both_files_in_sync() {
    // Both files exist here (Linux): updates to either one are taken.
    let p = plan(
        &[("Note.md", ID1), ("note.md", ID1)],
        &[("Note.md", ID1, false), ("note.md", ID2, false)],
        &["Note.md", "note.md"],
    );
    assert_eq!(action(&p, "note.md"), Action::Download);
    // A local deletion of one twin is held back: from the scan alone it
    // cannot be told from a twin hidden by a case-insensitive disk, and
    // holding back loses nothing (the file stays on the other devices).
    let p = plan(
        &[("Note.md", ID1), ("note.md", ID1)],
        &[("Note.md", ID1, false), ("note.md", ID1, false)],
        &["Note.md"],
    );
    assert!(matches!(action(&p, "note.md"), Action::NameClash { .. }));
}

#[test]
fn composed_and_decomposed_accents_are_one_name() {
    // `café.md` written on Linux as NFC, and as NFD by an older Mac.
    let nfc = "caf\u{e9}.md";
    let nfd = "cafe\u{301}.md";
    let p = plan(
        &[(nfc, ID1)],
        &[(nfc, ID1, false), (nfd, ID2, false)],
        &[nfc],
    );
    assert_eq!(action(&p, nfd), clash(nfc));
}

#[test]
fn a_new_name_waits_while_its_case_twin_is_held() {
    let now = ulid::now_ms().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let io = DirectIo::new(tmp.path(), "Notes");
    let base = |synced_ms| {
        let held = BaseEntry {
            synced_ms,
            ..synced(ID1)
        };
        BTreeMap::from([("note.md".to_owned(), held)])
    };
    let mut view = RemoteView::default();
    view.entries.insert("note.md".into(), live(ID1, false));
    // `Note.md` was a name here once: a rename back must wait as well.
    for gone in [false, true] {
        if gone {
            view.entries.insert("Note.md".into(), live(ID3, true));
        }
        let plan = |base: &BTreeMap<String, BaseEntry>, forced| {
            build(&PlanInput {
                io: &io,
                filter: &SyncFilter::default(),
                base,
                remote: &view,
                scan: &[on_disk("Note.md")],
                max_bytes: 1 << 20,
                now_ms: now,
                forced,
            })
        };
        io.put("Note.md", b"edited", Some(1)).unwrap();
        let p = plan(&base(now - 6_000), false);
        assert_eq!(action(&p, "Note.md"), Action::Nothing);
        assert!(p.retry_soon);
        // Not held any more, or not held at all: both go out together.
        for p in [plan(&base(now - 12_000), false), plan(&base(now), true)] {
            assert!(matches!(action(&p, "Note.md"), Action::Upload { .. }));
            assert!(matches!(action(&p, "note.md"), Action::Tombstone { .. }));
        }
    }
}
