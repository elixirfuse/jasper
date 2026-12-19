//! Reads the typed content and pen strokes of a Samsung Notes `.sdocx`
//! archive (port of the reference `samsung-notes/parse.ts`).
//!
//! Offsets follow the MIT-licensed format notes in Dietrich
//! (github.com/Downhillghost/Dietrich, `sdocx_specification/`) and bxff
//! (github.com/bxff/samsung-notes-format), and were checked against the
//! CC BY 4.0 SDOCX compatibility corpus. Text boxes, images, and PDF
//! backgrounds on a page aren't decoded; pages that hold them are only
//! counted.
//!
//! Text offsets (spans, object anchors) count UTF-16 code units, matching
//! the archive's own indexing, so [`SamsungText`] keeps its text as UTF-16
//! units and slices it the same way the reference implementation does.

use std::collections::{BTreeMap, HashMap, HashSet};

/// The object-placeholder character a note's text carries where an image
/// (or another unimported object) sits.
pub const OBJECT_CHARACTER: char = '\u{FFFC}';

/// Span record types the converter renders.
pub const SPAN_BOLD: u32 = 5;
pub const SPAN_ITALIC: u32 = 6;
pub const SPAN_UNDERLINE: u32 = 7;
pub const SPAN_LINK: u32 = 9;
pub const SPAN_HIGHLIGHT: u32 = 17;
pub const SPAN_STRIKETHROUGH: u32 = 20;

/// Paragraph format types the converter renders.
pub const PARAGRAPH_INDENT: u32 = 2;
pub const PARAGRAPH_BULLET: u32 = 5;
pub const PARAGRAPH_STYLE: u32 = 10;

const OBJECT_IMAGE: u32 = 3;
const OBJECT_TABLE: u32 = 22;
const OBJECT_CODE_BLOCK: u32 = 23;

const RECORD_BASE: i64 = 0;
const RECORD_SHAPE_BASE: i64 = 6;
const RECORD_SHAPE: i64 = 7;

/// The format version that started storing object spans.
const FORMAT_WITH_OBJECT_SPANS: u32 = 2035;
/// Tables and code blocks inside a table cell are read; anything nested
/// deeper isn't. Finding nested text means trying every offset, so each
/// level of nesting multiplies the work, and a damaged file could
/// otherwise hang.
const MAX_NESTING: u32 = 2;
const SHAPE_HAS_TEXT: i64 = 0x1;
const SHAPE_HAS_FILL: i64 = 0x20;
const FILL_IMAGE: u8 = 2;
const PAGE_HAS_DRAWING: i64 = 0x1;
const PAGE_HAS_PDF: i64 = 0x100;
const LAYER_HIDDEN: u8 = 0x1;
const PAGE_OBJECT_STROKE: u32 = 1;
const PAGE_OBJECT_SHAPE: u32 = 7;
const PAGE_OBJECT_LINE: u32 = 8;
const PAGE_OBJECT_GROUPED_STROKE: u32 = 15;
const SHAPE_RECORD_SHAPE_BASE: i64 = 6;
const SHAPE_RECORD_SHAPE: i64 = 7;
const SHAPE_RECORD_LINE: i64 = 8;
/// In a shape record: its own-data offset, two sized masks, a shape type,
/// a rectangle, and 4 more bytes come before the path.
const SHAPE_PATH_AT: i64 = 57;
const PATH_MOVE: u8 = 1;
const PATH_LINE: u8 = 2;
const PATH_QUADRATIC: u8 = 3;
const PATH_CLOSE: u8 = 6;
const CURVE_SEGMENTS: usize = 12;
const SHAPE_COLOR: u32 = 0xFF000000;
const STROKE_RECORD: i64 = 1;
const STROKE_COMPACT: u64 = 0x1;
const STROKE_HAS_ANGLES: u64 = 0x4;
const STROKE_STYLE_ADVANCED: u64 = 0x2;
const STROKE_STYLE_COLOR: u64 = 0x4;
const STROKE_STYLE_SIZE: u64 = 0x8;
const DEFAULT_STROKE_COLOR: u32 = 0xFF000000;
const DEFAULT_STROKE_SIZE: f32 = 2.0;
/// Guards the page-object recursion (`children` counts are attacker
/// controlled; a Rust stack overflow on a crafted file would be an
/// uncatchable abort, so deeply nested groups just mark the page
/// unsupported).
const MAX_OBJECT_DEPTH: u32 = 64;

/// One character-style span, over UTF-16 units `[start, end)`.
#[derive(Debug, Clone)]
pub struct SamsungSpan {
    pub span_type: u32,
    pub start: u32,
    pub end: u32,
    /// The first byte for on/off spans, or the ARGB colour for highlights.
    pub value: i64,
    pub url: Option<String>,
}

/// A paragraph format applied to paragraphs `start` up to, but not
/// including, `end`.
#[derive(Debug, Clone)]
pub struct SamsungParagraphFormat {
    pub record_type: u32,
    pub start: u32,
    pub end: u32,
    pub first: u32,
    pub second: u32,
}

/// An object anchored at a UTF-16 offset in a text.
#[derive(Debug, Clone)]
pub enum SamsungObject {
    Table {
        offset: usize,
        rows: Vec<Vec<SamsungText>>,
    },
    Code {
        offset: usize,
        language: String,
        code: String,
    },
    Image {
        offset: usize,
        bind_id: u32,
    },
    Other {
        offset: usize,
        #[allow(dead_code)] // parity field
        object_type: u32,
    },
}

impl SamsungObject {
    pub fn offset(&self) -> usize {
        match self {
            SamsungObject::Table { offset, .. }
            | SamsungObject::Code { offset, .. }
            | SamsungObject::Image { offset, .. }
            | SamsungObject::Other { offset, .. } => *offset,
        }
    }
}

/// One block of typed text: characters, spans, paragraph formats, and the
/// objects anchored inside it. The text is kept as UTF-16 code units
/// because every offset into it counts units, not characters.
#[derive(Debug, Clone)]
pub struct SamsungText {
    pub text: Vec<u16>,
    pub spans: Vec<SamsungSpan>,
    pub paragraphs: Vec<SamsungParagraphFormat>,
    pub objects: Vec<SamsungObject>,
}

impl SamsungText {
    /// The text decoded from its UTF-16 units (lone surrogates in damaged
    /// files decode to replacement characters, as the reference does).
    pub fn text_string(&self) -> String {
        String::from_utf16_lossy(&self.text)
    }

    /// The substring over UTF-16 units `[start, end)`.
    pub fn slice_string(&self, start: usize, end: usize) -> String {
        let len = self.text.len();
        let s = start.min(len);
        let e = end.min(len);
        if s >= e {
            return String::new();
        }
        String::from_utf16_lossy(&self.text[s..e])
    }
}

/// One parsed Samsung Notes note.
#[derive(Debug, Default)]
pub struct SamsungNote {
    pub title: String,
    pub body: Option<SamsungText>,
    /// Milliseconds since 1970.
    pub ctime: Option<i64>,
    pub mtime: Option<i64>,
    /// Media bind ID to the file name under `media/`.
    pub media: HashMap<u32, String>,
    /// The pen strokes on each page that has any, in page order.
    pub drawings: Vec<Vec<SamsungStroke>>,
    /// Pages with text boxes, placed images, PDF backgrounds, or anything
    /// unread, which aren't imported.
    pub unsupported_pages: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrokeKind {
    Pen,
    Shape,
}

/// One pen or shape stroke, in page coordinates.
#[derive(Debug, Clone)]
pub struct SamsungStroke {
    pub points: Vec<Point>,
    /// ARGB.
    pub color: u32,
    pub size: f32,
    /// A pen stroke's width follows pressure; a shape's line doesn't.
    pub kind: StrokeKind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// Why a note could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    /// The note data ends early; the archive is damaged or not a note.
    Truncated,
    /// The typed text is in a form this parser doesn't know.
    Unreadable,
}

impl From<Eof> for ParseError {
    fn from(_: Eof) -> Self {
        ParseError::Truncated
    }
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Truncated => f.write_str("the note data ends early, so it cannot be read"),
            ParseError::Unreadable => f.write_str(UNREADABLE_NOTE_REASON),
        }
    }
}

/// Host-displayable reason for a note whose text we cannot decode.
pub const UNREADABLE_NOTE_REASON: &str = "its text is stored in a way this importer can't read yet";

/// Bounds-check failure inside one record; callers catch it like the
/// reference catches `RangeError`.
struct Eof;

type ReadResult<T> = Result<T, Eof>;

/// A little-endian byte reader over one record.
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn len(&self) -> usize {
        self.bytes.len()
    }

    fn need(&self, count: i64) -> ReadResult<()> {
        if count < 0 || self.pos as i64 + count > self.len() as i64 {
            return Err(Eof);
        }
        Ok(())
    }

    fn u8(&mut self) -> ReadResult<u8> {
        self.need(1)?;
        let value = self.bytes[self.pos];
        self.pos += 1;
        Ok(value)
    }

    fn u16(&mut self) -> ReadResult<u16> {
        self.need(2)?;
        let value = u16::from_le_bytes([self.bytes[self.pos], self.bytes[self.pos + 1]]);
        self.pos += 2;
        Ok(value)
    }

    fn u32(&mut self) -> ReadResult<u32> {
        self.need(4)?;
        let value = u32::from_le_bytes([
            self.bytes[self.pos],
            self.bytes[self.pos + 1],
            self.bytes[self.pos + 2],
            self.bytes[self.pos + 3],
        ]);
        self.pos += 4;
        Ok(value)
    }

    fn i32(&mut self) -> ReadResult<i32> {
        Ok(self.u32()? as i32)
    }

    fn f32(&mut self) -> ReadResult<f32> {
        Ok(f32::from_bits(self.u32()?))
    }

    fn f64(&mut self) -> ReadResult<f64> {
        self.need(8)?;
        let mut raw = [0u8; 8];
        raw.copy_from_slice(&self.bytes[self.pos..self.pos + 8]);
        self.pos += 8;
        Ok(f64::from_le_bytes(raw))
    }

    /// A little-endian unsigned integer of up to eight bytes.
    fn uint(&mut self, count: usize) -> ReadResult<u64> {
        if count > 8 {
            return Err(Eof);
        }
        let mut value = 0u64;
        for i in 0..count {
            value |= (self.u8()? as u64) << (8 * i);
        }
        Ok(value)
    }

    fn u64(&mut self) -> ReadResult<u64> {
        let low = self.u32()? as u64;
        let high = self.u32()? as u64;
        Ok(high << 32 | low)
    }

    fn utf16(&mut self, units: usize) -> ReadResult<String> {
        self.need(units as i64 * 2)?;
        let slice = &self.bytes[self.pos..self.pos + units * 2];
        let raw: Vec<u16> = slice
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        self.pos += units * 2;
        Ok(String::from_utf16_lossy(&raw))
    }

    fn short_string(&mut self) -> ReadResult<String> {
        let units = self.u16()?;
        if units == 0xFFFF {
            return Ok(String::new());
        }
        self.utf16(units as usize)
    }

    fn slice(&mut self, count: i64) -> ReadResult<Reader<'a>> {
        self.need(count)?;
        let sub = Reader::new(&self.bytes[self.pos..self.pos + count as usize]);
        self.pos += count as usize;
        Ok(sub)
    }

    /// Advance without a bounds check, matching the reference (a later
    /// read reports the overrun).
    fn skip(&mut self, count: usize) {
        self.pos += count;
    }

    /// `u16At`: -1 when out of bounds, mirroring the reference sentinel.
    fn u16_at(&self, at: i64) -> i64 {
        if at >= 0 && at + 2 <= self.len() as i64 {
            let at = at as usize;
            u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]]) as i64
        } else {
            -1
        }
    }

    fn u32_at(&self, at: i64) -> i64 {
        if at >= 0 && at + 4 <= self.len() as i64 {
            let at = at as usize;
            u32::from_le_bytes([
                self.bytes[at],
                self.bytes[at + 1],
                self.bytes[at + 2],
                self.bytes[at + 3],
            ]) as i64
        } else {
            -1
        }
    }

    fn byte_at(&self, at: i64) -> Option<u8> {
        if at >= 0 && at < self.len() as i64 {
            Some(self.bytes[at as usize])
        } else {
            None
        }
    }

    fn f32_at(&self, at: i64) -> Option<f32> {
        if at >= 0 && at + 4 <= self.len() as i64 {
            let at = at as usize;
            Some(f32::from_le_bytes([
                self.bytes[at],
                self.bytes[at + 1],
                self.bytes[at + 2],
                self.bytes[at + 3],
            ]))
        } else {
            None
        }
    }
}

/// Microseconds since 1970, as stored, to the milliseconds the vault uses.
fn to_milliseconds(microseconds: u64) -> Option<i64> {
    if microseconds > 0 {
        Some((microseconds / 1000) as i64)
    } else {
        None
    }
}

/// Parse one note from its archive pieces. `pages` maps each `.page`
/// file's name (extension stripped) to its bytes.
pub fn parse_samsung_note(
    note: &[u8],
    media_info: Option<&[u8]>,
    page_order: Option<&[u8]>,
    pages: &BTreeMap<String, Vec<u8>>,
) -> Result<SamsungNote, ParseError> {
    let mut reader = Reader::new(note);
    let read = |reader: &mut Reader| -> Result<SamsungNote, ParseError> {
        reader.pos = 14;
        let format_version = reader.u32()?;
        reader.short_string()?;
        reader.u32()?;
        let created = reader.u64()?;
        let modified = reader.u64()?;
        reader.skip(20);

        let title_size = reader.u32()? as i64;
        let title_object = reader.slice(title_size)?;
        let body_size = reader.u32()? as i64;
        let body_object = reader.slice(body_size)?;

        let body = text_object_at(&body_object, 0, format_version, 0, None).map(|(text, _)| text);
        if body.is_none() && body_object.len() > 0 {
            return Err(ParseError::Unreadable);
        }

        let mut drawings: Vec<Vec<SamsungStroke>> = Vec::new();
        let mut unsupported_pages = 0usize;
        for data in ordered_pages(page_order, pages) {
            let page = parse_page(data);
            if !page.strokes.is_empty() {
                drawings.push(page.strokes);
            }
            if page.unsupported {
                unsupported_pages += 1;
            }
        }

        let title = text_object_at(&title_object, 0, format_version, 0, None)
            .map(|(text, _)| js_trim(&text.text_string()).to_string())
            .unwrap_or_default();

        Ok(SamsungNote {
            title,
            body,
            ctime: to_milliseconds(created),
            mtime: to_milliseconds(modified),
            media: media_info.map(parse_media_info).unwrap_or_default(),
            drawings,
            unsupported_pages,
        })
    };
    read(&mut reader)
}

/// A serialized text object: a base record, a shape-base record, and a
/// shape record whose own data begins with a sized TextCommon block.
fn text_object_at(
    reader: &Reader,
    at: i64,
    format_version: u32,
    depth: u32,
    seen_size_at: Option<&mut HashSet<i64>>,
) -> Option<(SamsungText, i64)> {
    let shape = shape_record_at(reader, at)?;
    if shape.mask & SHAPE_HAS_TEXT == 0 {
        return None;
    }

    let size_at = shape.at + shape.own_offset;
    if let Some(seen) = seen_size_at {
        if !seen.insert(size_at) {
            return None;
        }
    }
    let size = reader.u32_at(size_at);
    if size < 0 || size_at + 4 + size > reader.len() as i64 {
        return None;
    }

    let mut block =
        Reader::new(&reader.bytes[size_at as usize + 4..size_at as usize + 4 + size as usize]);
    parse_text_common(&mut block, format_version, depth)
        .ok()
        .and_then(|text| {
            if block.pos != block.len() {
                None
            } else {
                Some((text, size_at + 4 + size))
            }
        })
}

struct ShapeRecord {
    at: i64,
    own_offset: i64,
    mask: i64,
}

fn shape_record_at(reader: &Reader, at: i64) -> Option<ShapeRecord> {
    let base_size = reader.u32_at(at);
    if base_size < 6 || reader.u16_at(at + 4) != RECORD_BASE {
        return None;
    }

    let shape_base_at = at + base_size;
    let shape_base_size = reader.u32_at(shape_base_at);
    if shape_base_size < 6 || reader.u16_at(shape_base_at + 4) != RECORD_SHAPE_BASE {
        return None;
    }

    let shape_at = shape_base_at + shape_base_size;
    if reader.u16_at(shape_at + 4) != RECORD_SHAPE {
        return None;
    }

    let own_offset = reader.u32_at(shape_at + 6);
    let mask = reader.u32_at(shape_at + 13);
    if own_offset < 0 || mask < 0 {
        return None;
    }
    Some(ShapeRecord {
        at: shape_at,
        own_offset,
        mask,
    })
}

fn parse_text_common(
    reader: &mut Reader,
    format_version: u32,
    depth: u32,
) -> ReadResult<SamsungText> {
    let text_units = reader.u32()? as usize;
    let text = utf16_units(reader, text_units)?;

    let mut spans = Vec::new();
    let span_count = reader.u32()?;
    for _ in 0..span_count {
        let record_size = reader.u16()? as i64;
        let mut record = reader.slice(record_size)?;
        let span_type = record.u32()?;
        let start = record.u32()?;
        let end = record.u32()?;
        record.u32()?;
        spans.push(parse_span_value(&mut record, span_type, start, end)?);
    }

    let mut paragraphs = Vec::new();
    let paragraph_count = reader.u32()?;
    for _ in 0..paragraph_count {
        let record_size = reader.u16()? as i64;
        let mut record = reader.slice(record_size)?;
        let record_type = record.u32()?;
        let start = record.u32()?;
        let end = record.u32()?;
        let first = if record.len() as i64 - record.pos as i64 >= 4 {
            record.u32()?
        } else {
            0
        };
        let second = if record.len() as i64 - record.pos as i64 >= 4 {
            record.u32()?
        } else {
            0
        };
        paragraphs.push(SamsungParagraphFormat {
            record_type,
            start,
            end,
            first,
            second,
        });
    }

    reader.skip(16 + 1);
    let sections = reader.u16()?;
    reader.skip(sections as usize * 8);

    let mut objects = Vec::new();
    if format_version >= FORMAT_WITH_OBJECT_SPANS {
        let flags = reader.u32()?;
        reader.u32()?;
        if flags & 1 != 0 {
            let count = reader.u32()?;
            for _ in 0..count {
                let record_size = reader.u32()? as i64;
                let mut record = reader.slice(record_size)?;
                let size = record.u32()? as i64;
                let object_type = record.u32()?;
                let blob = record.slice(size)?;
                let offset = record.u32()? as usize;
                objects.push(parse_object(
                    &blob,
                    object_type,
                    offset,
                    format_version,
                    depth,
                ));
            }
        }
    }

    Ok(SamsungText {
        text,
        spans,
        paragraphs,
        objects,
    })
}

/// The reference decodes the text up front (`reader.utf16(reader.u32())`);
/// this keeps the units so offset math counts UTF-16 code units.
fn utf16_units(reader: &mut Reader, units: usize) -> ReadResult<Vec<u16>> {
    reader.need(units as i64 * 2)?;
    let slice = &reader.bytes[reader.pos..reader.pos + units * 2];
    let raw: Vec<u16> = slice
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    reader.pos += units * 2;
    Ok(raw)
}

fn parse_span_value(
    record: &mut Reader,
    span_type: u32,
    start: u32,
    end: u32,
) -> ReadResult<SamsungSpan> {
    let mut span = SamsungSpan {
        span_type,
        start,
        end,
        value: 0,
        url: None,
    };
    if span_type == SPAN_HIGHLIGHT {
        span.value = record.i32()? as i64;
    } else if span_type == SPAN_LINK {
        record.u32()?;
        record.u32()?;
        let units = if record.len() as i64 - record.pos as i64 >= 4 {
            record.u32()?
        } else {
            0
        };
        if units > 0 && units != 0xFFFF_FFFF {
            span.url = Some(record.utf16(units as usize)?);
        }
    } else if record.pos < record.len() {
        span.value = record.u8()? as i64;
    }
    Ok(span)
}

fn parse_object(
    blob: &Reader,
    object_type: u32,
    offset: usize,
    format_version: u32,
    depth: u32,
) -> SamsungObject {
    if object_type == OBJECT_IMAGE {
        if let Some(bind_id) = image_bind_id(blob) {
            return SamsungObject::Image { offset, bind_id };
        }
    } else if object_type == OBJECT_TABLE && depth < MAX_NESTING {
        let columns = table_column_count(blob);
        let cells = nested_text_objects(blob, format_version, depth + 1);
        if columns > 0 && !cells.is_empty() && cells.len().is_multiple_of(columns as usize) {
            let rows: Vec<Vec<SamsungText>> = cells
                .chunks(columns as usize)
                .map(|chunk| chunk.to_vec())
                .collect();
            return SamsungObject::Table { offset, rows };
        }
    } else if object_type == OBJECT_CODE_BLOCK && depth < MAX_NESTING {
        let nested = nested_text_objects(blob, format_version, depth + 1);
        if let (Some(label), Some(code)) = (nested.first(), nested.get(1)) {
            return SamsungObject::Code {
                offset,
                language: js_trim(&label.text_string()).to_string(),
                code: code.text_string(),
            };
        }
    }
    SamsungObject::Other {
        offset,
        object_type,
    }
}

/// The image's media bind ID, stored in its shape's fill effect.
fn image_bind_id(blob: &Reader) -> Option<u32> {
    let shape = shape_record_at(blob, 0)?;
    if shape.mask & (SHAPE_HAS_FILL | (SHAPE_HAS_FILL - 1)) != SHAPE_HAS_FILL {
        return None;
    }

    let fill_at = shape.at + shape.own_offset;
    if blob.byte_at(fill_at + 4) != Some(FILL_IMAGE) {
        return None;
    }
    let bind_id = blob.u32_at(fill_at + 6);
    if bind_id < 0 {
        None
    } else {
        Some(bind_id as u32)
    }
}

/// The column count leads the own data of the table record that follows
/// the shape record.
fn table_column_count(blob: &Reader) -> i64 {
    let shape = match shape_record_at(blob, 0) {
        Some(shape) => shape,
        None => return 0,
    };

    let table_at = shape.at + blob.u32_at(shape.at);
    if blob.u16_at(table_at + 4) != OBJECT_TABLE as i64 {
        return 0;
    }
    let own = blob.u32_at(table_at + 6);
    if own < 0 {
        0
    } else {
        blob.u32_at(table_at + own).max(0)
    }
}

/// Text objects nested in a table or code block, in the order they're
/// stored.
fn nested_text_objects(blob: &Reader, format_version: u32, depth: u32) -> Vec<SamsungText> {
    let mut found = Vec::new();
    let mut seen_size_at = HashSet::new();
    let container = shape_record_at(blob, 0);
    let mut at = match &container {
        Some(container) => container.at + blob.u32_at(container.at),
        None => 0,
    };
    while at < blob.len() as i64 - 6 {
        match text_object_at(blob, at, format_version, depth, Some(&mut seen_size_at)) {
            Some((text, end)) => {
                found.push(text);
                at = end;
            }
            None => at += 1,
        }
    }
    found
}

fn parse_media_info(data: &[u8]) -> HashMap<u32, String> {
    let mut media = HashMap::new();
    let mut reader = Reader::new(data);
    let read = |reader: &mut Reader, media: &mut HashMap<u32, String>| -> ReadResult<()> {
        reader.u32()?;
        let count = reader.u16()?;
        for _ in 0..count {
            let entry_size = reader.u32()? as i64;
            let mut entry = reader.slice(entry_size)?;
            let bind_id = entry.u32()?;
            let name = entry.short_string()?;
            media.insert(bind_id, name);
        }
        Ok(())
    };
    let _ = read(&mut reader, &mut media);
    media
}

/// Pages in the order `pageIdInfo.dat` lists them, then any it leaves out,
/// by name.
fn ordered_pages<'a>(
    page_order: Option<&[u8]>,
    pages: &'a BTreeMap<String, Vec<u8>>,
) -> Vec<&'a [u8]> {
    let mut order: Vec<String> = Vec::new();
    if let Some(data) = page_order {
        let mut reader = Reader::new(data);
        reader.pos = 32;
        let read = |reader: &mut Reader, order: &mut Vec<String>| -> ReadResult<()> {
            let count = reader.u16()?;
            for _ in 0..count {
                order.push(reader.short_string()?);
                reader.skip(32);
            }
            Ok(())
        };
        let _ = read(&mut reader, &mut order);
    }

    let mut names = order;
    names.extend(pages.keys().cloned());
    let mut seen = HashSet::new();
    names.retain(|name| seen.insert(name.clone()));
    names
        .iter()
        .filter_map(|name| pages.get(name).map(|bytes| bytes.as_slice()))
        .collect()
}

struct ParsedPage {
    strokes: Vec<SamsungStroke>,
    unsupported: bool,
}

/// A page's visible strokes and shapes, stacked by layer number. Anything
/// else on the page, a record that can't be read, or a page marked as
/// drawn on with nothing read, makes the page unsupported.
fn parse_page(data: &[u8]) -> ParsedPage {
    let mut reader = Reader::new(data);
    if reader.len() < 18 {
        return ParsedPage {
            strokes: Vec::new(),
            unsupported: reader.len() > 0,
        };
    }

    let mask = reader.u32_at(14);
    let mut unsupported = mask & PAGE_HAS_PDF != 0;
    let mut decoded = false;
    let mut layers: Vec<(i64, Vec<SamsungStroke>)> = Vec::new();

    let read_layers = |reader: &mut Reader,
                       layers: &mut Vec<(i64, Vec<SamsungStroke>)>,
                       decoded: &mut bool,
                       unsupported: &mut bool|
     -> ReadResult<()> {
        let start = reader.u32_at(0);
        if start < 0 {
            return Err(Eof);
        }
        reader.pos = start as usize;
        let layer_count = reader.u16()?;
        reader.u16()?;
        for _ in 0..layer_count {
            let start = reader.pos as i64;
            let header_size = reader.u32()? as i64;
            let hidden = reader
                .byte_at(start + 9)
                .map(|byte| byte & LAYER_HIDDEN != 0)
                .unwrap_or(false);
            let number = reader.u32_at(start + 12);
            reader.pos = (start + header_size) as usize;

            let mut strokes: Vec<SamsungStroke> = Vec::new();
            let object_count = reader.u32()?;
            for _ in 0..object_count {
                read_page_object(
                    reader,
                    if hidden { None } else { Some(&mut strokes) },
                    0,
                    unsupported,
                    decoded,
                )?;
            }
            reader.skip(32);
            layers.push((number, strokes));
        }
        Ok(())
    };
    if read_layers(&mut reader, &mut layers, &mut decoded, &mut unsupported).is_err() {
        unsupported = true;
    }

    if mask & PAGE_HAS_DRAWING != 0 && !decoded {
        unsupported = true;
    }

    layers.sort_by_key(|a| a.0);
    ParsedPage {
        strokes: layers
            .into_iter()
            .flat_map(|(_, strokes)| strokes)
            .collect(),
        unsupported,
    }
}

#[allow(clippy::too_many_arguments)]
fn read_page_object(
    reader: &mut Reader,
    mut layer: Option<&mut Vec<SamsungStroke>>,
    depth: u32,
    unsupported: &mut bool,
    decoded: &mut bool,
) -> ReadResult<()> {
    let object_type = reader.u8()?;
    let children = reader.u16()?;
    let count = reader.u32()? as i64 - 32;
    if count < 0 {
        return Err(Eof);
    }
    let payload = reader.slice(count)?;
    reader.skip(32);

    // Beyond the depth cap the subtree is abandoned (the stream desyncs,
    // the rest of the layer reads as unsupported) rather than risking a
    // stack overflow on attacker-crafted nesting.
    if depth > MAX_OBJECT_DEPTH {
        *unsupported = true;
        return Ok(());
    }

    if object_type as u32 == PAGE_OBJECT_STROKE || object_type as u32 == PAGE_OBJECT_GROUPED_STROKE
    {
        match parse_stroke_object(&payload) {
            Some(stroke) => {
                *decoded = true;
                if let Some(layer) = layer.as_deref_mut() {
                    layer.push(stroke);
                }
            }
            None => *unsupported = true,
        }
    } else if object_type as u32 == PAGE_OBJECT_SHAPE || object_type as u32 == PAGE_OBJECT_LINE {
        match parse_shape_object(&payload, object_type as u32) {
            Some(lines) => {
                *decoded = true;
                if let Some(layer) = layer.as_deref_mut() {
                    layer.extend(lines);
                }
            }
            None => *unsupported = true,
        }
    } else {
        *unsupported = true;
    }

    for _ in 0..children {
        read_page_object(
            reader,
            layer.as_deref_mut(),
            depth + 1,
            unsupported,
            decoded,
        )?;
    }
    Ok(())
}

/// A stroke object holds a chain of records; the stroke's own record has
/// its points and style.
fn parse_stroke_object(payload: &Reader) -> Option<SamsungStroke> {
    let mut at = 0i64;
    while at + 6 <= payload.len() as i64 {
        let size = payload.u32_at(at);
        if size < 6 || at + size > payload.len() as i64 {
            return None;
        }
        if payload.u16_at(at + 4) == STROKE_RECORD {
            let sub = Reader::new(&payload.bytes[at as usize..(at + size) as usize]);
            return parse_stroke(&sub).ok().flatten();
        }
        at += size;
    }
    None
}

fn parse_stroke(reader: &Reader) -> ReadResult<Option<SamsungStroke>> {
    let mut reader = Reader::new(reader.bytes);
    reader.pos = 6;
    let style_at = reader.u32()? as i64;
    let geometry_len = reader.u8()? as usize;
    let geometry = reader.uint(geometry_len)?;
    let style_len = reader.u8()? as usize;
    let style = reader.uint(style_len)?;
    let count = reader.u16()? as i64;
    if count == 0 || style_at > reader.len() as i64 {
        return Ok(None);
    }

    let points = if geometry & STROKE_COMPACT != 0 {
        compact_points(&mut reader, count)?
    } else {
        let style_offset = style_at - reader.pos as i64;
        match raw_points(
            &mut reader,
            count,
            style_offset,
            geometry & STROKE_HAS_ANGLES != 0,
        )? {
            Some(points) => points,
            None => return Ok(None),
        }
    };
    if points
        .iter()
        .any(|point| !point.x.is_finite() || !point.y.is_finite())
    {
        return Ok(None);
    }

    reader.pos = style_at as usize;
    if style & STROKE_STYLE_ADVANCED != 0 {
        reader.u32()?;
    }
    let color = if style & STROKE_STYLE_COLOR != 0 {
        reader.u32()?
    } else {
        DEFAULT_STROKE_COLOR
    };
    let size = if style & STROKE_STYLE_SIZE != 0 {
        reader.f32()?
    } else {
        DEFAULT_STROKE_SIZE
    };
    if !(size > 0.0 && size.is_finite()) {
        return Ok(None);
    }
    Ok(Some(SamsungStroke {
        points,
        color,
        size,
        kind: StrokeKind::Pen,
    }))
}

/// A shape or line as one stroke per subpath. The shape-base record holds
/// the line width; the shape record holds the path and an empty text,
/// since any shape can hold text. A shape with text, or a path command
/// that isn't known, makes the shape unsupported. No color has been found
/// in the record; Samsung Notes draws the corpus's shapes in black.
fn parse_shape_object(payload: &Reader, page_object_type: u32) -> Option<Vec<SamsungStroke>> {
    let mut width: Option<f32> = None;
    let mut path: Option<Vec<Vec<Point>>> = None;

    let walk = |payload: &Reader,
                width: &mut Option<f32>,
                path: &mut Option<Vec<Vec<Point>>>|
     -> ReadResult<()> {
        let mut at = 0i64;
        while at + 6 <= payload.len() as i64 {
            let size = payload.u32_at(at);
            if size < 6 || at + size > payload.len() as i64 {
                return Err(Eof);
            }
            let record_type = payload.u16_at(at + 4);
            let own = payload.u32_at(at + 6);
            if own < 0 {
                return Err(Eof);
            }

            if record_type == SHAPE_RECORD_SHAPE_BASE {
                *width = payload.f32_at(at + own + 4);
                if width.is_none() {
                    return Err(Eof);
                }
            } else if record_type == SHAPE_RECORD_SHAPE && page_object_type == PAGE_OBJECT_SHAPE {
                if payload.byte_at(at + 10) != Some(1)
                    || payload.byte_at(at + 12) != Some(4)
                    || payload.u32_at(at + SHAPE_PATH_AT - 4) != 0
                {
                    return Err(Eof);
                }
                if payload.u32_at(at + own + 4) != 0 {
                    return Err(Eof);
                }
                let mut record = Reader::new(&payload.bytes[at as usize..(at + size) as usize]);
                record.pos = (SHAPE_PATH_AT + 4) as usize;
                let subpath = match read_path(&mut record)? {
                    Some(path) => path,
                    None => return Err(Eof),
                };
                let declared = record.u32_at(SHAPE_PATH_AT);
                if record.pos as i64 != SHAPE_PATH_AT + 4 + declared {
                    return Err(Eof);
                }
                *path = Some(subpath);
            } else if record_type == SHAPE_RECORD_LINE && page_object_type == PAGE_OBJECT_LINE {
                let mut record = Reader::new(&payload.bytes[at as usize..(at + size) as usize]);
                record.pos = own as usize;
                let subpath = match read_path(&mut record)? {
                    Some(path) => path,
                    None => return Err(Eof),
                };
                if record.pos != record.len() {
                    return Err(Eof);
                }
                *path = Some(subpath);
            }
            at += size;
        }
        Ok(())
    };
    if walk(payload, &mut width, &mut path).is_err() {
        return None;
    }

    let width = width?;
    let path = path?;
    if !(width > 0.0 && width.is_finite()) {
        return None;
    }
    Some(
        path.into_iter()
            .map(|points| SamsungStroke {
                points,
                color: SHAPE_COLOR,
                size: width,
                kind: StrokeKind::Shape,
            })
            .collect(),
    )
}

/// A count, then commands, each a byte followed by its points as pairs of
/// 64-bit floats. Curves are flattened.
fn read_path(reader: &mut Reader) -> ReadResult<Option<Vec<Vec<Point>>>> {
    let mut subpaths: Vec<Vec<Point>> = Vec::new();
    let mut current: Vec<Point> = Vec::new();
    let point = |reader: &mut Reader| -> ReadResult<Point> {
        Ok(Point {
            x: reader.f64()?,
            y: reader.f64()?,
        })
    };

    let count = reader.u32()?;
    for _ in 0..count {
        let command = reader.u8()?;
        if command == PATH_MOVE {
            if !current.is_empty() {
                subpaths.push(std::mem::take(&mut current));
            }
            current.push(point(reader)?);
        } else if command == PATH_LINE && !current.is_empty() {
            current.push(point(reader)?);
        } else if command == PATH_QUADRATIC && !current.is_empty() {
            let from = *current.last().expect("checked non-empty");
            let control = point(reader)?;
            let to = point(reader)?;
            for step in 1..=CURVE_SEGMENTS {
                let t = step as f64 / CURVE_SEGMENTS as f64;
                current.push(Point {
                    x: (1.0 - t) * (1.0 - t) * from.x
                        + 2.0 * (1.0 - t) * t * control.x
                        + t * t * to.x,
                    y: (1.0 - t) * (1.0 - t) * from.y
                        + 2.0 * (1.0 - t) * t * control.y
                        + t * t * to.y,
                });
            }
        } else if command == PATH_CLOSE && !current.is_empty() {
            let first = current[0];
            current.push(first);
        } else {
            return Ok(None);
        }
    }
    if !current.is_empty() {
        subpaths.push(current);
    }

    let all_finite = subpaths
        .iter()
        .flatten()
        .all(|p| p.x.is_finite() && p.y.is_finite());
    if subpaths.is_empty() || !all_finite {
        Ok(None)
    } else {
        Ok(Some(subpaths))
    }
}

/// A start point, then one step per point: a sign bit and a magnitude in
/// 1/32 units.
fn compact_points(reader: &mut Reader, count: i64) -> ReadResult<Vec<Point>> {
    let mut x = reader.f64()?;
    let mut y = reader.f64()?;
    let mut points = vec![Point { x, y }];
    for _ in 1..count {
        x += unpack_step(reader.u16()?);
        y += unpack_step(reader.u16()?);
        points.push(Point { x, y });
    }
    Ok(points)
}

fn unpack_step(word: u16) -> f64 {
    let magnitude = (word & 0x7FFF) as f64 / 32.0;
    if word & 0x8000 != 0 {
        -magnitude
    } else {
        magnitude
    }
}

/// Full coordinates, as 32- or 64-bit floats. Only the size of the
/// stroke's point data tells them apart: per point it also holds a
/// pressure and a time, two angles when flagged, and a 2-byte tail
/// follows.
fn raw_points(
    reader: &mut Reader,
    count: i64,
    available: i64,
    angles: bool,
) -> ReadResult<Option<Vec<Point>>> {
    let rest = count * (8 + if angles { 8 } else { 0 }) + 2;
    let coordinate = if available == count * 8 + rest {
        4
    } else if available == count * 16 + rest {
        8
    } else {
        0
    };
    if coordinate == 0 {
        return Ok(None);
    }

    let mut points = Vec::new();
    for _ in 0..count {
        points.push(if coordinate == 4 {
            Point {
                x: reader.f32()? as f64,
                y: reader.f32()? as f64,
            }
        } else {
            Point {
                x: reader.f64()?,
                y: reader.f64()?,
            }
        });
    }
    Ok(Some(points))
}

/// Every image bind ID a text uses, including those inside table cells,
/// deduplicated in first-appearance order.
pub fn image_bind_ids(source: Option<&SamsungText>) -> Vec<u32> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    collect_bind_ids(source, &mut ids, &mut seen);
    ids
}

fn collect_bind_ids(source: Option<&SamsungText>, ids: &mut Vec<u32>, seen: &mut HashSet<u32>) {
    let Some(source) = source else {
        return;
    };
    for object in &source.objects {
        match object {
            SamsungObject::Image { bind_id, .. } => {
                if seen.insert(*bind_id) {
                    ids.push(*bind_id);
                }
            }
            SamsungObject::Table { rows, .. } => {
                for cell in rows.iter().flatten() {
                    collect_bind_ids(Some(cell), ids, seen);
                }
            }
            _ => {}
        }
    }
}

/// A media file's name without the bind-ID prefix Samsung Notes adds, as
/// in `0@photo.jpg`.
pub fn media_display_name(filename: &str) -> String {
    let stripped = strip_bind_prefix(filename);
    if stripped.is_empty() {
        filename.to_string()
    } else {
        stripped.to_string()
    }
}

fn strip_bind_prefix(filename: &str) -> &str {
    let digits = filename
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit())
        .last()
        .map(|(idx, c)| idx + c.len_utf8());
    match digits {
        Some(after_digits) if filename[after_digits..].starts_with('@') => {
            &filename[after_digits + 1..]
        }
        _ => filename,
    }
}

/// Trim like the reference's `String.prototype.trim` (which treats
/// `\u{FEFF}` as whitespace, unlike Rust's default).
pub(crate) fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

pub(crate) fn is_js_space(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\n' | '\u{B}' | '\u{C}' | '\r' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

#[cfg(test)]
mod hostile_parse_tests {
    use super::*;

    #[test]
    fn stroke_with_wide_uint_length_does_not_overflow_shift() {
        let valid_bytes = vec![0u8; 6 + 4 + 1 + 8 + 1 + 2 + 4];
        let mut r = Reader::new(&valid_bytes);
        r.pos = 11;
        assert!(r.uint(8).is_ok(), "count=8 fits in u64");

        for count in [9usize, 255] {
            let mut bytes = vec![0u8; 6 + 4 + 1 + count + 1 + 2 + 4];
            bytes[10] = count as u8;
            let mut r = Reader::new(&bytes);
            assert!(parse_stroke(&r).is_err(), "count={count} must error");
            r.pos = 11;
            assert!(r.uint(count).is_err(), "uint({count}) must error");
        }
    }
}
