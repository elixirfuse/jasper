use super::*;
use crate::buffer::TextBuffer;
use crate::markdown::parse_document;

const FILES: &[&str] = &[
    "Home.md",
    "Projects/Home.md",
    "Projects/Plan.md",
    "Projects/My Note.md",
    "Projects/Deep/Spec.md",
    "attachments/diagram.png",
    "Café.md",
];

fn note(rel: &str, heading: Option<&str>) -> LinkTarget {
    LinkTarget::Note {
        rel: rel.to_string(),
        heading: heading.map(str::to_string),
    }
}

#[test]
fn wikilink_prefers_shortest_path_not_first_listed() {
    let files = ["Zeta/Deep/Plan.md", "Projects/Plan.md"];
    assert_eq!(
        resolve_wikilink("Plan", &files),
        note("Projects/Plan.md", None)
    );
    assert_eq!(resolve_wikilink("home", FILES), note("Home.md", None));
    assert_eq!(
        resolve_wikilink("Projects/Home", FILES),
        note("Projects/Home.md", None)
    );
}

#[test]
fn wikilink_matches_unicode_case_and_nfd_spelling() {
    // NFD "Cafe\u{301}" typed against an NFC filename, different case.
    assert_eq!(
        resolve_wikilink("CAFE\u{301}", FILES),
        note("Café.md", None)
    );
    assert_eq!(resolve_wikilink("CAFÉ", FILES), note("Café.md", None));
}

#[test]
fn wikilink_heading_alias_and_current_note_heading() {
    assert_eq!(
        resolve_wikilink("Plan#Goals|the goals", FILES),
        note("Projects/Plan.md", Some("Goals"))
    );
    assert_eq!(
        resolve_wikilink("#Intro", FILES),
        LinkTarget::CurrentHeading("Intro".to_string())
    );
    assert_eq!(
        resolve_wikilink("Missing", FILES),
        LinkTarget::NotFound("Missing".to_string())
    );
}

#[test]
fn embeds_of_non_markdown_resolve_to_attachment_without_md_suffix() {
    assert_eq!(
        resolve_wikilink("diagram.png", FILES),
        LinkTarget::Attachment("attachments/diagram.png".to_string())
    );
}

#[test]
fn relative_links_are_percent_decoded_and_folder_relative() {
    assert_eq!(
        resolve_relative_link("My%20Note.md", "Projects/Plan.md", FILES),
        note("Projects/My Note.md", None)
    );
    // Folder-relative wins over the root note of the same name.
    assert_eq!(
        resolve_relative_link("Home.md", "Projects/Plan.md", FILES),
        note("Projects/Home.md", None)
    );
    assert_eq!(
        resolve_relative_link("../Home.md#Top", "Projects/Plan.md", FILES),
        note("Home.md", Some("Top"))
    );
    assert_eq!(
        resolve_relative_link("Deep/Spec", "Projects/Plan.md", FILES),
        note("Projects/Deep/Spec.md", None)
    );
    // Falls back to vault-wide resolution when the folder join misses.
    assert_eq!(
        resolve_relative_link("Spec.md", "Home.md", FILES),
        note("Projects/Deep/Spec.md", None)
    );
    assert_eq!(
        resolve_relative_link("#Section%20Two", "Home.md", FILES),
        LinkTarget::CurrentHeading("Section Two".to_string())
    );
    // Escaping the vault root cannot match via the folder join.
    assert_eq!(
        resolve_relative_link("../../x.md", "Projects/Plan.md", FILES),
        LinkTarget::NotFound("../../x.md".to_string())
    );
}

#[test]
fn an_encoded_hash_belongs_to_the_file_name() {
    // `C.md` is what cutting the decoded name at `#` would open.
    let files = ["C.md", "Notes/C# tips.md", "Notes/Plan.md", "Deep/Er/F#.md"];
    assert_eq!(
        resolve_relative_link("C%23%20tips.md", "Notes/Plan.md", &files),
        note("Notes/C# tips.md", None)
    );
    assert_eq!(
        resolve_relative_link("C%23%20tips.md#H%231", "Notes/Plan.md", &files),
        note("Notes/C# tips.md", Some("H#1"))
    );
    // The vault-wide fallback, by name and by partial path.
    for url in ["C%23%20tips.md", "C%23%20tips"] {
        assert_eq!(
            resolve_relative_link(url, "C.md", &files),
            note("Notes/C# tips.md", None)
        );
    }
    assert_eq!(
        resolve_relative_link("Er/F%23", "Notes/Plan.md", &files),
        note("Deep/Er/F#.md", None)
    );
    assert_eq!(
        resolve_relative_link("C%23%20gone.md", "Notes/Plan.md", &files),
        LinkTarget::NotFound("C# gone.md".to_string())
    );
}

#[test]
fn percent_decode_keeps_invalid_escapes() {
    assert_eq!(percent_decode("a%20b"), "a b");
    assert_eq!(percent_decode("%E2%82%AC"), "€");
    assert_eq!(percent_decode("100%"), "100%");
    assert_eq!(percent_decode("%zz"), "%zz");
    assert_eq!(percent_decode("%FF"), "%FF");
}

#[test]
fn find_heading_block_matches_plain_text_of_styled_heading() {
    let buf = TextBuffer::from_str_checked("# Intro\ntext\n## The **Big** Plan\nmore").unwrap();
    let ir = parse_document(&buf);
    assert_eq!(find_heading_block(&ir, "intro"), Some(0));
    assert_eq!(find_heading_block(&ir, "the big plan"), Some(2));
    assert_eq!(find_heading_block(&ir, "nope"), None);
}
