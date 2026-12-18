use super::*;
use crate::keychain::{self, SecretBackend};
use std::cell::RefCell;
use std::collections::HashMap;

/// An OS store that records every name read from it.
#[derive(Default)]
struct Mem {
    store: RefCell<HashMap<String, String>>,
    asked: RefCell<Vec<String>>,
}
impl SecretBackend for Mem {
    fn set(&self, name: &str, value: &str) -> Result<(), KeychainError> {
        self.store.borrow_mut().insert(name.into(), value.into());
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<(), KeychainError> {
        self.store.borrow_mut().remove(name);
        Ok(())
    }
}
impl SecretReader for Mem {
    fn get(&self, name: &str) -> Result<Option<String>, KeychainError> {
        self.asked.borrow_mut().push(name.into());
        Ok(self.store.borrow().get(name).cloned())
    }
}

const VAULT: &str = "0123456789abcdef";
const OTHER: &str = "0123456789abcdee";

/// A store and index holding the entries a plugin must never get back,
/// planted through the generic setter as Settings > Keychain and the import
/// and sync flows would.
fn planted() -> (tempfile::TempDir, std::path::PathBuf, Mem) {
    let dir = tempfile::tempdir().unwrap();
    let idx = dir.path().join("keychain.json");
    let m = Mem::default();
    for (name, value) in [
        ("import.notion.token", "notion-token"),
        (&format!("sync.{VAULT}.password") as &str, "webdav-pass"),
        (&format!("plugin-secret.{OTHER}.api-key"), "other-vault"),
        // A longer vault id that starts with this one.
        (&format!("plugin-secret.{VAULT}0.api-key"), "prefix-twin"),
        ("openai-key", "user-entry"),
    ] {
        keychain::set(&m, &idx, name, value).unwrap();
    }
    (dir, idx, m)
}

#[test]
fn load_never_returns_import_sync_or_another_vaults_entries() {
    let (_d, idx, m) = planted();
    set(&m, &idx, VAULT, "api-key", "mine").unwrap();
    let got = load(&m, &idx, VAULT).unwrap();
    assert_eq!(
        got.into_iter().collect::<Vec<_>>(),
        vec![("api-key".to_owned(), "mine".to_owned())]
    );
    // Not just filtered out: never read from the store at all.
    let prefix = format!("plugin-secret.{VAULT}.");
    for name in m.asked.borrow().iter() {
        assert!(name.starts_with(&prefix), "read {name}");
    }
    assert_eq!(m.asked.borrow().len(), 1);
}

#[test]
fn load_refuses_import_entries() {
    let (_d, idx, m) = planted();
    let got = load(&m, &idx, VAULT).unwrap();
    assert!(!got.values().any(|v| v == "notion-token"));
    assert!(!m.asked.borrow().iter().any(|n| n.starts_with("import.")));
}

#[test]
fn load_refuses_sync_entries() {
    let (_d, idx, m) = planted();
    let got = load(&m, &idx, VAULT).unwrap();
    assert!(!got.values().any(|v| v == "webdav-pass"));
    assert!(!m.asked.borrow().iter().any(|n| n.starts_with("sync.")));
}

#[test]
fn load_refuses_another_vaults_entries() {
    let (_d, idx, m) = planted();
    assert!(load(&m, &idx, VAULT).unwrap().is_empty());
    assert_eq!(
        load(&m, &idx, OTHER)
            .unwrap()
            .get("api-key")
            .map(String::as_str),
        Some("other-vault")
    );
}

#[test]
fn a_dotted_index_name_under_the_prefix_is_not_read() {
    let (_d, idx, m) = planted();
    // Only `keychain_set` could write this, and it refuses the prefix; an
    // edited keychain.json still must not turn it into a readable id.
    keychain::set(&m, &idx, &format!("plugin-secret.{VAULT}.x.sync"), "v").unwrap();
    assert!(load(&m, &idx, VAULT).unwrap().is_empty());
    assert!(m.asked.borrow().is_empty());
}

#[test]
fn ids_follow_obsidians_rule() {
    for ok in [
        "a",
        "api-key",
        "tasknotes-oauth-microsoft-credentials",
        &"x".repeat(MAX_ID_LEN),
    ] {
        assert!(validate_secret_id(ok).is_ok(), "{ok}");
    }
    for bad in [
        "",
        "API",
        "a.b",
        "a_b",
        "a/b",
        "../x",
        "a b",
        &"x".repeat(MAX_ID_LEN + 1),
    ] {
        assert!(validate_secret_id(bad).is_err(), "{bad}");
    }
    // The longest name still fits the keychain's own name rule.
    let longest = entry_name(&"f".repeat(MAX_VAULT_ID_LEN), &"x".repeat(MAX_ID_LEN)).unwrap();
    assert!(keychain::validate_name(&longest).is_ok());
}

#[test]
fn vault_ids_with_separators_are_refused() {
    for bad in ["", "a.b", "a/b", "../x", &"f".repeat(MAX_VAULT_ID_LEN + 1)] {
        assert!(vault_prefix(bad).is_err(), "{bad}");
    }
}

#[test]
fn empty_value_deletes_and_set_round_trips() {
    let (_d, idx, m) = planted();
    set(&m, &idx, VAULT, "k", "v1").unwrap();
    set(&m, &idx, VAULT, "k", "v2").unwrap();
    assert_eq!(load(&m, &idx, VAULT).unwrap()["k"], "v2");
    set(&m, &idx, VAULT, "k", "").unwrap();
    assert!(load(&m, &idx, VAULT).unwrap().is_empty());
    assert!(!keychain::list(&idx).contains(&format!("plugin-secret.{VAULT}.k")));
}
