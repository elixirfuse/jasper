//! What stops sync, and what it refuses to do: the two safety guards,
//! untrusted or damaged remote data, interrupted writes, and files that are
//! not ready.

use std::sync::atomic::Ordering;

use super::*;
use crate::sync::cloud::harness::*;
use crate::sync::cloud::keys::{self, device_index, path_key, table_key, version_key};
use crate::sync::cloud::object::hash_hex;
use crate::sync::cloud::state::{Approval, PAUSE_EMPTY_VAULT, PAUSE_MASS_DELETION};
use crate::sync::cloud::tables::{
    decode_index, encode_index, encode_table, DeviceIndex, Table, TableEntry,
};

const NOTE: &str = "notes/a.md";
const ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";

fn pair() -> (MemStore, Device, Device) {
    (MemStore::new(), Device::new("Laptop"), Device::new("Phone"))
}

/// The user resumed and said "yes, I meant it" for one guard.
fn approve(device: &mut Device, guard: &str) {
    device.settings.paused = false;
    device.settings.pause_reason = None;
    device.state.approved = Some(Approval {
        guard: guard.into(),
        until_ms: device.now + 2 * POLL,
    });
}

fn current_object(store: &MemStore, path: &str) -> String {
    let entry = &snapshot(store).entries[path];
    version_key(&entry.dev, &path_key(path), &entry.id)
}

fn many(store: &MemStore, a: &mut Device, b: &mut Device) {
    for i in 0..120 {
        a.write(&format!("n/{i:03}.md"), "x\n");
    }
    a.sync(store);
    b.sync(store);
}

#[test]
fn an_emptied_vault_pauses_instead_of_deleting_everywhere() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "a\n");
    a.seed(&mut b, &store, "notes/b.md", "b\n");
    a.remove(NOTE);
    a.remove("notes/b.md");
    assert_eq!(a.sync(&store), Outcome::Paused(PAUSE_EMPTY_VAULT));
    assert!(a.settings.paused && a.settings.pause_reason.as_deref() == Some(PAUSE_EMPTY_VAULT));
    assert!(a.codes().contains(&"paused".to_owned()));
    // The other device is untouched, and nothing reached the remote.
    ran(b.sync(&store));
    assert!(b.exists(NOTE) && b.exists("notes/b.md"));
    assert!(!snapshot(&store).entries[NOTE].deleted);
    // Resuming without meaning it changes nothing: the pause comes straight back.
    a.settings.paused = false;
    a.settings.pause_reason = None;
    assert_eq!(a.sync(&store), Outcome::Paused(PAUSE_EMPTY_VAULT));
    approve(&mut a, PAUSE_EMPTY_VAULT);
    assert_eq!(ran(a.sync(&store)).deleted, 2);
    assert_eq!(ran(b.sync(&store)).deleted, 2);
    assert!(!b.exists(NOTE));
}

#[test]
fn a_mass_deletion_pauses_every_device_until_approved() {
    let (store, mut a, mut b) = pair();
    many(&store, &mut a, &mut b);
    for i in 0..100 {
        a.remove(&format!("n/{i:03}.md"));
    }
    assert_eq!(a.sync(&store), Outcome::Paused(PAUSE_MASS_DELETION));
    idle(b.sync(&store));
    assert!(b.exists("n/000.md"));
    approve(&mut a, PAUSE_MASS_DELETION);
    assert_eq!(ran(a.sync(&store)).deleted, 100);
    // The deletions arrive on the other device as a mass deletion too.
    assert_eq!(b.sync(&store), Outcome::Paused(PAUSE_MASS_DELETION));
    assert!(b.exists("n/000.md"));
    approve(&mut b, PAUSE_MASS_DELETION);
    assert_eq!(ran(b.sync(&store)).deleted, 100);
    assert!(!b.exists("n/000.md") && b.exists("n/119.md"));
    idle(a.sync(&store));
}

#[test]
fn a_smaller_deletion_goes_through_without_asking() {
    let (store, mut a, mut b) = pair();
    many(&store, &mut a, &mut b);
    for i in 0..59 {
        a.remove(&format!("n/{i:03}.md"));
    }
    assert_eq!(ran(a.sync(&store)).deleted, 59);
    assert_eq!(ran(b.sync(&store)).deleted, 59);
    assert!(b.exists("n/059.md"));
}

#[test]
fn a_file_still_being_written_waits_until_it_settles() {
    let (store, mut a, _) = pair();
    a.write(NOTE, "half");
    // Its modification time is this instant: it may still be being written.
    let report = ran(a.sync_now(&store, false));
    assert_eq!((report.changes(), report.retry_soon), (0, true));
    // Not even a sync the user asked for by name reads a file mid-write.
    assert_eq!(ran(a.sync_now(&store, true)).changes(), 0);
    a.advance(FLUX_WINDOW_MS);
    assert_eq!(ran(a.sync_now(&store, false)).uploaded, 1);
    assert_eq!(a.text(NOTE), "half");
}

#[test]
fn a_file_changed_right_after_a_sync_waits_for_the_throttle_unless_asked() {
    // Asked for by name, the wait is skipped.
    {
        let (store, mut a, _) = pair();
        a.write(NOTE, "one");
        a.advance(FLUX_WINDOW_MS);
        a.sync_now(&store, false);
        a.advance(1_000);
        a.edit(NOTE, "two");
        a.advance(FLUX_WINDOW_MS);
        // Settled, but synced only six seconds ago: held for a while longer.
        let report = ran(a.sync_now(&store, false));
        assert_eq!((report.changes(), report.retry_soon), (0, true));
        assert_eq!(
            a.text(NOTE),
            "two",
            "nothing was written to the vault either"
        );
        assert_eq!(ran(a.sync_now(&store, true)).uploaded, 1);
    }
    // Otherwise the wait ends by itself.
    {
        let (store, mut b, _) = pair();
        b.write(NOTE, "one");
        b.advance(FLUX_WINDOW_MS);
        b.sync_now(&store, false);
        b.advance(1_000);
        b.edit(NOTE, "two");
        b.advance(keys::throttle_secs(3) * 1000);
        assert_eq!(ran(b.sync_now(&store, false)).uploaded, 1);
        assert_eq!(versions(&store, &b.settings.device_id, NOTE).len(), 2);
    }
}

#[test]
fn a_failed_upload_leaves_the_base_alone_and_is_retried() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, "notes/seed.md", "seed\n");
    a.write(NOTE, "x");
    store.fail_puts.store(true, Ordering::Relaxed);
    let report = ran(a.sync(&store));
    assert_eq!((report.failed, report.uploaded), (1, 0));
    assert!(a.codes().contains(&"upload-failed".to_owned()));
    assert!(!a.state.base.contains_key(NOTE) && !a.state.mine.contains_key(NOTE));
    // Nothing half-uploaded is visible to anyone else.
    store.fail_puts.store(false, Ordering::Relaxed);
    idle(b.sync(&store));
    assert_eq!(ran(a.sync(&store)).uploaded, 1);
    assert_eq!(ran(b.sync(&store)).downloaded, 1);
}

#[test]
fn a_remote_that_cannot_be_read_stops_the_cycle_before_any_change() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "a\n");
    a.write("notes/new.md", "new\n");
    a.sync(&store);
    let shard = table_key(&a.settings.device_id, &keys::shard_of("notes/new.md"));
    let good = store.get(&shard).unwrap().unwrap().bytes;
    store.put(&shard, b"{not json").unwrap();
    assert!(matches!(
        b.sync(&store),
        Outcome::Failed {
            transient: false,
            ..
        }
    ));
    assert!(!b.exists("notes/new.md"));
    assert_eq!(b.text(NOTE), "a\n");
    assert!(b.codes().contains(&"error".to_owned()), "{:?}", b.codes());
    // A transport error is reported as worth retrying, and changes nothing.
    store.fail_gets.store(true, Ordering::Relaxed);
    assert!(matches!(
        b.sync(&store),
        Outcome::Failed {
            transient: true,
            ..
        }
    ));
    store.fail_gets.store(false, Ordering::Relaxed);
    store.put(&shard, &good).unwrap();
    assert_eq!(ran(b.sync(&store)).downloaded, 1);
    assert_eq!(b.text("notes/new.md"), "new\n");
}

#[test]
fn a_table_entry_naming_a_path_that_may_not_sync_is_refused() {
    let (store, _, mut b) = pair();
    b.sync(&store);
    // A hostile device claims a plugin file, with a well-formed object to match.
    let evil = "0bad0bad0bad0bad";
    let mut table = Table::new();
    table.insert(
        ".jasper/plugins/evil/main.js".into(),
        TableEntry {
            id: ID.into(),
            hash: hash_hex(b"evil"),
            mtime: 1,
            deleted: false,
        },
    );
    let index = DeviceIndex {
        device: "Evil".into(),
        label: "Notes".into(),
        created: ID.into(),
        app: String::new(),
    };
    store
        .put(&device_index(evil), &encode_index(&index))
        .unwrap();
    store
        .put(&table_key(evil, "0"), &encode_table(&table))
        .unwrap();
    assert!(matches!(
        b.sync(&store),
        Outcome::Failed {
            transient: false,
            ..
        }
    ));
    assert!(!b.io.root.join(".jasper").exists());
}

#[test]
fn a_version_that_does_not_match_its_entry_is_never_written() {
    // The object is gone.
    {
        let (store, mut a, mut b) = pair();
        a.seed(&mut b, &store, NOTE, "a\n");
        b.write(NOTE, "changed\n");
        b.sync(&store);
        store.delete(&current_object(&store, NOTE)).unwrap();
        let report = ran(a.sync(&store));
        assert_eq!((report.failed, report.downloaded), (1, 0));
        assert_eq!(a.text(NOTE), "a\n");
        assert!(a.codes().contains(&"download-failed".to_owned()));
        assert!(
            !a.state.base[NOTE].hash.is_empty() && a.state.base[NOTE].dev == a.settings.device_id
        );
    }
    // The object holds another file's content: table and object disagree.
    {
        let (store, mut a, mut b) = pair();
        a.seed(&mut b, &store, NOTE, "a\n");
        a.seed(&mut b, &store, "notes/other.md", "other\n");
        b.write(NOTE, "changed\n");
        b.write("notes/other.md", "changed too\n");
        b.sync(&store);
        let (one, two) = (
            current_object(&store, NOTE),
            current_object(&store, "notes/other.md"),
        );
        let (bytes_one, bytes_two) = (
            store.get(&one).unwrap().unwrap().bytes,
            store.get(&two).unwrap().unwrap().bytes,
        );
        store.put(&one, &bytes_two).unwrap();
        store.put(&two, &bytes_one).unwrap();
        let report = ran(a.sync(&store));
        assert_eq!(report.failed, 2, "{:?}", a.codes());
        assert_eq!(
            (a.text(NOTE).as_str(), a.text("notes/other.md").as_str()),
            ("a\n", "other\n")
        );
    }
}

#[test]
fn a_file_above_the_size_limit_is_skipped_not_failed() {
    let (store, mut a, mut b) = pair();
    b.settings.max_file_mb = 1;
    let big = vec![7u8; 2 * 1024 * 1024];
    a.write_bytes("i/big.png", &big);
    a.sync(&store);
    let report = ran(b.sync(&store));
    assert_eq!((report.failed, report.downloaded), (0, 0));
    assert!(!b.exists("i/big.png"));
    assert!(b.codes().contains(&"too-large".to_owned()));
    assert!(!b.state.base.contains_key("i/big.png"));
    b.settings.max_file_mb = 3;
    assert_eq!(ran(b.sync(&store)).downloaded, 1);
    // A local file above the limit is not uploaded either.
    b.settings.max_file_mb = 1;
    b.write_bytes("i/huge.png", &big);
    idle(b.sync(&store));
    idle(b.sync(&store));
    assert!(!a.exists("i/huge.png"));
    let told = |device: &Device, path: &str| {
        let lines = device.state.log.iter();
        lines
            .filter(|e| e.code == "too-large" && e.path.as_deref() == Some(path))
            .count()
    };
    assert_eq!(told(&b, "i/huge.png"), 1, "said once, not every cycle");
}

#[test]
fn files_above_this_devices_limit_are_not_fetched_again_on_every_poll() {
    let (store, mut a, mut b) = pair();
    b.settings.max_file_mb = 1;
    a.seed(&mut b, &store, "i/three.png", "small on both\n");
    let big = vec![7u8; 2 * 1024 * 1024];
    for path in ["i/one.png", "i/two.png", "i/three.png"] {
        a.write_bytes(path, &big);
    }
    a.sync(&store);
    // One of them was changed here as well.
    b.advance(1_000);
    b.write("i/three.png", "edited here\n");
    let before = store.whole_versions();
    for _ in 0..4 {
        idle(b.sync(&store));
    }
    assert_eq!(store.whole_versions(), before, "read in full");
    let told: Vec<_> = b
        .state
        .log
        .iter()
        .filter(|e| e.code == "too-large")
        .collect();
    assert_eq!(told.len(), 3, "{told:?}");
    assert_eq!(b.text("i/three.png"), "edited here\n");
    // The limit goes up: they arrive.
    b.settings.max_file_mb = 3;
    b.settings.filter.types.other = false;
    ran(b.sync(&store));
    assert!(b.exists("i/one.png") && b.exists("i/two.png"));
}

#[test]
fn a_publish_that_did_not_land_is_repaired_on_the_next_cycle() {
    let (store, mut a, mut b) = pair();
    a.write(NOTE, "x");
    a.sync(&store);
    let shard = table_key(&a.settings.device_id, &keys::shard_of(NOTE));
    // The version object landed, the table write did not.
    store.delete(&shard).unwrap();
    ran(a.sync(&store));
    assert!(
        store.get(&shard).unwrap().is_some(),
        "the table is written again"
    );
    assert_eq!(ran(b.sync(&store)).downloaded, 1);
    assert_eq!(b.text(NOTE), "x");
    // Neither landed: the base is dropped and the file is uploaded afresh.
    let before = snapshot(&store).entries[NOTE].id.clone();
    store
        .delete(&version_key(
            &a.settings.device_id,
            &path_key(NOTE),
            &before,
        ))
        .unwrap();
    store.delete(&shard).unwrap();
    ran(a.sync(&store));
    assert_ne!(snapshot(&store).entries[NOTE].id, before);
    ran(b.sync(&store));
    idle(b.sync(&store));
    assert_eq!(b.text(NOTE), "x");
}

#[test]
fn a_remote_that_loses_everything_is_refilled_from_the_vault() {
    let (store, mut a, _) = pair();
    a.write(NOTE, "x");
    a.write("notes/b.md", "y");
    a.sync(&store);
    let index = device_index(&a.settings.device_id);
    for key in store.keys() {
        if key != index {
            store.delete(&key).unwrap();
        }
    }
    assert_eq!(ran(a.sync(&store)).uploaded, 2);
    assert_eq!(snapshot(&store).entries.len(), 2);
}

#[test]
fn the_device_index_follows_renames_of_the_device() {
    let (store, mut a, _) = pair();
    a.sync(&store);
    let key = device_index(&a.settings.device_id);
    let index = |store: &MemStore| {
        decode_index(&store.get(&key).unwrap().unwrap().bytes)
            .unwrap()
            .device
    };
    assert_eq!(index(&store), "Laptop");
    let etag = store.get(&key).unwrap().unwrap().etag;
    a.sync(&store);
    assert_eq!(
        store.get(&key).unwrap().unwrap().etag,
        etag,
        "not rewritten when nothing changed"
    );
    a.settings.device_name = "Work laptop".into();
    a.sync(&store);
    assert_eq!(index(&store), "Work laptop");
}

#[cfg(unix)]
#[test]
fn a_vault_that_cannot_be_seen_whole_is_not_synced_at_all() {
    use std::os::unix::fs::PermissionsExt;
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, "notes/locked/a.md", "x\n");
    a.seed(&mut b, &store, "notes/b.md", "b\n");
    a.write("notes/new.md", "new\n");
    let locked = a.io.root.join("notes/locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    // A folder that will not open must not make its file look deleted, and
    // nothing is uploaded on a picture known to be partial.
    let outcome = a.sync(&store);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Failed {
                transient: true,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(!snapshot(&store).entries["notes/locked/a.md"].deleted);
    assert!(!snapshot(&store).entries.contains_key("notes/new.md"));
    assert!(a.codes().contains(&"error".to_owned()));
    assert!(b.exists("notes/locked/a.md"));
    // Readable again, the cycle goes through in full.
    assert_eq!(ran(a.sync(&store)).uploaded, 1);
    assert_eq!(ran(b.sync(&store)).downloaded, 1);
    assert!(b.exists("notes/new.md"));
}

#[test]
fn a_vault_closed_under_a_cycle_ends_it_without_a_trace_of_failure() {
    use crate::sync::cloud::io::direct::DirectIo;
    use crate::sync::cloud::io::{IoError, LocalStat, VaultIo, CLOSED};
    use crate::sync::cloud::keys::SyncFilter;
    use std::sync::atomic::AtomicBool;

    /// A vault that is switched away from the moment anything is written to it.
    struct Closing {
        inner: DirectIo,
        closed: AtomicBool,
    }
    impl Closing {
        fn gone(&self) -> bool {
            self.closed.load(Ordering::SeqCst)
        }
    }
    impl VaultIo for Closing {
        fn vault_label(&self) -> String {
            self.inner.vault_label()
        }
        fn scan(&self, filter: &SyncFilter) -> Result<Vec<LocalStat>, String> {
            if self.gone() {
                Err(CLOSED.into())
            } else {
                self.inner.scan(filter)
            }
        }
        fn stat(&self, rel: &str) -> Result<Option<LocalStat>, String> {
            if self.gone() {
                Err(CLOSED.into())
            } else {
                self.inner.stat(rel)
            }
        }
        fn listed(&self, rel: &str) -> Result<bool, String> {
            if self.gone() {
                Err(CLOSED.into())
            } else {
                self.inner.listed(rel)
            }
        }
        fn read(&self, rel: &str, max: u64) -> Result<Vec<u8>, IoError> {
            if self.gone() {
                Err(IoError::Io(CLOSED.into()))
            } else {
                self.inner.read(rel, max)
            }
        }
        fn write(
            &self,
            rel: &str,
            bytes: &[u8],
            mtime_ms: Option<u64>,
            expected: Option<&LocalStat>,
        ) -> Result<LocalStat, String> {
            if self.gone() {
                return Err(CLOSED.into());
            }
            let written = self.inner.write(rel, bytes, mtime_ms, expected);
            self.closed.store(true, Ordering::SeqCst);
            written
        }
        fn delete(&self, rel: &str, expected: &LocalStat) -> Result<(), String> {
            if self.gone() {
                Err(CLOSED.into())
            } else {
                self.inner.delete(rel, expected)
            }
        }
        fn restore(&self, rel: &str, bytes: &[u8]) -> Result<LocalStat, String> {
            self.inner.restore(rel, bytes)
        }
        fn preserve(&self, rel: &str, bytes: &[u8]) {
            self.inner.preserve(rel, bytes);
        }
    }

    let (store, mut a, mut b) = pair();
    for name in ["notes/a.md", "notes/b.md", "notes/c.md"] {
        a.write(name, "x\n");
    }
    a.sync(&store);
    let closing = Closing {
        inner: DirectIo::new(&b.io.root, "Phone"),
        closed: AtomicBool::new(false),
    };
    b.advance(POLL);
    let outcome = super::run_cycle(
        &mut b.settings,
        &mut b.state,
        &closing,
        &store,
        &mut b.cache,
        b.now,
        false,
    );
    // One file landed, then the cycle saw the vault was gone and stopped.
    let landed = ["notes/a.md", "notes/b.md", "notes/c.md"]
        .iter()
        .filter(|name| b.exists(name))
        .count();
    assert_eq!(landed, 1);
    assert_eq!(ran(outcome.clone()).failed, 0, "{outcome:?}");
    assert!(
        b.codes().iter().all(|code| !code.ends_with("-failed")),
        "{:?}",
        b.codes()
    );
    // Still gone when the next cycle starts: it ends before it looks at the
    // vault, and that is not an error to show either.
    let before = b.codes();
    b.advance(POLL);
    let outcome = super::run_cycle(
        &mut b.settings,
        &mut b.state,
        &closing,
        &store,
        &mut b.cache,
        b.now,
        false,
    );
    assert!(matches!(outcome, Outcome::Failed { .. }), "{outcome:?}");
    assert_eq!(b.codes(), before);
    // The vault is back, or it was never really gone: the rest arrives.
    assert_eq!(ran(b.sync(&store)).downloaded, 2);
    idle(b.sync(&store));
}

/// Git is told to stop in the middle of a transfer, before a cycle or after it.
#[test]
fn a_transfer_cut_off_by_stopping_is_not_a_failure_in_the_log() {
    use crate::sync::cloud::io::CLOSED;
    use crate::sync::cloud::store::{Fetched, ObjectInfo};

    struct Stopped {
        inner: MemStore,
        before: bool,
        why: &'static str,
    }

    impl ObjectStore for Stopped {
        fn get(&self, key: &str) -> Result<Option<Fetched>, StoreError> {
            self.inner.get(key)
        }
        fn put(&self, key: &str, bytes: &[u8]) -> Result<(), StoreError> {
            self.inner.put(key, bytes)
        }
        fn delete(&self, key: &str) -> Result<(), StoreError> {
            self.inner.delete(key)
        }
        fn list(&self, prefix: &str) -> Result<Vec<ObjectInfo>, StoreError> {
            self.inner.list(prefix)
        }
        fn refresh(&self) -> Result<(), StoreError> {
            match self.before {
                true => Err(StoreError::Io(self.why.into())),
                false => Ok(()),
            }
        }
        fn flush(&self) -> Result<(), StoreError> {
            Err(StoreError::Io(self.why.into()))
        }
    }

    for (before, code) in [(true, "error"), (false, "publish-failed")] {
        for (why, logged) in [(CLOSED, false), ("no route to host", true)] {
            let store = Stopped {
                inner: MemStore::new(),
                before,
                why,
            };
            let mut a = Device::new("Laptop");
            a.write(NOTE, "a\n");
            assert!(matches!(a.sync(&store), Outcome::Failed { .. }));
            assert_eq!(
                a.codes().contains(&code.to_owned()),
                logged,
                "{code}: {why}"
            );
        }
    }
}
