//! The importable content model resolved out of an object space (port of
//! `content.ts`).

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

/// One styled span of rich text.
#[derive(Debug, Clone, Default)]
pub struct TextRun {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub superscript: bool,
    pub subscript: bool,
    pub hyperlink_url: Option<String>,
    pub math: bool,
    pub highlight: Option<String>,
}

/// A note tag resolved by shape because labels are localized.
#[derive(Debug, Clone)]
pub struct Tag {
    pub label: Option<String>,
    pub checkable: bool,
    pub completed: bool,
    pub shape: Option<u32>,
}

/// The list an element belongs to.
#[derive(Debug, Clone)]
pub struct ListInfo {
    pub level: u32,
    pub ordered: bool,
    pub format: Option<String>,
}

/// A paragraph: styled runs, nested children, list membership, tags.
#[derive(Debug, Clone)]
pub struct Paragraph {
    pub runs: Vec<TextRun>,
    pub children: Vec<Element>,
    pub list: Option<ListInfo>,
    pub style_id: Option<String>,
    pub tags: Option<Vec<Tag>>,
}

/// An outline (or outline group): a nesting container.
#[derive(Debug, Clone)]
pub struct Outline {
    pub children: Vec<Element>,
    pub list: Option<ListInfo>,
}

#[derive(Debug, Clone, Default)]
pub struct TableCell {
    pub children: Vec<Element>,
}

#[derive(Debug, Clone, Default)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
}

#[derive(Debug, Clone)]
pub struct Table {
    pub rows: Vec<TableRow>,
}

#[derive(Debug, Clone)]
pub struct Image {
    pub file_name: Option<String>,
    pub extension: Option<String>,
    pub data: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct EmbeddedFile {
    pub file_name: Option<String>,
    pub source_path: Option<String>,
    pub extension: Option<String>,
    pub data: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct InkStroke {
    pub points: Vec<(f64, f64)>,
    pub color: String,
    pub width: f64,
    pub opacity: f64,
    pub recognized_text: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Ink {
    pub strokes: Vec<InkStroke>,
    pub recognized_text: Option<String>,
    /// Strokes were left out because the section reached its ink limit.
    pub truncated: bool,
}

/// Any element a page body can hold.
#[derive(Debug, Clone)]
pub enum Element {
    Paragraph(Paragraph),
    Outline(Outline),
    Table(Table),
    Image(Image),
    EmbeddedFile(EmbeddedFile),
    Ink(Ink),
}

impl Element {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Element::Paragraph(_) => "paragraph",
            Element::Outline(_) => "outline",
            Element::Table(_) => "table",
            Element::Image(_) => "image",
            Element::EmbeddedFile(_) => "embedded-file",
            Element::Ink(_) => "ink",
        }
    }

    /// The element's children, when it nests any.
    pub fn children(&self) -> &[Element] {
        match self {
            Element::Paragraph(paragraph) => &paragraph.children,
            Element::Outline(outline) => &outline.children,
            _ => &[],
        }
    }
}

/// One page of a section.
#[derive(Debug, Clone)]
pub struct Page {
    /// Stable source identity used for repeat imports.
    pub id: String,
    pub title: String,
    pub level: u32,
    /// Unix epoch milliseconds.
    pub created_utc: Option<i64>,
    /// Unix epoch milliseconds.
    pub last_modified_utc: Option<i64>,
    pub is_conflict_page: bool,
    pub is_deleted: bool,
    pub outlines: Vec<Outline>,
    pub direct_content: Vec<Element>,
}

/// One section of a notebook.
#[derive(Debug, Clone, Default)]
pub struct Section {
    pub name: String,
    pub color_argb: Option<u32>,
    pub pages: Vec<Page>,
}
