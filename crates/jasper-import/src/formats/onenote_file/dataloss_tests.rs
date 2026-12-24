//! Data-loss regressions for the OneNote `.one` importer's attachment
//! writes.

use super::semantic::content::{Element, Image, Page, Paragraph, Section, TextRun};
use super::*;
use crate::vault::MemoryVaultWriter;

fn page_with_image(title: &str, bytes: &[u8]) -> Page {
    Page {
        id: title.to_string(),
        title: title.to_string(),
        level: 0,
        created_utc: None,
        last_modified_utc: None,
        is_conflict_page: false,
        is_deleted: false,
        outlines: Vec::new(),
        direct_content: vec![Element::Image(Image {
            file_name: None,
            extension: Some("png".to_string()),
            data: Some(bytes.to_vec()),
        })],
    }
}

/// The vault path a note's single `![](attachments/...)` embed points at.
fn embedded(vault: &MemoryVaultWriter, note: &str) -> String {
    let body = String::from_utf8(vault.read_file(note).unwrap()).unwrap();
    let start = body.find("](attachments/").expect(&body) + 2;
    let end = start + body[start..].find(')').unwrap();
    format!("Sec/{}", body[start..end].replace("%20", " "))
}

#[test]
fn same_named_attachments_never_overwrite_each_other_or_the_vault() {
    // Pages share one `attachments` folder, but each page started a fresh
    // set of taken names and wrote straight to the vault: two pages titled
    // alike replaced each other's images, and any file already in the vault
    // under that name was overwritten.
    let ctx = ImportContext::new();
    let opts = ImportOptions::default();
    let base = ImporterBase::new(FormatId::OneNoteFile, &opts);
    let vault = MemoryVaultWriter::new();
    vault
        .write_file("Sec/attachments/P image 9.png", b"x", FileTimes::default())
        .unwrap();
    vault
        .write_file("Sec/attachments/Q image.png", b"mine", FileTimes::default())
        .unwrap();
    let reader_options = ReaderOptions::default();
    let limits = CabinetLimits::default();
    let run = OneNoteRun {
        ctx: &ctx,
        base: &base,
        vault: &vault,
        duplicates: opts.duplicates,
        reader_options: &reader_options,
        limits: &limits,
        picked: &[],
        out_folder: "",
        all_names: OnceCell::new(),
    };

    run.import_page(&page_with_image("P", b"first"), "Sec", &HashMap::new())
        .unwrap();
    run.import_page(&page_with_image("P", b"second"), "Sec", &HashMap::new())
        .unwrap();
    run.import_page(&page_with_image("Q", b"third"), "Sec", &HashMap::new())
        .unwrap();

    assert_eq!(
        vault.read_file(&embedded(&vault, "Sec/P.md")).unwrap(),
        b"first"
    );
    assert_eq!(
        vault.read_file(&embedded(&vault, "Sec/P 1.md")).unwrap(),
        b"second"
    );
    assert_eq!(
        vault.read_file(&embedded(&vault, "Sec/Q.md")).unwrap(),
        b"third"
    );
    assert_eq!(
        vault.read_file("Sec/attachments/Q image.png").unwrap(),
        b"mine"
    );
}

#[test]
fn a_renamed_page_updates_its_earlier_note() {
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    let reader_options = ReaderOptions::default();
    let limits = CabinetLimits::default();
    let import = |title: &str, duplicates: DuplicateHandling| {
        let opts = ImportOptions {
            duplicates,
            ..Default::default()
        };
        // A fresh base per run, configured as the importer configures it.
        let base = ImporterBase::new(FormatId::OneNoteFile, &opts)
            .with_source_ids(crate::formats::onenote::ONENOTE_ID_PROPERTY, true);
        let run = OneNoteRun {
            ctx: &ctx,
            base: &base,
            vault: &vault,
            duplicates,
            reader_options: &reader_options,
            limits: &limits,
            picked: &[],
            out_folder: "",
            all_names: OnceCell::new(),
        };
        let mut page = page_with_image(title, b"img");
        page.id = "page-1".to_string();
        run.import_page(&page, "Sec", &HashMap::new()).unwrap();
    };
    import("Old", DuplicateHandling::Update);
    let old = String::from_utf8(vault.read_file("Sec/Old.md").unwrap()).unwrap();
    assert!(old.starts_with("---\nonenote-id: page-1\n"), "{old}");

    import("New", DuplicateHandling::Update);
    assert!(!vault.exists("Sec/New.md"));
    assert!(vault.exists("Sec/Old.md"));

    import("Newer", DuplicateHandling::Skip);
    assert!(!vault.exists("Sec/Newer.md"));
}

#[test]
fn a_skipped_parent_page_still_takes_new_subpages() {
    // The skip path named the subpage folder `Parent.md`, which on disk is
    // the parent note itself: creating the folder failed and the rest of the
    // section was dropped. Needs a disk vault; the in-memory one lets a path
    // be a file and a folder at once.
    let root = std::env::temp_dir().join(format!("jasper-onenote-skip-{}", std::process::id()));
    let vault = crate::vault::FsVaultWriter::new(&root);
    let reader_options = ReaderOptions::default();
    let limits = CabinetLimits::default();
    let import = |pages: Vec<Page>| {
        let ctx = ImportContext::new();
        let opts = ImportOptions {
            duplicates: DuplicateHandling::Skip,
            ..Default::default()
        };
        let base = ImporterBase::new(FormatId::OneNoteFile, &opts)
            .with_source_ids(crate::formats::onenote::ONENOTE_ID_PROPERTY, true);
        let run = OneNoteRun {
            ctx: &ctx,
            base: &base,
            vault: &vault,
            duplicates: opts.duplicates,
            reader_options: &reader_options,
            limits: &limits,
            picked: &[],
            out_folder: "",
            all_names: OnceCell::new(),
        };
        let section = Section {
            name: "Sec".to_string(),
            pages,
            ..Default::default()
        };
        run.import_section(&section, "Sec", "", &[]).is_ok()
    };
    let page = |title: &str, level: u32| Page {
        level,
        ..page_with_image(title, b"img")
    };

    let first = import(vec![page("Parent", 0)]);
    let second = import(vec![page("Parent", 0), page("Child", 1), page("Last", 0)]);
    let child = vault.exists("Sec/Parent/Child.md");
    let last = vault.exists("Sec/Last.md");
    let _ = std::fs::remove_dir_all(&root);
    assert!(first);
    assert!(second, "the section import aborted");
    assert!(child);
    assert!(last);
}

#[test]
fn a_backup_folder_pick_reads_only_the_selected_version() {
    use crate::model::{SourceEntry, SourceFile, SourceFolder};
    fn dir(name: &str, path: &str, children: Vec<SourceEntry>) -> SourceEntry {
        SourceEntry::Folder(SourceFolder::new(name, path, children))
    }
    fn section(path: &str) -> SourceEntry {
        // Not a real section: each picked file fails to parse and is
        // reported once, which is what this test counts.
        SourceEntry::File(SourceFile::from_bytes(path, b"not onenote".to_vec()))
    }
    let root = dir(
        "OneNote",
        "OneNote",
        vec![
            dir(
                "15.0",
                "OneNote/15.0",
                vec![dir(
                    "Backup",
                    "OneNote/15.0/Backup",
                    vec![section("OneNote/15.0/Backup/Work.one")],
                )],
            ),
            dir(
                "16.0",
                "OneNote/16.0",
                vec![dir(
                    "Backup",
                    "OneNote/16.0/Backup",
                    vec![section("OneNote/16.0/Backup/Work.one")],
                )],
            ),
        ],
    );
    let ctx = ImportContext::new();
    OneNoteFileImporter
        .import(
            &ctx,
            &SourceRoot::new(vec![root]),
            &ImportOptions::default(),
            &MemoryVaultWriter::new(),
        )
        .expect("per-file failures are not fatal");
    let reported: Vec<String> = ctx
        .log()
        .iter()
        .filter(|e| e.outcome == crate::error::LogOutcome::Failed)
        .map(|e| e.name.clone())
        .collect();
    // One section, not one per backup version.
    assert_eq!(reported.len(), 1, "{reported:?}");
}

fn long(word: &str) -> String {
    format!("{word} ").repeat(30).trim().to_string()
}

fn page_with_links(title: &str, level: u32, links: &[&str]) -> Page {
    let link = |to: &&str| {
        Element::Paragraph(Paragraph {
            runs: vec![TextRun {
                text: "link".to_string(),
                hyperlink_url: Some(format!("onenote:#{to}&section-id=1")),
                ..Default::default()
            }],
            children: Vec::new(),
            list: None,
            style_id: None,
            tags: None,
        })
    };
    Page {
        level,
        direct_content: links.iter().map(link).collect(),
        ..page_with_image(title, b"")
    }
}

/// The notes the links of `note` name.
fn link_targets(vault: &MemoryVaultWriter, note: &str) -> Vec<String> {
    let body = String::from_utf8(vault.read_file(note).unwrap()).unwrap();
    body.split("](")
        .skip(1)
        .map(|rest| rest.split(')').next().unwrap().replace("%20", " "))
        .collect()
}

#[test]
fn links_to_long_titles_name_their_notes_under_the_windows_limit() {
    // One in the section folder, one in the folder of the page above it,
    // where less of the path is left.
    let (top, sub) = (long("abcd"), long("wxyz"));
    let section = Section {
        name: "Sec".to_string(),
        pages: vec![
            page_with_links("Home", 0, &[&top, &sub]),
            page_with_links(&top, 0, &[]),
            page_with_links("Projects", 0, &[]),
            page_with_links(&sub, 1, &[]),
        ],
        ..Default::default()
    };
    let ctx = ImportContext::new();
    let opts = ImportOptions::default();
    let base = ImporterBase::new(FormatId::OneNoteFile, &opts);
    let vault = MemoryVaultWriter::new();
    let reader_options = ReaderOptions::default();
    let limits = CabinetLimits::default();
    let run = OneNoteRun {
        ctx: &ctx,
        base: &base,
        vault: &vault,
        duplicates: opts.duplicates,
        reader_options: &reader_options,
        limits: &limits,
        picked: &[],
        out_folder: "",
        all_names: OnceCell::new(),
    };
    let done = crate::util::with_windows_paths(|| run.import_section(&section, "Sec", "", &[]));
    assert!(done.is_ok());

    let targets = link_targets(&vault, "Sec/Home.md");
    assert_eq!(targets.len(), 2);
    for (folder, target) in ["Sec", "Sec/Projects"].iter().zip(&targets) {
        assert!(
            vault.exists(&format!("{folder}/{target}.md")),
            "no note {folder}/{target}.md"
        );
    }
}

#[test]
fn a_link_finds_a_long_title_in_another_section_under_the_windows_limit() {
    let title = long("abcd");
    let section = |name: &str, page: Page| Section {
        name: name.to_string(),
        pages: vec![page],
        ..Default::default()
    };
    let home = section("Home", page_with_links("Home", 0, &[&title]));
    // Read after the link to it, and deeper, so less of the path is left.
    let other = section("Other", page_with_links(&title, 0, &[]));
    let groups = ["Group".to_string()];

    let ctx = ImportContext::new();
    let opts = ImportOptions::default();
    let base = ImporterBase::new(FormatId::OneNoteFile, &opts);
    let vault = MemoryVaultWriter::new();
    let reader_options = ReaderOptions::default();
    let limits = CabinetLimits::default();
    let run = OneNoteRun {
        ctx: &ctx,
        base: &base,
        vault: &vault,
        duplicates: opts.duplicates,
        reader_options: &reader_options,
        limits: &limits,
        picked: &[],
        out_folder: "Out",
        all_names: OnceCell::new(),
    };
    crate::util::with_windows_paths(|| {
        let mut names = HashMap::new();
        run.add_names(&mut names, &other, "", &groups);
        run.all_names.set(names).unwrap();
        assert!(run.import_section(&home, "", "Out", &[]).is_ok());
        assert!(run.import_section(&other, "", "Out", &groups).is_ok());
    });
    let targets = link_targets(&vault, "Out/Home/Home.md");
    assert_eq!(targets.len(), 1);
    let path = format!("Out/Group/Other/{}.md", targets[0]);
    assert!(vault.exists(&path), "no note {path}");
}

#[test]
fn page_names_come_from_every_picked_file() {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/onenote-file/fixtures");
    let files = ["testOneNote2016.one", "makecab-lzx-notebook.onepkg"]
        .map(|name| SourceFile::on_disk(fixtures.join(name)).unwrap());
    let unreadable = SourceFile::from_bytes("broken.one", b"not a section".to_vec());

    let ctx = ImportContext::new();
    let opts = ImportOptions::default();
    let base = ImporterBase::new(FormatId::OneNoteFile, &opts);
    let vault = MemoryVaultWriter::new();
    let run = OneNoteRun {
        ctx: &ctx,
        base: &base,
        vault: &vault,
        duplicates: opts.duplicates,
        reader_options: &ReaderOptions::default(),
        limits: &CabinetLimits::default(),
        picked: &[&unreadable, &files[0], &files[1]],
        out_folder: "Out",
        all_names: OnceCell::new(),
    };
    for title in ["So good", "Compressed page"] {
        assert_eq!(run.name_in_any_section(title).as_deref(), Some(title));
    }
    assert_eq!(run.name_in_any_section("Not there"), None);
    assert_eq!(vault.file_count(), 0, "looking up a name writes nothing");
}
