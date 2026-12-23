//! Edge-case and hostile-input tests for the markdown folder importer:
//! times survive the link-repair pass, and odd names, links and archives
//! neither panic nor escape the output folder.

use super::*;
use crate::model::MemoryLoader;
use crate::vault::{FsVaultWriter, MemoryVaultWriter};
use std::sync::Arc;

fn memory_note(path: &str, content: &str) -> SourceEntry {
    SourceEntry::File(SourceFile::from_bytes(path, content.as_bytes().to_vec()))
}

fn run_import(source: SourceRoot, opts: &ImportOptions) -> (ImportContext, MemoryVaultWriter) {
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    MarkdownFolderImporter
        .import(&ctx, &source, opts, &vault)
        .expect("import should not fail fatally");
    (ctx, vault)
}

#[test]
fn link_repair_keeps_the_restored_modified_time() {
    // The link pass rewrote notes with no times, so on disk every note
    // whose links changed lost its source modified time.
    // pid + counter: parallel tests can read the same clock tick.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "jasper-import-md-times-{}-{n}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let modified_ms = 1_600_000_000_000i64;
    let times = FileTimes::from_millis(Some(1_500_000_000_000), Some(modified_ms));
    let source = SourceRoot::new(vec![
        SourceEntry::File(SourceFile::with_times(
            "A.md",
            Arc::new(MemoryLoader::new(b"see [b](B.md)\n".to_vec())),
            times,
        )),
        SourceEntry::File(SourceFile::with_times(
            "B.md",
            Arc::new(MemoryLoader::new(b"b\n".to_vec())),
            times,
        )),
    ]);
    let vault = FsVaultWriter::new(&root);
    let ctx = ImportContext::new();
    MarkdownFolderImporter
        .import(&ctx, &source, &ImportOptions::default(), &vault)
        .expect("import succeeds");
    let note = root.join("Markdown/A.md");
    let body = std::fs::read_to_string(&note).unwrap();
    let mtime = std::fs::metadata(&note).unwrap().modified().unwrap();
    let _ = std::fs::remove_dir_all(&root);
    assert!(body.contains("[[B|b]]"), "the link pass ran: {body}");
    assert_eq!(
        mtime
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64,
        modified_ms
    );
}

#[test]
fn hostile_names_and_links_stay_inside_the_output_folder() {
    let zip = crate::zipio::write_zip(&[
        (
            "../../escape.md".to_string(),
            b"[x](../../../etc/passwd)".to_vec(),
        ),
        ("a/../../b.md".to_string(), b"[[../../../c]]".to_vec()),
        (
            "日本/😀.md".to_string(),
            "[😀](😀.md) [[日本/😀]] ![](../x.png)".into(),
        ),
        ("dir/CON.md".to_string(), b"reserved".to_vec()),
        ("dir/x.png".to_string(), b"png".to_vec()),
    ])
    .expect("zip");
    let source = SourceRoot::new(vec![
        SourceEntry::File(SourceFile::from_bytes("Export.zip", zip)),
        memory_note("..md", "dots"),
        memory_note(" .md", "space"),
        memory_note("😀", "no extension"),
        memory_note(
            "x.md",
            "[a](</abs/path.md>) [b](%2E%2E/%2E%2E/y.md) [c](#) [d]()",
        ),
    ]);
    for standardize in [true, false] {
        let mut opts = ImportOptions::default();
        opts.format_options.insert(
            "markdown".to_string(),
            serde_json::json!({ "standardizeFormatting": standardize, "tagsAsProperties": true }),
        );
        let (_, vault) = run_import(source.clone(), &opts);
        for (path, _) in vault.snapshot() {
            assert!(path.starts_with("Markdown/"), "{path}");
            assert!(!path.split('/').any(|seg| seg == ".."), "{path}");
        }
    }
}

#[test]
fn case_colliding_notes_both_survive() {
    let (ctx, vault) = run_import(
        SourceRoot::new(vec![
            memory_note("Note.md", "first"),
            memory_note("note.md", "second"),
        ]),
        &ImportOptions::default(),
    );
    let notes: Vec<String> = vault
        .snapshot()
        .into_iter()
        .map(|(path, _)| path)
        .filter(|p| p.ends_with(".md"))
        .collect();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_eq!(ctx.stats().notes, 2);
}

#[test]
fn many_unclosed_backtick_runs_and_table_rows_repair_in_linear_time() {
    // Runs of ever new lengths never close; every row looks like a
    // delimiter row.
    let ticks: String = (1..1_500).map(|n| "`".repeat(n) + "x [b](B.md) ").collect();
    let rows = "|-|\n".repeat(200_000);
    let singles = "[x] `` ` ".repeat(100_000);
    let started = std::time::Instant::now();
    let (_, vault) = run_import(
        SourceRoot::new(vec![
            memory_note("B.md", "b"),
            memory_note("A.md", &format!("{ticks}\n\n{rows}\n{singles}")),
        ]),
        &ImportOptions::default(),
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
    let body = String::from_utf8(vault.read_file("Markdown/A.md").unwrap()).unwrap();
    assert_eq!(body.matches("[[B|b]]").count(), 1_499);
}
