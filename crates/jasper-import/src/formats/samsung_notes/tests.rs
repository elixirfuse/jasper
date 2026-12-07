//! Tests for the Samsung Notes importer: the conversion port checked
//! against the recorded SDOCX corpus fixtures, plus the import flow
//! (attachments, drawings, backup-zip walking, duplicate handling).

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::*;
use crate::context::ImportContext;
use crate::error::LogOutcome;
use crate::model::{SourceEntry, SourceFile, SourceRoot};
use crate::options::{DuplicateHandling, ImportOptions};
use crate::time::FileTimes;
use crate::vault::MemoryVaultWriter;
use crate::zipio::{write_zip, ZipSource};

use convert::ConvertOptions;
use parse::{SamsungNote, SamsungObject, SamsungText, UNREADABLE_NOTE_REASON};

// ------------------------------------------------------------------
// Fixtures
// ------------------------------------------------------------------

fn fixture_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/samsung-notes")
        .join(rel)
}

fn expected(rel: &str) -> String {
    std::fs::read_to_string(fixture_path(rel)).expect(rel)
}

fn fixture_zip(name: &str) -> ZipSource {
    ZipSource::open(std::fs::read(fixture_path(name)).expect(name)).expect("open sdocx")
}

fn read_note_from_zip(zip: &ZipSource) -> SamsungNote {
    let mut pages = BTreeMap::new();
    for name in zip.names() {
        if let Some(stem) = name.strip_suffix(".page") {
            pages.insert(stem.to_string(), zip.read_entry(&name).unwrap());
        }
    }
    let media = if zip.contains("media/mediaInfo.dat") {
        Some(zip.read_entry("media/mediaInfo.dat").unwrap())
    } else {
        None
    };
    let order = if zip.contains("pageIdInfo.dat") {
        Some(zip.read_entry("pageIdInfo.dat").unwrap())
    } else {
        None
    };
    parse::parse_samsung_note(
        &zip.read_entry("note.note").unwrap(),
        media.as_deref(),
        order.as_deref(),
        &pages,
    )
    .unwrap()
}

fn read_note_at(name: &str) -> SamsungNote {
    read_note_from_zip(&fixture_zip(name))
}

/// Named as the importer names them when the note's title is `name`.
fn drawing_name(name: &str, index: usize) -> String {
    format!(
        "{name} - Ink{}.svg",
        if index > 0 {
            format!(" {index}")
        } else {
            String::new()
        }
    )
}

/// Convert a fixture the way the reference conversion test does.
fn convert_fixture(stem: &str) -> (String, Vec<Option<String>>) {
    let note = read_note_at(&format!("{stem}.sdocx"));
    let svgs: Vec<Option<String>> = note
        .drawings
        .iter()
        .map(|strokes| drawing::drawing_to_svg(strokes))
        .collect();
    let media = &note.media;
    let content = convert::convert_samsung_note(
        &note,
        &ConvertOptions {
            embed_image: &|bind_id| {
                media
                    .get(&bind_id)
                    .map(|file| format!("![[{}]]", parse::media_display_name(file)))
            },
            embed_drawing: &|index| {
                svgs.get(index)
                    .and_then(|svg| svg.clone())
                    .map(|_| format!("![[{}]]", drawing_name(stem, index)))
            },
        },
    );
    (content, svgs)
}

#[test]
fn there_are_fixtures_to_convert() {
    let count = std::fs::read_dir(fixture_path("."))
        .expect("fixture dir")
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension()?.to_str()? == "sdocx" {
                Some(path)
            } else {
                None
            }
        })
        .count();
    assert!(count >= 4, "expected the four corpus fixtures");
}

#[test]
fn converts_01_basic_formatting() {
    let (content, svgs) = convert_fixture("01-basic-formatting");
    assert_eq!(content, expected("expected/01-basic-formatting.md"));
    assert!(svgs.is_empty(), "typed text only, no drawings");
}

#[test]
fn converts_02_shapes_and_dot_calibration() {
    let (content, svgs) = convert_fixture("02-shapes-and-dot-calibration");
    assert_eq!(
        content,
        expected("expected/02-shapes-and-dot-calibration.md")
    );
    assert_eq!(svgs.len(), 1);
    assert_eq!(
        svgs[0].as_deref(),
        Some(expected("expected/02-shapes-and-dot-calibration - Ink.svg").as_str())
    );
}

#[test]
fn converts_03_image_placement() {
    let (content, svgs) = convert_fixture("03-image-placement");
    assert_eq!(content, expected("expected/03-image-placement.md"));
    assert!(svgs.is_empty());
}

#[test]
fn converts_04_marker4_highlighter() {
    let (content, svgs) = convert_fixture("04-marker4-highlighter");
    assert_eq!(content, expected("expected/04-marker4-highlighter.md"));
    assert_eq!(svgs.len(), 1);
    assert_eq!(
        svgs[0].as_deref(),
        Some(expected("expected/04-marker4-highlighter - Ink.svg").as_str())
    );
}

// ------------------------------------------------------------------
// Parsing
// ------------------------------------------------------------------

#[test]
fn reads_the_title_and_the_times_in_milliseconds() {
    let note = read_note_at("01-basic-formatting.sdocx");
    assert_eq!(note.title, "01-basic-test");
    assert_eq!(note.ctime, Some(1787680973768));
    assert_eq!(note.mtime, Some(1787681127064));
    assert_eq!(note.unsupported_pages, 0);
}

#[test]
fn reads_the_strokes_on_a_page_and_counts_none_of_it_as_unsupported() {
    let note = read_note_at("04-marker4-highlighter.sdocx");
    assert_eq!(note.unsupported_pages, 0);
    assert_eq!(note.drawings.len(), 1);
    assert_eq!(note.drawings[0].len(), 41);
    // Unique colors in first-occurrence order — the reference filters with
    // indexOf, not consecutive-run dedup.
    let mut colors: Vec<String> = Vec::new();
    for stroke in &note.drawings[0] {
        let color = format!("{:x}", stroke.color);
        if !colors.contains(&color) {
            colors.push(color);
        }
    }
    assert_eq!(colors, ["ff030303", "80ffcb30", "802febd2", "803396ff"]);
}

#[test]
fn reads_drawn_shapes_and_a_line_beside_the_pen_strokes() {
    let note = read_note_at("02-shapes-and-dot-calibration.sdocx");
    assert_eq!(note.unsupported_pages, 0);
    assert_eq!(note.drawings.len(), 1);
    let shapes: Vec<_> = note.drawings[0]
        .iter()
        .filter(|stroke| stroke.kind == parse::StrokeKind::Shape)
        .collect();
    assert_eq!(note.drawings[0].len() - shapes.len(), 77);
    let counts: Vec<usize> = shapes.iter().map(|shape| shape.points.len()).collect();
    assert_eq!(counts, [5, 98, 4, 6, 7, 2]);
}

/// A minimal page record: a header offset and a feature mask.
fn tiny_page(mask: u32) -> Vec<u8> {
    let mut page = vec![0u8; 22];
    page[0..4].copy_from_slice(&18u32.to_le_bytes());
    page[14..18].copy_from_slice(&mask.to_le_bytes());
    page
}

#[test]
fn counts_a_page_with_a_pdf_behind_it_as_unsupported() {
    let zip = fixture_zip("01-basic-formatting.sdocx");
    let note_bytes = zip.read_entry("note.note").unwrap();
    let mut pages = BTreeMap::new();
    pages.insert("page".to_string(), tiny_page(0x100));
    let note = parse::parse_samsung_note(&note_bytes, None, None, &pages).unwrap();
    assert_eq!(note.unsupported_pages, 1);
    assert!(note.drawings.is_empty());
}

#[test]
fn refuses_a_note_whose_body_it_cannot_read() {
    let note = note_with_broken_body();
    let err = parse::parse_samsung_note(&note, None, None, &BTreeMap::new()).unwrap_err();
    assert_eq!(err, parse::ParseError::Unreadable);
}

#[test]
fn counts_a_page_that_has_drawings_but_no_layers_it_can_read_as_unsupported() {
    let zip = fixture_zip("01-basic-formatting.sdocx");
    let note_bytes = zip.read_entry("note.note").unwrap();
    let truncated = fixture_zip("04-marker4-highlighter.sdocx")
        .read_entry("e2c01be0-b6cf-11f1-91c8-b3fbd8ca0b23.page")
        .unwrap();
    let truncated = truncated[..17].to_vec();

    let mut pages = BTreeMap::new();
    pages.insert("empty".to_string(), tiny_page(0x1));
    pages.insert("truncated".to_string(), truncated);
    let note = parse::parse_samsung_note(&note_bytes, None, None, &pages).unwrap();
    assert_eq!(note.unsupported_pages, 2);
}

#[test]
fn counts_a_page_with_an_unreadable_pen_size_as_unsupported_and_keeps_its_other_strokes() {
    let zip = fixture_zip("04-marker4-highlighter.sdocx");
    let mut page = zip
        .read_entry("e2c01be0-b6cf-11f1-91c8-b3fbd8ca0b23.page")
        .unwrap();
    let needle = 9.1168_f32.to_le_bytes();
    let at = page
        .windows(4)
        .position(|window| window == needle)
        .expect("pen size bytes in the page");
    page[at..at + 4].copy_from_slice(&f32::NAN.to_le_bytes());

    let note_bytes = zip.read_entry("note.note").unwrap();
    let mut pages = BTreeMap::new();
    pages.insert("page".to_string(), page);
    let note = parse::parse_samsung_note(&note_bytes, None, None, &pages).unwrap();
    assert_eq!(note.unsupported_pages, 1);
    assert_eq!(note.drawings[0].len(), 40);
    let svg = drawing::drawing_to_svg(&note.drawings[0]).unwrap();
    assert!(!svg.contains("NaN"));
}

// ------------------------------------------------------------------
// The in-memory note builder (port of sdocx.ts)
// ------------------------------------------------------------------

const FORMAT_VERSION: u32 = 2035;

struct BinWriter {
    bytes: Vec<u8>,
}

impl BinWriter {
    fn new() -> Self {
        Self { bytes: Vec::new() }
    }
    fn u8(mut self, value: u32) -> Self {
        self.bytes.push((value & 0xFF) as u8);
        self
    }
    fn u16(self, value: u32) -> Self {
        self.u8(value & 0xFFFF).u8(value >> 8)
    }
    fn u32(self, value: u32) -> Self {
        self.u16(value & 0xFFFF).u16(value >> 16)
    }
    fn utf16(mut self, text: &str) -> Self {
        for unit in text.encode_utf16() {
            self = self.u16(unit as u32);
        }
        self
    }
    fn raw(mut self, bytes: &[u8]) -> Self {
        self.bytes.extend_from_slice(bytes);
        self
    }
    fn done(self) -> Vec<u8> {
        self.bytes
    }
}

/// `(type, start, end, value)`.
type SpanSpec = (u32, u32, u32, u32);
/// `(type, start, end, first, second)`.
type ParagraphSpec = (u32, u32, u32, u32, u32);

/// A serialized text object: base, shape-base and shape records, then a
/// TextCommon block holding `text`.
fn text_object(text: &str, spans: &[SpanSpec], paragraphs: &[ParagraphSpec]) -> Vec<u8> {
    let mut common = BinWriter::new()
        .u32(text.encode_utf16().count() as u32)
        .utf16(text)
        .u32(spans.len() as u32);
    for (span_type, start, end, value) in spans {
        common = common
            .u16(17)
            .u32(*span_type)
            .u32(*start)
            .u32(*end)
            .u32(0)
            .u8(*value);
    }
    common = common.u32(paragraphs.len() as u32);
    for (record_type, start, end, first, second) in paragraphs {
        common = common
            .u16(20)
            .u32(*record_type)
            .u32(*start)
            .u32(*end)
            .u32(*first)
            .u32(*second);
    }
    let block = common.raw(&[0u8; 17]).u16(0).u32(0).u32(0).done();

    let shape = BinWriter::new()
        .u32((17 + 4 + block.len()) as u32)
        .u16(7)
        .u32(17)
        .u8(1)
        .u8(0)
        .u8(4)
        .u32(1)
        .done();
    BinWriter::new()
        .u32(6)
        .u16(0)
        .u32(6)
        .u16(6)
        .raw(&shape)
        .u32(block.len() as u32)
        .raw(&block)
        .done()
}

/// A `note.note` whose body is `text` with the given spans and paragraph
/// formats.
fn build_note(text: &str, spans: &[SpanSpec], paragraphs: &[ParagraphSpec]) -> Vec<u8> {
    let title = text_object("Built", &[], &[]);
    let body = text_object(text, spans, paragraphs);
    BinWriter::new()
        .raw(&[0u8; 14])
        .u32(FORMAT_VERSION)
        .u16(0)
        .u32(0)
        .u32(0)
        .u32(0)
        .u32(0)
        .u32(0)
        .raw(&[0u8; 20])
        .u32(title.len() as u32)
        .raw(&title)
        .u32(body.len() as u32)
        .raw(&body)
        .done()
}

/// `note.note` with the first bytes of its body object overwritten, so
/// the body can't be read.
fn note_with_broken_body() -> Vec<u8> {
    let mut note = fixture_zip("01-basic-formatting.sdocx")
        .read_entry("note.note")
        .unwrap();
    let read_u16 =
        |bytes: &[u8], at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]) as usize;
    let read_u32 = |bytes: &[u8], at: usize| {
        u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize
    };
    let mut at = 14 + 4;
    at += 2 + read_u16(&note, at) * 2;
    at += 4 + 8 + 8 + 20;
    at += 4 + read_u32(&note, at);
    note[at + 4..at + 8].copy_from_slice(&0u32.to_le_bytes());
    note
}

fn built_note(text: &str, spans: &[SpanSpec], paragraphs: &[ParagraphSpec]) -> SamsungNote {
    parse::parse_samsung_note(
        &build_note(text, spans, paragraphs),
        None,
        None,
        &BTreeMap::new(),
    )
    .unwrap()
}

/// The markdown for a built note, embedding every image as photo.png.
fn markdown_of(text: &str, spans: &[SpanSpec], paragraphs: &[ParagraphSpec]) -> String {
    let note = built_note(text, spans, paragraphs);
    convert::convert_samsung_note(
        &note,
        &ConvertOptions {
            embed_image: &|_| Some("![[photo.png]]".to_string()),
            embed_drawing: &|_| None,
        },
    )
}

fn with_objects(
    edit: impl FnOnce(&mut SamsungNote),
    text: &str,
    spans: &[SpanSpec],
    paragraphs: &[ParagraphSpec],
) -> String {
    let mut note = built_note(text, spans, paragraphs);
    edit(&mut note);
    convert::convert_samsung_note(
        &note,
        &ConvertOptions {
            embed_image: &|_| Some("![[photo.png]]".to_string()),
            embed_drawing: &|_| None,
        },
    )
}

fn cell(text: &str) -> SamsungText {
    SamsungText {
        text: text.encode_utf16().collect(),
        spans: Vec::new(),
        paragraphs: Vec::new(),
        objects: Vec::new(),
    }
}

// ------------------------------------------------------------------
// Conversion of built notes (port of convert.test.ts cases)
// ------------------------------------------------------------------

#[test]
fn keeps_a_byte_order_mark_so_span_offsets_still_line_up() {
    assert_eq!(
        markdown_of("\u{FEFF}AB", &[(5, 1, 2, 1)], &[]),
        "\u{FEFF}**A**B\n"
    );
}

#[test]
fn writes_overlapping_italic_and_bold_inside_a_word_so_both_still_render() {
    assert_eq!(
        markdown_of("foobarbaz", &[(6, 0, 6, 1), (5, 3, 9, 1)], &[],),
        "*foo**bar***<b>baz</b>\n"
    );
}

#[test]
fn escapes_markdown_syntax_in_typed_text() {
    assert_eq!(
        markdown_of(
            "Summary\n---\n2026. Goals\n[[draft]] and <token>\n# not a heading",
            &[],
            &[],
        ),
        "Summary\n\\---\n2026\\. Goals\n\\[\\[draft\\]\\] and \\<token>\n\\# not a heading\n"
    );
}

#[test]
fn escapes_a_bracket_inside_link_text() {
    let url = "https://example.com";
    let mut note = built_note("Step 1] Overview", &[], &[]);
    note.body.as_mut().unwrap().spans.push(parse::SamsungSpan {
        span_type: 9,
        start: 0,
        end: 16,
        value: 0,
        url: Some(url.to_string()),
    });
    let content = convert::convert_samsung_note(
        &note,
        &ConvertOptions {
            embed_image: &|_| None,
            embed_drawing: &|_| None,
        },
    );
    assert_eq!(content, format!("[Step 1\\] Overview]({url})\n"));
}

#[test]
fn keeps_the_bullet_on_a_list_item_that_holds_only_an_image() {
    let content = with_objects(
        |note| {
            note.body
                .as_mut()
                .unwrap()
                .objects
                .push(SamsungObject::Image {
                    offset: 0,
                    bind_id: 1,
                });
        },
        "\u{FFFC}",
        &[],
        &[(5, 0, 1, 1, 0)],
    );
    assert_eq!(content, "- ![[photo.png]]\n");
}

#[test]
fn keeps_a_code_block_that_shares_its_line_with_text() {
    let content = with_objects(
        |note| {
            note.body
                .as_mut()
                .unwrap()
                .objects
                .push(SamsungObject::Code {
                    offset: 5,
                    language: "js".to_string(),
                    code: "run()".to_string(),
                });
        },
        "See: \u{FFFC}",
        &[],
        &[],
    );
    assert_eq!(content, "See:\n\n```js\nrun()\n```\n");
}

#[test]
fn keeps_a_backslash_before_a_pipe_inside_a_table_cell() {
    let content = with_objects(
        |note| {
            note.body
                .as_mut()
                .unwrap()
                .objects
                .push(SamsungObject::Table {
                    offset: 0,
                    rows: vec![vec![cell("a\\|b"), cell("c")]],
                });
        },
        "\u{FFFC}",
        &[],
        &[],
    );
    assert_eq!(content, "| a\\\\\\|b | c |\n| --- | --- |\n");
}

#[test]
fn caps_a_list_items_indent() {
    assert_eq!(
        markdown_of("deep", &[], &[(5, 0, 1, 1, 0), (2, 0, 1, 1000, 0)]),
        format!("{}- deep\n", "\t".repeat(10))
    );
}

#[test]
fn a_note_without_images_leaves_an_unresolved_one_out() {
    let note = read_note_at("03-image-placement.sdocx");
    let content = convert::convert_samsung_note(
        &note,
        &ConvertOptions {
            embed_image: &|_| None,
            embed_drawing: &|_| None,
        },
    );
    assert_eq!(content, "\n");
}

#[test]
fn media_display_names_strip_the_bind_prefix() {
    assert_eq!(parse::media_display_name("0@photo.jpg"), "photo.jpg");
    assert_eq!(parse::media_display_name("photo.jpg"), "photo.jpg");
    assert_eq!(parse::media_display_name("123@"), "123@");
    assert_eq!(parse::media_display_name("12photo@x.png"), "12photo@x.png");
}

// ------------------------------------------------------------------
// Import flow (port of import.test.ts)
// ------------------------------------------------------------------

fn file_entry(rel: &str) -> SourceEntry {
    SourceEntry::File(SourceFile::on_disk(fixture_path(rel)).expect(rel))
}

fn run_import(source: SourceRoot) -> (ImportContext, MemoryVaultWriter) {
    let vault = MemoryVaultWriter::new();
    let ctx = run_into(&vault, source, ImportOptions::default());
    (ctx, vault)
}

fn run_into(vault: &MemoryVaultWriter, source: SourceRoot, opts: ImportOptions) -> ImportContext {
    let ctx = ImportContext::new();
    SamsungNotesImporter
        .import(&ctx, &source, &opts, vault)
        .expect("import should not fail fatally");
    ctx
}

fn read_note_file(vault: &MemoryVaultWriter, path: &str) -> String {
    String::from_utf8(vault.read_file(path).expect(path)).unwrap()
}

fn sorted_paths(vault: &MemoryVaultWriter) -> Vec<String> {
    let mut paths: Vec<String> = vault.snapshot().into_iter().map(|(path, _)| path).collect();
    paths.sort();
    paths
}

fn note04_source() -> SourceRoot {
    SourceRoot::new(vec![file_entry("04-marker4-highlighter.sdocx")])
}

#[test]
fn imports_an_image_once_and_embeds_it_wherever_the_note_places_it() {
    let (ctx, vault) = run_import(SourceRoot::new(vec![file_entry(
        "03-image-placement.sdocx",
    )]));

    assert_eq!(
        sorted_paths(&vault),
        [
            "Samsung Notes/03-image-placement.md",
            "paste_260914_153237_553.png"
        ]
    );
    let note = read_note_file(&vault, "Samsung Notes/03-image-placement.md");
    assert_eq!(note.matches("![[paste_260914_153237_553.png]]").count(), 7);
    assert_eq!(ctx.stats().notes, 1);
    assert_eq!(ctx.stats().attachments, 1);
    // Times ride on the write request even though the memory vault drops them.
    assert!(read_note_at("03-image-placement.sdocx").ctime.is_some(),);
    let _ = FileTimes::default();
}

#[test]
fn names_a_note_after_its_title_and_embeds_its_drawings() {
    let (ctx, vault) = run_import(SourceRoot::new(vec![
        file_entry("01-basic-formatting.sdocx"),
        file_entry("02-shapes-and-dot-calibration.sdocx"),
        file_entry("04-marker4-highlighter.sdocx"),
    ]));

    assert_eq!(
        sorted_paths(&vault),
        [
            "02-shapes-and-dot-calibration - Ink.svg",
            "04-marker4-highlighter - Ink.svg",
            "Samsung Notes/01-basic-test.md",
            "Samsung Notes/02-shapes-and-dot-calibration.md",
            "Samsung Notes/04-marker4-highlighter.md",
        ]
    );
    assert_eq!(
        read_note_file(&vault, "Samsung Notes/04-marker4-highlighter.md"),
        "Text\n\n![[04-marker4-highlighter - Ink.svg]]\n"
    );
    assert_eq!(ctx.stats().attachments, 2);
    assert!(
        ctx.log()
            .iter()
            .all(|entry| !(entry.outcome == LogOutcome::Message && entry.code.is_none())),
        "no plain messages: every page was readable"
    );
}

#[test]
fn reuses_a_drawing_that_is_already_in_the_vault() {
    let vault = MemoryVaultWriter::new();
    let first = run_into(&vault, note04_source(), ImportOptions::default());
    assert_eq!(first.stats().attachments, 1);

    let second = run_into(&vault, note04_source(), ImportOptions::default());
    assert_eq!(
        vault
            .snapshot()
            .iter()
            .filter(|(path, _)| path.ends_with(".svg"))
            .count(),
        1
    );
    assert_eq!(second.stats().attachments, 0);
}

#[test]
fn imports_the_sdocx_files_inside_a_zip_into_its_folders_and_skips_the_rest() {
    let bytes = |name: &str| std::fs::read(fixture_path(name)).unwrap();
    let inner_zip = write_zip(&[("readme.txt".to_string(), b"hello".to_vec())]).unwrap();
    let zip_bytes = write_zip(&[
        (
            "01-basic-formatting.sdocx".to_string(),
            bytes("01-basic-formatting.sdocx"),
        ),
        (
            "Work/Projects/03-image-placement.sdocx".to_string(),
            bytes("03-image-placement.sdocx"),
        ),
        (
            "__MACOSX/Work/._03-image-placement.sdocx".to_string(),
            b"resource fork".to_vec(),
        ),
        ("Notes/Not a note.sdocx".to_string(), inner_zip),
        ("Notes/readme.txt".to_string(), b"not a note".to_vec()),
    ])
    .unwrap();

    let (ctx, vault) = run_import(SourceRoot::new(vec![SourceEntry::File(
        SourceFile::from_bytes("Samsung Notes.zip", zip_bytes),
    )]));

    let mut md_paths: Vec<String> = vault
        .snapshot()
        .into_iter()
        .map(|(path, _)| path)
        .filter(|path| path.ends_with(".md"))
        .collect();
    md_paths.sort();
    assert_eq!(
        md_paths,
        [
            "Samsung Notes/01-basic-test.md",
            "Samsung Notes/Work/Projects/03-image-placement.md",
        ]
    );
    let skipped: Vec<String> = ctx
        .log()
        .iter()
        .filter(|entry| entry.outcome == LogOutcome::Skipped)
        .map(|entry| entry.name.clone())
        .collect();
    assert_eq!(skipped, ["Samsung Notes.zip/Notes/Not a note.sdocx"]);
}

#[test]
fn reports_a_note_whose_text_it_cannot_read_and_writes_nothing_for_it() {
    let zip_bytes = write_zip(&[("note.note".to_string(), note_with_broken_body())]).unwrap();
    let (ctx, vault) = run_import(SourceRoot::new(vec![SourceEntry::File(
        SourceFile::from_bytes("Broken.sdocx", zip_bytes),
    )]));

    assert_eq!(vault.file_count(), 0);
    let failures: Vec<(String, Option<String>)> = ctx
        .log()
        .iter()
        .filter(|entry| entry.outcome == LogOutcome::Failed)
        .map(|entry| (entry.name.clone(), entry.reason.clone()))
        .collect();
    assert_eq!(
        failures,
        vec![(
            "Broken.sdocx".to_string(),
            Some(UNREADABLE_NOTE_REASON.to_string())
        )]
    );
}

#[test]
fn writes_no_drawing_for_a_note_it_skips() {
    let vault = MemoryVaultWriter::new();
    run_into(&vault, note04_source(), ImportOptions::default());
    vault
        .remove_file("04-marker4-highlighter - Ink.svg")
        .unwrap();

    let opts = ImportOptions {
        duplicates: DuplicateHandling::Skip,
        ..Default::default()
    };
    let ctx = run_into(&vault, note04_source(), opts);

    assert_eq!(
        sorted_paths(&vault),
        ["Samsung Notes/04-marker4-highlighter.md"]
    );
    assert_eq!(ctx.stats().attachments, 0);
}

#[test]
fn names_a_drawing_after_the_note_title_the_template_gives() {
    let opts = ImportOptions {
        title_template: Some("Sketch {{title}}".into()),
        ..Default::default()
    };
    let (_, vault) = run_import_with_opts(note04_source(), opts);
    assert_eq!(
        sorted_paths(&vault),
        [
            "Samsung Notes/Sketch 04-marker4-highlighter.md",
            "Sketch 04-marker4-highlighter - Ink.svg",
        ]
    );
}

fn run_import_with_opts(
    source: SourceRoot,
    opts: ImportOptions,
) -> (ImportContext, MemoryVaultWriter) {
    let vault = MemoryVaultWriter::new();
    let ctx = run_into(&vault, source, opts);
    (ctx, vault)
}

#[test]
fn ignores_macos_metadata_inside_an_sdocx() {
    let note = fixture_zip("01-basic-formatting.sdocx")
        .read_entry("note.note")
        .unwrap();
    let zip_bytes = write_zip(&[
        ("note.note".to_string(), note),
        ("._e2c01be0.page".to_string(), vec![7u8; 82]),
    ])
    .unwrap();
    let (ctx, vault) = run_import(SourceRoot::new(vec![SourceEntry::File(
        SourceFile::from_bytes("Repacked.sdocx", zip_bytes),
    )]));

    assert_eq!(ctx.stats().notes, 1);
    assert!(
        ctx.log()
            .iter()
            .all(|entry| !(entry.outcome == LogOutcome::Message && entry.code.is_none())),
        "no plain messages"
    );
    assert!(vault.exists("Samsung Notes/01-basic-test.md"));
}

#[test]
fn hidden_zip_paths_are_recognized() {
    assert!(hidden_zip_path("__MACOSX/Work/._03-image-placement.sdocx"));
    assert!(hidden_zip_path("._e2c01be0.page"));
    assert!(hidden_zip_path("Work/._hidden.sdocx"));
    assert!(hidden_zip_path(".secret.sdocx"));
    assert!(!hidden_zip_path("Notes/Not a note.sdocx"));
    assert!(!hidden_zip_path("01-basic-formatting.sdocx"));
    assert!(!hidden_zip_path("Work/Projects/03-image-placement.sdocx"));
}
