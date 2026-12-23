//! Whether one version of a file was made knowing another. Each version
//! names the one it replaced, so the answer is in that chain, however many
//! versions other devices wrote since.

use super::history::HEAD_BYTES;
use super::keys::{path_key, version_key};
use super::object::{read_header, VersionHeader};
use super::remote::RemoteEntry;
use super::state::Origin;
use super::store::{ObjectStore, StoreError};
use super::ulid;

/// Reads one answer may cost. The chain comes from the remote, and a device
/// that was away for long finds many versions, each a round trip.
const MAX_READS: usize = 128;

/// Whether the chain of versions behind `newest` leads to `ancestor`.
///
/// `false` when it cannot be told: a link that retention removed, one that is
/// damaged, or a chain longer than [`MAX_READS`]. The caller then treats the
/// two as edits that never met, which keeps both texts. Failing to reach the
/// remote is an error instead: the same question has an answer next time.
pub fn descends(
    store: &dyn ObjectStore,
    others: &[String],
    path: &str,
    newest: &RemoteEntry,
    header: &VersionHeader,
    ancestor: &str,
) -> Result<bool, StoreError> {
    walk(store, others, path, newest, header, ancestor).map(|walk| walk == Walk::Found)
}

/// How following a chain down to one version ended.
#[derive(Debug, PartialEq, Eq)]
enum Walk {
    Found,
    /// The chain goes on below that version without holding it.
    Passed,
    /// It began after that version: the file was made without it.
    Began,
    /// It could not be followed that far.
    Lost,
}

fn walk(
    store: &dyn ObjectStore,
    others: &[String],
    path: &str,
    newest: &RemoteEntry,
    header: &VersionHeader,
    ancestor: &str,
) -> Result<Walk, StoreError> {
    let key = path_key(path);
    let (mut at, mut dev) = (newest.id.clone(), newest.dev.as_str());
    let mut prev = header.prev.clone();
    let mut first = prev.is_none() && header.prev_path.is_none();
    let mut reads = 0;
    while let Some(id) = prev.take() {
        if id == ancestor {
            return Ok(Walk::Found);
        }
        // Ids grow along a chain. Once below the ancestor it cannot appear
        // any more, and a chain that does not go down could be a loop.
        if !ulid::is_valid(&id) || id >= at {
            return Ok(Walk::Lost);
        }
        if id.as_str() < ancestor {
            return Ok(Walk::Passed);
        }
        // A header names the version it replaced, not the device holding it.
        // That is most often the device that wrote the next one.
        let holders = std::iter::once(dev).chain(
            others
                .iter()
                .map(String::as_str)
                .filter(|other| *other != dev),
        );
        for holder in holders {
            if reads == MAX_READS {
                return Ok(Walk::Lost);
            }
            reads += 1;
            let Some(head) = store.get_head(&version_key(holder, &key, &id), HEAD_BYTES)? else {
                continue;
            };
            // Before a rename the file had another path and other versions.
            let header = read_header(&head)
                .ok()
                .filter(|h| h.path == path && h.prev_path.is_none());
            first = header.as_ref().is_some_and(|h| h.prev.is_none());
            prev = header.and_then(|h| h.prev);
            dev = holder;
            break;
        }
        at = id;
    }
    Ok(if first { Walk::Began } else { Walk::Lost })
}

/// Own versions stepped back over by [`common`].
const MAX_STEPS: usize = 16;

/// The version two chains split at: the newest one behind `newest` that is
/// also `mine` or behind it. A device can upload more than once before it
/// sees that another one was at work, and the other then knows none of those
/// uploads. Merged against one of them, everything it holds looks like text
/// the other device took out.
///
/// A version with the very text of `newest` does as well, wherever it is in
/// the other chain: merged against it, nothing looks taken out.
///
/// `None` when there is no such version: the two files were made apart, or
/// what came before is gone. Where the other chain cannot be followed (the
/// reasons [`descends`] has for not telling), the newest version not known to
/// be missing from it.
pub fn common(
    store: &dyn ObjectStore,
    devices: &[String],
    path: &str,
    newest: &RemoteEntry,
    header: &VersionHeader,
    mine: &Origin,
) -> Result<Option<Origin>, StoreError> {
    let key = path_key(path);
    let read = |id: &str, dev: &str| -> Result<Option<VersionHeader>, StoreError> {
        let head = store.get_head(&version_key(dev, &key, id), HEAD_BYTES)?;
        Ok(head
            .and_then(|head| read_header(&head).ok())
            .filter(|h| h.path == path && !h.deleted))
    };
    let mut at = mine.clone();
    for _ in 0..MAX_STEPS {
        if at.hash == newest.hash {
            return Ok(Some(at));
        }
        match walk(store, devices, path, newest, header, &at.id)? {
            Walk::Found | Walk::Lost => return Ok(Some(at)),
            Walk::Began => return Ok(None),
            Walk::Passed => {}
        }
        let before = read(&at.id, &at.dev)?
            .filter(|h| h.prev_path.is_none())
            .and_then(|h| h.prev)
            .filter(|id| ulid::is_valid(id) && *id < at.id);
        let Some(id) = before else { return Ok(None) };
        let mut found = None;
        for dev in std::iter::once(&at.dev).chain(devices.iter().filter(|dev| **dev != at.dev)) {
            if let Some(header) = read(&id, dev)? {
                found = Some(Origin {
                    id: id.clone(),
                    dev: dev.clone(),
                    hash: header.hash,
                });
                break;
            }
        }
        let Some(found) = found else { return Ok(None) };
        at = found;
    }
    Ok(Some(at))
}

#[cfg(test)]
#[path = "lineage_tests.rs"]
mod tests;
