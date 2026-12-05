use tauri::{AppHandle, State};

use super::helpers::{flush_hotkeys, flush_types_config, flush_vault_config, flush_workspace};
use crate::{
    hotkeys, save_global, sync_cli_daemon, workspace, AppState, Settings, SettingsError,
    VaultError, VAULT_SCHEME,
};

/// Return the current in-memory global config.
#[tauri::command]
pub fn get_settings(state: State<AppState>) -> Result<Settings, SettingsError> {
    Ok(state.config.lock().unwrap().clone())
}

/// Persist global flags.
#[tauri::command]
pub fn set_settings(
    app: AppHandle,
    settings: Settings,
    state: State<AppState>,
) -> Result<(), SettingsError> {
    let (cli, cfg_snapshot) = {
        let mut cfg = state.config.lock().unwrap();
        cfg.insider = settings.insider;
        cfg.update_disabled = settings.update_disabled;
        cfg.disable_gpu = settings.disable_gpu;
        cfg.frame = settings.frame;
        cfg.cli = settings.cli;
        cfg.vault_path = settings.vault_path;
        cfg.locale = settings.locale;
        cfg.theme = settings.theme;
        cfg.css_theme = settings.css_theme;
        cfg.date_format = settings.date_format;
        cfg.first_day_of_week = settings.first_day_of_week;
        cfg.time_24h = settings.time_24h;
        crate::config::datetime::sanitize(&mut cfg);
        (cfg.cli, cfg.clone())
    };
    // #41: Persist first, then sync the daemon. If save_global fails, the
    // running daemon state doesn't diverge from on-disk config. The config lock
    // is already dropped so sync_cli_daemon's bounded thread-join doesn't
    // block other commands.
    save_global(&app, &cfg_snapshot)?;
    sync_cli_daemon(&app, cli);
    Ok(())
}

/// Toggle just the CLI flag.
#[tauri::command]
pub fn set_cli_enabled(
    enabled: bool,
    state: State<AppState>,
    app: AppHandle,
) -> Result<(), SettingsError> {
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.cli = enabled;
        save_global(&app, &cfg)?;
    }
    sync_cli_daemon(&app, enabled);
    Ok(())
}

/// Return the URL prefix the frontend prepends to vault-relative media paths.
#[tauri::command]
pub fn get_resource_prefix(state: State<AppState>) -> Result<String, VaultError> {
    let token = state.session_token().ok_or(VaultError::NoVault)?;
    Ok(format!("{VAULT_SCHEME}://{token}/"))
}

/// Return the active vault's merged config.
#[tauri::command]
pub fn get_vault_config(
    state: State<AppState>,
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
    state: State<AppState>,
) -> Result<(), VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    state.active_vault_config.lock().unwrap().insert(key, value);
    Ok(())
}

/// Flush the active vault config to disk.
#[tauri::command]
pub fn save_vault_config(state: State<AppState>) -> Result<(), VaultError> {
    flush_vault_config(&state)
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
pub fn get_hotkeys(state: State<AppState>) -> Result<serde_json::Value, VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    Ok(hotkeys::to_value(&state.active_hotkeys.lock().unwrap()))
}

/// Replace the active in-memory hotkey map.
#[tauri::command]
pub fn set_hotkeys(
    map: serde_json::Map<String, serde_json::Value>,
    state: State<AppState>,
) -> Result<(), VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    *state.active_hotkeys.lock().unwrap() = hotkeys::from_value(&map);
    Ok(())
}

/// Flush the active hotkey map.
#[tauri::command]
pub fn save_hotkeys(state: State<AppState>) -> Result<(), VaultError> {
    flush_hotkeys(&state)
}

/// Return the active vault's workspace split-tree.
#[tauri::command]
pub fn get_workspace(state: State<AppState>) -> Result<serde_json::Value, VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    Ok(workspace::to_value(&state.active_workspace.lock().unwrap()))
}

/// Replace the active in-memory workspace tree.
#[tauri::command]
pub fn set_workspace(tree: serde_json::Value, state: State<AppState>) -> Result<(), VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    *state.active_workspace.lock().unwrap() = workspace::from_value(tree);
    Ok(())
}

/// Flush the active workspace tree.
#[tauri::command]
pub fn save_workspace(state: State<AppState>, app: tauri::AppHandle) -> Result<(), VaultError> {
    flush_workspace(&state)?;
    // Keep the per-device startup snapshot's layout current (best-effort).
    super::startup::refresh_workspace(&app, &state);
    Ok(())
}

/// Return the active vault's frontmatter property->widget-type registry
/// (`.jasper/types.json`, EH-0006/EH-0015), loaded into memory at vault-open.
#[tauri::command]
pub fn load_types_config(
    state: State<AppState>,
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
    state: State<AppState>,
) -> Result<(), VaultError> {
    if state.vault_root().is_none() {
        return Err(VaultError::NoVault);
    }
    *state.active_types_config.lock().unwrap() = map;
    Ok(())
}

/// Flush the active types registry to disk.
#[tauri::command]
pub fn save_types_config(state: State<AppState>) -> Result<(), VaultError> {
    flush_types_config(&state)
}

// ── Sync session persistence (TODO.md §15, feature-gated) ────────────

/// Persist (or clear) the sync account session in global config and flush
/// to disk. `session` is `null` to sign out.
#[cfg(feature = "sync")]
#[tauri::command]
pub fn save_sync_session(
    app: AppHandle,
    session: Option<crate::sync::rest::AccountSession>,
    state: State<AppState>,
) -> Result<(), SettingsError> {
    let mut cfg = state.config.lock().unwrap().clone();
    crate::sync::transport::SyncSessionStore::store(&mut cfg, session);
    crate::config::save_global(&app, &cfg)
}

/// Return the currently-stored sync account session, if any.
#[cfg(feature = "sync")]
#[tauri::command]
pub fn get_sync_session(
    state: State<AppState>,
) -> Result<Option<crate::sync::rest::AccountSession>, SettingsError> {
    let cfg = state.config.lock().unwrap();
    Ok(crate::sync::transport::SyncSessionStore::load(&cfg))
}

// ── Obsidian `.obsidian/` import (user-initiated, read-only source) ──────

/// Whether the open vault contains an `.obsidian/` folder (passive check).
#[tauri::command]
pub fn detect_obsidian_vault(state: State<AppState>) -> Result<bool, VaultError> {
    super::helpers::with_root(&state, |root| Ok(crate::obsidian_import::detect(root)))
}

/// Preview what importing `.obsidian/` would change, without applying anything.
#[tauri::command]
pub fn preview_obsidian_import(
    state: State<AppState>,
) -> Result<crate::obsidian_import::ImportReport, VaultError> {
    super::helpers::with_root(&state, |root| {
        Ok(crate::obsidian_import::build_report(root))
    })
}

/// Apply the `.obsidian/` import into the active vault's `.jasper/` config
/// (config keys, hotkeys, property types, core-plugin toggles) and persist.
/// `.obsidian/` is never modified. Community plugins/themes are never enabled.
#[tauri::command]
pub fn import_obsidian_config(
    state: State<AppState>,
) -> Result<crate::obsidian_import::ImportReport, VaultError> {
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
        let mut states = crate::plugins::load_core_plugins(&root);
        states.extend(report.core_plugins.clone());
        crate::plugins::save_core_plugins(&root, &states)
            .map_err(|e| VaultError::Io(e.to_string()))?;
    }
    flush_vault_config(&state)?;
    flush_hotkeys(&state)?;
    flush_types_config(&state)?;
    Ok(report)
}
