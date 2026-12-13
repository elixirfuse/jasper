//! Pre-enable compatibility hint for a downloaded plugin. Obsidian plugins
//! are esbuild CommonJS bundles that leave their externals as literal
//! `require("<module>")` calls, so a substring scan finds the modules a
//! plugin asks the host for.
//!
//! This is a heuristic, not a verdict: a guarded `require("electron")`
//! behind `Platform.isDesktopApp` may never run, and a computed
//! `require(name)` is invisible. It only feeds a warning the user sees
//! before the plugin is trusted.

use serde::Serialize;

/// Module ids `plugin_loader.js` resolves safely (Obsidian, shared CM6/Lezer,
/// and pure-JS sandbox-neutral polyfills). Keep in step with `plugin_loader.js`.
/// Deliberately omits `fs`, `os`, `electron`, `child_process`, `net`, `http`, etc.
/// so plugins needing OS/filesystem/Node features still surface a warning.
const SUPPORTED: &[&str] = &[
    "obsidian",
    "@codemirror/autocomplete",
    "@codemirror/commands",
    "@codemirror/language",
    "@codemirror/lint",
    "@codemirror/search",
    "@codemirror/state",
    "@codemirror/text",
    "@codemirror/view",
    "@codemirror/closebrackets",
    "@codemirror/comment",
    "@codemirror/fold",
    "@codemirror/gutter",
    "@codemirror/highlight",
    "@codemirror/history",
    "@codemirror/matchbrackets",
    "@codemirror/panel",
    "@codemirror/rangeset",
    "@codemirror/rectangular-selection",
    "@codemirror/stream-parser",
    "@codemirror/tooltip",
    "@lezer/common",
    "@lezer/lr",
    "@lezer/highlight",
    "path",
    "node:path",
    "events",
    "node:events",
    "util",
    "node:util",
    "buffer",
    "node:buffer",
    "url",
    "node:url",
    "querystring",
    "node:querystring",
];
const MAX_REPORTED: usize = 20;
const MAX_MODULE_LEN: usize = 100;

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Compat {
    /// `manifest.isDesktopOnly`: Obsidian's own hint that the plugin uses
    /// Node/Electron.
    pub desktop_only: bool,
    /// Literal `require("x")` targets Jasper does not provide (or warns on), sorted.
    pub unsupported_modules: Vec<String>,
}

impl Compat {
    pub fn is_clean(&self) -> bool {
        !self.desktop_only && self.unsupported_modules.is_empty()
    }
}

pub fn scan(main_js: &[u8], desktop_only: bool) -> Compat {
    let mut found = std::collections::BTreeSet::new();
    let needle = b"require(";
    let mut i = 0;
    while let Some(pos) = find(&main_js[i..], needle) {
        i += pos + needle.len();
        let rest = &main_js[i..];
        let start = rest
            .iter()
            .position(|b| !b.is_ascii_whitespace())
            .unwrap_or(rest.len());
        let Some(&quote) = rest.get(start) else { break };
        if !matches!(quote, b'"' | b'\'' | b'`') {
            continue;
        }
        let body = &rest[start + 1..];
        let Some(end) = body
            .iter()
            .take(MAX_MODULE_LEN + 1)
            .position(|&b| b == quote)
        else {
            continue;
        };
        let Ok(name) = std::str::from_utf8(&body[..end]) else {
            continue;
        };
        // Relative paths are bundle-internal; only bare module ids matter.
        if name.is_empty() || name.starts_with('.') || SUPPORTED.contains(&name) {
            continue;
        }
        if name.bytes().all(|b| b.is_ascii_graphic()) {
            found.insert(name.to_owned());
            if found.len() >= MAX_REPORTED {
                break;
            }
        }
    }
    Compat {
        desktop_only,
        unsupported_modules: found.into_iter().collect(),
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_obsidian_cm6_and_pure_js_polyfills_are_clean() {
        let js = br#"var o=require("obsidian");var v=require('@codemirror/view');require("@codemirror/search");require("path");require("node:events");require("./local")"#;
        assert!(scan(js, false).is_clean());
    }

    #[test]
    fn node_and_electron_requires_are_reported() {
        let js = br#"const fs=require("fs"),e=require(`electron`);
            require("node:child_process");require("fs");require(name);require("os")"#;
        let c = scan(js, true);
        assert!(c.desktop_only);
        assert_eq!(
            c.unsupported_modules,
            ["electron", "fs", "node:child_process", "os"]
        );
        assert!(!c.is_clean());
    }

    /// The loader does not bundle `@codemirror/collab` (`require` throws), so
    /// a plugin that needs it must be flagged before it is trusted.
    #[test]
    fn codemirror_collab_is_reported_as_unsupported() {
        let c = scan(br#"require("@codemirror/collab")"#, false);
        assert_eq!(c.unsupported_modules, ["@codemirror/collab"]);
    }

    #[test]
    fn unterminated_or_huge_strings_are_ignored() {
        let long = format!("require(\"{}\")", "a".repeat(MAX_MODULE_LEN + 5));
        assert!(scan(long.as_bytes(), false).is_clean());
        assert!(scan(b"require(\"fs", false).is_clean());
        assert!(scan(b"require(", false).is_clean());
    }
}
