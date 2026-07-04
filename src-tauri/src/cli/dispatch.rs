//! Request dispatching and outcome definition.

use super::args::CliRequest;
use super::resolution::resolve_target_vault;
use crate::config::GlobalConfig;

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
