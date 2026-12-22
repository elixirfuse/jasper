//! Export session state and boundary validation for `jasper-export`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::VaultError;

/// Picked export destination path paired with the format's expected destination kind.
#[derive(Debug, Clone)]
pub struct PickedExportDestSlot {
    pub path: PathBuf,
    pub kind: jasper_export::DestinationKind,
}

/// Per-session export slots (picked destination, last output path, active job context).
#[derive(Default)]
pub struct ExportSlots {
    pub picked_export_dest: Mutex<Option<PickedExportDestSlot>>,
    pub last_export_output: Mutex<Option<PathBuf>>,
    pub active_export: Mutex<Option<Arc<jasper_export::ExportContext>>>,
}

impl ExportSlots {
    /// Cancel any active export and clear pending destination/output slots on vault teardown.
    pub fn reset(&self) {
        *self
            .picked_export_dest
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .last_export_output
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(ctx) = self
            .active_export
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            ctx.cancel();
        }
    }
}

/// Reject importing paths that live inside, equal, or contain the active vault
/// root, preventing recursive self-import.
pub fn validate_import_source(vault_root: &Path, path: &Path) -> Result<PathBuf, VaultError> {
    let canon_vault = vault_root.canonicalize()?;
    let canon = path.canonicalize().map_err(|_| {
        VaultError::InvalidPath(format!("import source not found: {}", path.display()))
    })?;
    if canon == canon_vault || canon.starts_with(&canon_vault) || canon_vault.starts_with(&canon) {
        return Err(VaultError::InvalidPath(
            "cannot import from inside or containing the active vault".into(),
        ));
    }
    Ok(canon)
}

/// Reject exporting to the vault root itself, a symlink, or any path inside the active vault.
pub fn validate_export_dest(vault_root: &Path, dest: &Path) -> Result<PathBuf, VaultError> {
    let canon_vault = vault_root.canonicalize()?;
    if dest
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(VaultError::InvalidPath(
            "refusing symlink as export destination".into(),
        ));
    }
    let resolved = if dest.exists() {
        dest.canonicalize()?
    } else {
        let parent = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| VaultError::InvalidPath("export destination has no parent".into()))?;
        let name = dest
            .file_name()
            .ok_or_else(|| VaultError::InvalidPath("export destination has no filename".into()))?;
        // Walk up to nearest existing ancestor so `..` / symlinks are normalized safely.
        let mut existing = parent.to_path_buf();
        let mut tail = Vec::new();
        while !existing.exists() {
            let Some(seg) = existing.file_name().map(|s| s.to_os_string()) else {
                break;
            };
            tail.push(seg);
            let Some(p) = existing.parent() else {
                break;
            };
            existing = p.to_path_buf();
        }
        let mut base = existing.canonicalize()?;
        for seg in tail.into_iter().rev() {
            base.push(seg);
        }
        base.push(name);
        base
    };
    if resolved == canon_vault || resolved.starts_with(&canon_vault) {
        return Err(VaultError::InvalidPath(
            "export destination cannot be inside the active vault".into(),
        ));
    }
    Ok(resolved)
}

/// Where a folder export writes. A folder export replaces same-named files
/// without asking, and the folder picker (unlike a save dialog) never warned
/// about any. So a picked folder that already holds something gets a new
/// folder inside it, `<vault> export`, `<vault> export 2`, ...
pub fn folder_export_target(vault_root: &Path, picked: &Path) -> Result<PathBuf, VaultError> {
    const OS_CLUTTER: [&str; 3] = [".DS_Store", "desktop.ini", "Thumbs.db"];
    let mut entries = match std::fs::read_dir(picked) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(picked.to_owned()),
        Err(e) => return Err(e.into()),
    };
    // An entry that cannot be read counts as something.
    if entries.all(|e| e.is_ok_and(|e| OS_CLUTTER.iter().any(|c| e.file_name() == *c))) {
        return Ok(picked.to_owned());
    }
    let vault = vault_root
        .file_name()
        .map_or_else(|| "Jasper".into(), |n| n.to_string_lossy());
    for n in 1..1000 {
        let name = match n {
            1 => format!("{vault} export"),
            _ => format!("{vault} export {n}"),
        };
        let dir = picked.join(name);
        // Fails on anything already there, so the folder is ours.
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(VaultError::AlreadyExists)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_export_never_lands_among_existing_files() {
        let vault = Path::new("/vaults/Notes");
        let dir = tempfile::tempdir().unwrap();
        let picked = dir.path();
        // Empty (or holding only what Finder leaves behind): used as it is.
        assert_eq!(folder_export_target(vault, picked).unwrap(), picked);
        std::fs::write(picked.join(".DS_Store"), "").unwrap();
        assert_eq!(folder_export_target(vault, picked).unwrap(), picked);

        std::fs::write(picked.join("Todo.md"), "not from Jasper").unwrap();
        for name in ["Notes export", "Notes export 2"] {
            let target = folder_export_target(vault, picked).unwrap();
            assert_eq!(target, picked.join(name));
            assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
        }
        let missing = picked.join("new");
        assert_eq!(folder_export_target(vault, &missing).unwrap(), missing);
    }

    #[test]
    fn import_export_vault_boundary_checks() {
        let vault_dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(vault_dir.path().join("note.md"), "hi").unwrap();
        std::fs::write(outside.path().join("src.md"), "ext").unwrap();

        assert!(validate_import_source(vault_dir.path(), vault_dir.path()).is_err());
        assert!(
            validate_import_source(vault_dir.path(), &vault_dir.path().join("note.md")).is_err()
        );
        if let Some(parent_of_vault) = vault_dir.path().parent() {
            assert!(validate_import_source(vault_dir.path(), parent_of_vault).is_err());
        }
        assert!(validate_import_source(vault_dir.path(), &outside.path().join("src.md")).is_ok());

        assert!(validate_export_dest(vault_dir.path(), &vault_dir.path().join("out.zip")).is_err());
        assert!(validate_export_dest(vault_dir.path(), &outside.path().join("out.zip")).is_ok());
    }

    #[test]
    fn export_slots_reset_cancels_active_and_clears_paths() {
        let slots = ExportSlots::default();
        let ctx = Arc::new(jasper_export::ExportContext::new());
        *slots.active_export.lock().unwrap() = Some(Arc::clone(&ctx));
        *slots.picked_export_dest.lock().unwrap() = Some(PickedExportDestSlot {
            path: PathBuf::from("/tmp/out.zip"),
            kind: jasper_export::DestinationKind::File,
        });
        *slots.last_export_output.lock().unwrap() = Some(PathBuf::from("/tmp/out.zip"));

        slots.reset();
        assert!(ctx.is_cancelled());
        assert!(slots.picked_export_dest.lock().unwrap().is_none());
        assert!(slots.last_export_output.lock().unwrap().is_none());
        assert!(slots.active_export.lock().unwrap().is_none());
    }
}
