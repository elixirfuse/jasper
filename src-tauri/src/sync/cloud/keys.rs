//! Remote layout and key classes for cloud sync.
//!
//! Everything the engine stores lives under [`ROOT`] in the remote, laid out
//! so that no two devices ever write the same object:
//!
//! ```text
//! jasper-sync/devices/<deviceId>.json                device index
//! jasper-sync/devices/<deviceId>/t/<shard>.json      that device's state table
//! jasper-sync/devices/<deviceId>/v/<pathKey>/<ULID>  immutable version objects
//! ```
//!
//! A deletion is a version object too (a tombstone: same envelope, marked
//! deleted, no content), so history, the deleted-files list and restore all
//! read one format and there is no second log to keep consistent.
//!
//! Two key classes exist. *Store keys* are the ASCII keys above and must pass
//! [`is_valid_store_key`]. *Mirror keys* are vault paths, used only for the
//! readable copy a git remote keeps at real paths, and must pass
//! [`is_syncable`] instead.

use std::collections::BTreeSet;

use jasper_core::security::validate_vault_rel_path;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const ROOT: &str = "jasper-sync";
pub const DEVICES: &str = "jasper-sync/devices/";

const IMAGES: &[&str] = &["bmp", "png", "jpg", "jpeg", "gif", "svg", "webp", "avif"];
const AUDIO: &[&str] = &["mp3", "wav", "m4a", "3gp", "flac", "ogg", "oga", "opus"];
const VIDEO: &[&str] = &["mp4", "webm", "ogv", "mov", "mkv"];
/// Always synced, never a toggle: these are what the app edits.
const ALWAYS: &[&str] = &["md", "canvas", "base"];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeysError {
    #[error("OS randomness unavailable: {0}")]
    Random(String),
}

// ── key builders ────────────────────────────────────────────────────────

pub fn device_index(device_id: &str) -> String {
    format!("{DEVICES}{device_id}.json")
}

pub fn table_prefix(device_id: &str) -> String {
    format!("{DEVICES}{device_id}/t/")
}

pub fn table_key(device_id: &str, shard: &str) -> String {
    format!("{}{shard}.json", table_prefix(device_id))
}

pub fn versions_prefix(device_id: &str, path_key: &str) -> String {
    format!("{DEVICES}{device_id}/v/{path_key}/")
}

pub fn version_key(device_id: &str, path_key: &str, ulid: &str) -> String {
    format!("{}{ulid}", versions_prefix(device_id, path_key))
}

/// A fresh device id: 16 lowercase hex characters from the OS CSPRNG.
pub fn new_device_id() -> Result<String, KeysError> {
    let mut buf = [0u8; 8];
    getrandom::fill(&mut buf).map_err(|e| KeysError::Random(e.to_string()))?;
    Ok(hex(&buf))
}

pub fn is_device_id(s: &str) -> bool {
    s.len() == 16
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// State tables are split into 16 shards so a sync touching a few files
/// rewrites one small file rather than the whole table.
pub fn shard_of(path: &str) -> String {
    let digest = Sha256::digest(path.as_bytes());
    format!("{:x}", digest[0] >> 4)
}

pub fn is_shard(s: &str) -> bool {
    s.len() == 1 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A filesystem- and URL-safe directory name for a vault path: a readable
/// ASCII stem of the path, then 16 hex of `SHA-256(path)`. Different paths
/// always differ in the suffix, and equal paths map to the same key on every
/// device and file system, whatever their case sensitivity.
pub fn path_key(path: &str) -> String {
    let suffix = hex(&Sha256::digest(path.as_bytes())[..8]);
    let mut stem = String::with_capacity(48);
    let mut pending_underscore = false;
    for c in path.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') {
            if pending_underscore && !stem.is_empty() {
                stem.push('_');
            }
            pending_underscore = false;
            stem.push(c);
        } else {
            pending_underscore = true;
        }
        if stem.len() >= 48 {
            break;
        }
    }
    let stem = stem.trim_matches(|c| c == '_' || c == '.');
    if stem.is_empty() {
        suffix
    } else {
        format!("{stem}-{suffix}")
    }
}

/// Store keys reach a remote filesystem and a URL, so they are ASCII only,
/// never hidden and never path-like.
pub fn is_valid_store_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 512
        && !key.starts_with('/')
        && !key.ends_with('/')
        && key.split('/').all(|segment| {
            !segment.is_empty()
                && segment.len() <= 200
                && !segment.starts_with('.')
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        })
}

pub fn is_allowed_key(key: &str) -> bool {
    is_valid_store_key(key) || is_syncable(key)
}

// ── what syncs ──────────────────────────────────────────────────────────

/// Structural and safety gate for anything that may travel in either
/// direction: a valid vault-relative path with no hidden component. That
/// excludes `.jasper/` outright, so a remote can never plant a plugin,
/// theme or settings file.
pub fn is_syncable(rel: &str) -> bool {
    validate_vault_rel_path(rel).is_ok()
        && rel.split('/').all(|c| !c.starts_with('.'))
        && !is_sync_area(rel)
}

/// The top-level folder a remote reserves for the engine's own state. A
/// vault folder of that name never syncs: the readable copy a git remote
/// keeps at real paths would otherwise write a note over a device table.
fn is_sync_area(rel: &str) -> bool {
    rel.split('/')
        .next()
        .is_some_and(|first| first.eq_ignore_ascii_case(ROOT))
}

fn default_true() -> bool {
    true
}

/// Per-type toggles, matching Obsidian's defaults: media on, everything
/// unrecognised off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncTypes {
    #[serde(default = "default_true")]
    pub image: bool,
    #[serde(default = "default_true")]
    pub audio: bool,
    #[serde(default = "default_true")]
    pub video: bool,
    #[serde(default = "default_true")]
    pub pdf: bool,
    #[serde(default)]
    pub other: bool,
}

impl Default for SyncTypes {
    fn default() -> Self {
        Self {
            image: true,
            audio: true,
            video: true,
            pdf: true,
            other: false,
        }
    }
}

impl SyncTypes {
    fn allows(&self, rel: &str) -> bool {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let ext = match name.rfind('.') {
            Some(i) if i + 1 < name.len() => &name[i + 1..],
            _ => "",
        };
        let is = |list: &[&str]| list.iter().any(|c| c.eq_ignore_ascii_case(ext));
        is(ALWAYS)
            || (self.image && is(IMAGES))
            || (self.audio && is(AUDIO))
            || (self.video && is(VIDEO))
            || (self.pdf && ext.eq_ignore_ascii_case("pdf"))
            || self.other
    }
}

/// The key two paths share on a case-insensitive file system. macOS also
/// treats `é` and `e` + U+0301 as one name, so both are composed first
/// (Latin range, `jasper_core::unicode_fold::to_nfc`).
pub fn case_key(path: &str) -> String {
    jasper_core::unicode_fold::to_nfc(path).to_lowercase()
}

/// True for Markdown notes, the only file type the engine merges line by line.
pub fn is_markdown(rel: &str) -> bool {
    rel.rsplit('/')
        .next()
        // Bytes, not text: the third one from the end can be inside a character.
        .map(str::as_bytes)
        .is_some_and(|name| name.len() > 3 && name[name.len() - 3..].eq_ignore_ascii_case(b".md"))
}

/// What the user chose to sync. Stored per device, never in the vault.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SyncFilter {
    #[serde(default)]
    pub excluded_folders: BTreeSet<String>,
    #[serde(default)]
    pub types: SyncTypes,
}

impl SyncFilter {
    pub fn allows(&self, rel: &str) -> bool {
        is_syncable(rel) && !self.excludes(rel) && self.types.allows(rel)
    }

    /// Folder comparison is case-insensitive: the same vault can sit on a
    /// case-insensitive file system, where `Templates/` and `templates/` are
    /// one folder. The user types the name, so its accents may be encoded
    /// differently than on disk too.
    pub fn excludes(&self, rel: &str) -> bool {
        // Asked for every path of every cycle, and most vaults exclude nothing.
        if self.excluded_folders.is_empty() {
            return false;
        }
        let rel = case_key(rel);
        self.excluded_folders.iter().any(|folder| {
            let folder = case_key(folder.trim_matches('/'));
            !folder.is_empty()
                && rel
                    .strip_prefix(&folder)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    }

    /// Normalize a user-entered folder list: trim, drop slashes and blanks.
    pub fn normalize_folders(folders: impl IntoIterator<Item = String>) -> BTreeSet<String> {
        folders
            .into_iter()
            .map(|f| f.trim().trim_matches('/').to_owned())
            .filter(|f| !f.is_empty() && is_syncable(f))
            .take(256)
            .collect()
    }
}

/// How long the engine waits before syncing a file it just synced again.
/// Obsidian's re-sync throttle: a file that is being rewritten in a loop is
/// not uploaded on every pass.
pub fn throttle_secs(size: u64) -> u64 {
    if size < 10 * 1024 {
        10
    } else if size < 100 * 1024 {
        20
    } else {
        30
    }
}

const NAME_LIMIT: usize = 255;

/// `Notes/a.md`, synced from a device called "Phone" at `2026-12-12 10-30`,
/// becomes `Notes/a (Conflicted copy Phone 2026-12-12 10-30).md`. The folder
/// and the extension are kept, so the copy sits next to the file and still
/// opens as the same type.
pub fn conflict_copy_path(rel: &str, device: &str, stamp: &str) -> String {
    let (dir, name) = rel.rsplit_once('/').map_or(("", rel), |(d, n)| (d, n));
    let (stem, ext) = name.split_at(name.rfind('.').unwrap_or(name.len()));
    let (device, stamp) = (file_name_part(device), file_name_part(stamp));
    let suffix = format!(" (Conflicted copy {device} {stamp}){ext}");
    // Shorten the stem, never the suffix: a file name is limited to 255
    // bytes on every file system Jasper supports.
    let room = NAME_LIMIT.saturating_sub(suffix.len()).min(stem.len());
    let mut cut = room;
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    let stem = &stem[..cut];
    match (dir.is_empty(), stem.is_empty()) {
        (true, _) => format!("{stem}{suffix}"),
        (false, true) => format!("{dir}/{suffix}"),
        (false, false) => format!("{dir}/{stem}{suffix}"),
    }
}

/// Keep only what every file system accepts in a name; drop the rest.
fn file_name_part(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `2026-12-12 10-30` in the user's own time zone, for names they read.
pub fn local_stamp() -> String {
    let (date, (hour, minute, _)) = crate::periodic_notes::now_local_date_hms();
    format!(
        "{}-{:02}-{:02} {:02}-{:02}",
        date.year, date.month, date.day, hour, minute
    )
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0xf) as usize] as char);
    }
    out
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
