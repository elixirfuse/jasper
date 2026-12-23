use super::*;
use crate::sync::cloud::mem::MemStore;
use crate::sync::cloud::object::{encode, hash_hex};

const PATH: &str = "notes/a.md";
const A: &str = "0123456789abcdef";
const B: &str = "fedcba9876543210";

fn id(n: u64) -> String {
    ulid::encode(1_000 + n, &[0; 10])
}

fn header(prev: Option<String>) -> VersionHeader {
    VersionHeader {
        path: PATH.into(),
        prev,
        prev_path: None,
        ts: 1,
        mtime: 1,
        size: 1,
        hash: hash_hex(b"x"),
        device: String::new(),
        deleted: false,
    }
}

fn entry(id: String, dev: &str) -> RemoteEntry {
    RemoteEntry {
        id,
        hash: hash_hex(b"x"),
        mtime: 1,
        deleted: false,
        dev: dev.into(),
    }
}

fn writer(n: u64) -> &'static str {
    [A, B][(n % 2) as usize]
}

/// Versions 1..=n, each replacing the one before, written by A and B in turn.
fn chain(n: u64) -> MemStore {
    let store = MemStore::new();
    for i in 1..=n {
        let dev = writer(i);
        let object = encode(&header(Some(id(i - 1))), b"x");
        store
            .put(&version_key(dev, &path_key(PATH), &id(i)), &object)
            .unwrap();
    }
    store
}

fn ask(store: &MemStore, newest: u64, ancestor: &str) -> bool {
    let others = [A.to_owned(), B.to_owned()];
    descends(
        store,
        &others,
        PATH,
        &entry(id(newest), writer(newest)),
        &header(Some(id(newest - 1))),
        ancestor,
    )
    .unwrap()
}

#[test]
fn a_chain_is_followed_across_devices() {
    let store = chain(20);
    assert!(ask(&store, 20, &id(19)), "the version directly before");
    assert_eq!(store.gets(), 0, "known without reading anything");
    assert!(ask(&store, 20, &id(3)));
    // An id between two links was never replaced by any of them.
    let between = ulid::encode(1_010, &[1; 10]);
    let before = store.gets();
    assert!(!ask(&store, 20, &between));
    assert!(store.gets() - before < 20, "stops once past it");
}

#[test]
fn a_missing_link_or_a_loop_is_not_a_descent() {
    let store = chain(10);
    store
        .delete(&version_key(B, &path_key(PATH), &id(5)))
        .unwrap();
    assert!(!ask(&store, 10, &id(2)));
    let store = chain(10);
    let back = encode(&header(Some(id(9))), b"x");
    store
        .put(&version_key(B, &path_key(PATH), &id(5)), &back)
        .unwrap();
    assert!(!ask(&store, 10, &id(2)));
}

#[test]
fn a_long_chain_is_given_up_on_and_a_dead_remote_is_an_error() {
    let store = chain(400);
    assert!(!ask(&store, 400, &id(1)));
    assert_eq!(store.gets(), MAX_READS as u64);
    store
        .fail_gets
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let asked = descends(
        &store,
        &[],
        PATH,
        &entry(id(400), A),
        &header(Some(id(399))),
        &id(1),
    );
    assert!(asked.is_err());
}

/// A wrote `mine` on top of its version 7 while B went from 8 to 10, and none
/// of A's can be told to be in B's chain, whose version 8 is `eight`.
fn split(eight: Option<Option<String>>) -> Option<String> {
    let store = MemStore::new();
    let put = |dev: &str, n: u64, prev: Option<String>, hash: &[u8]| {
        let mut header = header(prev);
        header.hash = hash_hex(hash);
        let key = version_key(dev, &path_key(PATH), &id(n));
        store.put(&key, &encode(&header, hash)).unwrap();
    };
    put(A, 7, None, b"7");
    put(A, 9, Some(id(7)), b"9");
    if let Some(prev) = eight {
        put(B, 8, prev, b"8");
    }
    let mine = Origin {
        id: id(9),
        dev: A.into(),
        hash: hash_hex(b"9"),
    };
    let devices = [A.to_owned(), B.to_owned()];
    let header = header(Some(id(8)));
    common(&store, &devices, PATH, &entry(id(10), B), &header, &mine)
        .unwrap()
        .map(|origin| origin.id)
}

#[test]
fn a_version_known_to_be_unseen_is_never_merged_against() {
    assert_eq!(split(Some(Some(id(7)))), Some(id(7)));
    // B's file began with version 8: the two share nothing.
    assert_eq!(split(Some(None)), None);
    // Version 8 is gone. Whether B had 7 cannot be told, but it had no 9.
    assert_eq!(split(None), Some(id(7)));
}
