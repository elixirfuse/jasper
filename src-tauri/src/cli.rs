//! CLI request parsing, vault resolution, and dispatch (EH-0006).
//!
//! This module is the **pure, I/O-free** core of the CLI subsystem. The tokio
//! socket daemon that actually reads/writes sockets lives in [`crate::cli_server`];
//! both the daemon and the single-instance plugin callback funnel through
//! [`dispatch_request`] so the two entry paths can't drift.
//!
//! ## Request shape
//! A CLI invocation looks like one of:
//!   - `jasper file=Notes/Welcome.md`
//!   - `jasper search="multi word query"`
//!   - `jasper vault=myvault file=Inbox/Todo.md`
//!   - `jasper toggle-bold`              (a bare command id)
//!   - `jasper`                          (tty → interactive; no-tty → no-op)
//!
//! `parse_cli_args` tokenizes (handling quoted values) and returns a
//! [`CliRequest`]. `resolve_target_vault` then maps the optional `vault=` arg +
//! the connection's `cwd` to a concrete registered vault. `dispatch_request`
//! emits the matching `cli://...` event for the frontend to act on.

use std::path::Path;

use crate::config::{resolve_vault, GlobalConfig, VaultEntry};

// ── Request model ───────────────────────────────────────

/// A parsed, vault-agnostic CLI request. The `vault` field is the optional
/// `vault=` argument (None = "resolve via cwd/active"); the rest is the verb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliRequest {
    /// `file=<rel-path>` — open a file in the editor.
    OpenFile {
        vault: Option<String>,
        rel_path: String,
    },
    /// `search="<query>"` — open the search panel seeded with a query.
    Search {
        vault: Option<String>,
        query: String,
    },
    /// A bare command id (e.g. `toggle-bold`) — invoke a registered command.
    Command { vault: Option<String>, id: String },
    /// No argv (tty=true) — interactive TUI mode (deferred; daemon replies
    /// "not yet supported").
    Interactive,
    /// No argv (tty=false) — nothing to do.
    None,
}

/// A `vault=` argument's resolution target — the explicit string the user gave.
/// Kept separate from the resolved [`VaultEntry`] so parsing stays pure.
pub type VaultArg = Option<String>;

// ── Argument parsing ────────────────────────────────────

/// Tokenize a CLI argv into structured tokens, handling quoted values. Splits
/// on whitespace outside double quotes; quotes are stripped from the value.
/// `key=value` tokens keep both halves; bare tokens stay whole. Pure.
fn tokenize(argv: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(argv.len());
    for raw in argv {
        // Skip argv[0] (the program name) — callers pass argv including it.
        // We handle that at the call site, not here, so this fn is uniform.
        let s = raw.trim();
        if s.is_empty() {
            continue;
        }
        out.push(strip_quotes(s));
    }
    out
}

/// Strip a single layer of surrounding double quotes (handles `search="a b"` →
/// `search=a b`). Single quotes are left intact (Obsidian uses double quotes).
fn strip_quotes(s: &str) -> String {
    if let Some(rest) = s.strip_prefix('"') {
        if let Some(inner) = rest.strip_suffix('"') {
            return inner.to_owned();
        }
    }
    s.to_owned()
}

/// Parse a `key=value` token, returning `(key, value)` or `None` for a bare
/// token. Only the first `=` splits, so values may contain `=`.
fn split_kv(tok: &str) -> Option<(&str, &str)> {
    tok.split_once('=')
}

/// Parse CLI argv (including argv[0]) into a [`CliRequest`]. Pure: no IO, no
/// state. `tty` selects between [`CliRequest::Interactive`] (tty, no args) and
/// [`CliRequest::None`] (no tty, no args). Recognized verbs are matched in
/// order: `file=`, `search=`, then a bare command id. An explicit `vault=` is
/// peeled off the front and attached to whichever verb wins.
pub fn parse_cli_args(argv: &[String], tty: bool) -> CliRequest {
    // Drop argv[0] (program name), then tokenize the rest.
    let rest: Vec<String> = if argv.is_empty() {
        Vec::new()
    } else {
        argv[1..].to_vec()
    };
    let toks = tokenize(&rest);
    if toks.is_empty() {
        return if tty {
            CliRequest::Interactive
        } else {
            CliRequest::None
        };
    }

    // Peel an optional leading `vault=<id|basename|path>`.
    let mut vault: VaultArg = None;
    let mut verbs = Vec::with_capacity(toks.len());
    for tok in &toks {
        if vault.is_none() {
            if let Some(("vault", v)) = split_kv(tok) {
                vault = Some(strip_quotes(v));
                continue;
            }
        }
        verbs.push(tok.clone());
    }

    // First recognized verb wins; remaining tokens are ignored (forward-compat).
    for tok in &verbs {
        if let Some(("file", v)) = split_kv(tok) {
            return CliRequest::OpenFile {
                vault,
                rel_path: strip_quotes(v),
            };
        }
        if let Some(("search", v)) = split_kv(tok) {
            return CliRequest::Search {
                vault,
                query: strip_quotes(v),
            };
        }
    }
    // No file=/search=: treat the first remaining bare token as a command id.
    if let Some(tok) = verbs.first() {
        return CliRequest::Command {
            vault,
            id: tok.clone(),
        };
    }
    // Only a `vault=` was given with no verb — treat as None (focus that vault
    // would be a future enhancement; for now it's a no-op).
    CliRequest::None
}

// ── Vault resolution ────────────────────────────────────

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
        | CliRequest::Command { vault, .. } => vault.as_deref(),
        // Interactive/None have no verb; still resolve for future use, but the
        // daemon short-circuits them before reaching here in practice.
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

// ── Dispatch ────────────────────────────────────────────

/// Outcome of a dispatch: either one or more events to emit, or a message to
/// write back to the CLI caller. The `events` carry the event name + a JSON
/// payload (already-serialized string) so the daemon/single-instance callback
/// can emit them without depending on serde_json::Value shape at this layer.
#[derive(Debug, Clone, PartialEq)]
pub enum DispatchOutcome {
    /// Emit these (name, json_payload) pairs to the frontend, in order.
    Events(Vec<(&'static str, String)>),
    /// Write this human-readable line back to the caller; emit nothing.
    Message(String),
}

/// Abstracts "emit a frontend event" so [`dispatch_request`] is testable without
/// an `AppHandle`. The real implementation (`AppEmitter`) wraps `app.emit`.
pub trait CliEmitter {
    fn emit(&self, name: &str, payload: &str);
}

/// Decide what to do with a [`CliRequest`] against the current vault state.
/// Pure: produces a [`DispatchOutcome`] the caller then emits/writes. This is
/// the single funnel for both the single-instance callback and the socket daemon.
///
/// `active_id` is the currently-open vault id (if any). When the resolved target
/// differs from it, the outcome starts with a `cli://open-vault` event so the
/// frontend switches vaults before handling the verb.
pub fn dispatch_request(
    cfg: &GlobalConfig,
    request: &CliRequest,
    cwd: &str,
    active_id: Option<&str>,
) -> DispatchOutcome {
    match request {
        CliRequest::Interactive => {
            DispatchOutcome::Message("interactive TUI mode is not yet supported".to_owned())
        }
        CliRequest::None => DispatchOutcome::Message("no command".to_owned()),
        CliRequest::OpenFile { .. } | CliRequest::Search { .. } | CliRequest::Command { .. } => {
            let Some((vault_id, _entry)) = resolve_target_vault(cfg, request, cwd, active_id)
            else {
                return DispatchOutcome::Message(
                    "no matching vault found (register one or pass vault=<id|name>)".to_owned(),
                );
            };
            let mut events: Vec<(&'static str, String)> = Vec::new();
            // If the target vault isn't already active, open it first.
            if active_id != Some(vault_id.as_str()) {
                events.push(("cli://open-vault", format!("\"{vault_id}\"")));
            }
            match request {
                CliRequest::OpenFile { rel_path, .. } => {
                    events.push((
                        "cli://open-file",
                        format!(
                            "{{\"vault_id\":\"{}\",\"rel_path\":\"{}\"}}",
                            vault_id,
                            json_escape(rel_path)
                        ),
                    ));
                    events // open-vault (maybe) + open-file
                }
                CliRequest::Search { query, .. } => {
                    events.push((
                        "cli://search",
                        format!(
                            "{{\"vault_id\":\"{}\",\"query\":\"{}\"}}",
                            vault_id,
                            json_escape(query)
                        ),
                    ));
                    events
                }
                CliRequest::Command { id, .. } => {
                    events.push((
                        "cli://command",
                        format!(
                            "{{\"vault_id\":\"{}\",\"id\":\"{}\"}}",
                            vault_id,
                            json_escape(id)
                        ),
                    ));
                    events
                }
                // Unreachable: matched by the guard above.
                _ => unreachable!(),
            }
            .into()
        }
    }
}

/// Minimal JSON string escaper for the few payloads dispatch builds by hand.
/// Avoids pulling serde_json into the hot path for two-field objects; the
/// payloads are simple enough that hand-escaping is clear and stays auditable.
fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

impl From<Vec<(&'static str, String)>> for DispatchOutcome {
    fn from(events: Vec<(&'static str, String)>) -> Self {
        DispatchOutcome::Events(events)
    }
}

// ── Tests ───────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{GlobalConfig, VaultEntry};

    fn argv(items: &[&str]) -> Vec<String> {
        std::iter::once("jasper")
            .chain(items.iter().copied())
            .map(String::from)
            .collect()
    }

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
                },
            );
        }
        cfg
    }

    // ── parse_cli_args ──
    #[test]
    fn parse_file_unquoted() {
        let r = parse_cli_args(&argv(&["file=Notes/Welcome.md"]), false);
        assert_eq!(
            r,
            CliRequest::OpenFile {
                vault: None,
                rel_path: "Notes/Welcome.md".into()
            }
        );
    }

    #[test]
    fn parse_search_quoted_preserves_spaces() {
        let r = parse_cli_args(&argv(&["search=\"multi word query\""]), false);
        assert_eq!(
            r,
            CliRequest::Search {
                vault: None,
                query: "multi word query".into()
            }
        );
    }

    #[test]
    fn parse_vault_then_file() {
        let r = parse_cli_args(&argv(&["vault=myvault", "file=Inbox/Todo.md"]), false);
        assert_eq!(
            r,
            CliRequest::OpenFile {
                vault: Some("myvault".into()),
                rel_path: "Inbox/Todo.md".into()
            }
        );
    }

    #[test]
    fn parse_vault_quoted_value() {
        let r = parse_cli_args(&argv(&["vault=\"my vault\"", "file=x.md"]), false);
        assert_eq!(
            r,
            CliRequest::OpenFile {
                vault: Some("my vault".into()),
                rel_path: "x.md".into()
            }
        );
    }

    #[test]
    fn parse_bare_command_id() {
        let r = parse_cli_args(&argv(&["toggle-bold"]), false);
        assert_eq!(
            r,
            CliRequest::Command {
                vault: None,
                id: "toggle-bold".into()
            }
        );
    }

    #[test]
    fn parse_empty_tty_is_interactive() {
        assert_eq!(parse_cli_args(&argv(&[]), true), CliRequest::Interactive);
    }

    #[test]
    fn parse_empty_no_tty_is_none() {
        assert_eq!(parse_cli_args(&argv(&[]), false), CliRequest::None);
    }

    #[test]
    fn parse_drops_argv0() {
        // argv[0] is the program name; even if it looked like a verb it's dropped.
        let r = parse_cli_args(&["jasper".into(), "file=x.md".into()], false);
        assert_eq!(
            r,
            CliRequest::OpenFile {
                vault: None,
                rel_path: "x.md".into()
            }
        );
    }

    #[test]
    fn parse_vault_only_is_none() {
        // A bare `vault=x` with no verb is a no-op for now.
        assert_eq!(parse_cli_args(&argv(&["vault=x"]), false), CliRequest::None);
    }

    #[test]
    fn parse_file_with_equals_in_value() {
        // Only the first `=` splits; `=` in a value survives.
        let r = parse_cli_args(&argv(&["search=a=b=c"]), false);
        assert_eq!(
            r,
            CliRequest::Search {
                vault: None,
                query: "a=b=c".into()
            }
        );
    }

    // ── resolve_target_vault ──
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
        // Build a real temp vault so canonicalize works for the ancestor check.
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

    // ── dispatch_request ──
    #[test]
    fn dispatch_open_file_same_vault_emits_only_open_file() {
        let cfg = cfg_with_vaults(&["/v/a"]);
        let id = cfg.vaults.keys().next().unwrap().clone();
        let req = CliRequest::OpenFile {
            vault: Some(id.clone()),
            rel_path: "Note.md".into(),
        };
        let out = dispatch_request(&cfg, &req, "", Some(&id));
        match out {
            DispatchOutcome::Events(ev) => {
                assert_eq!(ev.len(), 1, "no open-vault when already active");
                assert_eq!(ev[0].0, "cli://open-file");
                assert!(ev[0].1.contains("\"rel_path\":\"Note.md\""));
            }
            _ => panic!("expected Events"),
        }
    }

    #[test]
    fn dispatch_open_file_different_vault_emits_open_vault_first() {
        let cfg = cfg_with_vaults(&["/v/a", "/v/b"]);
        let target = cfg.vaults.keys().nth(1).unwrap().clone();
        let active = cfg.vaults.keys().next().unwrap().clone();
        let req = CliRequest::OpenFile {
            vault: Some(target.clone()),
            rel_path: "N.md".into(),
        };
        let out = dispatch_request(&cfg, &req, "", Some(&active));
        match out {
            DispatchOutcome::Events(ev) => {
                assert_eq!(ev.len(), 2);
                assert_eq!(ev[0].0, "cli://open-vault");
                assert_eq!(ev[1].0, "cli://open-file");
            }
            _ => panic!("expected Events"),
        }
    }

    #[test]
    fn dispatch_unresolvable_vault_is_message() {
        let cfg = cfg_with_vaults(&["/v/a", "/v/b"]);
        let req = CliRequest::OpenFile {
            vault: None,
            rel_path: "x.md".into(),
        };
        let out = dispatch_request(&cfg, &req, "/unrelated", None);
        assert!(matches!(out, DispatchOutcome::Message(_)));
    }

    #[test]
    fn dispatch_interactive_is_message() {
        let cfg = cfg_with_vaults(&["/v/a"]);
        let out = dispatch_request(&cfg, &CliRequest::Interactive, "", None);
        match out {
            DispatchOutcome::Message(m) => assert!(m.contains("not yet supported")),
            _ => panic!("expected Message"),
        }
    }

    #[test]
    fn json_escape_handles_quotes_and_control() {
        assert_eq!(json_escape("a\"b"), "a\\\"b");
        assert_eq!(json_escape("a\\b"), "a\\\\b");
        assert_eq!(json_escape("a\nb"), "a\\nb");
        assert_eq!(json_escape("plain"), "plain");
    }
}
