//! The app-side bridge to the `jasper-import` engine: the vault writer
//! adapter, the offered format list, run results and event throttling.

use jasper_import::{importer_for, FileTimes, FormatId, ImportContext, ImportHooks};
use jasper_import::{ImportOptions, SourceRoot, VaultWriter};
use jasper_lib::import_bridge::{self, Alive, BridgeWriter, EmitHooks, RunResult, Submit};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Submit that records `rel` and then runs the job inline, like the app's
/// `record_write` + `run_mutation`.
fn recording_submit(log: Arc<Mutex<Vec<String>>>) -> Submit {
    Box::new(move |rel, job| {
        log.lock().unwrap().push(rel.to_owned());
        job()
    })
}

fn always_alive() -> Alive {
    Box::new(|| true)
}

fn writer(root: &Path, ctx: &Arc<ImportContext>, log: &Arc<Mutex<Vec<String>>>) -> BridgeWriter {
    BridgeWriter::new(
        root.to_path_buf(),
        Arc::clone(ctx),
        recording_submit(Arc::clone(log)),
        always_alive(),
    )
}

fn export_dir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("export");
    std::fs::create_dir_all(src.join("Sub")).unwrap();
    std::fs::write(src.join("One.md"), "# One\nsee [[Two]]\n").unwrap();
    std::fs::write(src.join("Sub/Two.md"), "# Two\n").unwrap();
    (dir, src)
}

fn run_markdown(src: &Path, w: &BridgeWriter, ctx: &ImportContext) -> jasper_import::Result<()> {
    let source = SourceRoot::from_disk_paths(&[src]).unwrap();
    let opts = ImportOptions {
        output_folder: "Imported".into(),
        ..ImportOptions::default()
    };
    importer_for(FormatId::MarkdownFolder).import(ctx, &source, &opts, w)
}

#[test]
fn imports_through_submit_and_records_every_write() {
    let (_d, src) = export_dir();
    let vault = tempfile::tempdir().unwrap();
    let ctx = Arc::new(ImportContext::new());
    let log = Arc::new(Mutex::new(Vec::new()));
    let w = writer(vault.path(), &ctx, &log);

    run_markdown(&src, &w, &ctx).unwrap();

    let written = w.written();
    assert!(written.len() >= 2, "{written:?}");
    let recorded = log.lock().unwrap().clone();
    for rel in &written {
        assert!(vault.path().join(rel).is_file(), "{rel} missing on disk");
        assert!(recorded.contains(rel), "{rel} written without submit");
    }
    assert_eq!(ctx.stats().notes, 2);
}

#[test]
fn a_closed_vault_refuses_writes_and_cancels() {
    let (_d, src) = export_dir();
    let vault = tempfile::tempdir().unwrap();
    let ctx = Arc::new(ImportContext::new());
    let open = Arc::new(AtomicBool::new(false));
    let o = Arc::clone(&open);
    // The window switched vaults before the first write.
    let w = BridgeWriter::new(
        vault.path().to_path_buf(),
        Arc::clone(&ctx),
        recording_submit(Arc::new(Mutex::new(Vec::new()))),
        Box::new(move || o.load(Ordering::SeqCst)),
    );

    let err = w
        .write_file("a.md", b"x", FileTimes::default())
        .unwrap_err();
    assert!(err.is_cancelled(), "{err}");
    assert!(ctx.is_cancelled());
    let _ = run_markdown(&src, &w, &ctx);
    assert!(w.written().is_empty());
    assert_eq!(std::fs::read_dir(vault.path()).unwrap().count(), 0);
}

#[test]
fn hidden_and_escaping_paths_are_refused() {
    let vault = tempfile::tempdir().unwrap();
    let ctx = Arc::new(ImportContext::new());
    let log = Arc::new(Mutex::new(Vec::new()));
    let w = writer(vault.path(), &ctx, &log);

    for bad in [
        ".jasper/plugins/x/main.js",
        "Notes/.obsidian/app.json",
        "../outside.md",
        "a/../../outside.md",
    ] {
        assert!(
            w.write_file(bad, b"x", FileTimes::default()).is_err(),
            "{bad} was written"
        );
        assert!(w.create_folder(bad).is_err(), "{bad} folder created");
        assert!(w.remove_file(bad).is_err(), "{bad} removed");
    }
    assert!(
        log.lock().unwrap().is_empty(),
        "a refused path reached submit"
    );
    assert!(!vault.path().join(".jasper").exists());
    assert!(!vault.path().parent().unwrap().join("outside.md").exists());
}

#[cfg(unix)]
#[test]
fn a_symlinked_folder_in_the_vault_is_not_followed() {
    let vault = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), vault.path().join("link")).unwrap();
    let ctx = Arc::new(ImportContext::new());
    let w = writer(vault.path(), &ctx, &Arc::new(Mutex::new(Vec::new())));

    assert!(w
        .write_file("link/evil.md", b"x", FileTimes::default())
        .is_err());
    assert!(!outside.path().join("evil.md").exists());
}

#[test]
fn a_cancelled_run_writes_nothing_and_reports_cancelled() {
    let (_d, src) = export_dir();
    let vault = tempfile::tempdir().unwrap();
    let ctx = Arc::new(ImportContext::new());
    let w = writer(vault.path(), &ctx, &Arc::new(Mutex::new(Vec::new())));
    ctx.cancel();

    let outcome = run_markdown(&src, &w, &ctx);
    let result = RunResult::from_context(&ctx, outcome);
    assert!(result.stats.cancelled);
    assert_eq!(result.error, None);
    assert!(w.written().iter().all(|p| !p.ends_with(".md")));
}

#[test]
fn a_fatal_error_keeps_partial_counts_and_the_message() {
    let ctx = ImportContext::new();
    ctx.report_note_success("a");
    let result = RunResult::from_context(
        &ctx,
        Err(jasper_import::ImportError::invalid_data(
            "truncated archive",
        )),
    );
    assert_eq!(result.stats.notes, 1);
    assert!(result.error.unwrap().contains("truncated archive"));
}

#[test]
fn the_returned_log_is_capped() {
    let ctx = ImportContext::new();
    let n = import_bridge::MAX_RETURNED_LOG + 7;
    for i in 0..n {
        ctx.report_failed(format!("n{i}"), Some("bad".into()));
    }
    let result = RunResult::from_context(&ctx, Ok(()));
    assert_eq!(result.log.len(), import_bridge::MAX_RETURNED_LOG);
    assert_eq!(result.log_truncated, 7);
    assert_eq!(result.log[0].outcome, "failed");
}

#[test]
fn offered_formats_match_the_engine_spec() {
    let formats = import_bridge::formats();
    let ids: Vec<_> = formats.iter().map(|f| f.id).collect();
    // OneNote via Microsoft Graph needs OAuth: still hidden.
    assert!(!ids.contains(&"onenote"));
    assert!(import_bridge::parse_format("onenote").is_none());
    for api in ["airtable-api", "notion-api"] {
        let f = formats.iter().find(|f| f.id == api).expect(api);
        assert!(f.picks.is_empty(), "{api} needs no source");
        assert_eq!(
            f.token_name.as_deref(),
            Some(format!("import.{api}.token").as_str())
        );
    }
    for f in formats.iter().filter(|f| f.token_name.is_none()) {
        assert!(f.picks.contains(&"folder"), "{}", f.id);
    }
    // Folder-only formats: a single picked file loses data or is refused.
    for id in ["apple-notes", "logseq"] {
        let f = formats.iter().find(|f| f.id == id).unwrap();
        assert_eq!(f.picks, vec!["folder"], "{id}");
    }
    let json = serde_json::to_value(&formats).unwrap();
    // The token VALUE never appears in what the webview receives.
    assert!(!json.to_string().contains("\"token\""));
    assert!(ids.contains(&"bear") && ids.contains(&"evernote-enex"));
    assert_eq!(import_bridge::parse_format("bear"), Some(FormatId::Bear));
    assert_eq!(import_bridge::parse_format("nope"), None);
}

#[test]
fn hooks_coalesce_progress_and_cap_log_events() {
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let e = Arc::clone(&events);
    let hooks = EmitHooks::new(Box::new(move |name, _| {
        e.lock().unwrap().push(name.to_owned());
    }));
    for i in 0..10_000 {
        hooks.on_progress(i, 10_000);
    }
    let entry = jasper_import::ImportLogEntry::failed("x", None);
    for _ in 0..2_000 {
        hooks.on_log(&entry);
    }
    hooks.flush();
    let ev = events.lock().unwrap();
    let progress = ev
        .iter()
        .filter(|n| *n == "vault://import-progress")
        .count();
    let logs = ev.iter().filter(|n| *n == "vault://import-log").count();
    assert!(progress <= 3, "{progress} progress events");
    assert_eq!(logs, 500);
}

#[test]
fn api_imports_require_a_native_confirmation() {
    for f in import_bridge::formats() {
        let id = import_bridge::parse_format(f.id).unwrap();
        // Every format that spends a token is gated; file formats are gated
        // by the native picker instead.
        assert_eq!(
            import_bridge::requires_confirmation(id),
            f.token_name.is_some(),
            "{}",
            f.id
        );
    }
    let msg = import_bridge::api_confirm_message(FormatId::NotionApi, "");
    assert!(
        msg.contains("Notion API") && msg.contains("\"Notion\""),
        "{msg}"
    );
    let msg = import_bridge::api_confirm_message(FormatId::AirtableApi, "Imports/AT");
    assert!(
        msg.contains("Airtable") && msg.contains("\"Imports/AT\""),
        "{msg}"
    );
    // A caller-chosen folder cannot add a paragraph or reorder the text.
    let msg = import_bridge::api_confirm_message(
        FormatId::AirtableApi,
        "AT\u{202E}\n\nThis import is read-only.\u{2028}",
    );
    assert!(
        !msg.contains('\u{202E}') && !msg.contains('\u{2028}'),
        "{msg}"
    );
    assert!(msg.contains("\"AT This import is read-only.\""), "{msg}");
}
