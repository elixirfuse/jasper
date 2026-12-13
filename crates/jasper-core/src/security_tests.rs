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

#[test]
fn rejects_paths_that_name_the_vault_root() {
    // A path with no real component resolves to the root itself; a delete or
    // rename on it would act on the whole vault.
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    for rel in ["", ".", "./", "./."] {
        assert!(
            matches!(
                resolve_in_vault(&root, rel),
                Err(VaultError::InvalidPath(_))
            ),
            "{rel:?} must not resolve to the vault root"
        );
    }
    assert_eq!(resolve_dir_in_vault(&root, "").unwrap(), root);
    fs::create_dir_all(root.join("sub")).unwrap();
    assert_eq!(
        resolve_dir_in_vault(&root, "sub").unwrap(),
        root.join("sub")
    );
}

#[cfg(unix)]
#[test]
fn ensure_parent_dirs_creates_nothing_outside_the_vault() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("vault");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let root = root.canonicalize().unwrap();
    std::os::unix::fs::symlink(&outside, root.join("ext")).unwrap();
    assert!(matches!(
        ensure_parent_dirs(&root, "ext/new/a.png"),
        Err(VaultError::OutsideVault)
    ));
    assert!(
        !outside.join("new").exists(),
        "folder created outside the vault"
    );
}

#[test]
fn rejects_the_remaining_windows_device_names() {
    for bad in [
        "CONIN$",
        "conout$.md",
        "sub/CONIN$.txt",
        "COM\u{b9}.md",
        "com\u{b2}",
        "LPT\u{b3}.log",
    ] {
        assert!(validate_vault_rel_path(bad).is_err(), "{bad}");
    }
    for ok in ["CONINx.md", "COM10.md", "console.md", "LPTX.md"] {
        assert!(validate_vault_rel_path(ok).is_ok(), "{ok}");
    }
}

/// On Windows `JASPER~1` is the 8.3 short name of `.jasper`: a synced or
/// imported `JASPER~1/plugins/x/main.js` lands in `.jasper/plugins`. Windows
/// canonicalization expands short names, so the check compares the hidden
/// components the caller named with the ones the canonical path has. A
/// symlink into `.jasper` is the same shape on every platform.
#[cfg(unix)]
#[test]
fn a_path_that_resolves_into_a_hidden_folder_must_name_it() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::create_dir_all(root.join(".jasper/plugins")).unwrap();
    fs::write(root.join(".jasper/app.json"), "{}").unwrap();
    std::os::unix::fs::symlink(root.join(".jasper"), root.join("JASPER~1")).unwrap();
    for bad in ["JASPER~1/app.json", "JASPER~1/plugins/x.js", "JASPER~1"] {
        assert!(
            matches!(resolve_in_vault(&root, bad), Err(VaultError::OutsideVault)),
            "{bad}"
        );
    }
    // Naming the hidden folder directly is the caller's own choice.
    assert!(resolve_in_vault(&root, ".jasper/app.json").is_ok());
    // A vault that itself sits under a dot folder is fine.
    let nested = root.join(".hidden-parent/vault");
    fs::create_dir_all(&nested).unwrap();
    let nested = nested.canonicalize().unwrap();
    fs::write(nested.join("a.md"), "x").unwrap();
    assert!(resolve_in_vault(&nested, "a.md").is_ok());
    assert!(resolve_in_vault(&nested, "new.md").is_ok());
}

/// A synced vault can carry `.jasper -> ~/Library/LaunchAgents`: every
/// per-vault config write (`app.json`, `workspace.json`, ...) would then land
/// there. The folder is checked once, when the vault opens.
#[cfg(unix)]
#[test]
fn an_app_folder_must_stay_inside_the_vault() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("vault");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let root = root.canonicalize().unwrap();

    // Missing, or a real folder: fine.
    assert!(ensure_app_dir_contained(&root, ".jasper").is_ok());
    fs::create_dir_all(root.join(".jasper")).unwrap();
    assert!(ensure_app_dir_contained(&root, ".jasper").is_ok());
    fs::remove_dir(root.join(".jasper")).unwrap();

    // A link to another folder of the same vault: still inside.
    fs::create_dir_all(root.join("config")).unwrap();
    std::os::unix::fs::symlink(root.join("config"), root.join(".jasper")).unwrap();
    assert!(ensure_app_dir_contained(&root, ".jasper").is_ok());
    fs::remove_file(root.join(".jasper")).unwrap();

    // A link out of the vault, or one that points nowhere yet.
    std::os::unix::fs::symlink(&outside, root.join(".jasper")).unwrap();
    assert!(matches!(
        ensure_app_dir_contained(&root, ".jasper"),
        Err(VaultError::OutsideVault)
    ));
    fs::remove_file(root.join(".jasper")).unwrap();
    std::os::unix::fs::symlink(outside.join("later"), root.join(".jasper")).unwrap();
    assert!(matches!(
        ensure_app_dir_contained(&root, ".jasper"),
        Err(VaultError::OutsideVault)
    ));
}
