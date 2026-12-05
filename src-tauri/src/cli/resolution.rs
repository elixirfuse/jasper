//! Vault resolution logic for CLI requests.

use std::path::Path;

use super::args::CliRequest;
use crate::config::{resolve_vault, GlobalConfig, VaultEntry};

/// Find a registered vault whose canonical path's final component equals
/// `basename` (case-insensitive). Mirrors Obsidian's basename fallback that the
/// existing `resolve_vault` (exact id/path only) doesn't cover.
pub fn resolve_vault_by_basename(
    cfg: &GlobalConfig,
    basename: &str,
) -> Option<(String, VaultEntry)> {
    let needle = basename.to_ascii_lowercase();
    cfg.vaults.iter().find_map(|(id, e)| {
        let last = Path::new(&e.path)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase());
        if last.as_deref() == Some(needle.as_str()) {
            Some((id.clone(), e.clone()))
        } else {
            None
        }
    })
}

/// Find a registered vault whose canonical path is an ancestor of `cwd`
/// (i.e. `cwd` lives inside the vault). Used when no `vault=` is given but the
/// CLI is invoked from within a vault directory.
pub fn resolve_vault_containing(cfg: &GlobalConfig, cwd: &str) -> Option<(String, VaultEntry)> {
    let cwd_canon = Path::new(cwd).canonicalize().ok();
    cfg.vaults.iter().find_map(|(id, e)| {
        let vault_canon = Path::new(&e.path).canonicalize().ok();
        match (cwd_canon.as_ref(), vault_canon.as_ref()) {
            (Some(cwd_p), Some(vault_p)) => {
                if cwd_p.starts_with(vault_p) {
                    Some((id.clone(), e.clone()))
                } else {
                    None
                }
            }
            _ => None,
        }
    })
}

/// Resolve the target vault for a request, applying the full fallback chain
/// (EH-0006): explicit `vault=` arg → id match → basename match → cwd-ancestor
/// match → active vault. Pure. `cwd` and `active_id` are the connection's
/// working directory and the currently-open vault id respectively (either may be
/// empty/None in the single-instance callback path).
pub fn resolve_target_vault(
    cfg: &GlobalConfig,
    request: &CliRequest,
    cwd: &str,
    active_id: Option<&str>,
) -> Option<(String, VaultEntry)> {
    let vault_arg = match request {
        CliRequest::OpenFile { vault, .. }
        | CliRequest::Search { vault, .. }
        | CliRequest::Command { vault, .. }
        | CliRequest::Op { vault, .. } => vault.as_deref(),
        _ => None,
    };

    // 1. Explicit arg: exact id/path first, then basename.
    if let Some(arg) = vault_arg {
        if let Some(hit) = resolve_vault(cfg, arg) {
            return Some(hit);
        }
        if let Some(hit) = resolve_vault_by_basename(cfg, arg) {
            return Some(hit);
        }
        // An explicit arg that resolves to nothing is a hard error (don't
        // silently fall through to cwd/active — the user named a specific vault).
        return None;
    }

    // 2. cwd-ancestor match.
    if !cwd.is_empty() {
        if let Some(hit) = resolve_vault_containing(cfg, cwd) {
            return Some(hit);
        }
    }

    // 3. Active vault.
    if let Some(id) = active_id {
        if let Some(entry) = cfg.vaults.get(id) {
            return Some((id.to_owned(), entry.clone()));
        }
    }

    // 4. Single registered vault — convenient default.
    if cfg.vaults.len() == 1 {
        return cfg
            .vaults
            .iter()
            .next()
            .map(|(id, e)| (id.clone(), e.clone()));
    }

    None
}

// ── Tests ───────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{GlobalConfig, VaultEntry};

    fn cfg_with_vaults(paths: &[&str]) -> GlobalConfig {
        let mut cfg = GlobalConfig::default();
        for (i, p) in paths.iter().enumerate() {
            let id = format!("id{i:015x}");
            cfg.vaults.insert(
                id,
                VaultEntry {
                    path: (*p).to_owned(),
                    ts: 0,
                    open: false,
                    temporary: false,
                },
            );
        }
        cfg
    }

    #[test]
    fn resolve_explicit_arg_id_match() {
        let cfg = cfg_with_vaults(&["/v/myvault"]);
        let id = cfg.vaults.keys().next().unwrap().clone();
        let req = CliRequest::OpenFile {
            vault: Some(id.clone()),
            rel_path: "x.md".into(),
        };
        let (rid, _) = resolve_target_vault(&cfg, &req, "", None).unwrap();
        assert_eq!(rid, id);
    }

    #[test]
    fn resolve_explicit_arg_basename_match() {
        let cfg = cfg_with_vaults(&["/v/MyVault"]);
        let req = CliRequest::OpenFile {
            vault: Some("myvault".into()),
            rel_path: "x.md".into(),
        };
        let (rid, _) = resolve_target_vault(&cfg, &req, "", None).unwrap();
        assert_eq!(rid, cfg.vaults.keys().next().unwrap().clone());
    }

    #[test]
    fn resolve_explicit_arg_no_match_is_hard_error() {
        let cfg = cfg_with_vaults(&["/v/MyVault"]);
        let req = CliRequest::OpenFile {
            vault: Some("nonexistent".into()),
            rel_path: "x.md".into(),
        };
        assert!(resolve_target_vault(&cfg, &req, "/some/cwd", Some("id")).is_none());
    }

    #[test]
    fn resolve_cwd_ancestor_when_no_arg() {
        let dir = tempfile::TempDir::new().unwrap();
        let vault_root = dir.path().canonicalize().unwrap();
        let cfg = cfg_with_vaults(&[vault_root.to_str().unwrap()]);
        let cwd = vault_root.join("subdir").to_str().unwrap().to_owned();
        let req = CliRequest::OpenFile {
            vault: None,
            rel_path: "x.md".into(),
        };
        let (rid, _) = resolve_target_vault(&cfg, &req, &cwd, None).unwrap();
        assert_eq!(rid, cfg.vaults.keys().next().unwrap().clone());
    }

    #[test]
    fn resolve_active_vault_fallback() {
        let cfg = cfg_with_vaults(&["/v/a", "/v/b"]);
        let active = cfg.vaults.keys().nth(1).unwrap().clone();
        let req = CliRequest::Search {
            vault: None,
            query: "x".into(),
        };
        let (rid, _) = resolve_target_vault(&cfg, &req, "/unrelated/cwd", Some(&active)).unwrap();
        assert_eq!(rid, active);
    }

    #[test]
    fn resolve_single_registered_vault_default() {
        let cfg = cfg_with_vaults(&["/v/only"]);
        let req = CliRequest::Command {
            vault: None,
            id: "toggle-bold".into(),
        };
        let (rid, _) = resolve_target_vault(&cfg, &req, "/unrelated", None).unwrap();
        assert_eq!(rid, cfg.vaults.keys().next().unwrap().clone());
    }

    #[test]
    fn resolve_none_when_ambiguous_and_no_signals() {
        let cfg = cfg_with_vaults(&["/v/a", "/v/b"]);
        let req = CliRequest::OpenFile {
            vault: None,
            rel_path: "x.md".into(),
        };
        assert!(resolve_target_vault(&cfg, &req, "/unrelated", None).is_none());
    }
}
