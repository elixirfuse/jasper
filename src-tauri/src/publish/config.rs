//! Per-vault Jasper Publish configuration (`.jasper/publish.json`).
//!
//! Stores site profiles, site display/component options, and include/exclude
//! folder filters. Output filesystem paths are NEVER stored here — they live
//! per-device in `GlobalConfig::publish_targets`.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{atomic_write_json, read_capped_json, VAULT_CONFIG_DIR};
use crate::VaultError;

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;

pub const PUBLISH_CONFIG_FILE: &str = "publish.json";

fn default_true() -> bool {
    true
}

fn default_theme() -> String {
    "system".to_owned()
}

/// Site-wide configuration stored per site in `.jasper/publish.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SiteOptions {
    #[serde(default)]
    pub site_name: String,
    #[serde(default)]
    pub index_file: String,
    #[serde(default)]
    pub logo: String,
    #[serde(default)]
    pub noindex: bool,
    #[serde(default = "default_theme")]
    pub default_theme: String,
    #[serde(default = "default_true")]
    pub show_theme_toggle: bool,
    #[serde(default = "default_true")]
    pub show_hover_preview: bool,
    #[serde(default)]
    pub hide_title: bool,
    #[serde(default = "default_true")]
    pub readable_line_length: bool,
    #[serde(default)]
    pub strict_line_breaks: bool,
    #[serde(default)]
    pub sliding_window_mode: bool,
    #[serde(default = "default_true")]
    pub show_navigation: bool,
    #[serde(default)]
    pub navigation_order: Vec<String>,
    #[serde(default)]
    pub navigation_hidden_items: Vec<String>,
    #[serde(default = "default_true")]
    pub show_search: bool,
    #[serde(default = "default_true")]
    pub show_graph: bool,
    #[serde(default = "default_true")]
    pub show_outline: bool,
    #[serde(default = "default_true")]
    pub show_backlinks: bool,
}

impl Default for SiteOptions {
    fn default() -> Self {
        Self {
            site_name: String::new(),
            index_file: String::new(),
            logo: String::new(),
            noindex: false,
            default_theme: default_theme(),
            show_theme_toggle: true,
            show_hover_preview: true,
            hide_title: false,
            readable_line_length: true,
            strict_line_breaks: false,
            sliding_window_mode: false,
            show_navigation: true,
            navigation_order: Vec::new(),
            navigation_hidden_items: Vec::new(),
            show_search: true,
            show_graph: true,
            show_outline: true,
            show_backlinks: true,
        }
    }
}

impl SiteOptions {
    /// Sanitize untrusted values read from `.jasper/publish.json` or IPC.
    pub fn sanitize(&mut self) {
        self.default_theme = match self.default_theme.as_str() {
            "light" | "dark" | "system" => self.default_theme.clone(),
            _ => default_theme(),
        };
        self.site_name = self.site_name.trim().chars().take(120).collect();
        self.index_file = normalize_rel_field(&self.index_file);
        self.logo = normalize_rel_field(&self.logo);
        self.navigation_order = self
            .navigation_order
            .iter()
            .filter_map(|p| normalize_folder_filter(p).ok())
            .collect();
        self.navigation_hidden_items = self
            .navigation_hidden_items
            .iter()
            .filter_map(|p| normalize_folder_filter(p).ok())
            .collect();
    }
}

fn normalize_rel_field(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    let trimmed = trimmed.trim_start_matches('/');
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed.split('/').any(|s| s == ".." || s.starts_with('.'))
    {
        return String::new();
    }
    trimmed.to_owned()
}

/// One configured Publish site profile for a vault.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PublishSite {
    pub id: String,
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub options: SiteOptions,
    #[serde(default)]
    pub included_folders: Vec<String>,
    #[serde(default)]
    pub excluded_folders: Vec<String>,
}

/// Top-level `.jasper/publish.json` document.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PublishConfig {
    #[serde(default)]
    pub active_site_id: Option<String>,
    #[serde(default)]
    pub sites: Vec<PublishSite>,
}

/// Path to `<vault>/.jasper/publish.json`.
pub fn publish_config_path(vault_root: &Path) -> PathBuf {
    vault_root.join(VAULT_CONFIG_DIR).join(PUBLISH_CONFIG_FILE)
}

/// Load `<vault>/.jasper/publish.json`, returning defaults if missing or corrupt.
pub fn load_publish_config(vault_root: &Path) -> PublishConfig {
    let path = publish_config_path(vault_root);
    let Ok(raw) = read_capped_json(&path) else {
        return PublishConfig::default();
    };
    let mut cfg: PublishConfig = serde_json::from_str(&raw).unwrap_or_default();
    sanitize_config(&mut cfg);
    cfg
}

/// Persist `<vault>/.jasper/publish.json` atomically.
pub fn save_publish_config(vault_root: &Path, cfg: &PublishConfig) -> Result<(), VaultError> {
    let mut clean = cfg.clone();
    sanitize_config(&mut clean);
    let json = serde_json::to_string_pretty(&clean).map_err(|e| VaultError::Io(e.to_string()))?;
    atomic_write_json(&publish_config_path(vault_root), &json)
        .map_err(|e| VaultError::Io(e.to_string()))
}

/// Change `publish.json`: load, apply `f`, save, all under `lock`
/// ([`super::PublishSlots::config_lock`]). `f` returning `Err` saves nothing.
///
/// The publish commands run on different threads (the main thread and the
/// blocking pool). Each used to load, edit and save on its own, so two that
/// overlapped both started from the same file and the second save dropped the
/// first one's change (a new site vanished when options were saved at the
/// same moment).
pub fn update_publish_config<T>(
    vault_root: &Path,
    lock: &std::sync::Mutex<()>,
    f: impl FnOnce(&mut PublishConfig) -> Result<T, VaultError>,
) -> Result<T, VaultError> {
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = load_publish_config(vault_root);
    let out = f(&mut cfg)?;
    save_publish_config(vault_root, &cfg)?;
    Ok(out)
}

fn sanitize_config(cfg: &mut PublishConfig) {
    for site in &mut cfg.sites {
        site.options.sanitize();
        if site.options.site_name.is_empty() {
            site.options.site_name = site.name.clone();
        }
        site.included_folders = site
            .included_folders
            .iter()
            .filter_map(|f| normalize_folder_filter(f).ok())
            .collect();
        site.excluded_folders = site
            .excluded_folders
            .iter()
            .filter_map(|f| normalize_folder_filter(f).ok())
            .collect();
        if validate_base_url(&site.base_url).is_err() {
            site.base_url.clear();
        }
    }
    if let Some(ref active) = cfg.active_site_id {
        if !cfg.sites.iter().any(|s| &s.id == active) {
            cfg.active_site_id = cfg.sites.first().map(|s| s.id.clone());
        }
    } else if !cfg.sites.is_empty() {
        cfg.active_site_id = cfg.sites.first().map(|s| s.id.clone());
    }
}

/// Validate a Publish site slug: lowercase ASCII `a-z`, `0-9`, `-`, 1..=64 chars.
pub fn validate_slug(raw: &str) -> Result<String, VaultError> {
    let slug = raw.trim().to_ascii_lowercase();
    if slug.is_empty() || slug.len() > 64 {
        return Err(VaultError::InvalidPath(
            "site ID must be between 1 and 64 characters".into(),
        ));
    }
    if slug.starts_with('-') || slug.ends_with('-') {
        return Err(VaultError::InvalidPath(
            "site ID cannot start or end with a dash".into(),
        ));
    }
    if !slug
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(VaultError::InvalidPath(
            "site ID may only contain lowercase letters, numbers, and dashes".into(),
        ));
    }
    Ok(slug)
}

/// Validate an optional custom domain / base URL (`""` or `http(s)://...`).
pub fn validate_base_url(raw: &str) -> Result<String, VaultError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if jasper_core::nav_policy::contains_obfuscated_uri_chars(trimmed) {
        return Err(VaultError::InvalidPath("invalid characters in URL".into()));
    }
    let normalized = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    };
    let parsed = tauri::Url::parse(&normalized)
        .map_err(|_| VaultError::InvalidPath("invalid base URL".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(VaultError::InvalidPath(
            "base URL must use http:// or https:// with a host".into(),
        ));
    }
    Ok(normalized.trim_end_matches('/').to_owned())
}

/// Normalize a folder filter path (collapse slashes, strip edges, reject `..` or dotfiles).
pub fn normalize_folder_filter(raw: &str) -> Result<String, VaultError> {
    let replaced = raw.trim().replace('\\', "/");
    let mut parts = Vec::new();
    for seg in replaced.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.starts_with('.') || seg.contains('\0') {
            return Err(VaultError::InvalidPath(format!(
                "invalid folder filter path: {raw}"
            )));
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        return Err(VaultError::InvalidPath(
            "folder filter cannot be empty".into(),
        ));
    }
    Ok(parts.join("/"))
}

/// Validate and canonicalize a publish output directory picked by the user.
/// Rejects filesystem roots, `.jasper` config dirs, and relative paths.
pub fn validate_output_dir(vault_root: &Path, candidate: &Path) -> Result<PathBuf, VaultError> {
    if !candidate.is_absolute()
        || candidate
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(VaultError::InvalidPath(
            "output directory must be an absolute path without '..'".into(),
        ));
    }
    if !candidate.exists() {
        std::fs::create_dir_all(candidate)?;
    }
    let canon = candidate.canonicalize()?;
    if !canon.is_dir() {
        return Err(VaultError::InvalidPath(
            "output path is not a directory".into(),
        ));
    }
    if canon.parent().is_none() {
        return Err(VaultError::InvalidPath(
            "cannot publish directly to filesystem root".into(),
        ));
    }
    let vault_canon = vault_root.canonicalize()?;
    let jasper_dir = vault_canon.join(VAULT_CONFIG_DIR);
    if canon == jasper_dir || canon.starts_with(&jasper_dir) {
        return Err(VaultError::InvalidPath(
            "output directory cannot be inside .jasper".into(),
        ));
    }
    if canon == vault_canon {
        return Err(VaultError::InvalidPath(
            "output directory cannot be the vault root itself".into(),
        ));
    }
    Ok(canon)
}
