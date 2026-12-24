//! Tests for the Tomboy importer flow: notes land under the output folder
//! under their sanitized titles, with dates restored, malformed files
//! reported (and skipped) without failing the run, and duplicate handling
//! flowing through the shared base.

use super::*;
use crate::model::{SourceEntry, SourceRoot};
use crate::vault::MemoryVaultWriter;

fn note_with(title: &str, body: &str, created: &str, changed: &str) -> Vec<u8> {
    format!(
        "<note version=\"0.3\"><title>{title}</title><text><note-content>{title}\n\n{body}</note-content></text><create-date>{created}</create-date><last-change-date>{changed}</last-change-date></note>"
    )
    .into_bytes()
}

fn run_import(source: SourceRoot, opts: &ImportOptions) -> (ImportContext, MemoryVaultWriter) {
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    TomboyImporter
        .import(&ctx, &source, opts, &vault)
        .expect("import should not fail fatally");
    (ctx, vault)
}

/// Import into an existing vault, for multi-round scenarios.
fn run_into(vault: &MemoryVaultWriter, source: SourceRoot, opts: &ImportOptions) -> ImportContext {
    let ctx = ImportContext::new();
    TomboyImporter
        .import(&ctx, &source, opts, vault)
        .expect("import should not fail fatally");
    ctx
}

#[test]
fn notes_land_under_the_output_folder_by_title() {
    let source = SourceRoot::new(vec![SourceEntry::File(
        crate::model::SourceFile::from_bytes(
            "7300325c.note",
            note_with(
                "Simple note",
                "Body.",
                "2025-09-04T22:43:01.1881560+02:00",
                "2025-09-04T22:43:28.0+02:00",
            ),
        ),
    )]);
    let (ctx, vault) = run_import(source, &ImportOptions::default());

    assert_eq!(vault.file_count(), 1);
    let content = String::from_utf8(vault.read_file("Tomboy/Simple note.md").unwrap()).unwrap();
    assert!(
        content.starts_with(
            "---\ntomboy-id: 7300325c\ncreated: 2025-09-04T20:43:01\nchanged: 2025-09-04T20:43:28\n---\n\n"
        ),
        "{content}"
    );
    assert!(content.contains("Body."));
    assert_eq!(ctx.stats().notes, 1);
}

#[test]
fn hostile_titles_are_sanitized_by_the_shared_base() {
    let source = SourceRoot::new(vec![SourceEntry::File(
        crate::model::SourceFile::from_bytes(
            "evil.note",
            note_with(
                "Weird: title?",
                "x",
                "2025-09-04T22:43:01Z",
                "2025-09-04T22:43:01Z",
            ),
        ),
    )]);
    let (_, vault) = run_import(source, &ImportOptions::default());
    assert!(vault.exists("Tomboy/Weird title.md"));
}

#[test]
fn a_malformed_note_is_reported_and_others_still_import() {
    let source = SourceRoot::new(vec![
        SourceEntry::File(crate::model::SourceFile::from_bytes(
            "broken.note",
            b"<note><title>Broken < b</title></note>".to_vec(),
        )),
        SourceEntry::File(crate::model::SourceFile::from_bytes(
            "good.note",
            note_with(
                "Good note",
                "y",
                "2025-09-04T22:43:01Z",
                "2025-09-04T22:43:01Z",
            ),
        )),
    ]);
    let (ctx, vault) = run_import(source, &ImportOptions::default());

    assert!(vault.exists("Tomboy/Good note.md"));
    let stats = ctx.stats();
    assert_eq!(stats.failed, 1, "log: {:?}", ctx.log());
    assert_eq!(stats.notes, 1);
}

#[test]
fn non_note_files_are_skipped() {
    let source = SourceRoot::new(vec![SourceEntry::File(
        crate::model::SourceFile::from_bytes("readme.md", b"# not a tomboy note".to_vec()),
    )]);
    let (ctx, vault) = run_import(source, &ImportOptions::default());
    assert_eq!(vault.file_count(), 0);
    assert_eq!(ctx.stats().skipped, 1);
}

#[test]
fn todo_option_can_be_turned_off() {
    let xml = "<note version=\"0.3\"><title>TODO</title><text><note-content>TODO\n\n<size:huge>TODO</size:huge>\n\n<list><list-item><strikethrough>done</strikethrough></list-item></list></note-content></text></note>";
    let mut opts = ImportOptions::default();
    let mut tomboy = serde_json::Map::new();
    tomboy.insert("todo".into(), serde_json::Value::Bool(false));
    opts.format_options
        .insert("tomboy".into(), serde_json::Value::Object(tomboy));

    let source = SourceRoot::new(vec![SourceEntry::File(
        crate::model::SourceFile::from_bytes("a.note", xml.as_bytes().to_vec()),
    )]);
    let (_, vault) = run_import(source, &opts);

    let content = String::from_utf8(vault.read_file("Tomboy/TODO.md").unwrap()).unwrap();
    assert!(content.contains("- ~~done~~"), "{content}");
    assert!(!content.contains("[ ]"), "{content}");
    assert!(content.contains("## TODO"), "{content}");
}

#[test]
fn duplicate_handling_flows_through_the_base() {
    let bytes = note_with(
        "Same",
        "body",
        "2025-09-04T22:43:01Z",
        "2025-09-04T22:43:01Z",
    );
    let make_source = || {
        SourceRoot::new(vec![SourceEntry::File(
            crate::model::SourceFile::from_bytes("same.note", bytes.clone()),
        )])
    };

    // Default (create copy) numbers the second note.
    let (_, vault) = run_import(make_source(), &ImportOptions::default());
    run_into(&vault, make_source(), &ImportOptions::default());
    assert!(vault.exists("Tomboy/Same.md"));
    assert!(vault.exists("Tomboy/Same 1.md"));

    // Skip leaves what is there alone.
    let skip_opts = ImportOptions {
        duplicates: crate::options::DuplicateHandling::Skip,
        ..Default::default()
    };
    let ctx = run_into(&vault, make_source(), &skip_opts);
    assert_eq!(ctx.stats().skipped, 1);
    assert_eq!(vault.file_count(), 2);
}

#[test]
fn empty_source_reports_a_message() {
    let (ctx, vault) = run_import(SourceRoot::default(), &ImportOptions::default());
    assert_eq!(vault.file_count(), 0);
    assert!(!ctx.log().is_empty());
}

#[test]
fn a_link_to_a_long_title_names_its_note_under_the_windows_limit() {
    let title = "word ".repeat(30);
    let title = title.trim();
    let date = "2025-09-04T22:43:01.1881560+02:00";
    let link = format!("<link:internal>{title}</link:internal>");
    let notes = [
        ("a.note", note_with("Home", &link, date, date)),
        ("b.note", note_with(title, "Body.", date, date)),
    ];
    let source = SourceRoot::new(
        notes
            .into_iter()
            .map(|(name, bytes)| {
                SourceEntry::File(crate::model::SourceFile::from_bytes(name, bytes))
            })
            .collect(),
    );
    let (_, vault) =
        crate::util::with_windows_paths(|| run_import(source, &ImportOptions::default()));

    let home = String::from_utf8(vault.read_file("Tomboy/Home.md").unwrap()).unwrap();
    let target = home.split("[[").nth(1).unwrap().split("]]").next().unwrap();
    let path = format!("Tomboy/{target}.md");
    assert!(vault.exists(&path), "no note {path}");
    // The name lost part of the title, so the note keeps all of it.
    let note = String::from_utf8(vault.read_file(&path).unwrap()).unwrap();
    assert!(note.contains(&format!("# {title}")), "{note}");
}
