//! `trust_plugin`: let a community plugin's `main.js` run on this device.
//!
//! Plugins share the window's IPC, so any enabled plugin can call this
//! command. The go-ahead therefore comes from a native dialog, worded here
//! from what is on disk, that page script can neither click nor reword
//! (`docs/adr/0003-plugin-permissions.md`). The page can ask and can revoke;
//! it can never grant.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use jasper_core::security::single_line_display;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use super::plugins::{active_vault_for, pinned_hash, read_plugin_main, sha256_hex};
use crate::plugin_catalog::compat::{self, Compat};
use crate::plugins::{load_manifest, plugins_dir, PluginManifest, MANIFEST_FILE};
use crate::session::Session;
use crate::{GlobalConfig, SettingsError};

/// Longest plugin-supplied text shown in the dialog.
const MAX_SHOWN: usize = 80;

/// One trust dialog at a time: a plugin must not be able to stack them.
static PROMPT: Mutex<()> = Mutex::new(());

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
/// reword the dialog around it.
fn shown(text: &str) -> String {
    let line = single_line_display(text);
    if line.chars().count() <= MAX_SHOWN {
        return line;
    }
    let cut: String = line.chars().take(MAX_SHOWN).collect();
    format!("{cut}…")
}

fn trust_message(
    manifest: &PluginManifest,
    hash: &str,
    changed: bool,
    compat: &Compat,
    connect: &[String],
    exec_grants: &[String],
) -> String {
    let author = shown(&manifest.author);
    let by = if author.is_empty() {
        String::new()
    } else {
        format!(" by {author}")
    };
    let ask = if changed {
        "This plugin's code changed since you trusted it. Trust the new version?"
    } else {
        "Its code will run inside Jasper."
    };
    let mut out = format!(
        "{ask}\n\nName: {}{by}\nID: {}\nVersion: {}\nCode (SHA-256): {}…\n\n\
         A community plugin can read and change everything in your vault, and \
         can connect to the internet.",
        shown(&manifest.name),
        shown(&manifest.id),
        shown(&manifest.version),
        &hash[..12],
    );
    let mut limits = Vec::new();
    if compat.desktop_only {
        limits.push("its author marks it desktop-only".to_owned());
    }
    if !compat.unsupported_modules.is_empty() {
        limits.push(format!(
            "it asks for {}",
            shown(&compat.unsupported_modules.join(", "))
        ));
    }
    if !limits.is_empty() {
        out.push_str(&format!(
            "\n\nIt may not fully work in Jasper: {}.",
            limits.join("; ")
        ));
    }
    if let Some(jasper) = &manifest.jasper {
        let mut declared = Vec::new();
        if jasper.runtime == "worker" {
            declared.push("runs in an isolated worker".to_owned());
        }
        if !jasper.permissions.net.is_empty() {
            declared.push(format!(
                "net: {}",
                shown(&jasper.permissions.net.join(", "))
            ));
        }
        if !jasper.permissions.exec.is_empty() {
            declared.push(format!(
                "exec: {}",
                shown(&jasper.permissions.exec.join(", "))
            ));
        }
        if !jasper.permissions.fs.is_empty() {
            declared.push(format!("fs: {}", shown(&jasper.permissions.fs.join(", "))));
        }
        if !declared.is_empty() {
            out.push_str(&format!(
                "\n\nDeclared Jasper permissions: {}.",
                declared.join("; ")
            ));
        }
    }
    if !connect.is_empty() {
        out.push_str(&format!(
            "\n\nIt keeps your permission to connect to: {}.",
            shown(&connect.join(", "))
        ));
    }
    if !exec_grants.is_empty() {
        out.push_str(&format!(
            "\n\nIt keeps your permission to run: {}.",
            shown(&exec_grants.join(", "))
        ));
    }
    out.push_str("\n\nContinue only if you chose to enable it.");
    out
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
    confirm: impl FnOnce(&str) -> bool,
) -> Result<bool, SettingsError> {
    let open_root = || {
        vault().ok_or_else(|| SettingsError::Io("vault id does not match the open vault".into()))
    };
    let read = |root: &Path| {
        read_plugin_main(root, plugin_id).map_err(|e| SettingsError::Io(e.to_string()))
    };

    let root = open_root()?;
    let main = read(&root)?;
    let hash = sha256_hex(&main);
    verify_expected_hash(&hash, expected_hash)?;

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
            pinned_hash(&cfg, vault_id, plugin_id).cloned(),
            connect,
            exec_grants,
        )
    };
    // Switching a trusted plugin off and on again grants nothing new.
    if pinned.as_deref() == Some(hash.as_str()) {
        return Ok(true);
    }

    let manifest = load_manifest(&plugins_dir(&root).join(plugin_id).join(MANIFEST_FILE))
        .map_err(|e| SettingsError::Io(e.to_string()))?;
    // The folder is what gets trusted, so the dialog must not name another id.
    if manifest.id != plugin_id {
        return Err(SettingsError::Io(
            "plugin manifest id does not match its folder".into(),
        ));
    }
    let compat = compat::scan(&main, manifest.is_desktop_only);
    let message = trust_message(
        &manifest,
        &hash,
        pinned.is_some(),
        &compat,
        &connect,
        &exec_grants,
    );
    if !confirm(&message) {
        return Ok(false);
    }

    // The dialog can stay open for minutes: pin only what it described.
    if open_root()? != root {
        return Err(SettingsError::Io("the vault was switched".into()));
    }
    verify_expected_hash(&sha256_hex(&read(&root)?), Some(&hash))?;

    let mut cfg = config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.trusted_plugins
        .entry(vault_id.to_owned())
        .or_default()
        .insert(plugin_id.to_owned());
    cfg.trusted_plugin_hashes
        .entry(vault_id.to_owned())
        .or_default()
        .insert(plugin_id.to_owned(), hash);
    Ok(true)
}

/// Ask the user to trust `plugin_id` in the open vault, pin its `main.js`
/// SHA-256 digest and persist the global config. `Ok(false)` when they
/// decline. Fails unless `expected_hash` is the live hash.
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
        let trusted = trust_with(
            &state.config,
            || active_vault_for(&state, &vault_id),
            &vault_id,
            &plugin_id,
            expected_hash.as_deref(),
            |message| {
                let mut dialog = app
                    .dialog()
                    .message(message)
                    .title("Trust this plugin?")
                    .kind(MessageDialogKind::Warning)
                    .buttons(MessageDialogButtons::OkCancelCustom(
                        "Trust Plugin".into(),
                        "Cancel".into(),
                    ));
                if let Some(window) = app.get_webview_window(&state.label) {
                    dialog = dialog.parent(&window);
                }
                dialog.blocking_show()
            },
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
