//! Settings > Keychain: named secrets (API keys, passwords) stored in the OS
//! credential store via the `keyring` crate (macOS Keychain, Windows
//! Credential Manager, Linux Secret Service).
//!
//! Security model:
//! - Values are WRITE-ONLY from the webview. There is deliberately no command
//!   that returns a stored value: community plugins run in the same webview
//!   as the settings UI, so a `get` command would hand every plugin every
//!   secret. The one exception is [`plugin_secrets`] (Obsidian's
//!   `app.secretStorage`): it reads only `plugin-secret.<vault id>.*` for the
//!   calling window's vault, with names it builds itself.
//! - The OS store cannot enumerate entries, so the secret NAMES (never the
//!   values) are kept in `<app_config_dir>/keychain.json`. That file is app
//!   data, not vault data, so a synced vault cannot plant entries.
//! - Names are restricted to a small charset and bounded, values are
//!   bounded, and the index is capped, so a misbehaving caller cannot grow
//!   the OS store or the index without limit.
//!
//! Ordering: `set` writes the OS store before the index and `delete` updates
//! the index only after the OS delete, so a crash between the two leaves at
//! worst an orphaned OS entry (re-adding the name overwrites it), never an
//! index entry pointing at nothing the user can't remove.

pub mod plugin_secrets;

use serde::Serialize;
use std::collections::BTreeSet;
use std::path::Path;

/// Room for `plugin-secret.<vault id>.<64-char secret id>`. The Settings
/// input still limits names a user types to 64.
pub const MAX_NAME_LEN: usize = 128;
pub const MAX_VALUE_LEN: usize = 8 * 1024;
pub const MAX_SECRETS: usize = 256;
/// Index file cap: names only, so 256 * ~70 bytes is far below this.
const MAX_INDEX_BYTES: u64 = 64 * 1024;

#[derive(Debug, thiserror::Error, Serialize, PartialEq, Eq)]
#[serde(tag = "code", content = "message")]
pub enum KeychainError {
    #[error("invalid secret name")]
    InvalidName(String),
    #[error("invalid secret value")]
    InvalidValue(String),
    #[error("too many secrets")]
    TooMany(String),
    #[error("credential store error: {0}")]
    Store(String),
    #[error("io error: {0}")]
    Io(String),
}

/// The OS store, abstracted so the index/validation logic is testable
/// without touching the developer's real keychain.
pub trait SecretBackend {
    fn set(&self, name: &str, value: &str) -> Result<(), KeychainError>;
    /// Deleting a name with no stored credential is not an error.
    fn delete(&self, name: &str) -> Result<(), KeychainError>;
}

/// `keyring`-backed store. `service` is the app identifier so entries are
/// grouped under Jasper in the OS keychain UI.
pub struct OsBackend {
    pub service: String,
}

impl SecretBackend for OsBackend {
    fn set(&self, name: &str, value: &str) -> Result<(), KeychainError> {
        keyring::Entry::new(&self.service, name)
            .and_then(|e| e.set_password(value))
            .map_err(|e| KeychainError::Store(e.to_string()))
    }

    fn delete(&self, name: &str) -> Result<(), KeychainError> {
        let entry = keyring::Entry::new(&self.service, name)
            .map_err(|e| KeychainError::Store(e.to_string()))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(KeychainError::Store(e.to_string())),
        }
    }
}

impl OsBackend {
    /// Read a stored value. RUST-SIDE ONLY: never expose this through a
    /// Tauri command (see the module's security model). Its one caller is
    /// `import_run`, which reads the fixed `import.<format>.token` name the
    /// import UI wrote, so the token never travels back to the webview.
    pub fn get(&self, name: &str) -> Result<Option<String>, KeychainError> {
        validate_name(name)?;
        let entry = keyring::Entry::new(&self.service, name)
            .map_err(|e| KeychainError::Store(e.to_string()))?;
        match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(KeychainError::Store(e.to_string())),
        }
    }
}

/// `[A-Za-z0-9._-]{1,64}`, not starting with `.`.
pub fn validate_name(name: &str) -> Result<(), KeychainError> {
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(KeychainError::InvalidName(format!(
            "use 1-{MAX_NAME_LEN} letters, digits, '.', '_' or '-'"
        )))
    }
}

fn validate_value(value: &str) -> Result<(), KeychainError> {
    if value.is_empty() || value.len() > MAX_VALUE_LEN || value.contains('\0') {
        return Err(KeychainError::InvalidValue(format!(
            "must be 1-{MAX_VALUE_LEN} bytes with no NUL"
        )));
    }
    Ok(())
}

/// Read the name index. Missing file = empty. Oversized, unparsable, or
/// invalid entries are dropped rather than trusted.
pub fn read_index(path: &Path) -> BTreeSet<String> {
    let Ok(meta) = std::fs::metadata(path) else {
        return BTreeSet::new();
    };
    if meta.len() > MAX_INDEX_BYTES {
        eprintln!("[keychain] index too large, ignoring");
        return BTreeSet::new();
    }
    let names: Vec<String> = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    names
        .into_iter()
        .filter(|n| validate_name(n).is_ok())
        .take(MAX_SECRETS)
        .collect()
}

fn write_index(path: &Path, names: &BTreeSet<String>) -> Result<(), KeychainError> {
    let list: Vec<&String> = names.iter().collect();
    let json = serde_json::to_string_pretty(&list).map_err(|e| KeychainError::Io(e.to_string()))?;
    crate::config::atomic_write_json(path, &json).map_err(|e| KeychainError::Io(e.to_string()))
}

/// Held across each read-change-write of the name index. Plugin secrets, import
/// tokens and sync passwords are stored from different threads and windows; two
/// at once would each write back a list without the other's name.
static INDEX_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn list(index: &Path) -> Vec<String> {
    read_index(index).into_iter().collect()
}

pub fn set(
    backend: &dyn SecretBackend,
    index: &Path,
    name: &str,
    value: &str,
) -> Result<(), KeychainError> {
    validate_name(name)?;
    validate_value(value)?;
    let _index = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut names = read_index(index);
    if !names.contains(name) && names.len() >= MAX_SECRETS {
        return Err(KeychainError::TooMany(format!("limit is {MAX_SECRETS}")));
    }
    backend.set(name, value)?;
    if names.insert(name.to_owned()) {
        write_index(index, &names)?;
    }
    Ok(())
}

pub fn delete(backend: &dyn SecretBackend, index: &Path, name: &str) -> Result<(), KeychainError> {
    validate_name(name)?;
    let _index = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    backend.delete(name)?;
    let mut names = read_index(index);
    if names.remove(name) {
        write_index(index, &names)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    struct MemBackend {
        store: RefCell<HashMap<String, String>>,
        fail: bool,
    }
    impl SecretBackend for MemBackend {
        fn set(&self, name: &str, value: &str) -> Result<(), KeychainError> {
            if self.fail {
                return Err(KeychainError::Store("locked".into()));
            }
            self.store.borrow_mut().insert(name.into(), value.into());
            Ok(())
        }
        fn delete(&self, name: &str) -> Result<(), KeychainError> {
            self.store.borrow_mut().remove(name);
            Ok(())
        }
    }

    /// Names two callers add at once (a plugin secret and an import token) must
    /// both stay in the index, or one can never be listed or removed again.
    #[test]
    fn concurrent_sets_all_reach_the_index() {
        struct Slow;
        impl SecretBackend for Slow {
            fn set(&self, _: &str, _: &str) -> Result<(), KeychainError> {
                std::thread::sleep(std::time::Duration::from_millis(20));
                Ok(())
            }
            fn delete(&self, _: &str) -> Result<(), KeychainError> {
                Ok(())
            }
        }
        let (_d, idx) = index();
        std::thread::scope(|s| {
            for i in 0..8 {
                let idx = &idx;
                s.spawn(move || set(&Slow, idx, &format!("k{i}"), "v").unwrap());
            }
        });
        assert_eq!(list(&idx).len(), 8);
    }

    fn index() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("keychain.json");
        (dir, p)
    }

    #[test]
    fn set_list_delete_round_trip() {
        let (_d, idx) = index();
        let b = MemBackend::default();
        set(&b, &idx, "openai-key", "sk-1").unwrap();
        set(&b, &idx, "a.token", "t").unwrap();
        set(&b, &idx, "openai-key", "sk-2").unwrap(); // overwrite, no dup
        assert_eq!(list(&idx), vec!["a.token", "openai-key"]);
        assert_eq!(b.store.borrow()["openai-key"], "sk-2");
        delete(&b, &idx, "openai-key").unwrap();
        assert_eq!(list(&idx), vec!["a.token"]);
        assert!(!b.store.borrow().contains_key("openai-key"));
    }

    #[test]
    fn index_never_contains_values() {
        let (_d, idx) = index();
        let b = MemBackend::default();
        set(&b, &idx, "k", "super-secret-value").unwrap();
        let raw = std::fs::read_to_string(&idx).unwrap();
        assert!(!raw.contains("super-secret-value"));
    }

    #[test]
    fn rejects_bad_names_and_values() {
        let (_d, idx) = index();
        let b = MemBackend::default();
        for bad in [
            "",
            ".hidden",
            "a/b",
            "a b",
            "ключ",
            &"x".repeat(MAX_NAME_LEN + 1),
        ] {
            assert!(
                matches!(set(&b, &idx, bad, "v"), Err(KeychainError::InvalidName(_))),
                "{bad}"
            );
        }
        assert!(matches!(
            set(&b, &idx, "k", ""),
            Err(KeychainError::InvalidValue(_))
        ));
        assert!(matches!(
            set(&b, &idx, "k", "a\0b"),
            Err(KeychainError::InvalidValue(_))
        ));
        let big = "x".repeat(MAX_VALUE_LEN + 1);
        assert!(matches!(
            set(&b, &idx, "k", &big),
            Err(KeychainError::InvalidValue(_))
        ));
        assert!(list(&idx).is_empty());
    }

    #[test]
    fn store_failure_does_not_touch_index() {
        let (_d, idx) = index();
        let b = MemBackend {
            fail: true,
            ..Default::default()
        };
        assert!(set(&b, &idx, "k", "v").is_err());
        assert!(!idx.exists());
    }

    #[test]
    fn caps_secret_count() {
        let (_d, idx) = index();
        let b = MemBackend::default();
        for i in 0..MAX_SECRETS {
            set(&b, &idx, &format!("k{i}"), "v").unwrap();
        }
        assert!(matches!(
            set(&b, &idx, "one-more", "v"),
            Err(KeychainError::TooMany(_))
        ));
        // Overwriting an existing name at the cap still works.
        set(&b, &idx, "k0", "v2").unwrap();
    }

    #[test]
    fn hostile_index_entries_are_dropped() {
        let (_d, idx) = index();
        std::fs::write(&idx, r#"["ok", "../x", "", 5, "fine-2"]"#).unwrap();
        // A non-string entry makes the whole array unparsable as Vec<String>.
        assert!(list(&idx).is_empty());
        std::fs::write(&idx, r#"["ok", "../x", "", "fine-2"]"#).unwrap();
        assert_eq!(list(&idx), vec!["fine-2", "ok"]);
    }
}
