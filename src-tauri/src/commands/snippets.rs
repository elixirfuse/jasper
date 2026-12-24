//! Tauri commands for CSS snippets (see `crate::snippets` for the security
//! model). Every enable/trust change emits `vault://snippets-changed` so all
//! windows (main + floating pop-outs) re-apply from the same source of truth.

use crate::session::{Session, VaultSession};
use std::collections::BTreeSet;
use std::path::Path;

use serde::Serialize;
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

use super::helpers::{jasper_job, with_root};
use crate::snippets::{
    load_enabled, read_snippet, save_enabled, scan_snippets, snippets_dir, valid_snippet_name,
};
use crate::{GlobalConfig, VaultError};

#[derive(Debug, Serialize)]
pub struct SnippetView {
    pub name: String,
    pub size: u64,
    /// Enabled in the synced `.jasper/snippets.json`.
    pub enabled: bool,
    /// Opted in on THIS device (per-device `jasper.json`). Applied only when
    /// both `enabled` and `trusted`.
    pub trusted: bool,
}

fn trusted_set(cfg: &GlobalConfig, vault_id: Option<&str>) -> BTreeSet<String> {
    vault_id
        .and_then(|v| cfg.trusted_snippets.get(v))
        .cloned()
        .unwrap_or_default()
}

#[tauri::command]
pub async fn list_css_snippets(state: Session) -> Result<Vec<SnippetView>, VaultError> {
    crate::commands::helpers::blocking(move || {
        if super::restricted::unrestricted(&state).is_err() {
            return Ok(Vec::new());
        }
        let trusted = {
            let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            trusted_set(&cfg, state.active_vault_id().as_deref())
        };
        with_root(&state, |root| {
            let enabled: BTreeSet<String> = load_enabled(root).into_iter().collect();
            Ok(scan_snippets(root)
                .into_iter()
                .map(|s| SnippetView {
                    enabled: enabled.contains(&s.name),
                    trusted: trusted.contains(&s.name),
                    name: s.name,
                    size: s.size,
                })
                .collect())
        })
    })
    .await
}

/// CSS for one snippet. Fail-closed: refused unless the snippet is both
/// enabled (synced) and trusted on this device, so the frontend cannot be
/// tricked into injecting a synced-but-unapproved snippet.
#[tauri::command]
pub async fn read_css_snippet(state: Session, name: String) -> Result<String, VaultError> {
    crate::commands::helpers::blocking(move || {
        let (root, id) = super::restricted::unrestricted(&state)?;
        let trusted = {
            let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            trusted_set(&cfg, Some(&id))
        };
        if !trusted.contains(&name) || !load_enabled(&root).contains(&name) {
            return Err(VaultError::InvalidPath(format!(
                "snippet {name} is not enabled and trusted on this device"
            )));
        }
        read_snippet(&root, &name)
    })
    .await
}

/// Toggle a snippet. Turning it on is the explicit per-device opt-in, so it
/// also records trust; turning it off leaves trust in place (re-enabling a
/// snippet you already approved on this device needs no second prompt).
#[tauri::command]
pub async fn set_css_snippet_enabled(
    app: AppHandle,
    state: Session,
    name: String,
    enabled: bool,
) -> Result<(), VaultError> {
    if !valid_snippet_name(&name) {
        return Err(VaultError::InvalidPath(format!(
            "invalid snippet name: {name}"
        )));
    }
    crate::commands::helpers::blocking(move || {
        let (_, vault_id) = super::restricted::unrestricted(&state)?;
        toggle_enabled(&state, name.clone(), enabled)?;
        if enabled {
            {
                let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
                cfg.trusted_snippets
                    .entry(vault_id)
                    .or_default()
                    .insert(name);
            }
            crate::config::persist(&app, &state.config)
                .map_err(|e| VaultError::Io(e.to_string()))?;
        }
        let _ = crate::session::emit_to_session(&app, &state.label, "vault://snippets-changed", ());
        Ok(())
    })
    .await
}

/// Add `name` to (or drop it from) the synced enabled list. The load, edit
/// and save are ONE mutation-worker job: this is a delta, so two toggles that
/// overlapped (two windows of one vault) each loaded the same list and the
/// second save dropped the first one's snippet.
fn toggle_enabled(state: &VaultSession, name: String, enabled: bool) -> Result<(), VaultError> {
    jasper_job(state, move |root| {
        let mut list = load_enabled(root);
        list.retain(|n| n != &name);
        if enabled {
            list.push(name);
        }
        save_enabled(root, &list).map_err(|e| VaultError::Io(e.to_string()))
    })
}

/// Open `.jasper/snippets/` in the OS file manager, creating it if absent.
#[tauri::command]
pub fn open_snippets_folder(app: AppHandle, state: Session) -> Result<(), VaultError> {
    with_root(&state, |root| {
        let rel = snippets_dir(Path::new(""));
        let dir = crate::security::app_folder_to_open(root, &rel.to_string_lossy())?;
        app.opener()
            .open_path(dir.to_string_lossy().to_string(), None::<&str>)
            .map_err(|e| VaultError::Io(e.to_string()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    #[test]
    fn snippet_toggles_run_as_whole_jobs_on_the_mutation_worker() {
        // Two toggles for different snippets must both survive. That holds
        // only if each load-edit-save is one worker job: run inline, both
        // would load the list at once and the second save would drop the
        // first name. The proof is that nothing touches disk while the
        // worker is busy with another job.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let session = Arc::new(VaultSession::new("main", Default::default()));
        session.publish_identity(crate::VaultIdentity {
            root: root.clone(),
            token: "tok".into(),
            id: "v".into(),
            case_insensitive: false,
        });
        *session.mutator.lock().unwrap() = Some(crate::FsioWorker::spawn());
        let handle = session.mutator.lock().unwrap().as_ref().unwrap().handle();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let blocker = std::thread::spawn(move || {
            handle.submit(move || {
                let _ = entered_tx.send(());
                let _ = release_rx.recv();
                Ok(())
            })
        });
        entered_rx.recv().unwrap();

        let toggles: Vec<_> = ["one", "two"]
            .into_iter()
            .map(|name| {
                let session = Arc::clone(&session);
                std::thread::spawn(move || toggle_enabled(&session, name.to_owned(), true))
            })
            .collect();
        std::thread::sleep(Duration::from_millis(150));
        assert!(
            load_enabled(&root).is_empty(),
            "a toggle wrote while another job held the worker"
        );

        release_tx.send(()).unwrap();
        blocker.join().unwrap().unwrap();
        for t in toggles {
            t.join().unwrap().unwrap();
        }
        let mut enabled = load_enabled(&root);
        enabled.sort();
        assert_eq!(enabled, ["one", "two"]);
    }
}
