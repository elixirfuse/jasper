//! Scoped, revocable capability handles for user-picked files and folders
//! outside the vault (`jasper.fs.pickFile`, `jasper.fs.pickDirectory`).
//!
//! Security invariants:
//! - Handles are minted only from a Rust-owned native picker dialog.
//! - Sensitive locations (`~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.kube`,
//!   `~/.config/gcloud`, app config dir, OS system dirs) are refused even if
//!   picked, and so is every folder that contains one of them.
//! - Every read/write/list re-validates containment against the canonical
//!   handle root and rejects traversal, absolute paths, and Windows hazards.
//! - Read-only handles strictly refuse writes.
//! - Handles are session-only (cleared on vault close/switch or plugin revoke).

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::Serialize;

use crate::VaultError;

pub const MAX_FS_HANDLES: usize = 64;
pub const MAX_HANDLE_IO_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_HANDLE_LIST_ENTRIES: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HandleKind {
    File,
    Dir,
}

#[derive(Debug, Clone)]
pub struct FsHandleEntry {
    pub plugin_id: String,
    pub root: PathBuf,
    pub kind: HandleKind,
    pub writable: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FsHandleDescriptor {
    pub handle_id: String,
    pub name: String,
    pub kind: HandleKind,
    pub writable: bool,
}

fn new_handle_id() -> String {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).expect("OS CSPRNG (getrandom) failed");
    let mut out = String::with_capacity(32);
    for b in &buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn norm_cmp(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    // `canonicalize` on Windows returns `\\?\C:\…`, which never matched `C:\…`.
    let s = s.strip_prefix("//?/").unwrap_or(&s).to_owned();
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        s.to_ascii_lowercase()
    } else {
        s
    }
}

fn is_under(path: &Path, base: &Path) -> bool {
    let p = norm_cmp(path);
    let b = norm_cmp(base);
    let b = b.trim_end_matches('/');
    p == b || p.starts_with(&format!("{b}/"))
}

/// Either one contains the other. A handle reaches everything below its root,
/// so the parent of a protected folder is as sensitive as the folder itself.
fn overlaps(path: &Path, blocked: &Path) -> bool {
    is_under(path, blocked) || is_under(blocked, path)
}

/// Refuse credential stores, OS internals, Jasper's own config directory, and
/// any folder that contains one of them.
pub fn is_sensitive_path(path: &Path, app_config_dir: Option<&Path>) -> bool {
    if let Some(cfg) = app_config_dir {
        let canon_cfg = std::fs::canonicalize(cfg).unwrap_or_else(|_| cfg.to_path_buf());
        if overlaps(path, &canon_cfg) {
            return true;
        }
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    if let Some(home) = home {
        let canon_home = std::fs::canonicalize(&home).unwrap_or(home);
        for sub in [
            ".ssh",
            ".gnupg",
            ".aws",
            ".kube",
            ".config/gcloud",
            ".password-store",
            "Library/Keychains",
        ] {
            if overlaps(path, &canon_home.join(sub)) {
                return true;
            }
        }
    }
    for sys in [
        "/etc",
        "/System",
        "/private/etc",
        "/Library/Keychains",
        "C:\\Windows",
        "C:\\Program Files",
        "C:\\Program Files (x86)",
    ] {
        if overlaps(path, Path::new(sys)) {
            return true;
        }
    }
    false
}

/// Validate a relative path inside a handle and resolve it safely under `handle.root`.
/// When `for_write` is true, the target itself may not exist yet (its parent must).
pub fn resolve_in_handle(
    handle: &FsHandleEntry,
    rel_path: Option<&str>,
    for_write: bool,
) -> Result<PathBuf, VaultError> {
    let rel = rel_path.unwrap_or("").trim();
    match handle.kind {
        HandleKind::File => {
            if !rel.is_empty() {
                return Err(VaultError::InvalidPath(
                    "relative path is not allowed on a file handle".into(),
                ));
            }
            let canon = std::fs::canonicalize(&handle.root).map_err(|_| VaultError::NotFound)?;
            if canon != handle.root {
                return Err(VaultError::OutsideVault);
            }
            Ok(canon)
        }
        HandleKind::Dir => {
            let canon_root =
                std::fs::canonicalize(&handle.root).map_err(|_| VaultError::NotFound)?;
            if canon_root != handle.root {
                return Err(VaultError::OutsideVault);
            }
            if rel.is_empty() {
                return Ok(canon_root);
            }
            let cleaned = rel.replace('\\', "/");
            if cleaned.starts_with('/') || cleaned.contains('\0') {
                return Err(VaultError::InvalidPath("absolute path not allowed".into()));
            }
            let mut joined = canon_root.clone();
            let parts: Vec<&str> = cleaned.split('/').filter(|s| !s.is_empty()).collect();
            for (i, part) in parts.iter().enumerate() {
                if *part == "." || *part == ".." || part.contains(':') {
                    return Err(VaultError::InvalidPath("path traversal not allowed".into()));
                }
                let p = Path::new(part);
                if p.components().any(|c| !matches!(c, Component::Normal(_))) {
                    return Err(VaultError::InvalidPath("invalid path component".into()));
                }
                if jasper_core::security::validate_component_name(std::ffi::OsStr::new(part))
                    .is_err()
                {
                    return Err(VaultError::InvalidPath("invalid filename".into()));
                }
                let is_last = i + 1 == parts.len();
                joined.push(part);
                if for_write && is_last {
                    // Ensure parent is contained and leaf is not a symlink escaping root.
                    let parent = joined.parent().ok_or(VaultError::OutsideVault)?;
                    let canon_parent =
                        std::fs::canonicalize(parent).map_err(|_| VaultError::NotFound)?;
                    if !canon_parent.starts_with(&canon_root) {
                        return Err(VaultError::OutsideVault);
                    }
                    if joined.symlink_metadata().is_ok() {
                        let canon_leaf =
                            std::fs::canonicalize(&joined).map_err(|_| VaultError::OutsideVault)?;
                        if !canon_leaf.starts_with(&canon_root) {
                            return Err(VaultError::OutsideVault);
                        }
                    }
                    return Ok(joined);
                }
            }
            let canon = std::fs::canonicalize(&joined).map_err(|_| VaultError::NotFound)?;
            if !canon.starts_with(&canon_root) {
                return Err(VaultError::OutsideVault);
            }
            Ok(canon)
        }
    }
}

/// Write `bytes` over a picked file (or a new one) through a temp file beside
/// it, keeping the permissions the file had.
pub fn replace_picked_file(target: &Path, bytes: &[u8]) -> Result<(), VaultError> {
    let io = |e: std::io::Error| VaultError::Io(e.to_string());
    let parent = target.parent().ok_or(VaultError::OutsideVault)?;
    let tmp = parent.join(format!(".jasper-plugin-{}", crate::fsio::tmp_suffix()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(io)?;
    // Before the text goes in, so a private file is never readable by others,
    // not even as a temp file. Best effort: some network drives refuse chmod.
    // Unix only: a read-only flag on Windows would make the rename fail.
    #[cfg(unix)]
    if let Ok(meta) = std::fs::metadata(target) {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        let _ = file.set_permissions(std::fs::Permissions::from_mode(mode));
    }
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file); // Windows does not rename an open file
    written
        .and_then(|()| std::fs::rename(&tmp, target))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
        .map_err(io)
}

/// Per-vault capability handle store. Cleared on teardown.
#[derive(Debug, Default)]
pub struct PluginFsHandles(Mutex<HashMap<String, FsHandleEntry>>);

impl PluginFsHandles {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, FsHandleEntry>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn mint(
        &self,
        plugin_id: &str,
        raw_path: &Path,
        kind: HandleKind,
        writable: bool,
        app_config_dir: Option<&Path>,
    ) -> Result<FsHandleDescriptor, VaultError> {
        let canon = std::fs::canonicalize(raw_path).map_err(|_| VaultError::NotFound)?;
        match kind {
            HandleKind::File if !canon.is_file() => {
                return Err(VaultError::InvalidPath(
                    "selected path is not a file".into(),
                ));
            }
            HandleKind::Dir if !canon.is_dir() => {
                return Err(VaultError::InvalidPath(
                    "selected path is not a folder".into(),
                ));
            }
            _ => {}
        }
        if is_sensitive_path(&canon, app_config_dir) {
            return Err(VaultError::InvalidPath(
                "access refused: this is, or contains, a protected location".into(),
            ));
        }
        let mut map = self.lock();
        if map.len() >= MAX_FS_HANDLES {
            return Err(VaultError::Io("too many open file handles".into()));
        }
        let handle_id = new_handle_id();
        let name = canon
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| canon.to_string_lossy().into_owned());
        map.insert(
            handle_id.clone(),
            FsHandleEntry {
                plugin_id: plugin_id.to_owned(),
                root: canon,
                kind,
                writable,
            },
        );
        Ok(FsHandleDescriptor {
            handle_id,
            name,
            kind,
            writable,
        })
    }

    pub fn get(&self, handle_id: &str) -> Option<FsHandleEntry> {
        self.lock().get(handle_id).cloned()
    }

    pub fn revoke(&self, handle_id: &str) -> bool {
        self.lock().remove(handle_id).is_some()
    }

    pub fn revoke_plugin(&self, plugin_id: &str) {
        self.lock().retain(|_, entry| entry.plugin_id != plugin_id);
    }

    pub fn clear(&self) {
        self.lock().clear();
    }
}

#[cfg(test)]
#[path = "plugin_fs_handles_tests.rs"]
mod tests;
