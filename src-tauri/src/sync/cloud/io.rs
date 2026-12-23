//! What the sync engine may do to a vault, and nothing more.
//!
//! The engine is written against this one trait, so its rules are tested on
//! a plain folder ([`direct::DirectIo`]) and run unchanged on the real vault
//! through the session-backed implementation in the commands layer.
//!
//! Every path the engine hands here has already passed [`is_syncable`]; an
//! implementation must still resolve it inside the vault itself, because
//! that check is the engine's and the containment is the vault's.

use std::path::Path;

use super::keys::SyncFilter;

/// A file as the scan saw it. Reading is separate: most files are known
/// unchanged from these two numbers alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalStat {
    pub rel: String,
    pub size: u64,
    pub mtime_ms: u64,
}

/// The message of an IO error that means the vault is no longer open for
/// this IO: the window was switched or closed under a cycle. The cycle then
/// ends at once and records no failure, because nothing is wrong with a file.
pub const CLOSED: &str = "the vault was closed";

/// The message of a write or delete that was not made because the file is no
/// longer the one the scan saw: the user saved, created or removed it since.
/// Not a failure either: the next cycle decides again from what is there.
pub const MOVED: &str = "the file changed on disk";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IoError {
    #[error("the file is larger than the sync size limit")]
    TooLarge,
    #[error("the file is gone")]
    NotFound,
    #[error("{0}")]
    Io(String),
}

pub trait VaultIo: Send + Sync {
    /// Name of the vault folder, shown to other devices when they connect.
    fn vault_label(&self) -> String;

    /// Every syncable file the filter lets through, without reading any. An
    /// error means the vault could not be seen whole: a folder that would
    /// not open, a disk that is gone. The cycle then stops, because the files
    /// an incomplete scan leaves out would look deleted.
    fn scan(&self, filter: &SyncFilter) -> Result<Vec<LocalStat>, String>;

    fn stat(&self, rel: &str) -> Result<Option<LocalStat>, String>;

    /// Whether a scan would list a file under exactly this name now.
    fn listed(&self, rel: &str) -> Result<bool, String>;

    /// A file's bytes, refusing anything above `max`.
    fn read(&self, rel: &str, max: u64) -> Result<Vec<u8>, IoError>;

    /// Create or replace a file, but only while it is still `expected` (what
    /// the scan saw; `None` for no file), else fail with [`MOVED`]. `mtime_ms`
    /// restores a version's own modification time; `None` leaves it as now.
    /// Returns the file as this write left it, which is what the base
    /// records. An implementation must compare, write and look again with
    /// nothing of the app's own in between: a save recorded as synced is
    /// never uploaded.
    fn write(
        &self,
        rel: &str,
        bytes: &[u8],
        mtime_ms: Option<u64>,
        expected: Option<&LocalStat>,
    ) -> Result<LocalStat, String>;

    /// Remove a file the way the vault's delete mode says, but only while it
    /// is still `expected`, else fail with [`MOVED`]. Already gone is fine.
    fn delete(&self, rel: &str, expected: &LocalStat) -> Result<(), String>;

    /// The user restored a version. Unlike a download this is one of the
    /// app's own saves, so it takes the same path a save would.
    fn restore(&self, rel: &str, bytes: &[u8]) -> Result<LocalStat, String>;

    /// Keep a copy of text that sync is about to displace, in File Recovery.
    /// Best effort: nothing is failed when it does not work.
    fn preserve(&self, rel: &str, bytes: &[u8]);
}

/// Modification time in epoch milliseconds; `0` when the system has none.
pub(crate) fn mtime_ms(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The file at `abs` as it is on disk; `None` when nothing is there.
pub(crate) fn stat_of(abs: &Path, rel: &str) -> Result<Option<LocalStat>, String> {
    let meta = match std::fs::metadata(abs) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    Ok(Some(LocalStat {
        rel: rel.to_owned(),
        size: meta.len(),
        mtime_ms: mtime_ms(&meta),
    }))
}

/// The file at `rel` by the rules of [`walk_folder`], to compare with what a
/// scan saw. A link or a folder in the way is an error and not [`MOVED`]: it
/// is there on every cycle, and the scan reports such a path as free, so
/// writing would go through the link to a file nobody meant.
pub(crate) fn scanned_stat(root: &Path, rel: &str) -> Result<Option<LocalStat>, String> {
    let mut at = root.to_path_buf();
    let mut found = None;
    for part in rel.split('/') {
        at.push(part);
        let meta = match std::fs::symlink_metadata(&at) {
            Ok(meta) => meta,
            Err(e) if vanished(&e) => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        if meta.is_symlink() {
            return Err("a link is in the way".into());
        }
        found = Some(meta);
    }
    match found {
        Some(meta) if meta.is_file() => Ok(Some(LocalStat {
            rel: rel.to_owned(),
            size: meta.len(),
            mtime_ms: mtime_ms(&meta),
        })),
        _ => Err("something that is not a file is in the way".into()),
    }
}

/// Whether [`walk_folder`] would come across a file named `rel`. A link or a
/// folder in its place is no file. The folders are read because a lookup is
/// not enough: after a rename from `note.md` to `Note.md`, a disk that ignores
/// case (or the encoding of accents) answers for the old name too.
pub(crate) fn is_listed(root: &Path, rel: &str) -> Result<bool, String> {
    // Most files asked about are really gone, and that is quick to tell.
    if std::fs::symlink_metadata(root.join(rel)).is_err_and(|e| vanished(&e)) {
        return Ok(false);
    }
    let mut dir = root.to_path_buf();
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        match kind_in(&dir, part) {
            Ok(Some(kind)) if parts.peek().is_some() && kind.is_dir() => dir.push(part),
            Ok(Some(kind)) => return Ok(parts.peek().is_none() && kind.is_file()),
            Ok(None) => return Ok(false),
            Err(e) if vanished(&e) => return Ok(false),
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(false)
}

/// What the entry with exactly this name in a folder is.
fn kind_in(dir: &Path, name: &str) -> std::io::Result<Option<std::fs::FileType>> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name() == name {
            return entry.file_type().map(Some);
        }
    }
    Ok(None)
}

/// The scan every folder-backed vault uses: hidden entries never travel, a
/// symlink is neither a file nor a folder (it is never followed), and one
/// failure fails the whole scan.
pub(crate) fn walk_folder(root: &Path, filter: &SyncFilter) -> Result<Vec<LocalStat>, String> {
    let mut out = Vec::new();
    walk(root, "", filter, &mut out).map_err(|e| e.to_string())?;
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

/// An entry that disappears between listing and reading is a race with an
/// editor, not a fault; everything else is.
fn vanished(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
}

fn walk(
    dir: &Path,
    rel: &str,
    filter: &SyncFilter,
    out: &mut Vec<LocalStat>,
) -> std::io::Result<()> {
    let mut entries = std::fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        // Hidden files and folders never travel: `.jasper/`, `.git/`, `.trash/`.
        if name.starts_with('.') {
            continue;
        }
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(e) if vanished(&e) => continue,
            Err(e) => return Err(e),
        };
        let child = if rel.is_empty() {
            name.to_owned()
        } else {
            format!("{rel}/{name}")
        };
        if kind.is_dir() {
            if super::keys::is_syncable(&child) && !filter.excludes(&child) {
                walk(&entry.path(), &child, filter, out)?;
            }
        } else if kind.is_file() && filter.allows(&child) {
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(e) if vanished(&e) => continue,
                Err(e) => return Err(e),
            };
            out.push(LocalStat {
                rel: child,
                size: meta.len(),
                mtime_ms: mtime_ms(&meta),
            });
        }
    }
    Ok(())
}

/// True when the vault sits in a folder another program syncs on its own
/// (Dropbox, iCloud Drive, OneDrive). Two engines rewriting the same files
/// race each other and multiply versions, so connecting is warned against.
pub fn in_cloud_folder(root: &Path) -> bool {
    root.components().any(|component| {
        let lower = component.as_os_str().to_string_lossy().to_lowercase();
        // The folders the desktop clients make, and no other name: a folder
        // of the user's own that merely begins the same way is not theirs.
        matches!(lower.as_str(), "dropbox" | "onedrive" | "mobile documents")
            || lower.starts_with("dropbox (")
            || lower.starts_with("onedrive -")
            || lower.starts_with("onedrive-")
    })
}

#[cfg(test)]
#[path = "io_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "direct.rs"]
pub mod direct;
