//! Community theme discovery & manifest validation (theme system, Phase C).
//!
//! Scope: scan `<vaultRoot>/.jasper/themes/<name>/{manifest.json,theme.css}`,
//! validate each manifest against Obsidian's theme-manifest shape
//! (`{name,version,minAppVersion,author}`), and enforce Obsidian's rule that
//! `manifest.name` equals the folder name. Mirrors [`crate::plugins`]'s posture:
//! a malformed/oversized/foreign-named theme is skipped with a stderr warning
//! rather than aborting the whole scan, and every untrusted read is size-capped.
//!
//! Security ([`contains_remote_reference`]): `theme.css` is untrusted (a vault
//! is often a synced folder). The webview CSP already blocks off-origin fetches
//! from CSS (no remote origin in `img-src`/`font-src`/`style-src`), so a theme
//! cannot phone home. This guard is defense-in-depth mirroring Obsidian's
//! "no remote resources" theme policy: it rejects the whole file at read time
//! if it references a remote resource, so a CSP regression can't silently open
//! the exfiltration path. See `commands::themes::read_theme_css`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::VAULT_CONFIG_DIR;

/// Subdirectory (under `.jasper/`) holding one folder per installed theme.
const THEMES_SUBDIR: &str = "themes";
/// Manifest filename inside each theme folder (Obsidian's `xb` constant).
const MANIFEST_FILE: &str = "manifest.json";
/// Stylesheet filename inside each theme folder (Obsidian's `Sb` constant).
pub const THEME_CSS_FILE: &str = "theme.css";
/// A manifest is a small hand-authored JSON file; reject anything larger
/// rather than parse it, bounding memory for a hostile `.jasper/themes/` tree.
const MAX_MANIFEST_SIZE: u64 = 256 * 1024; // 256 KB
/// theme.css is hand-authored CSS. 1 MB is generous (Obsidian's largest
/// community themes are ~200-400 KB); past this we refuse rather than slurp.
pub const MAX_THEME_CSS_SIZE: u64 = 1024 * 1024; // 1 MB
/// Upper bound on themes returned by [`scan_themes`]. Bounds syscalls +
/// retained structs for a hostile tree with hundreds of thousands of folders.
const MAX_SCANNED_THEMES: usize = 256;

/// One discovered theme's manifest. Field names match Obsidian's theme
/// `manifest.json` via `camelCase` rename.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeManifest {
    pub name: String,
    pub version: String,
    pub min_app_version: String,
    pub author: String,
    /// Absolute path to the theme's install directory
    /// (`<vaultRoot>/.jasper/themes/<name>`). NOT part of the on-disk
    /// `manifest.json`; populated by `list_themes` so the frontend can call
    /// `read_theme_css`. Defaults to empty when read straight from disk.
    #[serde(default)]
    pub dir: String,
    /// Catch-all for unknown manifest keys (forward-compat), matching
    /// `PluginManifest::extra`.
    #[serde(flatten)]
    pub extra: std::collections::HashMap<String, serde_json::Value>,
}

/// A manifest paired with the absolute directory it was discovered in.
#[derive(Debug, Clone)]
pub struct DiscoveredTheme {
    pub manifest: ThemeManifest,
    pub dir: PathBuf,
}

/// Why a candidate theme folder was rejected. Every variant is non-fatal to
/// the overall scan — [`scan_themes`] logs and skips.
#[derive(Debug, thiserror::Error)]
pub enum ThemeManifestError {
    #[error("io error: {0}")]
    Io(String),
    #[error("json error: {0}")]
    Json(String),
    #[error("manifest.json too large ({0} bytes, max {MAX_MANIFEST_SIZE})")]
    TooLarge(u64),
    #[error("missing or empty required field: {0}")]
    InvalidField(&'static str),
    /// Obsidian requires the manifest `name` to equal the folder name.
    #[error("manifest name {name:?} does not match folder {folder:?}")]
    NameMismatch { name: String, folder: String },
}

impl From<std::io::Error> for ThemeManifestError {
    fn from(e: std::io::Error) -> Self {
        ThemeManifestError::Io(e.to_string())
    }
}
impl From<serde_json::Error> for ThemeManifestError {
    fn from(e: serde_json::Error) -> Self {
        ThemeManifestError::Json(e.to_string())
    }
}

/// `<vault>/.jasper/themes`. `root` must already be canonical.
pub fn themes_dir(root: &Path) -> PathBuf {
    root.join(VAULT_CONFIG_DIR).join(THEMES_SUBDIR)
}

/// Read, parse, and validate one theme `manifest.json`. `folder` is the theme
/// folder's own name; the manifest's `name` must equal it (Obsidian's rule).
pub fn load_theme_manifest(
    manifest_path: &Path,
    folder: &str,
) -> Result<ThemeManifest, ThemeManifestError> {
    let meta = std::fs::metadata(manifest_path)?;
    if meta.len() > MAX_MANIFEST_SIZE {
        return Err(ThemeManifestError::TooLarge(meta.len()));
    }
    let raw = std::fs::read_to_string(manifest_path)?;
    let manifest: ThemeManifest = serde_json::from_str(&raw)?;
    validate_theme_manifest(&manifest, folder)?;
    Ok(manifest)
}

/// Reject a manifest with an empty required field, or whose `name` differs
/// from its folder. `serde` already rejects payloads missing a key entirely
/// (no `#[serde(default)]` on the required fields).
fn validate_theme_manifest(m: &ThemeManifest, folder: &str) -> Result<(), ThemeManifestError> {
    if m.name.trim().is_empty() {
        return Err(ThemeManifestError::InvalidField("name"));
    }
    if m.version.trim().is_empty() {
        return Err(ThemeManifestError::InvalidField("version"));
    }
    if m.min_app_version.trim().is_empty() {
        return Err(ThemeManifestError::InvalidField("minAppVersion"));
    }
    if m.author.trim().is_empty() {
        return Err(ThemeManifestError::InvalidField("author"));
    }
    if m.name != folder {
        return Err(ThemeManifestError::NameMismatch {
            name: m.name.clone(),
            folder: folder.to_owned(),
        });
    }
    Ok(())
}

/// Scan `<vaultRoot>/.jasper/themes/*/manifest.json`, one [`DiscoveredTheme`]
/// per subfolder whose manifest parses, validates, and whose `name` matches
/// the folder. Missing `.jasper/themes/` yields an empty list. Sorted by name.
pub fn scan_themes(root: &Path) -> Vec<DiscoveredTheme> {
    let base = themes_dir(root);
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(&base) {
        Ok(entries) => entries,
        Err(_) => return out,
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_SCANNED_THEMES {
            eprintln!("[themes] theme scan hit cap ({MAX_SCANNED_THEMES}); ignoring rest");
            break;
        }
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let folder = match dir.file_name().and_then(|s| s.to_str()) {
            Some(f) => f.to_owned(),
            None => continue,
        };
        let manifest_path = dir.join(MANIFEST_FILE);
        match load_theme_manifest(&manifest_path, &folder) {
            Ok(manifest) => out.push(DiscoveredTheme { manifest, dir }),
            Err(e) => eprintln!("[themes] skipping {}: {e}", dir.display()),
        }
    }
    out.sort_by(|a, b| a.manifest.name.cmp(&b.manifest.name));
    out
}

/// Whether untrusted CSS references a remote resource we refuse to load:
/// a CSS `@import`, or any `url(...)` whose target is off-origin
/// (`http:`, `https:`, or protocol-relative `//`). Whitespace- and
/// quote-tolerant. Relative, `data:`, `jasper-vault:`, and `asset:` targets
/// are allowed. Case-insensitive. Used to reject the WHOLE file (auditable,
/// matching Obsidian's no-remote-resources policy) rather than silently
/// stripping parts of it.
pub fn contains_remote_reference(css: &str) -> bool {
    // Normalize first so comment/escape tricks (`@\69mport`, `url(/*x*/http:`)
    // can't hide a remote reference from the literal scan below.
    let lower = normalize_css(css);
    // `@import` (any form: `@import "x"`, `@import url(...)`) — Obsidian bans
    // these outright in themes; a bundled theme never needs one.
    if lower.contains("@import") {
        return true;
    }
    // Scan every `url(` occurrence and inspect the argument's scheme.
    let bytes = lower.as_bytes();
    let mut i = 0;
    while let Some(rel) = lower[i..].find("url(") {
        let mut j = i + rel + 4; // just past "url("
                                 // Skip whitespace and an optional opening quote.
        while j < bytes.len() && (bytes[j] as char).is_whitespace() {
            j += 1;
        }
        if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
            j += 1;
            while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                j += 1;
            }
        }
        let arg = &lower[j..];
        if arg.starts_with("http:") || arg.starts_with("https:") || arg.starts_with("//") {
            return true;
        }
        i = i + rel + 4;
    }
    false
}

/// Lowercase, strip `/* */` comments, and decode CSS hex escapes (`\69 `) and
/// simple backslash escapes so the remote-reference scan sees what the CSS
/// parser would. Conservative: unknown constructs are kept verbatim.
fn normalize_css(css: &str) -> String {
    let mut no_comments = String::with_capacity(css.len());
    let b: Vec<char> = css.chars().collect();
    let mut i = 0;
    while i < b.len() {
        if b[i] == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i < b.len() && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
            continue;
        }
        no_comments.push(b[i]);
        i += 1;
    }
    let c: Vec<char> = no_comments.chars().collect();
    let mut out = String::with_capacity(c.len());
    let mut i = 0;
    while i < c.len() {
        if c[i] == '\\' && i + 1 < c.len() {
            let mut j = i + 1;
            let mut hex = String::new();
            while j < c.len() && hex.len() < 6 && c[j].is_ascii_hexdigit() {
                hex.push(c[j]);
                j += 1;
            }
            if !hex.is_empty() {
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
                if j < c.len() && c[j].is_whitespace() {
                    j += 1; // single whitespace terminator belongs to the escape
                }
                i = j;
            } else {
                out.push(c[i + 1]);
                i += 2;
            }
            continue;
        }
        out.push(c[i]);
        i += 1;
    }
    out.to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_theme(root: &Path, folder: &str, manifest: &str, css: &str) {
        let dir = themes_dir(root).join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
        std::fs::write(dir.join(THEME_CSS_FILE), css).unwrap();
    }

    fn manifest(name: &str) -> String {
        format!(r#"{{"name":"{name}","version":"1.0.0","minAppVersion":"0.1.0","author":"Jane"}}"#)
    }

    #[test]
    fn scan_missing_themes_dir_yields_empty() {
        let vault = tempfile::tempdir().unwrap();
        assert!(scan_themes(vault.path()).is_empty());
    }

    #[test]
    fn scan_finds_well_formed_theme() {
        let vault = tempfile::tempdir().unwrap();
        write_theme(vault.path(), "my-theme", &manifest("my-theme"), "body{}");
        let found = scan_themes(vault.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest.name, "my-theme");
        assert_eq!(found[0].manifest.author, "Jane");
    }

    #[test]
    fn scan_rejects_name_folder_mismatch() {
        let vault = tempfile::tempdir().unwrap();
        // Folder "folder-a" but manifest name "other" — Obsidian rejects this.
        write_theme(vault.path(), "folder-a", &manifest("other"), "body{}");
        assert!(scan_themes(vault.path()).is_empty());
    }

    #[test]
    fn scan_skips_missing_required_field() {
        let vault = tempfile::tempdir().unwrap();
        let dir = themes_dir(vault.path()).join("t");
        std::fs::create_dir_all(&dir).unwrap();
        // Missing "author".
        std::fs::write(
            dir.join(MANIFEST_FILE),
            r#"{"name":"t","version":"1.0.0","minAppVersion":"0.1.0"}"#,
        )
        .unwrap();
        assert!(scan_themes(vault.path()).is_empty());
    }

    #[test]
    fn scan_skips_empty_required_field() {
        let vault = tempfile::tempdir().unwrap();
        write_theme(
            vault.path(),
            "blank",
            r#"{"name":"blank","version":"","minAppVersion":"0.1.0","author":"A"}"#,
            "body{}",
        );
        assert!(scan_themes(vault.path()).is_empty());
    }

    #[test]
    fn scan_skips_non_json_manifest() {
        let vault = tempfile::tempdir().unwrap();
        write_theme(vault.path(), "bad", "not json", "body{}");
        assert!(scan_themes(vault.path()).is_empty());
    }

    #[test]
    fn load_rejects_oversized_manifest() {
        let vault = tempfile::tempdir().unwrap();
        let dir = themes_dir(vault.path()).join("huge");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(MANIFEST_FILE);
        std::fs::write(&path, "x".repeat((MAX_MANIFEST_SIZE + 1) as usize)).unwrap();
        assert!(matches!(
            load_theme_manifest(&path, "huge"),
            Err(ThemeManifestError::TooLarge(_))
        ));
    }

    #[test]
    fn remote_reference_detection() {
        // Rejected: remote url() in various forms + @import.
        assert!(contains_remote_reference(
            "body{background:url(https://evil.example/x.png)}"
        ));
        assert!(contains_remote_reference(
            "body{background:url( 'http://evil/x' )}"
        ));
        assert!(contains_remote_reference(
            "a{cursor:url(//evil/x.cur),auto}"
        ));
        assert!(contains_remote_reference(
            "@import url('https://evil/x.css');"
        ));
        assert!(contains_remote_reference("@IMPORT 'x.css';"));
        assert!(contains_remote_reference(
            "div{background:URL(HTTPS://EVIL/x)}"
        ));
        // Allowed: relative, data:, jasper-vault:, asset:.
        assert!(!contains_remote_reference("body{background:url(bg.png)}"));
        assert!(!contains_remote_reference(
            "body{background:url('./img/bg.png')}"
        ));
        assert!(!contains_remote_reference(
            "body{background:url(data:image/png;base64,AAAA)}"
        ));
        assert!(!contains_remote_reference(
            "body{background:url(jasper-vault://x)}"
        ));
        assert!(!contains_remote_reference("body{color:var(--text-normal)}"));
    }

    #[test]
    fn remote_reference_detection_survives_comment_and_escape_tricks() {
        assert!(contains_remote_reference(
            "@\\69mport 'https://evil/x.css';"
        ));
        assert!(contains_remote_reference(
            "a{background:url(/*x*/https://evil/x)}"
        ));
        assert!(contains_remote_reference(
            "a{background:u\\72l(https://evil/x)}"
        ));
        assert!(!contains_remote_reference("/* @import 'x' */ a{color:red}"));
    }

    #[test]
    fn scan_stops_at_cap() {
        let vault = tempfile::tempdir().unwrap();
        for i in 0..(MAX_SCANNED_THEMES + 5) {
            let name = format!("t{i:04}");
            write_theme(vault.path(), &name, &manifest(&name), "body{}");
        }
        assert_eq!(scan_themes(vault.path()).len(), MAX_SCANNED_THEMES);
    }
}
