//! Data-loss regressions for the Samsung Notes importer.

use super::*;
use crate::context::ImportContext;
use crate::error::LogOutcome;
use crate::model::{SourceEntry, SourceFile, SourceRoot};
use crate::options::ImportOptions;
use crate::time::FileTimes;
use crate::vault::MemoryVaultWriter;
use std::path::PathBuf;

/// A vault that refuses to write drawings, standing in for a full disk or
/// a permission error on one attachment.
struct NoSvgVault(MemoryVaultWriter);

impl VaultWriter for NoSvgVault {
    fn exists(&self, path: &str) -> bool {
        self.0.exists(path)
    }
    fn is_folder(&self, path: &str) -> bool {
        self.0.is_folder(path)
    }
    fn create_folder(&self, path: &str) -> crate::error::Result<()> {
        self.0.create_folder(path)
    }
    fn write_file(&self, path: &str, bytes: &[u8], times: FileTimes) -> crate::error::Result<()> {
        if path.ends_with(".svg") {
            return Err(crate::error::ImportError::other("disk full"));
        }
        self.0.write_file(path, bytes, times)
    }
    fn read_file(&self, path: &str) -> crate::error::Result<Vec<u8>> {
        self.0.read_file(path)
    }
    fn remove_file(&self, path: &str) -> crate::error::Result<()> {
        self.0.remove_file(path)
    }
    fn list_dir(&self, path: &str) -> Vec<String> {
        self.0.list_dir(path)
    }
}

#[test]
fn a_drawing_that_fails_to_write_does_not_lose_the_note() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/samsung-notes/04-marker4-highlighter.sdocx");
    let source = SourceRoot::new(vec![SourceEntry::File(
        SourceFile::on_disk(fixture).expect("fixture"),
    )]);
    let vault = NoSvgVault(MemoryVaultWriter::new());
    let ctx = ImportContext::new();
    SamsungNotesImporter
        .import(&ctx, &source, &ImportOptions::default(), &vault)
        .expect("import should not fail fatally");

    let note = vault
        .read_file("Samsung Notes/04-marker4-highlighter.md")
        .expect("the note is written without its drawing");
    assert!(String::from_utf8(note).unwrap().contains("Text"));
    assert!(
        ctx.log()
            .iter()
            .any(|entry| entry.outcome == LogOutcome::Failed && entry.name.contains("Ink.svg")),
        "{:?}",
        ctx.log()
    );
}

#[test]
fn skip_mode_keeps_both_same_titled_notes_of_one_run() {
    let bytes = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/samsung-notes/04-marker4-highlighter.sdocx"),
    )
    .expect("fixture");
    let source = SourceRoot::new(vec![
        SourceEntry::File(SourceFile::from_bytes("a.sdocx", bytes.clone())),
        SourceEntry::File(SourceFile::from_bytes("b.sdocx", bytes)),
    ]);
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = ImportOptions {
        duplicates: crate::options::DuplicateHandling::Skip,
        // Both notes render the same title, so they collide on one path.
        title_template: Some("Same".into()),
        ..ImportOptions::default()
    };
    SamsungNotesImporter
        .import(&ctx, &source, &opts, &vault)
        .expect("import should not fail fatally");

    let notes: Vec<String> = vault
        .snapshot()
        .into_iter()
        .map(|(path, _)| path)
        .filter(|path| path.ends_with(".md"))
        .collect();
    assert_eq!(notes.len(), 2, "{notes:?}");
    for path in &notes {
        let body = String::from_utf8(vault.read_file(path).unwrap()).unwrap();
        assert!(body.contains("Text"), "{path} was written empty");
    }
}
