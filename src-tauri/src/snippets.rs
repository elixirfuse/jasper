//! CSS snippets: `.jasper/snippets/<name>.css` files the user toggles on in
//! Settings -> Appearance (Obsidian's "CSS snippets").
//!
//! Security model (snippets are untrusted synced input):
//! - Enable state lives in the synced `.jasper/snippets.json`
//!   (`{"enabled": [...]}`), but a snippet is only APPLIED on this device if
//!   its name is also in the per-device `jasper.json` `trusted_snippets`
//!   store (recorded when the user toggles it on here). So a synced vault can
//!   ship an "enabled" snippet that never applies until a local user opts in
//!   (UI redressing via CSS is the threat; exfiltration is already blocked by
//!   the CSP and by the remote-reference check below).
//! - Trust is by name, not content hash: CSS is not code execution, and users
//!   edit snippets live; re-prompting on every save would make the feature
//!   unusable. Every read still re-runs the size cap and
//!   [`crate::themes::contains_remote_reference`] rejection.
//! - Names come from a strict allowlist and the path goes through
//!   `resolve_in_vault` (canonicalize + containment), so a symlinked snippet
//!   pointing outside the vault is refused.

use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

use crate::config::{atomic_write_json, SettingsError, VAULT_CONFIG_DIR};
use crate::plugins::read_capped;
use crate::themes::contains_remote_reference;
use crate::VaultError;

/// Max size of one snippet file (same cap as a community theme's CSS).
pub const MAX_SNIPPET_SIZE: u64 = 1024 * 1024;
/// Max snippets listed; bounds directory-scan cost on a hostile vault.
pub const MAX_SNIPPETS: usize = 256;

pub fn snippets_dir(root: &Path) -> PathBuf {
    root.join(VAULT_CONFIG_DIR).join("snippets")
}

pub fn snippets_state_path(root: &Path) -> PathBuf {
    root.join(VAULT_CONFIG_DIR).join("snippets.json")
}

/// Strict snippet-name allowlist: letters, digits, space, `_`, `-`, `.`;
/// 1..=100 chars; no leading dot or space; no trailing dot or space (Windows
/// strips those). Rejects separators, `..`, `:` (NTFS ADS) and control chars.
pub fn valid_snippet_name(name: &str) -> bool {
    let len = name.chars().count();
    if !(1..=100).contains(&len) || name.contains("..") {
        return false;
    }
    if name.starts_with(['.', ' ']) || name.ends_with(['.', ' ']) {
        return false;
    }
    name.chars()
        .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'))
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SnippetFile {
    pub name: String,
    pub size: u64,
}

/// List `<name>.css` regular files in `.jasper/snippets/`, sorted by name.
/// Missing dir reads as empty. Invalid names and oversize files are skipped.
pub fn scan_snippets(root: &Path) -> Vec<SnippetFile> {
    let Ok(rd) = std::fs::read_dir(snippets_dir(root)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        if out.len() >= MAX_SNIPPETS {
            break;
        }
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("css") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !valid_snippet_name(stem) {
            continue;
        }
        // symlink_metadata: list only real files; a symlink is skipped here
        // and would be refused by read_snippet's containment check anyway.
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_SNIPPET_SIZE {
            continue;
        }
        out.push(SnippetFile {
            name: stem.to_string(),
            size: meta.len(),
        });
    }
    out.sort_by_key(|s| s.name.to_lowercase());
    out
}

/// Read and validate one snippet's CSS.
pub fn read_snippet(root: &Path, name: &str) -> Result<String, VaultError> {
    if !valid_snippet_name(name) {
        return Err(VaultError::InvalidPath(format!(
            "invalid snippet name: {name}"
        )));
    }
    let rel = format!("{VAULT_CONFIG_DIR}/snippets/{name}.css");
    let path = crate::security::resolve_in_vault(root, &rel)?;
    let meta = std::fs::metadata(&path).map_err(|e| VaultError::Io(e.to_string()))?;
    if meta.len() > MAX_SNIPPET_SIZE {
        return Err(VaultError::Io(format!(
            "snippet too large: {} bytes (max {MAX_SNIPPET_SIZE})",
            meta.len()
        )));
    }
    let css = std::fs::read_to_string(&path).map_err(|e| VaultError::Io(e.to_string()))?;
    if contains_remote_reference(&css) {
        return Err(VaultError::Io(format!(
            "snippet {name} references a remote resource (@import or remote url()); refused"
        )));
    }
    Ok(css)
}

/// Enabled snippet names from `.jasper/snippets.json`. Missing/corrupt = none.
pub fn load_enabled(root: &Path) -> Vec<String> {
    let Some(raw) = read_capped(&snippets_state_path(root)) else {
        return Vec::new();
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(obj)) => match obj.get("enabled") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_str)
                .filter(|n| valid_snippet_name(n))
                .take(MAX_SNIPPETS)
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

pub fn save_enabled(root: &Path, enabled: &[String]) -> Result<(), SettingsError> {
    let mut list: Vec<&String> = enabled
        .iter()
        .filter(|n| valid_snippet_name(n))
        .take(MAX_SNIPPETS)
        .collect();
    list.sort();
    list.dedup();
    let json = serde_json::to_string_pretty(&serde_json::json!({ "enabled": list }))?;
    atomic_write_json(&snippets_state_path(root), &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(snippets_dir(&root)).unwrap();
        (dir, root)
    }

    #[test]
    fn name_allowlist() {
        for ok in ["wide", "My Snippet", "a-b_c.v2"] {
            assert!(valid_snippet_name(ok), "{ok}");
        }
        for bad in [
            "", ".hidden", "a/b", "a\\b", "..", "x..y", "a:b", "trail.", "trail ", "\u{0}x",
        ] {
            assert!(!valid_snippet_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn scan_lists_only_css_with_valid_names() {
        let (_d, root) = vault();
        let dir = snippets_dir(&root);
        std::fs::write(dir.join("b.css"), "a{}").unwrap();
        std::fs::write(dir.join("A.css"), "a{}").unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        std::fs::write(dir.join(".hidden.css"), "a{}").unwrap();
        let names: Vec<_> = scan_snippets(&root).into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["A", "b"]);
    }

    #[test]
    fn read_rejects_remote_refs_and_bad_names() {
        let (_d, root) = vault();
        let dir = snippets_dir(&root);
        std::fs::write(dir.join("ok.css"), "body{color:red}").unwrap();
        std::fs::write(dir.join("evil.css"), "@import url(https://x.test/a.css);").unwrap();
        std::fs::write(
            dir.join("evil2.css"),
            "a{background:url( 'https://x.test/p')}",
        )
        .unwrap();
        assert_eq!(read_snippet(&root, "ok").unwrap(), "body{color:red}");
        assert!(read_snippet(&root, "evil").is_err());
        assert!(read_snippet(&root, "evil2").is_err());
        assert!(read_snippet(&root, "../app").is_err());
        assert!(read_snippet(&root, "missing").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn read_refuses_symlink_outside_vault() {
        let (_d, root) = vault();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("x.css");
        std::fs::write(&target, "a{}").unwrap();
        std::os::unix::fs::symlink(&target, snippets_dir(&root).join("link.css")).unwrap();
        assert!(read_snippet(&root, "link").is_err());
        assert!(scan_snippets(&root).is_empty());
    }

    #[test]
    fn enabled_round_trip_filters_invalid() {
        let (_d, root) = vault();
        save_enabled(&root, &["b".into(), "a".into(), "a".into(), "../x".into()]).unwrap();
        assert_eq!(load_enabled(&root), vec!["a", "b"]);
        std::fs::write(snippets_state_path(&root), "{bad").unwrap();
        assert!(load_enabled(&root).is_empty());
    }
}
