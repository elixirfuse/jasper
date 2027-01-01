//! Shared vault filesystem read operations.
//!
//! All paths funnel through [`resolve_in_vault`] to guarantee containment.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use walkdir::{DirEntry, WalkDir};

use crate::natural_order::natural_cmp;
use crate::security::{
    resolve_in_vault, FileNode, VaultError, MAX_BINARY_FILE_SIZE, MAX_TEXT_FILE_SIZE,
};
use crate::unicode_fold::to_nfc;

/// File stat: filesystem timestamps + size.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FileStat {
    pub size: u64,
    pub mtime_ms: u128,
    pub ctime_ms: u128,
    /// The plugin adapter's `stat()` reports `type: 'folder'` from this; a
    /// path can exist on disk without being in the frontend's file list.
    pub is_dir: bool,
}

/// Result of a rename/move: the old and new vault-relative paths.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RenameResult {
    pub old_rel: String,
    pub new_rel: String,
}

/// Stat a vault-relative path. `ctime_ms` falls back to `mtime_ms` when the
/// platform exposes no birthtime.
pub fn stat_at(root: &Path, rel: &str) -> Result<FileStat, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    let meta = std::fs::metadata(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })?;
    let size = meta.len();
    let mtime_ms = system_time_to_ms(meta.modified().ok());
    let ctime_ms = match meta.created() {
        Ok(t) => system_time_to_ms(Some(t)),
        Err(_) => mtime_ms,
    };
    Ok(FileStat {
        size,
        mtime_ms,
        ctime_ms,
        is_dir: meta.is_dir(),
    })
}

fn system_time_to_ms(t: Option<SystemTime>) -> u128 {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Probe whether the filesystem at `root` is case-insensitive.
pub fn probe_case_insensitive(root: &Path) -> bool {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let probe = root.join(format!(".JASPERCASETEST-{nanos}"));
    let lower = probe.to_string_lossy().to_lowercase();

    if std::fs::write(&probe, b"x").is_err() {
        let _ = std::fs::remove_file(&probe);
        return false;
    }
    let insensitive = Path::new(&lower).exists();
    let _ = std::fs::remove_file(&probe);
    insensitive
}

fn is_hidden(entry: &DirEntry) -> bool {
    entry
        .file_name()
        .to_str()
        .map(|s| s.starts_with('.'))
        .unwrap_or(false)
}

/// File-tree sort mode. The frontend's "change sort order" button cycles these;
/// wire names match its `state.treeSortMode` values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TreeSort {
    #[default]
    #[serde(rename = "alpha")]
    Alpha,
    #[serde(rename = "alpha-desc")]
    AlphaDesc,
}

/// Walk `root` (already canonical) and return a flat, sorted node list.
/// Hidden entries (dotfiles, `.trash`) and their subtrees are skipped.
pub fn read_tree(root: &Path) -> Result<Vec<FileNode>, VaultError> {
    read_tree_sorted(root, TreeSort::Alpha)
}

/// Upper bounds for recursive vault directory walks so a hostile synced vault
/// with extreme nesting or hundreds of thousands of files cannot exhaust RAM
/// or IPC payload limits.
pub const MAX_VAULT_WALK_DEPTH: usize = 64;
pub const MAX_VAULT_WALK_ENTRIES: usize = 200_000;

/// [`read_tree`] with an explicit sort mode. Sorting happens per directory
/// inside the walk, so the result stays depth-first: every node's children
/// follow it directly. Sorting the flat list afterwards would scatter them
/// (the tree filter and renderer both rely on that adjacency).
pub fn read_tree_sorted(root: &Path, sort: TreeSort) -> Result<Vec<FileNode>, VaultError> {
    let mut nodes = Vec::new();

    let walker = WalkDir::new(root)
        .max_open(10)
        .max_depth(MAX_VAULT_WALK_DEPTH);
    let by_name = |a: &DirEntry, b: &DirEntry| {
        natural_cmp(
            &a.file_name().to_string_lossy(),
            &b.file_name().to_string_lossy(),
        )
    };
    let walker = match sort {
        TreeSort::Alpha => walker.sort_by(by_name),
        TreeSort::AlphaDesc => walker.sort_by(move |a, b| by_name(b, a)),
    };
    let walker = walker
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !is_hidden(e));

    for entry in walker {
        if nodes.len() >= MAX_VAULT_WALK_ENTRIES {
            eprintln!("[read_tree] hit entry cap ({MAX_VAULT_WALK_ENTRIES}); truncating");
            break;
        }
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
            continue;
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
            name: to_nfc(&entry.file_name().to_string_lossy()),
            rel_path: rel.to_string_lossy().replace('\\', "/"),
            depth: entry.depth() - 1,
        });
    }
    Ok(nodes)
}

/// Walk only the subtree at vault-relative `subdir`, returning nodes with the
/// same vault-relative `rel_path` shape as [`read_tree`].
pub fn read_tree_under(root: &Path, subdir: &str) -> Result<Vec<FileNode>, VaultError> {
    let base = resolve_in_vault(root, subdir)?;
    let mut nodes = Vec::new();

    let walker = WalkDir::new(&base)
        .max_open(10)
        .max_depth(MAX_VAULT_WALK_DEPTH)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !is_hidden(e));

    for entry in walker {
        if nodes.len() >= MAX_VAULT_WALK_ENTRIES {
            eprintln!("[read_tree_under] hit entry cap ({MAX_VAULT_WALK_ENTRIES}); truncating");
            break;
        }
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        if entry.depth() == 0 {
            continue;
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
            name: to_nfc(&entry.file_name().to_string_lossy()),
            rel_path: rel.to_string_lossy().replace('\\', "/"),
            depth: entry.depth() - 1,
        });
    }
    Ok(nodes)
}

/// Read a vault-relative file's text contents. Rejects files larger than
/// [`MAX_TEXT_FILE_SIZE`] to prevent OOM.
pub fn read_file_at(root: &Path, rel: &str) -> Result<String, VaultError> {
    let bytes = read_capped(root, rel, MAX_TEXT_FILE_SIZE, "text")?;
    String::from_utf8(bytes).map_err(|e| VaultError::Io(e.to_string()))
}

/// Read a vault-relative file's raw bytes. Rejects files larger than
/// [`MAX_BINARY_FILE_SIZE`] to bound memory.
pub fn read_file_binary_at(root: &Path, rel: &str) -> Result<Vec<u8>, VaultError> {
    read_capped(root, rel, MAX_BINARY_FILE_SIZE, "binary")
}

/// Open `abs` only if it is a regular file, avoiding indefinite blocking on
/// FIFOs/named pipes or endless reads from device nodes.
///
/// On Unix platforms where `O_NONBLOCK` is known, the file is opened with
/// `O_NONBLOCK` so even a race replacing a regular file with a FIFO between
/// `metadata` and `open` returns immediately instead of hanging; `fstat`
/// (`file.metadata()`) then rejects non-regular files.
pub fn open_regular_file(abs: &Path) -> Result<(std::fs::File, std::fs::Metadata), VaultError> {
    let io_err = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    };
    let meta = std::fs::metadata(abs).map_err(io_err)?;
    if !meta.is_file() {
        return Err(VaultError::InvalidPath("not a regular file".into()));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    ))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(0x0004); // O_NONBLOCK on BSD/macOS
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "x86",
            target_arch = "x86_64",
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "riscv64",
        )
    ))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(0o4000); // O_NONBLOCK on Linux (standard arches)
    }
    let file = opts.open(abs).map_err(io_err)?;
    let file_meta = file.metadata().map_err(io_err)?;
    if !file_meta.is_file() {
        return Err(VaultError::InvalidPath("not a regular file".into()));
    }
    Ok((file, file_meta))
}

/// Read at most `max` bytes of a regular file at `abs` (already resolved /
/// contained by the caller). Rejects FIFOs, directories, devices, and files
/// that exceed `max` either at `fstat` time or while reading.
pub fn read_regular_capped(abs: &Path, max: u64, kind: &str) -> Result<Vec<u8>, VaultError> {
    use std::io::Read;
    let io_err = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    };
    let (file, meta) = open_regular_file(abs)?;
    let too_large = |len: u64| {
        VaultError::Io(format!(
            "file too large for {kind} read ({len} bytes, max {max})"
        ))
    };
    if meta.len() > max {
        return Err(too_large(meta.len()));
    }
    let mut buf = Vec::with_capacity(meta.len().min(max) as usize);
    file.take(max + 1).read_to_end(&mut buf).map_err(io_err)?;
    if buf.len() as u64 > max {
        return Err(too_large(buf.len() as u64));
    }
    Ok(buf)
}

/// Read at most `max` bytes of a regular UTF-8 text file at `abs`.
pub fn read_regular_string_capped(abs: &Path, max: u64, kind: &str) -> Result<String, VaultError> {
    let bytes = read_regular_capped(abs, max, kind)?;
    String::from_utf8(bytes).map_err(|e| VaultError::Io(e.to_string()))
}

/// Read at most `max` bytes of a regular file.
///
/// Only regular files: opening a FIFO blocks until a writer appears, and a
/// device file can be endless. The size is checked again while reading, since
/// the file can grow after `metadata` was taken.
pub fn read_capped(root: &Path, rel: &str, max: u64, kind: &str) -> Result<Vec<u8>, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    read_regular_capped(&abs, max, kind)
}

/// Walk `root`, collect `.md` file paths, skipping hidden segments.
pub fn collect_md_files(root: &Path) -> Vec<PathBuf> {
    collect_by_ext(root, &["md"])
}

/// Collect `.md` and `.canvas` file paths under `root`, skipping hidden segments.
pub fn collect_indexable_files(root: &Path) -> Vec<PathBuf> {
    collect_by_ext(root, &["md", "canvas"])
}

/// Walk `root`, collect `.canvas` file paths, skipping hidden segments.
pub fn collect_canvas_files(root: &Path) -> Vec<PathBuf> {
    collect_by_ext(root, &["canvas"])
}

fn collect_by_ext(root: &Path, exts: &[&str]) -> Vec<PathBuf> {
    WalkDir::new(root)
        .max_open(10)
        .max_depth(MAX_VAULT_WALK_DEPTH)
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
                    .map(|x| exts.iter().any(|w| x.eq_ignore_ascii_case(w)))
                    .unwrap_or(false)
        })
        .take(MAX_VAULT_WALK_ENTRIES)
        .map(|e| e.path().to_path_buf())
        .collect()
}

/// Every non-hidden file under `root` as a vault-relative forward-slashed path.
pub fn collect_all_files(root: &Path) -> Vec<String> {
    WalkDir::new(root)
        .max_open(10)
        .max_depth(MAX_VAULT_WALK_DEPTH)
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
        .take(MAX_VAULT_WALK_ENTRIES)
        .collect()
}

#[cfg(test)]
#[path = "vault_io_tests.rs"]
mod tests;
