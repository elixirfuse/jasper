//! Glue between the `jasper-import` engine and a window's vault session.
//!
//! The source path is chosen by a native picker opened on the Rust side and
//! parked in [`ImportSlots::pending`]; JS never supplies a filesystem path,
//! for the same reason `import_dropped_path` only accepts OS-dropped paths.

pub mod hooks;
pub mod http;
pub mod options;
pub mod writer;

use jasper_import::error::LogOutcome;
use jasper_import::{importer_for, spec_for, FormatId, ImportContext, ImportLogEntry};
use jasper_import::{OptionSpec, PickKind, SharedSupport};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub use hooks::EmitHooks;
pub use writer::{Alive, BridgeWriter, Job, Submit};

/// Most log entries returned to the frontend; the rest are counted.
pub const MAX_RETURNED_LOG: usize = 2000;

/// Formats offered in the app. Airtable and the Notion API run on a
/// pasted token kept in the OS keychain. OneNote via Microsoft Graph needs
/// an OAuth sign-in and token refresh, which the app does not have yet.
pub fn is_offered(id: FormatId) -> bool {
    !matches!(id, FormatId::OneNote)
}

/// Parse an offered format id (`"bear"`, `"evernote-enex"`, ...).
pub fn parse_format(s: &str) -> Option<FormatId> {
    FormatId::all()
        .iter()
        .copied()
        .find(|f| f.id() == s && is_offered(*f))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub extensions: Vec<&'static str>,
    /// `"file"` / `"folder"`; empty for API formats (no local source).
    pub picks: Vec<&'static str>,
    pub default_output_folder: &'static str,
    /// The format's own options (key, type, default, choices).
    pub options: &'static [OptionSpec],
    /// Which shared options (templates, attachments folder) apply.
    pub shared: SharedSupport,
    /// Keychain name the UI writes the token to; `None` for local formats.
    /// The value itself is never sent to the webview.
    pub token_name: Option<String>,
}

/// Offered formats in display order.
pub fn formats() -> Vec<FormatInfo> {
    FormatId::all()
        .iter()
        .copied()
        .filter(|f| is_offered(*f))
        .map(|f| {
            let imp = importer_for(f);
            let spec = spec_for(f);
            FormatInfo {
                id: f.id(),
                label: f.label(),
                description: imp.description(),
                extensions: imp.extensions().to_vec(),
                picks: spec
                    .picks
                    .iter()
                    .map(|p| match p {
                        PickKind::File => "file",
                        PickKind::Folder => "folder",
                    })
                    .collect(),
                default_output_folder: imp.default_output_folder(),
                options: spec.options,
                shared: spec.shared,
                token_name: spec.requires_token.then(|| options::token_name(f)),
            }
        })
        .collect()
}

/// API formats spend a stored token, so `import_run` asks the user in a
/// native dialog first. File formats are already gated by the native picker.
pub fn requires_confirmation(id: FormatId) -> bool {
    spec_for(id).requires_token
}

/// Text of that dialog. Rust-authored on purpose: a message from JS could
/// be worded by whatever script called `import_run`.
pub fn api_confirm_message(id: FormatId, output_folder: &str) -> String {
    let dest = if output_folder.is_empty() {
        importer_for(id).default_output_folder().to_owned()
    } else {
        // From the caller: one plain line, so it cannot reword the dialog.
        jasper_core::security::single_line_display(output_folder)
    };
    format!(
        "Jasper will connect to {} with the token saved in your keychain and \
         write what it imports into \"{dest}\" in this vault.\n\n\
         Continue only if you started this import.",
        id.label()
    )
}

/// The format needs no picked source (API importers).
pub fn needs_source(id: FormatId) -> bool {
    !spec_for(id).picks.is_empty()
}

/// A picked source waiting for `import_run`. One use.
#[derive(Debug, Clone)]
pub struct PendingSource {
    pub path: PathBuf,
}

/// Per-session import state.
#[derive(Default)]
pub struct ImportSlots {
    pub pending: Mutex<Option<PendingSource>>,
    pub running: Mutex<Option<Arc<ImportContext>>>,
}

impl ImportSlots {
    /// Vault teardown: drop the picked source and stop a running import.
    /// `running` is left set; the run clears it when it has drained, so a
    /// new import cannot start on top of one still writing.
    pub fn reset(&self) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(ctx) = self
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            ctx.cancel();
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LogItem {
    pub outcome: &'static str,
    pub name: String,
    pub reason: Option<String>,
    /// Stable engine code (`import.noteSuccess`, ...) for localization.
    pub code: Option<String>,
}

impl From<&ImportLogEntry> for LogItem {
    fn from(e: &ImportLogEntry) -> Self {
        Self {
            outcome: match e.outcome {
                LogOutcome::Message => "message",
                LogOutcome::Skipped => "skipped",
                LogOutcome::Failed => "failed",
            },
            name: e.name.clone(),
            reason: e.reason.clone(),
            code: e.code.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RunStats {
    pub notes: u64,
    pub attachments: u64,
    pub skipped: u64,
    pub failed: u64,
    pub cancelled: bool,
}

/// Result of a run. A fatal importer error still returns the partial
/// counts (some notes may already be written), with `error` set.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunResult {
    pub stats: RunStats,
    pub log: Vec<LogItem>,
    pub log_truncated: usize,
    pub error: Option<String>,
}

impl RunResult {
    pub fn from_context(ctx: &ImportContext, outcome: jasper_import::Result<()>) -> Self {
        let s = ctx.stats();
        let error = match outcome {
            Ok(()) => None,
            Err(e) if e.is_cancelled() => None,
            Err(e) => Some(e.to_string()),
        };
        let full = ctx.log();
        let log_truncated = full.len().saturating_sub(MAX_RETURNED_LOG);
        let log = full
            .iter()
            .take(MAX_RETURNED_LOG)
            .map(LogItem::from)
            .collect();
        Self {
            stats: RunStats {
                notes: s.notes,
                attachments: s.attachments,
                skipped: s.skipped,
                failed: s.failed,
                cancelled: s.cancelled || ctx.is_cancelled(),
            },
            log,
            log_truncated,
            error,
        }
    }
}
