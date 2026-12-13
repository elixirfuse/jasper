//! The version object: the one envelope every synced file version travels in.
//!
//! ```text
//! "JSV1" | u32 LE header length | JSON header | content bytes
//! ```
//!
//! A tombstone (a deletion) is the same envelope with `deleted: true` and no
//! content, so history, restore and the deleted-files list all read one
//! format. Objects are immutable once written, and everything in them comes
//! from a remote at some point, so [`split`] validates rather than trusts:
//! size caps, path safety and a content hash check.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::keys::{self, is_syncable};
use crate::fsio::MAX_BINARY_FILE_SIZE;

pub const MAGIC: &[u8; 4] = b"JSV1";
const HEADER_LEN_BYTES: usize = 4;
/// Headers are a few hundred bytes; this only bounds a hostile object.
pub const MAX_HEADER_BYTES: usize = 16 * 1024;
pub const MAX_OBJECT_BYTES: usize =
    MAX_BINARY_FILE_SIZE as usize + MAGIC.len() + HEADER_LEN_BYTES + MAX_HEADER_BYTES;
pub const MAX_DEVICE_NAME: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionHeader {
    /// Vault-relative path this version belongs to.
    pub path: String,
    /// ULID of the version this one replaces: the one its writer had
    /// agreed on before. Chains a history together explicitly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev: Option<String>,
    /// Set on the first version after a rename: the path it moved from, so
    /// the history of the file follows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_path: Option<String>,
    /// Wall-clock milliseconds when the version was created.
    pub ts: u64,
    /// The file's own modification time, preserved across devices.
    pub mtime: u64,
    pub size: u64,
    /// SHA-256 hex of the content; empty for a tombstone.
    #[serde(default)]
    pub hash: String,
    /// Display name of the device that created the version.
    #[serde(default)]
    pub device: String,
    #[serde(default)]
    pub deleted: bool,
}

impl VersionHeader {
    pub fn tombstone(path: &str, prev: Option<&str>, ts: u64, mtime: u64, device: &str) -> Self {
        Self {
            path: path.to_owned(),
            prev: prev.map(str::to_owned),
            prev_path: None,
            ts,
            mtime,
            size: 0,
            hash: String::new(),
            device: device.to_owned(),
            deleted: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ObjectError {
    #[error("not a Jasper sync object")]
    BadMagic,
    #[error("object is {0} bytes, above the {1} byte limit")]
    TooLarge(usize, usize),
    #[error("object is truncated")]
    Truncated,
    #[error("header declares {0} bytes, above the limit")]
    HeaderTooLarge(usize),
    #[error("unreadable header: {0}")]
    BadHeader(String),
    #[error("object names a path that may not sync: {0}")]
    NotSyncablePath(String),
    #[error("content is {0} bytes but the header says {1}")]
    SizeMismatch(u64, u64),
    #[error("content does not match its hash")]
    HashMismatch,
}

pub fn hash_hex(content: &[u8]) -> String {
    keys::hex(&Sha256::digest(content))
}

pub fn encode(header: &VersionHeader, content: &[u8]) -> Vec<u8> {
    let json = serde_json::to_vec(header).expect("VersionHeader always serializes");
    let mut out = Vec::with_capacity(HEADER_LEN_BYTES + 4 + json.len() + content.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&u32::try_from(json.len()).unwrap_or(u32::MAX).to_le_bytes());
    out.extend_from_slice(&json);
    out.extend_from_slice(content);
    out
}

/// Parse only the header, from however much of the object was read. History
/// listings read this much of each version and no more.
pub fn read_header(bytes: &[u8]) -> Result<VersionHeader, ObjectError> {
    read_span(bytes).map(|(header, _)| header)
}

/// The header and the offset where the content starts.
fn read_span(bytes: &[u8]) -> Result<(VersionHeader, usize), ObjectError> {
    if bytes.len() > MAX_OBJECT_BYTES {
        return Err(ObjectError::TooLarge(bytes.len(), MAX_OBJECT_BYTES));
    }
    if bytes.len() < HEADER_LEN_BYTES + 4 {
        return Err(ObjectError::Truncated);
    }
    if &bytes[..HEADER_LEN_BYTES] != MAGIC {
        return Err(ObjectError::BadMagic);
    }
    // `bytes[..8]` is known to exist by the length check above.
    let len_bytes: [u8; 4] = bytes[HEADER_LEN_BYTES..HEADER_LEN_BYTES + 4]
        .try_into()
        .unwrap_or_default();
    let header_len = u32::from_le_bytes(len_bytes) as usize;
    if header_len > MAX_HEADER_BYTES {
        return Err(ObjectError::HeaderTooLarge(header_len));
    }
    let body_at = HEADER_LEN_BYTES + 4 + header_len;
    if bytes.len() < body_at {
        return Err(ObjectError::Truncated);
    }
    let header: VersionHeader = serde_json::from_slice(&bytes[HEADER_LEN_BYTES + 4..body_at])
        .map_err(|e| ObjectError::BadHeader(e.to_string()))?;
    Ok((header, body_at))
}

/// Split and fully validate an object. The returned content borrows `bytes`.
pub fn split(bytes: &[u8]) -> Result<(VersionHeader, &[u8]), ObjectError> {
    let (header, body_at) = read_span(bytes)?;
    let content = &bytes[body_at..];
    // Fewer content bytes than the header promises means the object was cut
    // short; report that rather than a hash or size mismatch.
    if !header.deleted && u64::try_from(content.len()).unwrap_or(u64::MAX) < header.size {
        return Err(ObjectError::Truncated);
    }
    validate(&header, content)?;
    Ok((header, content))
}

fn validate(header: &VersionHeader, content: &[u8]) -> Result<(), ObjectError> {
    if !is_syncable(&header.path) {
        return Err(ObjectError::NotSyncablePath(header.path.clone()));
    }
    if header
        .prev
        .as_deref()
        .is_some_and(|p| !super::ulid::is_valid(p))
    {
        return Err(ObjectError::BadHeader("invalid previous version id".into()));
    }
    if header.prev_path.as_deref().is_some_and(|p| !is_syncable(p)) {
        return Err(ObjectError::NotSyncablePath(
            header.prev_path.clone().unwrap_or_default(),
        ));
    }
    if header.device.encode_utf16().count() > MAX_DEVICE_NAME {
        return Err(ObjectError::BadHeader("device name too long".into()));
    }
    if header.deleted {
        if !content.is_empty() || !header.hash.is_empty() {
            return Err(ObjectError::BadHeader("tombstone carries content".into()));
        }
        return Ok(());
    }
    let size = u64::try_from(content.len()).unwrap_or(u64::MAX);
    if size != header.size {
        return Err(ObjectError::SizeMismatch(size, header.size));
    }
    if !is_hash(&header.hash) || hash_hex(content) != header.hash {
        // Same message for both: a wrong-length hash and a mismatched one
        // are the same "this object is not what it claims" failure.
        return Err(ObjectError::HashMismatch);
    }
    Ok(())
}

pub fn is_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
#[path = "object_tests.rs"]
mod tests;
