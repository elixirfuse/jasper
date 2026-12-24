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
    /// A throwaway vault created by "open file from outside the vault" / an OS
    /// file association: the picked file's parent folder, opened so the normal
    /// containment/session-token/watcher path applies unchanged. Removed from
    /// the registry on teardown and pruned on startup (crash leftovers), and
    /// the automatic `.jasper/` flushes are skipped while it is active. Skipped
    /// when false so ordinary entries serialize exactly as before.
    #[serde(default, skip_serializing_if = "is_false")]
    pub temporary: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn default_locale() -> String {
    "auto".to_string()
}

fn default_theme() -> String {
    "system".to_string()
}

fn default_css_theme() -> String {
    "jasper".to_string()
}

/// Typed global configuration stored as `jasper.json` in the app config dir.
///
/// `#[serde(default)]` on every field means missing/older/partial files still
/// deserialize cleanly (forward/backward compat) — an empty `{}` is a valid
/// config that yields all defaults.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GlobalConfig {
    /// Active interface locale (L10n).
    #[serde(default = "default_locale")]
    pub locale: String,

    /// Display format for date/datetime properties (moment-style tokens).
    /// Validated by [`super::datetime::sanitize`] on load and save.
    #[serde(default = "super::datetime::default_date_format")]
    pub date_format: String,
    /// Calendar first weekday: "auto" (locale), "sunday", "monday", "saturday".
    #[serde(default = "super::datetime::default_auto")]
    pub first_day_of_week: String,
    /// Clock style for datetime display/picker: "auto" (locale), "on", "off".
    #[serde(default = "super::datetime::default_auto")]
    pub time_24h: String,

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
    /// Skip the automatic update check on startup (manual checks still run).
    ///
    /// The startup check is also a no-op while `tauri.conf.json` carries the
    /// placeholder updater pubkey (see `commands/updater.rs`
    /// `updater_key_is_placeholder`): with no real key and no published
    /// `latest.json` it would make a request on every launch that can never
    /// succeed.
    #[serde(default)]
    pub update_disabled: bool,
    /// Disable hardware acceleration on startup (Linux/Windows; WKWebView on
    /// macOS has no switch). Applied by `config::gpu` from env vars set in
    /// `lifecycle::run` before the Tauri builder exists, which is why it reads
    /// `jasper.json` from a path it computes itself instead of an `AppHandle`.
    #[serde(default)]
    pub disable_gpu: bool,
    /// Window frame style.
    ///
    /// Persisted but not yet acted on. `Custom` would need frameless windows
    /// plus in-app minimize/maximize/close controls on Windows and Linux,
    /// which Jasper does not have, so switching decorations off today would
    /// strand users without a close button.
    #[serde(default)]
    pub frame: FrameStyle,
    /// Whether the CLI local-socket daemon should run (EH-0006).
    #[serde(default)]
    pub cli: bool,

    /// Color scheme preference: "system" (adapt to OS), "light", or "dark".
    #[serde(default = "default_theme")]
    pub theme: String,

    /// Named base theme (Obsidian's `cssTheme` axis, orthogonal to `theme`):
    /// "jasper" (default), "obsidian", or "shadcn" for the built-ins, or a
    /// community theme folder name. Field-specific default so an existing config
    /// that predates this key upgrades to "jasper", not "" (a bare
    /// `#[serde(default)]` would give the empty string and blank the palette).
    #[serde(default = "default_css_theme")]
    pub css_theme: String,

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

    /// Only the native, session-bound confirmation may add a vault here.
    /// No decision on this device (including an older profile) means restricted.
    #[serde(default)]
    pub unrestricted_vaults: BTreeSet<String>,

    /// Older `trusted_plugins` entries may have been granted silently. Only
    /// approvals from the isolated review window populate `approved_plugins`.
    /// Keyed by vault id → set of trusted plugin ids. Lives in the global
    /// `jasper.json` (per-device, NOT synced with the vault), so a synced
    /// `.jasper/community-plugins.json` enable-state file alone cannot
    /// trigger plugin code execution — the plugin id must ALSO appear here,
    /// recorded by an explicit per-device user action (Settings → Community
    /// Plugins toggle, or a trust prompt). Core plugins (bundled) are exempt
    /// from this check. `#[serde(default)]` keeps old configs round-tripping
    /// cleanly: a missing key reads as an empty map (default-deny).
    #[serde(default)]
    pub approved_plugins: BTreeMap<String, BTreeSet<String>>,

    /// TOFU SHA-256 digests of each trusted plugin's `main.js`, keyed by
    /// `vault_id -> plugin_id -> hex_sha256`. Prevents a synced vault from
    /// silently swapping `main.js` after the user trusted a plugin id.
    #[serde(default)]
    pub trusted_plugin_hashes: BTreeMap<String, BTreeMap<String, String>>,

    /// Digest of the runtime and permissions each trusted plugin's manifest
    /// declared when it was approved, keyed like `trusted_plugin_hashes`. No
    /// entry = it declared none (see `commands/plugin_pin.rs`).
    #[serde(default)]
    pub trusted_plugin_permissions: BTreeMap<String, BTreeMap<String, String>>,

    /// What plugins may connect to, keyed by vault id. Here and not in the
    /// synced `.jasper/`, so a vault cannot grant its own plugins anything.
    #[serde(default)]
    pub plugin_permissions: BTreeMap<String, crate::plugin_net::PluginPermissions>,

    /// Per-device opt-in for CSS snippets, keyed by vault id -> snippet names
    /// (see `crate::snippets`). A synced `.jasper/snippets.json` "enabled"
    /// flag alone never applies a snippet on a new device. Missing key =
    /// empty (default-deny).
    #[serde(default)]
    pub trusted_snippets: BTreeMap<String, BTreeSet<String>>,

    /// Per-device trust store for community themes, keyed by
    /// `vault_id -> theme_name -> hex_sha256` of `theme.css`. Prevents a
    /// synced vault containing a theme matching the global `css_theme` name
    /// from injecting arbitrary CSS into the main UI on open.
    #[serde(default)]
    pub trusted_themes: BTreeMap<String, BTreeMap<String, String>>,

    /// Per-device opt-in for high-surface off-by-default core plugins
    /// (`web-viewer`, `publish`, `genui`), keyed by `vault_id -> plugin_ids`.
    /// Prevents a synced `.jasper/core-plugins.json` from silently enabling
    /// them on a new device.
    #[serde(default)]
    pub trusted_core_plugins: BTreeMap<String, BTreeSet<String>>,

    /// File Recovery snapshot interval/retention (per-device; snapshots live
    /// in the app config dir, never in the vault). See `crate::recovery`.
    #[serde(default)]
    pub file_recovery: crate::recovery::RecoverySettings,

    /// Per-device local output directories for Jasper Publish sites, keyed by
    /// `vault_id -> site_id -> canonical_output_dir`. Kept in `jasper.json`
    /// (never inside synced `.jasper/publish.json`) so a synced vault cannot
    /// direct writes to arbitrary host paths on another device.
    #[serde(default)]
    pub publish_targets: BTreeMap<String, BTreeMap<String, String>>,

    /// Sync account session (EH-0009 REST handshake), if the user has
    /// signed in. `None` means signed out. This is a *session* token
    /// (server-revocable) — the sync passphrase and any key derived from it
    /// are never persisted here or anywhere else on disk.
    #[cfg(feature = "sync")]
    #[serde(default)]
    pub sync_account: Option<crate::sync::rest::AccountSession>,
}

/// `Default` MUST equal deserializing `{}`: a derived `Default` would give
/// `String::default()` ("") for `theme`/`css_theme`/`locale` instead of their
/// field-specific serde defaults, and a fresh install (no `jasper.json`) goes
/// through `GlobalConfig::default()`. Delegating to serde keeps the two in
/// lockstep as fields are added.
impl Default for GlobalConfig {
    fn default() -> Self {
        serde_json::from_value(serde_json::Value::Object(serde_json::Map::new()))
            .expect("every GlobalConfig field has a serde default")
    }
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

#[cfg(test)]
mod approved_plugins_tests {
    use super::*;

    // Mirror the trust predicate/mutation the `is_plugin_trusted` /
    // `trust_plugin` commands (commands/plugins.rs) run against the config, so
    // the default-deny + per-vault-scoping consent semantics are covered
    // without a Tauri `State`/`AppHandle` harness.
    fn is_trusted(cfg: &GlobalConfig, vault: &str, plugin: &str) -> bool {
        cfg.approved_plugins
            .get(vault)
            .is_some_and(|s| s.contains(plugin))
    }
    fn trust(cfg: &mut GlobalConfig, vault: &str, plugin: &str) {
        cfg.approved_plugins
            .entry(vault.to_string())
            .or_default()
            .insert(plugin.to_string());
    }

    #[test]
    fn default_denies_untrusted_plugin() {
        let cfg = GlobalConfig::default();
        assert!(!is_trusted(&cfg, "vaultA", "com.example.plugin"));
    }

    #[test]
    fn trust_then_allows_only_that_plugin() {
        let mut cfg = GlobalConfig::default();
        trust(&mut cfg, "vaultA", "com.example.plugin");
        assert!(is_trusted(&cfg, "vaultA", "com.example.plugin"));
        // A different plugin in the same vault is still denied.
        assert!(!is_trusted(&cfg, "vaultA", "com.other.plugin"));
    }

    #[test]
    fn trust_is_scoped_per_vault() {
        // Trusting a plugin in vaultA must NOT grant it in vaultB — the whole
        // point of keying the store by vault id.
        let mut cfg = GlobalConfig::default();
        trust(&mut cfg, "vaultA", "com.example.plugin");
        assert!(!is_trusted(&cfg, "vaultB", "com.example.plugin"));
    }

    #[test]
    fn missing_key_deserializes_to_empty_map() {
        // An older config with no `approved_plugins` key must round-trip as
        // default-deny (empty map), not fail to parse.
        let cfg: GlobalConfig = serde_json::from_str("{}").unwrap();
        assert!(cfg.approved_plugins.is_empty());
        assert!(!is_trusted(&cfg, "vaultA", "com.example.plugin"));
    }

    #[test]
    fn trust_survives_serde_round_trip() {
        let mut cfg = GlobalConfig::default();
        trust(&mut cfg, "vaultA", "com.example.plugin");
        let json = serde_json::to_string(&cfg).unwrap();
        let back: GlobalConfig = serde_json::from_str(&json).unwrap();
        assert!(is_trusted(&back, "vaultA", "com.example.plugin"));
    }

    #[test]
    fn css_theme_defaults_to_jasper_and_round_trips() {
        // A config predating the css_theme key must upgrade to "jasper"
        // (field-specific default), not "" — a blank would blank the palette.
        let cfg: GlobalConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg.css_theme, "jasper");
        // An explicit value survives a serialize→deserialize cycle.
        let c = GlobalConfig {
            css_theme: "obsidian".to_string(),
            ..Default::default()
        };
        let json = serde_json::to_string(&c).unwrap();
        let back: GlobalConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.css_theme, "obsidian");
    }
}
