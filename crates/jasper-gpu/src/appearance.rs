//! Read-only loading of the Tauri app's appearance settings, so the native
//! shell opens with the same theme, accent, and font size as the web app.
//!
//! Sources (never written from here):
//! - Global `<app_config_dir>/jasper.json`: `theme` ("system" | "light" |
//!   "dark") and `css_theme` (named family; community themes fall back to
//!   Jasper because the shell has no CSS engine).
//! - Per-vault `.jasper/appearance.json` then `.jasper/app.json` (app wins on
//!   collision, matching `src-tauri/src/vault_config.rs::load`): `accent_color`
//!   and `font_size`.
//!
//! Vault files are untrusted synced input: values are validated with the same
//! rules as `vault_config::validate_config` and fall back to the defaults.

use std::path::{Path, PathBuf};

use jasper_core::security::resolve_in_vault;
use serde_json::{Map, Value};

use crate::theme::{Rgba, ThemeId};

/// Tauri bundle identifier (`src-tauri/tauri.conf.json`), which names the
/// app config directory.
const APP_IDENTIFIER: &str = "com.whit3rabbit.jasper";
/// Default per-vault accent (`vault_config::DEFAULT_ACCENT`).
pub const DEFAULT_ACCENT: Rgba = Rgba::from_hex(0xc04a27);
/// Default per-vault editor font size in px (`vault_config::DEFAULT_FONT_SIZE`).
pub const DEFAULT_FONT_SIZE_PX: f32 = 16.0;
/// Settings files are tiny; refuse anything larger before reading it.
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

/// Color scheme preference from the global config.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SchemePreference {
    #[default]
    System,
    Light,
    Dark,
}

/// Global (per-device) appearance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalAppearance {
    pub scheme: SchemePreference,
    /// Built-in family name (`jasper`/`slate`/`obsidian`/`shadcn`).
    pub family: String,
}

impl Default for GlobalAppearance {
    fn default() -> Self {
        Self {
            scheme: SchemePreference::System,
            family: "jasper".to_string(),
        }
    }
}

impl GlobalAppearance {
    /// Resolves the theme, using `system_is_dark` when the preference is "system".
    pub fn theme_id(&self, system_is_dark: bool) -> ThemeId {
        let dark = match self.scheme {
            SchemePreference::System => system_is_dark,
            SchemePreference::Light => false,
            SchemePreference::Dark => true,
        };
        ThemeId::from_family(&self.family, dark)
    }
}

/// Per-vault appearance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VaultAppearance {
    pub accent: Rgba,
    pub font_size_px: f32,
}

impl Default for VaultAppearance {
    fn default() -> Self {
        Self {
            accent: DEFAULT_ACCENT,
            font_size_px: DEFAULT_FONT_SIZE_PX,
        }
    }
}

/// Parses `jasper.json` content. Malformed input yields the defaults.
pub fn parse_global(json: &str) -> GlobalAppearance {
    let map = parse_object(json);
    let scheme = match map.get("theme").and_then(Value::as_str) {
        Some("light") => SchemePreference::Light,
        Some("dark") => SchemePreference::Dark,
        _ => SchemePreference::System,
    };
    let family = map
        .get("css_theme")
        .and_then(Value::as_str)
        .filter(|f| ThemeId::is_builtin_family(f))
        .unwrap_or("jasper")
        .to_string();
    GlobalAppearance { scheme, family }
}

/// Merges `appearance.json` then `app.json` (app wins) and validates.
pub fn parse_vault(appearance_json: Option<&str>, app_json: Option<&str>) -> VaultAppearance {
    let mut merged = appearance_json.map(parse_object).unwrap_or_default();
    if let Some(app) = app_json {
        merged.extend(parse_object(app));
    }
    let accent = merged
        .get("accent_color")
        .and_then(Value::as_str)
        .filter(|s| is_valid_accent(s))
        .and_then(Rgba::from_hex_str)
        .unwrap_or(DEFAULT_ACCENT);
    let font_size_px = merged
        .get("font_size")
        .and_then(Value::as_u64)
        .filter(|n| (8..=72).contains(n))
        .map_or(DEFAULT_FONT_SIZE_PX, |n| n as f32);
    VaultAppearance {
        accent,
        font_size_px,
    }
}

/// Loads the global appearance; any missing/unreadable file yields defaults.
pub fn load_global() -> GlobalAppearance {
    global_config_path()
        .and_then(|p| read_capped(&p))
        .map(|json| parse_global(&json))
        .unwrap_or_default()
}

/// Loads a vault's appearance from `<root>/.jasper/`.
pub fn load_vault(root: &Path) -> VaultAppearance {
    // `resolve_in_vault` checks containment against a canonical root.
    let Ok(root) = root.canonicalize() else {
        return VaultAppearance::default();
    };
    let root = root.as_path();
    // `resolve_in_vault` canonicalizes and enforces containment, so a symlinked
    // `.jasper` dir or settings file in a synced vault cannot point outside it.
    let read = |rel: &str| {
        resolve_in_vault(root, rel)
            .ok()
            .and_then(|abs| read_capped(&abs))
    };
    let appearance = read(".jasper/appearance.json");
    let app = read(".jasper/app.json");
    parse_vault(appearance.as_deref(), app.as_deref())
}

/// `<platform config dir>/<identifier>/jasper.json`, mirroring Tauri v2's
/// `app_config_dir()` without pulling in a directories crate.
pub fn global_config_path() -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support"))
    } else if cfg!(windows) {
        env("APPDATA")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))
    }?;
    Some(base.join(APP_IDENTIFIER).join("jasper.json"))
}

/// Exact `^#[0-9a-fA-F]{3,8}$`, the rule `vault_config::validate_config`
/// enforces. Checked before `Rgba::from_hex_str`, which trims whitespace and
/// would otherwise accept `" #abc"`. Lengths 4/5/7 pass here but `from_hex_str`
/// has no rendering for them, so they also fall back to the default.
fn is_valid_accent(s: &str) -> bool {
    let Some(hex) = s.strip_prefix('#') else {
        return false;
    };
    (3..=8).contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_capped(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_SETTINGS_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn parse_object(json: &str) -> Map<String, Value> {
    match serde_json::from_str(json) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

#[cfg(test)]
mod tests;
