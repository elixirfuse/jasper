use super::*;
use std::fs;
use tempfile::tempdir;

#[test]
fn rejects_absolute_and_traversal_paths() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    assert!(matches!(
        resolve_in_vault(&root, "/etc/passwd"),
        Err(VaultError::InvalidPath(_))
    ));
    assert!(matches!(
        resolve_in_vault(&root, "../etc/passwd"),
        Err(VaultError::InvalidPath(_))
    ));
    assert!(matches!(
        resolve_in_vault(&root, "foo/../../../etc/passwd"),
        Err(VaultError::InvalidPath(_))
    ));
}

#[test]
fn rejects_windows_hazards_including_multi_extension_dos_names() {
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
    assert!(matches!(
        resolve_in_vault(&root, "nul.backup.md"),
        Err(VaultError::InvalidPath(_))
    ));
    assert!(matches!(
        resolve_in_vault(&root, "note.md:hidden"),
        Err(VaultError::InvalidPath(_))
    ));
    assert!(matches!(
        resolve_in_vault(&root, "trailing."),
        Err(VaultError::InvalidPath(_))
    ));
    assert!(matches!(
        resolve_in_vault(&root, "trailing "),
        Err(VaultError::InvalidPath(_))
    ));
}

#[test]
fn lexical_validation_catches_bad_paths() {
    assert!(validate_vault_rel_path("Notes/Meeting 2026.md").is_ok());
    assert!(validate_vault_rel_path("").is_err());
    assert!(validate_vault_rel_path("a\0b.md").is_err());
    assert!(validate_vault_rel_path("a\\b.md").is_err());
    assert!(validate_vault_rel_path("a//b.md").is_err());
    assert!(validate_vault_rel_path("sub/CON.tar.gz").is_err());
    assert!(validate_vault_rel_path("../secret.md").is_err());
}

#[test]
fn accepts_normal_paths_and_creates_parents() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("notes")).unwrap();
    let abs = resolve_in_vault(&root, "notes/hello.md").unwrap();
    assert!(abs.starts_with(&root));
    ensure_parent_dirs(&root, "assets/images/Pasted-1.png").unwrap();
    assert!(root.join("assets/images").is_dir());
}

#[test]
fn rejects_symlink_outside_vault() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/passwd", root.join("escape_link")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(
        r"C:\Windows\System32\drivers\etc\hosts",
        root.join("escape_link"),
    )
    .unwrap();
    assert!(matches!(
        resolve_in_vault(&root, "escape_link"),
        Err(VaultError::OutsideVault)
    ));
}

#[test]
fn prose_sanitizer_keeps_rtl_marks_and_strips_overrides() {
    let rtl_prose = "שלום \u{200F}world\u{200E} \u{061C}مرحبا \u{202E}trojan\u{2066}!\x00\x07";
    assert_eq!(
        sanitize_prose_text(rtl_prose),
        "שלום \u{200F}world\u{200E} \u{061C}مرحبا trojan!"
    );
    assert_eq!(
        sanitize_identifier_text(rtl_prose),
        "שלום world مرحبا trojan!"
    );
}
