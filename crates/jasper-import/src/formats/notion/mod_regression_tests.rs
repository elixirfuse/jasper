//! Regressions of whole export imports: which file a link names, and what
//! a second import of the same export does.

use super::*;
use crate::time::FileTimes;
use crate::vault::MemoryVaultWriter;

const HOME: &str = "10000000000000000000000000000001";
const MEETING: &str = "10000000000000000000000000000002";
const EXTRA: &str = "10000000000000000000000000000003";

fn page(title: &str, id: &str, body: &str) -> Vec<u8> {
    format!(
        "<html><head><title>{title}</title></head><body><article id=\"{id}\"><div class=\"page-body\">{body}</div></article></body></html>"
    )
    .into_bytes()
}

fn import(
    vault: &MemoryVaultWriter,
    entries: Vec<(String, Vec<u8>)>,
    duplicates: DuplicateHandling,
) {
    let root = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
        "Export.zip",
        crate::zipio::write_zip(&entries).unwrap(),
    ))]);
    let opts = ImportOptions {
        duplicates,
        ..Default::default()
    };
    let ctx = ImportContext::new();
    NotionImporter.import(&ctx, &root, &opts, vault).unwrap();
    assert_eq!(ctx.stats().failed, 0, "{:?}", ctx.log());
}

fn text(vault: &MemoryVaultWriter, path: &str) -> String {
    let bytes = vault
        .read_file(path)
        .unwrap_or_else(|_| panic!("{path} missing from {:?}", paths(vault)));
    String::from_utf8(bytes).unwrap()
}

fn paths(vault: &MemoryVaultWriter) -> Vec<String> {
    vault.snapshot().into_iter().map(|(path, _)| path).collect()
}

#[test]
fn a_link_names_the_file_of_its_own_page() {
    let image = |href: &str| format!("<p><a href=\"{href}\">image</a></p>");
    let vault = MemoryVaultWriter::new();
    import(
        &vault,
        vec![
            (
                format!("One {HOME}.html"),
                page("One", HOME, &image(&format!("One%20{HOME}/image.png"))),
            ),
            (format!("One {HOME}/image.png"), b"one".to_vec()),
            (
                format!("Two {MEETING}.html"),
                page(
                    "Two",
                    MEETING,
                    // A name inside another name, an empty link and a page
                    // elsewhere are no attachments.
                    &format!(
                        "{}{}<p><a href=\"\">empty</a> <a href=\"age.png\">age</a></p>",
                        image(&format!("Two%20{MEETING}/image.png")),
                        image("image.png"),
                    ),
                ),
            ),
            (format!("Two {MEETING}/image.png"), b"two".to_vec()),
        ],
        DuplicateHandling::CreateCopy,
    );
    assert!(text(&vault, "Notion/One/One.md").contains("![[image.png]]"));
    let two = text(&vault, "Notion/Two/Two.md");
    assert_eq!(two.matches("![[image 1.png]]").count(), 2, "{two}");
    assert_eq!(two.matches("![[").count(), 2, "{two}");
    assert_eq!(
        vault.read_file("Notion/Attachments/image 1.png").unwrap(),
        b"two"
    );
}

fn export(home: &str) -> Vec<(String, Vec<u8>)> {
    let body = format!(
        "<p>{home} <a href=\"Home%20{HOME}/Meeting%20Notes%20{MEETING}.html\">m</a> <a href=\"Home%20{HOME}/image.png\">i</a></p>"
    );
    vec![
        (format!("Home {HOME}.html"), page("Home", HOME, &body)),
        (
            format!("Home {HOME}/Meeting Notes {MEETING}.html"),
            page("Meeting Notes", MEETING, "<p>text</p>"),
        ),
        (format!("Home {HOME}/image.png"), b"pixels".to_vec()),
    ]
}

#[test]
fn a_second_import_updates_in_place_and_its_links_resolve() {
    let vault = MemoryVaultWriter::new();
    import(&vault, export("first"), DuplicateHandling::Update);
    let first = paths(&vault);
    import(&vault, export("second"), DuplicateHandling::Update);
    assert_eq!(paths(&vault), first);
    let home = text(&vault, "Notion/Home/Home.md");
    assert!(
        home.contains("second [[Meeting Notes]] ![[image.png]]"),
        "{home}"
    );
}

#[test]
fn skipping_earlier_imports_copies_nothing_and_links_new_pages_to_them() {
    let vault = MemoryVaultWriter::new();
    import(&vault, export("first"), DuplicateHandling::Skip);
    let first = vault.snapshot();
    import(&vault, export("second"), DuplicateHandling::Skip);
    assert_eq!(vault.snapshot(), first);

    let mut entries = export("third");
    let link = format!("<p><a href=\"Home%20{HOME}/Meeting%20Notes%20{MEETING}.html\">m</a></p>");
    entries.push((format!("Extra {EXTRA}.html"), page("Extra", EXTRA, &link)));
    import(&vault, entries, DuplicateHandling::Skip);
    assert!(text(&vault, "Notion/Extra.md").contains("[[Meeting Notes]]"));
    assert_eq!(vault.file_count(), first.len() + 1);
}

#[test]
fn links_follow_an_imported_note_the_user_moved() {
    let vault = MemoryVaultWriter::new();
    import(&vault, export("first"), DuplicateHandling::Update);
    let old = "Notion/Home/Meeting Notes.md";
    let moved = vault.read_file(old).unwrap();
    vault.remove_file(old).unwrap();
    vault
        .write_file("Archive/Minutes.md", &moved, FileTimes::default())
        .unwrap();
    import(&vault, export("second"), DuplicateHandling::Update);
    let home = text(&vault, "Notion/Home/Home.md");
    assert!(home.contains("[[Minutes]]"), "{home}");
    assert!(!vault.exists(old));

    // Another note of that name makes the bare link ambiguous.
    vault
        .write_file("Minutes.md", b"mine", FileTimes::default())
        .unwrap();
    import(&vault, export("third"), DuplicateHandling::Update);
    let home = text(&vault, "Notion/Home/Home.md");
    assert!(home.contains("[[Archive/Minutes|Minutes]]"), "{home}");
}

#[test]
fn an_update_leaves_a_file_of_the_users_that_holds_the_name() {
    let vault = MemoryVaultWriter::new();
    let mine = "Notion/Home/Meeting Notes.md";
    for (path, bytes) in [(mine, "mine"), ("Notion/Attachments/image.png", "mine")] {
        vault
            .write_file(path, bytes.as_bytes(), FileTimes::default())
            .unwrap();
    }
    for round in ["first", "second"] {
        import(&vault, export(round), DuplicateHandling::Update);
        assert_eq!(text(&vault, mine), "mine");
        assert_eq!(text(&vault, "Notion/Attachments/image.png"), "mine");
        let home = text(&vault, "Notion/Home/Home.md");
        assert!(home.contains(round), "{home}");
        assert!(
            home.contains("[[Meeting Notes 1]] ![[image 1.png]]"),
            "{home}"
        );
        assert_eq!(vault.file_count(), 5, "{:?}", paths(&vault));
    }
}

#[test]
fn a_shortened_title_is_the_name_of_its_note() {
    let title = "word ".repeat(60);
    let link = format!("<p><a href=\"Long%20{MEETING}.html\">long</a></p>");
    let vault = MemoryVaultWriter::new();
    import(
        &vault,
        vec![
            (format!("Home {HOME}.html"), page("Home", HOME, &link)),
            (
                format!("Long {MEETING}.html"),
                page(title.trim(), MEETING, "<p>x</p>"),
            ),
        ],
        DuplicateHandling::CreateCopy,
    );
    let home = text(&vault, "Notion/Home.md");
    let target = home.split("[[").nth(1).unwrap().split("]]").next().unwrap();
    assert!(
        vault.exists(&format!("Notion/{target}.md")),
        "{target:?} {:?}",
        paths(&vault)
    );
}
