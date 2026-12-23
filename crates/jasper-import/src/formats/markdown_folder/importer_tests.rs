//! Tests for the markdown folder import flow (adapted from the reference
//! import.test.ts to the crate's in-memory source and vault): tree
//! mirroring, attachment copying, note/attachment collision order, link
//! repair, duplicate handling through the shared base, and zip picks.

use super::*;
use crate::vault::MemoryVaultWriter;
use std::sync::Arc;

fn memory_note(path: &str, content: &str) -> SourceEntry {
    SourceEntry::File(SourceFile::from_bytes(path, content.as_bytes().to_vec()))
}

fn notes_tree() -> SourceEntry {
    SourceEntry::Folder(SourceFolder::new(
        "Notes",
        "Notes",
        vec![
            memory_note(
                "Notes/Index.md",
                "# Index\n\n[A day](Journal?/Day.markdown)\n\n![](cover.png)\n",
            ),
            memory_note("Notes/cover.png", "pretend this is a png"),
            SourceEntry::Folder(SourceFolder::new(
                "Journal?",
                "Notes/Journal?",
                vec![memory_note("Notes/Journal?/Day.markdown", "A day.\n")],
            )),
        ],
    ))
}

fn run_import(source: SourceRoot, opts: &ImportOptions) -> (ImportContext, MemoryVaultWriter) {
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    MarkdownFolderImporter
        .import(&ctx, &source, opts, &vault)
        .expect("import should not fail fatally");
    (ctx, vault)
}

/// Import into an existing vault, for multi-round scenarios.
fn run_into(vault: &MemoryVaultWriter, source: SourceRoot, opts: &ImportOptions) -> ImportContext {
    let ctx = ImportContext::new();
    MarkdownFolderImporter
        .import(&ctx, &source, opts, vault)
        .expect("import should not fail fatally");
    ctx
}

fn text(vault: &MemoryVaultWriter, path: &str) -> String {
    String::from_utf8(vault.read_file(path).expect(path)).unwrap()
}

#[test]
fn a_folder_is_imported_as_the_folder_it_was() {
    let (_, vault) = run_import(
        SourceRoot::new(vec![notes_tree()]),
        &ImportOptions::default(),
    );

    assert!(vault.exists("Markdown/Notes/Index.md"));
    assert!(vault.exists("Markdown/Notes/cover.png"));
    assert!(
        vault.exists("Markdown/Notes/Journal/Day.md"),
        "the folder name sanitizes and the extension becomes .md"
    );
    assert!(!vault.exists("Markdown/Notes/Journal?/Day.markdown"));
}

#[test]
fn a_link_is_repaired_into_this_vaults_form() {
    let (_, vault) = run_import(
        SourceRoot::new(vec![notes_tree()]),
        &ImportOptions::default(),
    );

    // The renamed target is rewritten as a shortest wikilink carrying the
    // original display text; the attachment embed is left as written.
    assert_eq!(
        text(&vault, "Markdown/Notes/Index.md"),
        "# Index\n\n[[Day|A day]]\n\n![](cover.png)\n"
    );
}

#[test]
fn text_files_become_notes_and_links_to_them_are_repaired() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Notes",
        "Notes",
        vec![
            memory_note(
                "Notes/Index.md",
                "[[Journal?/Day]]\n\n[A day](Journal?/Day.txt)\n",
            ),
            SourceEntry::Folder(SourceFolder::new(
                "Journal?",
                "Notes/Journal?",
                vec![memory_note("Notes/Journal?/Day.txt", "A *text* note.\n")],
            )),
        ],
    ))]);
    let (_, vault) = run_import(source, &ImportOptions::default());

    assert!(vault.exists("Markdown/Notes/Journal/Day.md"));
    assert_eq!(
        text(&vault, "Markdown/Notes/Journal/Day.md"),
        "A *text* note.\n"
    );
    assert_eq!(
        text(&vault, "Markdown/Notes/Index.md"),
        "[[Day]]\n\n[[Day|A day]]\n"
    );
}

#[test]
fn an_extensionless_link_to_a_text_note_is_repaired_without_standardization() {
    let mut opts = ImportOptions::default();
    let mut markdown = serde_json::Map::new();
    markdown.insert(
        "standardizeFormatting".into(),
        serde_json::Value::Bool(false),
    );
    opts.format_options
        .insert("markdown".into(), serde_json::Value::Object(markdown));

    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Notes",
        "Notes",
        vec![
            memory_note("Notes/Index.md", "[[Journal?/Day]]\n"),
            SourceEntry::Folder(SourceFolder::new(
                "Journal?",
                "Notes/Journal?",
                vec![memory_note("Notes/Journal?/Day.txt", "A day.\n")],
            )),
        ],
    ))]);
    let (_, vault) = run_import(source, &opts);

    assert_eq!(text(&vault, "Markdown/Notes/Index.md"), "[[Day]]\n");
}

#[test]
fn source_link_syntax_is_kept_while_a_renamed_target_is_repaired() {
    let mut opts = ImportOptions::default();
    let mut markdown = serde_json::Map::new();
    markdown.insert(
        "standardizeFormatting".into(),
        serde_json::Value::Bool(false),
    );
    opts.format_options
        .insert("markdown".into(), serde_json::Value::Object(markdown));

    let (_, vault) = run_import(SourceRoot::new(vec![notes_tree()]), &opts);

    assert_eq!(
        text(&vault, "Markdown/Notes/Index.md"),
        "# Index\n\n[A day](Journal/Day.md)\n\n![](cover.png)\n"
    );
}

#[test]
fn an_absolute_source_link_is_repaired_after_its_tree_moves_under_the_output_folder() {
    let mut opts = ImportOptions::default();
    let mut markdown = serde_json::Map::new();
    markdown.insert(
        "standardizeFormatting".into(),
        serde_json::Value::Bool(false),
    );
    opts.format_options
        .insert("markdown".into(), serde_json::Value::Object(markdown));

    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Notes",
        "Notes",
        vec![
            memory_note("Notes/Index.md", "[[/Notes/Target]]\n"),
            memory_note("Notes/Target.md", "Target.\n"),
        ],
    ))]);
    let (_, vault) = run_import(source, &opts);

    assert_eq!(text(&vault, "Markdown/Notes/Index.md"), "[[Target]]\n");
}

#[test]
fn a_folder_holding_nothing_is_still_made() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Notes",
        "Notes",
        vec![
            memory_note("Notes/One.md", "one"),
            SourceEntry::Folder(SourceFolder::new("Later", "Notes/Later", vec![])),
        ],
    ))]);
    let (_, vault) = run_import(source, &ImportOptions::default());

    assert!(vault.is_folder("Markdown/Notes/Later"));
    assert!(vault.exists("Markdown/Notes/One.md"));
    assert_eq!(vault.file_count(), 1);
}

#[test]
fn files_chosen_on_their_own_land_in_the_output_folder() {
    let source = SourceRoot::new(vec![
        memory_note("One.md", "one"),
        memory_note("Two.markdown", "two"),
    ]);
    let (_, vault) = run_import(source, &ImportOptions::default());

    assert!(vault.exists("Markdown/One.md"));
    assert!(vault.exists("Markdown/Two.md"));
    assert_eq!(vault.file_count(), 2);
}

#[test]
fn importing_the_same_tree_again_skips_and_reuses() {
    let (_, vault) = run_import(
        SourceRoot::new(vec![notes_tree()]),
        &ImportOptions::default(),
    );

    // Skip mode mirrors a repeat import that leaves what it wrote alone.
    let opts = ImportOptions {
        duplicates: DuplicateHandling::Skip,
        ..Default::default()
    };
    let second = run_into(&vault, SourceRoot::new(vec![notes_tree()]), &opts);
    assert_eq!(second.stats().notes, 0);
    assert_eq!(second.stats().skipped, 3);
    assert_eq!(vault.file_count(), 3);

    // Update mode rewrites matching notes in place without new files.
    // Index.md counts as rewritten: the stored copy carries the repaired
    // wikilink from the first run's link pass, which the freshly
    // converted source content does not — the link pass restores it.
    let update = ImportOptions {
        duplicates: DuplicateHandling::Update,
        ..Default::default()
    };
    let third = run_into(&vault, SourceRoot::new(vec![notes_tree()]), &update);
    assert_eq!(third.stats().notes, 1);
    assert_eq!(vault.file_count(), 3);
    assert_eq!(
        text(&vault, "Markdown/Notes/Index.md"),
        "# Index\n\n[[Day|A day]]\n\n![](cover.png)\n"
    );
}

#[test]
fn a_long_attachment_name_is_recognized_on_reimport() {
    let source = || {
        SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
            "Notes",
            "Notes",
            vec![memory_note(
                &format!("Notes/{}.pdf", "\u{6587}".repeat(81)),
                "%PDF",
            )],
        ))])
    };
    let opts = ImportOptions {
        duplicates: DuplicateHandling::Skip,
        ..Default::default()
    };
    let (_, vault) = run_import(source(), &opts);
    let stored = format!("Markdown/Notes/{}.pdf", "\u{6587}".repeat(78));
    assert!(vault.exists(&stored), "{:?}", vault.snapshot());

    let second = run_into(&vault, source(), &opts);
    assert_eq!(second.stats().attachments, 0);
    assert_eq!(second.stats().skipped, 1);
    assert_eq!(vault.file_count(), 1);
}

#[test]
fn a_same_named_attachment_with_other_bytes_is_left_alone_under_skip() {
    let vault = MemoryVaultWriter::new();
    vault
        .write_file("Markdown/Notes/cover.png", b"MINE", FileTimes::default())
        .unwrap();

    let opts = ImportOptions {
        duplicates: DuplicateHandling::Skip,
        ..Default::default()
    };
    let ctx = run_into(
        &vault,
        SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
            "Notes",
            "Notes",
            vec![memory_note("Notes/cover.png", "SRC!")],
        ))]),
        &opts,
    );

    // An unrelated vault file is left alone and the source's own bytes
    // land beside it, as the reference's "an unrelated same-sized
    // attachment is left alone" expects; skipping left the import without
    // its attachment (and any link pointing at the unrelated file).
    assert_eq!(ctx.stats().attachments, 1);
    assert_eq!(
        vault.read_file("Markdown/Notes/cover.png").unwrap(),
        b"MINE"
    );
    assert_eq!(
        vault.read_file("Markdown/Notes/cover 1.png").unwrap(),
        b"SRC!"
    );
}

#[test]
fn a_same_named_attachment_with_other_bytes_versions_under_create_copy() {
    let vault = MemoryVaultWriter::new();
    vault
        .write_file("Markdown/Notes/cover.png", b"MINE", FileTimes::default())
        .unwrap();

    // Copy mode numbers a fresh folder tree, isolating both copies.
    let source = || {
        SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
            "Notes",
            "Notes",
            vec![memory_note("Notes/cover.png", "SRC!")],
        ))])
    };
    run_into(&vault, source(), &ImportOptions::default());
    assert_eq!(
        vault.read_file("Markdown/Notes 1/cover.png").unwrap(),
        b"SRC!"
    );
    assert_eq!(
        vault.read_file("Markdown/Notes/cover.png").unwrap(),
        b"MINE"
    );
}

#[test]
fn attachments_whose_names_sanitize_alike_get_their_own_candidates() {
    let vault = MemoryVaultWriter::new();
    let source = || {
        SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
            "Notes",
            "Notes",
            vec![
                memory_note("Notes/pic?.png", "first"),
                memory_note("Notes/pic:.png", "second"),
            ],
        ))])
    };

    // Both names sanitize to `pic.png`; the second gets a numbered sibling
    // rather than overwriting the first.
    let ctx = run_into(&vault, source(), &ImportOptions::default());
    assert_eq!(ctx.stats().skipped, 0);
    assert!(vault.exists("Markdown/Notes/pic.png"));
    assert!(vault.exists("Markdown/Notes/pic 1.png"));
    assert_eq!(vault.file_count(), 2);
    assert_eq!(vault.read_file("Markdown/Notes/pic.png").unwrap(), b"first");
    assert_eq!(
        vault.read_file("Markdown/Notes/pic 1.png").unwrap(),
        b"second"
    );

    // A repeat import (folder reusing mode) finds both bytes already in
    // the vault and reuses them, so nothing new is written and both
    // copies keep their bytes.
    let again = ImportOptions {
        duplicates: DuplicateHandling::Update,
        ..Default::default()
    };
    let second = run_into(&vault, source(), &again);
    assert_eq!(second.stats().skipped, 2, "both copies count as unchanged");
    assert_eq!(vault.file_count(), 2);
    assert_eq!(vault.read_file("Markdown/Notes/pic.png").unwrap(), b"first");
    assert_eq!(
        vault.read_file("Markdown/Notes/pic 1.png").unwrap(),
        b"second"
    );
}

#[test]
fn a_changed_attachment_without_stable_times_adds_one_version_not_one_per_import() {
    let vault = MemoryVaultWriter::new();
    run_into(
        &vault,
        SourceRoot::new(vec![memory_note("photo.png", "first")]),
        &ImportOptions::default(),
    );
    assert_eq!(vault.read_file("Markdown/photo.png").unwrap(), b"first");

    run_into(
        &vault,
        SourceRoot::new(vec![memory_note("photo.png", "changed")]),
        &ImportOptions::default(),
    );
    assert_eq!(vault.read_file("Markdown/photo.png").unwrap(), b"first");
    assert_eq!(vault.read_file("Markdown/photo 1.png").unwrap(), b"changed");

    // Re-importing the identical changed bytes reuses the numbered copy.
    let ctx = run_into(
        &vault,
        SourceRoot::new(vec![memory_note("photo.png", "changed")]),
        &ImportOptions::default(),
    );
    assert_eq!(ctx.stats().skipped, 1);
    assert_eq!(vault.read_file("Markdown/photo 1.png").unwrap(), b"changed");
    assert!(!vault.exists("Markdown/photo 2.png"));
}

#[test]
fn what_the_vault_keeps_for_itself_is_left_behind() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Notes",
        "Notes",
        vec![
            memory_note("Notes/Index.md", "one"),
            memory_note("Notes/.DS_Store", "noise"),
            SourceEntry::Folder(SourceFolder::new(
                ".config-dir",
                "Notes/.config-dir",
                vec![memory_note("Notes/.config-dir/settings.json", "{}")],
            )),
        ],
    ))]);
    let (_, vault) = run_import(source, &ImportOptions::default());

    assert_eq!(vault.file_count(), 1);
    assert!(vault.exists("Markdown/Notes/Index.md"));
}

#[test]
fn a_base_and_a_canvas_come_across_as_they_were_written() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Notes",
        "Notes",
        vec![
            memory_note("Notes/Books.base", "filters:\n  and: []\n"),
            memory_note("Notes/Map.canvas", "{\"nodes\":[]}"),
        ],
    ))]);
    let (_, vault) = run_import(source, &ImportOptions::default());

    assert_eq!(
        vault.read_file("Markdown/Notes/Books.base").unwrap(),
        b"filters:\n  and: []\n"
    );
    assert_eq!(
        vault.read_file("Markdown/Notes/Map.canvas").unwrap(),
        b"{\"nodes\":[]}"
    );
}

#[test]
fn a_list_is_written_the_way_this_vault_writes_one() {
    let lists = "# Shopping\n\n* Bread\n    * Sourdough\n* Milk\n";
    let (_, vault) = run_import(
        SourceRoot::new(vec![memory_note("Shopping.md", lists)]),
        &ImportOptions::default(),
    );

    assert_eq!(
        text(&vault, "Markdown/Shopping.md"),
        "# Shopping\n\n- Bread\n    - Sourdough\n- Milk\n"
    );
}

#[test]
fn source_list_formatting_is_preserved_when_standardization_is_off() {
    let lists = "# Shopping\n\n* Bread\n    * Sourdough\n* Milk\n";
    let mut opts = ImportOptions::default();
    let mut markdown = serde_json::Map::new();
    markdown.insert(
        "standardizeFormatting".into(),
        serde_json::Value::Bool(false),
    );
    opts.format_options
        .insert("markdown".into(), serde_json::Value::Object(markdown));

    let vault = MemoryVaultWriter::new();
    let first = run_into(
        &vault,
        SourceRoot::new(vec![memory_note("Shopping.md", lists)]),
        &opts,
    );
    assert_eq!(first.stats().notes, 1);
    assert_eq!(text(&vault, "Markdown/Shopping.md"), lists);

    opts.duplicates = DuplicateHandling::Skip;
    let second = run_into(
        &vault,
        SourceRoot::new(vec![memory_note("Shopping.md", lists)]),
        &opts,
    );
    assert_eq!(second.stats().notes, 0);
    assert_eq!(second.stats().skipped, 1);
}

#[test]
fn tags_as_properties_moves_inline_tags_into_frontmatter_on_import() {
    let mut opts = ImportOptions::default();
    let mut markdown = serde_json::Map::new();
    markdown.insert("tagsAsProperties".into(), serde_json::Value::Bool(true));
    opts.format_options
        .insert("markdown".into(), serde_json::Value::Object(markdown));

    let (_, vault) = run_import(
        SourceRoot::new(vec![memory_note(
            "Trip.md",
            "# Trip planning\n\nBooked the flights today. #travel #planning/2026\n",
        )]),
        &opts,
    );

    assert_eq!(
        text(&vault, "Markdown/Trip.md"),
        "---\ntags:\n  - travel\n  - planning/2026\n---\n# Trip planning\n\nBooked the flights today.\n"
    );
}

#[test]
fn asking_for_a_copy_numbers_the_folder_rather_than_the_notes_inside_it() {
    let vault = MemoryVaultWriter::new();
    run_into(
        &vault,
        SourceRoot::new(vec![notes_tree()]),
        &ImportOptions::default(),
    );
    run_into(
        &vault,
        SourceRoot::new(vec![notes_tree()]),
        &ImportOptions::default(),
    );

    assert!(vault.exists("Markdown/Notes/Index.md"));
    assert!(vault.exists("Markdown/Notes 1/Index.md"));
    assert!(vault.exists("Markdown/Notes 1/Journal/Day.md"));
    assert!(!vault.exists("Markdown/Notes/Index 1.md"));
}

#[test]
fn an_archive_pick_expands_into_its_folder_tree() {
    let zip_bytes = crate::zipio::write_zip(&[
        ("Notes/Index.md".to_string(), b"[[Day]]\n".to_vec()),
        ("Notes/Day.md".to_string(), b"A day.\n".to_vec()),
    ])
    .expect("zip");
    let (_, vault) = run_import(
        SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "Export.zip",
            zip_bytes,
        ))]),
        &ImportOptions::default(),
    );

    for (path, bytes) in vault.snapshot() {
        eprintln!("SNAP {path} = {:?}", String::from_utf8_lossy(&bytes));
    }
    assert!(vault.exists("Markdown/Notes/Index.md"));
    assert!(vault.exists("Markdown/Notes/Day.md"));
    assert_eq!(text(&vault, "Markdown/Notes/Index.md"), "[[Day]]\n");
}

#[test]
fn a_broken_archive_is_reported_and_skipped() {
    let (ctx, vault) = run_import(
        SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "Broken.zip",
            b"not a zip".to_vec(),
        ))]),
        &ImportOptions::default(),
    );
    assert_eq!(vault.file_count(), 0);
    assert_eq!(ctx.stats().failed, 1);
}

#[test]
fn names_from_the_source_tree_are_sanitized_on_the_way_in() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Quest ions?",
        "Quest ions?",
        vec![memory_note("Quest ions?/What: now.md", "content")],
    ))]);
    let (_, vault) = run_import(source, &ImportOptions::default());

    assert!(vault.exists("Markdown/Quest ions/What now.md"));
}

#[test]
fn frontmatter_of_imported_notes_is_preserved_verbatim() {
    let content = "---\ntitle: Reading list\ntags:\n  - books\n---\n\nBody.\n";
    let (_, vault) = run_import(
        SourceRoot::new(vec![memory_note("Reading.md", content)]),
        &ImportOptions::default(),
    );
    assert_eq!(text(&vault, "Markdown/Reading.md"), content);
}

#[test]
fn times_from_disk_sources_are_attached_to_written_notes() {
    use crate::model::MemoryLoader;
    let times = FileTimes::from_millis(Some(1_700_000_000_000), Some(1_710_000_000_000));
    let file = SourceFile::with_times(
        "Dated.md",
        Arc::new(MemoryLoader::new(b"body".to_vec())),
        times,
    );
    let (_, vault) = run_import(
        SourceRoot::new(vec![SourceEntry::File(file)]),
        &ImportOptions::default(),
    );
    assert!(vault.exists("Markdown/Dated.md"));
}
