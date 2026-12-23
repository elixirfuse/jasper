//! Version history: every version of a file across all devices, following
//! the file through renames; reading one back; the list of deleted files;
//! and removing versions past the retention period.
//!
//! History is the one place where a missing or damaged object is tolerated.
//! A listing only reads, so an object that cannot be read is skipped rather
//! than failing the page, and a skipped entry can never reach the vault.

use serde::{Deserialize, Serialize};

use super::keys::{is_syncable, path_key, version_key, versions_prefix};
use super::object::{read_header, split, MAGIC, MAX_HEADER_BYTES};
use super::remote::RemoteView;
use super::state::SyncState;
use super::store::{ObjectStore, StoreError};
use super::ulid;

/// Enough of an object to hold any header.
pub(super) const HEAD_BYTES: usize = MAGIC.len() + 4 + MAX_HEADER_BYTES;
/// Rename links followed before a listing stops, in case of a loop.
const MAX_RENAME_HOPS: usize = 16;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// One version of a file, as the history list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VersionInfo {
    pub id: String,
    /// The path this version was written under. Before a rename it differs
    /// from the path the file has now.
    pub path: String,
    /// Device whose storage holds the object.
    pub dev: String,
    /// Name that device had when it wrote the version.
    pub device: String,
    pub ts: u64,
    pub mtime: u64,
    pub size: u64,
    pub deleted: bool,
    /// The version this one replaced, as far as its writer knew.
    pub prev: Option<String>,
    /// Set on the first version after a rename: the name it moved from.
    pub prev_path: Option<String>,
}

/// One version to read back: where it lives and what it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VersionRef {
    pub path: String,
    pub dev: String,
    pub id: String,
}

/// Where a listing stopped, to ask for the next page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub path: String,
    /// Oldest version already shown; the page continues before it.
    pub before: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HistoryPage {
    /// Newest first.
    pub versions: Vec<VersionInfo>,
    pub next: Option<Cursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HistoryError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("not a valid version request")]
    Invalid,
    #[error("that version is no longer on the remote")]
    Missing,
    #[error("the version on the remote is unreadable")]
    Corrupt,
}

/// Versions of `path`, newest first, from every device. When a page reaches
/// the version that followed a rename it continues under the file's earlier
/// name, so a renamed file keeps one history.
pub fn list(
    store: &dyn ObjectStore,
    devices: &[String],
    path: &str,
    before: Option<&Cursor>,
    limit: usize,
) -> Result<HistoryPage, HistoryError> {
    if !is_syncable(path) {
        return Err(HistoryError::Invalid);
    }
    let (mut segment, mut before_id) = match before {
        None => (path.to_owned(), None),
        Some(cursor) => {
            if !is_syncable(&cursor.path) || !ulid::is_valid(&cursor.before) {
                return Err(HistoryError::Invalid);
            }
            (cursor.path.clone(), Some(cursor.before.clone()))
        }
    };
    let mut page = HistoryPage {
        versions: Vec::new(),
        next: None,
    };
    for _ in 0..MAX_RENAME_HOPS {
        let ids = segment_ids(store, devices, &segment, before_id.as_deref())?;
        let room = limit.saturating_sub(page.versions.len());
        // The page ends inside this segment: the next one continues here,
        // from just before the oldest version that was shown.
        if ids.len() > room {
            for (id, dev) in &ids[..room] {
                page.versions.extend(head(store, &segment, dev, id));
            }
            let shown = room
                .checked_sub(1)
                .map_or(before_id.clone(), |i| Some(ids[i].0.clone()));
            page.next = shown.map(|before| Cursor {
                path: segment,
                before,
            });
            return Ok(page);
        }
        // The whole rest of the segment fits, so its last entry is the
        // oldest version ever written under this name.
        for (id, dev) in &ids {
            page.versions.extend(head(store, &segment, dev, id));
        }
        let Some(oldest) = page.versions.iter().rev().find(|v| v.path == segment) else {
            return Ok(page);
        };
        let renamed_from = oldest
            .prev_path
            .as_deref()
            .filter(|old| is_syncable(old) && *old != segment);
        let Some(old) = renamed_from else {
            return Ok(page);
        };
        before_id = Some(oldest.id.clone());
        segment = old.to_owned();
        if page.versions.len() >= limit {
            page.next = Some(Cursor {
                path: segment,
                before: before_id.unwrap_or_default(),
            });
            return Ok(page);
        }
    }
    Ok(page)
}

/// Every version under one name, older than `before`, newest first.
fn segment_ids<'a>(
    store: &dyn ObjectStore,
    devices: &'a [String],
    path: &str,
    before: Option<&str>,
) -> Result<Vec<(String, &'a str)>, HistoryError> {
    let mut ids: Vec<(String, &str)> = Vec::new();
    for dev in devices {
        for info in store.list(&versions_prefix(dev, &path_key(path)))? {
            let id = info.key.rsplit('/').next().unwrap_or_default();
            if !ulid::is_valid(id) || before.is_some_and(|b| id >= b) {
                continue;
            }
            ids.push((id.to_owned(), dev.as_str()));
        }
    }
    ids.sort();
    ids.dedup();
    ids.reverse();
    Ok(ids)
}

/// Read one version's header. `None` when it is missing or damaged.
fn head(store: &dyn ObjectStore, path: &str, dev: &str, id: &str) -> Option<VersionInfo> {
    let bytes = store
        .get_head(&version_key(dev, &path_key(path), id), HEAD_BYTES)
        .ok()??;
    let header = read_header(&bytes).ok()?;
    if header.path != path {
        return None;
    }
    Some(VersionInfo {
        id: id.to_owned(),
        path: path.to_owned(),
        dev: dev.to_owned(),
        device: header.device,
        ts: header.ts,
        mtime: header.mtime,
        size: header.size,
        deleted: header.deleted,
        prev: header.prev,
        prev_path: header.prev_path,
    })
}

/// The version a deleted file held when it was deleted, from its history with
/// the newest first: the one the deletion says it replaced. The text that
/// lost a conflict is stored as a later version than the one that won, so the
/// next version down can be one the file never held. That one is still the
/// best guess when the deletion names none, or one that is gone.
pub fn before_deletion(versions: &[VersionInfo]) -> Option<&VersionInfo> {
    let replaced = versions
        .iter()
        .find(|v| v.deleted)
        .and_then(|deletion| deletion.prev.as_deref());
    let mut kept = versions.iter().filter(|v| !v.deleted);
    let newest = kept.clone().next();
    kept.find(|v| Some(v.id.as_str()) == replaced).or(newest)
}

/// A version's content. Unlike a listing this must be exact: the bytes go
/// into the vault, so the object is fully validated and must belong to the
/// path it was asked for.
pub fn read(store: &dyn ObjectStore, version: &VersionRef) -> Result<Vec<u8>, HistoryError> {
    if !is_syncable(&version.path)
        || !super::keys::is_device_id(&version.dev)
        || !ulid::is_valid(&version.id)
    {
        return Err(HistoryError::Invalid);
    }
    let key = version_key(&version.dev, &path_key(&version.path), &version.id);
    let Some(fetched) = store.get(&key)? else {
        return Err(HistoryError::Missing);
    };
    let (header, content) = split(&fetched.bytes).map_err(|_| HistoryError::Corrupt)?;
    if header.path != version.path {
        return Err(HistoryError::Corrupt);
    }
    if header.deleted {
        return Err(HistoryError::Missing);
    }
    Ok(content.to_vec())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeletedFile {
    pub path: String,
    /// When the deletion reached the remote.
    pub deleted_ms: u64,
    /// Name of the device that deleted it.
    pub device: String,
}

/// Files whose newest state on the remote is a deletion, newest first.
/// Read from the device tables alone, so it costs no object reads.
pub fn deleted(
    view: &RemoteView,
    before: Option<&str>,
    limit: usize,
) -> (Vec<DeletedFile>, Option<String>) {
    let mut files: Vec<(String, DeletedFile)> = view
        .entries
        .iter()
        .filter(|(_, entry)| entry.deleted && before.is_none_or(|b| entry.id.as_str() < b))
        .map(|(path, entry)| {
            (
                entry.id.clone(),
                DeletedFile {
                    path: path.clone(),
                    deleted_ms: ulid::timestamp_ms(&entry.id).unwrap_or(0),
                    device: view
                        .devices
                        .get(&entry.dev)
                        .map_or_else(String::new, |i| i.device.clone()),
                },
            )
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.truncate(limit);
    let next = (files.len() == limit)
        .then(|| files.last().map(|(id, _)| id.clone()))
        .flatten();
    (files.into_iter().map(|(_, file)| file).collect(), next)
}

/// What one pass of the retention cleanup did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Sweep {
    pub scanned: usize,
    pub removed: usize,
    /// Set while there are more paths to look at in this pass.
    pub cursor: Option<String>,
}

/// How the retention cleanup is run.
pub struct Retention {
    pub now_ms: u64,
    /// Days to keep. `0` keeps every version.
    pub history_days: u64,
    /// Paths looked at in one pass.
    pub budget: usize,
}

/// Remove this device's own versions older than the retention period. Each
/// device cleans only what it wrote, so no coordination is needed.
///
/// Two things are never removed: the version that is current on the remote,
/// and for a deleted file the last version before the deletion, because that
/// is what Restore brings back.
///
/// One pass touches at most `Retention::budget` paths, starting after
/// [`SyncState::gc_cursor`], so a large vault is cleaned a little each cycle
/// instead of in one long run. The cursor is `None` again when the pass has
/// reached the end.
pub fn sweep(
    store: &dyn ObjectStore,
    me: &str,
    state: &SyncState,
    retention: &Retention,
) -> Result<Sweep, StoreError> {
    let Retention {
        now_ms,
        history_days,
        budget,
    } = *retention;
    if history_days == 0 {
        return Ok(Sweep {
            scanned: 0,
            removed: 0,
            cursor: None,
        });
    }
    let cutoff = now_ms.saturating_sub(history_days.saturating_mul(DAY_MS));
    let mut paths: Vec<&String> = state
        .mine
        .keys()
        .chain(state.base.keys())
        .filter(|path| {
            state
                .gc_cursor
                .as_deref()
                .is_none_or(|cursor| path.as_str() > cursor)
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .take(budget.saturating_add(1))
        .collect();
    let more = paths.len() > budget;
    paths.truncate(budget);

    let mut removed = 0;
    for path in &paths {
        let current = state.mine.get(*path);
        let mut retired: Vec<String> = store
            .list(&versions_prefix(me, &path_key(path)))?
            .iter()
            .filter_map(|info| {
                let id = info.key.rsplit('/').next()?;
                ulid::timestamp_ms(id).filter(|ts| *ts < cutoff)?;
                Some(id.to_owned())
            })
            .filter(|id| current.is_none_or(|c| c.id != *id))
            .collect();
        retired.sort();
        if current.is_some_and(|c| c.deleted) {
            retired.pop();
        }
        for id in &retired {
            store.delete(&version_key(me, &path_key(path), id))?;
            removed += 1;
        }
    }
    let cursor = if more {
        paths.last().map(|path| (*path).clone())
    } else {
        None
    };
    Ok(Sweep {
        scanned: paths.len(),
        removed,
        cursor,
    })
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
