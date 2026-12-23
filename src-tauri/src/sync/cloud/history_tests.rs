use super::super::harness::*;
use super::super::io::VaultIo;
use super::super::keys::version_key;
use super::*;

const NOTE: &str = "notes/a.md";

fn devices(store: &MemStore) -> Vec<String> {
    snapshot(store).devices.keys().cloned().collect()
}

fn contents(store: &MemStore, page: &HistoryPage) -> Vec<String> {
    page.versions
        .iter()
        .map(|v| {
            let bytes = read(
                store,
                &VersionRef {
                    path: v.path.clone(),
                    dev: v.dev.clone(),
                    id: v.id.clone(),
                },
            )
            .unwrap_or_default();
            if v.deleted {
                "<deleted>".to_owned()
            } else {
                String::from_utf8(bytes).unwrap()
            }
        })
        .collect()
}

#[test]
fn history_lists_every_version_from_every_device_newest_first() {
    let (store, mut a, mut b) = (MemStore::new(), Device::new("Laptop"), Device::new("Phone"));
    a.write(NOTE, "one");
    a.sync(&store);
    b.sync(&store);
    b.write(NOTE, "two");
    b.sync(&store);
    a.sync(&store);
    a.write(NOTE, "three");
    a.sync(&store);
    b.sync(&store);

    let page = list(&store, &devices(&store), NOTE, None, 10).unwrap();
    assert_eq!(contents(&store, &page), ["three", "two", "one"]);
    let names: Vec<&str> = page.versions.iter().map(|v| v.device.as_str()).collect();
    assert_eq!(names, ["Laptop", "Phone", "Laptop"]);
    assert_eq!(page.versions[0].dev, a.settings.device_id);
    assert_eq!(page.versions[0].size, 5);
    assert!(page.next.is_none());

    // Paged.
    let first = list(&store, &devices(&store), NOTE, None, 2).unwrap();
    assert_eq!(contents(&store, &first), ["three", "two"]);
    let cursor = first.next.clone().unwrap();
    let rest = list(&store, &devices(&store), NOTE, Some(&cursor), 2).unwrap();
    assert_eq!(contents(&store, &rest), ["one"]);
    assert!(rest.next.is_none());
    let third = list(&store, &devices(&store), NOTE, Some(&cursor), 1).unwrap();
    assert_eq!(contents(&store, &third), ["one"]);
}

#[test]
fn history_follows_a_rename_and_keeps_the_old_name_listable() {
    let (store, mut a, mut b) = (MemStore::new(), Device::new("Laptop"), Device::new("Phone"));
    a.seed(&mut b, &store, "notes/old.md", "v1");
    a.write("notes/old.md", "v2");
    a.sync(&store);
    b.sync(&store);
    a.remove("notes/old.md");
    a.write("notes/new.md", "v2");
    a.sync(&store);
    a.write("notes/new.md", "v3");
    a.sync(&store);

    let devs = devices(&store);
    let page = list(&store, &devs, "notes/new.md", None, 10).unwrap();
    assert_eq!(contents(&store, &page), ["v3", "v2", "v2", "v1"]);
    let paths: Vec<&str> = page.versions.iter().map(|v| v.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "notes/new.md",
            "notes/new.md",
            "notes/old.md",
            "notes/old.md"
        ]
    );
    // The deletion of the old name came after the rename, so it is not part
    // of this file's history.
    assert_eq!(page.versions[1].prev_path.as_deref(), Some("notes/old.md"));
    assert!(page.next.is_none());
    // The page boundary can fall exactly on the rename.
    let first = list(&store, &devs, "notes/new.md", None, 2).unwrap();
    let rest = list(&store, &devs, "notes/new.md", first.next.as_ref(), 10).unwrap();
    assert_eq!(contents(&store, &first), ["v3", "v2"]);
    assert_eq!(contents(&store, &rest), ["v2", "v1"]);
    // Under its old name the file has only its own earlier versions.
    let old = list(&store, &devs, "notes/old.md", None, 10).unwrap();
    assert_eq!(contents(&store, &old), ["<deleted>", "v2", "v1"]);
}

#[test]
fn a_damaged_or_missing_version_is_left_out_of_a_listing() {
    let (store, mut a, _) = (MemStore::new(), Device::new("Laptop"), Device::new("Phone"));
    a.write(NOTE, "one");
    a.sync(&store);
    a.write(NOTE, "two");
    a.sync(&store);
    a.write(NOTE, "three");
    a.sync(&store);
    let devs = devices(&store);
    let all = list(&store, &devs, NOTE, None, 10).unwrap();
    store
        .delete(&version_key(
            &a.settings.device_id,
            &super::super::keys::path_key(NOTE),
            &all.versions[2].id,
        ))
        .unwrap();
    store
        .put(
            &version_key(
                &a.settings.device_id,
                &super::super::keys::path_key(NOTE),
                &all.versions[1].id,
            ),
            b"garbage",
        )
        .unwrap();
    let page = list(&store, &devs, NOTE, None, 10).unwrap();
    assert_eq!(contents(&store, &page), ["three"]);
}

#[test]
fn reading_a_version_must_find_exactly_what_was_asked_for() {
    let (store, mut a, _) = (MemStore::new(), Device::new("Laptop"), Device::new("Phone"));
    a.write(NOTE, "one");
    a.sync(&store);
    a.write("notes/other.md", "other");
    a.sync(&store);
    let page = list(&store, &devices(&store), NOTE, None, 10).unwrap();
    let version = |path: &str, dev: &str, id: &str| VersionRef {
        path: path.into(),
        dev: dev.into(),
        id: id.into(),
    };
    let first = &page.versions[0];
    assert_eq!(
        read(&store, &version(&first.path, &first.dev, &first.id)).unwrap(),
        b"one"
    );

    assert_eq!(
        read(&store, &version(&first.path, "ffffffffffffffff", &first.id)),
        Err(HistoryError::Missing)
    );
    assert_eq!(
        read(&store, &version(".jasper/app.json", &first.dev, &first.id)),
        Err(HistoryError::Invalid)
    );
    assert_eq!(
        read(&store, &version(&first.path, "NOT A DEVICE", &first.id)),
        Err(HistoryError::Invalid)
    );
    assert_eq!(
        read(&store, &version(&first.path, &first.dev, "not an id")),
        Err(HistoryError::Invalid)
    );
    // An object holding another file's content is refused, not returned.
    let other = list(&store, &devices(&store), "notes/other.md", None, 10)
        .unwrap()
        .versions
        .remove(0);
    let key_of =
        |v: &VersionRef| version_key(&v.dev, &super::super::keys::path_key(&v.path), &v.id);
    let (one, two) = (
        version(&first.path, &first.dev, &first.id),
        version(&other.path, &other.dev, &other.id),
    );
    let bytes_two = store.get(&key_of(&two)).unwrap().unwrap().bytes;
    store.put(&key_of(&one), &bytes_two).unwrap();
    assert_eq!(read(&store, &one), Err(HistoryError::Corrupt));
    store.put(&key_of(&one), b"nonsense").unwrap();
    assert_eq!(read(&store, &one), Err(HistoryError::Corrupt));
}

#[test]
fn deleted_files_are_listed_from_the_tables_newest_first() {
    let (store, mut a, mut b) = (MemStore::new(), Device::new("Laptop"), Device::new("Phone"));
    a.seed(&mut b, &store, "notes/keep.md", "keep");
    a.seed(&mut b, &store, "notes/first.md", "1");
    a.seed(&mut b, &store, "notes/second.md", "2");
    b.seed(&mut a, &store, "notes/third.md", "3");
    a.remove("notes/first.md");
    a.sync(&store);
    b.sync(&store);
    b.remove("notes/second.md");
    b.remove("notes/third.md");
    b.sync(&store);
    a.sync(&store);

    let view = snapshot(&store);
    let (files, next) = deleted(&view, None, 10);
    let listed: Vec<(&str, &str)> = files
        .iter()
        .map(|f| (f.path.as_str(), f.device.as_str()))
        .collect();
    assert_eq!(
        listed,
        [
            ("notes/third.md", "Phone"),
            ("notes/second.md", "Phone"),
            ("notes/first.md", "Laptop")
        ]
    );
    assert!(next.is_none());
    assert!(files.iter().all(|f| f.deleted_ms > 0));
    let (page, next) = deleted(&view, None, 2);
    assert_eq!(page.len(), 2);
    let (rest, next) = deleted(&view, next.as_deref(), 2);
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].path, "notes/first.md");
    assert!(next.is_none(), "the list is finished");
}

#[test]
fn a_deleted_file_can_be_brought_back_from_its_last_version() {
    let (store, mut a, mut b) = (MemStore::new(), Device::new("Laptop"), Device::new("Phone"));
    a.seed(&mut b, &store, "notes/keep.md", "keep");
    a.seed(&mut b, &store, NOTE, "first");
    a.write(NOTE, "second");
    a.sync(&store);
    b.sync(&store);
    a.remove(NOTE);
    a.sync(&store);
    b.sync(&store);
    assert!(!a.exists(NOTE) && !b.exists(NOTE));

    let devs = devices(&store);
    let page = list(&store, &devs, NOTE, None, 10).unwrap();
    assert_eq!(contents(&store, &page), ["<deleted>", "second", "first"]);
    let last = &page.versions[1];
    let bytes = read(
        &store,
        &VersionRef {
            path: last.path.clone(),
            dev: last.dev.clone(),
            id: last.id.clone(),
        },
    )
    .unwrap();
    b.io.restore(NOTE, &bytes).unwrap();
    assert_eq!(b.text(NOTE), "second");
    // The restored file syncs like any other new content, and everywhere else the deletion is undone.
    b.sync(&store);
    a.sync(&store);
    assert_eq!(a.text(NOTE), "second");
    assert!(!snapshot(&store).entries[NOTE].deleted);
    let page = list(&store, &devs, NOTE, None, 10).unwrap();
    assert_eq!(
        contents(&store, &page),
        ["second", "<deleted>", "second", "first"]
    );
    assert!(
        deleted(&snapshot(&store), None, 10).0.is_empty(),
        "no longer a deleted file"
    );
}

#[test]
fn the_cleanup_removes_old_versions_but_never_what_is_current_or_restorable() {
    let (store, mut a, _) = (MemStore::new(), Device::new("Laptop"), Device::new("Phone"));
    a.write(NOTE, "one");
    a.sync(&store);
    a.write(NOTE, "two");
    a.sync(&store);
    a.write(NOTE, "three");
    a.sync(&store);
    a.write("notes/gone.md", "kept for restore");
    a.sync(&store);
    a.remove("notes/gone.md");
    a.sync(&store);
    a.write("notes/fresh.md", "recent");
    a.sync(&store);
    let me = a.settings.device_id.clone();

    // No retention period: nothing is ever removed.
    let idle = sweep(
        &store,
        &me,
        &a.state,
        &Retention {
            now_ms: 0,
            history_days: 0,
            budget: 100,
        },
    )
    .unwrap();
    assert_eq!((idle.scanned, idle.removed), (0, 0));
    // A day old: every version is still inside the period.
    let none = sweep(
        &store,
        &me,
        &a.state,
        &Retention {
            now_ms: real_now() + DAY,
            history_days: 30,
            budget: 100,
        },
    )
    .unwrap();
    assert_eq!(none.removed, 0);

    // Long after: old versions go, the current one stays, and a deleted file
    // keeps one version to bring back.
    let far = real_now() + 400 * DAY;
    let sweep = sweep(
        &store,
        &me,
        &a.state,
        &Retention {
            now_ms: far,
            history_days: 90,
            budget: 100,
        },
    )
    .unwrap();
    assert_eq!(
        sweep.removed, 2,
        "the note's two old versions; the deleted file keeps its last one"
    );
    assert!(sweep.cursor.is_none(), "everything was scanned in one pass");
    let page = list(&store, &devices(&store), NOTE, None, 10).unwrap();
    assert_eq!(contents(&store, &page), ["three"]);
    let page = list(&store, &devices(&store), "notes/gone.md", None, 10).unwrap();
    assert_eq!(contents(&store, &page), ["<deleted>", "kept for restore"]);
}

const DAY: u64 = 24 * 60 * 60 * 1000;

/// Version ids carry the real clock, so the cleanup is timed against it.
fn real_now() -> u64 {
    ulid::now_ms().unwrap()
}

#[test]
fn the_cleanup_works_through_a_large_vault_a_few_paths_at_a_time() {
    let (store, mut a, _) = (MemStore::new(), Device::new("Laptop"), Device::new("Phone"));
    for i in 0..12 {
        a.write(&format!("n/{i:02}.md"), "v1");
    }
    a.sync(&store);
    for i in 0..12 {
        a.write(&format!("n/{i:02}.md"), "v2");
    }
    a.sync(&store);
    let me = a.settings.device_id.clone();
    let far = real_now() + 400 * DAY;
    let retention = Retention {
        now_ms: far,
        history_days: 90,
        budget: 5,
    };
    let mut state = a.state.clone();
    assert!(state.gc_cursor.is_none());

    let (mut passes, mut removed) = (0, 0);
    loop {
        let sweep = sweep(&store, &me, &state, &retention).unwrap();
        passes += 1;
        removed += sweep.removed;
        assert!(sweep.scanned <= 5);
        state.gc_cursor = sweep.cursor.clone();
        if state.gc_cursor.is_none() {
            break;
        }
    }
    assert_eq!((passes, removed), (3, 12));
    let again = sweep(&store, &me, &state, &retention).unwrap();
    assert_eq!(again.removed, 0, "nothing is left to remove");
}

#[test]
fn listings_reject_what_may_not_sync() {
    let store = MemStore::new();
    let devs = vec!["0123456789abcdef".to_owned()];
    assert_eq!(
        list(&store, &devs, ".jasper/app.json", None, 10),
        Err(HistoryError::Invalid)
    );
    let cursor = Cursor {
        path: "../etc/passwd".into(),
        before: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
    };
    assert_eq!(
        list(&store, &devs, NOTE, Some(&cursor), 10),
        Err(HistoryError::Invalid)
    );
    let cursor = Cursor {
        path: NOTE.into(),
        before: "not an id".into(),
    };
    assert_eq!(
        list(&store, &devs, NOTE, Some(&cursor), 10),
        Err(HistoryError::Invalid)
    );
    let empty = list(&store, &devs, NOTE, None, 10).unwrap();
    assert!(empty.versions.is_empty() && empty.next.is_none());
}

/// The text that lost a conflict is stored after the version that won, and
/// is not what the file held when it was deleted.
#[test]
fn a_deleted_file_comes_back_as_it_was_and_not_as_the_losing_side() {
    const IMAGE: &str = "i/a.png";
    let (store, mut a, mut b) = (MemStore::new(), Device::new("Laptop"), Device::new("Phone"));
    a.seed(&mut b, &store, "notes/keep.md", "keep");
    a.seed(&mut b, &store, IMAGE, "original");
    b.advance(1_000);
    b.write(IMAGE, "old loser");
    a.advance(60_000);
    a.write(IMAGE, "winner");
    a.sync(&store);
    b.sync(&store);
    assert_eq!(b.text(IMAGE), "winner");
    a.remove(IMAGE);
    a.sync(&store);

    let mut page = list(&store, &devices(&store), IMAGE, None, 20).unwrap();
    assert_eq!(
        contents(&store, &page),
        ["<deleted>", "old loser", "winner", "original"]
    );
    let winner = page.versions[2].id.clone();
    let chosen = |page: &HistoryPage| before_deletion(&page.versions).map(|v| v.id.clone());
    assert_eq!(chosen(&page), Some(winner.clone()));
    // That version is gone, or the deletion does not name one: the newest there is.
    let newest = page.versions[1].id.clone();
    page.versions[0].prev = None;
    assert_eq!(chosen(&page), Some(newest.clone()));
    page.versions[0].prev = Some(winner);
    page.versions.remove(2);
    assert_eq!(chosen(&page), Some(newest));
    page.versions.truncate(1);
    assert_eq!(chosen(&page), None);
}
