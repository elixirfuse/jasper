//! Import a file or folder dropped from the OS (Finder/Explorer) into the vault.
//!
//! Security model:
//! - The SOURCE is an absolute path outside the vault, so it is only ever READ.
//!   Every WRITE goes through `fsio::create_folder_at` / `import_attachment_at`,
//!   i.e. through `resolve_in_vault` containment.
//! - The command layer only accepts a source the OS actually delivered in a
//!   drag-drop event (`commands::folder_import::{record_dropped, take_dropped}`), so a webview
//!   script (plugin, injected HTML) cannot name `~/.ssh` and pull it into the
//!   vault. Tests call the core directly and bypass that gate.
//! - Symlinks are skipped, never followed (`symlink_metadata` / `file_type()`
//!   at plan time, re-checked at copy time). Dot-prefixed and Windows-hazard
//!   names (`validate_component_name`) are skipped.
//! - Planning is read-only and enforces file-count, byte, and depth caps before
//!   anything is written; entries past a cap are reported, not silently lost.
//! - Never overwrites: the top folder and every file get a `-2`, `-3`, ... suffix
//!   on collision (files reuse the attachment `create_new` reservation).
//! - Plan -> copy is a TOCTOU window; the copy step re-checks the file type and
//!   bounds the read. Residual race = the accepted local-single-user risk
//!   documented in `security.rs`.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;

use crate::security::{resolve_dir_in_vault, validate_component_name, FileNode};
use crate::{fsio, VaultError};

/// Resource caps for one import.
#[derive(Debug, Clone, Copy)]
pub struct ImportLimits {
    pub max_files: usize,
    pub max_bytes: u64,
    pub max_depth: usize,
    pub max_file_bytes: u64,
}

/// Generous for real note folders, bounded against a mis-drop of a home
/// directory or a `node_modules` dump.
pub const DEFAULT_IMPORT_LIMITS: ImportLimits = ImportLimits {
    max_files: 5000,
    max_bytes: 512 * 1024 * 1024,
    max_depth: 32,
    max_file_bytes: fsio::MAX_BINARY_FILE_SIZE,
};

/// One planned write, in creation order (a dir always precedes its children).
/// `rel` is relative to the dropped item itself (`""` = the dropped dir).
#[derive(Debug, Clone)]
pub enum ImportOp {
    Dir {
        rel: String,
    },
    File {
        src: PathBuf,
        rel: String,
        size: u64,
    },
}

/// An entry that was not imported, with a short machine-readable reason.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SkippedEntry {
    pub path: String,
    pub reason: String,
}

/// Structured partial-success result returned to the frontend.
#[derive(Debug, Default, Serialize, PartialEq)]
pub struct ImportReport {
    /// Vault-relative path of the created top-level folder (or single file).
    pub root_rel: String,
    pub files: usize,
    pub folders: usize,
    pub bytes: u64,
    /// True when a count/byte/depth cap stopped planning early.
    pub truncated: bool,
    pub skipped: Vec<SkippedEntry>,
    /// Vault-relative paths of every file written (for reindexing).
    pub written: Vec<String>,
}

// ── Planning (read-only) ─────────────────────────────────

fn name_ok(name: &OsStr) -> Result<&str, &'static str> {
    let s = name.to_str().ok_or("non_utf8_name")?;
    if s.starts_with('.') {
        return Err("hidden");
    }
    validate_component_name(name).map_err(|_| "invalid_name")?;
    Ok(s)
}

/// Walk `src_dir` (already known to be a real directory) into a creation-
/// ordered op list. Pure read; enforces `limits`.
fn plan_dir(src_dir: &Path, limits: &ImportLimits, report: &mut ImportReport) -> Vec<ImportOp> {
    const MAX_SKIPPED: usize = 1_000;
    let push_skip = |report: &mut ImportReport, path: &str, reason: &'static str| {
        if report.skipped.len() < MAX_SKIPPED {
            report.skipped.push(skip(path, reason));
        }
    };
    let mut ops = vec![ImportOp::Dir { rel: String::new() }];
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(src_dir.to_path_buf(), String::new(), 0)];
    let (mut files, mut dirs, mut bytes) = (0usize, 0usize, 0u64);
    while let Some((dir, rel, depth)) = stack.pop() {
        let mut entries: Vec<_> = match std::fs::read_dir(&dir) {
            Ok(rd) => rd.filter_map(Result::ok).collect(),
            Err(_) => {
                push_skip(report, &rel, "unreadable");
                continue;
            }
        };
        entries.sort_by_key(|e| e.file_name());
        let mut subdirs = Vec::new();
        for e in entries {
            let fname = e.file_name();
            let shown = join_rel(&rel, &fname.to_string_lossy());
            let name = match name_ok(&fname) {
                Ok(n) => n.to_owned(),
                Err(reason) => {
                    push_skip(report, &shown, reason);
                    continue;
                }
            };
            let child_rel = join_rel(&rel, &name);
            // `DirEntry::file_type` does not follow symlinks.
            let Ok(ft) = e.file_type() else {
                push_skip(report, &shown, "unreadable");
                continue;
            };
            if ft.is_symlink() {
                push_skip(report, &shown, "symlink");
            } else if ft.is_dir() {
                if depth + 1 > limits.max_depth {
                    report.truncated = true;
                    push_skip(report, &shown, "too_deep");
                } else if dirs + 1 > limits.max_files {
                    report.truncated = true;
                    push_skip(report, &shown, "limit");
                } else {
                    dirs += 1;
                    subdirs.push((e.path(), child_rel));
                }
            } else if ft.is_file() {
                let size = e.metadata().map(|m| m.len()).unwrap_or(u64::MAX);
                if size > limits.max_file_bytes {
                    push_skip(report, &shown, "file_too_large");
                } else if files + 1 > limits.max_files || bytes + size > limits.max_bytes {
                    report.truncated = true;
                    push_skip(report, &shown, "limit");
                } else {
                    files += 1;
                    bytes += size;
                    ops.push(ImportOp::File {
                        src: e.path(),
                        rel: child_rel,
                        size,
                    });
                }
            } else {
                push_skip(report, &shown, "not_a_file");
            }
        }
        // Push in reverse so the stack pops them in sorted order; emit the Dir
        // op now so it precedes its children in `ops`.
        for (path, crel) in subdirs.into_iter().rev() {
            ops.push(ImportOp::Dir { rel: crel.clone() });
            stack.push((path, crel, depth + 1));
        }
    }
    ops
}

fn skip(path: &str, reason: &str) -> SkippedEntry {
    SkippedEntry {
        path: path.to_owned(),
        reason: reason.to_owned(),
    }
}

fn join_rel(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent}/{name}")
    }
}

// ── Execution ────────────────────────────────────────────

/// Create folder `rel` in the vault, suffixing `-2`, `-3`, ... on collision.
/// `create_dir` is atomic, so two racers can't claim the same name.
pub fn create_unique_folder(root: &Path, rel: &str) -> Result<FileNode, VaultError> {
    for n in 1..=999u32 {
        let candidate = if n == 1 {
            rel.to_owned()
        } else {
            format!("{rel}-{n}")
        };
        match fsio::create_folder_at(root, &candidate) {
            Err(VaultError::AlreadyExists) => continue,
            other => return other,
        }
    }
    Err(VaultError::AlreadyExists)
}

/// Copy one source file to vault path `rel` (deduped, never overwrites). Re-
/// checks the file type and bounds the read to `max` bytes (TOCTOU guard).
pub fn copy_file_into(
    root: &Path,
    src: &Path,
    rel: &str,
    max: u64,
) -> Result<FileNode, VaultError> {
    let meta = std::fs::symlink_metadata(src)?;
    if !meta.file_type().is_file() {
        return Err(VaultError::InvalidPath(
            "source is no longer a regular file".into(),
        ));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(crate::fsio::unix_open_nofollow_nonblock_flags());
    }
    let file = opts.open(src)?;
    let fmeta = file.metadata()?;
    if !fmeta.file_type().is_file() {
        return Err(VaultError::InvalidPath(
            "source is no longer a regular file".into(),
        ));
    }
    let mut buf = Vec::new();
    file.take(max.saturating_add(1)).read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        return Err(VaultError::InvalidPath(
            "source file grew past the size cap".into(),
        ));
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis());
    fsio::import_attachment_at(root, rel, &buf, mtime)
}

/// Import `src` (an absolute path outside the vault) into vault folder
/// `dest_folder` (`""` = vault root). `exec` runs each write; the Tauri command
/// passes a closure that serializes it through the mutation worker, tests pass
/// one that calls it inline. A per-entry write failure is reported in
/// `skipped`; only a failure to create the top-level target is a hard error.
pub fn import_path(
    root: &Path,
    src: &Path,
    dest_folder: &str,
    limits: &ImportLimits,
    exec: &mut dyn FnMut(ExecOp) -> Result<FileNode, VaultError>,
) -> Result<ImportReport, VaultError> {
    // `""` is the vault root, a valid drop target.
    let dest_abs = resolve_dir_in_vault(root, dest_folder)?;
    if !dest_abs.is_dir() {
        return Err(VaultError::InvalidPath(
            "drop target is not a folder".into(),
        ));
    }
    let meta = std::fs::symlink_metadata(src)?;
    let src_name = src
        .file_name()
        .ok_or_else(|| VaultError::InvalidPath("source has no name".into()))?;
    let name = name_ok(src_name)
        .map_err(|r| VaultError::InvalidPath(format!("source name rejected: {r}")))?
        .to_owned();
    if meta.file_type().is_symlink() {
        return Err(VaultError::InvalidPath("source is a symlink".into()));
    }
    // Importing the vault (or part of it) into itself would recurse into its own
    // output; moving within the vault is a rename, not an import.
    if let (Ok(cs), Ok(cr)) = (src.canonicalize(), root.canonicalize()) {
        if cs.starts_with(&cr) || cr.starts_with(&cs) {
            return Err(VaultError::InvalidPath("source overlaps the vault".into()));
        }
    }
    let top_rel = join_rel(dest_folder.trim_matches('/'), &name);
    let mut report = ImportReport::default();

    if meta.file_type().is_file() {
        if meta.len() > limits.max_file_bytes {
            return Err(VaultError::InvalidPath("file too large to import".into()));
        }
        let node = exec(ExecOp::File {
            src: src.to_path_buf(),
            rel: top_rel,
            max: limits.max_file_bytes,
        })?;
        report.files = 1;
        report.bytes = meta.len();
        report.root_rel = node.rel_path.clone();
        report.written.push(node.rel_path);
        return Ok(report);
    }
    if !meta.file_type().is_dir() {
        return Err(VaultError::InvalidPath(
            "source is not a file or folder".into(),
        ));
    }

    let ops = plan_dir(src, limits, &mut report);
    // Map planned (source-relative) dir -> actual vault rel after dedupe.
    let mut dir_map: std::collections::HashMap<String, String> = Default::default();
    for op in ops {
        match op {
            ImportOp::Dir { rel } => {
                let (parent, leaf) = split_parent(&rel);
                let target = if rel.is_empty() {
                    top_rel.clone()
                } else {
                    match dir_map.get(parent) {
                        Some(p) => join_rel(p, leaf),
                        None => continue, // parent failed; already reported
                    }
                };
                match exec(ExecOp::Dir { rel: target }) {
                    Ok(node) => {
                        if rel.is_empty() {
                            report.root_rel = node.rel_path.clone();
                        } else {
                            report.folders += 1;
                        }
                        dir_map.insert(rel, node.rel_path);
                    }
                    Err(e) if rel.is_empty() => return Err(e),
                    Err(e) => report
                        .skipped
                        .push(skip(&rel, &format!("write_failed: {e:?}"))),
                }
            }
            ImportOp::File { src, rel, size } => {
                let (parent, leaf) = split_parent(&rel);
                let Some(p) = dir_map.get(parent) else {
                    continue;
                };
                let target = join_rel(p, leaf);
                match exec(ExecOp::File {
                    src,
                    rel: target,
                    max: size.min(limits.max_file_bytes),
                }) {
                    Ok(node) => {
                        report.files += 1;
                        report.bytes += size;
                        report.written.push(node.rel_path);
                    }
                    Err(e) => report
                        .skipped
                        .push(skip(&rel, &format!("write_failed: {e:?}"))),
                }
            }
        }
    }
    Ok(report)
}

fn split_parent(rel: &str) -> (&str, &str) {
    match rel.rfind('/') {
        Some(i) => (&rel[..i], &rel[i + 1..]),
        None => ("", rel),
    }
}

/// A single vault write the executor must perform (owned, `Send`, so it can be
/// moved into the mutation worker).
#[derive(Debug, Clone)]
pub enum ExecOp {
    /// Create a folder (deduped).
    Dir { rel: String },
    /// Copy a source file (deduped, bounded read).
    File { src: PathBuf, rel: String, max: u64 },
}

impl ExecOp {
    /// Vault-relative path this op targets (pre-dedupe), for echo suppression.
    pub fn rel(&self) -> &str {
        match self {
            ExecOp::Dir { rel } | ExecOp::File { rel, .. } => rel,
        }
    }

    /// Perform the write against `root`.
    pub fn apply(self, root: &Path) -> Result<FileNode, VaultError> {
        match self {
            ExecOp::Dir { rel } => create_unique_folder(root, &rel),
            ExecOp::File { src, rel, max } => copy_file_into(root, &src, &rel, max),
        }
    }
}
