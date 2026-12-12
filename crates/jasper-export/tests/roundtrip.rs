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
