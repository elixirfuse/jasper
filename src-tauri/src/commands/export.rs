//! Tauri command handlers for vault & note export (`jasper-export`).

use std::sync::Arc;
use std::time::Instant;

use jasper_export::{
    exporter_for, ExportContext, ExportFormatId, ExportHooks, ExportLogEntry, ExportOptions,
    FsVaultReader, LogOutcome,
};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use super::helpers::clone_root;
use crate::export_bridge::{validate_export_dest, PickedExportDestSlot};
use crate::session::{emit_to_session, Session};
use crate::VaultError;

const MAX_RETURNED_LOG_ENTRIES: usize = 500;

/// Clears an active transfer slot on drop so panics or early returns never wedge future runs.
/// Clears it only while it still holds THIS run: a vault teardown `reset()`
/// can empty the slot mid-run and a newer export can take it, and the old
/// run finishing must not wipe the newer run's cancel handle.
struct ActiveSlotGuard<'a, T>(&'a std::sync::Mutex<Option<Arc<T>>>, Arc<T>);

impl<T> Drop for ActiveSlotGuard<'_, T> {
    fn drop(&mut self) {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &self.1)) {
            *slot = None;
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportFormatInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub destination_kind: jasper_export::DestinationKind,
    pub default_extension: &'static str,
    pub supports_multi_note: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedExportDest {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunExportRequest {
    pub format_id: String,
    #[serde(default)]
    pub options: ExportOptions,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferLogItem {
    pub outcome: String,
    pub name: String,
    pub reason: Option<String>,
    pub code: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferStatsView {
    pub notes: u64,
    pub attachments: u64,
    pub skipped: u64,
    pub failed: u64,
    pub progress_current: u64,
    pub progress_total: u64,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferRunResult {
    pub ok: bool,
    pub error: Option<String>,
    pub duration_ms: u64,
    pub stats: TransferStatsView,
    pub output_path: Option<String>,
    pub log: Vec<TransferLogItem>,
    pub log_truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferProgressPayload {
    direction: &'static str,
    kind: &'static str,
    status: Option<String>,
    current: Option<u64>,
    total: Option<u64>,
    entry: Option<TransferLogItem>,
}

struct TauriExportHooks {
    app: AppHandle,
    session_label: String,
}

impl ExportHooks for TauriExportHooks {
    fn on_status(&self, message: &str) {
        let _ = emit_to_session(
            &self.app,
            &self.session_label,
            "transfer://progress",
            TransferProgressPayload {
                direction: "export",
                kind: "status",
                status: Some(message.to_string()),
                current: None,
                total: None,
                entry: None,
            },
        );
    }

    fn on_progress(&self, current: u64, total: u64) {
        let _ = emit_to_session(
            &self.app,
            &self.session_label,
            "transfer://progress",
            TransferProgressPayload {
                direction: "export",
                kind: "progress",
                status: None,
                current: Some(current),
                total: Some(total),
                entry: None,
            },
        );
    }

    fn on_log(&self, entry: &ExportLogEntry) {
        let _ = emit_to_session(
            &self.app,
            &self.session_label,
            "transfer://progress",
            TransferProgressPayload {
                direction: "export",
                kind: "log",
                status: None,
                current: None,
                total: None,
                entry: Some(TransferLogItem {
                    outcome: entry.outcome.to_string(),
                    name: entry.name.clone(),
                    reason: entry.reason.clone(),
                    code: entry.code.clone(),
                }),
            },
        );
    }
}

/// At most `cap` entries, in their order. Failed and skipped files come first
/// when some must go: their names are what the user cannot find elsewhere, and
/// one success entry per file used to push them out. The rest of the room goes
/// to the newest entries.
fn trim_log(log: Vec<ExportLogEntry>, cap: usize) -> Vec<ExportLogEntry> {
    if log.len() <= cap {
        return log;
    }
    let is_problem = |e: &ExportLogEntry| e.outcome != LogOutcome::Message;
    let problems = log.iter().filter(|e| is_problem(e)).count();
    let mut problems_left = cap.min(problems);
    let mut others_dropped = (log.len() - problems) - (cap - problems_left);
    log.into_iter()
        .filter(|e| {
            if is_problem(e) {
                let keep = problems_left > 0;
                problems_left = problems_left.saturating_sub(1);
                keep
            } else {
                let keep = others_dropped == 0;
                others_dropped = others_dropped.saturating_sub(1);
                keep
            }
        })
        .collect()
}

fn find_export_format(id: &str) -> Result<ExportFormatId, VaultError> {
    ExportFormatId::from_id(id)
        .ok_or_else(|| VaultError::InvalidPath(format!("unknown export format: {id:?}")))
}

#[tauri::command]
pub fn transfer_list_export_formats() -> Vec<ExportFormatInfo> {
    ExportFormatId::all()
        .iter()
        .map(|id| {
            let exp = exporter_for(*id);
            ExportFormatInfo {
                id: id.id(),
                label: id.label(),
                description: exp.description(),
                destination_kind: exp.destination_kind(),
                default_extension: exp.default_extension(),
                supports_multi_note: exp.supports_multi_note(),
            }
        })
        .collect()
}

#[tauri::command]
pub async fn transfer_pick_export_destination(
    app: AppHandle,
    state: Session,
    format_id: String,
    default_name: Option<String>,
) -> Result<Option<PickedExportDest>, VaultError> {
    let root = clone_root(&state)?;
    let format = find_export_format(&format_id)?;
    let exporter = exporter_for(format);

    let picked = match exporter.destination_kind() {
        jasper_export::DestinationKind::Folder => {
            let Some(folder) = app.dialog().file().blocking_pick_folder() else {
                return Ok(None);
            };
            folder
                .into_path()
                .map_err(|_| VaultError::InvalidPath("picked path is not a local folder".into()))?
        }
        jasper_export::DestinationKind::File => {
            let ext = exporter.default_extension();
            let base = default_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("jasper-export");
            let file_name = if ext.is_empty() || base.ends_with(&format!(".{ext}")) {
                base.to_string()
            } else {
                format!("{base}.{ext}")
            };
            let mut builder = app.dialog().file().set_file_name(&file_name);
            if !ext.is_empty() {
                builder = builder.add_filter(format.label(), &[ext]);
            }
            let Some(file) = builder.blocking_save_file() else {
                return Ok(None);
            };
            file.into_path()
                .map_err(|_| VaultError::InvalidPath("picked path is not a local file".into()))?
        }
    };

    let validated = validate_export_dest(&root, &picked)?;
    let path_str = validated.to_string_lossy().into_owned();
    let name = validated
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path_str.clone());

    *state
        .export
        .picked_export_dest
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(PickedExportDestSlot {
        path: validated,
        kind: exporter.destination_kind(),
    });

    Ok(Some(PickedExportDest {
        name,
        path: path_str,
    }))
}

#[tauri::command]
pub async fn transfer_run_export(
    app: AppHandle,
    state: Session,
    req: RunExportRequest,
) -> Result<TransferRunResult, VaultError> {
    let format = find_export_format(&req.format_id)?;
    let root = clone_root(&state)?;
    let expected_kind = exporter_for(format).destination_kind();
    let picked = state
        .export
        .picked_export_dest
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| VaultError::InvalidPath("no export destination picked".into()))?;
    if picked.kind != expected_kind {
        return Err(VaultError::InvalidPath(
            "export destination kind does not match selected format".into(),
        ));
    }
    let dest = validate_export_dest(&root, &picked.path)?;

    let ctx = Arc::new(ExportContext::with_hooks(Arc::new(TauriExportHooks {
        app: app.clone(),
        session_label: state.label.clone(),
    })));
    {
        let mut active = state
            .export
            .active_export
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if active.is_some() {
            return Err(VaultError::InvalidPath(
                "an export is already running".into(),
            ));
        }
        *active = Some(Arc::clone(&ctx));
    }
    let active_guard = ActiveSlotGuard(&state.export.active_export, Arc::clone(&ctx));

    let started = Instant::now();
    let dest = match expected_kind {
        jasper_export::DestinationKind::Folder => {
            let root = root.clone();
            super::helpers::blocking(move || {
                crate::export_bridge::folder_export_target(&root, &dest)
            })
            .await?
        }
        jasper_export::DestinationKind::File => dest,
    };
    let dest_clone = dest.clone();
    let options = req.options;

    let run_res = tokio::task::spawn_blocking({
        let ctx = Arc::clone(&ctx);
        move || -> Result<(), String> {
            let reader = FsVaultReader::new(&root).map_err(|e| e.to_string())?;
            exporter_for(format)
                .export(&ctx, &reader, &options, &dest_clone)
                .map_err(|e| e.to_string())?;
            for (path, why) in reader.unlisted(&options.scope) {
                ctx.report_failed(path, Some(why));
            }
            Ok(())
        }
    })
    .await
    .map_err(|e| VaultError::Io(e.to_string()))?;

    drop(active_guard);

    if run_res.is_ok() {
        *state
            .export
            .last_export_output
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(dest.clone());
    }

    let stats = ctx.stats();
    let full_log = ctx.log();
    let log_truncated = full_log.len() > MAX_RETURNED_LOG_ENTRIES;
    let log = trim_log(full_log, MAX_RETURNED_LOG_ENTRIES)
        .into_iter()
        .map(|e| TransferLogItem {
            outcome: e.outcome.to_string(),
            name: e.name,
            reason: e.reason,
            code: e.code,
        })
        .collect();

    let ok = run_res.is_ok();
    Ok(TransferRunResult {
        ok,
        error: run_res.err(),
        duration_ms: started.elapsed().as_millis() as u64,
        stats: TransferStatsView {
            notes: stats.notes,
            attachments: stats.attachments,
            skipped: stats.skipped,
            failed: stats.failed,
            progress_current: stats.progress_current,
            progress_total: stats.progress_total,
            cancelled: stats.cancelled,
        },
        output_path: ok.then(|| dest.to_string_lossy().into_owned()),
        log,
        log_truncated,
    })
}

#[tauri::command]
pub fn transfer_cancel_export(state: Session) {
    if let Some(ctx) = state
        .export
        .active_export
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        ctx.cancel();
    }
}

#[tauri::command]
pub fn transfer_reveal_output(app: AppHandle, state: Session) -> Result<(), VaultError> {
    let target = state
        .export
        .last_export_output
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or(VaultError::NotFound)?;
    app.opener()
        .reveal_item_in_dir(&target)
        .map_err(|e| VaultError::Io(e.to_string()))
}

/// Native save-file helper for small text exports (e.g. Bases CSV/TSV/Markdown/JSON).
#[tauri::command]
pub async fn transfer_save_text_export(
    app: AppHandle,
    state: Session,
    default_name: String,
    extension: String,
    content: String,
) -> Result<Option<String>, VaultError> {
    let root = clone_root(&state)?;
    if content.len() as u64 > crate::fsio::MAX_TEXT_FILE_SIZE {
        return Err(VaultError::InvalidPath(format!(
            "text export too large ({} bytes, max {})",
            content.len(),
            crate::fsio::MAX_TEXT_FILE_SIZE
        )));
    }
    let ext = extension.trim().trim_start_matches('.').to_string();
    let base = default_name.trim();
    let file_name = if base.is_empty() {
        if ext.is_empty() {
            "export".to_string()
        } else {
            format!("export.{ext}")
        }
    } else {
        base.to_string()
    };

    let mut builder = app.dialog().file().set_file_name(&file_name);
    if !ext.is_empty() {
        builder = builder.add_filter(ext.to_uppercase(), &[ext.as_str()]);
    }
    let Some(picked) = builder.blocking_save_file() else {
        return Ok(None);
    };
    let raw_path = picked
        .into_path()
        .map_err(|_| VaultError::InvalidPath("picked path is not a local file".into()))?;
    let dest = validate_export_dest(&root, &raw_path)?;
    jasper_export::SingleFileSink::write(&dest, content.as_bytes())
        .map_err(|e| VaultError::Io(e.to_string()))?;
    *state
        .export
        .last_export_output
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(dest.clone());
    Ok(Some(dest.to_string_lossy().into_owned()))
}

#[cfg(test)]
mod tests {
    use super::{trim_log, ActiveSlotGuard};
    use jasper_export::ExportLogEntry;
    use std::sync::{Arc, Mutex};

    #[test]
    fn trimming_the_log_keeps_the_failed_and_the_newest_entries() {
        let log = || {
            let mut log: Vec<_> = (0..10)
                .map(|i| ExportLogEntry::message(format!("ok{i}")))
                .collect();
            log.insert(1, ExportLogEntry::failed("early", None));
            log.insert(5, ExportLogEntry::skipped("mid", None));
            log.push(ExportLogEntry::failed("late", None));
            log
        };
        let names = |cap| -> Vec<String> {
            let kept = trim_log(log(), cap);
            kept.into_iter().map(|e| e.name).collect()
        };
        assert_eq!(names(5), ["early", "mid", "ok8", "ok9", "late"]);
        assert_eq!(names(2), ["early", "mid"]);
        assert_eq!(names(12)[..2], ["early", "ok1"]);
        assert_eq!(names(13).len(), 13);
    }

    #[test]
    fn active_slot_guard_clears_slot_on_panic() {
        let run = Arc::new("busy");
        let slot = Mutex::new(Some(Arc::clone(&run)));
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = ActiveSlotGuard(&slot, Arc::clone(&run));
            panic!("boom");
        }));
        assert!(res.is_err());
        assert!(slot.lock().unwrap().is_none());
    }

    #[test]
    fn finishing_run_leaves_a_newer_runs_slot_alone() {
        let old = Arc::new("old");
        let slot = Mutex::new(Some(Arc::clone(&old)));
        let guard = ActiveSlotGuard(&slot, Arc::clone(&old));
        // Teardown reset, then a newer export takes the slot.
        let newer = Arc::new("newer");
        *slot.lock().unwrap() = Some(Arc::clone(&newer));
        drop(guard);
        let cur = slot.lock().unwrap().clone();
        assert!(cur.is_some_and(|c| Arc::ptr_eq(&c, &newer)));
    }
}
