//! Tests for link repair across notes whose names are not unique, links in
//! tables and code, and percent-encoded targets.

use super::*;
use crate::vault::MemoryVaultWriter;

fn note(path: &str, content: &str) -> SourceEntry {
    SourceEntry::File(SourceFile::from_bytes(path, content.as_bytes().to_vec()))
}

fn folder(name: &str, path: &str, children: Vec<SourceEntry>) -> SourceEntry {
    SourceEntry::Folder(SourceFolder::new(name, path, children))
}

fn zip(files: &[(&str, &str)]) -> SourceEntry {
    let files: Vec<(String, Vec<u8>)> = files
        .iter()
        .map(|(path, text)| (path.to_string(), text.as_bytes().to_vec()))
        .collect();
    let bytes = crate::zipio::write_zip(&files).expect("zip");
    SourceEntry::File(SourceFile::from_bytes("Export.zip", bytes))
}

fn import(vault: &MemoryVaultWriter, entries: Vec<SourceEntry>, opts: &ImportOptions) {
    MarkdownFolderImporter
        .import(
            &ImportContext::new(),
            &SourceRoot::new(entries),
            opts,
            vault,
        )
        .expect("import should not fail fatally");
}

fn keep_formatting() -> ImportOptions {
    let mut opts = ImportOptions::default();
    opts.format_options.insert(
        "markdown".to_string(),
        serde_json::json!({ "standardizeFormatting": false }),
    );
    opts
}

fn text(vault: &MemoryVaultWriter, path: &str) -> String {
    String::from_utf8(vault.read_file(path).expect(path)).unwrap()
}

/// The note the app opens for a wikilink, by the rules of jasper-core's
/// `resolve_target`: exact path, path without `.md`, then the stem closest
/// to the vault root.
fn opens(vault: &MemoryVaultWriter, wikilink: &str) -> Option<String> {
    let inner = wikilink.strip_prefix("[[")?.strip_suffix("]]")?;
    let target = inner.split(['|', '#']).next()?.to_lowercase();
    let paths: Vec<String> = vault.snapshot().into_iter().map(|(path, _)| path).collect();
    let exact = [target.clone(), format!("{target}.md")];
    if let Some(hit) = paths
        .iter()
        .find(|p| target.contains('/') && exact.contains(&p.to_lowercase()))
    {
        return Some(hit.clone());
    }
    paths
        .into_iter()
        .filter(|p| {
            let base = crate::vault::base_name(p).to_lowercase();
            base.rsplit_once('.')
                .is_some_and(|(stem, _)| stem == target)
        })
        .min_by_key(|p| (p.matches('/').count(), p.clone()))
}

fn opened_by_each_link(vault: &MemoryVaultWriter, path: &str) -> Vec<Option<String>> {
    text(vault, path)
        .lines()
        .map(|line| opens(vault, line))
        .collect()
}

#[test]
fn a_link_prefers_the_note_beside_it_over_one_at_the_root() {
    let vault = MemoryVaultWriter::new();
    let source = zip(&[
        ("README.md", "root"),
        ("sub/README.md", "sub"),
        (
            "sub/Note.md",
            "[r](README.md)\n[[README]]\n[up](../README.md)",
        ),
    ]);
    import(&vault, vec![source], &ImportOptions::default());

    assert_eq!(
        opened_by_each_link(&vault, "Markdown/sub/Note.md"),
        [
            Some("Markdown/sub/README.md".to_string()),
            Some("Markdown/sub/README.md".to_string()),
            Some("Markdown/README.md".to_string()),
        ]
    );
}

#[test]
fn links_to_notes_sharing_a_name_open_the_right_one() {
    let vault = MemoryVaultWriter::new();
    let source = folder(
        "Notes",
        "Notes",
        vec![
            note("Notes/README.md", "root"),
            folder(
                "sub",
                "Notes/sub",
                vec![
                    note("Notes/sub/readme.md", "sub"),
                    note("Notes/sub/Note.md", "[r](readme.md)\n[up](../README.md)"),
                ],
            ),
        ],
    );
    import(&vault, vec![source], &ImportOptions::default());

    assert_eq!(
        text(&vault, "Markdown/Notes/sub/Note.md"),
        "[[Markdown/Notes/sub/readme|r]]\n[[Markdown/Notes/README|up]]"
    );
    assert_eq!(
        opened_by_each_link(&vault, "Markdown/Notes/sub/Note.md"),
        [
            Some("Markdown/Notes/sub/readme.md".to_string()),
            Some("Markdown/Notes/README.md".to_string()),
        ]
    );
}

#[test]
fn a_name_an_older_vault_note_has_is_linked_by_its_path() {
    let vault = MemoryVaultWriter::new();
    vault
        .write_file("todo.md", b"mine", FileTimes::default())
        .unwrap();
    let entries = vec![note("Todo.md", "theirs"), note("A.md", "[t](Todo.md)")];
    import(&vault, entries, &ImportOptions::default());

    assert_eq!(text(&vault, "Markdown/A.md"), "[[Markdown/Todo|t]]");
}

#[test]
fn a_table_cell_link_with_an_alias_has_no_pipe() {
    let vault = MemoryVaultWriter::new();
    let source = zip(&[
        ("Day.markdown", "day"),
        ("A day.md", "a day"),
        (
            "n/A.md",
            "| h |\n| --- |\n| [d](../Day.markdown) |\n| [s](<../A day.md>) [[Day]] |\n\n\
             x | y\n--|--\n[d](../Day.markdown) | 1\n\n[d](../Day.markdown)\n",
        ),
    ]);
    import(&vault, vec![source], &ImportOptions::default());

    assert_eq!(
        text(&vault, "Markdown/n/A.md"),
        "| h |\n| --- |\n| [d](Markdown/Day.md) |\n| [s](<Markdown/A day.md>) [[Day]] |\n\n\
         x | y\n--|--\n[d](Markdown/Day.md) | 1\n\n[[Day|d]]\n"
    );
}

#[test]
fn a_percent_encoded_link_to_a_renamed_note_is_repaired() {
    let entries = || {
        vec![folder(
            "sub",
            "sub",
            vec![
                note("sub/My Note.markdown", "mine"),
                note("sub/50%25.markdown", "a literal escape in the name"),
                note("sub/Kept Name.md", "kept"),
                note(
                    "sub/A.md",
                    "[m](My%20Note.markdown) [l](50%25.markdown) [k](Kept%20Name.md)",
                ),
            ],
        )]
    };
    let vault = MemoryVaultWriter::new();
    import(&vault, entries(), &ImportOptions::default());
    assert_eq!(
        text(&vault, "Markdown/sub/A.md"),
        "[[My Note|m]] [[50%25|l]] [[Kept Name|k]]"
    );

    // Source syntax kept: a link to a note that did not move is no
    // business of the repair.
    let vault = MemoryVaultWriter::new();
    import(&vault, entries(), &keep_formatting());
    assert_eq!(
        text(&vault, "Markdown/sub/A.md"),
        "[m](<My Note.md>) [l](50%2525.md) [k](Kept%20Name.md)"
    );
}

#[test]
fn links_in_inline_code_stay_as_written() {
    let vault = MemoryVaultWriter::new();
    let entries = vec![
        note("Day.md", "day"),
        note(
            "A.md",
            "write `[d](Day.md)` or ``a ` [d](Day.md)`` for [d](Day.md)\n\n\
             one ` stray [d](Day.md)\n\nand ` another, \\`[d](Day.md)\\` too\n",
        ),
    ];
    import(&vault, entries, &ImportOptions::default());
    assert_eq!(
        text(&vault, "Markdown/A.md"),
        "write `[d](Day.md)` or ``a ` [d](Day.md)`` for [[Day|d]]\n\n\
         one ` stray [[Day|d]]\n\nand ` another, \\`[[Day|d]]\\` too\n"
    );
}

#[test]
fn a_copied_folder_with_a_dot_in_its_name_is_numbered_at_the_end() {
    let vault = MemoryVaultWriter::new();
    let source = || {
        vec![folder(
            "Proj v1.2",
            "Proj v1.2",
            vec![note("Proj v1.2/A.md", "a")],
        )]
    };
    import(&vault, source(), &ImportOptions::default());
    import(&vault, source(), &ImportOptions::default());
    assert!(vault.exists("Markdown/Proj v1.2/A.md"));
    assert!(
        vault.exists("Markdown/Proj v1.2 1/A.md"),
        "{:?}",
        vault.snapshot()
    );
}

#[test]
fn a_moved_attachment_keeps_its_extension_in_the_link() {
    let vault = MemoryVaultWriter::new();
    vault
        .write_file("b.png", b"mine", FileTimes::default())
        .unwrap();
    let entries = vec![
        note("a?.png", "png"),
        note("b?.png", "png"),
        note("c?.png", "png"),
        note("a.md", "a"),
        note("A?.md", "![x](a?.png) ![x](b?.png) ![x](c?.png)"),
    ];
    import(&vault, entries, &ImportOptions::default());
    // `[[a]]` would be the note.
    assert_eq!(
        text(&vault, "Markdown/A 1.md"),
        "![[a.png|x]] ![[Markdown/b.png|x]] ![[c.png|x]]"
    );
}

#[test]
fn a_note_named_like_a_file_is_linked_by_its_path() {
    let vault = MemoryVaultWriter::new();
    vault
        .write_file("map.png", b"mine", FileTimes::default())
        .unwrap();
    let entries = vec![
        note("pic.png", "png"),
        note("pic.png.md", "about the picture"),
        note("map.png.md", "about the map"),
        note("N.md", "[about](pic.png.md)\n[map](map.png.md)"),
    ];
    import(&vault, entries, &ImportOptions::default());
    // Without `.md` the first would be the picture's own path.
    assert_eq!(
        text(&vault, "Markdown/N.md"),
        "[[Markdown/pic.png.md|about]]\n[[Markdown/map.png|map]]"
    );
    assert_eq!(
        opened_by_each_link(&vault, "Markdown/N.md"),
        [
            Some("Markdown/pic.png.md".to_string()),
            Some("Markdown/map.png.md".to_string()),
        ]
    );
}

#[test]
fn a_percent_encoded_heading_is_decoded_in_a_wikilink() {
    let vault = MemoryVaultWriter::new();
    let entries = vec![
        note("My Note.md", "## One two"),
        note(
            "A.md",
            "[m](My%20Note.md#One%20two) [p](My%20Note.md#a%7Cb)\n\n| [m](My%20Note.md#One%20two) |",
        ),
    ];
    import(&vault, entries, &ImportOptions::default());
    assert_eq!(
        text(&vault, "Markdown/A.md"),
        "[[My Note#One two|m]] [[My Note#a%7Cb|p]]\n\n| [m](<Markdown/My Note.md#One%20two>) |"
    );
}

#[test]
fn an_escaped_alias_pipe_in_a_table_leaves_no_backslash() {
    let vault = MemoryVaultWriter::new();
    let entries = vec![
        note("Day.md", "# H"),
        note("A.md", "| [[Day\\|d]] | [[Day#H\\|h]] |"),
    ];
    import(&vault, entries, &ImportOptions::default());
    assert_eq!(
        text(&vault, "Markdown/A.md"),
        "| [d](Markdown/Day.md) | [h](Markdown/Day.md#H) |"
    );
}
