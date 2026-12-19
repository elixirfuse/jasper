use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{RenameResult, VaultError, MAX_BINARY_FILE_SIZE};
use crate::security::{node_for, rel_of, resolve_in_vault, FileNode};

/// Write temp-then-rename so a crash never leaves a half-written file.
pub fn atomic_write(target: &Path, contents: &str) -> Result<(), VaultError> {
    atomic_write_with_mtime(target, contents, None)
}

/// Atomic write that optionally restores a specific `mtime_ms`.
///
/// Obsidian's `applyWriteOptions` preserves the file's apparent modified time
/// when frontmatter carries one (so a note edited via a tool that rewrites the
/// whole buffer doesn't get its `mtime` stomped to "now"). `Some(ms)` sets the
/// mtime back after the rename; `None` leaves it as the OS default (now). The
/// temp file always starts with `.` so the vault watcher filters its echo.
///
/// Birthtime (`ctime`) cannot be set portably from a single stable std API
/// (macOS needs a native binding — see [`super::btime`]), but the
/// temp-then-rename technique below always produces a brand-new inode, which
/// would otherwise silently reset an *existing* file's birthtime to "now" on
/// every save. `write_via_tmp` captures the target's original birthtime (if
/// it already exists) before the swap and restores it afterward on platforms
/// [`super::btime::set_birthtime`] supports; it's a no-op elsewhere.
///
/// `mtime_ms` is caller-supplied (ultimately IPC-controlled) so it is range
/// checked via `u64::try_from` before use — an out-of-range value errors
/// instead of silently wrapping to a bogus timestamp.
pub fn atomic_write_with_mtime(
    target: &Path,
    contents: &str,
    mtime_ms: Option<u128>,
) -> Result<(), VaultError> {
    // `&str` is also `&[u8]`, but pass `contents.as_bytes()` through the closure
    // so the bytes-path helper stays the single source of truth for the
    // temp/rename/mtime sequence (no drift between the two variants).
    write_via_tmp(target, contents.as_bytes(), mtime_ms)
}

/// Atomic binary write (no mtime restore). See [`atomic_write_bytes_with_mtime`].
pub fn atomic_write_bytes(target: &Path, contents: &[u8]) -> Result<(), VaultError> {
    atomic_write_bytes_with_mtime(target, contents, None)
}

/// Atomic binary write that optionally restores a specific `mtime_ms`.
///
/// Byte-array twin of [`atomic_write_with_mtime`], for attachment media
/// (image/audio/video bytes) that aren't valid UTF-8 and so can't go through
/// the `&str` path. Same temp-then-rename + optional mtime-restore sequence;
/// the temp file starts with `.` so the watcher filters its echo.
pub fn atomic_write_bytes_with_mtime(
    target: &Path,
    contents: &[u8],
    mtime_ms: Option<u128>,
) -> Result<(), VaultError> {
    write_via_tmp(target, contents, mtime_ms)
}

/// Shared temp-then-rename + optional mtime-restore body for both the string
/// and bytes atomic-write variants. `contents` is written verbatim; the temp
/// path sits next to `target` so the rename stays same-filesystem (atomic).
///
/// Extracted so the mtime-restore block (Windows `OpenOptions::write` gotcha,
/// `u64::try_from` range check, `UNIX_EPOCH + Duration`) lives in exactly one
/// place — a previous version had it copy-pasted between the text and binary
/// paths, which is how the Windows `File::open` regression slipped in.
/// Suffix for a temp-file name, unique within this process.
///
/// The clock alone is not: macOS reports time in microseconds, so two threads
/// writing in the same tick built the same name and the second failed its
/// `create_new` with "File exists". The counter separates them; the clock
/// keeps the name apart from a leftover of an earlier run.
pub(crate) fn tmp_suffix() -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{nanos}-{seq}")
}

fn write_via_tmp(target: &Path, contents: &[u8], mtime_ms: Option<u128>) -> Result<(), VaultError> {
    let parent = target
        .parent()
        .ok_or_else(|| VaultError::InvalidPath("no parent".into()))?;
    // Capture the target's original birthtime BEFORE the temp+rename swap,
    // since that swap always produces a brand-new inode (see doc comment
    // above). `None` for a new file (nothing to preserve) or a platform/FS
    // that doesn't expose `created()`.
    let original_btime = std::fs::metadata(target)
        .ok()
        .and_then(|m| m.created().ok());
    let tmp = parent.join(format!(".jasper-tmp-{}", tmp_suffix()));
    // Open with create_new (O_EXCL) so any pre-existing file or symlink at the
    // temp path fails — a symlink placed by an attacker cannot redirect the write.
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    std::io::Write::write_all(&mut f, contents)?;
    std::fs::rename(&tmp, target).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp); // best-effort: don't litter the vault
    })?;
    if let Some(btime) = original_btime {
        // Best-effort: an unsupported platform/filesystem must not fail the
        // save just because it can't restore birthtime.
        let _ = super::btime::set_birthtime(target, btime);
    }
    if let Some(ms) = mtime_ms {
        let ms = u64::try_from(ms)
            .map_err(|_| VaultError::InvalidPath("mtime_ms out of range".into()))?;
        let time = UNIX_EPOCH + std::time::Duration::from_millis(ms);
        // Windows requires write access on the handle to set file times;
        // a read-only `File::open` fails with "Access is denied" (os error 5).
        let file = std::fs::OpenOptions::new().write(true).open(target)?;
        file.set_modified(time)?;
    }
    Ok(())
}

/// Overwrite an *existing* vault-relative file (use [`create_note_at`] for new).
///
/// `mtime_ms`: if `Some`, restore that mtime after writing (Obsidian
/// `applyWriteOptions` parity); `None` leaves mtime as now.
pub fn write_file_at(
    root: &Path,
    rel: &str,
    contents: &str,
    mtime_ms: Option<u128>,
) -> Result<(), VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    if !abs.exists() {
        return Err(VaultError::NotFound); // write is save-over-existing; use create_note for new
    }
    atomic_write_with_mtime(&abs, contents, mtime_ms)
}

/// Overwrite an *existing* vault-relative file with raw bytes (binary twin of
/// [`write_file_at`]). Rejects payloads larger than [`MAX_BINARY_FILE_SIZE`].
/// Backs the `write_file_binary` command / Obsidian `Vault.modifyBinary` shim.
/// Overwrites only — a missing target is [`VaultError::NotFound`] (use the
/// attachment-create path for new files).
pub fn write_file_binary_at(root: &Path, rel: &str, contents: &[u8]) -> Result<(), VaultError> {
    if contents.len() as u64 > MAX_BINARY_FILE_SIZE {
        return Err(VaultError::InvalidPath(format!(
            "binary write too large: {} bytes (max {MAX_BINARY_FILE_SIZE})",
            contents.len()
        )));
    }
    let abs = resolve_in_vault(root, rel)?;
    if !abs.exists() {
        return Err(VaultError::NotFound);
    }
    super::atomic_write_bytes(&abs, contents)
}

/// Create a new note (errors if the path already exists). Returns its node.
///
/// `mtime_ms`: if `Some`, set that mtime on the new file (Obsidian
/// `applyWriteOptions` parity); `None` leaves mtime as now.
pub fn create_note_at(
    root: &Path,
    rel: &str,
    contents: &str,
    mtime_ms: Option<u128>,
) -> Result<FileNode, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    if abs.exists() {
        return Err(VaultError::AlreadyExists);
    }
    // Atomically reserve the destination with O_EXCL so two concurrent
    // creates on the same path cannot race past exists() and overwrite one
    // another via atomic_write_with_mtime's rename.
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&abs)
    {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(VaultError::AlreadyExists);
        }
        Err(e) => return Err(e.into()),
    }
    if let Err(e) = atomic_write_with_mtime(&abs, contents, mtime_ms) {
        let _ = std::fs::remove_file(&abs);
        return Err(e);
    }
    node_for(root, &abs)
}

/// Atomically claim a collision-free path near `desired`: try `desired`, then
/// `stem-2.ext`, `stem-3.ext`, … using `create_new` (O_EXCL) so two concurrent
/// writers can never claim the same name (closes the check-then-write TOCTOU).
/// Returns the claimed (now-existing, empty) path — the caller writes real bytes
/// over it. Bounded to avoid an unbounded loop on a pathological directory.
fn reserve_unique_path(desired: &Path) -> Result<PathBuf, VaultError> {
    let parent = desired.parent().unwrap_or_else(|| Path::new("."));
    let stem = desired
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment");
    let ext = desired.extension().and_then(|s| s.to_str());
    for n in 1..=9999u32 {
        let candidate = if n == 1 {
            desired.to_path_buf()
        } else {
            let name = match ext {
                Some(e) => format!("{stem}-{n}.{e}"),
                None => format!("{stem}-{n}"),
            };
            parent.join(name)
        };
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(VaultError::AlreadyExists)
}

/// Create a new binary attachment, auto-suffixing to dodge collisions.
///
/// Byte-array twin of [`create_note_at`], for attachment media (image/audio/
/// video) that isn't valid UTF-8 and so can't go through the `&str` note path.
/// The parent directory MUST already exist — same contract as `create_note_at`;
/// attachment-folder resolution (root / current-note / subfolder) is the
/// frontend's job, since it owns the per-vault configuration.
///
/// Unlike notes/folders (which error on a name clash so the user's explicit
/// name is honored), a paste/drop name is machine-generated, so a clash is
/// resolved by suffixing (`Pasted-…-2.png`) rather than failing. The claim is
/// atomic (`create_new`), so two same-millisecond pastes each get their own
/// file instead of one hitting `AlreadyExists`. Returns the new file's node —
/// its `rel_path` is the FINAL (possibly suffixed) name the caller must use for
/// the wikilink.
///
/// `mtime_ms`: if `Some`, set that mtime on the new file; `None` leaves now.
pub fn create_attachment_at(
    root: &Path,
    rel: &str,
    contents: &[u8],
    mtime_ms: Option<u128>,
) -> Result<FileNode, VaultError> {
    if rel.split('/').any(|c| c.starts_with('.')) {
        return Err(VaultError::InvalidPath(
            "refusing to write attachment into a hidden folder".into(),
        ));
    }
    // Create the (validated, containment-checked) parent chain first so a
    // nested `attachment_subfolder_path` like `assets/images` works — otherwise
    // `resolve_in_vault` fails canonicalizing a not-yet-existing parent, and the
    // paste aborts. This is the write primitive's job, not each frontend caller's.
    crate::security::ensure_parent_dirs(root, rel)?;
    // Containment-check the requested path; siblings in the same parent (the
    // suffixed candidates) are equally contained, so we reserve from `abs`.
    let requested = resolve_in_vault(root, rel)?;
    let abs = reserve_unique_path(&requested)?;
    if let Err(e) = atomic_write_bytes_with_mtime(&abs, contents, mtime_ms) {
        let _ = std::fs::remove_file(&abs); // don't leave an empty reservation behind
        return Err(e);
    }
    node_for(root, &abs)
}

/// Create a new folder (parent must already exist). Returns its node.
pub fn create_folder_at(root: &Path, rel: &str) -> Result<FileNode, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    if abs.exists() {
        return Err(VaultError::AlreadyExists);
    }
    std::fs::create_dir(&abs)?; // parent must already exist
    node_for(root, &abs)
}

/// Rename or move an entry within the vault.
///
/// The link-rewrite implication (`[[wikilinks]]`) is NOT handled here — it
/// belongs to the metadata cache; we just return old+new rel so it can later.
///
/// #26: On case-insensitive filesystems (macOS APFS, Windows NTFS), a case-only
/// rename (e.g. `foo.md` → `Foo.md`) would trip the `to_abs.exists()` check
/// because it's the same file. We detect this by comparing canonicalized paths
/// and proceed through a two-step rename so the casing change succeeds on every
/// platform.
pub fn rename_at(root: &Path, from: &str, to: &str) -> Result<RenameResult, VaultError> {
    let from_abs = resolve_in_vault(root, from)?;
    if !from_abs.exists() {
        return Err(VaultError::NotFound);
    }
    let to_abs = resolve_in_vault(root, to)?;
    if to_abs.exists() {
        // #26: Case-only rename detection — compare canonicalized paths.
        let same_file = from_abs
            .canonicalize()
            .ok()
            .zip(to_abs.canonicalize().ok())
            .map(|(a, b)| a == b)
            .unwrap_or(false);
        if !same_file {
            return Err(VaultError::AlreadyExists);
        }
        // Two-step rename through a temp name so the casing change succeeds.
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| VaultError::Io(e.to_string()))?
            .as_nanos();
        let tmp = to_abs.with_file_name(format!("jasper-rename-{nanos}.tmp"));
        std::fs::rename(&from_abs, &tmp)?;
        std::fs::rename(&tmp, &to_abs)?;
        return Ok(RenameResult {
            old_rel: rel_of(root, &from_abs)?,
            new_rel: rel_of(root, &to_abs)?,
        });
    }
    std::fs::rename(&from_abs, &to_abs)?;
    Ok(RenameResult {
        old_rel: rel_of(root, &from_abs)?,
        new_rel: rel_of(root, &to_abs)?,
    })
}

/// Move `abs` (an entry already known to exist inside `root`) under
/// `<vault>/.trash/` (hidden by [`read_tree`]). Name collisions get a
/// `{nanos}-` prefix. Used by `delete_at`'s `"trash"` mode.
fn move_to_vault_trash(root: &Path, abs: &Path) -> Result<(), VaultError> {
    // Contained create: a synced vault can ship `.trash` as a symlink, and
    // following it moved deleted notes out of the vault (for example into
    // `~/Library/LaunchAgents`). The leaf name is a placeholder: only the
    // parent folder is created and checked.
    crate::security::ensure_parent_dirs(root, ".trash/_")?;
    let trash = root.join(".trash");
    let name = abs
        .file_name()
        .ok_or_else(|| VaultError::InvalidPath("no file name".into()))?;
    let mut dest = trash.join(name);
    if dest.exists() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| VaultError::Io(e.to_string()))?
            .as_nanos();
        dest = trash.join(format!("{nanos}-{}", name.to_string_lossy()));
    }
    std::fs::rename(abs, &dest)?;
    Ok(())
}

/// Delete an entry.
///
/// `mode`:
/// - `"permanent"`: deletes for real (`remove_dir_all` / `remove_file`).
/// - `"trash"`: soft-delete — moves under `<vault>/.trash/` (hidden by
///   [`read_tree`]); name collisions get a `{nanos}-` prefix.
/// - `"system"`: routes through the OS recycle bin via the `trash` crate
///   (Finder/Trash on macOS, Recycle Bin on Windows, FreeDesktop trash on
///   Linux). Returns an error if moving to the system trash fails instead of
///   silently falling back to `<vault>/.trash/` (Obsidian 1.15.1 parity: keeps
///   deleted sensitive files out of synced vault folders).
/// - `"permanent-empty"`: removes an empty folder only (the plugin API's
///   `adapter.rmdir(path, false)`); a file or a non-empty folder is refused.
///
/// The app folder `.jasper` itself is refused in every mode (its contents are
/// not): a plugin can reach this command, and losing it loses every setting.
pub fn delete_at(root: &Path, rel: &str, mode: &str) -> Result<(), VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    if !abs.exists() {
        return Err(VaultError::NotFound);
    }
    // Checked on the resolved path, so `./.jasper/`, `.JASPER` on a
    // case-insensitive disk and a dot-named symlink to it are all caught.
    let inside = abs.strip_prefix(root).unwrap_or(&abs);
    if inside.as_os_str().eq_ignore_ascii_case(".jasper") {
        return Err(VaultError::InvalidPath(
            "the .jasper folder cannot be deleted".into(),
        ));
    }
    // `abs` is the canonical path, so for a symlink it names the TARGET: a
    // permanent delete of a link to a folder emptied that folder, and trash
    // moved the target out of its place. Act on the link itself.
    let link = link_location(root, rel)?;
    let is_link = link.is_some();
    let abs = link.unwrap_or(abs);
    match mode {
        // A link is removed as a file entry (Windows directory links need
        // remove_dir). Node's rmdir refuses a link, and so does permanent-empty.
        "permanent" if is_link => {
            std::fs::remove_file(&abs).or_else(|_| std::fs::remove_dir(&abs))?;
        }
        "permanent-empty" => {
            if is_link || !abs.is_dir() {
                return Err(VaultError::InvalidPath(format!("not a folder: {rel}")));
            }
            // remove_dir fails on a non-empty folder ("Directory not empty").
            std::fs::remove_dir(&abs)?;
        }
        "permanent" => {
            if abs.is_dir() {
                std::fs::remove_dir_all(&abs)?;
            } else {
                std::fs::remove_file(&abs)?;
            }
        }
        "trash" => {
            move_to_vault_trash(root, &abs)?;
        }
        "system" => {
            trash::delete(&abs)
                .map_err(|e| VaultError::Io(format!("failed to move to system trash: {e}")))?;
        }
        _ => {
            return Err(VaultError::InvalidPath(format!(
                "unknown delete mode: {mode}"
            )))
        }
    }
    Ok(())
}

/// Where `rel` itself lives when its last component is a symlink: the
/// canonical parent joined with the link's name. `None` when it is not a
/// link. The location must be inside the vault: a name reached through a
/// folder link out of the vault is refused even if its target points back in.
/// `rel` was already validated by `resolve_in_vault` (no `..`, no absolute).
fn link_location(root: &Path, rel: &str) -> Result<Option<PathBuf>, VaultError> {
    let lexical: PathBuf = Path::new(rel)
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .collect();
    let joined = root.join(&lexical);
    let (Some(parent), Some(name)) = (joined.parent(), joined.file_name()) else {
        return Ok(None);
    };
    // A link earlier in the path is a folder the name is reached through;
    // canonicalizing the parent resolves those. Only the last one is removed.
    let location = parent.canonicalize()?.join(name);
    if !location.starts_with(root) {
        return Err(VaultError::OutsideVault);
    }
    let is_link = std::fs::symlink_metadata(&location)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    Ok(is_link.then_some(location))
}

#[cfg(test)]
#[path = "write_delete_tests.rs"]
mod delete_tests;
