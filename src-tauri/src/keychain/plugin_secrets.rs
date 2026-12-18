//! Obsidian's `app.secretStorage` for community plugins: vault-scoped secrets
//! in the OS credential store, under `plugin-secret.<vault id>.<secret id>`.
//!
//! This is the ONE place a stored value goes back to the webview, so the scope
//! is structural, not a filter on a caller-supplied name:
//! - The vault id comes from the calling window's Rust `Session`, never JS.
//! - Every name read is rebuilt from that vault's prefix plus a secret id
//!   that passed [`validate_secret_id`] (no dots), so `import.*`, `sync.*`,
//!   user-added Keychain entries and other vaults' plugin secrets are never
//!   asked for, whatever the name index contains.
//! - Secrets are shared by every trusted plugin in the vault (Obsidian's
//!   contract: plugins link to a secret the user named once). Plugins share
//!   one webview origin, so per-plugin isolation could not be enforced anyway.
//!
//! The names live in the shared `keychain.json` index (it is the only way to
//! enumerate the OS store), so they also show in Settings > Keychain, which
//! can delete them. `keychain_set` refuses the `plugin-secret.` prefix so a
//! script cannot write into another vault's secrets through it.

use super::{KeychainError, SecretBackend};
use std::collections::BTreeMap;
use std::path::Path;

pub const PREFIX: &str = "plugin-secret.";
/// Obsidian's id rule is lowercase alphanumerics and dashes; Copilot caps its
/// ids at 64, which is the longest a corpus plugin writes.
pub const MAX_ID_LEN: usize = 64;
/// Registry ids are 16 hex digits (`new_vault_id`, Obsidian's format).
const MAX_VAULT_ID_LEN: usize = 32;

/// Read access to the OS store, separate from [`SecretBackend`] so tests can
/// record every name that is asked for.
pub trait SecretReader {
    fn get(&self, name: &str) -> Result<Option<String>, KeychainError>;
}

impl SecretReader for super::OsBackend {
    fn get(&self, name: &str) -> Result<Option<String>, KeychainError> {
        super::OsBackend::get(self, name)
    }
}

/// `[a-z0-9-]{1,64}`.
pub fn validate_secret_id(id: &str) -> Result<(), KeychainError> {
    let ok = !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(KeychainError::InvalidName(format!(
            "secret ids are 1-{MAX_ID_LEN} lowercase letters, digits or '-'"
        )))
    }
}

/// `plugin-secret.<vault id>.`, for a vault id of ASCII alphanumerics only, so
/// one vault's prefix can never be a prefix of another's or contain a dot.
pub fn vault_prefix(vault_id: &str) -> Result<String, KeychainError> {
    let ok = !vault_id.is_empty()
        && vault_id.len() <= MAX_VAULT_ID_LEN
        && vault_id.bytes().all(|b| b.is_ascii_alphanumeric());
    if !ok {
        return Err(KeychainError::InvalidName("unsupported vault id".into()));
    }
    Ok(format!("{PREFIX}{vault_id}."))
}

pub fn entry_name(vault_id: &str, id: &str) -> Result<String, KeychainError> {
    validate_secret_id(id)?;
    Ok(format!("{}{id}", vault_prefix(vault_id)?))
}

/// Every plugin secret of `vault_id`, by secret id. A name whose OS entry is
/// gone (deleted from outside Jasper) is skipped.
pub fn load(
    reader: &dyn SecretReader,
    index: &Path,
    vault_id: &str,
) -> Result<BTreeMap<String, String>, KeychainError> {
    let prefix = vault_prefix(vault_id)?;
    let mut out = BTreeMap::new();
    for name in super::read_index(index) {
        let Some(id) = name.strip_prefix(&prefix) else {
            continue;
        };
        // Rebuilt rather than reusing `name`: what is read is always this
        // vault's prefix plus a validated id.
        let Ok(rebuilt) = entry_name(vault_id, id) else {
            continue;
        };
        if let Some(value) = reader.get(&rebuilt)? {
            out.insert(id.to_owned(), value);
        }
    }
    Ok(out)
}

/// Store `value` under the vault's `id`; an empty value deletes the secret
/// (Obsidian plugins clear a secret by writing `""`).
pub fn set(
    backend: &dyn SecretBackend,
    index: &Path,
    vault_id: &str,
    id: &str,
    value: &str,
) -> Result<(), KeychainError> {
    let name = entry_name(vault_id, id)?;
    if value.is_empty() {
        super::delete(backend, index, &name)
    } else {
        super::set(backend, index, &name, value)
    }
}

#[cfg(test)]
#[path = "plugin_secrets_tests.rs"]
mod tests;
