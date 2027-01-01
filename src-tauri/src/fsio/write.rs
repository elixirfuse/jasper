use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{RenameResult, VaultError, MAX_BINARY_FILE_SIZE, MAX_TEXT_FILE_SIZE};
use jasper_core::vault_io::open_regular_file;

use crate::security::{
    ensure_parent_dirs, node_for, rel_of, resolve_in_vault, validate_new_name, validate_new_path,
    FileNode,
};

/// Write temp-then-rename so a crash of the app never leaves a half-written
/// file. NOT flushed to the disk first, so a power cut can: for passes over many
/// files (link and tag rewrites, publish output), where a flush per file would
/// take minutes. A save of one note goes through [`atomic_write_with_mtime`].
pub fn atomic_write(target: &Path, contents: &str) -> Result<(), VaultError> {
    write_via_tmp(target, contents.as_bytes(), None, false, || Ok(()))
}

/// [`atomic_write`], refused with [`VaultError::Changed`] when the file no
/// longer holds `expected`, the text `contents` was made from.
pub(crate) fn atomic_replace(
    target: &Path,
    contents: &str,
    expected: &str,
) -> Result<(), VaultError> {
    write_via_tmp(target, contents.as_bytes(), None, false, || {
        let (mut f, meta) = open_regular_file(target)?;
        let mut held = Vec::new();
        if meta.len() == expected.len() as u64 {
            std::io::Read::read_to_end(&mut f, &mut held)?;
        }
        if held == expected.as_bytes() {
            Ok(())
        } else {
            Err(VaultError::Changed)
        }
    })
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
    write_via_tmp(target, contents.as_bytes(), mtime_ms, true, || Ok(()))
}

/// Bytes twin of [`atomic_write`]: no mtime restore, not flushed.
pub fn atomic_write_bytes(target: &Path, contents: &[u8]) -> Result<(), VaultError> {
    write_via_tmp(target, contents, None, false, || Ok(()))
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
    write_via_tmp(target, contents, mtime_ms, true, || Ok(()))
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

/// `before_swap` runs once the new text is safely on disk, right before it takes
/// the old file's place; an error there leaves the old file as it was.
fn write_via_tmp(
    target: &Path,
    contents: &[u8],
    mtime_ms: Option<u128>,
    flush: bool,
    before_swap: impl FnOnce() -> Result<(), VaultError>,
) -> Result<(), VaultError> {
    let parent = target
        .parent()
        .ok_or_else(|| VaultError::InvalidPath("no parent".into()))?;
    // Before anything is written: an error after the rename would report a
    // failed save of a note that had in fact been replaced.
    let mtime = mtime_ms
        .map(|ms| {
            u64::try_from(ms)
                .ok()
                .and_then(|ms| UNIX_EPOCH.checked_add(std::time::Duration::from_millis(ms)))
                .ok_or_else(|| VaultError::InvalidPath("mtime_ms out of range".into()))
        })
        .transpose()?;
    // The swap makes a brand-new inode, so what the old file carried has to be
    // read first. `None` for a new file, or a platform/FS without `created()`.
    let original = std::fs::metadata(target).ok();
    let original_btime = original.as_ref().and_then(|m| m.created().ok());
    let tmp = parent.join(format!(".jasper-tmp-{}", tmp_suffix()));
    // Open with create_new (O_EXCL) so any pre-existing file or symlink at the
    // temp path fails — a symlink placed by an attacker cannot redirect the write.
    let f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    fill_tmp(f, contents, original.as_ref(), mtime, flush)
        .map_err(VaultError::from)
        .and_then(|()| before_swap())
        .and_then(|()| Ok(std::fs::rename(&tmp, target)?))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp); // best-effort: don't litter the vault
        })?;
    if let Some(btime) = original_btime {
        // Best-effort: an unsupported platform/filesystem must not fail the
        // save just because it can't restore birthtime.
        let _ = super::btime::set_birthtime(target, btime);
    }
    Ok(())
}

/// Everything the new file needs before it takes the old one's place. Takes the
/// handle by value: Windows refuses to rename a file that is still open.
fn fill_tmp(
    mut f: std::fs::File,
    contents: &[u8],
    original: Option<&std::fs::Metadata>,
    mtime: Option<SystemTime>,
    flush: bool,
) -> std::io::Result<()> {
    std::io::Write::write_all(&mut f, contents)?;
    // A note the user made private (0600) must not turn world-readable on the
    // next save. Best-effort: some network drives refuse chmod. Unix only: a
    // read-only flag on Windows would make the rename itself fail.
    #[cfg(unix)]
    if let Some(meta) = original {
        let _ = f.set_permissions(meta.permissions());
    }
    #[cfg(not(unix))]
    let _ = original;
    if let Some(time) = mtime {
        f.set_modified(time)?;
    }
    if flush {
        // Without it the rename can reach the disk before the text does, and a
        // power cut then leaves an empty note where the old one was.
        f.sync_all()?;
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

/// [`write_file_at`] for a save: refused with [`VaultError::Changed`] when the
/// file holds neither `expected` (what the edit started from) nor `contents`, so
/// an autosave cannot undo an edit the watcher has not reported yet. `None` for
/// `expected` writes over anything.
///
/// Returns the text it replaced, for File Recovery; `None` when that is not
/// text or over [`MAX_TEXT_FILE_SIZE`].
///
/// Looks at the file last, after the flush (milliseconds): another program
/// takes no lock we could hold, so the gap before the swap is all that is left.
pub fn replace_file_at(
    root: &Path,
    rel: &str,
    contents: &str,
    expected: Option<&str>,
    mtime_ms: Option<u128>,
) -> Result<Option<String>, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    if !abs.exists() {
        return Err(VaultError::NotFound);
    }
    let mut replaced = None;
    write_via_tmp(&abs, contents.as_bytes(), mtime_ms, true, || {
        // No size cap on a comparison: it only reads a file as long as a text
        // that is in memory already.
        let could_match = |len: u64| {
            [expected, Some(contents)]
                .iter()
                .flatten()
                .any(|t| t.len() as u64 == len)
        };
        let old = open_regular_file(&abs).and_then(|(mut f, meta)| {
            if expected.is_some() && !could_match(meta.len()) {
                return Err(VaultError::Changed);
            }
            if expected.is_none() && meta.len() > MAX_TEXT_FILE_SIZE {
                return Ok(None);
            }
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut bytes)?;
            Ok(Some(bytes))
        });
        let old = match (old, expected) {
            (Ok(Some(old)), Some(e)) if old != e.as_bytes() && old != contents.as_bytes() => {
                return Err(VaultError::Changed)
            }
            (Err(e), Some(_)) => return Err(e),
            (old, _) => old.unwrap_or(None),
        };
        replaced = old.and_then(|b| String::from_utf8(b).ok());
        Ok(())
    })?;
    Ok(replaced)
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
    atomic_write_bytes_with_mtime(&abs, contents, None)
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
    validate_new_path(root, rel)?;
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

/// Put a note back from its history: over the file if it is there, else as a
/// new one, with any folder that is gone too. Not for a save, which must not
/// bring back a note that was deleted meanwhile. Returns the text it replaced,
/// like [`replace_file_at`].
pub fn restore_note_at(
    root: &Path,
    rel: &str,
    contents: &str,
) -> Result<Option<String>, VaultError> {
    ensure_parent_dirs(root, rel)?;
    if resolve_in_vault(root, rel)?.exists() {
        return replace_file_at(root, rel, contents, None, None);
    }
    create_note_at(root, rel, contents, None).map(|_| None)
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
    create_attachment_inner(root, rel, contents, mtime_ms, true)
}

/// [`create_attachment_at`] without the disk flush, for copying a whole folder
/// in: a flush takes milliseconds per file, and the source is still there.
pub(crate) fn import_attachment_at(
    root: &Path,
    rel: &str,
    contents: &[u8],
    mtime_ms: Option<u128>,
) -> Result<FileNode, VaultError> {
    create_attachment_inner(root, rel, contents, mtime_ms, false)
}

fn create_attachment_inner(
    root: &Path,
    rel: &str,
    contents: &[u8],
    mtime_ms: Option<u128>,
    flush: bool,
) -> Result<FileNode, VaultError> {
    if rel.split('/').any(|c| c.starts_with('.')) {
        return Err(VaultError::InvalidPath(
            "refusing to write attachment into a hidden folder".into(),
        ));
    }
    validate_new_path(root, rel)?;
    // Create the (validated, containment-checked) parent chain first so a
    // nested `attachment_subfolder_path` like `assets/images` works — otherwise
    // `resolve_in_vault` fails canonicalizing a not-yet-existing parent, and the
    // paste aborts. This is the write primitive's job, not each frontend caller's.
    crate::security::ensure_parent_dirs(root, rel)?;
    // Containment-check the requested path; siblings in the same parent (the
    // suffixed candidates) are equally contained, so we reserve from `abs`.
    let requested = resolve_in_vault(root, rel)?;
    let abs = reserve_unique_path(&requested)?;
    if let Err(e) = write_via_tmp(&abs, contents, mtime_ms, flush, || Ok(())) {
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
    validate_new_path(root, rel)?;
    std::fs::create_dir(&abs)?; // parent must already exist
    node_for(root, &abs)
}

/// Rename or move an entry within the vault.
///
/// The link-rewrite implication (`[[wikilinks]]`) is NOT handled here — it
/// belongs to the metadata cache; we just return old+new rel so it can later.
///
/// #26: On case-insensitive filesystems (macOS APFS, Windows NTFS), a case-only
/// rename (e.g. `foo.md` → `Foo.md`) would trip the "already exists" check
/// because it's the same entry. That is detected and goes through a temp name,
/// so the casing change succeeds on every platform.
///
/// Both ends are named by [`location_of`], not by the canonical path: that one
/// spells an existing entry as it is on disk (so `Foo.md` came back as
/// `foo.md` and the rename did nothing) and follows a symlink to its target.
pub fn rename_at(root: &Path, from: &str, to: &str) -> Result<RenameResult, VaultError> {
    let from_canon = resolve_in_vault(root, from)?;
    if !from_canon.exists() {
        return Err(VaultError::NotFound);
    }
    let from_abs = link_location(root, from)?.unwrap_or(from_canon);
    let to_canon = resolve_in_vault(root, to)?;
    let to_abs = location_of(root, to)?.ok_or_else(|| VaultError::InvalidPath(to.into()))?;
    let done = RenameResult {
        old_rel: rel_of(root, &from_abs)?,
        new_rel: rel_of(root, &to_abs)?,
    };
    if from_abs == to_abs {
        return Ok(done);
    }
    // A move to another folder keeps the name, whatever it is.
    if let Some(name) = to_abs
        .file_name()
        .filter(|n| from_abs.file_name() != Some(n))
    {
        validate_new_name(name)?;
    }
    if to_abs.symlink_metadata().is_ok() {
        // The same entry under another spelling, or a different one? A link
        // and its target canonicalize alike too, but then the new name is
        // itself on disk, letter for letter.
        let same_entry = from_abs.parent() == to_abs.parent()
            && from_abs.canonicalize().is_ok_and(|a| a == to_canon)
            && !has_exact_name(&to_abs)?;
        if !same_entry {
            return Err(VaultError::AlreadyExists);
        }
        // Dot-prefixed, so the watcher and the file tree never see it.
        let tmp = to_abs.with_file_name(format!(".jasper-tmp-{}", tmp_suffix()));
        std::fs::rename(&from_abs, &tmp)?;
        std::fs::rename(&tmp, &to_abs).inspect_err(|_| {
            // Or the note would be gone under a hidden name.
            let _ = std::fs::rename(&tmp, &from_abs);
        })?;
        return Ok(done);
    }
    std::fs::rename(&from_abs, &to_abs)?;
    Ok(done)
}

/// Whether the folder of `path` lists an entry spelled exactly like it.
pub(crate) fn has_exact_name(path: &Path) -> std::io::Result<bool> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(false);
    };
    for entry in std::fs::read_dir(parent)? {
        if entry?.file_name() == name {
            return Ok(true);
        }
    }
    Ok(false)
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

/// Where the entry `rel` itself lives: the canonical parent joined with the
/// last name as given. The location must be inside the vault: a name reached
/// through a folder link out of the vault is refused even if its target points
/// back in. `rel` was already validated by `resolve_in_vault` (no `..`, no
/// absolute). `None` when `rel` names no entry (the vault root).
fn location_of(root: &Path, rel: &str) -> Result<Option<PathBuf>, VaultError> {
    let lexical: PathBuf = Path::new(rel)
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .collect();
    let (Some(parent), Some(name)) = (lexical.parent(), lexical.file_name()) else {
        return Ok(None);
    };
    // A link earlier in the path is a folder the name is reached through;
    // canonicalizing the parent resolves those, never the last one.
    let location = root.join(parent).canonicalize()?.join(name);
    if !location.starts_with(root) {
        return Err(VaultError::OutsideVault);
    }
    Ok(Some(location))
}

/// [`location_of`] when the entry is a symlink, `None` when it is not.
fn link_location(root: &Path, rel: &str) -> Result<Option<PathBuf>, VaultError> {
    Ok(location_of(root, rel)?.filter(|location| {
        std::fs::symlink_metadata(location).is_ok_and(|m| m.file_type().is_symlink())
    }))
}

/// Whether two vault paths name one file: `./a.md`, another case on a disk that
/// ignores it, or a symlink. Comparing the strings misses all three.
pub(crate) fn is_same_file(root: &Path, a: &str, b: &str) -> bool {
    a == b
        || matches!(
            (resolve_in_vault(root, a), resolve_in_vault(root, b)),
            (Ok(a), Ok(b)) if a == b
        )
}

#[cfg(test)]
#[path = "write_delete_tests.rs"]
mod delete_tests;
