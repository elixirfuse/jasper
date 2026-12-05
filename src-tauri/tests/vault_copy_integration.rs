// "Copy settings from" integration tests: selective categories, allowlist
// (workspace.json / enable-state never copied), symlink skip, registry-id
// source validation, and size caps — against real temp vaults.

use std::fs;
use std::path::Path;

use jasper_lib::vault_copy::{
    execute_copy, plan_copy, resolve_copy_source, CopyCategories, CopyLimits, DEFAULT_LIMITS,
};
use jasper_lib::{upsert_vault_by_path, GlobalConfig, VaultError};

fn write(root: &Path, rel: &str, body: &str) {
    let p = root.join(".jasper").join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}

/// A source vault with every kind of `.jasper/` state.
fn source() -> tempfile::TempDir {
    let d = tempfile::TempDir::new().unwrap();
    let r = d.path();
    write(r, "app.json", r#"{"delete_mode":"trash"}"#);
    write(r, "appearance.json", r##"{"accent_color":"#123456"}"##);
    write(r, "types.json", r#"{"types":{}}"#);
    write(r, "core-plugins.json", r#"{"graph":false}"#);
    write(r, "hotkeys.json", "{}");
    write(r, "workspace.json", r#"{"layout":1}"#);
    write(r, "bookmarks.json", "[]");
    write(r, "community-plugins.json", r#"["demo"]"#);
    write(r, "snippets.json", r#"{"enabled":["s"]}"#);
    write(r, "plugins/demo/manifest.json", r#"{"id":"demo"}"#);
    write(r, "plugins/demo/main.js", "module.exports = {};");
    write(r, "themes/Mono/theme.css", "body{}");
    write(r, "snippets/s.css", "a{}");
    write(r, "recovery/x.json", "{}");
    write(r, "plugins/demo/.hot", "tmp");
    d
}

fn all() -> CopyCategories {
    CopyCategories {
        settings: true,
        hotkeys: true,
        plugins: true,
        themes: true,
        snippets: true,
    }
}

fn copy(src: &Path, cats: CopyCategories) -> tempfile::TempDir {
    let dst = tempfile::TempDir::new().unwrap();
    let plan = plan_copy(src, &cats, &DEFAULT_LIMITS).expect("plan");
    execute_copy(&plan, dst.path(), &DEFAULT_LIMITS).expect("copy");
    dst
}

fn has(root: &Path, rel: &str) -> bool {
    root.join(".jasper").join(rel).exists()
}

#[test]
fn copies_all_categories_but_never_excluded_state() {
    let src = source();
    let dst = copy(src.path(), all());
    let d = dst.path();
    for rel in [
        "app.json",
        "appearance.json",
        "types.json",
        "core-plugins.json",
        "hotkeys.json",
        "plugins/demo/manifest.json",
        "plugins/demo/main.js",
        "themes/Mono/theme.css",
        "snippets/s.css",
    ] {
        assert!(has(d, rel), "{rel} should be copied");
    }
    // Per-device layout, content state, caches, and code enable-state never.
    for rel in [
        "workspace.json",
        "bookmarks.json",
        "community-plugins.json",
        "snippets.json",
        "recovery",
        "plugins/demo/.hot",
    ] {
        assert!(!has(d, rel), "{rel} must NOT be copied");
    }
    assert_eq!(
        fs::read_to_string(d.join(".jasper/app.json")).unwrap(),
        r#"{"delete_mode":"trash"}"#
    );
}

#[test]
fn copies_only_selected_categories() {
    let src = source();
    let dst = copy(
        src.path(),
        CopyCategories {
            hotkeys: true,
            themes: true,
            ..Default::default()
        },
    );
    let d = dst.path();
    assert!(has(d, "hotkeys.json"));
    assert!(has(d, "themes/Mono/theme.css"));
    assert!(!has(d, "app.json"));
    assert!(!has(d, "plugins"));
    assert!(!has(d, "snippets"));
}

#[test]
fn no_categories_creates_nothing() {
    let src = source();
    let dst = copy(src.path(), CopyCategories::default());
    assert!(!dst.path().join(".jasper").exists());
}

#[cfg(unix)]
#[test]
fn symlinks_are_skipped_not_followed() {
    let src = source();
    let outside = tempfile::TempDir::new().unwrap();
    fs::write(outside.path().join("secret.txt"), "secret").unwrap();
    fs::create_dir(outside.path().join("evil")).unwrap();
    fs::write(outside.path().join("evil/main.js"), "x").unwrap();
    let cfg = src.path().join(".jasper");
    std::os::unix::fs::symlink(
        outside.path().join("secret.txt"),
        cfg.join("themes/leak.css"),
    )
    .unwrap();
    std::os::unix::fs::symlink(outside.path().join("evil"), cfg.join("plugins/evil")).unwrap();
    fs::remove_file(cfg.join("hotkeys.json")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), cfg.join("hotkeys.json"))
        .unwrap();

    let plan = plan_copy(src.path(), &all(), &DEFAULT_LIMITS).unwrap();
    assert!(plan.skipped.iter().any(|s| s.contains("leak.css")));
    let dst = tempfile::TempDir::new().unwrap();
    execute_copy(&plan, dst.path(), &DEFAULT_LIMITS).unwrap();
    let d = dst.path();
    assert!(!has(d, "themes/leak.css"));
    assert!(!has(d, "plugins/evil"));
    assert!(!has(d, "hotkeys.json"));
    assert!(has(d, "themes/Mono/theme.css"));
}

#[cfg(unix)]
#[test]
fn symlinked_jasper_dir_is_refused() {
    let real = source();
    let src = tempfile::TempDir::new().unwrap();
    std::os::unix::fs::symlink(real.path().join(".jasper"), src.path().join(".jasper")).unwrap();
    assert!(plan_copy(src.path(), &all(), &DEFAULT_LIMITS).is_err());
}

#[test]
fn size_and_count_caps_fail_before_copy() {
    let src = source();
    write(src.path(), "themes/Big/theme.css", &"x".repeat(4096));
    let tiny = CopyLimits {
        max_bytes: 1024,
        ..DEFAULT_LIMITS
    };
    assert!(matches!(
        plan_copy(src.path(), &all(), &tiny),
        Err(VaultError::InvalidPath(_))
    ));
    let few = CopyLimits {
        max_files: 2,
        ..DEFAULT_LIMITS
    };
    assert!(plan_copy(src.path(), &all(), &few).is_err());
    // Execution re-enforces the byte budget even if a file grew after planning.
    let plan = plan_copy(src.path(), &all(), &DEFAULT_LIMITS).unwrap();
    let dst = tempfile::TempDir::new().unwrap();
    let report = execute_copy(&plan, dst.path(), &tiny).unwrap();
    assert!(report.bytes <= 1024);
    assert!(!has(dst.path(), "themes/Big/theme.css"));
}

#[test]
fn source_must_be_registered_non_temporary_id() {
    let src = source();
    let canon = src.path().canonicalize().unwrap();
    let mut cfg = GlobalConfig::default();
    let id = upsert_vault_by_path(&mut cfg, &canon.to_string_lossy(), || "idsrc".to_string());
    assert_eq!(resolve_copy_source(&cfg, &id).unwrap(), canon);
    // Unknown id (or a raw path passed as an id) is rejected.
    assert!(matches!(
        resolve_copy_source(&cfg, "nope"),
        Err(VaultError::NotFound)
    ));
    assert!(resolve_copy_source(&cfg, &canon.to_string_lossy()).is_err());
    // Temporary entries are not valid sources.
    cfg.vaults.get_mut(&id).unwrap().temporary = true;
    assert!(resolve_copy_source(&cfg, &id).is_err());
}
