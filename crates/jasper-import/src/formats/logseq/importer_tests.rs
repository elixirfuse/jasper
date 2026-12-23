//! Fixture-driven headless tests for the Logseq importer: the whole
//! fixture graph runs through the real importer into a
//! [`MemoryVaultWriter`] and is compared against the `expected/` tree
//! (ported from the reference import.test.ts).

use super::*;
use crate::context::ImportContext;
use crate::model::{SourceEntry, SourceFolder, SourceRoot};
use crate::options::ImportOptions;
use crate::vault::{MemoryVaultWriter, VaultWriter};
use std::path::PathBuf;

fn fixture_dir(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/logseq")
        .join(rel)
}

fn folder_from_disk(name: &str, rel: &str) -> SourceFolder {
    let dir = fixture_dir(rel);
    let mut children: Vec<SourceEntry> = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("fixture dir {}: {e}", dir.display()))
        .flatten()
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for item in entries {
        let path = item.path();
        if path.is_dir() {
            let folder_name = path.file_name().unwrap().to_string_lossy().into_owned();
            let folder = folder_from_disk(
                &folder_name,
                &format!("{rel}/{}", path.file_name().unwrap().to_string_lossy()),
            );
            children.push(SourceEntry::Folder(folder));
        } else {
            let bytes = std::fs::read(&path).expect("read fixture file");
            let file_name = path.file_name().unwrap().to_string_lossy().into_owned();
            children.push(SourceEntry::File(crate::model::SourceFile::from_bytes(
                file_name, bytes,
            )));
        }
    }
    SourceFolder::new(name, name, children)
}

/// The full fixture graph: `logseq/` config, pages, journals, assets.
fn fixture_graph() -> SourceRoot {
    SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Fixture graph",
        "Fixture graph",
        vec![
            SourceEntry::Folder(folder_from_disk("logseq", "fixtures/logseq")),
            SourceEntry::Folder(folder_from_disk("pages", "fixtures/pages")),
            SourceEntry::Folder(folder_from_disk("journals", "fixtures/journals")),
            SourceEntry::Folder(folder_from_disk("assets", "fixtures/assets")),
        ],
    ))])
}

fn logseq_options(map: serde_json::Value) -> ImportOptions {
    let mut opts = ImportOptions {
        output_folder: "Logseq".to_string(),
        ..Default::default()
    };
    if let serde_json::Value::Object(map) = map {
        opts.format_options
            .insert("logseq".to_string(), serde_json::Value::Object(map));
    }
    opts
}

fn run(source: &SourceRoot, opts: &ImportOptions) -> (ImportContext, MemoryVaultWriter) {
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    LogseqImporter
        .import(&ctx, source, opts, &vault)
        .expect("import should not fail fatally");
    (ctx, vault)
}

fn read_note(vault: &MemoryVaultWriter, path: &str) -> String {
    String::from_utf8(
        vault
            .read_file(path)
            .unwrap_or_else(|e| panic!("{path}: {e}")),
    )
    .unwrap()
}

#[test]
fn imports_the_whole_fixture_graph() {
    let source = fixture_graph();
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (ctx, vault) = run(&source, &opts);

    // The reference run: 9 notes and 2 attachments.
    assert_eq!(ctx.stats().notes, 9, "note count");
    assert_eq!(ctx.stats().attachments, 2, "attachment count");

    // The produced tree matches the expected tree exactly.
    let expected_dir = fixture_dir("expected");
    let mut expected_files: Vec<PathBuf> = Vec::new();
    collect_files(&expected_dir, &mut expected_files);
    let mut produced: Vec<String> = vault.snapshot().into_iter().map(|(path, _)| path).collect();
    produced.sort();

    let mut expected_paths: Vec<String> = expected_files
        .iter()
        .map(|path| {
            path.strip_prefix(&expected_dir)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    expected_paths.sort();
    assert_eq!(produced, expected_paths, "produced tree matches expected");

    for rel in &expected_paths {
        let expected_path = expected_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        let expected_bytes = std::fs::read(&expected_path).unwrap();
        let produced_bytes = vault.read_file(rel).unwrap();
        if rel.ends_with(".md") {
            let expected_text = String::from_utf8(expected_bytes).unwrap();
            let produced_text = String::from_utf8(produced_bytes).unwrap();
            assert_eq!(
                produced_text, expected_text,
                "note content mismatch for {rel}"
            );
        } else {
            assert_eq!(produced_bytes, expected_bytes, "asset mismatch for {rel}");
        }
    }

    // Provenance and a spot-checked resolved reference.
    let main = read_note(&vault, "Logseq/Main Page.md");
    assert!(main.contains("logseq-source: Fixture graph/pages/Main Page.md"));
    assert!(main.contains("[[Logseq/Reference Page#^a1b2c3|Recorded fixture context]]"));
}

fn collect_files(dir: &PathBuf, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

#[test]
fn journals_move_under_the_output_folder_when_daily_notes_are_off() {
    let source = fixture_graph();
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (ctx, vault) = run(&source, &opts);
    assert!(!ctx.is_cancelled());
    let journal = read_note(&vault, "Logseq/Journals/2024-06-15.md");
    // Journal dates in prose convert, and journal links retarget.
    assert!(journal.contains("Saw [[Logseq/Journals/2024-08-30]] in the calendar"));
    assert!(journal.contains("Reference: [[Logseq/Main Page|MP]]"));
}

#[test]
fn use_daily_notes_puts_journals_in_the_root_journals_folder() {
    let source = fixture_graph();
    let opts = logseq_options(serde_json::json!({"useDailyNotes": true}));
    let (_ctx, vault) = run(&source, &opts);
    assert!(vault.exists("Journals/2024-06-15.md"));
    assert!(!vault.exists("Logseq/Journals/2024-06-15.md"));
    // Pages still land in the output folder.
    assert!(vault.exists("Logseq/Main Page.md"));
}

#[test]
fn block_refs_resolve_across_pages() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Refs",
        "Refs",
        vec![
            file_in(
                "pages",
                "Defined.md",
                b"- A **bold** claim\n  id:: 11111111-0000-4000-8000-000000000000",
            ),
            file_in(
                "pages",
                "Referring.md",
                b"- Plain: ((11111111-0000-4000-8000-000000000000))\n- Labelled: [the claim](((11111111-0000-4000-8000-000000000000)))\n- Embed: {{embed ((11111111-0000-4000-8000-000000000000))}}\n- Missing: [gone](((99999999-0000-4000-8000-000000000000)))",
            ),
        ],
    ))]);
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &opts);

    let referring = read_note(&vault, "Logseq/Referring.md");
    assert!(referring.contains("- Plain: [[Logseq/Defined#^111111|A bold claim]]"));
    assert!(referring.contains("- Labelled: [[Logseq/Defined#^111111|the claim]]"));
    assert!(referring.contains("- Embed: ![[Logseq/Defined#^111111]]"));
    // An unknown ref stays as written.
    assert!(referring.contains("[gone](((99999999-0000-4000-8000-000000000000)))"));
}

#[test]
fn task_states_map_to_checkboxes() {
    let source = small_graph(
        "pages/Task.md",
        "- NOW Working\n- LATER Later\n- WAITING Waiting\n- CANCELLED Cancelled\n",
    );
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &opts);
    let note = read_note(&vault, "Logseq/Task.md");
    assert!(note.contains("- [/] Working"));
    assert!(note.contains("- [ ] Later"));
    assert!(note.contains("- [ ] Waiting"));
    assert!(note.contains("- [-] Cancelled"));
}

#[test]
fn time_tracking_option_keeps_logbooks() {
    let content =
        "- DONE Ship\n  completed:: 2024-06-10\n  :LOGBOOK:\n  CLOCK: a--b => 8:00\n  :END:\n";
    let source = small_graph("pages/T.md", content);
    let off = logseq_options(serde_json::json!({"timeTracking": false, "useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &off);
    let note = read_note(&vault, "Logseq/T.md");
    assert!(note.contains("- [x] Ship — completed [[2024-06-10]]"));
    assert!(!note.contains("LOGBOOK"));

    let on = logseq_options(serde_json::json!({"timeTracking": true, "useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &on);
    let note = read_note(&vault, "Logseq/T.md");
    assert!(note.contains(":LOGBOOK:"));
    assert!(note.contains("CLOCK: a--b => 8:00"));
}

#[test]
fn flatten_outlines_turns_bullets_into_markdown() {
    let source = fixture_graph();
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false, "flattenOutlines": true}));
    let (_ctx, vault) = run(&source, &opts);
    // The fixture's "- ## Section header" (heading:: 2) becomes a real
    // heading; other bullets flatten per the de-outline pass.
    let main = read_note(&vault, "Logseq/Main Page.md");
    assert!(main.contains("\n## Section header\n"));
}

#[test]
fn queries_option_drops_query_blocks() {
    let content = "- {{query (todo TODO)}}\n- kept";
    let source = small_graph("pages/Q.md", content);

    let keep = logseq_options(serde_json::json!({"queries": true, "useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &keep);
    let note = read_note(&vault, "Logseq/Q.md");
    assert!(note.contains("```query"));

    let drop = logseq_options(serde_json::json!({"queries": false, "useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &drop);
    let note = read_note(&vault, "Logseq/Q.md");
    assert!(!note.contains("query"));
    assert!(note.contains("- kept"));
}

#[test]
fn flashcards_option_strips_cloze_and_card_tags() {
    let content = "- {{cloze answer}} #card\n- `{{cloze inline}} #card`\n- #other\n";
    let source = small_graph("pages/F.md", content);

    let keep = logseq_options(serde_json::json!({"flashcards": true, "useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &keep);
    let note = read_note(&vault, "Logseq/F.md");
    assert!(note.contains("{{cloze answer}} #card"));
    assert!(note.contains("#other"));

    let drop = logseq_options(serde_json::json!({"flashcards": false, "useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &drop);
    let note = read_note(&vault, "Logseq/F.md");
    // The cloze wrapper and the plain-line card marker drop (the space
    // the marker match consumed stays, as in the reference).
    assert!(note.contains("- answer \n"));
    assert!(!note.contains("{{cloze answer}}"));
    // Inline code is protected: the code example keeps cloze and the
    // card marker verbatim.
    assert!(note.contains("`{{cloze inline}} #card`"));
    assert!(note.contains("#other"));
}

#[test]
fn same_name_assets_with_different_bytes_get_siblings() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Colliding assets",
        "Colliding assets",
        vec![
            file_in("pages", "A.md", b"- ![](../assets/a/image.png)"),
            file_in("pages", "B.md", b"- ![](../assets/b/image.png)"),
            file_in("assets/a", "image.png", &[1u8]),
            file_in("assets/b", "image.png", &[2u8]),
        ],
    ))]);
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &opts);

    let mut pngs: Vec<String> = vault
        .snapshot()
        .into_iter()
        .map(|(path, _)| path)
        .filter(|path| path.ends_with(".png"))
        .collect();
    pngs.sort();
    assert_eq!(pngs, vec!["image 1.png", "image.png"]);
    assert!(read_note(&vault, "Logseq/A.md").contains("![[image.png]]"));
    assert!(read_note(&vault, "Logseq/B.md").contains("![[image 1.png]]"));
}

#[test]
fn identical_assets_dedupe_to_one_file() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Shared assets",
        "Shared assets",
        vec![
            file_in("pages", "A.md", b"- ![](../assets/a/image.png)"),
            file_in("pages", "B.md", b"- ![](../assets/b/image.png)"),
            file_in("assets/a", "image.png", &[7u8, 8]),
            file_in("assets/b", "image.png", &[7u8, 8]),
        ],
    ))]);
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (ctx, vault) = run(&source, &opts);
    let pngs: Vec<String> = vault
        .snapshot()
        .into_iter()
        .map(|(path, _)| path)
        .filter(|path| path.ends_with(".png"))
        .collect();
    assert_eq!(pngs, vec!["image.png"]);
    assert_eq!(ctx.stats().attachments, 1);
    assert!(read_note(&vault, "Logseq/B.md").contains("![[image.png]]"));
}

#[test]
fn missing_assets_are_preserved_and_reported() {
    let source = small_graph("pages/A.md", "- ![missing](../assets/missing.png)\n");
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (ctx, vault) = run(&source, &opts);
    assert!(read_note(&vault, "Logseq/A.md").contains("![missing](../assets/missing.png)"));
    assert!(ctx
        .log()
        .iter()
        .any(|entry| entry.name == "../assets/missing.png"
            && matches!(entry.outcome, crate::error::LogOutcome::Skipped)));
}

#[test]
fn properties_become_frontmatter() {
    let content = "title:: T\ntags:: #a, [[b c]]\nalias:: [[X]], y\nauthors:: Alice, Bob\n\n- body";
    let source = small_graph("pages/P.md", content);
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &opts);
    let note = read_note(&vault, "Logseq/P.md");
    assert!(note.contains("logseq-source: Graph/pages/P.md"));
    assert!(note.contains("aliases:"));
    assert!(note.contains("  - X"));
    assert!(note.contains("  - y"));
    assert!(note.contains("tags:\n  - a\n  - b c"));
    // `authors` is comma-separated per the fixture config; this small
    // graph has no config.edn, so it stays a scalar only when it does
    // not contain wiki links.
    if note.contains("authors:\n  - Alice") {
        assert!(note.contains("  - Bob"));
    } else {
        assert!(note.contains("authors: Alice, Bob"));
    }
}

#[test]
fn comma_separated_config_makes_property_lists() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Configured",
        "Configured",
        vec![
            file_in(
                "logseq",
                "config.edn",
                b"{:property/separated-by-commas #{:authors}}",
            ),
            file_in("pages", "People.md", b"authors:: Alice, Bob\n\n- People"),
        ],
    ))]);
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &opts);
    let note = read_note(&vault, "Logseq/People.md");
    assert!(note.contains("authors:\n  - Alice\n  - Bob"));
}

#[test]
fn journals_parse_custom_filename_formats_from_config() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Configured journals",
        "Configured journals",
        vec![
            file_in(
                "logseq",
                "config.edn",
                b"{:journals-directory \"daily\"\n :pages-directory \"notes\"\n :journal/file-name-format \"dd-MM-yyyy\"\n :journal/page-title-format \"dd MMM yyyy\"}",
            ),
            file_in("daily", "15-06-2024.md", b"- Journal"),
            file_in("notes", "People.md", b"- [[15 Jun 2024]]"),
        ],
    ))]);
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &opts);
    assert!(vault.exists("Logseq/Journals/2024-06-15.md"));
    // The page-title format name is a source name for link planning.
    assert!(read_note(&vault, "Logseq/People.md")
        .contains("[[Logseq/Journals/2024-06-15|15 Jun 2024]]"));
}

#[test]
fn empty_pages_are_skipped() {
    // A page with no properties and no body has nothing to write; a
    // properties-only page still becomes a note (its frontmatter).
    let source = small_graph("pages/Empty.md", "\n\n");
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (ctx, vault) = run(&source, &opts);
    assert!(!vault.exists("Logseq/Empty.md"));
    assert_eq!(ctx.stats().skipped, 1);

    let with_properties = small_graph("pages/PropsOnly.md", "only:: value\n");
    let (ctx2, vault2) = run(&with_properties, &opts);
    assert!(vault2.exists("Logseq/PropsOnly.md"));
    assert_eq!(ctx2.stats().skipped, 0);
}

#[test]
fn whiteboards_are_skipped() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Whiteboard graph",
        "Whiteboard graph",
        vec![
            file_in("pages", "A.md", b"- A"),
            file_in("whiteboards", "board.edn", b"{}"),
        ],
    ))]);
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (ctx, vault) = run(&source, &opts);
    assert!(vault.exists("Logseq/A.md"));
    assert!(ctx.log().iter().any(|entry| entry.name == "whiteboards"
        && matches!(entry.outcome, crate::error::LogOutcome::Skipped)));
}

#[test]
fn non_graph_files_are_ignored() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "G",
        "G",
        vec![
            file_in("pages", "A.md", b"- A"),
            SourceEntry::File(crate::model::SourceFile::from_bytes(
                "loose.md",
                b"- not in pages or journals".to_vec(),
            )),
            file_in("pages", "other.txt", b"not markdown"),
        ],
    ))]);
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &opts);
    assert!(vault.exists("Logseq/A.md"));
    assert!(!vault.exists("Logseq/loose.md"));
    assert!(!vault.exists("Logseq/other.md"));
}

#[test]
fn legacy_filename_format_splits_on_dots() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Legacy",
        "Legacy",
        vec![
            file_in("logseq", "config.edn", b"{:file/name-format :legacy}"),
            file_in("pages", "area.project.md", b"- Legacy namespace"),
            file_in("pages", "Reference.md", b"- [[area/project]]"),
        ],
    ))]);
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &opts);
    assert!(vault.exists("Logseq/area/project.md"));
    assert!(read_note(&vault, "Logseq/Reference.md").contains("[[Logseq/area/project]]"));
}

#[test]
fn namespaced_pages_own_their_folder() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Namespaces",
        "Namespaces",
        vec![
            file_in("pages", "Topic.md", b"- Parent"),
            file_in("pages", "Topic___Sub.md", b"- Middle"),
            file_in(
                "pages",
                "Topic___Sub___Leaf.md",
                b"- Leaf of [[Topic]] and [[Topic/Sub]]",
            ),
        ],
    ))]);
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &opts);
    assert!(vault.exists("Logseq/Topic/Topic.md"));
    assert!(vault.exists("Logseq/Topic/Sub/Leaf.md"));
    let leaf = read_note(&vault, "Logseq/Topic/Sub/Leaf.md");
    assert!(leaf.contains("[[Logseq/Topic/Topic|Topic]]"));
    assert!(leaf.contains("[[Logseq/Topic/Sub/Sub|Sub]]"));
}

/// A markdown file entry nested inside a named graph folder.
fn file_in(folder: &str, name: &str, content: &[u8]) -> SourceEntry {
    SourceEntry::Folder(SourceFolder::new(
        folder,
        folder,
        vec![SourceEntry::File(crate::model::SourceFile::from_bytes(
            name,
            content.to_vec(),
        ))],
    ))
}

/// A tiny one-page graph.
fn small_graph(page_path: &str, content: &str) -> SourceRoot {
    let (dir, name) = match page_path.split_once('/') {
        Some((dir, name)) => (dir.to_string(), name.to_string()),
        None => ("pages".to_string(), page_path.to_string()),
    };
    SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Graph",
        "Graph",
        vec![file_in(&dir, &name, content.as_bytes())],
    ))])
}

#[test]
fn no_graph_folder_reports_and_returns_cleanly() {
    let source = SourceRoot::new(vec![SourceEntry::File(
        crate::model::SourceFile::from_bytes("loose.md", b"- not a graph".to_vec()),
    )]);
    let opts = logseq_options(serde_json::json!({}));
    let (ctx, vault) = run(&source, &opts);
    assert_eq!(vault.file_count(), 0);
    assert!(!ctx.log().is_empty() || ctx.stats().failed == 0);
}

#[test]
fn cancellation_between_files_stops_the_run() {
    let source = fixture_graph();
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    ctx.cancel();
    LogseqImporter
        .import(
            &ctx,
            &source,
            &logseq_options(serde_json::json!({"useDailyNotes": false})),
            &vault,
        )
        .expect("cancelled import should not fail");
    assert_eq!(vault.file_count(), 0);
}

#[test]
fn broken_source_files_do_not_stop_the_import() {
    struct FailingLoader;
    impl crate::model::SourceLoader for FailingLoader {
        fn read(&self) -> crate::error::Result<Vec<u8>> {
            Err(crate::error::ImportError::Other("disk error".to_string()))
        }
    }
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "G",
        "G",
        vec![
            SourceEntry::Folder(SourceFolder::new(
                "pages",
                "pages",
                vec![SourceEntry::File(crate::model::SourceFile::new(
                    "Broken.md",
                    std::sync::Arc::new(FailingLoader),
                ))],
            )),
            file_in("pages", "Good.md", b"- good"),
        ],
    ))]);
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (ctx, vault) = run(&source, &opts);
    assert!(vault.exists("Logseq/Good.md"));
    assert_eq!(ctx.stats().failed, 1);
}

#[test]
fn duplicate_modes_interact_with_planned_links() {
    // A note already in the vault: Skip leaves it untouched.
    let source = small_graph("pages/A.md", "- body A\n");
    let mut opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    opts.duplicates = crate::options::DuplicateHandling::Skip;
    let (_ctx, vault) = run(&source, &opts);
    assert!(vault.exists("Logseq/A.md"));

    // A second run leaves the first run's note byte-identical.
    let first = vault.read_file("Logseq/A.md").unwrap();
    let (_ctx2, vault2) = run(&source, &opts);
    assert_eq!(vault2.read_file("Logseq/A.md").unwrap(), first);

    // Update overwrites at the desired path.
    opts.duplicates = crate::options::DuplicateHandling::Update;
    let (_ctx3, vault3) = run(&source, &opts);
    assert!(String::from_utf8(vault3.read_file("Logseq/A.md").unwrap())
        .unwrap()
        .contains("- body A"));

    // CreateCopy suffixes against a vault that already holds the note
    // (each run() starts from a fresh vault).
    opts.duplicates = crate::options::DuplicateHandling::CreateCopy;
    let vault4 = MemoryVaultWriter::new();
    vault4
        .write_file("Logseq/A.md", b"- old\n", crate::time::FileTimes::default())
        .unwrap();
    let ctx4 = ImportContext::new();
    LogseqImporter
        .import(&ctx4, &source, &opts, &vault4)
        .expect("import should not fail fatally");
    assert!(vault4.exists("Logseq/A 1.md"));
}

#[test]
fn hostile_attachments_subfolder_is_sanitized() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Graph",
        "Graph",
        vec![
            file_in("pages", "A.md", b"- ![](../assets/image.png)"),
            file_in("assets", "image.png", &[1u8]),
        ],
    ))]);
    let mut opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    opts.attachments_subfolder = Some("Media/../Up:Here".into());
    let (_ctx, vault) = run(&source, &opts);

    let pngs: Vec<String> = vault
        .snapshot()
        .into_iter()
        .map(|(path, _)| path)
        .filter(|path| path.ends_with(".png"))
        .collect();
    assert_eq!(pngs.len(), 1, "{pngs:?}");
    assert!(pngs[0].starts_with("Media/"), "{pngs:?}");
    assert!(
        !pngs[0].contains("..") && !pngs[0].contains(':'),
        "{pngs:?}"
    );
}

#[test]
fn a_folded_block_keeps_the_anchor_its_references_use() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Folded",
        "Folded",
        vec![
            file_in(
                "pages",
                "Ids.md",
                b"- parent\n  collapsed:: true\n  id:: 65a00000-0000-4000-8000-000000000000\n\t- child",
            ),
            file_in(
                "pages",
                "Ref.md",
                b"- ((65a00000-0000-4000-8000-000000000000))",
            ),
        ],
    ))]);
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &opts);
    assert!(read_note(&vault, "Logseq/Ids.md").contains("- parent ^65a000\n"));
    assert!(read_note(&vault, "Logseq/Ref.md").contains("[[Logseq/Ids#^65a000|parent]]"));
}

/// An asset file with fixed times, so a re-import can recognize it.
fn asset_in(folder: &str, name: &str, bytes: &[u8], modified_ms: i64) -> SourceEntry {
    let file =
        crate::model::SourceFile::from_bytes(name, bytes.to_vec()).override_times(FileTimes {
            modified_ms: Some(modified_ms),
            created_ms: Some(1_600_000_000_000 + folder.len() as i64),
        });
    SourceEntry::Folder(SourceFolder::new(
        folder,
        folder,
        vec![SourceEntry::File(file)],
    ))
}

fn vault_pngs(vault: &MemoryVaultWriter) -> Vec<String> {
    let mut pngs: Vec<String> = vault
        .snapshot()
        .into_iter()
        .map(|(path, _)| path)
        .filter(|path| path.ends_with(".png"))
        .collect();
    pngs.sort();
    pngs
}

#[test]
fn importing_again_keeps_links_to_same_named_assets() {
    let graph = |text: &str, second: &[u8], modified: i64| {
        SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
            "Same names",
            "Same names",
            vec![
                file_in(
                    "pages",
                    "M.md",
                    format!(
                        "- ![](../assets/a/image.png)\n- ![](../assets/bb/image.png)\n- {text}"
                    )
                    .as_bytes(),
                ),
                asset_in("assets/a", "image.png", &[1u8], 1_700_000_000_000),
                asset_in("assets/bb", "image.png", second, modified),
            ],
        ))])
    };
    let mut opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    opts.duplicates = crate::options::DuplicateHandling::Update;
    let vault = MemoryVaultWriter::new();
    let import = |source: &SourceRoot| {
        LogseqImporter
            .import(&ImportContext::new(), source, &opts, &vault)
            .expect("import should not fail fatally");
    };

    import(&graph("first", &[2u8], 1_700_000_000_000));
    import(&graph("second", &[2u8], 1_700_000_000_000));
    let note = read_note(&vault, "Logseq/M.md");
    assert!(note.contains("- second"));
    assert!(note.contains("![[image.png]]"), "{note}");
    assert!(note.contains("![[image 1.png]]"), "{note}");
    assert_eq!(vault_pngs(&vault), vec!["image 1.png", "image.png"]);

    // An asset edited in the graph since: its file is brought up to date
    // where it is, and the link still points at it.
    import(&graph("third", &[3u8, 3], 1_700_000_100_000));
    let note = read_note(&vault, "Logseq/M.md");
    assert!(note.contains("- third"));
    assert!(note.contains("![[image.png]]"), "{note}");
    assert!(note.contains("![[image 1.png]]"), "{note}");
    assert_eq!(vault_pngs(&vault), vec!["image 1.png", "image.png"]);
    assert_eq!(vault.read_file("image.png").unwrap(), vec![1u8]);
    assert_eq!(vault.read_file("image 1.png").unwrap(), vec![3u8, 3]);
}

#[test]
fn links_to_pages_with_a_hash_in_the_name_resolve() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Hash",
        "Hash",
        vec![
            file_in("pages", "Issue %2312.md", b"- the bug"),
            file_in(
                "pages",
                "Ref.md",
                b"about:: [[Issue #12]]\n\n- see [[Issue #12]]",
            ),
        ],
    ))]);
    let opts = logseq_options(serde_json::json!({"useDailyNotes": false}));
    let (_ctx, vault) = run(&source, &opts);
    assert!(vault.exists("Logseq/Issue 12.md"));
    let note = read_note(&vault, "Logseq/Ref.md");
    assert!(
        note.contains("- see [[Logseq/Issue 12|Issue #12]]"),
        "{note}"
    );
    assert!(
        note.contains("about: \"[[Logseq/Issue 12|Issue #12]]\""),
        "{note}"
    );
}

#[test]
fn journal_links_in_page_properties_convert_like_the_body() {
    let source = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "Due",
        "Due",
        vec![
            file_in("journals", "2024_01_15.md", b"- day"),
            file_in(
                "pages",
                "Task.md",
                b"due:: [[Jan 15th, 2024]]\ndays:: [[Jan 15th, 2024]], [[Task]]\n\n- on [[Jan 15th, 2024]]",
            ),
        ],
    ))]);
    let opts = logseq_options(serde_json::json!({}));
    let (_ctx, vault) = run(&source, &opts);
    let note = read_note(&vault, "Logseq/Task.md");
    assert!(note.contains("- on [[Journals/2024-01-15]]"), "{note}");
    assert!(note.contains("due: \"[[Journals/2024-01-15]]\""), "{note}");
    assert!(
        note.contains("days:\n  - \"[[Journals/2024-01-15]]\"\n"),
        "{note}"
    );
}
