use std::collections::BTreeMap;

use super::super::mem::MemStore;
use super::super::tables::{encode_index, encode_table, DeviceIndex, TableEntry};
use super::*;

const A: &str = "0123456789abcdef";
const B: &str = "fedcba9876543210";
const V1: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
const V2: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAW";

fn index(name: &str) -> DeviceIndex {
    DeviceIndex {
        device: name.into(),
        label: "Notes".into(),
        created: V1.into(),
        app: "Jasper".into(),
    }
}

fn entry(id: &str, hash: &str) -> TableEntry {
    TableEntry {
        id: id.into(),
        hash: hash.into(),
        mtime: 1,
        deleted: hash.is_empty(),
    }
}

fn hash(c: char) -> String {
    c.to_string().repeat(64)
}

fn device(store: &MemStore, id: &str, name: &str, table: &[(&str, &str, &str)]) {
    store
        .put(&keys::device_index(id), &encode_index(&index(name)))
        .unwrap();
    let mut by_shard: BTreeMap<String, Table> = BTreeMap::new();
    for (path, version, digest) in table {
        by_shard
            .entry(keys::shard_of(path))
            .or_default()
            .insert(path.to_string(), entry(version, digest));
    }
    for (shard, table) in by_shard {
        store
            .put(&keys::table_key(id, &shard), &encode_table(&table))
            .unwrap();
    }
}

#[test]
fn the_greatest_version_id_wins_across_devices() {
    let store = MemStore::new();
    device(
        &store,
        A,
        "Laptop",
        &[
            ("a.md", V1, &hash('a')),
            ("only-a.md", V1, &hash('a')),
            ("gone.md", V1, &hash('c')),
        ],
    );
    device(
        &store,
        B,
        "Phone",
        &[
            ("a.md", V2, &hash('b')),
            ("only-b.md", V1, &hash('b')),
            ("gone.md", V2, ""),
        ],
    );
    let mut cache = RemoteCache::default();
    let view = load(&store, &mut cache, A).unwrap();
    assert_eq!(view.devices.len(), 2);
    assert_eq!(view.devices[B].device, "Phone");
    let a = &view.entries["a.md"];
    assert_eq!((a.id.as_str(), a.hash.as_str()), (V2, hash('b').as_str()));
    assert_eq!(
        a.dev, B,
        "the entry points at the storage that holds the object"
    );
    assert_eq!(view.entries["only-a.md"].dev, A);
    // B deleted `gone.md` after A wrote it.
    let gone = &view.entries["gone.md"];
    assert!(gone.deleted && gone.hash.is_empty() && gone.dev == B);
    // A's own tables, as the remote holds them.
    assert_eq!(view.mine.len(), 3);
    assert_eq!(view.mine["a.md"].id, V1);
}

#[test]
fn an_empty_or_foreign_remote_loads_nothing() {
    let store = MemStore::new();
    let mut cache = RemoteCache::default();
    assert!(load(&store, &mut cache, A).unwrap().devices.is_empty());
    // Files that are not device indexes are ignored, not followed.
    store
        .put("jasper-sync/devices/notes.md", b"not json")
        .unwrap();
    store
        .put("jasper-sync/devices/NOTHEX.json", b"not json")
        .unwrap();
    let view = load(&store, &mut cache, A).unwrap();
    assert!(view.devices.is_empty() && view.entries.is_empty());
}

#[test]
fn one_unreadable_document_fails_the_whole_load() {
    let store = MemStore::new();
    device(&store, A, "Laptop", &[("a.md", V1, &hash('a'))]);
    device(&store, B, "Phone", &[]);
    store.put(&keys::table_key(B, "3"), b"{not json").unwrap();
    let mut cache = RemoteCache::default();
    assert!(matches!(
        load(&store, &mut cache, A),
        Err(LoadError::Corrupt(_))
    ));
    // A table naming a path that may not sync is refused as well.
    let mut bad = Table::new();
    bad.insert(".jasper/plugins/evil/main.js".into(), entry(V1, &hash('a')));
    store
        .put(&keys::table_key(B, "3"), &encode_table(&bad))
        .unwrap();
    assert!(matches!(
        load(&store, &mut cache, A),
        Err(LoadError::Corrupt(_))
    ));
    store.put(&keys::device_index(B), b"{}").unwrap();
    store.delete(&keys::table_key(B, "3")).unwrap();
    assert!(matches!(
        load(&store, &mut cache, A),
        Err(LoadError::Corrupt(_))
    ));
}

#[test]
fn an_unchanged_remote_is_not_downloaded_again() {
    let store = MemStore::new();
    device(
        &store,
        A,
        "Laptop",
        &[("a.md", V1, &hash('a')), ("b.md", V1, &hash('b'))],
    );
    device(&store, B, "Phone", &[("a.md", V2, &hash('b'))]);
    let mut cache = RemoteCache::default();
    load(&store, &mut cache, A).unwrap();
    let first = store.gets();
    load(&store, &mut cache, A).unwrap();
    assert_eq!(store.gets(), first, "nothing changed, nothing fetched");
    // A changed shard is fetched; the rest are reused.
    let mut table = Table::new();
    table.insert("a.md".into(), entry(V2, &hash('c')));
    store
        .put(
            &keys::table_key(B, &keys::shard_of("a.md")),
            &encode_table(&table),
        )
        .unwrap();
    load(&store, &mut cache, A).unwrap();
    assert_eq!(store.gets(), first + 1);
    // A new cache starts cold.
    load(&store, &mut RemoteCache::default(), A).unwrap();
    assert!(store.gets() > first + 1);
}

#[test]
fn a_deleted_document_leaves_the_cache() {
    let store = MemStore::new();
    device(&store, B, "Phone", &[("a.md", V1, &hash('a'))]);
    let mut cache = RemoteCache::default();
    assert_eq!(load(&store, &mut cache, A).unwrap().devices.len(), 1);
    store.delete(&keys::device_index(B)).unwrap();
    store
        .delete(&keys::table_key(B, &keys::shard_of("a.md")))
        .unwrap();
    let view = load(&store, &mut cache, A).unwrap();
    assert!(view.devices.is_empty() && view.entries.is_empty() && cache.docs.is_empty());
}
