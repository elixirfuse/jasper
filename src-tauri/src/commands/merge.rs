//! `merge_notes` & `extract_note_section`: Note Composer.
//! Core in [`crate::note_merge`] and [`crate::note_extract`].

use crate::session::{Session, VaultSession};
use std::sync::Arc;

use tauri::AppHandle;

use super::helpers::{clone_root, record_write, run_mutation, with_root};
use crate::note_extract::{extract_section_at, ExtractReport, ExtractRequest};
use crate::note_merge::{merge_notes_at, merge_single_note_at, MergeReport};
use crate::{fsio, VaultError};

fn parse_local_now(local_now: Option<[i64; 6]>) -> Option<(i64, u32, u32, u32, u32, u32)> {
    let [y, mo, d, h, mi, s] = local_now?;
    Some((
        y,
        u32::try_from(mo).ok()?,
        u32::try_from(d).ok()?,
        u32::try_from(h).ok()?,
        u32::try_from(mi).ok()?,
        u32::try_from(s).ok()?,
    ))
}

fn composer_config_from_state(state: &VaultSession) -> (String, String, String, String, bool) {
    let guard = state
        .active_vault_config
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tpl = guard
        .get("note_composer_template")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let rep = guard
        .get("note_composer_replacement")
        .and_then(|v| v.as_str())
        .unwrap_or("link")
        .to_owned();
    let date_fmt = guard
        .get("template_date_format")
        .and_then(|v| v.as_str())
        .unwrap_or("YYYY-MM-DD")
        .to_owned();
    let time_fmt = guard
        .get("template_time_format")
        .and_then(|v| v.as_str())
        .unwrap_or("HH:mm")
        .to_owned();
    let use_wikilinks = guard
        .get("use_wikilinks")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    (tpl, rep, date_fmt, time_fmt, use_wikilinks)
}

/// Merge `sources` into `target` (`create_target` = "Into new note"), then
/// delete each source via `delete_mode` and retarget links to it.
///
/// When `single_mode` is `Some(true)` and `sources.len() == 1`, uses
/// Obsidian-compatible single-file merge (raw body / optional template,
/// `prepend` support, no auto-inserted `## <source>` heading).
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn merge_notes(
    sources: Vec<String>,
    target: String,
    create_target: bool,
    delete_mode: String,
    single_mode: Option<bool>,
    prepend: Option<bool>,
    template: Option<String>,
    local_now: Option<[i64; 6]>,
    app: AppHandle,
    state: Session,
) -> Result<MergeReport, VaultError> {
    crate::commands::helpers::blocking(move || {
        if sources.len() > 500 {
            return Err(VaultError::InvalidPath(
                "too many notes to merge at once".into(),
            ));
        }
        // File Recovery: pre-image of every source before it is deleted.
        for s in &sources {
            if s.ends_with(".md") {
                if let Ok(current) = with_root(&state, |root| fsio::read_file_at(root, s)) {
                    super::recovery::snapshot_hook(&app, &state, s, &current, true);
                }
            }
        }
        let root = clone_root(&state)?;
        record_write(&state, &target);
        for s in &sources {
            record_write(&state, s);
        }
        let (cfg_tpl, _, date_fmt, time_fmt, _) = composer_config_from_state(&state);
        let tpl_opt = template.or_else(|| (!cfg_tpl.is_empty()).then_some(cfg_tpl));
        let local_ymd_hms = parse_local_now(local_now);
        let is_single = single_mode == Some(true) && sources.len() == 1;
        let is_prepend = prepend == Some(true);

        let (r, srcs, tgt, mode) = (root.clone(), sources.clone(), target.clone(), delete_mode);
        let report = run_mutation(&state, move || {
            if is_single {
                merge_single_note_at(
                    &r,
                    &srcs[0],
                    &tgt,
                    create_target,
                    &mode,
                    is_prepend,
                    tpl_opt.as_deref(),
                    &date_fmt,
                    &time_fmt,
                    local_ymd_hms,
                )
            } else {
                merge_notes_at(&r, &srcs, &tgt, create_target, &mode)
            }
        })?;

        if state.vault_root().as_deref() == Some(root.as_path()) {
            for rel in &report.touched {
                record_write(&state, rel);
            }
            let cache = Arc::clone(&state.cache);
            let mut c = cache.write().unwrap_or_else(|e| e.into_inner());
            for s in report.sources.iter().filter(|s| s.deleted) {
                c.remove_path_no_recompute(&s.source);
            }
            let _ = c.index_path_no_recompute(&root, &target);
            for rel in &report.touched {
                let _ = c.index_path_no_recompute(&root, rel);
            }
            c.recompute_links();
        }
        Ok(report)
    })
    .await
}

/// Extract a UTF-16 selection range from `source` into `target`, leaving a
/// configured replacement (`link` | `embed` | `none`) and retargeting links.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn extract_note_section(
    source: String,
    target: String,
    create_target: bool,
    start_utf16: usize,
    end_utf16: usize,
    prepend: bool,
    replacement_mode: Option<String>,
    template: Option<String>,
    local_now: Option<[i64; 6]>,
    app: AppHandle,
    state: Session,
) -> Result<ExtractReport, VaultError> {
    crate::commands::helpers::blocking(move || {
        if source.ends_with(".md") {
            if let Ok(current) = with_root(&state, |root| fsio::read_file_at(root, &source)) {
                super::recovery::snapshot_hook(&app, &state, &source, &current, false);
            }
        }
        let root = clone_root(&state)?;
        record_write(&state, &target);
        record_write(&state, &source);

        let (cfg_tpl, cfg_rep, date_fmt, time_fmt, use_wikilinks) =
            composer_config_from_state(&state);
        let req = ExtractRequest {
            source: source.clone(),
            target: target.clone(),
            create_target,
            start_utf16,
            end_utf16,
            prepend,
            replacement_mode: replacement_mode.unwrap_or(cfg_rep),
            template: template.or_else(|| (!cfg_tpl.is_empty()).then_some(cfg_tpl)),
            use_wikilinks,
            date_format: date_fmt,
            time_format: time_fmt,
            local_ymd_hms: parse_local_now(local_now),
        };
        let r = root.clone();
        let report = run_mutation(&state, move || extract_section_at(&r, &req))?;

        if state.vault_root().as_deref() == Some(root.as_path()) {
            for rel in &report.touched {
                record_write(&state, rel);
            }
            let cache = Arc::clone(&state.cache);
            let mut c = cache.write().unwrap_or_else(|e| e.into_inner());
            let _ = c.index_path_no_recompute(&root, &source);
            let _ = c.index_path_no_recompute(&root, &target);
            for rel in &report.touched {
                let _ = c.index_path_no_recompute(&root, rel);
            }
            c.recompute_links();
        }
        Ok(report)
    })
    .await
}
