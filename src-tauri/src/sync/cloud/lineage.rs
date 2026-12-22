//! Whether one version of a file was made knowing another. Each version
//! names the one it replaced, so the answer is in that chain, however many
//! versions other devices wrote since.

use super::history::HEAD_BYTES;
use super::keys::{path_key, version_key};
use super::object::{read_header, VersionHeader};
use super::remote::RemoteEntry;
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
    let key = path_key(path);
    let (mut at, mut dev) = (newest.id.clone(), newest.dev.as_str());
    let mut prev = header.prev.clone();
    let mut reads = 0;
    while let Some(id) = prev.take() {
        if id == ancestor {
            return Ok(true);
        }
        // Ids grow along a chain. Once below the ancestor it cannot appear
        // any more, and a chain that does not go down could be a loop.
        if !ulid::is_valid(&id) || id.as_str() < ancestor || id >= at {
            return Ok(false);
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
                return Ok(false);
            }
            reads += 1;
            let Some(head) = store.get_head(&version_key(holder, &key, &id), HEAD_BYTES)? else {
                continue;
            };
            // Before a rename the file had another path and other versions.
            prev = read_header(&head)
                .ok()
                .filter(|h| h.path == path && h.prev_path.is_none())
                .and_then(|h| h.prev);
            dev = holder;
            break;
        }
        at = id;
    }
    Ok(false)
}

#[cfg(test)]
#[path = "lineage_tests.rs"]
mod tests;
