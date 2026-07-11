// Integration coverage for the community theme system (theme system Phase C).
//
// Exercises the public `jasper::themes` API across the crate boundary (unit
// tests live inside the module; this confirms the surface is actually `pub`
// and behaves end-to-end on a real temp vault). The Tauri command layer
// (`list_themes`/`read_theme_css`) needs an `AppState`/`AppHandle` and is
// covered by unit tests in `commands::themes`; here we cover the pure core.

mod common;

use jasper_lib::themes::{contains_remote_reference, scan_themes, themes_dir};

fn write_theme(root: &std::path::Path, folder: &str, manifest: &str, css: &str) {
    let dir = themes_dir(root).join(folder);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manifest.json"), manifest).unwrap();
    std::fs::write(dir.join("theme.css"), css).unwrap();
}

fn manifest(name: &str) -> String {
    format!(r#"{{"name":"{name}","version":"1.0.0","minAppVersion":"0.1.0","author":"Jane"}}"#)
}

#[test]
fn scan_returns_only_valid_themes_sorted() {
    let (_guard, root) = common::build_vault();
    write_theme(&root, "zeta", &manifest("zeta"), "body{}");
    write_theme(&root, "alpha", &manifest("alpha"), "body{}");
    // Invalid: manifest name does not match folder → skipped.
    write_theme(&root, "beta", &manifest("mismatch"), "body{}");
    // Invalid: not JSON → skipped.
    write_theme(&root, "gamma", "nope", "body{}");

    let found = scan_themes(&root);
    let names: Vec<_> = found.iter().map(|t| t.manifest.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["alpha", "zeta"],
        "only valid themes, sorted by name"
    );
    // dir is the absolute install folder under .jasper/themes/.
    assert!(found[0].dir.ends_with("alpha"));
}

#[test]
fn missing_themes_dir_is_empty_not_error() {
    let (_guard, root) = common::build_vault();
    assert!(scan_themes(&root).is_empty());
}

#[test]
fn remote_reference_guard_matches_policy() {
    // Off-origin references rejected; local/data/relative allowed.
    assert!(contains_remote_reference("@import url(https://x/y.css);"));
    assert!(contains_remote_reference(
        "body{background:url(//cdn/x.png)}"
    ));
    assert!(!contains_remote_reference(
        "body{background:url(local.png);color:var(--text-normal)}"
    ));
}
