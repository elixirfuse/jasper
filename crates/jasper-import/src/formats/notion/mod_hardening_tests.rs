//! Hostile-archive regressions for the Notion export importer.

use super::*;
use crate::vault::MemoryVaultWriter;

const PAGE_ID: &str = "1590080aa5a3802488c2e857dea7aa7d";

fn page_html(title: &str, id: &str) -> String {
    format!(
        "<html><head><meta charset=\"utf-8\"><title>{title}</title></head><body><article id=\"{id}\" class=\"page sans\"><header><h1 class=\"page-title\">{title}</h1></header><div class=\"page-body\"><p>Deep</p></div></article></body></html>"
    )
}

/// `levels` zips nested inside each other, each holding the next at its
/// root, with one page in the innermost.
fn nested_zip(levels: usize) -> Vec<u8> {
    let mut bytes = crate::zipio::write_zip(&[(
        format!("Bottom {PAGE_ID}.html"),
        page_html("Bottom", PAGE_ID).into_bytes(),
    )])
    .unwrap();
    for level in 0..levels {
        bytes = crate::zipio::write_zip(&[(format!("level-{level}.zip"), bytes)]).unwrap();
    }
    bytes
}

fn import(bytes: Vec<u8>) -> (ImportContext, MemoryVaultWriter) {
    let root = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
        "Export.zip",
        bytes,
    ))]);
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    NotionImporter
        .import(&ctx, &root, &ImportOptions::default(), &vault)
        .expect("import runs");
    (ctx, vault)
}

#[test]
fn nested_zips_within_the_depth_cap_still_expand() {
    // Notion's own shape: the download wraps `Export-...-Part-1.zip`.
    let (_, vault) = import(nested_zip(1));
    assert!(
        vault
            .snapshot()
            .iter()
            .any(|(p, _)| p.ends_with("Bottom.md")),
        "{:?}",
        vault
            .snapshot()
            .iter()
            .map(|(p, _)| p.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn zips_nested_past_the_cap_are_reported_not_expanded() {
    // Every level used to recurse unconditionally: a self-containing zip
    // (zip quine) recursed until the stack overflowed, and each level's
    // bytes stayed in memory.
    let (ctx, vault) = import(nested_zip(MAX_NESTED_ZIP_DEPTH + 3));
    assert!(
        !vault
            .snapshot()
            .iter()
            .any(|(p, _)| p.ends_with("Bottom.md")),
        "page past the nesting cap was imported"
    );
    assert!(
        ctx.log()
            .iter()
            .any(|e| e.reason.as_deref().is_some_and(|r| r.contains("nested"))),
        "{:?}",
        ctx.log()
    );
}

#[test]
fn a_renamed_page_updates_its_earlier_note() {
    let export = |title: &str| {
        let html = page_html(title, PAGE_ID);
        crate::zipio::write_zip(&[(format!("{title} {PAGE_ID}.html"), html.into_bytes())]).unwrap()
    };
    let run = |title: &str, vault: &MemoryVaultWriter| {
        let root = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "Export.zip",
            export(title),
        ))]);
        let opts = ImportOptions {
            duplicates: crate::options::DuplicateHandling::Update,
            ..Default::default()
        };
        NotionImporter
            .import(&ImportContext::new(), &root, &opts, vault)
            .expect("import runs");
    };
    let notes = |vault: &MemoryVaultWriter| -> Vec<String> {
        vault
            .snapshot()
            .into_iter()
            .map(|(p, _)| p)
            .filter(|p| p.ends_with(".md"))
            .collect()
    };
    let vault = MemoryVaultWriter::new();
    run("Old", &vault);
    let first = notes(&vault);
    assert_eq!(first.len(), 1, "{first:?}");
    let body = String::from_utf8(vault.read_file(&first[0]).unwrap()).unwrap();
    assert!(body.contains("notion-id:"), "{body}");

    run("New", &vault);
    assert_eq!(notes(&vault), first);
}
