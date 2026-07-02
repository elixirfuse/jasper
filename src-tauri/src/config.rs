//! Global config + vault registry + per-vault `.jasper/` config helpers.
//!
//! ## Persistence model (EH-0009 + EH-0015)
//!
//! Global application state lives in a single typed JSON file at
//! `<app_config_dir>/jasper.json`:
//!   - `vaults`: the registry, a `BTreeMap<vaultId, VaultEntry>` where each
//!     entry is `{ path, ts (epoch ms), open }`. A `vaultId` is 16 lowercase
//!     hex chars (mirrors Obsidian's `ct(16)`).
//!   - appearance fields (`accent_color`, `font_size`) and a `vault_path`
//!     convenience pointer — kept flat at the top level so the existing
//!     frontend reads (`state.settings.accent_color`) survive the migration
//!     unchanged. The TODO's per-vault appearance routing is a later card.
//!   - global flags from the EH-0015 schema (`insider`, `update_disabled`,
//!     `disable_gpu`, `frame`, `cli`). Ad-block/icon are intentionally
//!     omitted: those subsystems don't exist yet.
//!
//! Per-vault window-state bounds live in their own file
//! `<app_config_dir>/<vaultId>.json`, saved on unload and restored on load.
//!
//! Per-vault config (`workspace.json`, `hotkeys.json`, …) lives under
//! `<vault>/.jasper/<name>.json` via the helpers near the bottom.
//!
//! ## Atomicity
//! Obsidian's config writes are *non-atomic* (direct truncate-and-overwrite;
//! see the EH-0015 card). We keep our existing temp-then-rename atomic write
//! for every persisted file here — strictly better, no regression risk.
//!
//! ## Migration
//! On the first load after this change, if `jasper.json` is absent but the
//! legacy `settings.json` exists, its `accent_color`/`font_size`/`vault_path`
//! are read once into a fresh `jasper.json` and the old file is left in place
//! (not deleted, so a downgrade can still read it).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::Manager;

// ── Global config ───────────────────────────────────────
/// Window frame style selection (EH-0015 `frame` key).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum FrameStyle {
    /// OS-native window chrome.
    #[default]
    Native,
    /// Custom (app-drawn) window chrome.
    Custom,
}

/// One registered vault. Mirrors Obsidian's `vaultId -> { path, ts, open? }`.
///
/// `ts` is epoch milliseconds; `open` tracks whether the vault should be
/// reopened on cold start (multi-window spawns it later — for now the single
/// shared window flips this flag).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VaultEntry {
    /// Canonical absolute path to the vault directory.
    #[serde(default)]
    pub path: String,
    /// Epoch milliseconds of last touch (open/add).
    #[serde(default)]
    pub ts: u64,
    /// Whether a window was open for this vault at last close.
    #[serde(default)]
    pub open: bool,
}

/// Typed global configuration stored as `jasper.json` in the app config dir.
///
/// `#[serde(default)]` on every field means missing/older/partial files still
/// deserialize cleanly (forward/backward compat) — an empty `{}` is a valid
/// config that yields all defaults.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GlobalConfig {
    /// Vault registry: `vaultId` (16 hex) -> entry.
    #[serde(default)]
    pub vaults: BTreeMap<String, VaultEntry>,

    // ── Appearance (flat for frontend-compat; per-vault routing is a later card) ──
    /// Accent color as CSS hex string, e.g. "#7c3aed".
    #[serde(default = "GlobalConfig::default_accent")]
    pub accent_color: String,
    /// Editor/reading font size in pixels.
    #[serde(default = "GlobalConfig::default_font_size")]
    pub font_size: u32,
    /// Last opened vault path (absolute). Empty string means none. Convenience
    /// pointer; the registry is the source of truth.
    #[serde(default)]
    pub vault_path: String,

    // ── Global flags (EH-0015 schema) ──
    /// Insider update channel toggle.
    #[serde(default)]
    pub insider: bool,
    /// Disable automatic updates.
    #[serde(default)]
    pub update_disabled: bool,
    /// Disable hardware acceleration on startup.
    #[serde(default)]
    pub disable_gpu: bool,
    /// Window frame style.
    #[serde(default)]
    pub frame: FrameStyle,
    /// Whether the CLI local-socket daemon should run (EH-0006, not yet wired).
    #[serde(default)]
    pub cli: bool,
}

/// Backwards-compatibility alias. Historical code (and integration tests) refer
/// to `Settings`; the canonical name is now [`GlobalConfig`].
pub type Settings = GlobalConfig;

impl GlobalConfig {
    pub(crate) fn default_accent() -> String {
        "#7c3aed".to_owned()
    }
    /// Default font size (px). `pub(crate)` so cross-module tests can assert
    /// forward-compat defaults without hardcoding the literal.
    pub(crate) fn default_font_size() -> u32 {
        16
    }
}

impl Default for GlobalConfig {
    fn default() -> Self {
        Self {
            vaults: BTreeMap::new(),
            accent_color: Self::default_accent(),
            font_size: Self::default_font_size(),
            vault_path: String::new(),
            insider: false,
            update_disabled: false,
            disable_gpu: false,
            frame: FrameStyle::default(),
            cli: false,
        }
    }
}

/// Serializable error for settings/registry commands — distinct from
/// [`VaultError`](crate::fsio::VaultError) so the frontend can distinguish
/// storage problems from vault problems.
#[derive(Debug, thiserror::Error, Serialize)]
#[serde(tag = "code", content = "message")]
pub enum SettingsError {
    #[error("io error: {0}")]
    Io(String),
    #[error("json error: {0}")]
    Json(String),
    #[error("no app config directory available")]
    NoConfigDir,
}

impl From<std::io::Error> for SettingsError {
    fn from(e: std::io::Error) -> Self {
        SettingsError::Io(e.to_string())
    }
}
impl From<serde_json::Error> for SettingsError {
    fn from(e: serde_json::Error) -> Self {
        SettingsError::Json(e.to_string())
    }
}

/// Per-vault config directory name. All vault-local config (workspace,
/// hotkeys, app, appearance, …) lives under `<vault>/.jasper/`.
pub const VAULT_CONFIG_DIR: &str = ".jasper";

/// Global config file stem (`<app_config_dir>/jasper.json`).
const GLOBAL_CONFIG_STEM: &str = "jasper";
/// Legacy config file stem (`<app_config_dir>/settings.json`) — read once for
/// migration, never written by new code.
const LEGACY_CONFIG_STEM: &str = "settings";

// ── Path resolution ────────────────────────────────────
/// Resolve the app config directory (`<userData>/.../com.whit3rabbit.jasper`
/// on macOS). Errors surface as [`SettingsError::NoConfigDir`].
fn app_config_dir(app: &tauri::AppHandle) -> Result<PathBuf, SettingsError> {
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

/// Atomic write via temp-then-rename so a crash never leaves a half-written
/// file. Reused by every persist path in this module.
fn atomic_write_json(path: &Path, json: &str) -> Result<(), SettingsError> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

// ── Vault IDs ───────────────────────────────────────────
// ── Pure registry helpers (testable without an AppHandle) ──
// The Tauri command layer is thin; these do the real work on a borrowed
// `GlobalConfig` so the registry logic (dedup, prune) can be unit-tested
// against a temp dir without spinning up a Tauri runtime.

/// Add or dedup a vault by canonical path. Returns the id.
///
/// - If a registry entry already points at `canon_path`, its `ts` is bumped
///   and its existing id is returned (no duplicate created).
/// - Otherwise a fresh id is assigned and a new entry inserted.
///
/// `gen_id` is injected so tests can pass a deterministic generator.
pub fn upsert_vault_by_path(
    cfg: &mut GlobalConfig,
    canon_path: &str,
    gen_id: impl Fn() -> String,
) -> String {
    let ts = now_ms();
    if let Some(id) = cfg
        .vaults
        .iter()
        .find(|(_, e)| e.path == canon_path)
        .map(|(id, _)| id.clone())
    {
        if let Some(entry) = cfg.vaults.get_mut(&id) {
            entry.ts = ts;
        }
        return id;
    }
    let id = gen_id();
    cfg.vaults.insert(
        id.clone(),
        VaultEntry {
            path: canon_path.to_owned(),
            ts,
            open: false,
        },
    );
    id
}

/// Remove a vault by id, refusing if it is flagged open.
/// Returns `true` if removed, `false` if absent or open.
pub fn remove_vault_id(cfg: &mut GlobalConfig, id: &str) -> bool {
    match cfg.vaults.get(id) {
        Some(e) if e.open => false,
        Some(_) => {
            cfg.vaults.remove(id);
            true
        }
        None => false,
    }
}

/// Resolve a registry entry by id (preferred) or exact path. Returns the id
/// and a clone of the entry, or `None` if nothing matches.
pub fn resolve_vault(cfg: &GlobalConfig, id_or_path: &str) -> Option<(String, VaultEntry)> {
    if let Some(entry) = cfg.vaults.get(id_or_path) {
        return Some((id_or_path.to_owned(), entry.clone()));
    }
    cfg.vaults
        .iter()
        .find(|(_, e)| e.path == id_or_path)
        .map(|(id, e)| (id.clone(), e.clone()))
}

/// Prune registry entries whose path is missing/empty/not-a-dir. Returns the
/// ids that were pruned. Pure (no IO other than the path existence checks the
/// caller already controls); window-state file cleanup is the caller's job.
pub fn prune_missing(cfg: &mut GlobalConfig) -> Vec<String> {
    let stale: Vec<String> = cfg
        .vaults
        .iter()
        .filter_map(|(id, entry)| {
            let bad = entry.path.trim().is_empty()
                || PathBuf::from(&entry.path)
                    .canonicalize()
                    .map(|p| !p.is_dir())
                    .unwrap_or(true);
            if bad {
                Some(id.clone())
            } else {
                None
            }
        })
        .collect();
    for id in &stale {
        cfg.vaults.remove(id);
    }
    stale
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
///
/// Obsidian uses `Math.random()` (`ct(16)`); we don't pull a RNG crate, so we
/// fold several entropy sources through SHA-256 (already a dependency) and
/// take the first 16 hex nibbles. This is an identifier, not a secret — the
/// goal is collision resistance, which counter + nanos + pid + thread provides
/// comfortably. The hash gives uniform hex distribution.
pub fn new_vault_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let tid = thread_id_u64();

    let mut hasher = Sha256::new();
    hasher.update(nanos.to_le_bytes());
    hasher.update(pid.to_le_bytes());
    hasher.update(seq.to_le_bytes());
    hasher.update(tid.to_le_bytes());
    let digest = hasher.finalize();
    // 8 bytes -> 16 hex chars.
    let bytes: [u8; 8] = digest[..8].try_into().expect("sha256 yields >=8 bytes");
    format!("{:016x}", u64::from_be_bytes(bytes))
}

/// Best-effort stable thread discriminator for entropy. Falls back to 0 where
/// `Thread::id` cannot be hashed (it can't be inspected directly in stable
/// Rust, so we use the pointer-ish Debug form hashed through FNV).
fn thread_id_u64() -> u64 {
    let s = format!("{:?}", std::thread::current().id());
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

// ── Global config load / save / migrate ────────────────
/// Load the global config from `jasper.json`.
///
/// Migration: if `jasper.json` is absent but the legacy `settings.json` exists,
/// its appearance fields are lifted into a fresh `jasper.json` (which is then
/// persisted) and returned. If neither exists, returns [`GlobalConfig::default`].
pub fn load_global(app: &tauri::AppHandle) -> Result<GlobalConfig, SettingsError> {
    let dir = app_config_dir(app)?;
    let path = json_path(&dir, GLOBAL_CONFIG_STEM);

    if path.exists() {
        let raw = std::fs::read_to_string(&path)?;
        // serde(default) per field handles partial / older files.
        let cfg: GlobalConfig = serde_json::from_str(&raw)?;
        return Ok(cfg);
    }

    // ── One-time migration from legacy settings.json ──
    let legacy = json_path(&dir, LEGACY_CONFIG_STEM);
    if legacy.exists() {
        if let Ok(raw) = std::fs::read_to_string(&legacy) {
            if let Ok(legacy_v) = serde_json::from_str::<serde_json::Value>(&raw) {
                let mut cfg = GlobalConfig::default();
                if let Some(s) = legacy_v.get("accent_color").and_then(|v| v.as_str()) {
                    cfg.accent_color = s.to_owned();
                }
                if let Some(n) = legacy_v.get("font_size").and_then(|v| v.as_u64()) {
                    cfg.font_size = n as u32;
                }
                if let Some(s) = legacy_v.get("vault_path").and_then(|v| v.as_str()) {
                    cfg.vault_path = s.to_owned();
                }
                // Persist the migrated config so subsequent loads skip this path.
                let _ = save_global_to(&path, &cfg);
                return Ok(cfg);
            }
        }
    }

    Ok(GlobalConfig::default())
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

// ── Per-vault window-state file ─────────────────────────
/// Saved window bounds for one vault, stored at
/// `<app_config_dir>/<vaultId>.json`. Restored when the vault reopens.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WindowState {
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub maximized: bool,
}

/// `<app_config_dir>/<vaultId>.json`.
fn window_state_path(dir: &Path, vault_id: &str) -> PathBuf {
    dir.join(format!("{vault_id}.json"))
}

/// Read a vault's saved window state. `Ok(None)` if the file is absent.
pub fn load_window_state(
    app: &tauri::AppHandle,
    vault_id: &str,
) -> Result<Option<WindowState>, SettingsError> {
    let path = window_state_path(&app_config_dir(app)?, vault_id);
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)?;
    let ws: WindowState = serde_json::from_str(&raw)?;
    Ok(Some(ws))
}

/// Persist a vault's window state atomically.
pub fn save_window_state(
    app: &tauri::AppHandle,
    vault_id: &str,
    state: &WindowState,
) -> Result<(), SettingsError> {
    let path = window_state_path(&app_config_dir(app)?, vault_id);
    let json = serde_json::to_string_pretty(state)?;
    atomic_write_json(&path, &json)
}

/// Delete a vault's window-state file (called when a vault is removed from the
/// registry). Missing file is a no-op.
pub fn delete_window_state(app: &tauri::AppHandle, vault_id: &str) -> Result<(), SettingsError> {
    let path = window_state_path(&app_config_dir(app)?, vault_id);
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    Ok(())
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

// ── Per-vault `.jasper/` config helpers ─────────────────
// These form the per-vault config API used by the workspace (EH-0013) and
// hotkeys (EH-0016) cards. They are pub so those cards can reuse them; allow
// dead_code until those cards land.
/// Resolve `<vault>/.jasper/<name>.json` for a per-vault config file.
///
/// `root` must already be canonical. `name` is the config stem (e.g.
/// `"workspace"`, `"hotkeys"`); the `.json` extension and `.jasper/` prefix
/// are added here.
#[allow(dead_code)]
pub fn vault_config_path(root: &Path, name: &str) -> PathBuf {
    root.join(VAULT_CONFIG_DIR).join(format!("{name}.json"))
}

/// Read a per-vault config JSON file. Returns `Ok(None)` if the file is
/// absent. Parse errors propagate so callers can surface them.
#[allow(dead_code)]
pub fn read_vault_config(
    root: &Path,
    name: &str,
) -> Result<Option<serde_json::Value>, SettingsError> {
    let path = vault_config_path(root, name);
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)?;
    let value: serde_json::Value = serde_json::from_str(&raw)?;
    Ok(Some(value))
}

/// Write a per-vault config JSON file atomically (temp-then-rename, pretty
/// 2-space). Creates `.jasper/` if needed.
#[allow(dead_code)]
pub fn write_vault_config(
    root: &Path,
    name: &str,
    value: &serde_json::Value,
) -> Result<(), SettingsError> {
    let path = vault_config_path(root, name);
    let json = serde_json::to_string_pretty(value)?;
    atomic_write_json(&path, &json)
}

// ── Tests ───────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_id_is_16_lowercase_hex() {
        let id = new_vault_id();
        assert_eq!(id.len(), 16, "id must be 16 chars: {id}");
        assert!(
            id.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "id must be lowercase hex: {id}"
        );
    }

    #[test]
    fn vault_ids_are_unique_under_burst() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..4096 {
            let id = new_vault_id();
            assert!(seen.insert(id), "duplicate vault id generated");
        }
    }

    #[test]
    fn global_config_default_round_trips() {
        let cfg = GlobalConfig::default();
        let json = serde_json::to_string(&cfg).expect("serialize");
        let back: GlobalConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(cfg, back);
    }

    #[test]
    fn global_config_empty_json_yields_defaults() {
        let cfg: GlobalConfig = serde_json::from_str("{}").expect("deserialize {}");
        assert_eq!(cfg.accent_color, GlobalConfig::default_accent());
        assert_eq!(cfg.font_size, GlobalConfig::default_font_size());
        assert!(cfg.vaults.is_empty());
        assert_eq!(cfg.frame, FrameStyle::Native);
        assert!(!cfg.insider && !cfg.update_disabled && !cfg.disable_gpu && !cfg.cli);
    }

    #[test]
    fn global_config_partial_json_fills_defaults() {
        // Only `insider` and one vault provided; everything else must default.
        let raw = r##"{"insider":true,"vaults":{"abc":{"path":"/x","open":true}}}"##;
        let cfg: GlobalConfig = serde_json::from_str(raw).expect("deserialize partial");
        assert!(cfg.insider);
        assert_eq!(cfg.accent_color, GlobalConfig::default_accent());
        assert_eq!(cfg.font_size, GlobalConfig::default_font_size());
        let entry = cfg.vaults.get("abc").expect("vault present");
        assert_eq!(entry.path, "/x");
        assert!(entry.open);
        assert_eq!(entry.ts, 0, "missing ts defaults to 0");
    }

    #[test]
    fn window_state_round_trip_via_files() {
        // Use a temp dir to mimic the app config dir without needing an AppHandle.
        let dir = std::env::temp_dir().join(format!(
            "jasper_ws_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = window_state_path(&dir, "deadbeefdeadbeef");
        let ws = WindowState {
            width: 1200.0,
            height: 800.0,
            x: 10.0,
            y: 20.0,
            maximized: true,
        };
        let json = serde_json::to_string_pretty(&ws).unwrap();
        atomic_write_json(&path, &json).unwrap();

        let raw = std::fs::read_to_string(&path).unwrap();
        let loaded: WindowState = serde_json::from_str(&raw).unwrap();
        assert_eq!(loaded, ws);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn frame_style_serializes_lowercase() {
        assert_eq!(
            serde_json::to_string(&FrameStyle::Native).unwrap(),
            "\"native\""
        );
        assert_eq!(
            serde_json::to_string(&FrameStyle::Custom).unwrap(),
            "\"custom\""
        );
        let f: FrameStyle = serde_json::from_str("\"custom\"").unwrap();
        assert_eq!(f, FrameStyle::Custom);
    }

    #[test]
    fn back_compat_settings_alias_is_global_config() {
        // The historical `Settings` name must still construct/serialize as the
        // global config shape (frontend reads accent_color/font_size top-level).
        let s: Settings = GlobalConfig::default();
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("accent_color"));
        assert!(json.contains("font_size"));
    }
}
