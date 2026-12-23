//! Executes a [`VaultOp`] from the CLI against the open vault, through the SAME
//! primitives the GUI commands use: echo-suppression recorded BEFORE the
//! serialized mutation (`record_write` -> `run_mutation`), then the metadata
//! cache re-keyed/reindexed directly (the suppressed watcher event never will).

use std::sync::Arc;

use tauri::{AppHandle, Manager, Runtime};

use crate::cli::ops::{execute_op, op_paths, TemplateCfg, VaultOp};
use crate::commands::helpers::{clone_root, record_write, run_mutation};
use crate::watcher::{EntryRenamedPayload, FsChangedPayload};
use crate::{AppState, VaultError, VaultSession};

/// A finished op: the reply line, and what the vault's windows must hear about
/// it. The watcher event of our own write is suppressed, so nothing else would
/// tell them, and an open tab would save its old text over the CLI's edit.
#[derive(Default)]
struct Done {
    message: String,
    renamed: Option<(String, String)>,
    changes: Vec<FsChangedPayload>,
}

/// `before`: each path the op named and whether it existed. `touched`: files
/// the op reports as written.
fn changes_to_announce(
    root: &std::path::Path,
    before: &[(String, bool)],
    touched: &[String],
) -> Vec<FsChangedPayload> {
    let mut out: Vec<FsChangedPayload> = Vec::new();
    let named = before.iter().map(|(rel, had)| (rel, *had));
    for (rel, had) in named.chain(touched.iter().map(|rel| (rel, true))) {
        if out.iter().any(|c| c.rel_path == *rel) {
            continue;
        }
        let kind = match (had, root.join(rel).exists()) {
            (false, true) => "created",
            (true, true) => "modified",
            (true, false) => "removed",
            (false, false) => continue,
        };
        out.push(FsChangedPayload {
            kind,
            rel_path: rel.clone(),
        });
    }
    out
}

/// Suppress the watcher echo of `paths` and note which of them exist.
fn record_named(
    state: &VaultSession,
    root: &std::path::Path,
    paths: Vec<String>,
) -> Vec<(String, bool)> {
    paths
        .into_iter()
        .map(|p| {
            record_write(state, &p);
            let had = root.join(&p).exists();
            (p, had)
        })
        .collect()
}

/// Run `op` and return the reply line for the CLI caller. Blocking (waits on
/// the mutation worker); call from a thread that may block.
pub fn run_op<R: Runtime>(app: &AppHandle<R>, op: VaultOp) -> String {
    let Some(state) = app.try_state::<AppState>() else {
        return "error: app state unavailable".to_owned();
    };
    // CLI ops act on the vault of the primary (focused, else main) window.
    let label = crate::commands::external_open::primary_window_label(app);
    let session = state.session(&label);
    if matches!(
        op,
        VaultOp::PublishSite
            | VaultOp::PublishStatus { .. }
            | VaultOp::PublishList { .. }
            | VaultOp::PublishAdd { .. }
            | VaultOp::PublishRemove { .. }
            | VaultOp::PublishOpen { .. }
    ) {
        return match crate::publish::cli::execute_publish_op(app, &session, &op) {
            Ok(m) => m,
            Err(e) => format!("error: {e:?}"),
        };
    }
    // first_day_of_week is a global (not per-vault) setting, so it is read from
    // AppState here and handed to the per-session executor.
    let first_day = crate::commands::periodic::first_day_from_state(&state);
    match execute(&session, op, first_day) {
        Ok(done) => {
            announce(app, &label, &done);
            done.message
        }
        Err(e) => format!("error: {e:?}"),
    }
}

fn announce<R: Runtime>(app: &AppHandle<R>, owner: &str, done: &Done) {
    if let Some((from, to)) = done.renamed.clone() {
        let payload = EntryRenamedPayload { from, to };
        let _ = crate::session::emit_to_session(app, owner, "vault://entry-renamed", payload);
    }
    if !done.changes.is_empty() {
        let _ = crate::session::emit_to_session(app, owner, "vault://changed-batch", &done.changes);
    }
}

fn template_cfg(state: &VaultSession) -> TemplateCfg {
    let (folder, date_fmt, time_fmt) = crate::commands::templates::engine::template_config(state);
    TemplateCfg {
        folder,
        date_fmt,
        time_fmt,
    }
}

fn execute(state: &VaultSession, op: VaultOp, first_day: u32) -> Result<Done, VaultError> {
    let root = clone_root(state)?;
    let tpl = template_cfg(state);
    if matches!(
        op,
        VaultOp::PeriodicPath { .. }
            | VaultOp::PeriodicRead { .. }
            | VaultOp::PeriodicInsert { .. }
    ) {
        let cfg = crate::commands::periodic::periodic_config_from_state(state);
        let period = match &op {
            VaultOp::PeriodicPath { period, .. }
            | VaultOp::PeriodicRead { period, .. }
            | VaultOp::PeriodicInsert { period, .. } => *period,
            _ => unreachable!("guarded by the matches! above"),
        };
        crate::cli::ops_periodic::ensure_period_enabled(
            &cfg,
            &crate::plugins::load_core_plugins(&root),
            period,
        )?;
        if !op.is_write() {
            return crate::cli::ops_periodic::execute_periodic_op(
                &root, &cfg, &tpl, first_day, &op,
            )
            .map(|r| Done {
                message: r.message,
                ..Done::default()
            });
        }
        let named = crate::cli::ops_periodic::periodic_op_paths(&cfg, first_day, &op)?;
        let before = record_named(state, &root, named);
        let r = root.clone();
        let res = run_mutation(state, move || {
            crate::cli::ops_periodic::execute_periodic_op(&r, &cfg, &tpl, first_day, &op)
        })?;
        if state.vault_root().as_deref() == Some(root.as_path()) {
            let cache = Arc::clone(&state.cache);
            for rel in &res.written {
                if rel.ends_with(".md") || rel.ends_with(".canvas") {
                    let _ = cache
                        .write()
                        .unwrap_or_else(|e| e.into_inner())
                        .index_path(&root, rel);
                }
            }
        }
        return Ok(Done {
            changes: changes_to_announce(&root, &before, &res.written),
            message: res.message,
            renamed: None,
        });
    }
    if !op.is_write() {
        return execute_op(&root, &op, &tpl).map(|r| Done {
            message: r.message,
            ..Done::default()
        });
    }
    let before = record_named(state, &root, op_paths(&root, &op)?);
    let r = root.clone();
    let res = run_mutation(state, move || execute_op(&r, &op, &tpl))?;
    if state.vault_root().as_deref() == Some(root.as_path()) {
        let cache = Arc::clone(&state.cache);
        if let Some((old, new)) = &res.renamed {
            cache
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .rename_on_disk(&root, old, new);
        }
        for rel in res.refs.iter().chain(res.written.iter()) {
            if res.refs.contains(rel) {
                record_write(state, rel);
            }
            if rel.ends_with(".md") || rel.ends_with(".canvas") {
                let _ = cache
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .index_path(&root, rel);
            }
        }
    }
    let touched: Vec<String> = res.refs.iter().chain(&res.written).cloned().collect();
    Ok(Done {
        changes: changes_to_announce(&root, &before, &touched),
        message: res.message,
        renamed: res.renamed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cli_write_names_every_file_the_window_must_reread() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for f in ["New.md", "Same.md", "Links.md"] {
            std::fs::write(root.join(f), "x").unwrap();
        }
        let before = [
            ("Old.md".to_owned(), true),
            ("New.md".to_owned(), false),
            ("Same.md".to_owned(), true),
            ("Never.md".to_owned(), false),
        ];
        let touched = ["Links.md".to_owned(), "Same.md".to_owned()];
        let got: Vec<(&str, String)> = changes_to_announce(root, &before, &touched)
            .into_iter()
            .map(|c| (c.kind, c.rel_path))
            .collect();
        assert_eq!(
            got,
            [
                ("removed", "Old.md".to_owned()),
                ("created", "New.md".to_owned()),
                ("modified", "Same.md".to_owned()),
                ("modified", "Links.md".to_owned()),
            ]
        );
    }
}
