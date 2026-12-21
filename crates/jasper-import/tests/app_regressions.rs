//! Regressions for sources picked the way the desktop app picks them
//! (one file or folder from disk) and for option handling the app exposes.

use jasper_import::{
    importer_for, DuplicateHandling, FormatId, ImportContext, ImportOptions, MemoryVaultWriter,
    SourceEntry, SourceFile, SourceRoot, VaultWriter,
};
use std::path::PathBuf;

fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "jasper-import-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn paths(vault: &MemoryVaultWriter) -> Vec<String> {
    vault.snapshot().into_iter().map(|(p, _)| p).collect()
}

#[test]
fn a_single_html_file_picked_from_disk_lands_at_the_output_root() {
    let dir = scratch_dir("html");
    let file = dir.join("page.html");
    std::fs::write(
        &file,
        "<html><head><title>Page</title></head><body><p>Hi</p></body></html>",
    )
    .unwrap();
    let source = SourceRoot::from_disk_paths(&[&file]).unwrap();
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    importer_for(FormatId::Html)
        .import(&ctx, &source, &ImportOptions::default(), &vault)
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    let notes: Vec<String> = paths(&vault)
        .into_iter()
        .filter(|p| p.ends_with(".md"))
        .collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    // Before the fix the absolute path was mirrored:
    // `HTML import/<tmp dirs>/page.md`.
    assert_eq!(notes[0].matches('/').count(), 1, "{notes:?}");
    assert!(notes[0].starts_with("HTML import/"), "{notes:?}");
}

fn roam_source() -> SourceRoot {
    let pages = serde_json::json!([
        {"title": "Book", "uid": "p1", "children": [
            {"string": "Type:: Novel", "uid": "b1"}
        ]}
    ]);
    SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
        "Graph.json",
        serde_json::to_vec(&pages).unwrap(),
    ))])
}

#[test]
fn roam_skip_mode_keeps_an_edited_base_view() {
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    importer_for(FormatId::RoamJson)
        .import(&ctx, &roam_source(), &ImportOptions::default(), &vault)
        .unwrap();
    let base_path = paths(&vault)
        .into_iter()
        .find(|p| p.ends_with(".base"))
        .expect("a .base view is written for a graph with attributes");
    vault
        .write_file(&base_path, b"edited", Default::default())
        .unwrap();

    let skip = ImportOptions {
        duplicates: DuplicateHandling::Skip,
        ..ImportOptions::default()
    };
    importer_for(FormatId::RoamJson)
        .import(&ImportContext::new(), &roam_source(), &skip, &vault)
        .unwrap();
    assert_eq!(vault.read_file(&base_path).unwrap(), b"edited");
}

#[test]
fn note_template_source_id_is_filled_for_tracked_formats() {
    let vault = MemoryVaultWriter::new();
    let opts = ImportOptions {
        note_template: Some("ID={{sourceId}}\n{{body}}".into()),
        ..ImportOptions::default()
    };
    importer_for(FormatId::RoamJson)
        .import(&ImportContext::new(), &roam_source(), &opts, &vault)
        .unwrap();
    let note = paths(&vault)
        .into_iter()
        .find(|p| p.ends_with("Book.md"))
        .expect("page note");
    let text = String::from_utf8(vault.read_file(&note).unwrap()).unwrap();
    assert!(text.contains("ID=p1"), "{text}");
}

#[test]
fn folders_too_deep_to_read_are_reported() {
    // The walk stops at 64 levels; everything below used to vanish without
    // a log entry.
    let root = std::env::temp_dir().join(format!("jasper-import-deep-{}", std::process::id()));
    let deep = (0..70).fold(root.clone(), |dir, _| dir.join("d"));
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(root.join("Top.md"), "top").unwrap();
    std::fs::write(deep.join("Lost.md"), "lost").unwrap();
    let source = SourceRoot::from_disk_paths(&[&root]);
    std::fs::remove_dir_all(&root).ok();

    let ctx = ImportContext::new();
    importer_for(FormatId::Html)
        .import(
            &ctx,
            &source.unwrap(),
            &ImportOptions::default(),
            &MemoryVaultWriter::new(),
        )
        .unwrap();
    let reported: Vec<_> = ctx
        .log()
        .into_iter()
        .filter(|e| e.reason.as_deref().is_some_and(|r| r.contains("64")))
        .collect();
    assert_eq!(reported.len(), 1, "{:?}", ctx.log());
    assert!(reported[0].name.ends_with("/d/d"), "{:?}", reported[0]);
}
