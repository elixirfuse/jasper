use jasper_export::{
    exporter_for, ExportContext, ExportFormatId, ExportOptions, ExportScope, FrontmatterMode,
    FsVaultReader, MemoryVaultReader, VaultReader, WikilinkMode,
};
use jasper_import::{
    importer_for, FormatId, ImportContext, ImportOptions, MemoryVaultWriter, SourceRoot,
};

const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn sample_vault() -> MemoryVaultReader {
    let mut r = MemoryVaultReader::new("TestVault");
    r.insert_text(
        "Notes/Alpha.md",
        "---\ntags:\n  - project\nstatus: active\n---\n\nHello [[Beta|Beta Note]]!\n\n![[pic.png]]\n",
    );
    r.set_times(
        "Notes/Alpha.md",
        Some(1_700_000_000_000),
        Some(1_700_000_100_000),
    );
    r.insert_text(
        "Notes/Beta.md",
        "---\ntags: [idea]\n---\n\nBack to [[Alpha]].\n",
    );
    r.insert_bytes("Attachments/pic.png", TINY_PNG.to_vec());
    r
}

#[test]
fn markdown_folder_roundtrip() {
    let reader = sample_vault();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("md-out");
    let ctx = ExportContext::new();
    exporter_for(ExportFormatId::MarkdownFolder)
        .export(&ctx, &reader, &ExportOptions::default(), &out)
        .unwrap();
    assert_eq!(ctx.stats().notes, 2);
    assert_eq!(ctx.stats().attachments, 1);
    assert!(out.join("Notes/Alpha.md").exists());
    assert!(out.join("assets/pic.png").exists());

    let alpha = std::fs::read_to_string(out.join("Notes/Alpha.md")).unwrap();
    assert!(alpha.contains("[Beta Note](Beta.md)"));
    assert!(alpha.contains("![](../assets/pic.png)"));

    let source = SourceRoot::from_disk_paths(&[out]).unwrap();
    let ictx = ImportContext::new();
    let dest = MemoryVaultWriter::new();
    importer_for(FormatId::MarkdownFolder)
        .import(
            &ictx,
            &source,
            &ImportOptions {
                output_folder: "Reimported".into(),
                ..Default::default()
            },
            &dest,
        )
        .unwrap();
    assert_eq!(ictx.stats().notes, 2);
}

#[test]
fn textbundle_and_textpack_roundtrip() {
    let reader = sample_vault();
    let dir = tempfile::tempdir().unwrap();

    // Single-note .textbundle
    let tb = dir.path().join("Alpha.textbundle");
    let ctx = ExportContext::new();
    let opts = ExportOptions {
        scope: ExportScope::SingleNote("Notes/Alpha.md".into()),
        ..Default::default()
    };
    exporter_for(ExportFormatId::Textbundle)
        .export(&ctx, &reader, &opts, &tb)
        .unwrap();
    assert!(tb.join("info.json").exists());
    assert!(tb.join("text.markdown").exists());
    assert!(tb.join("assets/pic.png").exists());

    let source = SourceRoot::from_disk_paths(&[tb]).unwrap();
    let ictx = ImportContext::new();
    let dest = MemoryVaultWriter::new();
    importer_for(FormatId::Textbundle)
        .import(&ictx, &source, &ImportOptions::default(), &dest)
        .unwrap();
    assert_eq!(ictx.stats().notes, 1);
    assert_eq!(ictx.stats().attachments, 1);

    // Multi-note .textpack
    #[cfg(feature = "zip")]
    {
        let tp = dir.path().join("bundle.textpack");
        let ctx2 = ExportContext::new();
        exporter_for(ExportFormatId::Textpack)
            .export(&ctx2, &reader, &ExportOptions::default(), &tp)
            .unwrap();
        let src2 = SourceRoot::from_disk_paths(&[tp]).unwrap();
        let ictx2 = ImportContext::new();
        let dest2 = MemoryVaultWriter::new();
        importer_for(FormatId::Textbundle)
            .import(&ictx2, &src2, &ImportOptions::default(), &dest2)
            .unwrap();
        assert_eq!(ictx2.stats().notes, 2);
    }
}

#[test]
fn evernote_enex_roundtrip() {
    let reader = sample_vault();
    let dir = tempfile::tempdir().unwrap();
    let enex = dir.path().join("notes.enex");
    let ctx = ExportContext::new();
    exporter_for(ExportFormatId::EvernoteEnex)
        .export(&ctx, &reader, &ExportOptions::default(), &enex)
        .unwrap();
    assert_eq!(ctx.stats().notes, 2);
    assert_eq!(ctx.stats().attachments, 1);

    let source = SourceRoot::from_disk_paths(&[enex]).unwrap();
    let ictx = ImportContext::new();
    let dest = MemoryVaultWriter::new();
    importer_for(FormatId::EvernoteEnex)
        .import(&ictx, &source, &ImportOptions::default(), &dest)
        .unwrap();
    assert_eq!(ictx.stats().notes, 2);
    assert!(ictx.stats().attachments >= 1);
}

#[test]
fn html_single_and_folder_roundtrip() {
    let reader = sample_vault();
    let dir = tempfile::tempdir().unwrap();

    let html_file = dir.path().join("Alpha.html");
    let ctx = ExportContext::new();
    exporter_for(ExportFormatId::Html)
        .export(
            &ctx,
            &reader,
            &ExportOptions {
                scope: ExportScope::SingleNote("Notes/Alpha.md".into()),
                ..Default::default()
            },
            &html_file,
        )
        .unwrap();
    let html_text = std::fs::read_to_string(&html_file).unwrap();
    assert!(html_text.contains("data:image/png;base64,"));

    let source = SourceRoot::from_disk_paths(&[html_file]).unwrap();
    let ictx = ImportContext::new();
    let dest = MemoryVaultWriter::new();
    importer_for(FormatId::Html)
        .import(&ictx, &source, &ImportOptions::default(), &dest)
        .unwrap();
    assert_eq!(ictx.stats().notes, 1);

    // HTML site folder
    let site_dir = dir.path().join("site");
    let ctx2 = ExportContext::new();
    exporter_for(ExportFormatId::HtmlFolder)
        .export(&ctx2, &reader, &ExportOptions::default(), &site_dir)
        .unwrap();
    assert!(site_dir.join("index.html").exists());
    assert!(site_dir.join("Notes/Alpha.html").exists());
    assert!(site_dir.join("assets/pic.png").exists());
}

#[cfg(feature = "csv")]
#[test]
fn csv_roundtrip() {
    let reader = sample_vault();
    let dir = tempfile::tempdir().unwrap();
    let csv_file = dir.path().join("notes.csv");
    let ctx = ExportContext::new();
    exporter_for(ExportFormatId::Csv)
        .export(&ctx, &reader, &ExportOptions::default(), &csv_file)
        .unwrap();
    assert_eq!(ctx.stats().notes, 2);

    let source = SourceRoot::from_disk_paths(&[csv_file]).unwrap();
    let ictx = ImportContext::new();
    let dest = MemoryVaultWriter::new();
    importer_for(FormatId::Csv)
        .import(&ictx, &source, &ImportOptions::default(), &dest)
        .unwrap();
    assert_eq!(ictx.stats().notes, 2);
}

#[test]
fn json_and_vault_zip_and_options() {
    let reader = sample_vault();
    let dir = tempfile::tempdir().unwrap();

    let json_file = dir.path().join("export.json");
    let ctx = ExportContext::new();
    exporter_for(ExportFormatId::Json)
        .export(
            &ctx,
            &reader,
            &ExportOptions {
                wikilink_mode: WikilinkMode::PlainText,
                frontmatter_mode: FrontmatterMode::Strip,
                ..Default::default()
            },
            &json_file,
        )
        .unwrap();
    let val: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&json_file).unwrap()).unwrap();
    assert_eq!(val["notes"].as_array().unwrap().len(), 2);
    assert!(val["notes"][0]["body"]
        .as_str()
        .unwrap()
        .contains("Beta Note"));

    #[cfg(feature = "zip")]
    {
        let zip_file = dir.path().join("vault.zip");
        let ctx2 = ExportContext::new();
        exporter_for(ExportFormatId::VaultZip)
            .export(&ctx2, &reader, &ExportOptions::default(), &zip_file)
            .unwrap();
        assert_eq!(ctx2.stats().notes, 2);
        assert_eq!(ctx2.stats().attachments, 1);
        assert!(zip_file.exists());
    }
}

#[cfg(feature = "zip")]
#[test]
fn cancellation_leaves_no_partial_zip() {
    let reader = sample_vault();
    let dir = tempfile::tempdir().unwrap();
    let zip_file = dir.path().join("cancelled.zip");
    let ctx = ExportContext::new();
    ctx.cancel();
    let err = exporter_for(ExportFormatId::MarkdownZip)
        .export(&ctx, &reader, &ExportOptions::default(), &zip_file)
        .unwrap_err();
    assert!(matches!(err, jasper_export::ExportError::Cancelled));
    assert!(!zip_file.exists());
}

#[test]
fn fs_vault_reader_ignores_hidden_config_and_rejects_traversal() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".jasper")).unwrap();
    std::fs::write(dir.path().join(".jasper/app.json"), "{}").unwrap();
    std::fs::write(dir.path().join("Note.md"), "# Hi\n").unwrap();

    let reader = FsVaultReader::new(dir.path()).unwrap();
    let files = reader.list_files().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].rel_path, "Note.md");
    assert!(reader.read_text("../etc/passwd").is_err());
}

#[test]
fn html_folder_preserves_index_note_and_deduplicates_collisions() {
    let mut reader = MemoryVaultReader::new("Site");
    reader.insert_text("index.md", "# My Custom Home\n");
    reader.insert_text("a/Note.md", "From A ![[a/pic.png]]\n");
    reader.insert_text("b/Note.md", "From B ![[b/pic.png]]\n");
    reader.insert_bytes("a/pic.png", TINY_PNG.to_vec());
    reader.insert_bytes("b/pic.png", vec![1, 2, 3, 4]);

    let dir = tempfile::tempdir().unwrap();
    let site_dir = dir.path().join("html-site");
    let ctx = ExportContext::new();
    exporter_for(ExportFormatId::HtmlFolder)
        .export(
            &ctx,
            &reader,
            &ExportOptions {
                flatten_folders: true,
                ..Default::default()
            },
            &site_dir,
        )
        .unwrap();

    // User's index.md stays at index.html; generated index goes to _index.html.
    let user_home = std::fs::read_to_string(site_dir.join("index.html")).unwrap();
    assert!(user_home.contains("My Custom Home"));
    assert!(user_home.contains("_index.html"));
    let generated_idx = std::fs::read_to_string(site_dir.join("_index.html")).unwrap();
    assert!(generated_idx.contains("Note.html"));
    assert!(generated_idx.contains("Note-2.html"));

    // Flattened assets should both survive with unique names.
    assert!(site_dir.join("assets/pic.png").exists());
    assert!(site_dir.join("assets/pic-2.png").exists());
    assert_ne!(
        std::fs::read(site_dir.join("assets/pic.png")).unwrap(),
        std::fs::read(site_dir.join("assets/pic-2.png")).unwrap()
    );
}

#[test]
fn special_chars_and_utf8_attachments_inline_in_html_and_enex() {
    let mut reader = MemoryVaultReader::new("Media");
    let img_path = "Attachments/café #1 100% (final).png";
    reader.insert_text("Note.md", format!("Img: ![[{img_path}]]\n"));
    reader.insert_bytes(img_path, TINY_PNG.to_vec());

    let dir = tempfile::tempdir().unwrap();
    let html_file = dir.path().join("out.html");
    exporter_for(ExportFormatId::Html)
        .export(
            &ExportContext::new(),
            &reader,
            &ExportOptions::default(),
            &html_file,
        )
        .unwrap();
    let html = std::fs::read_to_string(&html_file).unwrap();
    assert!(html.contains("data:image/png;base64,"));
    assert!(!html.contains("__jasper_inline"));

    let enex_file = dir.path().join("out.enex");
    exporter_for(ExportFormatId::EvernoteEnex)
        .export(
            &ExportContext::new(),
            &reader,
            &ExportOptions::default(),
            &enex_file,
        )
        .unwrap();
    let enex = std::fs::read_to_string(&enex_file).unwrap();
    assert!(enex.contains("<en-media"));
    assert!(!enex.contains("__jasper_enex_media"));
}

fn vault(files: &[(&str, &str)]) -> MemoryVaultReader {
    let mut r = MemoryVaultReader::new("V");
    for (path, text) in files {
        if path.ends_with(".png") {
            r.insert_bytes(*path, TINY_PNG.to_vec());
        } else {
            r.insert_text(*path, *text);
        }
    }
    r
}

/// Export to one file and return its text with the run's context.
fn export_text(
    format: ExportFormatId,
    reader: &dyn VaultReader,
    opts: &ExportOptions,
) -> (String, ExportContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("out");
    let ctx = ExportContext::new();
    exporter_for(format)
        .export(&ctx, reader, opts, &file)
        .unwrap();
    (std::fs::read_to_string(file).unwrap(), ctx)
}

/// The notes an importer makes of an exported file.
fn reimport(format: FormatId, name: &str, text: &str) -> MemoryVaultWriter {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(name);
    std::fs::write(&file, text).unwrap();
    let source = SourceRoot::from_disk_paths(&[file]).unwrap();
    let dest = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    importer_for(format)
        .import(&ctx, &source, &ImportOptions::default(), &dest)
        .unwrap();
    assert_eq!(ctx.stats().failed, 0, "{:?}", ctx.log());
    assert_eq!(ctx.stats().skipped, 0, "{:?}", ctx.log());
    dest
}

fn imported_note(dest: &MemoryVaultWriter, name: &str) -> String {
    let files = dest.snapshot();
    let end = format!("/{name}.md");
    let hit = files.iter().find(|(path, _)| path.ends_with(&end));
    let (_, bytes) = hit.unwrap_or_else(|| panic!("no {name} in {files:?}"));
    String::from_utf8(bytes.clone()).unwrap()
}

/// Values of `attr="…"` in `html`.
fn attr_values<'a>(html: &'a str, attr: &str) -> Vec<&'a str> {
    html.split(&format!(" {attr}=\""))
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .collect()
}

#[test]
fn kept_wikilinks_bring_their_attachments_at_the_vault_path() {
    let reader = vault(&[
        (
            "N/A.md",
            "![[photo.png]] [[Media/doc.pdf]] ![](../Media/md.png)\n",
        ),
        ("Media/photo.png", ""),
        ("Media/md.png", ""),
        ("Media/doc.pdf", "pdf"),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let keep = |include_attachments, flatten_folders| ExportOptions {
        wikilink_mode: WikilinkMode::KeepWikilinks,
        include_attachments,
        flatten_folders,
        ..Default::default()
    };

    let out = dir.path().join("kept");
    let ctx = ExportContext::new();
    exporter_for(ExportFormatId::MarkdownFolder)
        .export(&ctx, &reader, &keep(true, false), &out)
        .unwrap();
    assert_eq!(ctx.stats().attachments, 3);
    for file in ["Media/photo.png", "Media/doc.pdf", "Media/md.png"] {
        assert!(out.join(file).exists(), "{file}");
    }
    assert_eq!(
        std::fs::read_to_string(out.join("N/A.md")).unwrap(),
        reader.read_text("N/A.md").unwrap()
    );

    // The note moves, the files do not: only the Markdown link has to follow.
    let flat = dir.path().join("flat");
    exporter_for(ExportFormatId::MarkdownFolder)
        .export(&ExportContext::new(), &reader, &keep(true, true), &flat)
        .unwrap();
    assert!(flat.join("Media/photo.png").exists());
    assert_eq!(
        std::fs::read_to_string(flat.join("A.md")).unwrap(),
        "![[photo.png]] [[Media/doc.pdf]] ![](Media/md.png)\n"
    );

    let bare = dir.path().join("bare");
    let ctx = ExportContext::new();
    exporter_for(ExportFormatId::MarkdownFolder)
        .export(&ctx, &reader, &keep(false, false), &bare)
        .unwrap();
    assert_eq!(ctx.stats().attachments, 0);
    assert!(!bare.join("Media").exists());

    #[cfg(feature = "zip")]
    {
        let zip = dir.path().join("kept.zip");
        let ctx = ExportContext::new();
        exporter_for(ExportFormatId::MarkdownZip)
            .export(&ctx, &reader, &keep(true, false), &zip)
            .unwrap();
        assert_eq!(ctx.stats().attachments, 3);
        // Names are stored as they are in a zip's directory.
        let bytes = std::fs::read(&zip).unwrap();
        let name = b"Media/photo.png";
        assert!(bytes.windows(name.len()).any(|w| w == name));
    }
}

#[test]
fn markdown_images_and_links_are_exported() {
    let reader = vault(&[
        (
            "N/A.md",
            "![](images/pic.png) ![b](<images/a b.png> \"T\") ![c](images/c%20d.png)\n\n\
             [x](Other.md#Sub%20H)\n\n```\n![](images/code.png)\n```\n",
        ),
        ("N/Other.md", "## Sub H\n"),
        ("N/images/pic.png", ""),
        ("N/images/a b.png", ""),
        ("N/images/c d.png", ""),
        ("N/images/code.png", ""),
    ]);
    let dir = tempfile::tempdir().unwrap();

    let md = dir.path().join("md");
    let ctx = ExportContext::new();
    exporter_for(ExportFormatId::MarkdownFolder)
        .export(&ctx, &reader, &ExportOptions::default(), &md)
        .unwrap();
    assert_eq!(ctx.stats().attachments, 3);
    let note = std::fs::read_to_string(md.join("N/A.md")).unwrap();
    for part in [
        "![](../assets/pic.png)",
        "![b](../assets/a%20b.png \"T\")",
        "![c](../assets/c%20d.png)",
        "[x](Other.md#Sub%20H)",
        "![](images/code.png)",
    ] {
        assert!(note.contains(part), "{part} in {note}");
    }
    assert!(md.join("assets/a b.png").exists());
    assert!(!md.join("assets/code.png").exists());

    let site = dir.path().join("site");
    exporter_for(ExportFormatId::HtmlFolder)
        .export(
            &ExportContext::new(),
            &reader,
            &ExportOptions::default(),
            &site,
        )
        .unwrap();
    let page = std::fs::read_to_string(site.join("N/A.html")).unwrap();
    assert!(page.contains("src=\"../assets/pic.png\""), "{page}");
    assert!(page.contains("href=\"Other.html#sub-h\""), "{page}");
    assert!(site.join("assets/c d.png").exists());
    let other = std::fs::read_to_string(site.join("N/Other.html")).unwrap();
    assert!(other.contains("<h2 id=\"sub-h\">"), "{other}");

    let (html, ctx) = export_text(ExportFormatId::Html, &reader, &ExportOptions::default());
    assert_eq!(html.matches("data:image/png;base64,").count(), 3);
    assert_eq!(ctx.stats().attachments, 3);

    let (enex, ctx) = export_text(
        ExportFormatId::EvernoteEnex,
        &reader,
        &ExportOptions::default(),
    );
    assert_eq!(enex.matches("<en-media").count(), 3);
    assert_eq!(ctx.stats().attachments, 3);
}

#[test]
fn every_picture_type_is_embedded_in_a_single_html_file() {
    let reader = vault(&[
        ("A.md", "![[a.avif]] ![](b.ico) ![[c.TIFF]]\n"),
        ("a.avif", "x"),
        ("b.ico", "x"),
        ("c.TIFF", "x"),
    ]);
    let (html, ctx) = export_text(ExportFormatId::Html, &reader, &ExportOptions::default());
    for mime in ["image/avif", "image/x-icon", "image/tiff"] {
        assert!(
            html.contains(&format!("src=\"data:{mime};base64,")),
            "{html}"
        );
    }
    assert_eq!(ctx.stats().attachments, 3);
}

#[test]
fn links_between_notes_of_one_html_file_lead_to_an_id() {
    let reader = vault(&[
        (
            "N/A.md",
            "## Same\n\n[[Beta]] [[Beta#Sub Heading]] [[Beta#Gone]] [m](Beta.md#Same) \
             [[#Same]] [[Out]] [text](../Out.md) [^1]\n\n[^1]: Foot\n",
        ),
        (
            "N/Beta.md",
            "## Same\n\n## Sub Heading\n\n## Same\n\n[[A]] [^1]\n\n[^1]: Foot\n",
        ),
        ("Out.md", "not exported\n"),
    ]);
    let folder = |f: &str| ExportOptions {
        scope: ExportScope::Folder(f.into()),
        ..Default::default()
    };
    let (html, _) = export_text(ExportFormatId::Html, &reader, &folder("N"));
    let ids = attr_values(&html, "id");
    let mut unique = ids.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), ids.len(), "{ids:?}");
    let hrefs = attr_values(&html, "href");
    for href in &hrefs {
        let id = href.strip_prefix('#').unwrap_or("not a fragment");
        assert!(ids.contains(&id), "{href} has no id in {ids:?}");
    }
    for want in [
        "#note-1",
        "#note-1-sub-heading",
        "#note-1-same",
        "#note-0-same",
    ] {
        assert!(hrefs.contains(&want), "{want} in {hrefs:?}");
    }
    assert!(html.contains(" Out text "), "{html}");
    assert!(!html.contains("__jasper_"));

    // One note alone has no sections around it.
    let alone = ExportOptions {
        scope: ExportScope::SingleNote("N/A.md".into()),
        ..Default::default()
    };
    let (html, _) = export_text(ExportFormatId::Html, &reader, &alone);
    assert!(html.contains("<h2 id=\"same\">"), "{html}");
    assert!(html.contains("href=\"#same\""), "{html}");
    assert!(
        !html.contains(".md") && !html.contains("__jasper_"),
        "{html}"
    );
}

#[test]
fn embeds_that_are_not_pictures_are_links_in_html() {
    let reader = vault(&[
        ("A.md", "![[Beta]] ![[doc.pdf]]\n"),
        ("Beta.md", "b\n"),
        ("doc.pdf", "pdf"),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let site = dir.path().join("site");
    exporter_for(ExportFormatId::HtmlFolder)
        .export(
            &ExportContext::new(),
            &reader,
            &ExportOptions::default(),
            &site,
        )
        .unwrap();
    let page = std::fs::read_to_string(site.join("A.html")).unwrap();
    assert!(!page.contains("<img"), "{page}");
    assert!(page.contains("<a href=\"Beta.html\">Beta</a>"), "{page}");
    assert!(
        page.contains("<a href=\"assets/doc.pdf\">doc.pdf</a>"),
        "{page}"
    );
}

/// A vault whose pictures are listed but cannot be read.
struct UnreadablePictures(MemoryVaultReader);

impl VaultReader for UnreadablePictures {
    fn vault_name(&self) -> &str {
        self.0.vault_name()
    }
    fn list_files(&self) -> jasper_export::Result<Vec<jasper_export::VaultFileEntry>> {
        self.0.list_files()
    }
    fn exists(&self, rel_path: &str) -> bool {
        self.0.exists(rel_path)
    }
    fn read_bytes(&self, rel_path: &str) -> jasper_export::Result<Vec<u8>> {
        if rel_path.ends_with(".png") {
            return Err(jasper_export::ExportError::InvalidData("no".into()));
        }
        self.0.read_bytes(rel_path)
    }
    fn read_text(&self, rel_path: &str) -> jasper_export::Result<String> {
        self.0.read_text(rel_path)
    }
    fn file_times(&self, rel_path: &str) -> (Option<i64>, Option<i64>) {
        self.0.file_times(rel_path)
    }
}

#[test]
fn no_internal_placeholder_reaches_the_output() {
    let reader = UnreadablePictures(vault(&[
        (
            "A.md",
            "![[pic 1.png]] ![[doc.pdf]] [[doc.pdf|the doc]] ![](<pic 1.png>)\n",
        ),
        ("pic 1.png", ""),
        ("doc.pdf", "pdf"),
    ]));
    for format in [ExportFormatId::Html, ExportFormatId::EvernoteEnex] {
        for include_attachments in [true, false] {
            let opts = ExportOptions {
                include_attachments,
                ..Default::default()
            };
            let (text, _) = export_text(format, &reader, &opts);
            assert!(!text.contains("__jasper_"), "{text}");
            assert_eq!(text.matches("pic 1.png").count(), 2, "{text}");
            assert!(text.contains("the doc"), "{text}");
        }
    }
}

#[cfg(feature = "csv")]
#[test]
fn csv_marks_formulas_and_keeps_the_frontmatter_title() {
    let reader = vault(&[
        (
            "2024-01-03.md",
            "---\ntitle: Kickoff meeting\nlink: =HYPERLINK(\"e\")\nn: -5\n\"@who\": +a\nq: \"'=x\"\n---\n- item\n",
        ),
        ("B.md", "---\ntitle: 2024\n---\n=1+1\n"),
        ("C.md", "plain\n"),
    ]);
    let (csv, _) = export_text(ExportFormatId::Csv, &reader, &ExportOptions::default());
    let header = csv.lines().next().unwrap();
    assert_eq!(header, "Title,Path,Tags,'@who,link,n,q,Content");
    for cell in [
        "Kickoff meeting,2024-01-03.md,",
        "\n2024,B.md,",
        "\nC,C.md,",
        ",'+a,\"'=HYPERLINK(\"\"e\"\")\",-5,''=x,\"'- item\n\"",
        ",\"'=1+1\n\"",
    ] {
        assert!(csv.contains(cell), "{cell} in {csv}");
    }

    let dest = reimport(FormatId::Csv, "notes.csv", &csv);
    let note = |name: &str| imported_note(&dest, name);
    let kickoff = note("Kickoff meeting");
    assert!(kickoff.contains("Content: \"- item\""), "{kickoff}");
    assert!(kickoff.contains("link: \"=HYPERLINK("), "{kickoff}");
    assert!(kickoff.contains("\"'=x\""), "{kickoff}");
    assert!(note("2024").contains("Content: \"=1+1\""));
}

#[test]
fn enex_notes_hold_only_what_enml_allows() {
    let reader = vault(&[
        (
            "A.md",
            "---\ntitle: 2024\n---\n- [x] done\n- [ ] open\n\n```js\nlet a;\n```\n\n\
             ## Head\n\nText[^1] [o](Other.md) [w](https://e.org) ![](gone.png)\n\n[^1]: Foot\n",
        ),
        ("Other.md", "o\n"),
    ]);
    let (enex, _) = export_text(
        ExportFormatId::EvernoteEnex,
        &reader,
        &ExportOptions::default(),
    );
    for bad in ["<input", " class=", " id=", "Other.md", "<img", "href=\"#"] {
        assert!(!enex.contains(bad), "{bad} in {enex}");
    }
    assert!(enex.contains("<title>2024</title>"));
    assert!(enex.contains("<a href=\"https://e.org\">w</a>"));

    let dest = reimport(FormatId::EvernoteEnex, "notes.enex", &enex);
    let note = imported_note(&dest, "2024");
    assert!(note.contains("- [x] done\n- [ ] open"), "{note}");
    assert!(note.contains("let a;"), "{note}");
}
