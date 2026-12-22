use crate::session::{OwnerSession, Session};
use tauri::AppHandle;

use super::helpers::{flush_hotkeys, flush_types_config, flush_vault_config, flush_workspace};
use crate::{hotkeys, sync_cli_daemon, workspace, Settings, SettingsError, VaultError};

/// Return the current in-memory global config.
#[tauri::command]
pub fn get_settings(state: Session) -> Result<Settings, SettingsError> {
    Ok(state.config.lock().unwrap().clone())
}

/// Persist global flags.
#[tauri::command]
pub fn set_settings(
    app: AppHandle,
    settings: Settings,
    state: Session,
) -> Result<(), SettingsError> {
    let (cli, cfg_snapshot) = {
        let mut cfg = state.config.lock().unwrap();
        merge_webview_settings(&mut cfg, settings);
        (cfg.cli, cfg.clone())
    };
    // #41: Persist first, then sync the daemon. If the save fails, the
    // running daemon state doesn't diverge from on-disk config. The config lock
    // is already dropped so sync_cli_daemon's bounded thread-join doesn't
    // block other commands.
    crate::config::persist(&app, &state.config)?;
    broadcast_settings(&app, &cfg_snapshot);
    sync_cli_daemon(&app, cli);
    Ok(())
}

/// Event every window listens on to adopt the saved global settings.
pub(crate) const EVENT_SETTINGS_CHANGED: &str = "app://settings-changed";

/// Tell every window the persisted global settings. `set_settings` overwrites
/// every webview-writable field from the sender's copy, so a window holding a
/// stale `state.settings` would otherwise undo another window's change on its
/// next save. Same payload shape as `get_settings`. Only called after a
/// successful save, so windows never adopt a value that isn't on disk.
fn broadcast_settings(app: &AppHandle, cfg: &Settings) {
    use tauri::Emitter;
    if let Err(e) = app.emit(EVENT_SETTINGS_CHANGED, cfg) {
        eprintln!("[settings] settings-changed emit error: {e:?}");
    }
}

/// Copy the webview-writable global fields from `incoming` into `cfg`, then
/// sanitize. Everything else (registry, trust stores, recovery, sync) has its
/// own command and is never taken from the webview payload.
pub(crate) fn merge_webview_settings(cfg: &mut Settings, incoming: Settings) {
    cfg.insider = incoming.insider;
    cfg.update_disabled = incoming.update_disabled;
    cfg.disable_gpu = incoming.disable_gpu;
    cfg.frame = incoming.frame;
    cfg.cli = incoming.cli;
    // `vault_path` is deliberately NOT copied: the webview never writes it,
    // and it feeds `reconcile_legacy_vault_path`, which auto-registers that
    // directory as a vault on next launch. The vault root must only come
    // from an explicit user action (lib.rs threat model).
    cfg.locale = incoming.locale;
    cfg.theme = incoming.theme;
    cfg.css_theme = incoming.css_theme;
    cfg.date_format = incoming.date_format;
    cfg.first_day_of_week = incoming.first_day_of_week;
    cfg.time_24h = incoming.time_24h;
    crate::config::datetime::sanitize(cfg);
}

/// Toggle just the CLI flag.
#[tauri::command]
pub fn set_cli_enabled(enabled: bool, state: Session, app: AppHandle) -> Result<(), SettingsError> {
    let snapshot = {
        let mut cfg = state.config.lock().unwrap();
        cfg.cli = enabled;
        cfg.clone()
    };
    crate::config::persist(&app, &state.config)?;
    broadcast_settings(&app, &snapshot);
    sync_cli_daemon(&app, enabled);
    Ok(())
}

/// Return the URL prefix the frontend prepends to vault-relative media paths.
#[tauri::command]
pub fn get_resource_prefix(state: Session) -> Result<String, VaultError> {
    let token = state.session_token().ok_or(VaultError::NoVault)?;
    Ok(crate::protocol::resource_prefix(&token))
}

/// Return the active vault's merged config.
#[tauri::command]
pub fn get_vault_config(
    state: Session,
) -> Result<serde_json::Map<String, serde_json::Value>, VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    Ok(state.active_vault_config.lock().unwrap().clone())
}

/// Update one key in the active vault config in memory only.
#[tauri::command]
pub fn set_vault_config(
    key: String,
    value: serde_json::Value,
    state: Session,
) -> Result<(), VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    crate::vault_config::check_entry_size(&key, &value).map_err(VaultError::InvalidPath)?;
    let mut cfg = state.active_vault_config.lock().unwrap();
    cfg.insert(key.clone(), value);
    // Same validator `load` runs, so an out-of-range value never reaches
    // split_save or other windows via get_vault_config.
    crate::vault_config::validate_config(&mut cfg);
    // Record the post-validation value as unsaved so a watcher reload inside
    // the frontend's save debounce can't drop it. Lock order: active, pending.
    if let Some(v) = cfg.get(&key) {
        state
            .pending_vault_config
            .lock()
            .unwrap()
            .insert(key, v.clone());
    }
    Ok(())
}

/// Flush the active vault config to disk.
#[tauri::command]
pub async fn save_vault_config(state: Session) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || flush_vault_config(&state)).await
}

/// Return the factory-default hotkey map (no vault required). The frontend
/// fetches this at startup as the single source of truth for defaults, so the
/// JS side no longer hand-maintains a parallel `DEFAULT_HOTKEYS` table that
/// could silently drift from `hotkeys::default_hotkeys()`.
#[tauri::command]
pub fn get_default_hotkeys() -> serde_json::Value {
    hotkeys::to_value(&hotkeys::default_hotkeys())
}

/// Return the active vault's merged hotkey map.
#[tauri::command]
pub fn get_hotkeys(state: Session) -> Result<serde_json::Value, VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    Ok(hotkeys::to_value(&state.active_hotkeys.lock().unwrap()))
}

/// Replace the active in-memory hotkey map.
#[tauri::command]
pub fn set_hotkeys(
    map: serde_json::Map<String, serde_json::Value>,
    state: Session,
) -> Result<(), VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    *state.active_hotkeys.lock().unwrap() = hotkeys::from_value(&map);
    Ok(())
}

/// Flush the active hotkey map.
#[tauri::command]
pub async fn save_hotkeys(state: Session) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || flush_hotkeys(&state)).await
}

/// Return the active vault's workspace split-tree.
#[tauri::command]
pub fn get_workspace(state: Session) -> Result<serde_json::Value, VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    Ok(workspace::to_value(&state.active_workspace.lock().unwrap()))
}

/// Replace the active in-memory workspace tree.
#[tauri::command]
pub fn set_workspace(tree: serde_json::Value, state: OwnerSession) -> Result<(), VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    *state.active_workspace.lock().unwrap() = workspace::from_value(tree);
    Ok(())
}

/// Flush the active workspace tree.
#[tauri::command]
pub async fn save_workspace(state: OwnerSession, app: tauri::AppHandle) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        flush_workspace(&state)?;
        // Keep the per-device startup snapshot's layout current (best-effort).
        super::startup::refresh_workspace(&app, &state);
        Ok(())
    })
    .await
}

/// Return the active vault's frontmatter property->widget-type registry
/// (`.jasper/types.json`, EH-0006/EH-0015), loaded into memory at vault-open.
#[tauri::command]
pub fn load_types_config(
    state: Session,
) -> Result<serde_json::Map<String, serde_json::Value>, VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    Ok(state.active_types_config.lock().unwrap().clone())
}

/// Replace the active in-memory types registry.
#[tauri::command]
pub fn set_types_config(
    map: serde_json::Map<String, serde_json::Value>,
    state: Session,
) -> Result<(), VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    *state.active_types_config.lock().unwrap() = map;
    Ok(())
}

/// Flush the active types registry to disk.
#[tauri::command]
pub async fn save_types_config(state: Session) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || flush_types_config(&state)).await
}

// ── Sync session persistence (TODO.md §15, feature-gated) ────────────

/// Persist (or clear) the sync account session in global config and flush
/// to disk. `session` is `null` to sign out.
#[cfg(feature = "sync")]
#[tauri::command]
pub fn save_sync_session(
    app: AppHandle,
    session: Option<crate::sync::rest::AccountSession>,
    state: Session,
) -> Result<(), SettingsError> {
    store_sync_session(&state.config, session);
    crate::config::persist(&app, &state.config)
}

/// Write the session into the LIVE in-memory config and return a snapshot to
/// save. Storing into a clone (the old behavior) left memory without the
/// session: `get_sync_session` reported signed-out, and the next `set_settings`
/// saved the stale in-memory config over it, silently signing the user out.
#[cfg(feature = "sync")]
fn store_sync_session(
    config: &std::sync::Mutex<Settings>,
    session: Option<crate::sync::rest::AccountSession>,
) -> Settings {
    let mut cfg = config.lock().unwrap();
    crate::sync::transport::SyncSessionStore::store(&mut cfg, session);
    cfg.clone()
}

/// Return the currently-stored sync account session, if any.
#[cfg(feature = "sync")]
#[tauri::command]
pub fn get_sync_session(
    state: Session,
) -> Result<Option<crate::sync::rest::AccountSession>, SettingsError> {
    let cfg = state.config.lock().unwrap();
    Ok(crate::sync::transport::SyncSessionStore::load(&cfg))
}

// ── Obsidian `.obsidian/` import (user-initiated, read-only source) ──────

/// Whether the open vault contains an `.obsidian/` folder (passive check).
#[tauri::command]
pub async fn detect_obsidian_vault(state: Session) -> Result<bool, VaultError> {
    crate::commands::helpers::blocking(move || {
        super::helpers::with_root(&state, |root| Ok(crate::obsidian_import::detect(root)))
    })
    .await
}

/// Preview what importing `.obsidian/` would change, without applying anything.
#[tauri::command]
pub async fn preview_obsidian_import(
    state: Session,
) -> Result<crate::obsidian_import::ImportReport, VaultError> {
    crate::commands::helpers::blocking(move || {
        super::helpers::with_root(&state, |root| {
            Ok(crate::obsidian_import::build_report(root))
        })
    })
    .await
}

/// Apply the `.obsidian/` import into the active vault's `.jasper/` config
/// (config keys, hotkeys, property types, core-plugin toggles) and persist.
/// `.obsidian/` is never modified. Community plugins/themes are never enabled.
#[tauri::command]
pub async fn import_obsidian_config(
    state: Session,
) -> Result<crate::obsidian_import::ImportReport, VaultError> {
    crate::commands::helpers::blocking(move || {
        let root = state.vault_root().ok_or(VaultError::NoVault)?;
        let report = crate::obsidian_import::build_report(&root);
        {
            let mut cfg = state.active_vault_config.lock().unwrap();
            for (k, v) in &report.config {
                cfg.insert(k.clone(), v.clone());
            }
        }
        {
            let mut hk = state.active_hotkeys.lock().unwrap();
            for (k, v) in &report.hotkeys {
                hk.insert(k.clone(), v.clone());
            }
        }
        if !report.types.is_empty() {
            let mut t = state.active_types_config.lock().unwrap();
            for (k, v) in &report.types {
                t.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        if !report.core_plugins.is_empty() {
            crate::plugins::update_core_plugins(&root, &state.core_plugins_lock, |states| {
                states.extend(report.core_plugins.clone())
            })
            .map_err(|e| VaultError::Io(e.to_string()))?;
        }
        flush_vault_config(&state)?;
        flush_hotkeys(&state)?;
        flush_types_config(&state)?;
        Ok(report)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "sync")]
    #[test]
    fn sync_session_survives_a_later_settings_save() {
        let config = std::sync::Mutex::new(Settings::default());
        let session = crate::sync::rest::AccountSession {
            token: "tok-1".into(),
            email: String::new(),
            name: String::new(),
        };
        let saved = store_sync_session(&config, Some(session));
        assert_eq!(
            saved.sync_account.as_ref().map(|s| s.token.as_str()),
            Some("tok-1")
        );
        // A later set_settings merges the webview payload into the live config
        // and saves that; the session must still be in it.
        let webview_copy = Settings::default();
        merge_webview_settings(&mut config.lock().unwrap(), webview_copy);
        let live = config.lock().unwrap();
        assert_eq!(
            live.sync_account.as_ref().map(|s| s.token.as_str()),
            Some("tok-1")
        );
    }

    #[test]
    fn merge_ignores_webview_vault_path() {
        let mut cfg = Settings {
            vault_path: "/real/vault".to_owned(),
            ..Settings::default()
        };
        let incoming = Settings {
            vault_path: "/attacker/dir".to_owned(),
            theme: "dark".to_owned(),
            ..Settings::default()
        };
        merge_webview_settings(&mut cfg, incoming);
        assert_eq!(cfg.vault_path, "/real/vault");
        assert_eq!(cfg.theme, "dark");
    }

    #[test]
    fn merge_sanitizes_bad_presentation_values() {
        let mut cfg = Settings::default();
        let incoming = Settings {
            theme: "purple".to_owned(),
            css_theme: "  ".to_owned(),
            locale: String::new(),
            ..Settings::default()
        };
        merge_webview_settings(&mut cfg, incoming);
        assert_eq!(cfg.theme, "system");
        assert_eq!(cfg.css_theme, "jasper");
        assert_eq!(cfg.locale, "auto");
    }
}
