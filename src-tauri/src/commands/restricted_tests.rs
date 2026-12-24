use super::*;
use crate::commands::{self, plugin_pin::PluginPin};
use crate::{config, AppState, VaultIdentity};
use std::fs;
use std::sync::Arc;

fn open(root: PathBuf) -> Session {
    let app = AppState::default();
    let state = Session(app.session("main"));
    let id = config::upsert_vault_by_path(
        &mut state.config.lock().unwrap(),
        root.to_str().unwrap(),
        || "v1".to_string(),
    );
    state.publish_identity(VaultIdentity {
        root,
        id,
        token: "session".into(),
        case_insensitive: false,
    });
    state
}

fn mode(state: &Session, restricted: bool) {
    change_mode(state, "session", restricted, || Ok(())).unwrap();
}

#[test]
fn planted_settings_and_webview_cannot_turn_off_restrictions() {
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    let dir = root.join(".jasper");
    fs::create_dir_all(&dir).unwrap();
    let fake = serde_json::json!({
        "restricted_mode": false, "unrestricted_vaults": ["v1"],
        "approved_plugins": {"v1":["p"]}, "trusted_plugins": {"v1":["p"]},
        "trusted_plugin_hashes":{"v1":{"p":"fake"}},
        "trusted_snippets":{"v1":["style"]}, "trusted_themes":{"v1":{"dark":"fake"}}
    });
    for name in ["app.json", "appearance.json", "jasper.json"] {
        fs::write(dir.join(name), fake.to_string()).unwrap();
    }
    let state = open(root.clone());
    *state.active_vault_config.lock().unwrap() = crate::vault_config::load(&root).unwrap();
    commands::merge_webview_settings(
        &mut state.config.lock().unwrap(),
        serde_json::from_value(fake).unwrap(),
    );
    assert!(get_restricted_mode(state.clone()));
    let cfg = state.config.lock().unwrap();
    assert!(cfg.approved_plugins.is_empty());
    assert!(cfg.trusted_plugin_hashes.is_empty());
    assert!(cfg.trusted_themes.is_empty() && cfg.trusted_snippets.is_empty());
}

#[test]
fn mode_is_local_persistent_and_defaults_closed_for_new_and_temporary_vaults() {
    let vault = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let path = profile.path().join("jasper.json");
    let state = open(vault.path().canonicalize().unwrap());
    assert!(get_restricted_mode(state.clone()));
    change_mode(&state, "session", false, || {
        config::persist_to(&path, &state.config)
    })
    .unwrap();
    let mut back: GlobalConfig = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert!(!back.restricted("v1"));
    let id = config::upsert_vault_by_path(&mut back, "/another", || "v2".into());
    assert!(back.restricted(&id));
    let tmp = config::upsert_temporary_vault(&mut back, "/outside", || "temp".into());
    assert!(back.restricted(&tmp));
    assert!(!vault.path().join(".jasper").exists());
    mode(&state, true);
    assert!(get_restricted_mode(state));
}

#[test]
fn stale_decision_failed_save_and_mismatched_root_do_not_unlock() {
    let vault = tempfile::tempdir().unwrap();
    let state = open(vault.path().canonicalize().unwrap());
    assert!(change_mode(&state, "old", false, || panic!("must not persist")).is_err());
    assert!(change_mode(&state, "session", false, || Err(
        crate::SettingsError::NoConfigDir
    ))
    .is_err());
    assert!(get_restricted_mode(state.clone()));
    mode(&state, false);
    state
        .config
        .lock()
        .unwrap()
        .vaults
        .get_mut("v1")
        .unwrap()
        .path
        .push_str("-other");
    assert!(get_restricted_mode(state));
}

#[test]
fn a_legacy_silent_pin_cannot_authorize_an_unrestricted_plugin() {
    let old: GlobalConfig = serde_json::from_value(serde_json::json!({
        "unrestricted_vaults":["v1"],
        "trusted_plugins":{"v1":["p"]}, "trusted_plugin_hashes":{"v1":{"p":"hash"}}
    }))
    .unwrap();
    assert!(PluginPin::stored(&old, "v1", "p").is_none());
}

#[test]
fn restricted_mode_overrides_matching_pins_enabled_files_and_plugin_capabilities() {
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    let dir = root.join(".jasper/plugins/sample");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("manifest.json"),
        r#"{"id":"sample","name":"Sample","version":"1.0","jasper":{"runtime":"worker"}}"#,
    )
    .unwrap();
    fs::write(dir.join("main.js"), "// fixture").unwrap();
    crate::plugins::save_community_plugins(&root, &["sample".into()]).unwrap();
    let state = open(root.clone());
    let id = || "sample".to_owned();
    let pin = PluginPin::live(&root, "sample").unwrap();
    mode(&state, false);
    tauri::async_runtime::block_on(async {
        assert!(commands::read_trusted_plugin_main(state.clone(), id())
            .await
            .is_err());
        pin.store(&mut state.config.lock().unwrap(), "v1", "sample");
        assert!(commands::read_trusted_plugin_main(state.clone(), id())
            .await
            .is_ok());
        assert_eq!(
            commands::get_community_plugins(state.clone())
                .await
                .unwrap(),
            [id()]
        );
        let worker = commands::plugin_mint_worker_token(state.clone(), id())
            .await
            .unwrap();
        let exec = state.plugin_exec();
        mode(&state, true);
        assert!(!Arc::ptr_eq(&exec, &state.plugin_exec()));
        assert!(state.plugin_tokens().get(&worker).is_none());
        assert!(commands::plugin_worker::resolve_worker_token(&state, None).is_err());
        assert!(commands::get_community_plugins(state.clone())
            .await
            .unwrap()
            .is_empty());
        assert!(commands::list_plugins(state.clone())
            .await
            .unwrap()
            .is_empty());
        assert!(!commands::is_plugin_trusted(state.clone(), "v1".into(), id()).await);
        assert!(commands::read_trusted_plugin_main(state.clone(), id())
            .await
            .is_err());
        assert!(commands::plugin_mint_worker_token(state.clone(), id())
            .await
            .is_err());
        assert!(commands::set_community_plugins(state.clone(), vec![id()])
            .await
            .is_err());
        // The shared folder is unchanged. Reopening it cannot lift this device's gate.
        assert_eq!(crate::plugins::load_community_plugins(&root), [id()]);
        mode(&state, false);
        assert!(commands::read_trusted_plugin_main(state.clone(), id())
            .await
            .is_ok());
        PluginPin::forget(&mut state.config.lock().unwrap(), "v1", "sample");
        assert!(commands::read_trusted_plugin_main(state, id())
            .await
            .is_err());
    });
}

#[test]
fn restricted_mode_suspends_even_previously_approved_css() {
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    let snippets = crate::snippets::snippets_dir(&root);
    let theme = crate::themes::themes_dir(&root).join("paper");
    fs::create_dir_all(&snippets).unwrap();
    fs::create_dir_all(&theme).unwrap();
    let css = "body { color: navy }";
    fs::write(theme.join("theme.css"), css).unwrap();
    fs::write(snippets.join("sample.css"), css).unwrap();
    crate::snippets::save_enabled(&root, &["sample".into()]).unwrap();
    let state = open(root);
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.trusted_snippets
            .entry("v1".into())
            .or_default()
            .insert("sample".into());
        cfg.trusted_themes
            .entry("v1".into())
            .or_default()
            .insert("paper".into(), commands::sha256_hex(css.as_bytes()));
    }
    tauri::async_runtime::block_on(async {
        let theme_path = || theme.to_string_lossy().into_owned();
        mode(&state, false);
        assert_eq!(
            commands::read_css_snippet(state.clone(), "sample".into())
                .await
                .unwrap(),
            css
        );
        assert_eq!(
            commands::read_theme_css(state.clone(), theme_path())
                .await
                .unwrap(),
            css
        );
        mode(&state, true);
        assert!(commands::list_css_snippets(state.clone())
            .await
            .unwrap()
            .is_empty());
        assert!(commands::read_css_snippet(state.clone(), "sample".into())
            .await
            .is_err());
        assert!(commands::read_theme_css(state, theme_path()).await.is_err());
    });
}

#[test]
fn replacement_folder_cannot_reuse_a_registry_ids_approvals() {
    let vault = tempfile::tempdir().unwrap();
    let state = open(vault.path().canonicalize().unwrap());
    mode(&state, false);
    let mut cfg = state.config.lock().unwrap();
    cfg.unrestricted_vaults.insert("other".into());
    let old = PluginPin {
        main_hash: "hash".into(),
        permissions: None,
    };
    old.clone().store(&mut cfg, "v1", "sample");
    old.store(&mut cfg, "other", "sample");
    cfg.reset_vault_approvals("v1");
    assert!(cfg.restricted("v1"));
    cfg.unrestricted_vaults.insert("v1".into());
    assert!(PluginPin::stored(&cfg, "v1", "sample").is_none());
    assert!(PluginPin::stored(&cfg, "other", "sample").is_some());
}
