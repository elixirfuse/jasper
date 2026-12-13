use super::{ensure_key, ensure_prefix};
use crate::sync::cloud::mem::MemStore;
use crate::sync::cloud::store::ObjectStore;

#[test]
fn put_get_delete_list_round_trip() {
    let store = MemStore::new();
    assert_eq!(store.get("a/b").unwrap(), None);
    store.put("a/b", b"one".to_vec().as_slice()).unwrap();
    assert_eq!(store.get("a/b").unwrap().unwrap().bytes, b"one");
    // A rewrite is read back, with a new revision token.
    let first = store.get("a/b").unwrap().unwrap();
    store.put("a/b", b"two".to_vec().as_slice()).unwrap();
    let second = store.get("a/b").unwrap().unwrap();
    assert_eq!(second.bytes, b"two");
    assert_ne!(first.etag, second.etag);
    store.delete("a/b").unwrap();
    assert_eq!(store.get("a/b").unwrap(), None);
    store.delete("a/b").unwrap(); // deleting a missing key is success
}

#[test]
fn list_reports_direct_children_only() {
    let store = MemStore::new();
    store.put("r/a.json", b"1").unwrap();
    store.put("r/b.json", b"22").unwrap();
    store.put("r/dir/c.json", b"333").unwrap();
    store.put("r/dir/deep/d.json", b"4").unwrap();
    store.put("other/e.json", b"5").unwrap();

    let names = |prefix: &str| -> Vec<(String, u64)> {
        store
            .list(prefix)
            .unwrap()
            .into_iter()
            .map(|o| (o.key, o.size))
            .collect()
    };
    assert_eq!(
        names("r/"),
        vec![("r/a.json".to_owned(), 1), ("r/b.json".to_owned(), 2)]
    );
    assert_eq!(names("r/dir/"), vec![("r/dir/c.json".to_owned(), 3)]);
    assert_eq!(names("nothing/"), vec![]);
    assert_eq!(names(""), vec![]);
    // Every listed object carries an etag that changes when it is rewritten.
    let before = store.list("r/").unwrap().remove(0).etag;
    store.put("r/a.json", b"rewritten").unwrap();
    let after = store.list("r/").unwrap().remove(0).etag;
    assert_ne!(before, after);
}

#[test]
fn keys_are_validated_before_anything_is_stored() {
    let store = MemStore::new();
    for bad in ["", "/abs", "a/", "../x", "a/../b", ".hidden", "a/.b", "a:b"] {
        assert_eq!(
            store.put(bad, b"x").unwrap_err(),
            crate::sync::cloud::store::StoreError::InvalidKey(bad.into()),
            "{bad:?}"
        );
        assert!(store.get(bad).is_err(), "{bad:?}");
        assert!(store.delete(bad).is_err(), "{bad:?}");
    }
    assert!(store.keys().is_empty());
    // A vault path is a legal mirror key, spaces and non-ASCII included.
    for good in ["Notes/Book Ideas.md", "héllo.md", "附件/图 1.png"] {
        store.put(good, b"x").unwrap();
    }
    // A hidden path is refused even as a mirror key.
    assert!(store.put(".jasper/plugins/x/main.js", b"x").is_err());
    assert_eq!(store.keys().len(), 3);
}

#[test]
fn prefix_rules() {
    assert!(ensure_prefix("").is_ok());
    assert!(ensure_prefix("/").is_ok());
    assert!(ensure_prefix("sp ace/").is_ok());
    assert!(ensure_prefix("jasper-sync/devices/").is_ok());
    assert!(ensure_key("jasper-sync/devices/0123456789abcdef.json").is_ok());
    // `sp ace/` is legal: a vault path may contain spaces (mirror keys).
    for bad in [
        "jasper-sync/devices",
        "/abs/",
        "../x/",
        "a//",
        ".hidden/",
        "a//b/",
    ] {
        assert!(ensure_prefix(bad).is_err(), "{bad:?}");
    }
    for bad in ["", "/abs", "a/", "../x", ".hidden"] {
        assert!(ensure_key(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn injected_failures_surface_as_transport_errors() {
    let store = MemStore::new();
    store.put("a", b"x").unwrap();
    store
        .fail_puts
        .store(true, std::sync::atomic::Ordering::Relaxed);
    store
        .fail_gets
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(store.put("a", b"y").unwrap_err().is_transient());
    assert!(store.get("a").unwrap_err().is_transient());
    assert!(
        store.get("a").is_err(),
        "failure leaves the object untouched"
    );
    store
        .fail_puts
        .store(false, std::sync::atomic::Ordering::Relaxed);
    store
        .fail_gets
        .store(false, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(store.get("a").unwrap().unwrap().bytes, b"x");
}

#[test]
fn clones_share_one_namespace() {
    let a = MemStore::new();
    let b = a.clone();
    a.put("k", b"from a").unwrap();
    assert_eq!(b.get("k").unwrap().unwrap().bytes, b"from a");
    b.delete("k").unwrap();
    assert_eq!(a.get("k").unwrap(), None);
}
