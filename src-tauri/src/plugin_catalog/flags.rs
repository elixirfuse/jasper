//! Obsidian's two plugin kill-lists, from the same registry repo as the
//! catalog (so the host allowlist already covers them):
//!
//! - `community-plugin-deprecation.json`: `{ "<id>": ["<version>", ...] }`,
//!   exact versions Obsidian refuses to install or run. Jasper refuses to
//!   install or update to a listed version and flags an installed one.
//! - `community-plugins-removed.json`: `[{ id, name, reason, issue? }]`,
//!   plugins pulled from the registry (mostly archived repos, a few for
//!   policy violations). A removed plugin is already uninstallable because
//!   install requires a catalog listing; an installed one is flagged with
//!   the reason so the user can decide.
//!
//! Both files are remote input: ids/versions are validated with the same
//! rules as the catalog, reasons are clipped, and sizes are capped.

use super::{is_valid_id, is_valid_version};
use std::collections::{HashMap, HashSet};

pub const DEPRECATION_URL: &str =
    "https://raw.githubusercontent.com/obsidianmd/obsidian-releases/HEAD/community-plugin-deprecation.json";
pub const REMOVED_URL: &str =
    "https://raw.githubusercontent.com/obsidianmd/obsidian-releases/HEAD/community-plugins-removed.json";
/// Both files are ~20 KB today.
pub const MAX_FLAGS_BYTES: u64 = 2 * 1024 * 1024;
const MAX_IDS: usize = 20_000;
const MAX_VERSIONS_PER_ID: usize = 1_000;
const MAX_REASON_LEN: usize = 300;

/// Deprecated `(id, version)` pairs.
#[derive(Debug, Default, Clone)]
pub struct Deprecations(HashMap<String, HashSet<String>>);

impl Deprecations {
    pub fn is_blocked(&self, id: &str, version: &str) -> bool {
        self.0.get(id).is_some_and(|v| v.contains(version))
    }
}

/// Parse the deprecation map. A non-object body is an error; invalid ids,
/// invalid versions and non-array values are dropped.
pub fn parse_deprecations(bytes: &[u8]) -> Result<Deprecations, String> {
    let raw: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(bytes)
        .map_err(|e| format!("deprecation list is not a JSON object: {e}"))?;
    let mut out = HashMap::new();
    for (id, versions) in raw.into_iter().take(MAX_IDS) {
        let Some(list) = versions.as_array() else {
            continue;
        };
        if !is_valid_id(&id) {
            continue;
        }
        let set: HashSet<String> = list
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|v| is_valid_version(v))
            .take(MAX_VERSIONS_PER_ID)
            .map(str::to_owned)
            .collect();
        if !set.is_empty() {
            out.insert(id, set);
        }
    }
    Ok(Deprecations(out))
}

/// Removed plugin ids → the registry's stated reason (clipped).
#[derive(Debug, Default, Clone)]
pub struct Removed(HashMap<String, String>);

impl Removed {
    pub fn reason(&self, id: &str) -> Option<&str> {
        self.0.get(id).map(String::as_str)
    }
}

/// Parse the removed list. A non-array body is an error; entries without a
/// valid id are dropped, a missing reason becomes an empty string.
pub fn parse_removed(bytes: &[u8]) -> Result<Removed, String> {
    let raw: Vec<serde_json::Value> = serde_json::from_slice(bytes)
        .map_err(|e| format!("removed list is not a JSON array: {e}"))?;
    let mut out = HashMap::new();
    for v in raw.into_iter().take(MAX_IDS) {
        let Some(id) = v.get("id").and_then(|x| x.as_str()) else {
            continue;
        };
        if !is_valid_id(id) {
            continue;
        }
        let reason: String = v
            .get("reason")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .chars()
            .take(MAX_REASON_LEN)
            .collect();
        out.insert(id.to_owned(), reason);
    }
    Ok(Removed(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deprecations_match_exact_versions_only() {
        let d =
            parse_deprecations(br#"{"templater-obsidian":["0.5.2","0.5.3"],"other":["1.0.0"]}"#)
                .unwrap();
        assert!(d.is_blocked("templater-obsidian", "0.5.2"));
        assert!(!d.is_blocked("templater-obsidian", "0.5.4"));
        assert!(!d.is_blocked("templater-obsidian", "0.5"));
        assert!(!d.is_blocked("unknown", "0.5.2"));
    }

    #[test]
    fn deprecations_drop_hostile_entries() {
        let d = parse_deprecations(
            br#"{"../x":["1.0.0"],"ok":["1/2","..","1.0.0",7],"str":"1.0.0","empty":[]}"#,
        )
        .unwrap();
        assert!(!d.is_blocked("../x", "1.0.0"));
        assert!(d.is_blocked("ok", "1.0.0"));
        assert!(!d.is_blocked("ok", "1/2"));
        assert!(!d.is_blocked("str", "1.0.0"));
        assert!(parse_deprecations(b"[]").is_err());
    }

    #[test]
    fn removed_keeps_reason_and_drops_bad_ids() {
        let long = "x".repeat(MAX_REASON_LEN + 50);
        let json = format!(
            r#"[{{"id":"infio-copilot","name":"I","reason":"Developer policy violations"}},
               {{"id":"../evil","reason":"r"}},{{"name":"no id"}},
               {{"id":"noreason"}},{{"id":"long","reason":"{long}"}},42]"#
        );
        let r = parse_removed(json.as_bytes()).unwrap();
        assert_eq!(
            r.reason("infio-copilot"),
            Some("Developer policy violations")
        );
        assert_eq!(r.reason("noreason"), Some(""));
        assert_eq!(r.reason("long").map(|s| s.len()), Some(MAX_REASON_LEN));
        assert_eq!(r.reason("../evil"), None);
        assert_eq!(r.reason("dataview"), None);
        assert!(parse_removed(b"{}").is_err());
    }

    /// Live check against the real registry files (entries known to be
    /// listed as of 2026-12). Run manually with
    /// `cargo test -p jasper --lib plugin_catalog -- --ignored`.
    #[test]
    #[ignore]
    fn live_flag_lists_parse() {
        let fetch = |url| super::super::fetch(url, MAX_FLAGS_BYTES).unwrap();
        let d = parse_deprecations(&fetch(DEPRECATION_URL)).unwrap();
        assert!(d.is_blocked("templater-obsidian", "0.5.2"));
        let r = parse_removed(&fetch(REMOVED_URL)).unwrap();
        assert!(r.reason("infio-copilot").is_some());
    }
}
