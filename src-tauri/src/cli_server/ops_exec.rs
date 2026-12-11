//! Executes a [`VaultOp`] from the CLI against the open vault, through the SAME
//! primitives the GUI commands use: echo-suppression recorded BEFORE the
//! serialized mutation (`record_write` -> `run_mutation`), then the metadata
//! cache re-keyed/reindexed directly (the suppressed watcher event never will).

use std::sync::Arc;

use tauri::{AppHandle, Manager, Runtime};

use crate::cli::ops::{execute_op, op_paths, TemplateCfg, VaultOp};
use crate::commands::helpers::{clone_root, record_write, run_mutation};
use crate::{AppState, VaultError, VaultSession};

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
        Ok(m) => m,
        Err(e) => format!("error: {e:?}"),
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

fn execute(state: &VaultSession, op: VaultOp, first_day: u32) -> Result<String, VaultError> {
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
            .map(|r| r.message);
        }
        for p in crate::cli::ops_periodic::periodic_op_paths(&cfg, first_day, &op)? {
            record_write(state, &p);
        }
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
        return Ok(res.message);
    }
    if !op.is_write() {
        return execute_op(&root, &op, &tpl).map(|r| r.message);
    }
    for p in op_paths(&root, &op)? {
        record_write(state, &p);
    }
    let r = root.clone();
    let res = run_mutation(state, move || execute_op(&r, &op, &tpl))?;
    if state.vault_root().as_deref() == Some(root.as_path()) {
        let cache = Arc::clone(&state.cache);
        if let Some((old, new)) = &res.renamed {
            cache
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .rename_path(old, new);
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
    Ok(res.message)
}
