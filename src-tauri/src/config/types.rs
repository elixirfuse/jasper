use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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

fn default_locale() -> String {
    "auto".to_string()
}

fn default_theme() -> String {
    "system".to_string()
}

/// Typed global configuration stored as `jasper.json` in the app config dir.
///
/// `#[serde(default)]` on every field means missing/older/partial files still
/// deserialize cleanly (forward/backward compat) — an empty `{}` is a valid
/// config that yields all defaults.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct GlobalConfig {
    /// Active interface locale (L10n).
    #[serde(default = "default_locale")]
    pub locale: String,

    /// Vault registry: `vaultId` (16 hex) -> entry.
    #[serde(default)]
    pub vaults: BTreeMap<String, VaultEntry>,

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

    /// Color scheme preference: "system" (adapt to OS), "light", or "dark".
    #[serde(default = "default_theme")]
    pub theme: String,

    /// User-approved external URL schemes (EH-0008 open-url guard). When the
    /// navigation policy hits a non-http(s)/jasper scheme, it shows a confirm
    /// dialog; a confirmed "always open `<scheme>://" adds the scheme here so
    /// future navigations skip the prompt. Mirrors Obsidian's `C.openSchemes`.
    /// Schemes are stored lowercased and without the trailing `:`.
    #[serde(default)]
    pub open_schemes: BTreeSet<String>,

    /// Set once the pre-per-vault-config global `accent_color`/`font_size`
    /// (if any) have been lifted into a vault's `.jasper/appearance.json`.
    /// Global (not per-vault) so the one-time upgrade only ever fires once
    /// per installation — without this flag, every brand-new vault's first
    /// open would keep re-lifting the same stale legacy values forever,
    /// since the legacy file itself is intentionally never deleted.
    #[serde(default)]
    pub legacy_appearance_migrated: bool,

    /// Sync account session (EH-0009 REST handshake), if the user has
    /// signed in. `None` means signed out. This is a *session* token
    /// (server-revocable) — the sync passphrase and any key derived from it
    /// are never persisted here or anywhere else on disk.
    #[cfg(feature = "sync")]
    #[serde(default)]
    pub sync_account: Option<crate::sync::rest::AccountSession>,
}

/// Backwards-compatibility alias. Historical code (and integration tests) refer
/// to `Settings`; the canonical name is now [`GlobalConfig`].
pub type Settings = GlobalConfig;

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
