use super::helpers::{is_inside_dir, prepare_new_vault_dir};
use crate::VaultError;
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
