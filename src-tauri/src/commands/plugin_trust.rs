//! `trust_plugin`: let a community plugin's `main.js` run on this device.
//!
//! Every new approval, including a change of code or permissions, needs
//! an isolated Rust-owned dialog window (`plugin-trust-*` loading static
//! `trust-prompt.html`). Plugins share the main window's IPC, so the prompt
//! lives in its own restricted webview with data and wording built in Rust and
//! authenticated by a per-prompt CSPRNG token (`docs/PLUGIN_PERMISSIONS.md`).

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{mpsc, Mutex};
use std::time::Duration;

use jasper_core::security::single_line_display;
use serde::Serialize;
use tauri::{AppHandle, LogicalSize, Manager, WebviewUrl, WebviewWindowBuilder};

use super::plugin_pin::{is_worker, PluginPin};
use super::plugins::{active_vault_for, read_plugin_main, read_plugin_manifest};
use crate::plugin_catalog::compat;
use crate::plugin_catalog::permissions::{self, PermissionItem, RiskLevel};
use crate::plugins::PluginManifest;
use crate::session::Session;
use crate::{GlobalConfig, SettingsError, VaultError};

/// Window label prefix for isolated plugin trust prompt windows.
#[allow(dead_code)]
pub(crate) const TRUST_PROMPT_PREFIX: &str = "plugin-trust-";

/// Longest plugin-supplied text shown in the dialog.
const MAX_SHOWN: usize = 80;
const PROMPT_WIDTH: f64 = 520.0;
const PROMPT_MIN_HEIGHT: f64 = 340.0;
const PROMPT_MAX_HEIGHT: f64 = 680.0;
const PROMPT_DEFAULT_HEIGHT: f64 = 520.0;
const BUILTIN_THEMES: &[&str] = &["jasper", "slate", "obsidian", "shadcn"];

/// One trust dialog at a time: a plugin must not be able to stack them.
static PROMPT: Mutex<()> = Mutex::new(());
static ACTIVE_PROMPT: Mutex<Option<ActivePrompt>> = Mutex::new(None);

#[derive(Debug, Clone, Serialize)]
pub struct TrustPromptPayload {
    pub token: String,
    pub vault_path: String,
    pub plugin_name: String,
    pub plugin_id: String,
    pub plugin_version: String,
    pub plugin_author: String,
    pub code_hash_short: String,
    pub prev_hash_short: Option<String>,
    /// Trusted before, and `code_changed` or `permissions_changed` since.
    pub changed: bool,
    pub code_changed: bool,
    pub permissions_changed: bool,
    pub risk_level: RiskLevel,
    pub permissions: Vec<PermissionItem>,
    pub theme_mode: String,
    pub css_theme: String,
    pub accent_color: Option<String>,
}

struct ActivePrompt {
    label: String,
    owner_label: String,
    token: String,
    payload: TrustPromptPayload,
    tx: mpsc::Sender<bool>,
}

#[derive(Debug, Clone)]
struct ThemeContext {
    theme_mode: String,
    css_theme: String,
    accent_color: Option<String>,
}

impl Default for ThemeContext {
    fn default() -> Self {
        Self {
            theme_mode: "system".to_owned(),
            css_theme: "jasper".to_owned(),
            accent_color: None,
        }
    }
}

/// Trust pins the hash the user reviewed, so one must be given: with none,
/// trust would pin whatever `main.js` holds at the moment of the call.
fn verify_expected_hash(live: &str, expected: Option<&str>) -> Result<(), SettingsError> {
    match expected {
        Some(exp) if exp == live => Ok(()),
        Some(_) => Err(SettingsError::Io(
            "plugin main.js changed since review".to_string(),
        )),
        None => Err(SettingsError::Io(
            "plugin trust needs the reviewed main.js hash".to_string(),
        )),
    }
}

/// Manifest text is the plugin's own: one plain, short line, so it cannot
/// spoof extra lines or BiDi-reorder the dialog.
fn shown(text: &str) -> String {
    let line = single_line_display(text);
    if line.chars().count() <= MAX_SHOWN {
        return line;
    }
    let cut: String = line.chars().take(MAX_SHOWN).collect();
    format!("{cut}…")
}

fn short_hash(hash: &str) -> String {
    hash.chars().take(12).collect()
}

fn valid_hex_accent(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    let hex = s.strip_prefix('#')?;
    if (3..=8).contains(&hex.len()) && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(s.to_owned())
    } else {
        None
    }
}

fn theme_context(
    cfg: &GlobalConfig,
    vault_cfg: &serde_json::Map<String, serde_json::Value>,
) -> ThemeContext {
    let theme_mode = match cfg.theme.as_str() {
        "light" | "dark" | "system" => cfg.theme.clone(),
        _ => "system".to_owned(),
    };
    let css_theme = if BUILTIN_THEMES.contains(&cfg.css_theme.as_str()) {
        cfg.css_theme.clone()
    } else {
        "jasper".to_owned()
    };
    let accent_color = valid_hex_accent(vault_cfg.get("accent_color").and_then(|v| v.as_str()));
    ThemeContext {
        theme_mode,
        css_theme,
        accent_color,
    }
}

/// The pin is a digest, so the card can name the new permissions but not the
/// old ones. The wording also has to hold for a pin from before permissions
/// were recorded, where nothing may have changed.
fn permissions_changed_item(manifest: &PluginManifest) -> PermissionItem {
    let mut details = vec![if is_worker(manifest) {
        "runs in: isolated worker".to_owned()
    } else {
        "runs in: main app page, not isolated".to_owned()
    }];
    let declared = manifest.jasper.clone().unwrap_or_default().permissions;
    for (kind, list) in [
        ("net", declared.net),
        ("exec", declared.exec),
        ("fs", declared.fs),
    ] {
        details.extend(
            list.iter()
                .map(|entry| permissions::sanitize_detail(&format!("{kind}: {entry}"))),
        );
    }
    let more_count = details.len().saturating_sub(12);
    details.truncate(12);
    PermissionItem {
        id: "permissions_changed".to_owned(),
        icon: "refresh-cw".to_owned(),
        severity: RiskLevel::High,
        title: "Declared permissions changed".to_owned(),
        summary: "What this plugin declares in its manifest is not what was approved on this \
                  device. If you trust it, it gets the following:"
            .to_owned(),
        details,
        more_count,
        note: None,
        full_access: false,
    }
}

/// Whether a saved program permission (`ResolvedProgram::grant_key`) is for a
/// shell or interpreter. The key can end in ` (started as zsh)` or
/// ` (full access)`. Only those endings are cut off: a folder can hold ` (`
/// too (`C:\Program Files (x86)`).
fn grants_full_access(grant: &str) -> bool {
    if grant.ends_with(" (full access)") {
        return true;
    }
    let started_as = grant
        .strip_suffix(')')
        .and_then(|g| g.rsplit_once(" (started as "));
    match started_as {
        Some((path, name)) => {
            permissions::is_shell_or_agent(path) || permissions::is_shell_or_agent(name)
        }
        None => permissions::is_shell_or_agent(grant),
    }
}

fn build_prompt_payload(
    manifest: &PluginManifest,
    live: &PluginPin,
    pinned: Option<&PluginPin>,
    mut items: Vec<PermissionItem>,
    connect: &[String],
    exec_grants: &[String],
    theme: ThemeContext,
) -> TrustPromptPayload {
    let changed = pinned.is_some();
    let code_changed = pinned.is_some_and(|p| p.main_hash != live.main_hash);
    let permissions_changed = pinned.is_some_and(|p| p.permissions != live.permissions);
    let prev_short = pinned.map(|p| short_hash(&p.main_hash));
    let curr_short = short_hash(&live.main_hash);

    let has_elevated = items.iter().any(|i| i.severity != RiskLevel::Low);
    if code_changed && !has_elevated {
        let mut details = Vec::new();
        if let Some(prev) = &prev_short {
            details.push(format!("Previous: {prev}…"));
        }
        details.push(format!("Current: {curr_short}…"));
        items.push(PermissionItem {
            id: "code_changed".to_owned(),
            icon: "refresh-cw".to_owned(),
            severity: RiskLevel::High,
            title: "Plugin code changed".to_owned(),
            summary:
                "This plugin's code changed since you last trusted it. No unusual system or \
                      network APIs were detected, but you should confirm this update came from you."
                    .to_owned(),
            details,
            more_count: 0,
            note: None,
            full_access: false,
        });
    }

    if items.is_empty() {
        items.push(PermissionItem {
            id: "page_access".into(),
            icon: "shield-alert".into(),
            severity: RiskLevel::Medium,
            title: "Runs inside Jasper".into(),
            summary: "This plugin can read and change your vault, access plugin secrets and contact the internet. Only approve code you trust.".into(),
            details: Vec::new(), more_count: 0, note: None, full_access: false,
        });
    }

    if permissions_changed {
        // First: it is the reason for the question (the sort below is stable).
        items.insert(0, permissions_changed_item(manifest));
    }

    if !exec_grants.is_empty() {
        let mut seen = BTreeSet::new();
        for program in exec_grants {
            let clean = permissions::sanitize_detail(program);
            if !clean.is_empty() {
                seen.insert(clean);
            }
        }
        let total = seen.len();
        let details: Vec<String> = seen.into_iter().take(12).collect();
        let more_count = total.saturating_sub(details.len());
        items.push(PermissionItem {
            id: "kept_exec_grants".to_owned(),
            icon: "terminal".to_owned(),
            severity: RiskLevel::High,
            title: "Kept program permissions".to_owned(),
            summary: "Approving keeps your earlier permission for this plugin to run these \
                      programs. You can revoke them in Settings."
                .to_owned(),
            details,
            more_count,
            note: None,
            full_access: exec_grants.iter().any(|g| grants_full_access(g)),
        });
    }

    if !connect.is_empty() {
        let mut seen = BTreeSet::new();
        for host in connect {
            let clean = permissions::sanitize_detail(host);
            if !clean.is_empty() {
                seen.insert(clean);
            }
        }
        let total = seen.len();
        let details: Vec<String> = seen.into_iter().take(12).collect();
        let more_count = total.saturating_sub(details.len());
        items.push(PermissionItem {
            id: "kept_connections".to_owned(),
            icon: "globe-lock".to_owned(),
            severity: RiskLevel::Medium,
            title: "Kept connection permissions".to_owned(),
            summary: "Approving keeps your earlier permission for this plugin to contact these \
                      hosts. You can revoke them in Settings."
                .to_owned(),
            details,
            more_count,
            note: None,
            full_access: false,
        });
    }

    items.sort_by_key(|i| std::cmp::Reverse(i.severity));
    let risk_level = items
        .iter()
        .map(|i| i.severity)
        .max()
        .unwrap_or(RiskLevel::Low);

    TrustPromptPayload {
        token: String::new(),
        vault_path: String::new(),
        plugin_name: shown(&manifest.name),
        plugin_id: shown(&manifest.id),
        plugin_version: shown(&manifest.version),
        plugin_author: shown(&manifest.author),
        code_hash_short: curr_short,
        prev_hash_short: prev_short,
        changed,
        code_changed,
        permissions_changed,
        risk_level,
        permissions: items,
        theme_mode: theme.theme_mode,
        css_theme: theme.css_theme,
        accent_color: theme.accent_color,
    }
}

fn random_hex<const N: usize>() -> Result<String, SettingsError> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|e| SettingsError::Io(e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn get_prompt_for(
    slot: &Mutex<Option<ActivePrompt>>,
    label: &str,
) -> Result<TrustPromptPayload, String> {
    let guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(active) if active.label == label => Ok(active.payload.clone()),
        _ => Err("no active trust prompt for this window".to_owned()),
    }
}

fn verify_prompt_token(
    slot: &Mutex<Option<ActivePrompt>>,
    label: &str,
    token: &str,
) -> Result<(), String> {
    let guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(active) if active.label == label && active.token == token => Ok(()),
        _ => Err("invalid trust prompt token".to_owned()),
    }
}

fn take_prompt_for(
    slot: &Mutex<Option<ActivePrompt>>,
    label: &str,
    token: &str,
) -> Result<ActivePrompt, String> {
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(active) if active.label == label && active.token == token => {
            Ok(guard.take().expect("checked Some"))
        }
        _ => Err("invalid trust prompt token".to_owned()),
    }
}

fn resolve_prompt_state(
    slot: &Mutex<Option<ActivePrompt>>,
    label: &str,
    token: &str,
    approved: bool,
) -> Result<(), String> {
    let active = take_prompt_for(slot, label, token)?;
    let _ = active.tx.send(approved);
    Ok(())
}

fn destroy_prompt_state(slot: &Mutex<Option<ActivePrompt>>, label: &str) -> bool {
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_some_and(|a| a.label == label) {
        if let Some(active) = guard.take() {
            let _ = active.tx.send(false);
        }
        return true;
    }
    false
}

/// Returns whether the plugin is trusted afterwards; `false` means the user
/// said no. `vault` gives the open vault's root and is asked again after the
/// dialog, as the window may have moved to another vault meanwhile.
fn trust_with(
    config: &Mutex<GlobalConfig>,
    vault: impl Fn() -> Option<PathBuf>,
    vault_id: &str,
    plugin_id: &str,
    expected_hash: Option<&str>,
    theme: ThemeContext,
    confirm: impl FnOnce(&TrustPromptPayload) -> bool,
) -> Result<bool, SettingsError> {
    let open_root = || {
        vault().ok_or_else(|| SettingsError::Io("vault id does not match the open vault".into()))
    };
    let io = |e: VaultError| SettingsError::Io(e.to_string());

    if config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .restricted(vault_id)
    {
        return Err(SettingsError::Io("Restricted mode is on".into()));
    }
    let root = open_root()?;
    let main = read_plugin_main(&root, plugin_id).map_err(io)?;
    let manifest = read_plugin_manifest(&root, plugin_id).map_err(io)?;
    let live = PluginPin::of(&main, &manifest);
    verify_expected_hash(&live.main_hash, expected_hash)?;

    let (pinned, connect, exec_grants) = {
        let cfg = config.lock().unwrap_or_else(|e| e.into_inner());
        let connect: Vec<String> = cfg
            .plugin_permissions
            .get(vault_id)
            .and_then(|saved| saved.connect.get(plugin_id))
            .map(|keys| keys.iter().cloned().collect())
            .unwrap_or_default();
        let exec_grants: Vec<String> = cfg
            .plugin_permissions
            .get(vault_id)
            .and_then(|saved| saved.exec.get(plugin_id))
            .map(|keys| keys.iter().cloned().collect())
            .unwrap_or_default();
        (
            PluginPin::stored(&cfg, vault_id, plugin_id),
            connect,
            exec_grants,
        )
    };
    // An exact, previously reviewed pin needs no second approval.
    if pinned.as_ref() == Some(&live) {
        return Ok(true);
    }

    let compat = compat::scan(&main, manifest.is_desktop_only);
    let report = permissions::analyze(&manifest, &main, &compat);
    // The scanner informs the decision. It can never grant trust.
    let mut payload = build_prompt_payload(
        &manifest,
        &live,
        pinned.as_ref(),
        report.items,
        &connect,
        &exec_grants,
        theme,
    );
    payload.vault_path = single_line_display(&root.to_string_lossy());
    if !confirm(&payload) {
        return Ok(false);
    }
    // The dialog can stay open for minutes: pin only what it described.
    if open_root()? != root {
        return Err(SettingsError::Io("the vault was switched".into()));
    }
    if PluginPin::live(&root, plugin_id).map_err(io)? != live {
        return Err(SettingsError::Io("plugin changed since review".into()));
    }

    let mut cfg = config.lock().unwrap_or_else(|e| e.into_inner());
    if cfg.restricted(vault_id) || PluginPin::stored(&cfg, vault_id, plugin_id) != pinned {
        return Err(SettingsError::Io(
            "plugin policy changed during review".into(),
        ));
    }
    live.store(&mut cfg, vault_id, plugin_id);
    Ok(true)
}

fn show_trust_prompt_window(
    app: &AppHandle,
    owner_label: &str,
    mut payload: TrustPromptPayload,
) -> bool {
    let (Ok(label_hex), Ok(token)) = (random_hex::<6>(), random_hex::<16>()) else {
        return false;
    };
    let label = format!("{TRUST_PROMPT_PREFIX}{label_hex}");
    payload.token = token.clone();
    let (tx, rx) = mpsc::channel();
    {
        let mut guard = ACTIVE_PROMPT.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(ActivePrompt {
            label: label.clone(),
            owner_label: owner_label.to_owned(),
            token,
            payload,
            tx,
        });
    }

    let build = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("trust-prompt.html".into()))
        .title("Plugin Permissions Review")
        .inner_size(PROMPT_WIDTH, PROMPT_DEFAULT_HEIGHT)
        .min_inner_size(440.0, PROMPT_MIN_HEIGHT)
        .max_inner_size(640.0, 760.0)
        .resizable(true)
        .minimizable(false)
        .maximizable(false)
        .center()
        .visible(false)
        .build();

    if let Err(e) = build {
        eprintln!("[plugin_trust] failed to open prompt window: {e:?}");
        destroy_prompt_state(&ACTIVE_PROMPT, &label);
        return false;
    }

    // Never leave the caller blocked on a hidden window if initial paint stalls.
    let app_for_timer = app.clone();
    let label_for_timer = label.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        let still_active = ACTIVE_PROMPT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|a| a.label == label_for_timer);
        if still_active {
            if let Some(win) = app_for_timer.get_webview_window(&label_for_timer) {
                let _ = win.show();
                let _ = win.set_focus();
            }
        }
    });

    rx.recv().unwrap_or(false)
}

/// Read the active prompt payload for the requesting `plugin-trust-*` webview.
#[tauri::command]
pub fn get_plugin_trust_prompt(webview: tauri::Webview) -> Result<TrustPromptPayload, String> {
    get_prompt_for(&ACTIVE_PROMPT, webview.label())
}

/// Size, center, show, and focus the prompt window once its DOM has rendered.
#[tauri::command]
pub fn ready_plugin_trust_prompt(
    app: AppHandle,
    webview: tauri::Webview,
    token: String,
    height: f64,
) -> Result<(), String> {
    verify_prompt_token(&ACTIVE_PROMPT, webview.label(), &token)?;
    let clamped = if height.is_finite() {
        height.clamp(PROMPT_MIN_HEIGHT, PROMPT_MAX_HEIGHT)
    } else {
        PROMPT_DEFAULT_HEIGHT
    };
    if let Some(win) = app.get_webview_window(webview.label()) {
        let _ = win.set_size(LogicalSize::new(PROMPT_WIDTH, clamped));
        let _ = win.center();
        let _ = win.show();
        let _ = win.set_focus();
    }
    Ok(())
}

/// Submit the user's trust decision from the isolated prompt window and close it.
#[tauri::command]
pub fn resolve_plugin_trust_prompt(
    app: AppHandle,
    webview: tauri::Webview,
    token: String,
    approved: bool,
) -> Result<(), String> {
    resolve_prompt_state(&ACTIVE_PROMPT, webview.label(), &token, approved)?;
    if let Some(win) = app.get_webview_window(webview.label()) {
        let _ = win.destroy();
    }
    Ok(())
}

/// Cancel an active prompt if its window was closed via OS chrome.
pub(crate) fn on_prompt_window_destroyed(label: &str) {
    if label.starts_with(TRUST_PROMPT_PREFIX) {
        destroy_prompt_state(&ACTIVE_PROMPT, label);
    }
}

/// Close any active trust prompt belonging to a vault window that is closing.
pub(crate) fn close_prompt_for_owner(app: &AppHandle, owner_label: &str) {
    let target = ACTIVE_PROMPT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|a| a.owner_label == owner_label)
        .map(|a| a.label.clone());
    if let Some(label) = target {
        destroy_prompt_state(&ACTIVE_PROMPT, &label);
        if let Some(win) = app.get_webview_window(&label) {
            let _ = win.destroy();
        }
    }
}

/// Ask in the isolated review window for every new or changed plugin pin.
/// `Ok(false)` when the user declines. Fails unless `expected_hash` is live.
#[tauri::command]
pub async fn trust_plugin(
    app: AppHandle,
    state: Session,
    vault_id: String,
    plugin_id: String,
    expected_hash: Option<String>,
) -> Result<bool, SettingsError> {
    crate::commands::helpers::blocking(move || {
        let Ok(_one_at_a_time) = PROMPT.try_lock() else {
            return Err(SettingsError::Io(
                "another plugin is waiting for your decision".into(),
            ));
        };
        let theme = {
            let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            let vcfg = state
                .active_vault_config
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            theme_context(&cfg, &vcfg)
        };
        let owner_label = state.label.clone();
        let token = state.session_token();
        let trusted = trust_with(
            &state.config,
            || {
                let root = active_vault_for(&state, &vault_id)?;
                (state.session_token() == token).then_some(root)
            },
            &vault_id,
            &plugin_id,
            expected_hash.as_deref(),
            theme,
            |payload| show_trust_prompt_window(&app, &owner_label, payload.clone()),
        )?;
        if trusted {
            crate::config::persist(&app, &state.config)?;
        }
        Ok(trusted)
    })
    .await
}

#[cfg(test)]
#[path = "plugin_trust_tests.rs"]
mod tests;
