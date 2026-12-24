//! "Copy settings from" an existing registered vault into a newly created one
//! (Obsidian 1.16 parity).
//!
//! Security model:
//! - The source is named by REGISTRY ID, never a raw frontend path, so the
//!   copy can only read from a folder the user already registered as a vault.
//! - Allowlist only: a fixed set of `.jasper/` files/dirs per category. Never
//!   `workspace.json` (per-device layout), bookmarks, caches, recovery data, or
//!   enable/trust state for code (`community-plugins.json`, `snippets.json`).
//!   Copied community plugins therefore land DISABLED, and per-device trust
//!   (`jasper.json` `approved_plugins`, keyed by vault id) never covers the new
//!   vault's fresh id, so nothing copied runs until the user opts in there.
//! - Symlinks are skipped, never followed (`symlink_metadata` at plan and copy
//!   time). Dot-prefixed names (temp files) and Windows-hazard names skipped.
//! - Planning is read-only and enforces file-count, byte, and depth caps BEFORE
//!   the new vault directory exists, so an oversize source fails cleanly.
//!   Copying re-checks the byte budget with a bounded reader (a file that grew
//!   since planning cannot blow the cap). Destination files use `create_new`.
//! - Plan -> copy is a TOCTOU window (a dir swapped for a symlink in between);
//!   the copy step re-checks file type, and the residual race is the same
//!   accepted local-single-user risk documented in `security.rs`.

use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{GlobalConfig, VAULT_CONFIG_DIR};
use crate::VaultError;

/// Which groups of `.jasper/` state to copy. Absent keys mean "don't copy".
#[derive(Debug, Default, Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct CopyCategories {
    /// `app.json`, `appearance.json`, `types.json`, `core-plugins.json`.
    pub settings: bool,
    /// `hotkeys.json`.
    pub hotkeys: bool,
    /// `plugins/` (files only; left disabled and untrusted).
    pub plugins: bool,
    /// `themes/`.
    pub themes: bool,
    /// `snippets/` (files only; enable state is not copied).
    pub snippets: bool,
}

/// Resource caps for one copy.
#[derive(Debug, Clone, Copy)]
pub struct CopyLimits {
    pub max_files: usize,
    pub max_bytes: u64,
    pub max_depth: usize,
}

/// Defaults: generous for real plugin/theme sets, bounded against a hostile
/// synced source (node_modules dumps, huge binaries, deep nesting).
pub const DEFAULT_LIMITS: CopyLimits = CopyLimits {
    max_files: 2000,
    max_bytes: 64 * 1024 * 1024,
    max_depth: 8,
};

const SETTINGS_FILES: &[&str] = &[
    "app.json",
    "appearance.json",
    "types.json",
    "core-plugins.json",
];
const HOTKEYS_FILES: &[&str] = &["hotkeys.json"];

#[derive(Debug, Clone, PartialEq)]
enum Entry {
    Dir(PathBuf),
    File(PathBuf),
}

/// Read-only result of [`plan_copy`]: relative entries under `.jasper/`, in
/// creation order (a dir always precedes its children).
#[derive(Debug, Default)]
pub struct CopyPlan {
    src_cfg: PathBuf,
    entries: Vec<Entry>,
    /// Entries skipped during planning (symlinks, unsafe names, non-files).
    pub skipped: Vec<String>,
    pub total_bytes: u64,
}

impl CopyPlan {
    pub fn file_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| matches!(e, Entry::File(_)))
            .count()
    }
}

/// Outcome of [`execute_copy`].
#[derive(Debug, Default, Serialize, PartialEq)]
pub struct CopyReport {
    pub files: usize,
    pub bytes: u64,
    pub skipped: Vec<String>,
}

/// Resolve a registry id to its canonical vault root. Temporary entries
/// ("open file from outside a vault") and unknown ids are rejected.
pub fn resolve_copy_source(cfg: &GlobalConfig, id: &str) -> Result<PathBuf, VaultError> {
    let entry = cfg
        .vaults
        .get(id)
        .filter(|e| !e.temporary)
        .ok_or(VaultError::NotFound)?;
    let root = PathBuf::from(&entry.path)
        .canonicalize()
        .map_err(|e| VaultError::Io(e.to_string()))?;
    if !root.is_dir() {
        return Err(VaultError::InvalidPath(
            "source vault is not a directory".into(),
        ));
    }
    Ok(root)
}

/// Names that are safe to recreate: UTF-8, not dot-prefixed (temp files,
/// `.DS_Store`), and free of the Windows hazards `resolve_in_vault` rejects.
fn safe_name(name: &std::ffi::OsStr) -> bool {
    match name.to_str() {
        Some(s) => {
            !s.is_empty()
                && !s.starts_with('.')
                && crate::security::validate_component_name(name).is_ok()
        }
        None => false,
    }
}

struct Planner<'a> {
    limits: &'a CopyLimits,
    plan: CopyPlan,
}

impl Planner<'_> {
    fn too_big(&self) -> VaultError {
        VaultError::InvalidPath(format!(
            "settings to copy exceed the limit ({} files / {} MB)",
            self.limits.max_files,
            self.limits.max_bytes / (1024 * 1024)
        ))
    }

    /// Add `rel` (relative to the source `.jasper/`), recursing into dirs.
    fn add(&mut self, rel: PathBuf, depth: usize) -> Result<(), VaultError> {
        const MAX_SKIPPED: usize = 1_000;
        let abs = self.plan.src_cfg.join(&rel);
        let meta = match fs::symlink_metadata(&abs) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(VaultError::Io(e.to_string())),
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            if self.plan.skipped.len() < MAX_SKIPPED {
                self.plan.skipped.push(rel.to_string_lossy().into_owned());
            }
            return Ok(());
        }
        if ft.is_file() {
            self.plan.total_bytes = self.plan.total_bytes.saturating_add(meta.len());
            self.plan.entries.push(Entry::File(rel));
            if self.plan.entries.len() > self.limits.max_files
                || self.plan.total_bytes > self.limits.max_bytes
            {
                return Err(self.too_big());
            }
            return Ok(());
        }
        if !ft.is_dir() || depth >= self.limits.max_depth {
            if self.plan.skipped.len() < MAX_SKIPPED {
                self.plan.skipped.push(rel.to_string_lossy().into_owned());
            }
            return Ok(());
        }
        self.plan.entries.push(Entry::Dir(rel.clone()));
        if self.plan.entries.len() > self.limits.max_files {
            return Err(self.too_big());
        }
        let mut children: Vec<_> = fs::read_dir(&abs)?
            .filter_map(Result::ok)
            .map(|d| d.file_name())
            .collect();
        children.sort();
        for name in children {
            if !safe_name(&name) {
                if self.plan.skipped.len() < MAX_SKIPPED {
                    self.plan
                        .skipped
                        .push(rel.join(&name).to_string_lossy().into_owned());
                }
                continue;
            }
            self.add(rel.join(name), depth + 1)?;
        }
        Ok(())
    }
}

/// Plan a copy of the selected categories from `src_root/.jasper/`. Read-only.
/// A missing source `.jasper/` yields an empty plan; a symlinked one errors.
pub fn plan_copy(
    src_root: &Path,
    cats: &CopyCategories,
    limits: &CopyLimits,
) -> Result<CopyPlan, VaultError> {
    let src_cfg = src_root.join(VAULT_CONFIG_DIR);
    let mut p = Planner {
        limits,
        plan: CopyPlan {
            src_cfg: src_cfg.clone(),
            ..Default::default()
        },
    };
    match fs::symlink_metadata(&src_cfg) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(p.plan),
        Err(e) => return Err(VaultError::Io(e.to_string())),
        Ok(m) if !m.file_type().is_dir() => {
            return Err(VaultError::InvalidPath(
                "source .jasper is not a real directory".into(),
            ))
        }
        Ok(_) => {}
    }
    let mut top: Vec<&str> = Vec::new();
    if cats.settings {
        top.extend_from_slice(SETTINGS_FILES);
    }
    if cats.hotkeys {
        top.extend_from_slice(HOTKEYS_FILES);
    }
    if cats.plugins {
        top.push("plugins"); // plugins::manifest::PLUGINS_SUBDIR
    }
    if cats.themes {
        top.push("themes");
    }
    if cats.snippets {
        top.push("snippets");
    }
    for name in top {
        p.add(PathBuf::from(name), 0)?;
    }
    Ok(p.plan)
}

/// Copy one planned file with a bounded reader. Returns bytes written.
fn copy_file(src: &Path, dst: &Path, budget: u64) -> Result<u64, VaultError> {
    let meta = fs::symlink_metadata(src)?;
    if !meta.file_type().is_file() {
        return Err(VaultError::InvalidPath("source changed type".into()));
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(crate::fsio::unix_open_nofollow_nonblock_flags());
    }
    let input = opts.open(src)?;
    if !input.metadata()?.file_type().is_file() {
        return Err(VaultError::InvalidPath("source changed type".into()));
    }
    let mut out = OpenOptions::new().write(true).create_new(true).open(dst)?;
    // Read at most budget+1 so an over-budget file is detected, not truncated.
    let n = io::copy(&mut input.take(budget.saturating_add(1)), &mut out)?;
    if n > budget {
        drop(out);
        let _ = fs::remove_file(dst);
        return Err(VaultError::InvalidPath("copy byte limit exceeded".into()));
    }
    Ok(n)
}

/// Execute `plan` into `dst_root/.jasper/`. Best-effort per file (an IO error
/// skips that entry and is reported); the byte cap is enforced again here.
pub fn execute_copy(
    plan: &CopyPlan,
    dst_root: &Path,
    limits: &CopyLimits,
) -> Result<CopyReport, VaultError> {
    let mut report = CopyReport {
        skipped: plan.skipped.clone(),
        ..Default::default()
    };
    if plan.entries.is_empty() {
        return Ok(report);
    }
    let dst_cfg = dst_root.join(VAULT_CONFIG_DIR);
    match fs::create_dir(&dst_cfg) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            if !fs::symlink_metadata(&dst_cfg)?.file_type().is_dir() {
                return Err(VaultError::InvalidPath(
                    "destination .jasper is not a real directory".into(),
                ));
            }
        }
        Err(e) => return Err(e.into()),
    }
    for entry in &plan.entries {
        match entry {
            Entry::Dir(rel) => {
                if let Err(e) = fs::create_dir(dst_cfg.join(rel)) {
                    report.skipped.push(format!("{}: {e}", rel.display()));
                }
            }
            Entry::File(rel) => {
                let budget = limits.max_bytes.saturating_sub(report.bytes);
                match copy_file(&plan.src_cfg.join(rel), &dst_cfg.join(rel), budget) {
                    Ok(n) => {
                        report.files += 1;
                        report.bytes += n;
                    }
                    Err(e) => report.skipped.push(format!("{}: {e}", rel.display())),
                }
            }
        }
    }
    Ok(report)
}
