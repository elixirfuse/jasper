use super::types::{GlobalConfig, SettingsError};
use std::path::{Path, PathBuf};
use tauri::Manager;

/// Per-vault config directory name. All vault-local config (workspace,
/// hotkeys, app, appearance, …) lives under `<vault>/.jasper/`.
pub const VAULT_CONFIG_DIR: &str = ".jasper";

/// Global config file stem (`<app_config_dir>/jasper.json`).
const GLOBAL_CONFIG_STEM: &str = "jasper";
/// Legacy config file stem (`<app_config_dir>/settings.json`) — read once for
/// migration, never written by new code.
const LEGACY_CONFIG_STEM: &str = "settings";

/// Resolve the app config directory (`<userData>/.../com.whit3rabbit.jasper`
/// on macOS). Errors surface as [`SettingsError::NoConfigDir`].
pub(super) fn app_config_dir(app: &tauri::AppHandle) -> Result<PathBuf, SettingsError> {
    app.path()
        .app_config_dir()
        .map_err(|_| SettingsError::NoConfigDir)
}

/// `<dir>/<stem>.json`.
fn json_path(dir: &Path, stem: &str) -> PathBuf {
    dir.join(format!("{stem}.json"))
}

/// Resolve the global config file path.
fn global_config_path(app: &tauri::AppHandle) -> Result<PathBuf, SettingsError> {
    Ok(json_path(&app_config_dir(app)?, GLOBAL_CONFIG_STEM))
}

/// Max size of any per-vault `.jasper/*.json` config file we will slurp. Vaults
/// are often synced folders, so these are untrusted input (OOM vector).
pub const MAX_VAULT_JSON_SIZE: u64 = 1024 * 1024; // 1 MB

/// `read_to_string` with regular-file check (rejects FIFOs/devices) and a
/// read-time size cap for untrusted per-vault JSON.
pub(crate) fn read_capped_json(path: &Path) -> Result<String, SettingsError> {
    let read =
        jasper_core::vault_io::read_regular_string_capped(path, MAX_VAULT_JSON_SIZE, "vault json");
    super::note_load(
        path,
        matches!(read, Ok(_) | Err(crate::VaultError::NotFound)),
    );
    read.map_err(|e| match e {
        crate::VaultError::NotFound => {
            SettingsError::Io(std::io::Error::from(std::io::ErrorKind::NotFound).to_string())
        }
        other => SettingsError::Io(format!("{}: {other}", path.display())),
    })
}

/// Atomic write via temp-then-rename so a crash never leaves a half-written
/// file. Reused by every persist path in this module and by
/// [`crate::vault_config`] (hence `pub(crate)`).
///
/// The temp file gets a nanosecond-suffix name so two concurrent writers never
/// share the same temp file even when targeting the same destination (#34).
pub(crate) fn atomic_write_json(path: &Path, json: &str) -> Result<(), SettingsError> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Not the clock alone: see `tmp_suffix` (same-tick writers collided).
    let nanos = crate::fsio::tmp_suffix();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("tmp");
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let tmp = if let Some(parent) = path.parent() {
        parent.join(format!(".{stem}.{nanos}.tmp{ext}"))
    } else {
        std::path::PathBuf::from(format!(".{stem}.{nanos}.tmp{ext}"))
    };
    // Open with create_new (O_EXCL) so any pre-existing file or symlink at the
    // temp path fails — a symlink placed by an attacker cannot redirect the write.
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    // See `fsio::write::fill_tmp` for the permissions and the flush.
    #[cfg(unix)]
    if let Ok(meta) = std::fs::metadata(path) {
        let _ = f.set_permissions(meta.permissions());
    }
    let written = std::io::Write::write_all(&mut f, json.as_bytes()).and_then(|()| f.sync_all());
    // Still open after the rename, it would make Windows refuse the next save.
    drop(f);
    written
        .and_then(|()| super::aside::keep_if_unreadable(path))
        .and_then(|()| super::aside::retry_while_busy(|| std::fs::rename(&tmp, path)))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp); // best-effort: don't litter the config dir
        })?;
    Ok(())
}

/// Read `jasper.json`, noting a failure so the next save keeps the file.
pub(super) fn read_global(path: &Path) -> Result<GlobalConfig, SettingsError> {
    let read = std::fs::read_to_string(path)
        .map_err(SettingsError::from)
        // serde(default) per field handles partial / older files.
        .and_then(|raw| Ok(serde_json::from_str::<GlobalConfig>(&raw)?));
    super::note_load(path, read.is_ok());
    read
}

/// Load the global config from `jasper.json`.
///
/// Migration: if `jasper.json` is absent but the legacy `settings.json` exists,
/// its appearance fields are lifted into a fresh `jasper.json` (which is then
/// persisted) and returned. If neither exists, returns [`GlobalConfig::default`].
pub fn load_global(app: &tauri::AppHandle) -> Result<GlobalConfig, SettingsError> {
    let dir = app_config_dir(app)?;
    let path = json_path(&dir, GLOBAL_CONFIG_STEM);

    if path.exists() {
        let mut cfg = read_global(&path)?;
        super::datetime::sanitize(&mut cfg);
        return Ok(cfg);
    }

    // ── One-time migration from legacy settings.json ──
    // Only `vault_path` is lifted here; legacy global appearance values
    // (`accent_color`/`font_size`) are migrated per-vault by
    // `vault_config::seed_defaults` when a vault is first opened.
    let legacy = json_path(&dir, LEGACY_CONFIG_STEM);
    if legacy.exists() {
        if let Ok(raw) = std::fs::read_to_string(&legacy) {
            if let Ok(legacy_v) = serde_json::from_str::<serde_json::Value>(&raw) {
                let mut cfg = GlobalConfig::default();
                super::datetime::sanitize(&mut cfg);
                if let Some(s) = legacy_v.get("vault_path").and_then(|v| v.as_str()) {
                    cfg.vault_path = s.to_owned();
                }
                // Persist the migrated config so subsequent loads skip this path.
                let _ = save_global_to(&path, &cfg);
                return Ok(cfg);
            }
        }
    }

    let mut cfg = GlobalConfig::default();
    super::datetime::sanitize(&mut cfg);
    Ok(cfg)
}

/// Persist the global config to `jasper.json` atomically.
pub fn save_global(app: &tauri::AppHandle, cfg: &GlobalConfig) -> Result<(), SettingsError> {
    let path = global_config_path(app)?;
    save_global_to(&path, cfg)
}

fn save_global_to(path: &Path, cfg: &GlobalConfig) -> Result<(), SettingsError> {
    let json = serde_json::to_string_pretty(cfg)?;
    atomic_write_json(path, &json)
}

/// Orders every [`persist`] of `jasper.json`. Taken BEFORE the config lock.
static PERSIST_ORDER: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Persist the LIVE global config: the way to save it once the app is running.
///
/// Config is changed from several threads (commands on the main thread,
/// commands on the blocking pool, dialog callbacks). Each used to clone a
/// snapshot under the config lock and write it after releasing the lock, so
/// an older snapshot could be written after a newer one and undo its change
/// on disk (a revoked plugin trust came back after a restart). Here the
/// snapshot is taken INSIDE the ordering lock, so the last write always
/// carries the newest state.
///
/// The caller must NOT hold the config lock (lock order: ordering, config).
pub(crate) fn persist(
    app: &tauri::AppHandle,
    config: &std::sync::Mutex<GlobalConfig>,
) -> Result<(), SettingsError> {
    persist_to(&global_config_path(app)?, config)
}

/// [`persist`] to an explicit path (no `AppHandle`, so it is unit-testable).
pub(crate) fn persist_to(
    path: &Path,
    config: &std::sync::Mutex<GlobalConfig>,
) -> Result<(), SettingsError> {
    let _order = PERSIST_ORDER.lock().unwrap_or_else(|e| e.into_inner());
    let snapshot = config.lock().unwrap_or_else(|e| e.into_inner()).clone();
    save_global_to(path, &snapshot)
}

// ── Back-compat load_settings / save_settings ───────────
/// Read the global config. Returns [`GlobalConfig::default`] if absent.
///
/// Kept under the historical `load_settings` name so existing call sites and
/// the `get_settings` Tauri command stay valid; equivalent to [`load_global`].
pub fn load_settings(app: &tauri::AppHandle) -> Result<GlobalConfig, SettingsError> {
    load_global(app)
}

/// Persist the global config atomically. Historical `save_settings` alias for
/// [`save_global`].
pub fn save_settings(app: &tauri::AppHandle, cfg: &GlobalConfig) -> Result<(), SettingsError> {
    save_global(app, cfg)
}
