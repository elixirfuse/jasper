//! Hostile-input regression tests for the CSV importer.

use super::convert::convert_note_content;
use super::parse::parse_csv;
use serde_json::{json, Map};
use std::time::{Duration, Instant};

#[test]
fn short_rows_under_a_wide_header_cannot_amplify_memory() {
    // Every missing field is filled with an empty value keyed by a clone
    // of its header, so two input bytes per row (`x\n`) became one map
    // entry per column: rows x columns cells from a tiny file.
    let columns = 5_000;
    let header: Vec<String> = (0..columns).map(|i| format!("c{i}")).collect();
    let mut text = header.join(",");
    text.push('\n');
    text.push_str(&"x\n".repeat(1_000));
    let parsed = parse_csv(&text, true);
    let cells = parsed.rows.len() * parsed.headers.len();
    assert!(
        cells <= text.len() + super::parse::MAX_FILLED_CELLS,
        "{cells} cells from {} bytes",
        text.len()
    );
    assert!(parsed.dropped_rows > 0);
    assert_eq!(parsed.rows.len() + parsed.dropped_rows, 1_000);
}

#[test]
fn huge_header_name_across_many_rows_hits_byte_budget() {
    let mut text = "h".repeat(256 * 1024);
    text.push_str(",b\n");
    text.push_str(&"x\n".repeat(1_000));
    let parsed = parse_csv(&text, true);
    assert!(parsed.dropped_rows > 0, "expected byte budget to drop rows");
    assert_eq!(parsed.rows.len() + parsed.dropped_rows, 1_000);
}

#[test]
fn ordinary_files_keep_every_row() {
    let mut text = String::from("a,b,c\n");
    for i in 0..10_000 {
        text.push_str(&format!("{i},{i},{i}\n"));
    }
    let parsed = parse_csv(&text, true);
    assert_eq!(parsed.rows.len(), 10_000);
    assert_eq!(parsed.dropped_rows, 0);
}

#[test]
fn a_tag_of_many_leading_hashes_is_stripped() {
    // Leading `#`s were removed one `String::remove(0)` at a time.
    let mut row = Map::new();
    row.insert("tags".into(), json!(format!("{}x", "#".repeat(300_000))));
    let started = Instant::now();
    let out = convert_note_content(&row, &["tags".to_string()]);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "took {:?}",
        started.elapsed()
    );
    assert!(out.contains("- x"), "{}", &out[..out.len().min(200)]);
}

#[test]
fn hostile_field_values_do_not_break_the_frontmatter() {
    let mut row = Map::new();
    row.insert("title".into(), json!("a\n---\nevil: true\n"));
    row.insert("note".into(), json!("\"quoted\" \\ back"));
    let out = convert_note_content(&row, &["title".to_string(), "note".to_string()]);
    // Exactly one frontmatter block: the newline-bearing value stays one
    // quoted scalar.
    assert_eq!(out.matches("\n---").count(), 1, "{out}");
    assert!(!out.contains("\nevil: true"), "{out}");
}

#[test]
fn malformed_quotes_and_bom_do_not_panic() {
    for text in [
        "\u{feff}a,b\n1,2\n",
        "a,b\n\"unterminated,2\n",
        "\"\"\"\n\"\n",
        "a\u{e9},b\n\u{e9}\"x\",y\n",
        "\r\r\r\n\n",
    ] {
        let _ = parse_csv(text, true);
        let _ = parse_csv(text, false);
    }
}

/// A vault that refuses `.base` files, standing in for a full disk.
struct NoBaseVault(crate::vault::MemoryVaultWriter);

impl crate::vault::VaultWriter for NoBaseVault {
    fn exists(&self, path: &str) -> bool {
        self.0.exists(path)
    }
    fn is_folder(&self, path: &str) -> bool {
        self.0.is_folder(path)
    }
    fn create_folder(&self, path: &str) -> crate::error::Result<()> {
        self.0.create_folder(path)
    }
    fn write_file(
        &self,
        path: &str,
        bytes: &[u8],
        times: crate::time::FileTimes,
    ) -> crate::error::Result<()> {
        if path.ends_with(".base") {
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
fn a_failed_base_file_is_reported_in_the_log_not_stderr() {
    use crate::formats::FormatImporter;
    use crate::model::{SourceEntry, SourceFile, SourceRoot};
    let source = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
        "people.csv",
        b"name,age\nAda,36\n".to_vec(),
    ))]);
    let vault = NoBaseVault(crate::vault::MemoryVaultWriter::new());
    let ctx = crate::context::ImportContext::new();
    super::CsvImporter
        .import(
            &ctx,
            &source,
            &crate::options::ImportOptions::default(),
            &vault,
        )
        .expect("import succeeds");
    let log = format!("{:?}", ctx.log());
    assert!(log.contains(".base") && log.contains("disk full"), "{log}");
}
