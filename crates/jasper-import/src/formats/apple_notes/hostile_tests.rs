//! Hostile-input regression tests for the Apple Notes importer: databases
//! and blobs a corrupt or attacker-written store could carry.

use super::store::{build_store, note, Run, StoreSpec};
use crate::context::ImportContext;
use crate::formats::apple_notes::AppleNotesImporter;
use crate::formats::FormatImporter;
use crate::model::{SourceEntry, SourceFile, SourceRoot};
use crate::options::ImportOptions;
use crate::vault::VaultWriter;

fn import_bytes(bytes: Vec<u8>) -> (ImportContext, crate::vault::MemoryVaultWriter) {
    let source = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
        "NoteStore.sqlite",
        bytes,
    ))]);
    let ctx = ImportContext::new();
    let vault = crate::vault::MemoryVaultWriter::new();
    // Id stamping off: these assertions compare converted bodies.
    let mut opts = ImportOptions::default();
    opts.format_options.insert(
        "apple-notes".to_string(),
        serde_json::json!({"saveSourceId": false}),
    );
    let _ = AppleNotesImporter.import(&ctx, &source, &opts, &vault);
    (ctx, vault)
}

fn store_with(edit: impl FnOnce(&rusqlite::Connection, i64)) -> Vec<u8> {
    let spec = StoreSpec {
        notes: vec![note("Hello", vec![Run::text("Hello\n"), Run::text("body")])],
        ..Default::default()
    };
    let built = build_store(&spec);
    {
        let conn = rusqlite::Connection::open(&built.path).unwrap();
        edit(&conn, built.folder_pk);
    }
    std::fs::read(&built.path).unwrap()
}

#[test]
fn folder_whose_parent_is_itself_does_not_recurse_forever() {
    // A folder row whose ZPARENT names its own primary key used to recurse
    // in resolve_folder until the stack overflowed (an uncatchable abort).
    let bytes = store_with(|conn, folder| {
        conn.execute(
            "UPDATE ziccloudsyncingobject SET ZPARENT = ?1 WHERE Z_PK = ?1",
            [folder],
        )
        .unwrap();
    });
    let (ctx, _) = import_bytes(bytes);
    assert!(ctx.stats().failed >= 1, "cycle reported: {:?}", ctx.log());
    assert_eq!(
        ctx.stats().notes,
        1,
        "the note still imports: {:?}",
        ctx.log()
    );
}

#[test]
fn two_folders_parented_on_each_other_do_not_recurse_forever() {
    let bytes = store_with(|conn, folder| {
        conn.execute(
            "INSERT INTO ziccloudsyncingobject (Z_PK, Z_ENT, ZTITLE2, ZIDENTIFIER, ZFOLDERTYPE, ZPARENT, ZOWNER) \
             SELECT 900, Z_ENT, 'Loop', 'LOOP-1', 0, ?1, ZOWNER FROM ziccloudsyncingobject WHERE Z_PK = ?1",
            [folder],
        )
        .unwrap();
        conn.execute(
            "UPDATE ziccloudsyncingobject SET ZPARENT = 900 WHERE Z_PK = ?1",
            [folder],
        )
        .unwrap();
    });
    let (ctx, _) = import_bytes(bytes);
    assert!(ctx.stats().failed >= 1, "cycle reported: {:?}", ctx.log());
    assert_eq!(
        ctx.stats().notes,
        1,
        "the note still imports: {:?}",
        ctx.log()
    );
}

#[test]
fn a_long_chain_of_internal_links_does_not_overflow_the_stack() {
    // Note i links to note i+1. Each unresolved link imports its target
    // inline (import_note -> format -> resolve_note -> import_note), so a
    // chain this long nested thousands of converter frames deep.
    use super::store::attachment;
    const CHAIN: usize = 3000;
    const INTERNAL_LINK: &str = "com.apple.notes.inlinetextattachment.link";
    let id = |i: usize| format!("{i:08x}-0000-0000-0000-000000000000");
    let mut spec = StoreSpec::default();
    for i in 0..CHAIN {
        let link = format!("LINK-{i}");
        spec.notes.push(
            note(
                &format!("N{i}"),
                vec![
                    Run::text(&format!("N{i}\n")),
                    Run::text("").attachment(&link, INTERNAL_LINK),
                ],
            )
            .identifier(Some(id(i).to_uppercase())),
        );
        spec.attachments
            .push(attachment(&link, INTERNAL_LINK).token(format!("applenotes:note/{}", id(i + 1))));
    }
    let built = build_store(&spec);
    let bytes = std::fs::read(&built.path).unwrap();
    let (ctx, vault) = import_bytes(bytes);
    assert_eq!(ctx.stats().notes, CHAIN as u64, "{:?}", ctx.log());
    let first = String::from_utf8(vault.read_file("Apple Notes/N0.md").unwrap()).unwrap();
    assert!(first.contains("[[Apple Notes/N1]]"), "{first}");
    // A note deferred past the inline depth still gets its body and link.
    let deep = String::from_utf8(vault.read_file("Apple Notes/N20.md").unwrap()).unwrap();
    assert!(deep.contains("[[Apple Notes/N21]]"), "{deep}");
}

#[test]
fn run_lengths_count_utf16_units_around_astral_characters() {
    // Apple writes attribute-run lengths in UTF-16 code units (NSString).
    // An emoji is two units, so counting chars shifted every later run by
    // one per astral character: "x😀y bold" became "x😀y **b**old".
    let spec = StoreSpec {
        notes: vec![note(
            "Emoji",
            vec![
                Run::text("Emoji\n"),
                Run::text("x\u{1F600}y "),
                Run::text("bold").bold(),
                Run::text(" tail"),
            ],
        )],
        ..Default::default()
    };
    let built = build_store(&spec);
    let (ctx, vault) = import_bytes(std::fs::read(&built.path).unwrap());
    assert_eq!(ctx.stats().notes, 1, "{:?}", ctx.log());
    let body = String::from_utf8(vault.read_file("Apple Notes/Emoji.md").unwrap()).unwrap();
    assert_eq!(body, "x\u{1F600}y **bold** tail");
}

#[test]
fn a_table_whose_cell_embeds_the_same_table_does_not_recurse_forever() {
    // Each cell's run names the table's own attachment identifier, so
    // formatting a cell fetched and formatted the table again, unbounded.
    use super::store::{attachment, encode_table_with_cell_attachment};
    const TABLE: &str = "com.apple.notes.table";
    let blob = encode_table_with_cell_attachment(
        &[&["\u{FFFC}"]],
        "com.apple.notes.ICTable",
        ("TABLE-1", TABLE),
    );
    let spec = StoreSpec {
        notes: vec![note(
            "Nested",
            vec![
                Run::text("Nested\n"),
                Run::text("").attachment("TABLE-1", TABLE),
            ],
        )],
        attachments: vec![attachment("TABLE-1", TABLE).mergeable(blob)],
    };
    let built = build_store(&spec);
    let (ctx, _) = import_bytes(std::fs::read(&built.path).unwrap());
    assert_eq!(ctx.stats().notes, 1, "{:?}", ctx.log());
}

#[test]
fn a_note_with_a_damaged_table_or_scan_keeps_its_other_text() {
    // The decode error left the converter through `?`, so one damaged
    // attachment blob lost the text of the whole note.
    use super::store::attachment;
    for (uti, marker, label) in [
        (
            "com.apple.notes.table",
            "**Cannot decode table**",
            "Table in Damaged",
        ),
        (
            "com.apple.notes.gallery",
            "**Cannot decode scan**",
            "Scan in Damaged",
        ),
    ] {
        let spec = StoreSpec {
            notes: vec![note(
                "Damaged",
                vec![
                    Run::text("Damaged\n"),
                    Run::text("before\n"),
                    Run::text("").attachment("BLOB-1", uti),
                    Run::text("\nafter"),
                ],
            )],
            attachments: vec![attachment("BLOB-1", uti).mergeable(b"not a gzip blob".to_vec())],
        };
        let built = build_store(&spec);
        let (ctx, vault) = import_bytes(std::fs::read(&built.path).unwrap());
        assert_eq!(ctx.stats().notes, 1, "{:?}", ctx.log());
        assert_eq!(ctx.stats().failed, 1, "the loss is reported");
        assert!(
            ctx.log().iter().any(|entry| entry.name == label),
            "{:?}",
            ctx.log()
        );
        let body = String::from_utf8(vault.read_file("Apple Notes/Damaged.md").unwrap()).unwrap();
        assert_eq!(body, format!("before\n{marker}\nafter"));
    }
}

#[test]
fn a_note_of_more_than_a_megabyte_is_imported() {
    let long = "word ".repeat(300_000);
    let spec = StoreSpec {
        notes: vec![note(
            "Long",
            vec![Run::text("Long\n"), Run::text(long.trim_end())],
        )],
        ..Default::default()
    };
    let built = build_store(&spec);
    let (ctx, vault) = import_bytes(std::fs::read(&built.path).unwrap());
    assert_eq!(ctx.stats().notes, 1, "{:?}", ctx.log());
    let body = String::from_utf8(vault.read_file("Apple Notes/Long.md").unwrap()).unwrap();
    assert_eq!(body, long.trim_end());
}

#[test]
fn a_note_with_an_absurd_number_of_lines_is_refused() {
    // Every line becomes fragments that each carry a copy of the run's
    // attributes, so 64 MB of newlines asked for tens of gigabytes.
    let spec = StoreSpec {
        notes: vec![note(
            "Lines",
            vec![Run::text("Lines\n"), Run::text(&"a\n".repeat(600_000))],
        )],
        ..Default::default()
    };
    let built = build_store(&spec);
    let (ctx, _) = import_bytes(std::fs::read(&built.path).unwrap());
    assert_eq!(ctx.stats().notes, 0);
    assert_eq!(ctx.stats().failed, 1, "{:?}", ctx.log());
}

#[test]
fn a_table_claiming_a_huge_grid_is_not_allocated() {
    // 100k ordering entries per axis is under 1 MiB of blob but asked
    // compute_cells for a 10^10-cell grid of Strings (hundreds of GiB).
    use super::store::{attachment, encode_table_axes};
    const TABLE: &str = "com.apple.notes.table";
    let blob = encode_table_axes(100_000, 100_000, "com.apple.notes.ICTable");
    let spec = StoreSpec {
        notes: vec![note(
            "Huge",
            vec![
                Run::text("Huge\n"),
                Run::text("before "),
                Run::text("").attachment("TABLE-1", TABLE),
            ],
        )],
        attachments: vec![attachment("TABLE-1", TABLE).mergeable(blob)],
    };
    let built = build_store(&spec);
    let (ctx, vault) = import_bytes(std::fs::read(&built.path).unwrap());
    assert_eq!(ctx.stats().notes, 1, "{:?}", ctx.log());
    let body = String::from_utf8(vault.read_file("Apple Notes/Huge.md").unwrap()).unwrap();
    assert!(body.starts_with("before"), "{body}");
}

#[test]
fn a_skipped_duplicate_attachment_links_to_the_sanitized_name() {
    // The database filename "a:b.png" is written as "ab.png". When Skip finds
    // that file already in the vault, the link used the raw name instead.
    use super::store::attachment;
    let png = b"\x89PNG\r\n\x1a\nfake".to_vec();
    let spec = StoreSpec {
        notes: vec![note(
            "Photo",
            vec![
                Run::text("Photo\n"),
                Run::text("").attachment("PHOTO-1", "public.png"),
            ],
        )],
        attachments: vec![
            attachment("PHOTO-1", "public.png").media_filename(Some("a:b.png".to_string()))
        ],
    };
    let built = build_store(&spec);
    let media = built.media_files[0].0.clone();
    let source = SourceRoot::new(vec![
        SourceEntry::File(SourceFile::from_bytes(
            "NoteStore.sqlite",
            std::fs::read(&built.path).unwrap(),
        )),
        SourceEntry::File(SourceFile::from_bytes(
            format!("Accounts/ACCOUNT-1/Media/{media}/a:b.png"),
            png.clone(),
        )),
    ]);
    let ctx = ImportContext::new();
    let vault = crate::vault::MemoryVaultWriter::new();
    vault
        .write_file(
            "Apple Notes/Attachments/ab.png",
            &png,
            crate::time::FileTimes::default(),
        )
        .unwrap();
    let opts = ImportOptions {
        duplicates: crate::options::DuplicateHandling::Skip,
        ..Default::default()
    };
    AppleNotesImporter
        .import(&ctx, &source, &opts, &vault)
        .unwrap();
    let body = String::from_utf8(vault.read_file("Apple Notes/Photo.md").unwrap()).unwrap();
    assert!(
        body.contains("[[Apple Notes/Attachments/ab.png]]"),
        "{body}"
    );
}

#[test]
fn notes_still_in_the_write_ahead_log_are_imported() {
    // Notes keeps NoteStore.sqlite in WAL mode: recent edits live in
    // NoteStore.sqlite-wal until a checkpoint. The snapshot copied only the
    // main file, so those notes silently went missing.
    let spec = StoreSpec {
        notes: vec![note(
            "Old",
            vec![Run::text("Old\n"), Run::text("checkpointed")],
        )],
        ..Default::default()
    };
    let built = build_store(&spec);
    let conn = rusqlite::Connection::open(&built.path).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    let old = built.note_pks[0];
    conn.execute(
        "INSERT INTO ziccloudsyncingobject (Z_PK, Z_ENT, ZTITLE1, ZIDENTIFIER, ZFOLDER, ZCREATIONDATE1, ZMODIFICATIONDATE1, ZISPINNED, ZISPASSWORDPROTECTED) \
         SELECT 990, Z_ENT, 'Recent', 'NOTE-RECENT', ZFOLDER, ZCREATIONDATE1, ZMODIFICATIONDATE1, 0, 0 \
         FROM ziccloudsyncingobject WHERE Z_PK = ?1",
        [old],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO zicnotedata (Z_PK, ZNOTE, ZDATA) SELECT 990, 990, ZDATA FROM zicnotedata WHERE ZNOTE = ?1",
        [old],
    )
    .unwrap();
    // Read both files while the connection still holds the WAL open.
    let main = std::fs::read(&built.path).unwrap();
    let wal = std::fs::read(built.path.with_extension("sqlite-wal")).unwrap();
    assert!(!wal.is_empty());
    let source = SourceRoot::new(vec![
        SourceEntry::File(SourceFile::from_bytes("NoteStore.sqlite", main)),
        SourceEntry::File(SourceFile::from_bytes("NoteStore.sqlite-wal", wal)),
    ]);
    let ctx = ImportContext::new();
    let vault = crate::vault::MemoryVaultWriter::new();
    AppleNotesImporter
        .import(&ctx, &source, &ImportOptions::default(), &vault)
        .unwrap();
    drop(conn);
    assert_eq!(ctx.stats().notes, 2, "{:?}", ctx.log());
}

#[test]
fn bare_horizontal_rule_body_does_not_panic_when_stamping_source_id() {
    assert!(!super::is_frontmatter_block("---"));
    let stamped = super::apply_source_id("---", "NOTE-1");
    assert!(
        stamped.ends_with("---\n---") || stamped.ends_with("\n---\n---"),
        "{stamped}"
    );
}

#[test]
fn hostile_indent_amount_is_clamped() {
    use super::note::NoteConverter;
    use super::proto::{self, AttributeRun, Document, Note, ParagraphStyle};
    let doc = Document {
        version: None,
        note: Some(Note {
            note_text: "item\u{2028}line2".to_string(),
            attribute_runs: vec![AttributeRun {
                length: 10,
                paragraph_style: Some(ParagraphStyle {
                    style_type: proto::style_type::DOTTED_LIST,
                    indent_amount: i32::MAX,
                    ..Default::default()
                }),
                ..Default::default()
            }],
        }),
    };
    let built = build_store(&StoreSpec::default());
    let db = super::db::NotesDb::open(&built.path).unwrap();
    struct NoCtx {
        db: super::db::NotesDb,
    }
    impl super::note::NoteContext for NoCtx {
        fn omit_first_line(&self) -> bool {
            false
        }
        fn include_handwriting(&self) -> bool {
            false
        }
        fn strict_line_breaks(&self) -> bool {
            false
        }
        fn db(&self) -> &super::db::NotesDb {
            &self.db
        }
        fn resolve_attachment(
            &mut self,
            _id: i64,
            _uti: &str,
            _has_fallback: bool,
        ) -> Option<String> {
            None
        }
        fn report_undecodable(&mut self, _: &str, _: &str, _: crate::error::ImportError) {}
        fn resolve_note(&mut self, _pk: i64) -> Option<String> {
            None
        }
    }
    let out = NoteConverter::new(doc)
        .format(&mut NoCtx { db }, false, "")
        .unwrap();
    assert!(out.len() < 1024, "output blew up to {} bytes", out.len());
}

#[test]
fn notes_db_refuses_recursive_view() {
    let path = std::env::temp_dir().join(format!(
        "jasper-apple-notes-view-{}.sqlite",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE VIEW z_primarykey AS
         WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM r)
         SELECT n AS z_ent, 'ICNote' AS z_name FROM r;",
    )
    .unwrap();
    drop(conn);
    let err = super::db::NotesDb::open(&path)
        .err()
        .expect("view must be rejected");
    let _ = std::fs::remove_file(&path);
    assert!(err.to_string().contains("table"), "{err}");
}
