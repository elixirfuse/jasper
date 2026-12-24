//! Fixture-driven headless tests: the staged `.enex` fixtures run through
//! the real importer into a [`MemoryVaultWriter`], and note bodies are
//! compared against the `tests/fixtures/evernote/expected` recordings
//! (ported from the reference conversion tests).
//!
//! Comparison normalization: the recordings embed attachments with
//! wikilink-style embeds carrying pixel sizes (`![[nb/attachments/dot.png|
//! 50]]`); this port links through the shared converter, which emits
//! plain markdown images without sizes (`![](Evernote/nb/attachments/dot.png)`).
//! The normalizer rewrites the recording's embeds so the underlying
//! behavior (which file is linked, how often) is what gets compared. The
//! same applies to the recordings' `* * *` horizontal rules, which the
//! shared converter renders as `---`.

use super::*;
use crate::context::ImportContext;
use crate::model::{SourceEntry, SourceRoot};
use crate::options::ImportOptions;
use crate::vault::{MemoryVaultWriter, VaultWriter};
use std::path::{Path, PathBuf};

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/evernote")
}

fn fixture_enex(name: &str) -> SourceRoot {
    let path = fixture_dir().join(format!("{name}.enex"));
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("fixture {}: {e}", path.display()));
    SourceRoot::new(vec![SourceEntry::File(
        crate::model::SourceFile::from_bytes(format!("{name}.enex"), bytes),
    )])
}

fn fixture_enex_all(names: &[&str]) -> SourceRoot {
    let mut entries = Vec::new();
    for name in names {
        let path = fixture_dir().join(format!("{name}.enex"));
        let bytes =
            std::fs::read(&path).unwrap_or_else(|e| panic!("fixture {}: {e}", path.display()));
        entries.push(SourceEntry::File(crate::model::SourceFile::from_bytes(
            format!("{name}.enex"),
            bytes,
        )));
    }
    SourceRoot::new(entries)
}

fn enex_from_text(name: &str, text: &str) -> SourceRoot {
    SourceRoot::new(vec![SourceEntry::File(
        crate::model::SourceFile::from_bytes(format!("{name}.enex"), text.as_bytes().to_vec()),
    )])
}

fn run(source: &SourceRoot, opts: &ImportOptions) -> (ImportContext, MemoryVaultWriter) {
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    EvernoteEnexImporter
        .import(&ctx, source, opts, &vault)
        .expect("import should not fail fatally");
    (ctx, vault)
}

fn default_opts() -> ImportOptions {
    ImportOptions::default()
}

fn read_note(vault: &MemoryVaultWriter, path: &str) -> String {
    String::from_utf8(
        vault
            .read_file(path)
            .unwrap_or_else(|e| panic!("{path}: {e}")),
    )
    .unwrap()
}

/// The markdown body under a note's frontmatter block (owned, so it
/// outlives the temporary the note text was read into).
fn body_of(markdown: &str) -> String {
    let Some(rest) = markdown.strip_prefix("---\n") else {
        return markdown.to_string();
    };
    match rest.find("\n---\n") {
        Some(end) => rest[end + 5..].to_string(),
        None => markdown.to_string(),
    }
}

/// Normalize an expected recording body for comparison with this port's
/// output: embed-style attachment links become the converter's markdown
/// images (sized suffixes dropped; the import root names the prefix), and
/// `* * *` rules become `---`.
fn normalize_expected(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("![[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 3..];
        let Some(end) = after.find("]]") else {
            out.push_str("![[");
            rest = after;
            continue;
        };
        let mut target = &after[..end];
        // A size suffix (`|50`, `|300x60`) is a recording-only detail.
        if let Some(pipe) = target.find('|') {
            target = &target[..pipe];
        }
        // Mirror the converter's destination escaping (spaces, parens).
        let dest: String = format!("Evernote/{target}")
            .chars()
            .flat_map(|c| match c {
                '<' | '>' | '(' | ')' => vec!['\\', c],
                _ => vec![c],
            })
            .collect();
        if dest.contains(' ') {
            out.push_str(&format!("![](<{dest}>)"));
        } else {
            out.push_str(&format!("![]({dest})"));
        }
        rest = &after[end + 2..];
        if rest.is_empty() {
            break;
        }
    }
    out.push_str(rest);
    out.replace("* * *", "---")
}

/// Content lines of a body, empty lines dropped: the reference converter
/// kept divs on single newlines where the shared converter block-separates
/// them (and vice versa), so whitespace-only separation is not compared;
/// every content line is.
fn content_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect()
}

/// Compare a produced note body against an expected recording.
fn expect_body_matches_recording(vault: &MemoryVaultWriter, notebook: &str, expected_rel: &str) {
    let expected_path = fixture_dir().join("expected").join(expected_rel);
    let expected = std::fs::read_to_string(&expected_path)
        .unwrap_or_else(|e| panic!("{}: {e}", expected_path.display()));
    let title = Path::new(expected_rel)
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let note_path = format!("{notebook}/{title}.md");
    let markdown = read_note(vault, &note_path);
    let produced = body_of(&markdown);
    let expected_body = body_of(&expected);
    assert_eq!(
        content_lines(&produced),
        content_lines(&normalize_expected(&expected_body)),
        "body mismatch for {note_path}"
    );
}

// ---------------------------------------------------------------------------
// Metadata frontmatter.
// ---------------------------------------------------------------------------

#[test]
fn metadata_frontmatter_carries_the_note_map() {
    let (ctx, vault) = run(&fixture_enex("test-internotebook_links_A"), &default_opts());
    assert_eq!(ctx.stats().notes, 3, "three notes");
    let markdown = read_note(&vault, "Evernote/test-internotebook_links_A/Note2.md");
    let front = markdown
        .strip_prefix("---\n")
        .and_then(|rest| rest.split("\n---\n").next())
        .expect("frontmatter block");
    assert!(front.contains("created: 2021-11-28T20:08:42Z"), "{front}");
    assert!(front.contains("updated: 2021-11-28T20:08:46Z"), "{front}");
    assert!(front.contains("latitude: 47.62498831089313"), "{front}");
    assert!(front.contains("longitude: 19.13870371118353"), "{front}");
    assert!(front.contains("author: example"), "{front}");
    // File times come from the note dates.
    assert_eq!(ctx.stats().attachments, 0, "no resources in this export");
}

#[test]
fn a_source_url_lands_in_frontmatter_and_the_body_matches_the_recording() {
    let (_, vault) = run(&fixture_enex("source-of-webclip"), &default_opts());
    let markdown = read_note(
        &vault,
        "Evernote/source-of-webclip/Blank website. Blank site. Nothing to see here.md",
    );
    assert!(
        markdown.contains("source: http://www.blankwebsite.com/"),
        "{markdown}"
    );
    assert!(
        body_of(&markdown).contains("**[Over 1,000 Pointless Sites]"),
        "{markdown}"
    );
    // The recording's body: bold text kept as markdown.
    let recording = std::fs::read_to_string(
        fixture_dir()
            .join("expected/source-of-webclip/Blank website. Blank site. Nothing to see here.md"),
    )
    .unwrap();
    let expected_body = body_of(&recording);
    let produced = body_of(&markdown);
    assert_eq!(produced.trim_start(), expected_body.trim_start());
}

#[test]
fn tags_land_in_frontmatter_with_nested_separator_mapping() {
    let text = r#"<?xml version="1.0"?>
    <en-export>
      <note><title>Tagged</title><created>20240101T000000Z</created>
        <tag>work_project</tag><tag>#leading</tag><tag>two words</tag>
        <content><![CDATA[<en-note><div>body</div></en-note>]]></content>
      </note>
    </en-export>"#;
    let (_, vault) = run(&enex_from_text("Tagged", text), &default_opts());
    let markdown = read_note(&vault, "Evernote/Tagged/Tagged.md");
    // The export's `_` separator becomes `/`, spaces become `-`, and a
    // leading `#` is stripped; tags form a frontmatter list.
    assert!(
        markdown.contains("tags:\n  - work/project\n  - leading\n  - two-words"),
        "{markdown}"
    );
}

// ---------------------------------------------------------------------------
// Resources: extraction, naming, and hash dedupe.
// ---------------------------------------------------------------------------

#[test]
fn resources_are_extracted_and_linked_by_hash() {
    let (_, vault) = run(&fixture_enex("image-size"), &default_opts());
    let attachments: Vec<String> = vault
        .snapshot()
        .iter()
        .map(|(path, _)| path.clone())
        .filter(|path| path.ends_with(".png"))
        .collect();
    assert_eq!(attachments.len(), 1, "one unique payload: {attachments:?}");
    assert_eq!(
        attachments[0], "Evernote/image-size/attachments/dot.png",
        "named from the resource file-name"
    );

    // The payload's MD5 is the hash the media elements reference.
    let bytes = vault.read_file(&attachments[0]).unwrap();
    assert_eq!(md5::md5_hex(&bytes), "5fae300a506d0728745732c6a6bc4e81");

    // All five media elements embed the same written file (images embed).
    let body = body_of(&read_note(
        &vault,
        "Evernote/image-size/One image placed at several sizes.md",
    ));
    let embeds = body
        .matches("![](Evernote/image-size/attachments/dot.png)")
        .count();
    assert_eq!(embeds, 5, "{body}");
}

#[test]
fn a_text_resource_links_rather_than_embeds() {
    let (_, vault) = run(&fixture_enex("test-file-with-many-dots"), &default_opts());
    let body = body_of(&read_note(
        &vault,
        "Evernote/test-file-with-many-dots/Test with files contains multiple dots.md",
    ));
    // Non-image attachments link (the recording embeds every resource;
    // this port follows the shared converter's image/link split).
    assert!(
        body.contains(
            "[](Evernote/test-file-with-many-dots/attachments/test.file.with.many.dots.txt)"
        ),
        "{body}"
    );
    let bytes = vault
        .read_file("Evernote/test-file-with-many-dots/attachments/test.file.with.many.dots.txt")
        .unwrap();
    assert_eq!(bytes, b"This is an example test file".to_vec());
    assert_eq!(
        md5::md5_hex(&bytes),
        "2c803c99b65e3d77857d8afc04b1ab1f",
        "the en-media hash is the payload digest"
    );
}

#[test]
fn resource_names_match_the_recordings() {
    let (_, vault) = run(&fixture_enex("web-clip-image-query"), &default_opts());
    // The Web Clipper's query string is dropped from the file name.
    assert!(vault.exists("Evernote/web-clip-image-query/attachments/23e4a5a4.png"));
    expect_body_matches_recording(
        &vault,
        "Evernote/web-clip-image-query",
        "web-clip-image-query/Clipped article.md",
    );

    let (_, vault) = run(&fixture_enex("long-attachment-name"), &default_opts());
    expect_body_matches_recording(
        &vault,
        "Evernote/long-attachment-name",
        "long-attachment-name/Long Attachment Name.md",
    );
}

#[test]
fn resource_attributes_pick_file_name_and_source() {
    let (_, vault) = run(
        &fixture_enex("test-resource-attributes-single-child"),
        &default_opts(),
    );
    // Two notes each carry a resource named dot.png; the copy mode gives
    // the second its own sibling file (the recording keeps both).
    let mut pngs: Vec<String> = vault
        .snapshot()
        .iter()
        .map(|(path, _)| path.clone())
        .filter(|path| path.ends_with(".png"))
        .collect();
    pngs.sort();
    assert_eq!(pngs.len(), 2, "{pngs:?}");
    assert_eq!(
        pngs,
        vec![
            "Evernote/test-resource-attributes-single-child/attachments/dot 1.png".to_string(),
            "Evernote/test-resource-attributes-single-child/attachments/dot.png".to_string(),
        ]
    );
    for note in ["Only File Name", "File Name And Source"] {
        let body = body_of(&read_note(
            &vault,
            &format!("Evernote/test-resource-attributes-single-child/{note}.md"),
        ));
        assert_eq!(body.trim(), "body", "{note}");
    }
}

#[test]
fn a_long_resource_name_keeps_its_extension() {
    let resource = |data: &str| {
        format!(
            "<resource><data encoding=\"base64\">{data}</data><mime>application/pdf</mime>\
             <resource-attributes><file-name>{}.pdf</file-name></resource-attributes></resource>",
            "\u{6587}".repeat(81)
        )
    };
    let enex = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><en-export><note><title>n</title>\
         <content><![CDATA[<en-note>body</en-note>]]></content>{}{}</note></en-export>",
        resource("b25l"),
        resource("dHdv")
    );
    let (_, vault) = run(&enex_from_text("long.enex", &enex), &default_opts());
    let stem = format!("Evernote/long.enex/attachments/{}", "\u{6587}".repeat(78));
    assert!(
        vault.exists(&format!("{stem}.pdf")),
        "{:?}",
        vault.snapshot()
    );
    assert!(
        vault.exists(&format!("{stem} 1.pdf")),
        "{:?}",
        vault.snapshot()
    );
}

#[test]
fn a_resource_without_data_is_reported_and_skipped() {
    let text = r#"<?xml version="1.0"?>
    <en-export>
      <note><title>Ghost media</title><created>20240101T000000Z</created>
        <content><![CDATA[<en-note><en-media type="image/png" hash="abc"/></en-note>]]></content>
        <resource><mime>image/png</mime></resource>
      </note>
    </en-export>"#;
    let (ctx, vault) = run(&enex_from_text("Ghost", text), &default_opts());
    assert!(ctx.stats().attachments == 0);
    assert_eq!(ctx.stats().skipped, 1, "the empty payload is reported");
    // The note still imports; the unknown hash degrades to the raw name.
    let body = body_of(&read_note(&vault, "Evernote/Ghost/Ghost media.md"));
    assert!(body.contains("abc.png"), "{body}");
}

// ---------------------------------------------------------------------------
// Tasks.
// ---------------------------------------------------------------------------

#[test]
fn en_todo_checkboxes_match_the_recording() {
    let (_, vault) = run(&fixture_enex("test-task-lists"), &default_opts());
    expect_body_matches_recording(
        &vault,
        "Evernote/test-task-lists",
        "test-task-lists/Task lists.md",
    );
}

#[test]
fn v10_task_groups_place_sorted_tasks() {
    let (_, vault) = run(&fixture_enex("task-groups"), &default_opts());

    // Tasks whose group marker is missing go before the body.
    let recording = std::fs::read_to_string(
        fixture_dir().join("expected/task-groups/Task without its group.md"),
    )
    .unwrap();
    let produced = body_of(&read_note(
        &vault,
        "Evernote/task-groups/Task without its group.md",
    ));
    assert_eq!(
        content_lines(&produced),
        content_lines(&normalize_expected(&recording)),
        "orphan task + body"
    );

    // A group with three tasks sorts by weight; the surrounding blank
    // lines follow this converter's block model.
    let group = body_of(&read_note(
        &vault,
        "Evernote/task-groups/Tasks with the same weight.md",
    ));
    let lines: Vec<&str> = group
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(
        lines,
        vec![
            "Before",
            "- [ ] Sorted first 🔽",
            "- [ ] First of two 🔽",
            "- [ ] Second of two 🔽",
            "After",
        ],
        "{group}"
    );

    // An empty group marker is removed entirely.
    let empty = body_of(&read_note(
        &vault,
        "Evernote/task-groups/Group without tasks.md",
    ));
    assert!(
        empty.contains("Before") && empty.contains("After"),
        "{empty}"
    );
    assert!(!empty.contains("ENEX"), "{empty}");
}

#[test]
fn a_task_tag_option_appends_to_task_lines() {
    let text = r#"<?xml version="1.0"?>
    <en-export>
      <note><title>Tagged tasks</title><created>20240101T000000Z</created>
        <content><![CDATA[<en-note><en-todo checked="true"/>done</en-note>]]></content>
        <task><title>Filing</title><taskStatus>open</taskStatus><taskFlag>false</taskFlag>
        <sortWeight>A</sortWeight><taskGroupNoteLevelID>g</taskGroupNoteLevelID></task>
      </note>
    </en-export>"#;
    let mut opts = ImportOptions::default();
    opts.format_options.insert(
        "evernote".to_string(),
        serde_json::json!({"taskTag": "#todo"}),
    );
    let (_, vault) = run(&enex_from_text("TaggedTasks", text), &opts);
    let body = body_of(&read_note(&vault, "Evernote/TaggedTasks/Tagged tasks.md"));
    assert!(body.contains("- [x] done"), "{body}");
    assert!(body.contains("- [ ] #todo Filing 🔽"), "{body}");
}

// ---------------------------------------------------------------------------
// Encrypted content.
// ---------------------------------------------------------------------------

#[test]
fn encrypted_content_becomes_a_labeled_code_block() {
    let text = r#"<?xml version="1.0"?>
    <en-export>
      <note><title>Secret</title><created>20240101T000000Z</created>
        <content><![CDATA[<en-note><div>before</div><en-crypt hint="hint text">CIPHERDATA</en-crypt></en-note>]]></content>
      </note>
    </en-export>"#;
    let (_, vault) = run(&enex_from_text("Secret", text), &default_opts());
    let body = body_of(&read_note(&vault, "Evernote/Secret/Secret.md"));
    assert!(
        body.contains("Encrypted content (hint: hint text):\n\n```\nCIPHERDATA\n```"),
        "{body}"
    );
    assert!(body.contains("before"));
}

// ---------------------------------------------------------------------------
// Internal links between notes.
// ---------------------------------------------------------------------------

#[test]
fn internal_links_resolve_to_wikilinks() {
    let (ctx, vault) = run(&fixture_enex("note-link-without-title"), &default_opts());
    let body = body_of(&read_note(
        &vault,
        "Evernote/note-link-without-title/Links to it.md",
    ));
    assert!(
        body.contains("Shown by its title: [[Quarterly plan]]"),
        "{body}"
    );
    // Links shown as their own URL (or with no text) keep the raw link.
    assert!(
        body.contains(
            "<evernote:///view/1000/s1/22222222-2222-2222-2222-222222222222/22222222-2222-2222-2222-222222222222/>"
        ),
        "{body}"
    );
    assert!(body.contains(
        "<evernote:///view/1000/s1/33333333-3333-3333-3333-333333333333/33333333-3333-3333-3333-333333333333/>"
    ));
    // Every registered link found its note; the raw URLs were never
    // registered, so nothing is reported unresolved.
    assert!(!has_plain_message(&ctx));
}

#[test]
fn a_link_across_notebooks_names_the_folder() {
    let (ctx, vault) = run(
        &fixture_enex_all(&["toc-pointing-elsewhere_A", "toc-pointing-elsewhere_B"]),
        &default_opts(),
    );
    let body = body_of(&read_note(
        &vault,
        "Evernote/toc-pointing-elsewhere_A/Table of Contents.md",
    ));
    assert_eq!(
        body.trim(),
        "[[toc-pointing-elsewhere_B/Shared Note|Shared Note]]"
    );
    assert!(!has_plain_message(&ctx), "the link resolved");
}

#[test]
fn an_unresolved_link_is_counted_and_reported() {
    let (ctx, vault) = run(
        &fixture_enex("note-link-to-a-renamed-note"),
        &default_opts(),
    );
    let body = body_of(&read_note(
        &vault,
        "Evernote/note-link-to-a-renamed-note/New title.md",
    ));
    assert_eq!(body.trim(), "[[Original title]]");
    assert_eq!(ctx.stats().notes, 1);
    assert!(
        ctx.log().iter().any(|entry| {
            entry.outcome == crate::error::LogOutcome::Message
                && entry
                    .name
                    .contains("1 link could not be matched to a note.")
        }),
        "{:?}",
        ctx.log()
    );
}

#[test]
fn titles_map_ambiguously_when_two_notes_share_one() {
    let text = r#"<?xml version="1.0"?>
    <en-export>
      <note><title>Same</title><created>20240101T000000Z</created>
        <content><![CDATA[<en-note><div>first</div></en-note>]]></content></note>
      <note><title>Same</title><created>20240101T000000Z</created>
        <content><![CDATA[<en-note><div>second</div></en-note>]]></content></note>
      <note><title>Pointer</title><created>20240101T000000Z</created>
        <content><![CDATA[<en-note><div><a href="evernote:///view/1/s/A/B/">Same</a></div></en-note>]]></content></note>
    </en-export>"#;
    let (ctx, vault) = run(&enex_from_text("Ambiguous", text), &default_opts());
    assert_eq!(ctx.stats().notes, 3);
    // Both Same notes exist; the ambiguous title falls back to the
    // notebook-qualified wikilink.
    assert!(vault.exists("Evernote/Ambiguous/Same.md"));
    assert!(vault.exists("Evernote/Ambiguous/Same 1.md"));
    let body = body_of(&read_note(&vault, "Evernote/Ambiguous/Pointer.md"));
    // The ambiguous title falls back to the bare-title wikilink (the
    // note's folder already ends with the notebook name).
    assert_eq!(body.trim(), "[[Same]]");
}

// ---------------------------------------------------------------------------
// Recording comparisons: code blocks.
// ---------------------------------------------------------------------------

#[test]
fn code_block_recordings_match() {
    let (_, vault) = run(&fixture_enex("code-block-indentation"), &default_opts());
    expect_body_matches_recording(
        &vault,
        "Evernote/code-block-indentation",
        "code-block-indentation/Indented with spaces.md",
    );
    expect_body_matches_recording(
        &vault,
        "Evernote/code-block-indentation",
        "code-block-indentation/Indented with non-breaking spaces.md",
    );
    expect_body_matches_recording(
        &vault,
        "Evernote/code-block-indentation",
        "code-block-indentation/Backslashes and markdown in code.md",
    );

    let (_, vault) = run(&fixture_enex("code-block-language"), &default_opts());
    expect_body_matches_recording(
        &vault,
        "Evernote/code-block-language",
        "code-block-language/Code blocks with a language.md",
    );
}

// ---------------------------------------------------------------------------
// Resilience and run behavior.
// ---------------------------------------------------------------------------

#[test]
fn a_malformed_file_fails_without_taking_the_run_down() {
    let broken = "<?xml version=\"1.0\"?><en-export><note><title>Broken";
    let good = std::fs::read(fixture_dir().join("source-of-webclip.enex")).unwrap();
    let source = SourceRoot::new(vec![
        SourceEntry::File(crate::model::SourceFile::from_bytes(
            "Broken.enex",
            broken.as_bytes().to_vec(),
        )),
        SourceEntry::File(crate::model::SourceFile::from_bytes(
            "source-of-webclip.enex",
            good,
        )),
    ]);
    let (ctx, vault) = run(&source, &default_opts());
    assert_eq!(ctx.stats().failed, 1, "{:?}", ctx.log());
    assert_eq!(ctx.stats().notes, 1, "the healthy file still imports");
    assert!(vault
        .exists("Evernote/source-of-webclip/Blank website. Blank site. Nothing to see here.md"));
}

#[test]
fn a_note_with_structure_errors_does_not_stop_its_file() {
    let text = r#"<?xml version="1.0"?>
    <en-export>
      <note><created>20240101T000000Z</created><content><![CDATA[<en-note><div>ok</div></en-note>]]></content></note>
      <note><title>Fine</title><created>20240101T000000Z</created>
        <content><![CDATA[<en-note><div>fine</div></en-note>]]></content></note>
    </en-export>"#;
    let (ctx, vault) = run(&enex_from_text("Mixed", text), &default_opts());
    // The untitled note imports as Untitled; the named one follows.
    assert!(vault.exists("Evernote/Mixed/Untitled.md"));
    assert!(vault.exists("Evernote/Mixed/Fine.md"));
    assert_eq!(ctx.stats().notes, 2);
}

#[test]
fn duplicate_handling_plans_skip_and_copy() {
    // Pre-seed the vault with an existing note, then import under Skip.
    let text = r#"<?xml version="1.0"?>
    <en-export>
      <note><title>Existing</title><created>20240101T000000Z</created>
        <content><![CDATA[<en-note><div>new body</div></en-note>]]></content></note>
    </en-export>"#;
    let vault = MemoryVaultWriter::new();
    vault
        .write_file(
            "Evernote/Existing/Existing.md",
            b"old body",
            FileTimes::default(),
        )
        .unwrap();
    let ctx = ImportContext::new();
    let opts = ImportOptions {
        duplicates: crate::options::DuplicateHandling::Skip,
        ..Default::default()
    };
    EvernoteEnexImporter
        .import(&ctx, &enex_from_text("Existing", text), &opts, &vault)
        .unwrap();
    assert_eq!(ctx.stats().skipped, 1);
    assert_eq!(
        vault.read_file("Evernote/Existing/Existing.md").unwrap(),
        b"old body",
        "the existing note is untouched"
    );

    // CreateCopy: a sibling is planned and links inside it aim there.
    let vault2 = MemoryVaultWriter::new();
    vault2
        .write_file(
            "Evernote/Existing/Existing.md",
            b"old body",
            FileTimes::default(),
        )
        .unwrap();
    let ctx2 = ImportContext::new();
    EvernoteEnexImporter
        .import(
            &ctx2,
            &enex_from_text("Existing", text),
            &ImportOptions::default(),
            &vault2,
        )
        .unwrap();
    // CreateCopy gives the whole notebook a sibling folder, so the new
    // note never mixes with the previous import.
    assert!(vault2.exists("Evernote/Existing 1/Existing.md"));
    let copied = read_note(&vault2, "Evernote/Existing 1/Existing.md");
    assert_eq!(body_of(&copied).trim(), "new body");
}

#[test]
fn skip_webclips_option_leaves_clipped_notes_out() {
    let (_, vault) = run(
        &fixture_enex("source-of-webclip"),
        &ImportOptions::default(),
    );
    assert_eq!(vault.file_count(), 1, "the note and its attachment");
    let mut opts = ImportOptions::default();
    opts.format_options.insert(
        "evernote".to_string(),
        serde_json::json!({"skipWebClips": true}),
    );
    let (ctx2, vault2) = run(&fixture_enex("source-of-webclip"), &opts);
    assert_eq!(ctx2.stats().notes, 0);
    assert_eq!(ctx2.stats().skipped, 1);
    assert_eq!(vault2.file_count(), 0, "no files land for a clipped note");
}

#[test]
fn cancellation_before_any_note_leaves_the_vault_untouched() {
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    ctx.cancel();
    EvernoteEnexImporter
        .import(
            &ctx,
            &fixture_enex("test-internotebook_links_A"),
            &ImportOptions::default(),
            &vault,
        )
        .unwrap();
    assert_eq!(vault.file_count(), 0, "cancelled before any note drafted");
    assert_eq!(ctx.stats().notes, 0);
}

#[test]
fn notebook_stacks_become_nested_folders() {
    let text = r#"<?xml version="1.0"?>
    <en-export>
      <note><title>In the stack</title><created>20240101T000000Z</created>
        <content><![CDATA[<en-note><div>body</div></en-note>]]></content></note>
    </en-export>"#;
    let source = SourceRoot::new(vec![SourceEntry::File(
        crate::model::SourceFile::from_bytes("Projects@@@Inbox.enex", text.as_bytes().to_vec()),
    )]);
    let (_, vault) = run(&source, &ImportOptions::default());
    assert!(vault.exists("Evernote/Projects/Inbox/In the stack.md"));
}

#[test]
fn non_enex_files_are_ignored() {
    let source = SourceRoot::new(vec![SourceEntry::File(
        crate::model::SourceFile::from_bytes("notes.txt", b"not an export".to_vec()),
    )]);
    let (ctx, vault) = run(&source, &ImportOptions::default());
    assert_eq!(vault.file_count(), 0);
    assert!(
        ctx.log()
            .iter()
            .any(|entry| entry.name.contains("pick at least one .enex file")),
        "{:?}",
        ctx.log()
    );
}

/// Whether any standalone informational message was logged (distinct
/// from the coded note/attachment success entries).
fn has_plain_message(ctx: &ImportContext) -> bool {
    ctx.log()
        .iter()
        .any(|entry| entry.outcome == crate::error::LogOutcome::Message && entry.code.is_none())
}

#[test]
fn the_one_pixel_fixture_references_match_its_digest() {
    // md5.test.ts's fixture-derived check: the recorded PNG payload
    // digests to the hash every image fixture references.
    let png = md5::decode_base64(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8//8/AwAFAAEKLrTnAAAAAElFTkSuQmCC",
    )
    .unwrap();
    assert_eq!(md5::md5_hex(&png), "5fae300a506d0728745732c6a6bc4e81");
}

#[test]
fn an_export_past_the_old_file_wide_xml_caps_imports_every_note() {
    // ~1.1M elements and ~1.2M parse events across the file: the XML
    // budgets used to count per file and rejected the export whole.
    let mut text = String::from("<?xml version=\"1.0\"?>\n<en-export>\n");
    for i in 0..50_000 {
        text.push_str(&format!(
            "<note><title>N{i}</title>{}<content><![CDATA[<en-note>b</en-note>]]></content></note>\n",
            "<x/>".repeat(20)
        ));
    }
    text.push_str("</en-export>\n");
    let (ctx, vault) = run(&enex_from_text("Big", &text), &default_opts());
    assert_eq!(ctx.stats().failed, 0, "{:?}", ctx.log().last());
    assert_eq!(ctx.stats().notes, 50_000);
    assert!(vault.exists("Evernote/Big/N49999.md"));
}

#[test]
fn notes_before_a_malformed_tail_are_converted_as_they_stream() {
    // Notes convert one at a time as the parser emits them (the reference
    // streams with sax), so a file truncated after a complete note still
    // yields that note, and the file is reported failed.
    let text = concat!(
        "<?xml version=\"1.0\"?><en-export>",
        "<note><title>Whole</title><content><![CDATA[<en-note>ok</en-note>]]></content></note>",
        "<note><title>Cut"
    );
    let (ctx, vault) = run(&enex_from_text("Tail", text), &default_opts());
    assert!(vault.exists("Evernote/Tail/Whole.md"), "{:?}", ctx.log());
    assert_eq!(ctx.stats().failed, 1);
}

/// A vault whose attachment writes fail (a full disk, a read-only
/// folder); everything else lands in the inner memory vault.
struct AttachmentsFail(MemoryVaultWriter);

impl VaultWriter for AttachmentsFail {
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
        if path.contains("/attachments/") {
            return Err(crate::error::ImportError::invalid_data("disk full"));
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
fn a_failed_attachment_write_is_reported_and_the_note_still_imports() {
    // The reference reports each attachment it could not write
    // (`utils/commit.ts`); it used to be dropped without a word.
    let text = r#"<?xml version="1.0"?>
    <en-export>
      <note><title>Pic</title>
        <content><![CDATA[<en-note><div>see</div></en-note>]]></content>
        <resource><data encoding="base64">aGVsbG8=</data><mime>text/plain</mime>
          <resource-attributes><file-name>a.txt</file-name></resource-attributes></resource>
      </note>
    </en-export>"#;
    let ctx = ImportContext::new();
    let vault = AttachmentsFail(MemoryVaultWriter::new());
    EvernoteEnexImporter
        .import(&ctx, &enex_from_text("Att", text), &default_opts(), &vault)
        .expect("import");
    assert_eq!(ctx.stats().failed, 1, "{:?}", ctx.log());
    assert!(
        ctx.log().iter().any(|entry| entry.name == "a.txt"
            && entry
                .reason
                .as_deref()
                .is_some_and(|r| r.contains("disk full"))),
        "{:?}",
        ctx.log()
    );
    assert!(vault.0.exists("Evernote/Att/Pic.md"));
}

// ---------------------------------------------------------------------------
// Destination planning: no note may land on another note of the same run, nor
// on one the user edited.
// ---------------------------------------------------------------------------

fn enex_note(title: &str, updated: &str, body: &str) -> String {
    format!(
        "<note><title>{title}</title><created>20240101T000000Z</created>\
         <updated>{updated}</updated>\
         <content><![CDATA[<en-note><div>{body}</div></en-note>]]></content></note>"
    )
}

fn case_twins() -> SourceRoot {
    enex_from_text(
        "nb",
        &format!(
            "<en-export>{}{}</en-export>",
            enex_note("Meeting Notes", "20240101T000000Z", "first"),
            enex_note("Meeting notes", "20240101T000000Z", "second")
        ),
    )
}

fn opts_with(duplicates: DuplicateHandling) -> ImportOptions {
    ImportOptions {
        duplicates,
        ..Default::default()
    }
}

/// Bodies of every note in the `nb` notebook, by path.
fn notes_in(vault: &dyn VaultWriter) -> Vec<(String, String)> {
    vault
        .list_dir("Evernote/nb")
        .into_iter()
        .filter(|name| name.ends_with(".md"))
        .map(|name| {
            let bytes = vault.read_file(&format!("Evernote/nb/{name}")).unwrap();
            let body = body_of(&String::from_utf8(bytes).unwrap());
            (name, body.trim().to_string())
        })
        .collect()
}

#[test]
fn titles_differing_only_in_case_get_their_own_files() {
    // macOS and Windows disks fold case, so both notes shared one file and
    // the second write replaced the first.
    for duplicates in [
        DuplicateHandling::CreateCopy,
        DuplicateHandling::Skip,
        DuplicateHandling::Update,
    ] {
        let root = std::env::temp_dir().join(format!(
            "jasper-enex-case-{}-{duplicates:?}",
            std::process::id()
        ));
        let vault = crate::vault::FsVaultWriter::new(&root);
        let ctx = ImportContext::new();
        EvernoteEnexImporter
            .import(&ctx, &case_twins(), &opts_with(duplicates), &vault)
            .unwrap();
        let notes = notes_in(&vault);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            notes,
            [
                ("Meeting Notes.md".to_string(), "first".to_string()),
                ("Meeting notes 1.md".to_string(), "second".to_string()),
            ],
            "{duplicates:?}"
        );
        assert_eq!(ctx.stats().skipped, 0, "{duplicates:?}");
    }
}

#[test]
fn skip_mode_keeps_same_titled_notes_and_stays_stable_on_reimport() {
    // The first note of a run is not "already in the vault" for the second.
    let source = enex_from_text(
        "nb",
        &format!(
            "<en-export>{}{}</en-export>",
            enex_note("Same", "20240101T000000Z", "first"),
            enex_note("Same", "20240101T000000Z", "second")
        ),
    );
    let vault = MemoryVaultWriter::new();
    let opts = opts_with(DuplicateHandling::Skip);
    EvernoteEnexImporter
        .import(&ImportContext::new(), &source, &opts, &vault)
        .unwrap();
    let expected = [
        ("Same 1.md".to_string(), "second".to_string()),
        ("Same.md".to_string(), "first".to_string()),
    ];
    assert_eq!(notes_in(&vault), expected);

    // Both are on disk now, so a second run adds no third copy.
    let ctx = ImportContext::new();
    EvernoteEnexImporter
        .import(&ctx, &source, &opts, &vault)
        .unwrap();
    assert_eq!(notes_in(&vault), expected);
    assert_eq!(ctx.stats().skipped, 2);
}

#[test]
fn update_mode_keeps_a_note_edited_since_the_last_import() {
    let vault = MemoryVaultWriter::new();
    let opts = opts_with(DuplicateHandling::Update);
    let import = |updated: &str, body: &str| {
        let ctx = ImportContext::new();
        let text = format!("<en-export>{}</en-export>", enex_note("N", updated, body));
        EvernoteEnexImporter
            .import(&ctx, &enex_from_text("nb", &text), &opts, &vault)
            .unwrap();
        ctx
    };
    import("20240101T000000Z", "v1");

    // Edited in the vault after the source's last change: kept.
    let edited = FileTimes {
        created_ms: None,
        modified_ms: crate::time::unix_ms_from_iso8601("2024-03-01T00:00:00Z"),
    };
    vault
        .write_file("Evernote/nb/N.md", b"my edit", edited)
        .unwrap();
    let ctx = import("20240201T000000Z", "v2");
    assert_eq!(vault.read_file("Evernote/nb/N.md").unwrap(), b"my edit");
    assert_eq!(ctx.stats().skipped, 1);

    // The source moved on past the edit: updated.
    import("20240401T000000Z", "v3");
    assert_eq!(notes_in(&vault), [("N.md".to_string(), "v3".to_string())]);
}

#[test]
fn a_second_import_reuses_every_same_named_attachment() {
    // Two different files called `image.png`: only the first was compared,
    // so each re-import wrote the second one again.
    let resource = |data: &str| {
        format!(
            r#"<resource><data encoding="base64">{data}</data><mime>image/png</mime>
            <resource-attributes><file-name>image.png</file-name></resource-attributes></resource>"#
        )
    };
    let note = enex_note("N", "20240101T000000Z", "body").replace(
        "</note>",
        &format!("{}{}</note>", resource("aGVsbG8="), resource("d29ybGQ=")),
    );
    let source = enex_from_text("nb", &format!("<en-export>{note}</en-export>"));
    let opts = opts_with(DuplicateHandling::Skip);
    let vault = MemoryVaultWriter::new();
    for _ in 0..3 {
        EvernoteEnexImporter
            .import(&ImportContext::new(), &source, &opts, &vault)
            .unwrap();
        let mut names = vault.list_dir("Evernote/nb/attachments");
        names.sort();
        assert_eq!(names, ["image 1.png", "image.png"]);
    }
}

#[test]
fn a_link_to_a_long_title_names_its_note_under_the_windows_limit() {
    let title = "word ".repeat(30);
    let title = title.trim();
    let text = format!(
        "<en-export><note><title>Home</title><content><![CDATA[<en-note><div><a href=\"evernote:///view/1/s1/a/b/\">{title}</a></div></en-note>]]></content></note><note><title>{title}</title><content><![CDATA[<en-note><div>x</div></en-note>]]></content></note></en-export>"
    );
    let (_, vault) = crate::util::with_windows_paths(|| {
        run(&enex_from_text("nb", &text), &ImportOptions::default())
    });
    let home = read_note(&vault, "Evernote/nb/Home.md");
    let link = home.split("[[").nth(1).unwrap().split("]]").next().unwrap();
    let target = link.split('|').next().unwrap();
    assert!(
        vault.exists(&format!("Evernote/nb/{target}.md")),
        "no note for {link}"
    );
}
