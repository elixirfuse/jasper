//! What happens between two steps of a cycle, and between devices that do
//! not see each other: a save landing mid-cycle, a remote that stops taking
//! writes, several versions in a row, equal files, clocks that disagree.

use std::sync::atomic::Ordering;

use super::*;
use crate::sync::cloud::harness::*;
use crate::sync::cloud::keys::{device_index, path_key, shard_of, table_key, version_key};
use crate::sync::cloud::merge::ConflictPolicy;
use crate::sync::cloud::object::{encode, hash_hex, VersionHeader};
use crate::sync::cloud::tables::{encode_index, encode_table, DeviceIndex, Table, TableEntry};
use crate::sync::cloud::ulid;

const NOTE: &str = "notes/a.md";
const KEEP: &str = "notes/keep.md";
const IMAGE: &str = "i/image.png";

fn pair() -> (MemStore, Device, Device) {
    let (store, mut a, mut b) = (MemStore::new(), Device::new("Laptop"), Device::new("Phone"));
    // A second note keeps a vault from looking emptied after a deletion.
    a.seed(&mut b, &store, KEEP, "keep\n");
    (store, a, b)
}

/// The user saving `text` to a file, for a hook to run mid-cycle.
fn save(device: &Device, rel: &str, text: &'static str) -> Box<dyn FnOnce() + Send> {
    let path = device.io.root.join(rel);
    Box::new(move || std::fs::write(path, text).unwrap())
}

// ── a remote that stops taking writes ───────────────────────────────────

#[test]
fn a_file_is_not_overwritten_when_its_text_could_not_be_kept() {
    for path in [IMAGE, NOTE] {
        let (store, mut a, mut b) = pair();
        a.seed(&mut b, &store, path, "original\n");
        b.write(path, "from the phone\n");
        a.advance(60_000);
        a.write(path, "from the laptop\n");
        a.sync(&store);
        store.fail_puts.store(true, Ordering::Relaxed);
        let report = ran(b.sync(&store));
        assert_eq!(b.text(path), "from the phone\n", "{path}");
        assert_eq!((report.failed, report.changes()), (1, 0), "{path}");
        // File Recovery is on this device, so it does not depend on the remote.
        assert_eq!(b.io.preserved().len(), usize::from(path == NOTE), "{path}");
        // The remote takes writes again: the text is kept, then replaced.
        store.fail_puts.store(false, Ordering::Relaxed);
        ran(b.sync(&store));
        assert_eq!(b.text(path), "from the laptop\n", "{path}");
        assert!(versions(&store, &b.settings.device_id, path)
            .iter()
            .any(|(_, _, content)| content == b"from the phone\n"));
    }
}

#[test]
fn a_conflicted_copy_that_was_not_uploaded_is_made_only_once() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "original\n");
    b.settings.conflict = ConflictPolicy::ConflictFile;
    b.write(NOTE, "from the phone\n");
    a.advance(60_000);
    a.write(NOTE, "from the laptop\n");
    a.sync(&store);
    store.fail_puts.store(true, Ordering::Relaxed);
    for _ in 0..3 {
        b.sync(&store);
        assert_eq!(b.text(NOTE), "from the laptop\n");
    }
    let copies = || {
        std::fs::read_dir(b.io.root.join("notes"))
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy().contains("Conflicted copy")
            })
            .count()
    };
    assert_eq!(copies(), 1);
    let copy = format!("notes/{}", find(&b.io.root.join("notes"), "a (Conflicted"));
    assert_eq!(b.text(&copy), "from the phone\n");
    // The copy was written with the real clock, which is ahead of the test's.
    store.fail_puts.store(false, Ordering::Relaxed);
    assert_eq!(ran(b.sync(&store)).uploaded, 1);
    ran(a.sync(&store));
    assert_eq!(a.text(&copy), "from the phone\n");
}

// ── a save that lands mid-cycle ─────────────────────────────────────────

/// The cycle left the path alone, will look again soon, and says nothing.
fn left_alone(device: &Device, outcome: Outcome) {
    let report = ran(outcome);
    assert_eq!((report.changes(), report.failed), (0, 0), "{report:?}");
    assert!(report.retry_soon);
    assert_eq!(device.text(NOTE), "saved meanwhile\n");
}

#[test]
fn a_download_does_not_overwrite_a_save_made_since_the_scan() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "original\n");
    a.write(NOTE, "from the laptop\n");
    a.sync(&store);
    *store.on_version.lock().unwrap() = Some(save(&b, NOTE, "saved meanwhile\n"));
    let outcome = b.sync(&store);
    left_alone(&b, outcome);
}

#[test]
fn a_download_does_not_overwrite_a_file_created_since_the_scan() {
    let (store, mut a, mut b) = pair();
    a.write(NOTE, "from the laptop\n");
    a.sync(&store);
    *store.on_version.lock().unwrap() = Some(save(&b, NOTE, "saved meanwhile\n"));
    let outcome = b.sync(&store);
    left_alone(&b, outcome);
}

#[test]
fn a_deletion_does_not_remove_a_save_made_since_the_scan() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "original\n");
    a.remove(NOTE);
    a.sync(&store);
    *store.on_version.lock().unwrap() = Some(save(&b, NOTE, "saved meanwhile\n"));
    let outcome = b.sync(&store);
    left_alone(&b, outcome);
    // The next cycle sees an edit made after the deletion, which survives it.
    ran(b.sync(&store));
    ran(a.sync(&store));
    assert_eq!(a.text(NOTE), "saved meanwhile\n");
}

#[test]
fn a_merge_does_not_overwrite_a_save_made_since_the_file_was_read() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "one\ntwo\nthree\n");
    a.write(NOTE, "ONE\ntwo\nthree\n");
    a.sync(&store);
    // Not the instant the laptop first wrote it: with the size equal too, the
    // edit would pass for the synced file.
    b.advance(1_000);
    b.write(NOTE, "one\ntwo\nTHREE\n");
    // The first read is the planner's hash, the second is the merge's.
    let hook = save(&b, NOTE, "saved meanwhile\n");
    *b.io.after_read.lock().unwrap() = Some((2, hook));
    let outcome = b.sync(&store);
    left_alone(&b, outcome);
}

#[test]
fn a_file_kept_over_a_deletion_is_uploaded_as_it_is_on_disk() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "original\n");
    a.write(NOTE, "edited on the laptop\n");
    b.remove(NOTE);
    let side = Forked::new(&store);
    a.sync(&store);
    b.sync(&side.side);
    side.merge(&store);
    // Saved between reading the file and recording its size and time: the
    // save must not pass for the text that was uploaded.
    let hook = save(&a, NOTE, "saved meanwhile\n");
    *a.io.after_read.lock().unwrap() = Some((1, hook));
    let outcome = a.sync(&store);
    left_alone(&a, outcome);
    ran(a.sync(&store));
    ran(b.sync(&store));
    assert_eq!(b.text(NOTE), "saved meanwhile\n");
}

#[cfg(unix)]
#[test]
fn a_link_in_the_way_of_a_download_is_reported_and_left_alone() {
    let (store, mut a, mut b) = pair();
    a.write(NOTE, "from the laptop\n");
    a.sync(&store);
    // The scan never follows a link, so the path looks free. Writing through
    // it would replace the file it points at.
    std::os::unix::fs::symlink(b.io.root.join(KEEP), b.io.root.join(NOTE)).unwrap();
    let report = ran(b.sync(&store));
    assert_eq!((report.failed, report.retry_soon), (1, false));
    assert_eq!(b.text(KEEP), "keep\n");
    assert!(b.io.root.join(NOTE).is_symlink());
}

// ── several versions in a row from another device ───────────────────────

#[test]
fn a_file_edited_and_then_deleted_elsewhere_stays_deleted() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "original\n");
    b.write(NOTE, "edited\n");
    b.sync(&store);
    b.remove(NOTE);
    b.sync(&store);
    assert_eq!(ran(a.sync(&store)).deleted, 1);
    assert!(!a.exists(NOTE));
    idle(b.sync(&store));
    assert!(!b.exists(NOTE));
}

#[test]
fn text_removed_elsewhere_does_not_come_back_after_a_second_edit() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "one\ntwo\nthree\n");
    a.seed(&mut b, &store, NOTE, "one\ntwo\nthree\nadded\n");
    let mut c = Device::new("Tablet");
    b.write(NOTE, "one\ntwo\nthree\n");
    b.sync(&store);
    // The second edit comes from a third device: the chain crosses devices.
    c.sync(&store);
    c.write(NOTE, "ONE\ntwo\nthree\n");
    c.sync(&store);
    let report = ran(a.sync(&store));
    assert_eq!((report.downloaded, report.merged), (1, 0));
    assert_eq!(a.text(NOTE), "ONE\ntwo\nthree\n");
}

#[test]
fn two_edits_in_a_row_that_never_saw_this_one_still_merge() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "one\ntwo\nthree\n");
    a.write(NOTE, "ONE\ntwo\nthree\n");
    let side = Forked::new(&store);
    a.sync(&store);
    b.write(NOTE, "one\ntwo\nTHREE\n");
    b.sync(&side.side);
    b.write(NOTE, "one\ntwo\nTHREE\nfour\n");
    b.sync(&side.side);
    side.merge(&store);
    ran(a.sync(&store));
    assert_eq!(a.text(NOTE), "ONE\ntwo\nTHREE\nfour\n");
}

// ── files that are already equal ────────────────────────────────────────

#[test]
fn a_deletion_after_the_same_edit_on_both_devices_is_not_undone() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "original\n");
    a.write(NOTE, "same\n");
    b.write(NOTE, "same\n");
    a.sync(&store);
    assert_eq!(ran(b.sync(&store)).changes(), 0);
    b.remove(NOTE);
    assert_eq!(ran(b.sync(&store)).deleted, 1);
    assert!(!b.exists(NOTE), "the deleted file came back");
    assert_eq!(ran(a.sync(&store)).deleted, 1);
}

#[test]
fn a_file_restored_after_both_devices_deleted_it_is_not_deleted_again() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "original\n");
    let written_at = b.mtime(NOTE);
    a.remove(NOTE);
    b.remove(NOTE);
    a.sync(&store);
    b.sync(&store);
    // Put back from the trash, with the size and time it had when synced.
    std::fs::write(b.io.root.join(NOTE), "original\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(b.io.root.join(NOTE))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(written_at))
        .unwrap();
    assert_eq!(ran(b.sync(&store)).uploaded, 1);
    assert!(b.exists(NOTE));
}

#[test]
fn equal_files_are_not_agreed_on_when_one_was_saved_since_it_was_read() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "original\n");
    a.write(NOTE, "same\n");
    b.write(NOTE, "same\n");
    a.sync(&store);
    let hook = save(&b, NOTE, "saved meanwhile\n");
    *b.io.after_read.lock().unwrap() = Some((1, hook));
    let outcome = b.sync(&store);
    left_alone(&b, outcome);
}

// ── clocks that disagree ────────────────────────────────────────────────

/// Another device's version of NOTE, written with its clock `ahead_ms`
/// ahead of this one, and naming `prev` as the version it replaced.
fn version_from_the_future(store: &MemStore, ahead_ms: u64, prev: &str, text: &str) {
    let dev = "00000000000000fc";
    let id = ulid::encode(ulid::now_ms().unwrap() + ahead_ms, &[7; 10]);
    let header = VersionHeader {
        path: NOTE.into(),
        prev: Some(prev.into()),
        prev_path: None,
        ts: 1,
        mtime: 1_700_000_000_000,
        size: text.len() as u64,
        hash: hash_hex(text.as_bytes()),
        device: "Fast clock".into(),
        deleted: false,
    };
    let index = DeviceIndex {
        device: "Fast clock".into(),
        label: "Notes".into(),
        created: id.clone(),
        app: String::new(),
    };
    let entry = TableEntry {
        id: id.clone(),
        hash: header.hash.clone(),
        mtime: header.mtime,
        deleted: false,
    };
    let object = encode(&header, text.as_bytes());
    for (key, bytes) in [
        (device_index(dev), encode_index(&index)),
        (version_key(dev, &path_key(NOTE), &id), object),
        (
            table_key(dev, &shard_of(NOTE)),
            encode_table(&Table::from([(NOTE.to_owned(), entry)])),
        ),
    ] {
        store.put(&key, &bytes).unwrap();
    }
}

#[test]
fn an_edit_made_on_a_slow_clock_still_becomes_the_newest_version() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "original\n");
    let seen = snapshot(&store).entries[NOTE].id.clone();
    version_from_the_future(&store, 60 * 60 * 1000, &seen, "from the fast clock\n");
    assert_eq!(ran(a.sync(&store)).downloaded, 1);
    a.write(NOTE, "edited after that\n");
    assert_eq!(ran(a.sync(&store)).uploaded, 1);
    assert_eq!(
        snapshot(&store).entries[NOTE].dev,
        a.settings.device_id,
        "the later edit is the current version"
    );
    idle(a.sync(&store));
    assert_eq!(a.text(NOTE), "edited after that\n");
    ran(b.sync(&store));
    assert_eq!(b.text(NOTE), "edited after that\n");
}
