//! Security helpers: vault path containment.
//!
//! Delegated to [`jasper_core::security`] so both the Tauri backend and
//! `crates/jasper-gpu` enforce identical containment and Windows filename
//! hazard rules.

pub use jasper_core::security::{
    ensure_app_dir_contained, ensure_parent_dirs, node_for, rel_of, resolve_dir_in_vault,
    resolve_in_vault, validate_component_name, validate_new_name, validate_new_path, FileNode,
};

/// The folder behind an "Open ... folder" button (`.jasper/snippets`,
/// `.jasper/themes`), created if absent. It is handed to the OS opener, which
/// launches whatever it is given: a planted `snippets -> Payload.app` link
/// would run that app. So it must be a real directory inside the vault.
pub fn app_folder_to_open(
    root: &std::path::Path,
    rel: &str,
) -> Result<std::path::PathBuf, crate::fsio::VaultError> {
    use crate::fsio::VaultError;
    ensure_parent_dirs(root, &format!("{rel}/_"))?;
    let dir = root.join(rel);
    let real_dir = std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir());
    if !real_dir || !dir.canonicalize()?.starts_with(root) {
        return Err(VaultError::OutsideVault);
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsio::VaultError;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn rejects_absolute_path() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "/etc/passwd"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_parentdir_traversal() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "../etc/passwd"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_mid_path_traversal() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "foo/../../../etc/passwd"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn accepts_normal_path() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("notes")).unwrap();
        let abs = resolve_in_vault(&root, "notes/hello.md").unwrap();
        assert!(abs.starts_with(&root));
    }

    #[test]
    fn rejects_symlink_outside_vault() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/passwd", root.join("escape_link")).unwrap();
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(
                r"C:\Windows\System32\drivers\etc\hosts",
                root.join("escape_link"),
            )
            .unwrap();
        }
        assert!(matches!(
            resolve_in_vault(&root, "escape_link"),
            Err(VaultError::OutsideVault)
        ));
    }

    #[test]
    fn rejects_con_with_extension_and_multi_extension() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "CON.md"),
            Err(VaultError::InvalidPath(_))
        ));
        assert!(matches!(
            resolve_in_vault(&root, "CON.tar.gz"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_nul_bare() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "NUL"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_com1_case_insensitive() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "com1.txt"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_lpt9() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "LPT9.doc"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_colon_ads() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "note.md:hidden"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_trailing_dot_and_space() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "myfile."),
            Err(VaultError::InvalidPath(_))
        ));
        assert!(matches!(
            resolve_in_vault(&root, "myfile "),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn accepts_normal_filenames() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("tags")).unwrap();
        fs::create_dir_all(root.join("deep/nested/folder")).unwrap();
        assert!(resolve_in_vault(&root, "normal file.md").is_ok());
        assert!(resolve_in_vault(&root, "tags/note #1.md").is_ok());
        assert!(resolve_in_vault(&root, "deep/nested/folder/file.txt").is_ok());
        assert!(resolve_in_vault(&root, "CONfig.md").is_ok());
        assert!(resolve_in_vault(&root, "LPT0.md").is_ok());
    }

    #[test]
    fn rejects_con_in_subdirectory() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "subfolder/CON.md"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rel_of_returns_forward_slashed() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let child = root.join("a").join("b.md");
        fs::create_dir_all(child.parent().unwrap()).unwrap();
        fs::write(&child, "").unwrap();
        let rel = rel_of(&root, &child).unwrap();
        assert_eq!(rel, "a/b.md");
    }

    #[test]
    fn ensure_parent_dirs_creates_nested_and_rejects_traversal() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        ensure_parent_dirs(&root, "assets/images/Pasted-1.png").unwrap();
        assert!(root.join("assets/images").is_dir());
        ensure_parent_dirs(&root, "top.png").unwrap();
        assert!(matches!(
            ensure_parent_dirs(&root, "../evil/x.png"),
            Err(VaultError::InvalidPath(_))
        ));
        assert!(!root.parent().unwrap().join("evil").exists());
    }

    #[test]
    fn node_for_file_and_folder() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub/note.md"), "").unwrap();

        let dir_node = node_for(&root, &root.join("sub")).unwrap();
        assert_eq!(dir_node.kind, "folder");
        assert_eq!(dir_node.name, "sub");

        let file_node = node_for(&root, &root.join("sub/note.md")).unwrap();
        assert_eq!(file_node.kind, "file");
        assert_eq!(file_node.name, "note.md");
    }

    #[test]
    fn delete_and_rename_refuse_the_vault_root() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::write(root.join("keep.md"), "x").unwrap();
        for rel in ["", "."] {
            assert!(crate::fsio::delete_at(&root, rel, "permanent").is_err());
            assert!(crate::fsio::delete_at(&root, rel, "trash").is_err());
            assert!(crate::fsio::rename_at(&root, rel, "moved").is_err());
            assert!(crate::fsio::rename_at(&root, "keep.md", rel).is_err());
        }
        assert!(
            root.join("keep.md").is_file(),
            "vault contents were deleted"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_app_folder_is_opened_only_when_it_is_a_real_folder_in_the_vault() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("vault");
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        // Created on first use.
        let dir = app_folder_to_open(&root, ".jasper/themes").unwrap();
        assert!(dir.is_dir());
        // A link to an app bundle, even one inside the vault, is refused.
        fs::create_dir_all(root.join("Payload.app/Contents")).unwrap();
        std::os::unix::fs::symlink(root.join("Payload.app"), root.join(".jasper/snippets"))
            .unwrap();
        assert!(matches!(
            app_folder_to_open(&root, ".jasper/snippets"),
            Err(VaultError::OutsideVault)
        ));
        // So is a plain file in its place.
        fs::write(root.join(".jasper/other"), "x").unwrap();
        assert!(app_folder_to_open(&root, ".jasper/other").is_err());
    }
}
