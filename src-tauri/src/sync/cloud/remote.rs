//! The remote as one coherent picture: which devices exist, and for every
//! path which version is currently the newest. That is what a sync server
//! would otherwise tell each client; here it is derived from the devices'
//! own tables, the greatest version id winning.
//!
//! Everything here comes back from storage other devices write to, so each
//! document is decoded through its validator and a single unreadable one
//! fails the whole load: acting on a half-seen remote is how a sync engine
//! starts deleting things.

use std::collections::{BTreeMap, HashMap};

use super::keys::{self, is_device_id};
use super::store::{ObjectStore, StoreError};
use super::tables::{self, decode_index, decode_table, DeviceIndex, Table};

/// The newest version of one path, and the device whose storage holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    pub id: String,
    /// SHA-256 hex of the content; empty for a tombstone.
    pub hash: String,
    pub mtime: u64,
    pub deleted: bool,
    pub dev: String,
}

#[derive(Debug, Default)]
pub struct RemoteView {
    pub devices: BTreeMap<String, DeviceIndex>,
    /// Path → the version with the greatest id across all devices' tables.
    pub entries: BTreeMap<String, RemoteEntry>,
    /// This device's tables exactly as the remote holds them, which is what
    /// other devices see when they look at this device.
    pub mine: Table,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoadError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the remote holds an unreadable sync document: {0}")]
    Corrupt(String),
}

#[derive(Debug)]
enum Doc {
    Index(DeviceIndex),
    Table(Table),
}

/// A small immutable document, with the revision token it was read at.
#[derive(Debug)]
struct Cached {
    etag: Option<String>,
    doc: Doc,
}

/// Documents already decoded this session, so a poll that finds nothing
/// changed costs one listing per device rather than a download per shard.
/// Never persisted: a stale token only ever causes one extra fetch.
#[derive(Debug, Default)]
pub struct RemoteCache {
    docs: HashMap<String, Cached>,
}

fn fetch<D: Clone>(
    store: &dyn ObjectStore,
    cache: &mut RemoteCache,
    key: &str,
    listed_etag: Option<&str>,
    select: fn(&Doc) -> Option<D>,
    decode: fn(&[u8]) -> Result<D, super::object::ObjectError>,
    keep: fn(D) -> Doc,
) -> Result<Option<D>, LoadError> {
    // Reuse only when the listing carries a token and it has not moved. A
    // remote without tokens is simply re-read every cycle.
    if let Some(cached) = cache.docs.get(key) {
        if cached.etag.is_some() && cached.etag.as_deref() == listed_etag {
            if let Some(doc) = select(&cached.doc) {
                return Ok(Some(doc));
            }
        }
    }
    let Some(fetched) = store.get(key)? else {
        cache.docs.remove(key);
        return Ok(None);
    };
    // The key already names the device and the shard.
    let doc = decode(&fetched.bytes).map_err(|e| LoadError::Corrupt(format!("{key}: {e}")))?;
    cache.docs.insert(
        key.to_owned(),
        Cached {
            etag: fetched.etag,
            doc: keep(doc.clone()),
        },
    );
    Ok(Some(doc))
}

fn as_index(doc: &Doc) -> Option<DeviceIndex> {
    match doc {
        Doc::Index(index) => Some(index.clone()),
        Doc::Table(_) => None,
    }
}

fn as_table(doc: &Doc) -> Option<Table> {
    match doc {
        Doc::Table(table) => Some(table.clone()),
        Doc::Index(_) => None,
    }
}

/// Read every device index and state table from the remote.
pub fn load(
    store: &dyn ObjectStore,
    cache: &mut RemoteCache,
    me: &str,
) -> Result<RemoteView, LoadError> {
    let infos = store.list(keys::DEVICES)?;
    let etag_of = |key: &str| {
        infos
            .iter()
            .find(|i| i.key == key)
            .and_then(|i| i.etag.clone())
    };
    let mut seen: Vec<String> = Vec::new();
    let mut devices: Vec<String> = infos
        .iter()
        .filter_map(|info| {
            info.key
                .strip_prefix(keys::DEVICES)
                .and_then(|rest| rest.strip_suffix(".json"))
                .filter(|id| is_device_id(id))
                .map(str::to_owned)
        })
        .collect();
    devices.sort();
    devices.truncate(tables::MAX_DEVICES);

    let mut view = RemoteView::default();
    for id in devices {
        let index_key = keys::device_index(&id);
        seen.push(index_key.clone());
        let index = fetch(
            store,
            cache,
            &index_key,
            etag_of(&index_key).as_deref(),
            as_index,
            decode_index,
            Doc::Index,
        )?
        .ok_or_else(|| LoadError::Corrupt(format!("device index of {id} vanished")))?;
        let prefix = keys::table_prefix(&id);
        for shard in store.list(&prefix)? {
            let Some(name) = shard
                .key
                .strip_prefix(&prefix)
                .and_then(|rest| rest.strip_suffix(".json"))
            else {
                continue;
            };
            if !keys::is_shard(name) {
                continue;
            }
            seen.push(shard.key.clone());
            let table = fetch(
                store,
                cache,
                &shard.key,
                shard.etag.as_deref(),
                as_table,
                decode_table,
                Doc::Table,
            )?;
            let Some(table) = table else { continue };
            absorb(&mut view, me, &id, &table);
        }
        view.devices.insert(id, index);
    }
    cache.docs.retain(|key, _| seen.contains(key));
    Ok(view)
}

/// Fold one device's table into the picture: its entries compete by version
/// id with every other device's, and its own table is kept as `mine`.
fn absorb(view: &mut RemoteView, me: &str, id: &str, table: &Table) {
    if id == me {
        for (path, entry) in table {
            view.mine.insert(path.clone(), entry.clone());
        }
    }
    for (path, entry) in table {
        let newer = view
            .entries
            .get(path)
            .is_none_or(|current| current.id < entry.id);
        if newer {
            view.entries.insert(
                path.clone(),
                RemoteEntry {
                    id: entry.id.clone(),
                    hash: entry.hash.clone(),
                    mtime: entry.mtime,
                    deleted: entry.deleted,
                    dev: id.to_owned(),
                },
            );
        }
    }
}

/// The picture the last [`load`] saw, rebuilt from what it kept. It touches
/// no store: for showing a remote's devices and deleted files after a cycle.
/// With nothing kept yet the picture is empty.
pub fn replay(cache: &RemoteCache, me: &str) -> RemoteView {
    let mut view = RemoteView::default();
    for (key, cached) in &cache.docs {
        let Doc::Index(index) = &cached.doc else {
            continue;
        };
        if let Some(id) = key
            .strip_prefix(keys::DEVICES)
            .and_then(|rest| rest.strip_suffix(".json"))
            .filter(|id| is_device_id(id))
        {
            view.devices.insert(id.to_owned(), index.clone());
        }
    }
    for (key, cached) in &cache.docs {
        let Doc::Table(table) = &cached.doc else {
            continue;
        };
        if let Some(id) = key
            .strip_prefix(keys::DEVICES)
            .and_then(|rest| rest.split_once("/t/"))
            .map(|(id, _)| id)
        {
            absorb(&mut view, me, id, table);
        }
    }
    view
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
