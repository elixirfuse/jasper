//! Community plugin catalog (Settings > Community plugins > Browse / Check
//! for updates), sourced from Obsidian's public registry.
//!
//! Network surface, all user-initiated (nothing runs in the background):
//! - catalog: `raw.githubusercontent.com/obsidianmd/obsidian-releases/HEAD/community-plugins.json`
//! - kill-lists: `community-plugin-deprecation.json` and
//!   `community-plugins-removed.json` from the same repo (see [`flags`])
//! - latest manifest of a plugin: `raw.githubusercontent.com/<repo>/HEAD/manifest.json`
//! - release files: `github.com/<repo>/releases/download/<version>/<file>`,
//!   which GitHub redirects to its release-asset CDN.
//!
//! Every request is HTTPS, every redirect hop is re-checked against
//! [`ALLOWED_HOSTS`] (ureq's own redirect following is disabled so a hop to
//! any other host is refused), and every body is size-capped. `repo` and
//! `version` come from a remote JSON file, so both are validated before they
//! are spliced into a URL. Installing still goes through the folder-install
//! path (data.json quarantine) and the per-device SHA-256 trust gate.
//!
//! [`flags`] adds Obsidian's deprecation and removal lists (same host);
//! [`compat`] scans a downloaded `main.js` for modules Jasper cannot provide.

pub mod compat;
#[cfg(test)]
mod fetch_tests;
pub mod flags;
pub mod permissions;

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::io::Read;
use std::time::Duration;

pub const CATALOG_URL: &str =
    "https://raw.githubusercontent.com/obsidianmd/obsidian-releases/HEAD/community-plugins.json";

/// Hosts any request (or redirect hop) may touch.
pub const ALLOWED_HOSTS: &[&str] = &[
    "raw.githubusercontent.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

pub const MAX_CATALOG_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
pub const MAX_MAIN_JS_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_STYLES_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 20_000;
const MAX_FIELD_LEN: usize = 1_000;
const MAX_REDIRECTS: usize = 5;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    pub repo: String,
}

/// Fetch failure. `NotFound` is separate so an optional file (styles.css)
/// can be skipped.
#[derive(Debug, PartialEq, Eq)]
pub enum FetchError {
    NotFound,
    Refused(String),
    Http(u16),
    TooLarge,
    Transport(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::NotFound => write!(f, "not found"),
            FetchError::Refused(why) => write!(f, "refused: {why}"),
            FetchError::Http(code) => write!(f, "HTTP {code}"),
            FetchError::TooLarge => write!(f, "response too large"),
            FetchError::Transport(e) => write!(f, "{e}"),
        }
    }
}

/// `owner/name`, GitHub's charset, no `..`.
pub fn is_valid_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let owner_ok = !owner.is_empty()
        && owner.len() <= 39
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let name_ok = !name.is_empty()
        && name.len() <= 100
        && name != "."
        && name != ".."
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    owner_ok && name_ok
}

/// Release tag / manifest version: `[A-Za-z0-9.+-]{1,32}`, no `..`.
pub fn is_valid_version(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 32
        && !v.contains("..")
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'))
}

/// Plugin id as a folder name: `[A-Za-z0-9._-]{1,100}`, not starting with `.`.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 100
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn clip(s: &str) -> String {
    s.chars().take(MAX_FIELD_LEN).collect()
}

/// Parse the registry JSON, dropping any entry with an invalid id/repo and
/// clipping display fields. A non-array body is an error.
pub fn parse_catalog(bytes: &[u8]) -> Result<Vec<CatalogEntry>, String> {
    let raw: Vec<serde_json::Value> =
        serde_json::from_slice(bytes).map_err(|e| format!("catalog is not a JSON array: {e}"))?;
    Ok(raw
        .into_iter()
        .filter_map(|v| serde_json::from_value::<CatalogEntry>(v).ok())
        .filter(|e| is_valid_id(&e.id) && is_valid_repo(&e.repo) && !e.name.trim().is_empty())
        .take(MAX_ENTRIES)
        .map(|e| CatalogEntry {
            name: clip(&e.name),
            author: clip(&e.author),
            description: clip(&e.description),
            ..e
        })
        .collect())
}

pub fn latest_manifest_url(repo: &str) -> Option<String> {
    is_valid_repo(repo)
        .then(|| format!("https://raw.githubusercontent.com/{repo}/HEAD/manifest.json"))
}

pub fn release_file_url(repo: &str, version: &str, file: &str) -> Option<String> {
    (is_valid_repo(repo) && is_valid_version(version))
        .then(|| format!("https://github.com/{repo}/releases/download/{version}/{file}"))
}

/// HTTPS + allowlisted host, no credentials or custom port.
pub fn check_url(url: &str) -> Result<(), FetchError> {
    let u = tauri::Url::parse(url).map_err(|e| FetchError::Refused(e.to_string()))?;
    if u.scheme() != "https" {
        return Err(FetchError::Refused("not https".into()));
    }
    if !u.username().is_empty() || u.password().is_some() || u.port().is_some() {
        return Err(FetchError::Refused("credentials or port in URL".into()));
    }
    match u.host_str() {
        Some(h) if ALLOWED_HOSTS.contains(&h) => Ok(()),
        _ => Err(FetchError::Refused("host not allowed".into())),
    }
}

/// Numeric dotted-version comparison ("1.10.0" > "1.9.3"); a non-numeric
/// part falls back to string comparison for that part.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let pa: Vec<&str> = a.split(['.', '-', '+']).collect();
    let pb: Vec<&str> = b.split(['.', '-', '+']).collect();
    for i in 0..pa.len().max(pb.len()) {
        let x = pa.get(i).copied().unwrap_or("0");
        let y = pb.get(i).copied().unwrap_or("0");
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(m), Ok(n)) => m.cmp(&n),
            _ => x.cmp(y),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}

/// The catalog agent: ureq follows no redirect (each hop is re-checked in
/// [`fetch_via`]) and hands back every status, so 404 and 3xx are ours.
fn catalog_agent() -> ureq::Agent {
    let config = crate::http_agent::config()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(60)))
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent("Jasper")
        .build();
    ureq::Agent::new_with_config(config)
}

/// GET `url` with manual, allowlist-checked redirects and a body cap.
/// Blocking: callers run it in `spawn_blocking`.
pub fn fetch(url: &str, max_bytes: u64) -> Result<Vec<u8>, FetchError> {
    fetch_via(&catalog_agent(), url, max_bytes, check_url)
}

/// [`fetch`] with the URL check passed in, so the tests can point it at a
/// loopback server. Every hop, the first included, goes through `allowed`.
fn fetch_via(
    agent: &ureq::Agent,
    url: &str,
    max_bytes: u64,
    allowed: impl Fn(&str) -> Result<(), FetchError>,
) -> Result<Vec<u8>, FetchError> {
    let mut current = url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        allowed(&current)?;
        let resp = agent
            .get(&current)
            .call()
            .map_err(|e| FetchError::Transport(e.to_string()))?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Err(FetchError::NotFound);
        }
        if (300..400).contains(&status) {
            let loc = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| FetchError::Refused("redirect without location".into()))?;
            // Resolve relative locations against the current URL; the result
            // is re-checked against the allowlist at the top of the loop.
            let base =
                tauri::Url::parse(&current).map_err(|e| FetchError::Refused(e.to_string()))?;
            current = base
                .join(loc)
                .map_err(|e| FetchError::Refused(e.to_string()))?
                .to_string();
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(FetchError::Http(status));
        }
        // `into_reader` has no limit of its own: the `take` is the cap.
        let mut buf = Vec::new();
        resp.into_body()
            .into_reader()
            .take(max_bytes + 1)
            .read_to_end(&mut buf)
            .map_err(|e| FetchError::Transport(e.to_string()))?;
        if buf.len() as u64 > max_bytes {
            return Err(FetchError::TooLarge);
        }
        return Ok(buf);
    }
    Err(FetchError::Refused("too many redirects".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_validation() {
        for ok in ["obsidianmd/obsidian-sample-plugin", "a-b/c_d.e", "x/y"] {
            assert!(is_valid_repo(ok), "{ok}");
        }
        for bad in [
            "", "a", "a/b/c", "../x", "a/..", "a/b..c", "a b/c", "a/b?x=1", "a/b#f", "a/%2e%2e",
            "-/x/",
        ] {
            assert!(!is_valid_repo(bad), "{bad}");
        }
    }

    #[test]
    fn version_and_id_validation() {
        assert!(is_valid_version("1.2.3"));
        assert!(is_valid_version("2.0.0-beta.1"));
        for bad in ["", "1/2", "..", "1..2", "v 1", &"1".repeat(33)] {
            assert!(!is_valid_version(bad), "{bad}");
        }
        assert!(is_valid_id("dataview"));
        for bad in ["", ".hidden", "a/b", "a b"] {
            assert!(!is_valid_id(bad), "{bad}");
        }
    }

    #[test]
    fn urls_only_built_from_valid_parts() {
        assert_eq!(
            release_file_url("o/r", "1.0.0", "main.js").as_deref(),
            Some("https://github.com/o/r/releases/download/1.0.0/main.js")
        );
        assert!(release_file_url("o/r", "../../evil", "main.js").is_none());
        assert!(latest_manifest_url("o/r/../../x").is_none());
    }

    #[test]
    fn url_allowlist() {
        assert!(check_url("https://raw.githubusercontent.com/o/r/HEAD/manifest.json").is_ok());
        assert!(check_url("https://objects.githubusercontent.com/x").is_ok());
        for bad in [
            "http://github.com/o/r",
            "https://evil.com/x",
            "https://github.com.evil.com/x",
            "https://user:pw@github.com/x",
            "https://github.com:8443/x",
            "file:///etc/passwd",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn catalog_parse_drops_hostile_entries() {
        let json = br#"[
            {"id":"good","name":"Good","author":"A","description":"d","repo":"o/good"},
            {"id":"../x","name":"Bad id","repo":"o/r"},
            {"id":"badrepo","name":"Bad repo","repo":"o/r/../../x"},
            {"id":"noname","name":"  ","repo":"o/n"},
            {"name":"missing id","repo":"o/m"},
            42
        ]"#;
        let got = parse_catalog(json).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, "good");
        assert!(parse_catalog(b"{}").is_err());
    }

    #[test]
    fn catalog_parse_clips_long_fields() {
        let long = "x".repeat(5000);
        let json = format!(r#"[{{"id":"a","name":"A","description":"{long}","repo":"o/a"}}]"#);
        let got = parse_catalog(json.as_bytes()).unwrap();
        assert_eq!(got[0].description.len(), MAX_FIELD_LEN);
    }

    #[test]
    fn version_ordering() {
        assert_eq!(compare_versions("1.10.0", "1.9.3"), Ordering::Greater);
        assert_eq!(compare_versions("1.0", "1.0.0"), Ordering::Equal);
        assert_eq!(compare_versions("0.9.9", "1.0.0"), Ordering::Less);
    }

    /// Live network check of the real GitHub endpoints and redirect hosts.
    /// Run manually: `cargo test -p jasper --lib plugin_catalog -- --ignored`.
    #[test]
    #[ignore]
    fn live_catalog_and_release_download() {
        let cat = parse_catalog(&fetch(CATALOG_URL, MAX_CATALOG_BYTES).unwrap()).unwrap();
        assert!(cat.len() > 1000, "catalog has {} entries", cat.len());
        let dv = cat
            .iter()
            .find(|e| e.id == "dataview")
            .expect("dataview listed");
        let m = fetch(&latest_manifest_url(&dv.repo).unwrap(), MAX_MANIFEST_BYTES).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&m).unwrap();
        let version = v["version"].as_str().unwrap();
        let js = fetch(
            &release_file_url(&dv.repo, version, "main.js").unwrap(),
            MAX_MAIN_JS_BYTES,
        )
        .unwrap();
        assert!(js.len() > 10_000);
    }
}
