//! Import notes from third-party exports through the `jasper-import` engine.
//!
//! Flow: `import_pick_source` opens the native picker IN RUST and parks the
//! chosen path in the session (JS gets only a display name), `import_run`
//! consumes it, `import_cancel` stops a running import. See
//! [`crate::import_bridge`] for the write path.

use std::path::Path;
use std::sync::Arc;

use jasper_import::formats::{airtable_api, notion_api};
use jasper_import::{detect_format, importer_for, ImportContext, ImportOptions};
use jasper_import::{FormatId, SourceRoot, VaultWriter};
use serde::Serialize;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use super::helpers::{clone_root, index_written, record_write, run_mutation};
use crate::import_bridge::http::UreqTransport;
use crate::import_bridge::options::{build_options, token_name, RunOptions};
use crate::import_bridge::{
    self, Alive, BridgeWriter, EmitHooks, FormatInfo, PendingSource, RunResult, Submit,
};
use crate::session::{emit_to_session, Session, VaultSession};
use crate::VaultError;

#[tauri::command]
pub fn import_formats() -> Vec<FormatInfo> {
    import_bridge::formats()
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedSource {
    pub name: String,
    pub detected_format: Option<String>,
}

fn parse_format_arg(format: &str) -> Result<FormatId, VaultError> {
    import_bridge::parse_format(format)
        .ok_or_else(|| VaultError::InvalidPath(format!("unknown import format: {format}")))
}

/// Open the native picker (`kind` = `"file"` or `"folder"`) and remember the
/// choice for `import_run`. `None` when the user cancels the dialog.
#[tauri::command]
pub async fn import_pick_source(
    app: AppHandle,
    state: Session,
    format: Option<String>,
    kind: String,
) -> Result<Option<PickedSource>, VaultError> {
    let root = clone_root(&state)?;
    let fmt = format.as_deref().map(parse_format_arg).transpose()?;
    let mut dialog = app.dialog().file();
    if let Some(f) = fmt {
        let exts = importer_for(f).extensions();
        if kind == "file" && !exts.is_empty() {
            dialog = dialog.add_filter(f.label(), exts);
        }
    }
    // Blocking pickers are fine here: async commands run off the main thread.
    let picked = match kind.as_str() {
        "file" => dialog.blocking_pick_file(),
        "folder" => dialog.blocking_pick_folder(),
        _ => {
            return Err(VaultError::InvalidPath(format!(
                "unknown pick kind: {kind}"
            )))
        }
    };
    let Some(picked) = picked else {
        return Ok(None);
    };
    let path = picked
        .into_path()
        .map_err(|_| VaultError::InvalidPath("picked path is not a local file".into()))?;
    let path = crate::export_bridge::validate_import_source(&root, &path)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let detected = match fmt {
        Some(f) => Some(f),
        None => {
            let p = path.clone();
            tokio::task::spawn_blocking(move || detect(&p))
                .await
                .map_err(|e| VaultError::Io(e.to_string()))?
        }
    };
    *state
        .import
        .pending
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(PendingSource { path });
    Ok(Some(PickedSource {
        name,
        detected_format: detected.map(|f| f.id().to_owned()),
    }))
}

fn detect(path: &Path) -> Option<FormatId> {
    let source = SourceRoot::from_disk_paths(&[path]).ok()?;
    detect_format(&source).filter(|f| import_bridge::is_offered(*f))
}

/// Run an import of the picked source into the open vault.
#[tauri::command]
pub async fn import_run(
    app: AppHandle,
    state: Session,
    format: String,
    options: RunOptions,
) -> Result<RunResult, VaultError> {
    let fmt = parse_format_arg(&format)?;
    // Validate before anything runs; the token is added on the worker.
    build_options(fmt, options.clone(), None)?;
    let (root, token) = state.root_and_token().ok_or(VaultError::NoVault)?;
    let ctx = Arc::new(ImportContext::new());
    {
        let mut running = state
            .import
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if running.is_some() {
            return Err(VaultError::AlreadyExists);
        }
        *running = Some(Arc::clone(&ctx));
    }
    let session = Arc::clone(&state.0);
    let result = run_inner(app, Arc::clone(&session), fmt, options, root, token, ctx).await;
    *session
        .import
        .running
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    result
}

async fn run_inner(
    app: AppHandle,
    session: Arc<VaultSession>,
    fmt: FormatId,
    options: RunOptions,
    root: std::path::PathBuf,
    token: String,
    ctx: Arc<ImportContext>,
) -> Result<RunResult, VaultError> {
    // API formats read no local source; a file format consumes the pick.
    let pending = if import_bridge::needs_source(fmt) {
        Some(
            session
                .import
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .ok_or_else(|| VaultError::InvalidPath("no import source picked".into()))?,
        )
    } else {
        None
    };
    // An API import spends the stored token. Any script in the window
    // (community plugins included) can call import_run, so the go-ahead
    // comes from a native dialog that page script cannot click, the same
    // way a file import needs a source from the native picker.
    if import_bridge::requires_confirmation(fmt) {
        let output = import_bridge::options::output_folder(&options.output_folder)?;
        let mut dialog = app
            .dialog()
            .message(import_bridge::api_confirm_message(fmt, &output))
            .title("Import with your saved token?")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancel);
        if let Some(window) = app.get_webview_window(&session.label) {
            dialog = dialog.parent(&window);
        }
        // Blocking is fine: async commands run off the main thread.
        if !dialog.blocking_show() {
            ctx.cancel();
            return Ok(RunResult::from_context(&ctx, Ok(())));
        }
    }
    let keychain = crate::commands::keychain::backend(&app);

    let label = session.label.clone();
    let hooks = Arc::new(EmitHooks::new(Box::new(move |event, payload| {
        let _ = emit_to_session(&app, &label, event, payload);
    })));
    ctx.set_hooks(hooks.clone());

    let s = Arc::clone(&session);
    let job_root = root.clone();
    let job_ctx = Arc::clone(&ctx);
    let (result, written) = tokio::task::spawn_blocking(move || {
        let writer = session_writer(s, job_root, token, Arc::clone(&job_ctx));
        let outcome = api_token(fmt, &keychain)
            .and_then(|tok| {
                build_options(fmt, options, tok)
                    .map_err(|e| jasper_import::ImportError::other(e.to_string()))
            })
            .and_then(|opts| {
                let src = match &pending {
                    Some(p) => SourceRoot::from_disk_paths(&[&p.path])?,
                    None => SourceRoot::new(Vec::new()),
                };
                run_engine(fmt, &job_ctx, &src, &opts, &writer)
            });
        (RunResult::from_context(&job_ctx, outcome), writer.written())
    })
    .await
    .map_err(|e| VaultError::Io(format!("import worker failed: {e}")))?;
    hooks.flush();
    index_written(&session, &root, &written);
    Ok(result)
}

/// The stored token for an API format (`None` when not set; the engine
/// then reports it as missing). Local formats never touch the keychain.
fn api_token(
    fmt: FormatId,
    keychain: &crate::keychain::OsBackend,
) -> jasper_import::Result<Option<String>> {
    if !jasper_import::spec_for(fmt).requires_token {
        return Ok(None);
    }
    keychain
        .get(&token_name(fmt))
        .map_err(|e| jasper_import::ImportError::other(format!("could not read the token: {e}")))
}

/// Run the engine, wiring the HTTP transport for the API formats.
fn run_engine(
    fmt: FormatId,
    ctx: &ImportContext,
    src: &SourceRoot,
    opts: &ImportOptions,
    writer: &dyn VaultWriter,
) -> jasper_import::Result<()> {
    match fmt {
        // Notion's process-wide transport is first-set-wins; pass ours
        // explicitly instead.
        FormatId::NotionApi => notion_api::run_import(ctx, &UreqTransport::default(), opts, writer),
        FormatId::AirtableApi => {
            airtable_api::set_default_transport(Arc::new(UreqTransport::default()));
            importer_for(fmt).import(ctx, src, opts, writer)
        }
        _ => importer_for(fmt).import(ctx, src, opts, writer),
    }
}

/// A [`BridgeWriter`] whose mutations go through this session's worker and
/// stop once the window no longer has the same vault open.
fn session_writer(
    session: Arc<VaultSession>,
    root: std::path::PathBuf,
    token: String,
    ctx: Arc<ImportContext>,
) -> BridgeWriter {
    let s = Arc::clone(&session);
    let submit: Submit = Box::new(move |rel, job| {
        record_write(&s, rel);
        run_mutation(&s, move || job().map_err(|e| VaultError::Io(e.to_string())))
            .map_err(|e| jasper_import::ImportError::other(e.to_string()))
    });
    let alive: Alive = Box::new(move || session.session_token().as_deref() == Some(token.as_str()));
    BridgeWriter::new(root, ctx, submit, alive)
}

/// Ask the running import to stop at its next checkpoint.
#[tauri::command]
pub fn import_cancel(state: Session) {
    if let Some(ctx) = state
        .import
        .running
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        ctx.cancel();
    }
}
