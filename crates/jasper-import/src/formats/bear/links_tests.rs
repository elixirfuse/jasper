//! Attachments and note links of whole Bear imports: every link must name
//! a file the import wrote, and a second import must write nothing new.

use super::*;
use crate::options::DuplicateHandling;

fn backup(entries: &[(&str, &[u8])]) -> SourceEntry {
    let entries: Vec<(String, Vec<u8>)> = entries
        .iter()
        .map(|(name, bytes)| (name.to_string(), bytes.to_vec()))
        .collect();
    zip_entry(
        "Backup.bear2bk",
        crate::zipio::write_zip(&entries).expect("zip"),
    )
}

fn db_bytes(inserts: &str) -> Vec<u8> {
    let path = temp_db_path("links");
    create_database(&path, inserts);
    let bytes = std::fs::read(&path).expect("db bytes");
    let _ = std::fs::remove_file(&path);
    bytes
}

fn import_into(vault: &MemoryVaultWriter, mode: DuplicateHandling, file: SourceEntry) {
    let options = ImportOptions {
        duplicates: mode,
        ..Default::default()
    };
    BearImporter
        .import(
            &ImportContext::new(),
            &SourceRoot::new(vec![file]),
            &options,
            vault,
        )
        .expect("import");
}

fn paths(vault: &MemoryVaultWriter) -> Vec<String> {
    let mut paths: Vec<String> = vault.snapshot().into_iter().map(|(p, _)| p).collect();
    paths.sort();
    paths
}

/// Every Markdown link target of a note, fully percent-decoded.
fn link_files(text: &str) -> Vec<String> {
    text.split("](")
        .skip(1)
        .map(|rest| {
            let target = &rest[..rest.find(')').expect("link end")];
            assert!(!target.contains(['#', '?']), "cut short: {target}");
            convert::decoded_target(target)
        })
        .collect()
}

#[test]
fn an_attachment_named_like_bundle_metadata_is_an_attachment() {
    let info = br#"{"net.shinyfrog.bear": {"uniqueIdentifier": "N-1"}}"#;
    let (ctx, vault) = run_import(vec![backup(&[
        ("Has.textbundle/info.json", info),
        ("Has.textbundle/text.md", b"# Has\n[i](assets/info.json)"),
        ("Has.textbundle/assets/info.json", b"{\"mine\": 1}"),
        ("Bad.textbundle/info.json", b"{broken"),
        ("Bad.textbundle/text.md", b"# Bad\nbody"),
        ("Two.textbundle/text.md", b"# Two\nbody"),
    ])]);
    assert_eq!(ctx.stats().notes, 3, "{:?}", ctx.log());
    assert_eq!(ctx.stats().attachments, 1);
    assert_eq!(vault.read_file("Bear/info.json").unwrap(), b"{\"mine\": 1}");
    assert!(vault_text(&vault, "Bear/Has.md").contains("bear-id: N-1"));
    // The damaged metadata is reported, its note still imported.
    assert_eq!(ctx.stats().failed, 1);
    assert!(vault_text(&vault, "Bear/Bad.md").contains("body"));
}

#[test]
fn an_attached_markdown_file_is_not_a_note() {
    let (ctx, vault) = run_import(vec![backup(&[
        (
            "assets/Assets.textbundle/text.md",
            b"# Assets\n[r](assets/readme.md)",
        ),
        (
            "assets/Assets.textbundle/assets/readme.md",
            b"# Read me\n#tag one#",
        ),
    ])]);
    assert_eq!(paths(&vault), vec!["Bear/Assets.md", "Bear/readme.md"]);
    assert_eq!(ctx.stats().notes, 1);
    assert!(vault_text(&vault, "Bear/Assets.md").contains("[r](Bear/readme.md)"));
    // Copied byte for byte, not converted.
    assert_eq!(vault_text(&vault, "Bear/readme.md"), "# Read me\n#tag one#");
}

#[test]
fn links_to_attachments_with_reserved_characters_resolve() {
    let names = ["C# notes.pdf", "A & B.pdf", "a,b.pdf", "5% off.pdf"];
    let links = "[f](C%23%20notes.pdf) [g](A%20%26%20B.pdf) [h](a%2Cb.pdf) [p](5%25%20off.pdf)";

    let note = format!("# N\n{}", links.replace("](", "](assets/"));
    let mut entries: Vec<(String, Vec<u8>)> =
        vec![("N.textbundle/text.md".to_string(), note.into_bytes())];
    entries.extend(names.iter().map(|name| {
        (
            format!("N.textbundle/assets/{name}"),
            name.as_bytes().to_vec(),
        )
    }));
    let bundle = zip_entry("B.bear2bk", crate::zipio::write_zip(&entries).expect("zip"));

    let files: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, name)| format!("({i}, 1, 0, 0, '{name}', 'FILE-{i}')"))
        .collect();
    let db = db_bytes(&format!(
        "INSERT INTO ZSFNOTE VALUES (1, 0, 0, 0, 0, 1, 2, NULL, NULL, 'N', '# N\n{links}', 'NOTE-1');
         INSERT INTO ZSFNOTEFILE VALUES {};",
        files.join(", ")
    ));
    let stored: Vec<(String, Vec<u8>)> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            (
                format!("Application Data/Local Files/Note Files/FILE-{i}/{name}"),
                name.as_bytes().to_vec(),
            )
        })
        .collect();
    let stored: Vec<(&str, Vec<u8>)> = stored
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.clone()))
        .collect();
    let app_data = zip_entry("A.zip", application_database_zip(db, &stored));

    for source in [bundle, app_data] {
        let (_, vault) = run_import(vec![source]);
        let targets = link_files(&vault_text(&vault, "Bear/N.md"));
        assert_eq!(targets.len(), names.len());
        for (target, name) in targets.iter().zip(names) {
            assert_eq!(vault.read_file(target).expect(target), name.as_bytes());
        }
    }
}

#[test]
fn a_second_import_writes_no_attachment_again() {
    let bundle = || {
        backup(&[
            ("A.textbundle/text.md", b"# A\n![](assets/image.png)"),
            ("A.textbundle/assets/image.png", &[1]),
            ("B.textbundle/text.md", b"# B\n![](assets/image.png)"),
            ("B.textbundle/assets/image.png", &[2, 2]),
            ("B.textbundle/assets/unlinked.png", &[3]),
        ])
    };
    let app_data = || zip_entry("A.zip", shared_unowned_zip());
    let sources: [&dyn Fn() -> SourceEntry; 2] = [&bundle, &app_data];
    for source in sources {
        for mode in [DuplicateHandling::Skip, DuplicateHandling::Update] {
            let vault = MemoryVaultWriter::new();
            import_into(&vault, mode, source());
            let first = vault.snapshot();
            import_into(&vault, mode, source());
            assert_eq!(vault.snapshot(), first, "{mode:?}");
        }
    }

    // An attachment that changed still gets its own file.
    let vault = MemoryVaultWriter::new();
    import_into(&vault, DuplicateHandling::Skip, bundle());
    let changed = backup(&[("A.textbundle/assets/image.png", &[9])]);
    import_into(&vault, DuplicateHandling::Skip, changed);
    assert_eq!(vault.read_file("Bear/image.png").unwrap(), [1]);
    assert_eq!(vault.read_file("Bear/image 1.png").unwrap(), [2, 2]);
    assert_eq!(vault.read_file("Bear/image 2.png").unwrap(), [9]);

    // Copies stay copies.
    import_into(&vault, DuplicateHandling::CreateCopy, bundle());
    assert_eq!(vault.read_file("Bear/image 3.png").unwrap(), [1]);
}

#[test]
fn accented_names_match_in_either_unicode_form() {
    let db = db_bytes(
        "INSERT INTO ZSFNOTE VALUES
            (1, 0, 0, 0, 0, 1, 2, NULL, NULL, 'N', '# N\n![](caf%C3%A9.png)', 'NOTE-1');
         INSERT INTO ZSFNOTEFILE VALUES (1, 1, 0, 0, 'caf\u{e9}.png', 'FILE-1');",
    );
    let zip = application_database_zip(
        db,
        &[(
            "Application Data/Local Files/Note Images/FILE-1/cafe\u{301}.png",
            vec![7],
        )],
    );
    let bundle = backup(&[
        ("N.textbundle/text.md", b"# N\n![](assets/caf%C3%A9.png)"),
        ("N.textbundle/assets/cafe\u{301}.png", &[7]),
    ]);
    for source in [zip_entry("A.zip", zip), bundle] {
        let (ctx, vault) = run_import(vec![source]);
        assert_eq!(ctx.stats().attachments, 1, "{:?}", ctx.log());
        let targets = link_files(&vault_text(&vault, "Bear/N.md"));
        assert_eq!(vault.read_file(&targets[0]).expect("linked file"), [7]);
    }
}

#[test]
fn wiki_links_follow_titles_a_file_name_cannot_hold() {
    let source = "# Other\n[[Plan: A/B]] [[plan: a/b|p]] [[Plan: A/B/Next steps]] [[Other]] \
                  [[Unknown]] [[/Local]] `[[Plan: A/B]]`\n\n| a |\n| --- |\n| [[Plan: A/B]] |";
    let expected = |stem: &str| {
        format!(
            "[[{stem}|Plan: A/B]] [[{stem}|p]] [[{stem}#Next steps|Plan: A/B/Next steps]] \
             [[Other]] [[Unknown]] [[/Local]] `[[Plan: A/B]]`\n\n| a |\n| --- |\n\
             | [[{stem}\\|Plan: A/B]] |"
        )
    };

    let (_, vault) = run_import(vec![backup(&[
        ("Plan- A-B.textbundle/text.md", b"# Plan: A/B\nbody"),
        ("Other.textbundle/text.md", source.as_bytes()),
    ])]);
    assert!(vault.exists("Bear/Plan- A-B.md"));
    let note = vault_text(&vault, "Bear/Other.md");
    assert!(note.ends_with(&expected("Plan- A-B")), "{note}");

    let db = db_bytes(&format!(
        "INSERT INTO ZSFNOTE VALUES
            (1, 0, 0, 0, 0, 1, 2, NULL, NULL, 'Plan: A/B', '# Plan: A/B\nbody', 'NOTE-1'),
            (2, 0, 0, 0, 0, 1, 2, NULL, NULL, 'Other', '{source}', 'NOTE-2'),
            (3, 0, 0, 0, 0, 1, 2, NULL, NULL, '', 'untitled', 'NOTE-3');"
    ));
    let (_, vault) = run_import(vec![zip_entry("A.zip", application_database_zip(db, &[]))]);
    let stem = util::sanitize_file_name("Plan: A/B", "Bear");
    assert!(vault.exists(&format!("Bear/{stem}.md")));
    let note = vault_text(&vault, "Bear/Other.md");
    assert!(note.ends_with(&expected(&stem)), "{note}");
}

#[test]
fn a_title_the_file_name_cannot_hold_stays_as_the_heading() {
    let db = db_bytes(
        "INSERT INTO ZSFNOTE VALUES
            (1, 0, 0, 0, 0, 1, 2, NULL, NULL, 'Con', '# Con\none', 'NOTE-1'),
            (2, 0, 0, 0, 0, 1, 2, NULL, NULL, 'Plan: A/B?', '# Plan: A/B?\ntwo', 'NOTE-2'),
            (3, 0, 0, 0, 0, 1, 2, NULL, NULL, 'Plain', '# Plain\nthree', 'NOTE-3'),
            (4, 0, 0, 0, 0, 1, 2, NULL, NULL, 'Cafe\u{301}', '# Cafe\u{301}\nfour', 'NOTE-4');",
    );
    let (_, vault) = run_import(vec![zip_entry("A.zip", application_database_zip(db, &[]))]);
    let notes: Vec<String> = paths(&vault)
        .iter()
        .map(|path| without_bear_id(&vault_text(&vault, path)))
        .collect();
    for body in ["# Con\none", "# Plan: A/B?\ntwo", "three", "four"] {
        assert!(notes.iter().any(|note| note == body), "{body}: {notes:?}");
    }

    // A bundle name is a file name, but not always one the vault takes.
    let (_, vault) = run_import(vec![backup(&[
        ("Con.textbundle/text.md", b"# Con\none"),
        ("Plain.textbundle/text.md", b"# Plain\ntwo"),
    ])]);
    assert_eq!(vault_text(&vault, "Bear/Untitled.md"), "# Con\none");
    assert_eq!(vault_text(&vault, "Bear/Plain.md"), "two");
}

#[test]
fn unclosed_link_openers_stay_linear() {
    let started = std::time::Instant::now();
    for opener in ["[", "[[", "[x](", "#a [", "~a ", "x://~"] {
        let source = opener.repeat(20_000);
        let converted = convert_bear_note(
            &source,
            BearConversionOptions {
                basename: "note",
                parent: "note.textbundle",
                flatten_tags: false,
                tag_placement: BearTagPlacement::Inline,
                resolve_asset: &mut |path| Ok(path.to_string()),
            },
        )
        .expect("conversion");
        convert::transform_wiki_links(&converted.content, &mut |_, _| None);
    }
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}
