//! Hostile-input regression tests for the Bear importer.

use super::*;

#[test]
fn a_zip_entry_inflating_past_the_cap_is_refused() {
    // 4 KiB of zeros deflates to a few bytes; read_to_end used to inflate
    // whatever the entry held (a zip bomb) with no bound.
    let zip = crate::zipio::write_zip(&[("big.txt".to_string(), vec![0u8; 4096])]).unwrap();
    let mut archive = BearZipArchive::open(zip).unwrap();
    let index = archive.entries[0].index;
    assert!(archive.read_capped(index, 1024).is_err());
    assert_eq!(archive.read_capped(index, 4096).unwrap().len(), 4096);
    assert_eq!(archive.read(index).unwrap().len(), 4096);
}

/// A minimal Bear Application Data database with one note.
fn one_note_db() -> Vec<u8> {
    // pid + counter: parallel tests can read the same clock tick.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "jasper-import-bear-hostile-{}-{n}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default(),
    ));
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE ZSFNOTE (Z_PK INTEGER PRIMARY KEY, ZPERMANENTLYDELETED INTEGER,
            ZARCHIVED INTEGER, ZTRASHED INTEGER, ZENCRYPTED INTEGER, ZCREATIONDATE REAL,
            ZMODIFICATIONDATE REAL, ZARCHIVEDDATE REAL, ZTRASHEDDATE REAL, ZTITLE TEXT,
            ZTEXT TEXT, ZUNIQUEIDENTIFIER TEXT);
         CREATE TABLE ZSFNOTEFILE (Z_PK INTEGER PRIMARY KEY, ZNOTE INTEGER,
            ZPERMANENTLYDELETED INTEGER, ZUNUSED INTEGER, ZFILENAME TEXT,
            ZUNIQUEIDENTIFIER TEXT);
         INSERT INTO ZSFNOTE VALUES
            (1, 0, 0, 0, 0, 1, 2, NULL, NULL, 'Hello', '# Hello\nbody', 'NOTE-1');",
    )
    .unwrap();
    drop(conn);
    let bytes = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    bytes
}

#[test]
fn the_database_is_found_when_directory_entries_precede_it() {
    // `entries` skips directories, so a position in it is not a zip index.
    // The database lookup passed the position to by_index and read the
    // wrong entry whenever a directory entry came first, as zip tools write.
    use std::io::Write;
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let options: zip::write::SimpleFileOptions = Default::default();
        writer.add_directory("Application Data/", options).unwrap();
        writer
            .start_file("Application Data/database.sqlite", options)
            .unwrap();
        writer.write_all(&one_note_db()).unwrap();
        writer.finish().unwrap();
    }
    let ctx = ImportContext::new();
    let vault = crate::vault::MemoryVaultWriter::new();
    BearImporter
        .import(
            &ctx,
            &SourceRoot::new(vec![crate::model::SourceEntry::File(
                SourceFile::from_bytes("Export.zip", buf.into_inner()),
            )]),
            &ImportOptions::default(),
            &vault,
        )
        .unwrap();
    assert_eq!(ctx.stats().notes, 1, "{:?}", ctx.log());
    assert!(vault.exists("Bear/Hello.md"));
}

#[test]
fn textbundle_notes_and_assets_are_read_when_directory_entries_precede_them() {
    // Same position-vs-zip-index mixup as the database lookup: with a
    // directory entry first, each note read its predecessor's bytes.
    use std::io::Write;
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let options: zip::write::SimpleFileOptions = Default::default();
        writer.add_directory("NOTE.textbundle/", options).unwrap();
        writer
            .start_file("NOTE.textbundle/text.md", options)
            .unwrap();
        writer
            .write_all(b"# Title\nthe body\n![](assets/pic.png)")
            .unwrap();
        writer
            .add_directory("NOTE.textbundle/assets/", options)
            .unwrap();
        writer
            .start_file("NOTE.textbundle/assets/pic.png", options)
            .unwrap();
        writer.write_all(&[7, 8, 9]).unwrap();
        writer.finish().unwrap();
    }
    let ctx = ImportContext::new();
    let vault = crate::vault::MemoryVaultWriter::new();
    BearImporter
        .import(
            &ctx,
            &SourceRoot::new(vec![crate::model::SourceEntry::File(
                SourceFile::from_bytes("Backup.bear2bk", buf.into_inner()),
            )]),
            &ImportOptions::default(),
            &vault,
        )
        .unwrap();
    assert_eq!(ctx.stats().failed, 0, "{:?}", ctx.log());
    let note = String::from_utf8(vault.read_file("Bear/NOTE.md").unwrap()).unwrap();
    assert!(note.contains("the body"), "{note}");
    assert_eq!(vault.read_file("Bear/pic.png").unwrap(), vec![7, 8, 9]);
}

#[test]
fn literal_nul_placeholders_in_a_note_do_not_expand_exponentially() {
    // Each code span holds two literal `\0<prev>\0` placeholders naming
    // the span before it. unmask_code recursed into every one, so the
    // output doubled per span: 2^20 copies of the first span here, and
    // 2^60 for a slightly longer note.
    let mut note = String::from("`a`");
    for i in 0..20 {
        note.push_str(&format!(" `\u{0}{i}\u{0}\u{0}{i}\u{0}`"));
    }
    let (masked, code) = convert::mask_code(&note);
    let out = convert::unmask_code(&masked, &code);
    assert!(out.len() < 4 * note.len(), "output grew to {}", out.len());
}

#[test]
fn a_literal_nul_placeholder_outside_code_is_not_replaced_by_a_code_chunk() {
    let (masked, code) = convert::mask_code("`secret` then \u{0}0\u{0}");
    let out = convert::unmask_code(&masked, &code);
    assert_eq!(out.matches("`secret`").count(), 1, "{out:?}");
}

#[test]
fn a_backup_on_disk_is_streamed_not_read_whole() {
    // A backup past MAX_SOURCE_FILE_BYTES used to fail its whole read; the
    // archive now opens through the file handle.
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/bear/backup.bear2bk");
    let file = SourceFile::on_disk(&path).unwrap();
    assert!(file.open_seekable().is_some());
    let archive = BearZipArchive::from_source(&file).expect("streamed open");
    assert!(!archive.entries.is_empty());
}

#[test]
fn invalid_image_size_comments_do_not_amplify_or_duplicate_tail() {
    let single = convert::apply_image_sizes("![](a.png)<!--{}--> tail");
    assert_eq!(single, "![](a.png)<!--{}--> tail");

    let repeated = "![](a)<!--{}-->".repeat(5_000);
    let out = convert::apply_image_sizes(&repeated);
    assert_eq!(out, repeated);
}

#[test]
fn application_database_refuses_views() {
    let bytes_path =
        std::env::temp_dir().join(format!("jasper-bear-view-{}.sqlite", std::process::id()));
    let _ = std::fs::remove_file(&bytes_path);
    let disk = rusqlite::Connection::open(&bytes_path).unwrap();
    disk.execute_batch(
        "CREATE VIEW ZSFNOTE AS
         WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM r)
         SELECT n AS Z_PK, 'x' AS ZUNIQUEIDENTIFIER, 't' AS ZTITLE, 'b' AS ZTEXT,
                0 AS ZCREATIONDATE, 0 AS ZMODIFICATIONDATE, 0 AS ZARCHIVED,
                0 AS ZARCHIVEDDATE, 0 AS ZTRASHED, 0 AS ZTRASHEDDATE, 0 AS ZENCRYPTED,
                0 AS ZPERMANENTLYDELETED
         FROM r;",
    )
    .unwrap();
    drop(disk);
    let bytes = std::fs::read(&bytes_path).unwrap();
    let _ = std::fs::remove_file(&bytes_path);
    let err = appdata::read_bear_application_database_with_wal(&bytes, None).unwrap_err();
    assert!(err.to_string().contains("table"), "{err}");
}
