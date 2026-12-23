use super::helpers::{
    check_vault_nesting, inspect_vault_target_dir, is_inside_dir, prepare_new_vault_dir,
    prepare_new_vault_dir_with_mode, prepare_new_vault_dir_with_remover,
};
use super::types::{registry_view, CreateVaultMode};
use crate::{VaultEntry, VaultError};
use std::path::Path;
use tempfile::tempdir;

// Covers the pure create-vault core: the security-relevant paths (name
// validation, nesting, atomic-exclusive create) plus the Welcome seed.
#[test]
fn create_vault_dir_mkdirs_and_seeds_welcome() {
    let parent = tempdir().unwrap();
    let p = parent.path().to_string_lossy().into_owned();

    let child = prepare_new_vault_dir(&p, "My Vault", std::iter::empty()).unwrap();
    assert!(child.is_dir(), "vault dir created");
    let welcome = child.join("Welcome.md");
    assert!(welcome.is_file(), "Welcome.md seeded");
    let body = std::fs::read_to_string(&welcome).unwrap();
    assert!(body.starts_with("# Welcome"), "seed body written");
}

#[test]
fn create_vault_dir_rejects_duplicate_name() {
    let parent = tempdir().unwrap();
    let p = parent.path().to_string_lossy().into_owned();
    prepare_new_vault_dir(&p, "Dup", std::iter::empty()).unwrap();
    // Second create with the same name hits the atomic-exclusive create.
    assert!(matches!(
        prepare_new_vault_dir(&p, "Dup", std::iter::empty()),
        Err(VaultError::AlreadyExists)
    ));
}

#[test]
fn create_vault_dir_rejects_invalid_names() {
    let parent = tempdir().unwrap();
    let p = parent.path().to_string_lossy().into_owned();
    for bad in [
        "",
        "  ",
        "..",
        ".",
        "a/b",
        "a\\b",
        "CON",
        "NUL.md",
        "trailing.",
        "ads:x",
        "bell\u{7}",
    ] {
        assert!(
            matches!(
                prepare_new_vault_dir(&p, bad, std::iter::empty()),
                Err(VaultError::InvalidPath(_))
            ),
            "name {bad:?} should be rejected as InvalidPath"
        );
    }
}

#[test]
fn create_vault_dir_rejects_nested_vault() {
    let parent = tempdir().unwrap();
    let p = parent
        .path()
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    // An existing vault at the parent itself: creating a child inside it is
    // nesting and must be refused.
    let err = prepare_new_vault_dir(&p, "inner", std::iter::once(p.as_str()));
    assert!(matches!(err, Err(VaultError::InvalidPath(_))));
    assert!(!parent.path().join("inner").exists(), "no dir left behind");
}

#[test]
fn is_inside_dir_catches_self_child_and_not_yet_existing() {
    let outer = tempdir().unwrap();
    let install = outer.path().join("app");
    let nested = install.join("sub");
    let sibling = outer.path().join("vaults");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir_all(&sibling).unwrap();

    assert!(is_inside_dir(&install, &install));
    assert!(is_inside_dir(&nested, &install));
    assert!(is_inside_dir(&install.join("future-vault"), &install));
    assert!(!is_inside_dir(&sibling, &install));
    assert!(!is_inside_dir(&sibling.join("future-vault"), &install));
}

#[test]
fn check_vault_nesting_respects_allow_same() {
    let p = Path::new("/vaults/alpha");
    assert!(check_vault_nesting(p, ["/vaults/alpha"], false).is_err());
    assert!(check_vault_nesting(p, ["/vaults/alpha"], true).is_ok());
    assert!(check_vault_nesting(Path::new("/vaults/alpha/sub"), ["/vaults/alpha"], true).is_err());
    assert!(check_vault_nesting(Path::new("/vaults"), ["/vaults/alpha"], true).is_err());
    assert!(check_vault_nesting(Path::new("/vaults/beta"), ["/vaults/alpha"], false).is_ok());
}

#[test]
fn inspect_vault_target_dir_covers_states() {
    let parent = tempdir().unwrap();
    let p_canon = parent.path().canonicalize().unwrap();
    let p = p_canon.to_string_lossy().into_owned();

    // Missing target
    let missing = inspect_vault_target_dir(&p, "fresh", std::iter::empty()).unwrap();
    assert!(!missing.exists);
    assert!(!missing.is_dir);
    assert!(!missing.nested_conflict);

    // Empty dir
    std::fs::create_dir(p_canon.join("empty_dir")).unwrap();
    let empty = inspect_vault_target_dir(&p, "empty_dir", std::iter::empty()).unwrap();
    assert!(empty.exists && empty.is_dir && empty.is_empty);
    assert_eq!(empty.entry_count, 0);
    assert!(!empty.has_jasper && !empty.has_obsidian);

    // Non-empty dir with .jasper and .obsidian, plus already_registered
    let populated = p_canon.join("populated");
    std::fs::create_dir_all(populated.join(".jasper")).unwrap();
    std::fs::create_dir_all(populated.join(".obsidian")).unwrap();
    std::fs::write(populated.join("note.md"), "hi").unwrap();
    let reg = populated.to_string_lossy().into_owned();
    let pop_info = inspect_vault_target_dir(&p, "populated", [reg.as_str()]).unwrap();
    assert!(pop_info.exists && pop_info.is_dir && !pop_info.is_empty);
    assert_eq!(pop_info.entry_count, 3);
    assert!(pop_info.has_jasper && pop_info.has_obsidian);
    assert!(pop_info.already_registered);
    assert!(!pop_info.nested_conflict);

    // Regular file
    std::fs::write(p_canon.join("plain.txt"), "data").unwrap();
    let file_info = inspect_vault_target_dir(&p, "plain.txt", std::iter::empty()).unwrap();
    assert!(file_info.exists && !file_info.is_dir && !file_info.is_symlink);

    // Nested conflict
    let nested = inspect_vault_target_dir(&p, "fresh", [p.as_str()]).unwrap();
    assert!(nested.nested_conflict);
}

#[test]
fn prepare_new_vault_use_existing_preserves_and_seeds() {
    let parent = tempdir().unwrap();
    let p_canon = parent.path().canonicalize().unwrap();
    let p = p_canon.to_string_lossy().into_owned();

    // Non-empty dir keeps existing files and doesn't force Welcome.md
    let existing_dir = p_canon.join("has_files");
    std::fs::create_dir(&existing_dir).unwrap();
    std::fs::write(existing_dir.join("Keep.md"), "keep me").unwrap();
    let out = prepare_new_vault_dir_with_mode(
        &p,
        "has_files",
        std::iter::empty(),
        CreateVaultMode::UseExisting,
    )
    .unwrap();
    assert_eq!(out, existing_dir);
    assert_eq!(
        std::fs::read_to_string(existing_dir.join("Keep.md")).unwrap(),
        "keep me"
    );
    assert!(!existing_dir.join("Welcome.md").exists());

    // Empty dir gets Welcome.md seeded
    let empty_dir = p_canon.join("empty_existing");
    std::fs::create_dir(&empty_dir).unwrap();
    prepare_new_vault_dir_with_mode(
        &p,
        "empty_existing",
        std::iter::empty(),
        CreateVaultMode::UseExisting,
    )
    .unwrap();
    assert!(empty_dir.join("Welcome.md").is_file());

    // Regular file rejected
    std::fs::write(p_canon.join("file_target"), "x").unwrap();
    let err = prepare_new_vault_dir_with_mode(
        &p,
        "file_target",
        std::iter::empty(),
        CreateVaultMode::UseExisting,
    );
    assert!(matches!(err, Err(VaultError::InvalidPath(_))));
}

#[test]
fn prepare_new_vault_overwrite_replaces_dir_and_rejects_file_or_symlink() {
    let parent = tempdir().unwrap();
    let p_canon = parent.path().canonicalize().unwrap();
    let p = p_canon.to_string_lossy().into_owned();

    // Non-empty dir replaced cleanly using injected remover
    let target = p_canon.join("old_vault");
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("old.md"), "old").unwrap();
    let out = prepare_new_vault_dir_with_remover(
        &p,
        "old_vault",
        std::iter::empty(),
        CreateVaultMode::Overwrite,
        |dir| std::fs::remove_dir_all(dir).map_err(|e| VaultError::Io(e.to_string())),
    )
    .unwrap();
    assert_eq!(out, target);
    assert!(!target.join("old.md").exists());
    assert!(target.join("Welcome.md").is_file());

    // Regular file rejected without calling remover
    std::fs::write(p_canon.join("file_target"), "x").unwrap();
    let file_err = prepare_new_vault_dir_with_remover(
        &p,
        "file_target",
        std::iter::empty(),
        CreateVaultMode::Overwrite,
        |_| unreachable!("remover must not run on file"),
    );
    assert!(matches!(file_err, Err(VaultError::InvalidPath(_))));

    // Nested conflict rejected without calling remover
    let nested_err = prepare_new_vault_dir_with_remover(
        &p,
        "old_vault",
        [p.as_str()],
        CreateVaultMode::Overwrite,
        |_| unreachable!("remover must not run on nested conflict"),
    );
    assert!(matches!(nested_err, Err(VaultError::InvalidPath(_))));

    // Symlink rejected without calling remover
    #[cfg(unix)]
    {
        let link = p_canon.join("sym_target");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let sym_err = prepare_new_vault_dir_with_remover(
            &p,
            "sym_target",
            std::iter::empty(),
            CreateVaultMode::Overwrite,
            |_| unreachable!("remover must not run on symlink"),
        );
        assert!(matches!(sym_err, Err(VaultError::InvalidPath(_))));
    }
}

// Every vault some window shows is `open`; only this window's own is `here`.
#[test]
fn registry_view_marks_the_vault_of_the_calling_window() {
    let entry = |path: &str| VaultEntry {
        path: path.into(),
        ts: 0,
        open: true,
        temporary: false,
    };
    let vaults = [("aaaa", "/v/other"), ("cccc", "/v/mine")]
        .map(|(id, path)| (id.to_string(), entry(path)))
        .into();
    let here = |active| -> Vec<String> {
        registry_view(&vaults, active)
            .into_iter()
            .filter(|v| v.open && v.here)
            .map(|v| v.id)
            .collect()
    };
    assert_eq!(here(Some("cccc")), ["cccc"]);
    assert!(here(None).is_empty());
}
