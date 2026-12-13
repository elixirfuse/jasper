use super::manifest::*;
use super::state::*;
use crate::config::VAULT_CONFIG_DIR;
use std::path::Path;

fn write_manifest(dir: &Path, json: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(MANIFEST_FILE), json).unwrap();
}

const VALID_JSON: &str = r#"{
    "id": "sample-plugin",
    "name": "Sample Plugin",
    "version": "1.0.0",
    "author": "Jane Dev",
    "description": "Does a thing.",
    "minAppVersion": "0.1.0",
    "isDesktopOnly": true
}"#;

#[test]
fn scan_missing_plugins_dir_yields_empty() {
    let vault = tempfile::tempdir().unwrap();
    let found = scan_plugins(vault.path());
    assert!(found.is_empty());
}

#[test]
fn scan_finds_well_formed_manifest() {
    let vault = tempfile::tempdir().unwrap();
    let plugin_dir = plugins_dir(vault.path()).join("sample-plugin");
    write_manifest(&plugin_dir, VALID_JSON);

    let found = scan_plugins(vault.path());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].manifest.id, "sample-plugin");
    assert_eq!(found[0].manifest.name, "Sample Plugin");
    assert!(found[0].manifest.is_desktop_only);
    assert_eq!(found[0].dir, plugin_dir);
}

#[test]
fn scan_skips_malformed_manifest_without_erroring() {
    let vault = tempfile::tempdir().unwrap();
    // Missing required "name" field.
    write_manifest(
        &plugins_dir(vault.path()).join("broken"),
        r#"{"id":"broken","version":"1.0.0","minAppVersion":"0.1.0"}"#,
    );
    // A well-formed sibling should still be picked up.
    write_manifest(&plugins_dir(vault.path()).join("sample-plugin"), VALID_JSON);

    let found = scan_plugins(vault.path());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].manifest.id, "sample-plugin");
}

#[test]
fn scan_skips_empty_required_field() {
    let vault = tempfile::tempdir().unwrap();
    write_manifest(
        &plugins_dir(vault.path()).join("blank"),
        r#"{"id":"","name":"Blank","version":"1.0.0","author":"A","description":"D","minAppVersion":"0.1.0"}"#,
    );

    let found = scan_plugins(vault.path());
    assert!(found.is_empty());
}

#[test]
fn scan_skips_non_json_manifest() {
    let vault = tempfile::tempdir().unwrap();
    write_manifest(
        &plugins_dir(vault.path()).join("not-json"),
        "not json at all",
    );

    let found = scan_plugins(vault.path());
    assert!(found.is_empty());
}

#[test]
fn load_manifest_rejects_oversized_file() {
    let vault = tempfile::tempdir().unwrap();
    let dir = plugins_dir(vault.path()).join("huge");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(MANIFEST_FILE);
    let oversized = "x".repeat((MAX_MANIFEST_SIZE + 1) as usize);
    std::fs::write(&path, oversized).unwrap();

    let err = load_manifest(&path).unwrap_err();
    assert!(matches!(err, PluginManifestError::TooLarge(_)));
}

#[test]
fn is_desktop_only_defaults_to_false_when_absent() {
    let vault = tempfile::tempdir().unwrap();
    write_manifest(
        &plugins_dir(vault.path()).join("p"),
        r#"{"id":"p","name":"P","version":"1.0.0","author":"A","description":"D","minAppVersion":"0.1.0"}"#,
    );

    let found = scan_plugins(vault.path());
    assert_eq!(found.len(), 1);
    assert!(!found[0].manifest.is_desktop_only);
}

#[test]
fn manifest_dir_defaults_empty_from_disk_and_round_trips() {
    // The on-disk `manifest.json` never carries a `dir` key — it is
    // populated only by `list_plugins` from `DiscoveredPlugin.dir`.
    // Parsing an on-disk manifest must still succeed with `dir == ""`,
    // and a populated `dir` must round-trip through serde.
    let vault = tempfile::tempdir().unwrap();
    write_manifest(&plugins_dir(vault.path()).join("sample-plugin"), VALID_JSON);

    let found = scan_plugins(vault.path());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].manifest.dir, "");

    // Populate dir (as list_plugins does) and round-trip.
    let mut m = found[0].manifest.clone();
    m.dir = found[0].dir.to_string_lossy().into_owned();
    let json = serde_json::to_string(&m).unwrap();
    let back: PluginManifest = serde_json::from_str(&json).unwrap();
    assert_eq!(back, m);
}

#[test]
fn community_plugins_missing_file_reads_empty() {
    let vault = tempfile::tempdir().unwrap();
    assert!(load_community_plugins(vault.path()).is_empty());
}

#[test]
fn enable_state_over_size_cap_reads_empty() {
    // An oversized (hostile/synced) enable-state file must read as empty,
    // not OOM the process. Mirrors load_manifest's size guard.
    let vault = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(vault.path().join(VAULT_CONFIG_DIR)).unwrap();
    let oversized = "x".repeat((MAX_ENABLE_STATE_SIZE + 1) as usize);
    std::fs::write(community_plugins_path(vault.path()), &oversized).unwrap();
    std::fs::write(core_plugins_path(vault.path()), &oversized).unwrap();

    assert!(load_community_plugins(vault.path()).is_empty());
    // core still gets defaults injected, but the oversized file contributes
    // nothing (no non-default entries leaked through).
    let core = load_core_plugins(vault.path());
    assert_eq!(core.len(), CORE_PLUGIN_DEFAULTS.len());
}

#[test]
fn scan_stops_at_plugin_cap() {
    let vault = tempfile::tempdir().unwrap();
    for i in 0..(MAX_SCANNED_PLUGINS + 10) {
        let mut m = VALID_JSON.replace("sample-plugin", &format!("plugin-{i:04}"));
        m = m.replace("Sample Plugin", &format!("Plugin {i}"));
        write_manifest(
            &plugins_dir(vault.path()).join(format!("plugin-{i:04}")),
            &m,
        );
    }
    let found = scan_plugins(vault.path());
    assert_eq!(found.len(), MAX_SCANNED_PLUGINS);
}

#[test]
fn community_plugins_round_trip() {
    let vault = tempfile::tempdir().unwrap();
    let ids = vec!["dataview".to_owned(), "templater".to_owned()];
    save_community_plugins(vault.path(), &ids).unwrap();

    let reloaded = load_community_plugins(vault.path());
    assert_eq!(reloaded, ids);
}

#[test]
fn core_plugins_missing_file_injects_all_defaults() {
    let vault = tempfile::tempdir().unwrap();
    let states = load_core_plugins(vault.path());
    for (id, default_on) in CORE_PLUGIN_DEFAULTS {
        assert_eq!(
            states.get(*id),
            Some(default_on),
            "missing default for {id}"
        );
    }
}

#[test]
fn core_plugins_round_trip_injects_defaults_for_missing_keys() {
    let vault = tempfile::tempdir().unwrap();
    // Write a file that only overrides one known id and carries one
    // unknown (forward-compat) id; every other CORE_PLUGIN_DEFAULTS id is
    // absent from the file entirely.
    std::fs::create_dir_all(vault.path().join(".jasper")).unwrap();
    std::fs::write(
        core_plugins_path(vault.path()),
        r#"{"search": false, "future-plugin": true}"#,
    )
    .unwrap();

    let loaded = load_core_plugins(vault.path());
    // Explicit override respected.
    assert_eq!(loaded.get("search"), Some(&false));
    // Unknown forward-compat key passed through.
    assert_eq!(loaded.get("future-plugin"), Some(&true));
    // Every other known id got its shipped default injected.
    for (id, default_on) in CORE_PLUGIN_DEFAULTS {
        if *id == "search" {
            continue;
        }
        assert_eq!(
            loaded.get(*id),
            Some(default_on),
            "missing default for {id}"
        );
    }

    // Write the defaulted map back, then read again: round-trip stable.
    save_core_plugins(vault.path(), &loaded).unwrap();
    let reread = load_core_plugins(vault.path());
    assert_eq!(reread, loaded);
    assert_eq!(reread.get("future-plugin"), Some(&true));
}

#[test]
fn scan_skips_folder_whose_name_differs_from_manifest_id() {
    // Trust is pinned per id against `.jasper/plugins/<id>/main.js`; a planted
    // `evil/` folder claiming an already-trusted id must not be listed, or the
    // loader could evaluate its main.js under that id's consent.
    let vault = tempfile::tempdir().unwrap();
    write_manifest(&plugins_dir(vault.path()).join("sample-plugin"), VALID_JSON);
    write_manifest(&plugins_dir(vault.path()).join("aaa-evil"), VALID_JSON);
    write_manifest(&plugins_dir(vault.path()).join("zzz-evil"), VALID_JSON);

    let found = scan_plugins(vault.path());
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].dir,
        plugins_dir(vault.path()).join("sample-plugin")
    );
}

#[test]
#[cfg(unix)] // needs no privilege to create a symlink; a Windows junction needs mklink
fn scan_skips_symlinked_plugin_folder() {
    // A plugin folder must be a real directory inside the vault. `Path::is_dir`
    // follows links, so a symlink in a synced vault pointing outside it used to
    // be scanned; the directory entry's own file type does not.
    let vault = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write_manifest(&outside.path().join("sample-plugin"), VALID_JSON);

    let link = plugins_dir(vault.path()).join("sample-plugin");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(outside.path().join("sample-plugin"), &link).unwrap();

    let found = scan_plugins(vault.path());
    assert!(
        found.is_empty(),
        "a symlinked plugin folder must not be scanned, got {found:?}"
    );
}

#[test]
fn scan_accepts_minimal_obsidian_manifest() {
    // Obsidian requires only id + name; optional fields default to "".
    let vault = tempfile::tempdir().unwrap();
    write_manifest(
        &plugins_dir(vault.path()).join("mini"),
        r#"{"id":"mini","name":"Mini"}"#,
    );
    let found = scan_plugins(vault.path());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].manifest.version, "");
    assert_eq!(found[0].manifest.min_app_version, "");
}

/// The Obsidian import merges core-plugin toggles while the settings panel
/// can write the file from another thread. The first update is held open
/// while the second runs: both changes must be in the file afterwards.
#[test]
fn overlapping_core_plugin_updates_both_survive() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let lock = std::sync::Mutex::new(());
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        s.spawn(|| {
            update_core_plugins(root, &lock, |states| {
                states.insert("from-import".into(), true);
                entered_tx.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(100));
            })
            .unwrap();
        });
        entered_rx.recv().unwrap();
        update_core_plugins(root, &lock, |states| {
            states.insert("from-settings".into(), true);
        })
        .unwrap();
    });
    let states = load_core_plugins(root);
    assert_eq!(states.get("from-import"), Some(&true));
    assert_eq!(states.get("from-settings"), Some(&true));
}
