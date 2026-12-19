//! Capability token commands for isolated Worker-runtime Jasper plugins.

use crate::commands::plugins::pinned_hash;
use crate::plugins::{load_manifest, plugins_dir, MANIFEST_FILE};
use crate::session::{Session, VaultSession};
use crate::VaultError;

/// Mint a session-scoped capability token for a trusted plugin whose manifest
/// declares `"jasper": { "runtime": "worker" }`. Fails closed otherwise.
#[tauri::command]
pub async fn plugin_mint_worker_token(
    state: Session,
    plugin_id: String,
) -> Result<String, VaultError> {
    super::helpers::blocking(move || {
        let (vault_root, vault_id) = state.root_and_id().ok_or(VaultError::NoVault)?;
        let is_trusted = {
            let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            pinned_hash(&cfg, &vault_id, &plugin_id).is_some()
        };
        if !is_trusted {
            return Err(VaultError::InvalidPath(
                "worker token requires a trusted plugin".into(),
            ));
        }
        let manifest_path = plugins_dir(&vault_root)
            .join(&plugin_id)
            .join(MANIFEST_FILE);
        let manifest = load_manifest(&manifest_path).map_err(|e| VaultError::Io(e.to_string()))?;
        if manifest.id != plugin_id {
            return Err(VaultError::InvalidPath(
                "plugin manifest id does not match folder".into(),
            ));
        }
        let Some(meta) = manifest.jasper else {
            return Err(VaultError::InvalidPath(
                "plugin manifest does not declare jasper runtime".into(),
            ));
        };
        if meta.runtime != "worker" {
            return Err(VaultError::InvalidPath(
                "plugin manifest runtime must be \"worker\"".into(),
            ));
        }
        Ok(state.plugin_tokens().mint(&plugin_id, meta.permissions))
    })
    .await
}

/// Revoke all Worker capability tokens for `plugin_id`.
#[tauri::command]
pub fn plugin_revoke_worker_token(state: Session, plugin_id: String) {
    state.plugin_tokens().revoke_plugin(&plugin_id);
}

/// Resolve an optional Worker token. When present, invalid/revoked tokens fail
/// closed immediately and valid tokens return the authoritative identity.
pub(super) fn resolve_worker_token(
    state: &VaultSession,
    worker_token: Option<&str>,
) -> Result<Option<crate::plugin_tokens::WorkerIdentity>, VaultError> {
    let Some(tok) = worker_token else {
        return Ok(None);
    };
    state
        .plugin_tokens()
        .get(tok)
        .map(Some)
        .ok_or_else(|| VaultError::InvalidPath("invalid or revoked worker capability token".into()))
}
