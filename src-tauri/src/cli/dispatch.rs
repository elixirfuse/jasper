//! Request dispatching and outcome definition.

use super::args::CliRequest;
use super::resolution::resolve_target_vault;
use crate::config::GlobalConfig;

/// Command ids a `jasper command=<id>` CLI call is allowed to invoke. Any local
/// process reaching the socket can send one, so this is a trust boundary:
/// default-deny, only navigation / search / view-toggle commands. Destructive or
/// file-mutating actions are intentionally absent. Mirror of the JS
/// `_CLI_ALLOWED_COMMANDS` set (src/js/listeners.js) — keep both in sync.
const CLI_ALLOWED_COMMANDS: &[&str] = &[
    "open-quick-switcher",
    "open-command-palette",
    "open-settings",
    "toggle-reading-view",
    "toggle-left-sidebar",
    "toggle-right-sidebar",
    "open-graph-view",
    "search-in-vault",
    "open-daily-note",
    "open-weekly-note",
    "open-monthly-note",
    "open-quarterly-note",
    "open-prev-periodic-note",
    "open-next-periodic-note",
    "create-new-note",
    "new-tab",
    "split-right",
    "split-down",
];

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
    /// Run this vault verb against the (already active) target vault. The
    /// daemon executes it through the mutation worker (`cli_server::ops_exec`).
    Op(super::ops::VaultOp),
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
        // The socket daemon intercepts `CliRequest::Interactive` before it
        // reaches this function (EH-0009: the TUI loop is I/O-bound — reading
        // raw keystrokes off the socket — so it can't be expressed as a pure
        // `DispatchOutcome`). This arm is an unreachable-in-practice fallback
        // for any other caller (e.g. the single-instance relaunch path, which
        // always passes `tty=false` and so never produces `Interactive`).
        CliRequest::Interactive => DispatchOutcome::Message(
            "interactive TUI mode is handled by the daemon's connection loop".to_owned(),
        ),
        CliRequest::None => DispatchOutcome::Message("no command".to_owned()),
        CliRequest::Op {
            op: super::ops::VaultOp::Usage(m),
            ..
        } => DispatchOutcome::Message(m.clone()),
        CliRequest::Op { op, .. } => {
            let Some((vault_id, entry)) = resolve_target_vault(cfg, request, cwd, active_id) else {
                return DispatchOutcome::Message(
                    "no matching vault found (register one or pass vault=<id|name>)".to_owned(),
                );
            };
            // One process-wide vault identity: verbs only act on the vault the
            // app has open, never switch it underneath the user.
            if active_id != Some(vault_id.as_str()) {
                return DispatchOutcome::Message(format!(
                    "vault {} is not open in Jasper; open it first",
                    entry.path
                ));
            }
            DispatchOutcome::Op(op.clone())
        }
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
                let p = serde_json::json!(vault_id).to_string();
                events.push(("cli://open-vault", p));
            }
            match request {
                CliRequest::OpenFile { rel_path, .. } => {
                    let p = serde_json::json!({
                        "vault_id": vault_id,
                        "rel_path": rel_path,
                    })
                    .to_string();
                    events.push(("cli://open-file", p));
                    events
                }
                CliRequest::Search { query, .. } => {
                    let p = serde_json::json!({
                        "vault_id": vault_id,
                        "query": query,
                    })
                    .to_string();
                    events.push(("cli://search", p));
                    events
                }
                CliRequest::Command { id, .. } => {
                    // Defense-in-depth: the JS handler (_handleCliCommand,
                    // listeners.js) is the authoritative allowlist, but reject
                    // non-allowlisted ids here too so a blocked command never
                    // even reaches the webview. Keep this list in sync with the
                    // JS _CLI_ALLOWED_COMMANDS set.
                    if CLI_ALLOWED_COMMANDS.contains(&id.as_str()) {
                        let p = serde_json::json!({
                            "vault_id": vault_id,
                            "id": id,
                        })
                        .to_string();
                        events.push(("cli://command", p));
                    } else {
                        eprintln!("[cli] blocked non-allowlisted command id: {id}");
                    }
                    events
                }
                // Unreachable: matched by the guard above.
                _ => unreachable!(),
            }
            .into()
        }
    }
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
    fn dispatch_command_allowlisted_id_emits_event() {
        let cfg = cfg_with_vaults(&["/v/a"]);
        let id = cfg.vaults.keys().next().unwrap().clone();
        let req = CliRequest::Command {
            vault: Some(id.clone()),
            id: "toggle-reading-view".into(),
        };
        let out = dispatch_request(&cfg, &req, "", Some(&id));
        match out {
            DispatchOutcome::Events(ev) => {
                assert_eq!(ev.len(), 1);
                assert_eq!(ev[0].0, "cli://command");
                assert!(ev[0].1.contains("\"id\":\"toggle-reading-view\""));
            }
            _ => panic!("expected Events"),
        }
    }

    #[test]
    fn dispatch_command_non_allowlisted_id_is_dropped() {
        let cfg = cfg_with_vaults(&["/v/a"]);
        let id = cfg.vaults.keys().next().unwrap().clone();
        // A destructive/unknown id must NOT produce a cli://command event.
        let req = CliRequest::Command {
            vault: Some(id.clone()),
            id: "delete-file".into(),
        };
        let out = dispatch_request(&cfg, &req, "", Some(&id));
        match out {
            DispatchOutcome::Events(ev) => {
                assert!(
                    !ev.iter().any(|(name, _)| *name == "cli://command"),
                    "non-allowlisted command id must be dropped"
                );
            }
            _ => panic!("expected Events"),
        }
    }

    #[test]
    fn dispatch_interactive_is_message() {
        // The daemon intercepts `Interactive` before this function in normal
        // operation (EH-0009); this only covers the fallback arm.
        let cfg = cfg_with_vaults(&["/v/a"]);
        let out = dispatch_request(&cfg, &CliRequest::Interactive, "", None);
        match out {
            DispatchOutcome::Message(m) => assert!(m.contains("daemon's connection loop")),
            _ => panic!("expected Message"),
        }
    }
}
