//! Capability token commands for isolated Worker-runtime Jasper plugins.

use std::path::Path;

use super::plugin_pin::{is_worker, PluginPin};
use super::plugins::{read_plugin_main, read_plugin_manifest};
use crate::plugins::JasperManifestPermissions;
use crate::session::{Session, VaultSession};
use crate::{GlobalConfig, VaultError};

/// The permissions a worker plugin's token may carry: what its manifest
/// declares, and only while that is what the user approved.
fn approved_worker_permissions(
    cfg: &GlobalConfig,
    root: &Path,
    vault_id: &str,
    plugin_id: &str,
) -> Result<JasperManifestPermissions, VaultError> {
    let Some(pinned) = PluginPin::stored(cfg, vault_id, plugin_id) else {
        return Err(VaultError::InvalidPath(
            "worker token requires a trusted plugin".into(),
        ));
    };
    let manifest = read_plugin_manifest(root, plugin_id)?;
    if PluginPin::of(&read_plugin_main(root, plugin_id)?, &manifest) != pinned {
        return Err(VaultError::InvalidPath(
            "plugin changed since it was trusted".into(),
        ));
    }
    if !is_worker(&manifest) {
        return Err(VaultError::InvalidPath(
            "plugin manifest runtime must be \"worker\"".into(),
        ));
    }
    Ok(manifest.jasper.unwrap_or_default().permissions)
}

/// Mint a session-scoped capability token for a trusted plugin whose manifest
/// declares `"jasper": { "runtime": "worker" }`. Fails closed otherwise.
#[tauri::command]
pub async fn plugin_mint_worker_token(
    state: Session,
    plugin_id: String,
) -> Result<String, VaultError> {
    super::helpers::blocking(move || {
        let (vault_root, vault_id) = super::restricted::unrestricted(&state)?;
        // Snapshot config so the lock isn't held across file IO.
        let cfg = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let permissions = approved_worker_permissions(&cfg, &vault_root, &vault_id, &plugin_id)?;
        super::restricted::check_approval(&state, &cfg, &vault_id, &plugin_id)?;
        Ok(state.plugin_tokens().mint(&plugin_id, permissions))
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
    // This covers HTTP, filesystem handles and processes, including page plugins.
    super::restricted::unrestricted(state)?;
    let Some(tok) = worker_token else {
        return Ok(None);
    };
    state
        .plugin_tokens()
        .get(tok)
        .map(Some)
        .ok_or_else(|| VaultError::InvalidPath("invalid or revoked worker capability token".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::{plugins_dir, MANIFEST_FILE};

    #[test]
    fn a_worker_token_carries_only_the_approved_permissions() {
        let vault = tempfile::tempdir().unwrap();
        let root = vault.path().canonicalize().unwrap();
        let dir = plugins_dir(&root).join("w");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("main.js"), "1").unwrap();
        let text =
            r#"{"id":"w","name":"W","jasper":{"runtime":"worker","permissions":{"exec":["git"]}}}"#;
        let write = |text: &str| std::fs::write(dir.join(MANIFEST_FILE), text).unwrap();
        write(text);

        let mut cfg = GlobalConfig::default();
        cfg.unrestricted_vaults.insert("v1".into());
        assert!(approved_worker_permissions(&cfg, &root, "v1", "w").is_err());
        PluginPin::live(&root, "w")
            .unwrap()
            .store(&mut cfg, "v1", "w");
        let granted = approved_worker_permissions(&cfg, &root, "v1", "w").unwrap();
        assert_eq!(granted.exec, ["git"]);
        std::fs::write(dir.join("main.js"), "2").unwrap();
        assert!(approved_worker_permissions(&cfg, &root, "v1", "w").is_err());
        std::fs::write(dir.join("main.js"), "1").unwrap();

        write(&text.replace("git", "bash"));
        assert!(approved_worker_permissions(&cfg, &root, "v1", "w").is_err());

        // Trusted, but not a worker: no token.
        write(r#"{"id":"w","name":"W"}"#);
        PluginPin::live(&root, "w")
            .unwrap()
            .store(&mut cfg, "v1", "w");
        assert!(approved_worker_permissions(&cfg, &root, "v1", "w").is_err());
    }
}
