//! Tests for the Bear importer: the conversion pipeline against the
//! committed `.bear2bk` fixtures and their expected outputs (port of the
//! reference convert/import/application-data suites), plus full importer
//! runs over a `MemoryVaultWriter`.
//!
//! Needs the default feature set (`zip` + `sqlite`).

use super::appdata::{
    prepare_bear_application_markdown, read_bear_application_database, BearApplicationAttachment,
    BearApplicationNote,
};
use super::convert::{convert_bear_note, BearConversionOptions, BearTagPlacement};
use super::*;
use crate::model::SourceEntry;
use crate::vault::MemoryVaultWriter;
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn fixture_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/bear")
        .join(rel)
}

fn fixture_bytes(rel: &str) -> Vec<u8> {
    std::fs::read(fixture_path(rel)).expect(rel)
}

fn expected_file(rel: &str) -> String {
    std::fs::read_to_string(fixture_path(rel)).expect(rel)
}

/// One file of a backup, following the zip Bear nests inside the one it
/// writes (archive order, like the reference test helper).
struct BackupEntry {
    name: String,
    parent: String,
    text: Option<String>,
}

fn entry_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

fn entry_extension(name: &str) -> String {
    match name.rfind('.') {
        Some(idx) if idx > 0 => name[idx + 1..].to_lowercase(),
        _ => String::new(),
    }
}

/// The note with its stamped `bear-id` (asserted present) taken out, for
/// comparison with fixtures converted without ids. A block left empty by
/// the removal goes too.
fn without_bear_id(text: &str) -> String {
    let rest = text.strip_prefix("---\n").expect("frontmatter");
    let line_end = rest.find('\n').expect("id line");
    assert!(rest[..line_end].starts_with("bear-id: "), "{text}");
    let rest = &rest[line_end + 1..];
    match rest.strip_prefix("---\n") {
        Some(body) => body.to_string(),
        None => format!("---\n{rest}"),
    }
}

fn read_backup(bytes: Vec<u8>) -> Vec<BackupEntry> {
    let mut archive = BearZipArchive::open(bytes).expect("fixture zip");
    let mut out = Vec::new();
    for entry in archive.entries.clone() {
        let extension = entry_extension(&entry.name);
        if extension == "zip" || extension == "bear2bk" {
            out.extend(read_backup(archive.read(entry.index).expect("nested zip")));
            continue;
        }
        let textual = extension == "md" || extension == "markdown" || extension == "json";
        let name = entry_name(&entry.name);
        let parent = match entry.name.rfind('/') {
            Some(idx) => entry.name[..idx].to_string(),
            None => String::new(),
        };
        let text = if textual {
            Some(crate::encoding::decode_text(
                &archive.read(entry.index).expect("entry"),
            ))
        } else {
            None
        };
        out.push(BackupEntry { name, parent, text });
    }
    out
}

/// What Bear records about a note, as the importer reads it out of
/// info.json (the archived/trashed frontmatter properties).
fn frontmatter_for(entries: &[BackupEntry], parent: &str) -> serde_json::Map<String, Value> {
    let mut frontmatter = serde_json::Map::new();
    let Some(info) = entries
        .iter()
        .find(|entry| entry.parent == parent && entry.name == "info.json")
    else {
        return frontmatter;
    };
    let info: Value = serde_json::from_str(info.text.as_deref().unwrap_or("{}")).unwrap();
    let bear = info
        .get("net.shinyfrog.bear")
        .cloned()
        .unwrap_or(Value::Null);
    let date = |key: &str| -> Option<String> {
        crate::time::unix_ms_from_iso8601(bear.get(key)?.as_str()?)
            .map(|ms| iso8601_from_unix_ms(ms)[..19].to_string())
    };
    let flag = |key: &str| bear.get(key).and_then(Value::as_i64) == Some(1);
    if flag("archived") {
        if let Some(archived) = date("archivedDate") {
            frontmatter.insert("archived".into(), Value::String(archived));
        }
    }
    if flag("trashed") {
        if let Some(trashed) = date("trashedDate") {
            frontmatter.insert("trashed".into(), Value::String(trashed));
        }
    }
    frontmatter
}

const BACKUPS: [&str; 4] = ["backup", "backup-2", "markdown-samples", "tags"];

#[test]
fn there_are_backups_to_convert() {
    for backup in BACKUPS {
        assert!(
            fixture_path(&format!("{backup}.bear2bk")).exists(),
            "expected {backup}.bear2bk in tests/fixtures/bear"
        );
    }
}

/// The committed backups must convert to exactly the committed expected
/// trees: bundle-named notes, headings dropped, tags rewritten, assets
/// resolved into the output folder with dedupe suffixes, and archived /
/// trashed frontmatter.
#[test]
fn converts_committed_backups_to_expected_outputs() {
    for backup in BACKUPS {
        let entries = read_backup(fixture_bytes(&format!("{backup}.bear2bk")));
        let notes: Vec<&BackupEntry> = entries
            .iter()
            .filter(|entry| {
                let extension = entry_extension(&entry.name);
                extension == "md" || extension == "markdown"
            })
            .collect();
        assert!(
            !notes.is_empty(),
            "{backup}: the backup should contain notes"
        );

        // One asset can be referenced from more than one note, and the
        // resolver hands back the same path for it every time.
        let mut asset_paths: BTreeMap<String, String> = BTreeMap::new();
        let mut produced: BTreeMap<String, String> = BTreeMap::new();

        for note in notes {
            // The note is named after its bundle, without the extension.
            let parent_stem = entry_name(&note.parent);
            let basename = strip_last_extension(&parent_stem);
            let mut resolve = |asset_path: &str| -> Result<String> {
                if let Some(existing) = asset_paths.get(asset_path) {
                    return Ok(existing.clone());
                }
                let name = crate::vault::base_name(asset_path).to_string();
                let (stem, ext) = match name.rfind('.') {
                    Some(idx) if idx > 0 => (name[..idx].to_string(), name[idx..].to_string()),
                    _ => (name.clone(), String::new()),
                };
                let mut candidate = format!("Bear/{name}");
                let mut index = 1;
                while asset_paths.values().any(|taken| *taken == candidate) {
                    candidate = format!("Bear/{stem} {index}{ext}");
                    index += 1;
                }
                asset_paths.insert(asset_path.to_string(), candidate.clone());
                Ok(candidate)
            };
            let converted = convert_bear_note(
                note.text.as_deref().unwrap_or(""),
                BearConversionOptions {
                    basename: &basename,
                    parent: &note.parent,
                    flatten_tags: false,
                    tag_placement: BearTagPlacement::Inline,
                    resolve_asset: &mut resolve,
                },
            )
            .expect("conversion");

            let frontmatter = frontmatter_for(&entries, &note.parent);
            // processFrontMatter writes these onto the note the importer
            // has already saved, so the file ends up as one then the other.
            produced.insert(
                format!("{basename}.md"),
                format!(
                    "{}{}",
                    util::serialize_front_matter(&frontmatter),
                    converted.content
                ),
            );
        }

        // Compare the produced tree against expected/<backup>/.
        let expected_dir = fixture_path("expected").join(backup);
        let mut expected: BTreeMap<String, String> = BTreeMap::new();
        collect_expected_files(&expected_dir, &mut expected);
        assert_eq!(
            produced.keys().cloned().collect::<Vec<_>>(),
            expected.keys().cloned().collect::<Vec<_>>(),
            "{backup}: produced file set differs from expected"
        );
        for (name, produced_content) in &produced {
            let expected_content = expected
                .get(name)
                .unwrap_or_else(|| panic!("{backup}: missing expected {name}"));
            assert_eq!(
                produced_content, expected_content,
                "{backup}: content differs for {name}"
            );
        }
    }
}

fn collect_expected_files(dir: &Path, out: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(dir).expect("expected dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            collect_expected_files(&path, out);
        } else {
            out.insert(name, std::fs::read_to_string(&path).expect("expected file"));
        }
    }
}

// ---------------------------------------------------------------------------
// Full importer runs
// ---------------------------------------------------------------------------

fn run_import(files: Vec<SourceEntry>) -> (ImportContext, MemoryVaultWriter) {
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    BearImporter
        .import(
            &ctx,
            &SourceRoot::new(files),
            &ImportOptions::default(),
            &vault,
        )
        .expect("import should not fail fatally");
    (ctx, vault)
}

fn zip_entry(name: &str, bytes: Vec<u8>) -> SourceEntry {
    SourceEntry::File(SourceFile::from_bytes(name, bytes))
}

fn vault_text(vault: &MemoryVaultWriter, path: &str) -> String {
    String::from_utf8(
        vault
            .read_file(path)
            .unwrap_or_else(|e| panic!("{path}: {e}")),
    )
    .unwrap()
}

#[test]
fn imports_the_committed_backup_into_the_vault() {
    let (ctx, vault) = run_import(vec![zip_entry(
        "backup.bear2bk",
        fixture_bytes("backup.bear2bk"),
    )]);

    let mut paths: Vec<String> = vault.snapshot().into_iter().map(|(p, _)| p).collect();
    paths.sort();
    assert_eq!(
        paths,
        vec![
            "Bear/2023-10-11T081102Z.md",
            "Bear/Archived File.md",
            "Bear/Encrypted File.md",
            "Bear/File with asset, content, and a tag.md",
            "Bear/File with heading only, no content.md",
            "Bear/acorn.jpeg",
            "Bear/trash/Trashed file.md",
        ]
    );
    assert_eq!(ctx.stats().notes, 6);
    assert_eq!(ctx.stats().attachments, 1);
    assert_eq!(ctx.stats().failed, 0);

    for name in [
        "2023-10-11T081102Z",
        "Archived File",
        "Encrypted File",
        "File with asset, content, and a tag",
        "File with heading only, no content",
    ] {
        let text = vault_text(&vault, &format!("Bear/{name}.md"));
        assert_eq!(
            without_bear_id(&text),
            expected_file(&format!("expected/backup/{name}.md")),
            "note {name} should match the expected conversion"
        );
    }
    assert_eq!(
        without_bear_id(&vault_text(&vault, "Bear/trash/Trashed file.md")),
        expected_file("expected/backup/Trashed file.md"),
        "the trashed note keeps its frontmatter under trash/"
    );
    let asset = vault
        .read_file("Bear/acorn.jpeg")
        .expect("asset should be copied");
    assert_eq!(asset, fixture_bytes_from_backup_asset());
}

/// The asset bytes of `backup.bear2bk`, read straight from the fixture.
fn fixture_bytes_from_backup_asset() -> Vec<u8> {
    let mut archive = BearZipArchive::open(fixture_bytes("backup.bear2bk")).unwrap();
    let index = archive
        .entries
        .iter()
        .find(|entry| entry.name.ends_with("/assets/acorn.jpeg"))
        .expect("asset entry")
        .index;
    archive.read(index).unwrap()
}

#[test]
fn extensions_and_output_folder_match_the_format() {
    let importer = BearImporter;
    assert_eq!(importer.extensions(), &["bear2bk", "zip"]);
    assert_eq!(importer.default_output_folder(), "Bear");
    assert_eq!(importer.id(), FormatId::Bear);
}

// ---------------------------------------------------------------------------
// Application Data (SQLite) import flow
// ---------------------------------------------------------------------------

/// pid + counter: parallel tests can read the same clock tick.
fn temp_db_path(tag: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "jasper-import-bear-import-{tag}-{}-{n}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default(),
    ))
}

fn create_database(path: &Path, inserts: &str) {
    let conn = Connection::open(path).expect("open temp db");
    conn.execute_batch(
        "CREATE TABLE ZSFNOTE (
            Z_PK INTEGER PRIMARY KEY,
            ZPERMANENTLYDELETED INTEGER,
            ZARCHIVED INTEGER,
            ZTRASHED INTEGER,
            ZENCRYPTED INTEGER,
            ZCREATIONDATE REAL,
            ZMODIFICATIONDATE REAL,
            ZARCHIVEDDATE REAL,
            ZTRASHEDDATE REAL,
            ZTITLE TEXT,
            ZTEXT TEXT,
            ZUNIQUEIDENTIFIER TEXT
        );
        CREATE TABLE ZSFNOTEFILE (
            Z_PK INTEGER PRIMARY KEY,
            ZNOTE INTEGER,
            ZPERMANENTLYDELETED INTEGER,
            ZUNUSED INTEGER,
            ZFILENAME TEXT,
            ZUNIQUEIDENTIFIER TEXT
        );",
    )
    .expect("schema");
    conn.execute_batch(inserts).expect("inserts");
    drop(conn);
}

fn application_database_zip(db_bytes: Vec<u8>, extra: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut entries: Vec<(String, Vec<u8>)> =
        vec![("Application Data/database.sqlite".to_string(), db_bytes)];
    entries.extend(
        extra
            .iter()
            .map(|(name, bytes)| (name.to_string(), bytes.clone())),
    );
    crate::zipio::write_zip(&entries).expect("zip")
}

fn image_db_bytes() -> Vec<u8> {
    let path = temp_db_path("images");
    create_database(
        &path,
        "INSERT INTO ZSFNOTE VALUES
            (1, 0, 1, 0, 0, 1, 2, 3, NULL, 'A note',
             '# A note\n![](photo%201.png)\n![](FILE-2/sketch.png)\n![](missing.png)\n![](assets/custom.png)\n\n#bear', 'NOTE-1');
         INSERT INTO ZSFNOTEFILE VALUES
            (1, 1, 0, 0, 'photo 1.png', 'FILE-1'),
            (2, NULL, 0, 0, 'sketch.png', 'FILE-2'),
            (3, 1, 0, 0, 'missing.png', 'FILE-3');",
    );
    let bytes = std::fs::read(&path).expect("db bytes");
    let _ = std::fs::remove_file(&path);
    bytes
}

#[test]
fn imports_an_application_data_export_through_the_importer() {
    let zip = application_database_zip(
        image_db_bytes(),
        &[
            (
                "Application Data/Local Files/Note Images/FILE-1/photo 1.png",
                vec![1, 2, 3],
            ),
            (
                "Application Data/Local Files/Note Images/FILE-2/sketch.png",
                vec![4, 5, 6],
            ),
        ],
    );
    let (ctx, vault) = run_import(vec![zip_entry("ApplicationData.zip", zip)]);

    assert!(vault.exists("Bear/archive/A note.md"));
    let note = vault_text(&vault, "Bear/archive/A note.md");
    assert!(
        note.contains("archived: 2001-01-01T00:00:03"),
        "frontmatter: {note}"
    );
    assert!(note.contains("![](Bear/photo%201.png)"), "note: {note}");
    assert!(note.contains("![](Bear/sketch.png)"));
    assert!(note.contains("![](missing.png)"));
    assert!(note.contains("![](assets/custom.png)"));
    assert!(note.contains("#bear"));
    assert!(!note.contains(".textbundle"));
    assert!(!note.contains("assets/FILE-"));
    assert_eq!(vault.read_file("Bear/photo 1.png").unwrap(), vec![1, 2, 3]);
    assert_eq!(vault.read_file("Bear/sketch.png").unwrap(), vec![4, 5, 6]);

    let skipped: Vec<String> = ctx
        .log()
        .into_iter()
        .filter(|entry| {
            entry.reason.as_deref() == Some("the attachment is missing from the export")
        })
        .map(|entry| entry.name)
        .collect();
    assert_eq!(skipped, vec!["FILE-3/missing.png"]);
    assert_eq!(ctx.stats().failed, 0);
}

#[test]
fn a_broken_database_does_not_prevent_later_backups_from_importing() {
    let broken = application_database_zip(vec![1, 2, 3], &[]);
    let valid = application_database_zip(
        image_db_bytes(),
        &[(
            "Application Data/Local Files/Note Images/FILE-1/photo 1.png",
            vec![1, 2, 3],
        )],
    );
    let (ctx, vault) = run_import(vec![
        zip_entry("Broken.zip", broken),
        zip_entry("Valid.zip", valid),
    ]);

    assert_eq!(ctx.stats().failed, 1);
    assert!(vault.exists("Bear/archive/A note.md"));
}

fn shared_unowned_db_bytes() -> Vec<u8> {
    let path = temp_db_path("shared");
    create_database(
        &path,
        "INSERT INTO ZSFNOTE VALUES
            (1, 0, 0, 0, 0, 1, 2, NULL, NULL, 'First', '# First\n![](FILE-X/shared.png)', 'NOTE-1'),
            (2, 0, 0, 0, 0, 1, 2, NULL, NULL, 'Second', '# Second\n![](FILE-X/shared.png)', 'NOTE-2');
         INSERT INTO ZSFNOTEFILE VALUES
            (1, NULL, 0, 0, 'shared.png', 'FILE-X');",
    );
    let bytes = std::fs::read(&path).expect("db bytes");
    let _ = std::fs::remove_file(&path);
    bytes
}

fn shared_unowned_zip() -> Vec<u8> {
    application_database_zip(
        shared_unowned_db_bytes(),
        &[(
            "Application Data/Local Files/Note Images/FILE-X/shared.png",
            vec![1, 2, 3],
        )],
    )
}

#[test]
fn writes_an_unowned_attachment_only_once_when_two_notes_reference_it() {
    let (ctx, vault) = run_import(vec![zip_entry("ApplicationData.zip", shared_unowned_zip())]);

    let note = vault_text(&vault, "Bear/First.md");
    assert!(note.contains("![](Bear/shared.png)"), "note: {note}");
    let note = vault_text(&vault, "Bear/Second.md");
    assert!(note.contains("![](Bear/shared.png)"), "note: {note}");
    assert_eq!(vault.read_file("Bear/shared.png").unwrap(), vec![1, 2, 3]);
    assert_eq!(ctx.stats().failed, 0);
    assert_eq!(ctx.stats().attachments, 1);
}

#[test]
fn writes_a_repeated_attachment_only_once_across_selected_exports() {
    let (ctx, vault) = run_import(vec![
        zip_entry("First.zip", shared_unowned_zip()),
        zip_entry("Second.zip", shared_unowned_zip()),
    ]);

    assert!(vault.exists("Bear/shared.png"));
    assert_eq!(ctx.stats().failed, 0);
    assert_eq!(ctx.stats().attachments, 1);
}

#[test]
fn writes_a_repeated_bear2bk_attachment_only_once_across_selected_exports() {
    let make = || {
        crate::zipio::write_zip(&[
            (
                "NOTE.textbundle/text.md".to_string(),
                b"# First\n![](assets/shared.png)".to_vec(),
            ),
            (
                "NOTE.textbundle/assets/shared.png".to_string(),
                vec![1, 2, 3],
            ),
        ])
        .expect("zip")
    };
    let (ctx, vault) = run_import(vec![
        zip_entry("First.bear2bk", make()),
        zip_entry("Second.bear2bk", make()),
    ]);

    assert!(vault.exists("Bear/shared.png"));
    assert_eq!(ctx.stats().failed, 0);
    assert_eq!(ctx.stats().attachments, 1);
    // Notes are named after their bundle; the second copy gets a suffix.
    assert!(vault.exists("Bear/NOTE.md"));
    assert!(vault.exists("Bear/NOTE 1.md"));
    assert!(vault_text(&vault, "Bear/NOTE.md").contains("![](Bear/shared.png)"));
}

/// One backup holding a single attachment per bundle, imported whole.
fn import_assets(assets: &[(&str, u8)]) -> (ImportContext, MemoryVaultWriter) {
    let mut entries = Vec::new();
    for (index, (name, byte)) in assets.iter().enumerate() {
        entries.push((
            format!("N{index}.textbundle/text.md"),
            format!("![](assets/{name})").into_bytes(),
        ));
        entries.push((format!("N{index}.textbundle/assets/{name}"), vec![*byte]));
    }
    run_import(vec![zip_entry(
        "Backup.bear2bk",
        crate::zipio::write_zip(&entries).expect("zip"),
    )])
}

#[test]
fn attachment_names_equal_after_colons_are_stripped_keep_their_own_files() {
    // The free-name search ran on `1:2.png`, then the colon was dropped, so
    // the result could be a name already handed out.
    let (_, vault) = import_assets(&[("12.png", 1), ("1:2.png", 2)]);
    assert_eq!(vault.read_file("Bear/12.png").unwrap(), [1]);
    assert_eq!(vault.read_file("Bear/12 1.png").unwrap(), [2]);
    assert!(vault_text(&vault, "Bear/N1.md").contains("Bear/12%201.png"));
}

#[test]
fn attachment_names_differing_only_in_case_keep_their_own_files() {
    // One file on macOS and Windows disks.
    let (_, vault) = import_assets(&[("Photo.png", 1), ("photo.png", 2)]);
    assert_eq!(vault.read_file("Bear/Photo.png").unwrap(), [1]);
    assert_eq!(vault.read_file("Bear/photo 1.png").unwrap(), [2]);
    assert!(!vault.exists("Bear/photo.png"));
}

#[test]
fn non_backup_entries_are_ignored() {
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    BearImporter
        .import(
            &ctx,
            &SourceRoot::new(vec![zip_entry("other.md", b"hello".to_vec())]),
            &ImportOptions::default(),
            &vault,
        )
        .expect("import");
    assert_eq!(vault.file_count(), 0);
    assert_eq!(ctx.stats().notes, 0);
}

// ---------------------------------------------------------------------------
// Application data reader + preparation (port of application-data.test.ts)
// ---------------------------------------------------------------------------

fn reader_database_fixture() -> Vec<u8> {
    let path = temp_db_path("reader");
    create_database(
        &path,
        "INSERT INTO ZSFNOTE VALUES
            (1, 0, 1, 0, 0, 1.0004, 2.9996, 3, NULL, 'A note',
             '# A note\n![](photo%201.png)\n![](FILE-3/orphan.png)', 'NOTE-1'),
            (2, 0, 0, 1, 1, 4, 5, NULL, 6, 'Secret', NULL, 'NOTE-2'),
            (3, 1, 0, 0, 0, 7, 8, NULL, NULL, 'Deleted', 'gone', 'NOTE-3');
         INSERT INTO ZSFNOTEFILE VALUES
            (0, NULL, 0, 0, 'orphan.png', 'FILE-3'),
            (1, 1, 0, 0, 'photo 1.png', 'FILE-1'),
            (2, 1, 0, 1, 'unused.png', 'FILE-2');",
    );
    let bytes = std::fs::read(&path).expect("db bytes");
    let _ = std::fs::remove_file(&path);
    bytes
}

#[test]
fn reads_notes_metadata_and_live_attachments_from_application_data() {
    let notes = read_bear_application_database(&reader_database_fixture()).expect("read");

    assert_eq!(notes.len(), 2);
    let first = &notes[0];
    assert_eq!(first.key, 1);
    assert_eq!(first.id, "NOTE-1");
    assert_eq!(first.title, "A note");
    assert_eq!(
        first.text,
        "# A note\n![](photo%201.png)\n![](FILE-3/orphan.png)"
    );
    assert_eq!(first.ctime, Some(978307201000));
    assert_eq!(first.mtime, Some(978307202999));
    assert_eq!(first.archivedtime, Some(978307203000));
    assert_eq!(first.trashedtime, None);
    assert!(!first.encrypted);
    // The unjoined but explicitly referenced orphan is adopted, ahead of
    // the note's own attachment.
    assert_eq!(
        first.attachments,
        vec![
            BearApplicationAttachment {
                id: "FILE-3".into(),
                filename: "orphan.png".into()
            },
            BearApplicationAttachment {
                id: "FILE-1".into(),
                filename: "photo 1.png".into()
            },
        ]
    );

    let second = &notes[1];
    assert!(second.encrypted);
    assert_eq!(second.trashedtime, Some(978307206000));
}

#[test]
fn rewrites_only_known_local_attachment_targets() {
    let mut notes = read_bear_application_database(&reader_database_fixture()).expect("read");
    let note = &mut notes[0];
    note.attachments.push(BearApplicationAttachment {
        id: "FILE-4".into(),
        filename: "diagram (final).png".into(),
    });
    note.text
        .push_str("\n![](diagram%20(final).png)\n[site](https://bear.app/)\n![](missing.png)");

    let prepared = prepare_bear_application_markdown(note);

    assert_eq!(
        prepared.content,
        "# A note\n![](assets/FILE-1/photo%201.png)\n![](assets/FILE-3/orphan.png)\
         \n![](assets/FILE-4/diagram%20%28final%29.png)\n[site](https://bear.app/)\n![](missing.png)"
    );
    let mut keys: Vec<&String> = prepared.assets.keys().collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "NOTE-1.textbundle/assets/FILE-1/photo 1.png",
            "NOTE-1.textbundle/assets/FILE-3/orphan.png",
            "NOTE-1.textbundle/assets/FILE-4/diagram (final).png",
        ]
    );
}

#[test]
fn does_not_rewrite_attachment_examples_inside_code() {
    let note = BearApplicationNote {
        key: 1,
        id: "NOTE-1".into(),
        title: "Examples".into(),
        text: "![](photo.png)\n`![](photo.png)`\n```md\n![](photo.png)\n```".into(),
        ctime: None,
        mtime: None,
        archivedtime: None,
        trashedtime: None,
        encrypted: false,
        attachments: vec![BearApplicationAttachment {
            id: "FILE-1".into(),
            filename: "photo.png".into(),
        }],
    };
    let prepared = prepare_bear_application_markdown(&note);
    assert_eq!(
        prepared.content,
        "![](assets/FILE-1/photo.png)\n`![](photo.png)`\n```md\n![](photo.png)\n```"
    );
}

#[test]
fn same_named_attachment_links_resolve_in_attachment_list_order() {
    let note = BearApplicationNote {
        key: 1,
        id: "NOTE-1".into(),
        title: "Duplicates".into(),
        text: "![](photo.png)\n![](photo.png)".into(),
        ctime: None,
        mtime: None,
        archivedtime: None,
        trashedtime: None,
        encrypted: false,
        attachments: vec![
            BearApplicationAttachment {
                id: "FILE-1".into(),
                filename: "photo.png".into(),
            },
            BearApplicationAttachment {
                id: "FILE-2".into(),
                filename: "photo.png".into(),
            },
        ],
    };
    let prepared = prepare_bear_application_markdown(&note);
    assert_eq!(
        prepared.content,
        "![](assets/FILE-1/photo.png)\n![](assets/FILE-2/photo.png)"
    );
}

#[test]
fn a_broken_database_is_reported_not_fatal() {
    assert!(read_bear_application_database(&[1, 2, 3]).is_err());
    assert!(read_bear_application_database(b"not a database").is_err());
}

// ---------------------------------------------------------------------------
// Convert-level regressions that the fixtures don't cover
// ---------------------------------------------------------------------------

#[test]
fn deep_link_rewrite_targets_imported_names() {
    let mapping = vec![(
        Some("NOTE-1".to_string()),
        IdMappingEntry {
            title: "My Note".to_string(),
            filename: "My Note.md".to_string(),
            path: "Bear/My Note.md".to_string(),
            times: FileTimes::default(),
            written: true,
        },
    )];
    let content =
        "See [other](bear://x-callback-url/open-note?id=NOTE-1) and [x](bear://x-callback-url/open-note?id=NOTE-404).";
    let updated = replace_open_note_links(content, &mapping);
    assert_eq!(
        updated,
        "See [other](My%20Note.md) and [x](bear://x-callback-url/open-note?id=NOTE-404)."
    );

    // Parameters after the id belong to the link that is replaced.
    let content = "[o](bear://x-callback-url/open-note?id=NOTE-1&show_window=no) \
                   <bear://x-callback-url/open-note?id=NOTE-1&a=b> \
                   [x](bear://x-callback-url/open-note?id=NOTE-404&a=b)";
    assert_eq!(
        replace_open_note_links(content, &mapping),
        "[o](My%20Note.md) <My%20Note.md> [x](bear://x-callback-url/open-note?id=NOTE-404&a=b)"
    );
}

#[test]
fn property_placement_writes_tags_frontmatter_through_the_importer() {
    let zip = crate::zipio::write_zip(&[
        (
            "Tagged note.textbundle/text.md".to_string(),
            b"# Tagged note\nInline tags: #tag and #nested/child".to_vec(),
        ),
        (
            "NOTE.textbundle/info.json".to_string(),
            br#"{"net.shinyfrog.bear": {"uniqueIdentifier": "NOTE-1", "creationDate": "2023-10-11T08:08:52Z", "modificationDate": "2023-10-11T08:10:40Z", "archived": 0, "trashed": 0}}"#.to_vec(),
        ),
    ])
    .expect("zip");
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    let mut options = ImportOptions::default();
    options
        .format_options
        .insert("bear".into(), serde_json::json!({"tagsAsProperties": true}));
    BearImporter
        .import(
            &ctx,
            &SourceRoot::new(vec![zip_entry("t.bear2bk", zip)]),
            &options,
            &vault,
        )
        .expect("import");
    let note = vault_text(&vault, "Bear/Tagged note.md");
    assert!(note.starts_with("---\n"), "frontmatter: {note}");
    assert!(note.contains("tags:"), "frontmatter: {note}");
    assert!(note.contains("tag"), "frontmatter: {note}");
    assert!(
        !note.contains("#tag"),
        "inline tags moved to property: {note}"
    );
    assert!(
        !note.contains("#nested"),
        "inline tags moved to property: {note}"
    );
}

#[path = "wal_tests.rs"]
mod wal_tests;

#[path = "links_tests.rs"]
mod links_tests;
