//! What trusting a community plugin pins on this device: its code AND the
//! permissions its manifest declares.
//!
//! `main.js` alone is not enough. `manifest.json` syncs like any other file,
//! and it decides how the same code runs: `jasper.permissions` is the ceiling
//! a worker plugin's token enforces, and without `runtime: "worker"` the code
//! is evaluated in the app page with full IPC.

use std::path::Path;

use super::plugins::{read_plugin_main, read_plugin_manifest, sha256_hex};
use crate::plugins::{JasperManifestMeta, PluginManifest};
use crate::{GlobalConfig, VaultError};

/// Trust holds only while the pinned and the live value are equal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PluginPin {
    /// SHA-256 of `main.js`.
    pub main_hash: String,
    /// [`permissions_digest`] of the manifest. `None` = it declares nothing,
    /// which is also what a pin stored before this field existed says: such a
    /// plugin is asked about once if it does declare something.
    pub permissions: Option<String>,
}

impl PluginPin {
    pub fn of(main: &[u8], manifest: &PluginManifest) -> Self {
        Self {
            main_hash: sha256_hex(main),
            permissions: permissions_digest(manifest),
        }
    }

    /// The plugin as it is on disk now.
    pub fn live(root: &Path, plugin_id: &str) -> Result<Self, VaultError> {
        let main = read_plugin_main(root, plugin_id)?;
        Ok(Self::of(&main, &read_plugin_manifest(root, plugin_id)?))
    }

    /// The pin for `plugin_id`, or `None` when the id is not trusted (or the
    /// entry is a legacy one without a code hash, which fails closed).
    pub fn stored(cfg: &GlobalConfig, vault_id: &str, plugin_id: &str) -> Option<Self> {
        if cfg.restricted(vault_id) || !cfg.approved_plugins.get(vault_id)?.contains(plugin_id) {
            return None;
        }
        Some(Self {
            main_hash: cfg
                .trusted_plugin_hashes
                .get(vault_id)?
                .get(plugin_id)?
                .clone(),
            permissions: cfg
                .trusted_plugin_permissions
                .get(vault_id)
                .and_then(|map| map.get(plugin_id))
                .cloned(),
        })
    }

    pub fn store(self, cfg: &mut GlobalConfig, vault_id: &str, plugin_id: &str) {
        cfg.approved_plugins
            .entry(vault_id.to_owned())
            .or_default()
            .insert(plugin_id.to_owned());
        cfg.trusted_plugin_hashes
            .entry(vault_id.to_owned())
            .or_default()
            .insert(plugin_id.to_owned(), self.main_hash);
        let digests = cfg
            .trusted_plugin_permissions
            .entry(vault_id.to_owned())
            .or_default();
        match self.permissions {
            Some(digest) => digests.insert(plugin_id.to_owned(), digest),
            // An older version's digest must not outlive it.
            None => digests.remove(plugin_id),
        };
    }

    pub fn forget(cfg: &mut GlobalConfig, vault_id: &str, plugin_id: &str) {
        if let Some(set) = cfg.approved_plugins.get_mut(vault_id) {
            set.remove(plugin_id);
        }
        if let Some(map) = cfg.trusted_plugin_hashes.get_mut(vault_id) {
            map.remove(plugin_id);
        }
        if let Some(map) = cfg.trusted_plugin_permissions.get_mut(vault_id) {
            map.remove(plugin_id);
        }
    }
}

pub(crate) fn is_worker(manifest: &PluginManifest) -> bool {
    manifest
        .jasper
        .as_ref()
        .is_some_and(|j| j.runtime == "worker")
}

/// Order, case, blanks and repeats do not change what a list allows
/// (`plugin_tokens.rs`), so they must not ask the user again.
fn canonical(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = list
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// SHA-256 over the runtime and the declared permissions, or `None` for a
/// manifest that declares neither (every plain Obsidian plugin).
pub(crate) fn permissions_digest(manifest: &PluginManifest) -> Option<String> {
    let JasperManifestMeta { permissions, .. } = manifest.jasper.as_ref()?;
    let worker = is_worker(manifest);
    let net = canonical(&permissions.net);
    let exec = canonical(&permissions.exec);
    let fs = canonical(&permissions.fs);
    if !worker && net.is_empty() && exec.is_empty() && fs.is_empty() {
        return None;
    }
    // JSON keeps the lists apart: `net: [a]` and `exec: [a]` must differ.
    let text = serde_json::json!({ "worker": worker, "net": net, "exec": exec, "fs": fs });
    Some(sha256_hex(text.to_string().as_bytes()))
}
