//! The one abstraction the sync engine sees of a remote: a flat namespace of
//! byte objects under string keys. Git, WebDAV (and later Drive/OneDrive) each
//! implement it; the engine never learns which one it is talking to.
//!
//! The contract the engine depends on:
//!
//! * `get` returns `Ok(None)` for a missing key, never an error.
//! * `put` creates or replaces, and once it returns `Ok` a following `get`
//!   returns those bytes (read-your-writes within one process).
//! * `list(prefix)` returns the objects *directly* under `prefix`, which must
//!   end in `/`. Subdirectories are not descended into and not reported.
//! * Keys are validated by every implementation before they touch a network
//!   or a filesystem: [`is_allowed_key`] is the whole allowed grammar.

use serde::Serialize;

use super::keys::is_allowed_key;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ObjectInfo {
    pub key: String,
    pub size: u64,
    /// Opaque revision token when the remote has one (a git blob id, an HTTP
    /// ETag). Used only to skip re-fetching unchanged objects.
    pub etag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    #[error("the remote rejected the credentials")]
    Unauthorized,
    #[error("the remote does not exist (check the URL and branch)")]
    NotFound,
    #[error("remote object key is not allowed: {0}")]
    InvalidKey(String),
    #[error("the remote returned more data than allowed")]
    TooLarge,
    #[error("{0}")]
    Io(String),
}

impl StoreError {
    /// Whether retrying immediately could plausibly help.
    pub fn is_transient(&self) -> bool {
        matches!(self, StoreError::Io(_))
    }
}

/// An object as read from a remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub bytes: Vec<u8>,
    /// The remote's revision token for these bytes, when it has one. Lets a
    /// caller that already saw this token skip decoding the object again.
    pub etag: Option<String>,
}

pub trait ObjectStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<Fetched>, StoreError>;
    /// The first `len` bytes of an object: enough to read a version header
    /// without transferring a whole file. `Ok(None)` when the key is missing.
    fn get_head(&self, key: &str, len: usize) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self
            .get(key)?
            .map(|f| f.bytes.into_iter().take(len).collect()))
    }
    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), StoreError>;
    /// Deleting a key that does not exist is success.
    fn delete(&self, key: &str) -> Result<(), StoreError>;
    fn list(&self, prefix: &str) -> Result<Vec<ObjectInfo>, StoreError>;
    /// Bring this process's view of the remote up to date. Called once at
    /// the start of a cycle; cheap when nothing changed.
    fn refresh(&self) -> Result<(), StoreError> {
        Ok(())
    }
    /// Make everything written since the last flush durable on the remote.
    /// Called at the end of a cycle; cheap when nothing was written.
    fn flush(&self) -> Result<(), StoreError> {
        Ok(())
    }
}

// The git and WebDAV backends validate every key with these before it
// reaches a subprocess or a URL.
pub(crate) fn ensure_key(key: &str) -> Result<(), StoreError> {
    if is_allowed_key(key) {
        Ok(())
    } else {
        Err(StoreError::InvalidKey(key.chars().take(120).collect()))
    }
}

pub(crate) fn ensure_prefix(prefix: &str) -> Result<(), StoreError> {
    // Valid prefixes: "" (everything), "/" (the root) or a key followed by "/".
    let valid = if prefix.is_empty() {
        true
    } else if let Some(head) = prefix.strip_suffix('/') {
        head.is_empty() || is_allowed_key(head)
    } else {
        false
    };
    if valid {
        Ok(())
    } else {
        Err(StoreError::InvalidKey(prefix.chars().take(120).collect()))
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
