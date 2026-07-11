use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::{DirEntry, WalkDir};

use super::{FileStat, VaultError, MAX_BINARY_FILE_SIZE, MAX_TEXT_FILE_SIZE};
use crate::security::{resolve_in_vault, FileNode};

/// Stat a vault-relative path. Resolves through the same containment guard as
/// every other op, then reads `modified()`/`created()`/`len()`. `ctime_ms`
/// falls back to `mtime_ms` when the platform exposes no birthtime.
pub fn stat_at(root: &Path, rel: &str) -> Result<FileStat, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    let meta = std::fs::metadata(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })?;
    let size = meta.len();
    let mtime_ms = system_time_to_ms(meta.modified().ok());
    // `created()` is unavailable on some platforms/filesystems — fall back to
    // mtime so callers always get a sensible creation timestamp.
    let ctime_ms = match meta.created() {
        Ok(t) => system_time_to_ms(Some(t)),
        Err(_) => mtime_ms,
    };
    Ok(FileStat {
        size,
        mtime_ms,
        ctime_ms,
    })
}

/// Convert an optional `SystemTime` to epoch milliseconds. `None` → 0.
fn system_time_to_ms(t: Option<SystemTime>) -> u128 {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Probe whether the filesystem at `root` is case-insensitive.
///
/// Mirrors Obsidian's `testInsensitive()`: writes a temp file with an
/// upper-case marker name, then checks whether the lower-cased path also
/// resolves to a file on disk (true on macOS APFS / Windows NTFS; false on
/// Linux ext4). The probe file always starts with `.` so the vault watcher
/// filters its echo, and is removed before returning. Best-effort: any IO
/// failure defaults to `false` (treat as case-sensitive — the safe default,
/// since a false `false` only causes redundant case-strict checks).
pub fn probe_case_insensitive(root: &Path) -> bool {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let probe = root.join(format!(".JASPERCASETEST-{nanos}"));
    let lower = probe.to_string_lossy().to_lowercase();

    // Write the upper-case probe; bail to false on any error (cleanup best-effort).
    if std::fs::write(&probe, b"x").is_err() {
        let _ = std::fs::remove_file(&probe);
        return false;
    }
    // If the lowercased path exists, the FS is case-insensitive.
    let insensitive = Path::new(&lower).exists();
    let _ = std::fs::remove_file(&probe);
    insensitive
}

/// Hidden-entry test: dotfiles (which include `.trash`) are excluded from the
/// tree. #24: the explicit `== ".trash"` check was redundant with
/// `starts_with('.')`.
fn is_hidden(entry: &DirEntry) -> bool {
    entry
        .file_name()
        .to_str()
        .map(|s| s.starts_with('.'))
        .unwrap_or(false)
}

/// Walk `root` (already canonical) and return a flat, sorted node list.
///
/// Hidden entries (dotfiles, `.trash`) and their subtrees are skipped.
pub fn read_tree(root: &Path) -> Result<Vec<FileNode>, VaultError> {
    let mut nodes = Vec::new();

    let walker = WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        // depth 0 is the root itself — never filter it out, only its descendants.
        .filter_entry(|e| e.depth() == 0 || !is_hidden(e));

    for entry in walker {
        // #28: Skip unreadable entries (permission denied, broken symlinks,
        // OS-protected directories) instead of failing the entire vault open.
        // A single inaccessible subdirectory shouldn't brick the tree view.
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                let msg = e
                    .io_error()
                    .map(|io| io.to_string())
                    .unwrap_or_else(|| "directory walk error".to_owned());
                eprintln!("[read_tree] skipping unreadable entry: {msg}");
                continue;
            }
        };
        if entry.depth() == 0 {
            continue; // skip the root node itself
        }
        let rel = entry
            .path()
            .strip_prefix(root)
            .map_err(|_| VaultError::OutsideVault)?;
        nodes.push(FileNode {
            kind: if entry.file_type().is_dir() {
                "folder"
            } else {
                "file"
            },
            name: entry.file_name().to_string_lossy().to_string(),
            rel_path: rel.to_string_lossy().replace('\\', "/"),
            depth: entry.depth() - 1,
        });
    }
    Ok(nodes)
}

/// Walk only the subtree at vault-relative `subdir`, returning nodes with the
/// same vault-relative `rel_path` shape as [`read_tree`]. Used by callers that
/// need one folder (e.g. the template picker) instead of the whole vault, so
/// they don't pay an O(vault) walk. A missing `subdir` yields an empty list
/// (the walker's not-found error is skipped, matching read_tree's tolerance).
pub fn read_tree_under(root: &Path, subdir: &str) -> Result<Vec<FileNode>, VaultError> {
    let base = resolve_in_vault(root, subdir)?;
    let mut nodes = Vec::new();

    let walker = WalkDir::new(&base)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !is_hidden(e));

    for entry in walker {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue, // unreadable/missing subtree → skip, like read_tree
        };
        if entry.depth() == 0 {
            continue; // the subdir itself
        }
        let rel = entry
            .path()
            .strip_prefix(root)
            .map_err(|_| VaultError::OutsideVault)?;
        nodes.push(FileNode {
            kind: if entry.file_type().is_dir() {
                "folder"
            } else {
                "file"
            },
            name: entry.file_name().to_string_lossy().to_string(),
            rel_path: rel.to_string_lossy().replace('\\', "/"),
            depth: entry.depth() - 1,
        });
    }
    Ok(nodes)
}

/// Read a vault-relative file's text contents. Rejects files larger than
/// [`MAX_TEXT_FILE_SIZE`] to prevent OOM from an accidental binary drop.
pub fn read_file_at(root: &Path, rel: &str) -> Result<String, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    let meta = std::fs::metadata(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })?;
    if meta.len() > MAX_TEXT_FILE_SIZE {
        return Err(VaultError::Io(format!(
            "file too large for text read ({} bytes, max {})",
            meta.len(),
            MAX_TEXT_FILE_SIZE
        )));
    }
    std::fs::read_to_string(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })
}

/// Read a vault-relative file's raw bytes (binary twin of [`read_file_at`]).
/// Rejects files larger than [`MAX_BINARY_FILE_SIZE`] to bound memory. Backs
/// the `read_file_binary` command / Obsidian `Vault.readBinary` shim, so
/// plugin binary reads share the same containment + cap as text reads.
pub fn read_file_binary_at(root: &Path, rel: &str) -> Result<Vec<u8>, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    let meta = std::fs::metadata(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })?;
    if meta.len() > MAX_BINARY_FILE_SIZE {
        return Err(VaultError::Io(format!(
            "file too large for binary read ({} bytes, max {MAX_BINARY_FILE_SIZE})",
            meta.len()
        )));
    }
    std::fs::read(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })
}

/// Walk `root`, collect `.md` file paths, skipping hidden segments. The
/// metadata cache and search both build their file set from this.
pub fn collect_md_files(root: &Path) -> Vec<std::path::PathBuf> {
    WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || e.file_name()
                    .to_str()
                    .map(|s| !s.starts_with('.'))
                    .unwrap_or(false)
        })
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_type().is_file()
                && e.path()
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(|x| x.eq_ignore_ascii_case("md"))
                    .unwrap_or(false)
        })
        .map(|e| e.path().to_path_buf())
        .collect()
}

/// Every non-hidden file under `root` as a vault-relative forward-slashed path
/// (all extensions, not just `.md`). Wikilink/embed resolution passes this to
/// `resolve_target` so `![[image.png]]` and `[[MyCanvas]]` resolve against
/// attachments and canvases — Obsidian resolves links against the whole vault,
/// not only notes. Kept separate from `collect_md_files` (the link-graph and
/// search surface stay `.md`-only).
pub fn collect_all_files(root: &Path) -> Vec<String> {
    WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || e.file_name()
                    .to_str()
                    .map(|s| !s.starts_with('.'))
                    .unwrap_or(false)
        })
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            e.path()
                .strip_prefix(root)
                .ok()
                .map(|r| r.to_string_lossy().replace('\\', "/"))
        })
        .collect()
}
