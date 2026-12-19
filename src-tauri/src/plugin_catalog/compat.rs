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
/// `crypto` is the Web-Crypto-equivalent subset in `node_crypto.js` (user
/// decision, 2026-12-18): random values, sync digests, a constant-time
/// compare. It must never grow members with native or key-storage capability.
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
    "crypto",
    "node:crypto",
    // node_standins.js: the frozen process global and a TextDecoder-backed
    // StringDecoder. Per-plugin refusing stand-ins (child_process, net, ...)
    // are NOT listed: they load but cannot run anything.
    "process",
    "node:process",
    "string_decoder",
    "node:string_decoder",
    // Pure-JS stream, bounded Web-CompressionStream zlib, and Jasper-native API.
    "stream",
    "node:stream",
    "zlib",
    "node:zlib",
    "jasper",
];
const MAX_REPORTED: usize = 20;
const MAX_MODULE_LEN: usize = 100;

/// Reported (in `unsupported_modules`) when a bundle reaches for Electron's
/// global `window.require`. Jasper sets it only while a plugin's `main.js`
/// is first evaluated, to that plugin's own restricted `require`; later it is
/// absent. So a bundle that calls it expects Node modules Jasper mostly does
/// not have (Importer 3.2.0 fails at eval on `node:original-fs`), or loses a
/// feature at run time. It is a pseudo-entry rather than a separate field so
/// the existing warning shows it without a UI change.
const WINDOW_REQUIRE: &str = "window.require";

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
    if uses_window_require(main_js) {
        found.insert(WINDOW_REQUIRE.to_owned());
    }
    Compat {
        desktop_only,
        unsupported_modules: found.into_iter().collect(),
    }
}

/// `window.require` as a whole identifier (not `window.requireApiVersion`).
fn uses_window_require(main_js: &[u8]) -> bool {
    let needle = WINDOW_REQUIRE.as_bytes();
    let mut i = 0;
    while let Some(pos) = find(&main_js[i..], needle) {
        let end = i + pos + needle.len();
        let next = main_js.get(end).copied();
        if !next.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$') {
            return true;
        }
        i = end;
    }
    false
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

    /// `crypto` is the Web Crypto subset (node_crypto.js), so Copilot's ten
    /// `require("crypto")` no longer warn; the modules that reach the network,
    /// processes or a fresh JS realm still do.
    #[test]
    fn crypto_is_supported_but_network_and_process_modules_are_not() {
        assert!(scan(br#"require("crypto");require('node:crypto')"#, false).is_clean());
        let denied = [
            "child_process",
            "electron",
            "net",
            "http",
            "https",
            "tls",
            "vm",
            "@codemirror/collab",
        ];
        let js: String = denied
            .iter()
            .map(|m| format!("require(\"{m}\");"))
            .collect();
        let mut want: Vec<&str> = denied.to_vec();
        want.sort_unstable();
        assert_eq!(scan(js.as_bytes(), false).unsupported_modules, want);
    }

    /// `process` and `string_decoder` come from node_standins.js for every
    /// plugin; the refusing per-plugin stand-ins (`readline`, `async_hooks`)
    /// still warn, since they cannot do their job.
    #[test]
    fn process_and_string_decoder_are_supported_refusing_standins_are_not() {
        let js = br#"require("process");require("node:process");require("string_decoder");require("node:string_decoder")"#;
        assert!(scan(js, false).is_clean());
        let c = scan(br#"require("readline");require("node:async_hooks")"#, false);
        assert_eq!(c.unsupported_modules, ["node:async_hooks", "readline"]);
    }

    /// The loader does not bundle `@codemirror/collab` (`require` throws), so
    /// a plugin that needs it must be flagged before it is trusted.
    #[test]
    fn codemirror_collab_is_reported_as_unsupported() {
        let c = scan(br#"require("@codemirror/collab")"#, false);
        assert_eq!(c.unsupported_modules, ["@codemirror/collab"]);
    }

    /// Importer calls it unguarded at eval; QuickAdd and Templater hold it in
    /// a variable (`let e=window.require`), which no `require("x")` scan sees.
    #[test]
    fn window_require_is_reported() {
        let c = scan(
            br#"var c=window.require("node:crypto"),f=window.require("node:original-fs");"#,
            false,
        );
        assert_eq!(c.unsupported_modules, ["node:original-fs", WINDOW_REQUIRE]);
        let c = scan(br#"let e=window.require;return e?e(t):null"#, false);
        assert_eq!(c.unsupported_modules, [WINDOW_REQUIRE]);
        assert!(!c.is_clean());
    }

    #[test]
    fn window_require_lookalikes_are_not_reported() {
        let js = br#"var o=require("obsidian");o.requireApiVersion("1.4.0");window.requireX=1;window.require_=2"#;
        assert!(scan(js, false).is_clean());
    }

    #[test]
    fn stream_zlib_and_jasper_are_clean_but_gated_modules_still_warn() {
        assert!(scan(
            br#"require("stream");require("node:stream");require("zlib");require("node:zlib");require("jasper")"#,
            false
        )
        .is_clean());
        let c = scan(
            br#"require("child_process");require("http");require("https");require("electron");require("net");require("tls");require("vm");require("@codemirror/collab")"#,
            false,
        );
        assert_eq!(
            c.unsupported_modules,
            [
                "@codemirror/collab",
                "child_process",
                "electron",
                "http",
                "https",
                "net",
                "tls",
                "vm"
            ]
        );
    }

    #[test]
    fn unterminated_or_huge_strings_are_ignored() {
        let long = format!("require(\"{}\")", "a".repeat(MAX_MODULE_LEN + 5));
        assert!(scan(long.as_bytes(), false).is_clean());
        assert!(scan(b"require(\"fs", false).is_clean());
        assert!(scan(b"require(", false).is_clean());
    }
}
