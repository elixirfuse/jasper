//! Decoded shapes for the Apple Notes protobufs, read with
//! [`PbReader`](crate::protobuf_lite::PbReader).
//!
//! The reference importer drives protobufjs from a hand-written descriptor;
//! the field numbers below are ported from that descriptor verbatim (the
//! `ciofecaforensics` schema: `Document`/`Note`/`AttributeRun` for note
//! bodies, `MergableDataProto` for tables and scans). Unknown fields are
//! skipped, and every read is bounds-checked by the shared decoder.

use crate::error::Result;
use crate::protobuf_lite::{PbReader, WIRE_LEN, WIRE_VARINT};

/// Style types for a paragraph (`ParagraphStyle.styleType`).
pub mod style_type {
    pub const TITLE: i32 = 0;
    pub const HEADING: i32 = 1;
    pub const SUBHEADING: i32 = 2;
    pub const MONOSPACED: i32 = 4;
    pub const DOTTED_LIST: i32 = 100;
    pub const DASHED_LIST: i32 = 101;
    pub const NUMBERED_LIST: i32 = 102;
    pub const CHECKBOX: i32 = 103;
    /// Descriptor default for an absent styleType.
    pub const DEFAULT: i32 = -1;
}

/// Font weights (`AttributeRun.fontWeight`).
pub mod font_weight {
    pub const REGULAR: i32 = 0;
    pub const BOLD: i32 = 1;
    pub const ITALIC: i32 = 2;
    pub const BOLD_ITALIC: i32 = 3;
}

/// Baseline shifts (`AttributeRun.superscript`).
pub mod baseline {
    pub const SUB: i32 = -1;
    pub const SUPER: i32 = 1;
}

/// Highlight colors (`AttributeRun.emphasisColor`).
pub mod emphasis_color {
    #[allow(dead_code)] // emphasis-color parity table
    pub const PURPLE: i32 = 1;
    #[allow(dead_code)]
    pub const PINK: i32 = 2;
    #[allow(dead_code)]
    pub const ORANGE: i32 = 3;
    #[allow(dead_code)]
    pub const MINT: i32 = 4;
    #[allow(dead_code)]
    pub const BLUE: i32 = 5;
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Document {
    pub version: Option<i32>,
    pub note: Option<Note>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Note {
    pub note_text: String,
    pub attribute_runs: Vec<AttributeRun>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttributeRun {
    pub length: i32,
    pub paragraph_style: Option<ParagraphStyle>,
    pub font: Option<Font>,
    /// Scalar fields decode to 0 when absent, matching the reference
    /// runtime's default handling (which is what its comparisons rely on).
    pub font_weight: i32,
    pub underlined: i32,
    pub strikethrough: i32,
    pub superscript: i32,
    pub link: Option<String>,
    pub color: Option<Color>,
    pub emphasis_color: i32,
    pub attachment_info: Option<AttachmentInfo>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParagraphStyle {
    /// Absent styleType decodes to the descriptor default (-1); the other
    /// scalars decode to 0 when absent.
    pub style_type: i32,
    pub alignment: i32,
    pub indent_amount: i32,
    pub checklist: Option<Checklist>,
    pub blockquote: i32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Checklist {
    pub uuid: Option<Vec<u8>>,
    pub done: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Font {
    pub font_name: Option<String>,
    pub point_size: Option<f32>,
    pub font_hints: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Color {
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub alpha: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttachmentInfo {
    pub attachment_identifier: String,
    pub type_uti: String,
}

// --- Table / scan mergeable data ---

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MergableDataProto {
    pub mergable_data_object: Option<MergableDataObject>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MergableDataObject {
    pub data: Option<MergeableDataObjectData>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MergeableDataObjectData {
    pub entries: Vec<MergeableDataObjectEntry>,
    pub key_items: Vec<String>,
    pub type_items: Vec<String>,
    pub uuid_items: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MergeableDataObjectEntry {
    pub note: Option<Note>,
    pub dictionary: Option<Dictionary>,
    pub ordered_set: Option<OrderedSet>,
    pub custom_map: Option<MergeableDataObjectMap>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dictionary {
    pub elements: Vec<DictionaryElement>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DictionaryElement {
    pub key: Option<ObjectId>,
    pub value: Option<ObjectId>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ObjectId {
    pub unsigned_integer_value: Option<u64>,
    pub string_value: Option<String>,
    pub object_index: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MergeableDataObjectMap {
    pub kind: Option<i32>,
    pub map_entries: Vec<MapEntry>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MapEntry {
    pub key: Option<i32>,
    pub value: Option<ObjectId>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OrderedSet {
    pub ordering: Option<OrderedSetOrdering>,
    pub elements: Option<Dictionary>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OrderedSetOrdering {
    pub array: Option<OrderedSetOrderingArray>,
    pub contents: Option<Dictionary>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OrderedSetOrderingArray {
    pub attachments: Vec<OrderedSetOrderingArrayAttachment>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OrderedSetOrderingArrayAttachment {
    pub index: Option<i32>,
    pub uuid: Option<Vec<u8>>,
}

// --- Wire helpers ---

fn read_i32(r: &mut PbReader<'_>) -> Result<i32> {
    Ok(r.varint()? as i64 as i32)
}

fn read_message<T>(
    r: &mut PbReader<'_>,
    parse: impl Fn(&mut PbReader<'_>) -> Result<T>,
) -> Result<T> {
    let mut sub = r.sub()?;
    parse(&mut sub)
}

fn message_field<T: Default>(
    r: &mut PbReader<'_>,
    wire: u8,
    parse: impl Fn(&mut PbReader<'_>) -> Result<T>,
) -> Result<Option<T>> {
    if wire != WIRE_LEN {
        r.skip(wire)?;
        return Ok(None);
    }
    Ok(Some(read_message(r, parse)?))
}

// --- Document / Note / AttributeRun ---

/// Decode a gzipped `ciofecaforensics.Document` note blob.
pub fn decode_document(bytes: &[u8]) -> Result<Document> {
    let raw = super::gzip::decompress(bytes)?;
    let mut r = PbReader::new(&raw);
    let mut doc = Document::default();
    while !r.at_end() {
        let head = r.next_field()?;
        match (head.field, head.wire) {
            (2, WIRE_VARINT) => doc.version = Some(read_i32(&mut r)?),
            (2, _) => r.skip(head.wire)?,
            (3, WIRE_LEN) => doc.note = Some(read_message(&mut r, parse_note)?),
            (_, _) => r.skip(head.wire)?,
        }
    }
    Ok(doc)
}

fn parse_note(r: &mut PbReader<'_>) -> Result<Note> {
    let mut note = Note::default();
    while !r.at_end() {
        let head = r.next_field()?;
        match (head.field, head.wire) {
            (2, WIRE_LEN) => note.note_text = r.string()?,
            (5, WIRE_LEN) => note
                .attribute_runs
                .push(read_message(r, parse_attribute_run)?),
            _ => r.skip(head.wire)?,
        }
    }
    Ok(note)
}

fn parse_attribute_run(r: &mut PbReader<'_>) -> Result<AttributeRun> {
    let mut run = AttributeRun::default();
    while !r.at_end() {
        let head = r.next_field()?;
        match (head.field, head.wire) {
            (1, WIRE_VARINT) => run.length = read_i32(r)?,
            (2, WIRE_LEN) => {
                run.paragraph_style = message_field(r, head.wire, parse_paragraph_style)?;
            }
            (3, WIRE_LEN) => run.font = message_field(r, head.wire, parse_font)?,
            (5, WIRE_VARINT) => run.font_weight = read_i32(r)?,
            (6, WIRE_VARINT) => run.underlined = read_i32(r)?,
            (7, WIRE_VARINT) => run.strikethrough = read_i32(r)?,
            (8, WIRE_VARINT) => run.superscript = read_i32(r)?,
            (9, WIRE_LEN) => run.link = Some(r.string()?),
            (10, WIRE_LEN) => run.color = message_field(r, head.wire, parse_color)?,
            (12, WIRE_LEN) => {
                run.attachment_info = message_field(r, head.wire, parse_attachment_info)?;
            }
            (14, WIRE_VARINT) => run.emphasis_color = read_i32(r)?,
            _ => r.skip(head.wire)?,
        }
    }
    Ok(run)
}

fn parse_paragraph_style(r: &mut PbReader<'_>) -> Result<ParagraphStyle> {
    let mut style = ParagraphStyle {
        style_type: style_type::DEFAULT,
        ..Default::default()
    };
    while !r.at_end() {
        let head = r.next_field()?;
        match (head.field, head.wire) {
            (1, WIRE_VARINT) => style.style_type = read_i32(r)?,
            (2, WIRE_VARINT) => style.alignment = read_i32(r)?,
            (4, WIRE_VARINT) => style.indent_amount = read_i32(r)?,
            (5, WIRE_LEN) => style.checklist = message_field(r, head.wire, parse_checklist)?,
            (8, WIRE_VARINT) => style.blockquote = read_i32(r)?,
            _ => r.skip(head.wire)?,
        }
    }
    Ok(style)
}

fn parse_checklist(r: &mut PbReader<'_>) -> Result<Checklist> {
    let mut checklist = Checklist::default();
    while !r.at_end() {
        let head = r.next_field()?;
        match (head.field, head.wire) {
            (1, WIRE_LEN) => checklist.uuid = Some(r.bytes()?.to_vec()),
            (2, WIRE_VARINT) => checklist.done = Some(read_i32(r)?),
            _ => r.skip(head.wire)?,
        }
    }
    Ok(checklist)
}

fn parse_font(r: &mut PbReader<'_>) -> Result<Font> {
    let mut font = Font::default();
    while !r.at_end() {
        let head = r.next_field()?;
        match (head.field, head.wire) {
            (1, WIRE_LEN) => font.font_name = Some(r.string()?),
            (2, 5) => font.point_size = Some(f32::from_bits(r.fixed32()?)),
            (3, WIRE_VARINT) => font.font_hints = Some(read_i32(r)?),
            _ => r.skip(head.wire)?,
        }
    }
    Ok(font)
}

fn parse_color(r: &mut PbReader<'_>) -> Result<Color> {
    let mut color = Color::default();
    while !r.at_end() {
        let head = r.next_field()?;
        let (field, wire) = (head.field, head.wire);
        if (1..=4).contains(&field) && wire == 5 {
            let value = f32::from_bits(r.fixed32()?);
            match field {
                1 => color.red = value,
                2 => color.green = value,
                3 => color.blue = value,
                _ => color.alpha = value,
            }
        } else {
            r.skip(wire)?;
        }
    }
    Ok(color)
}

fn parse_attachment_info(r: &mut PbReader<'_>) -> Result<AttachmentInfo> {
    let mut info = AttachmentInfo::default();
    while !r.at_end() {
        let head = r.next_field()?;
        match (head.field, head.wire) {
            (1, WIRE_LEN) => info.attachment_identifier = r.string()?,
            (2, WIRE_LEN) => info.type_uti = r.string()?,
            _ => r.skip(head.wire)?,
        }
    }
    Ok(info)
}

// --- MergableDataProto (tables, scans) ---

/// Decode a gzipped `MergableDataProto` blob (table or scan data).
pub fn decode_mergable_data(bytes: &[u8]) -> Result<MergableDataProto> {
    let raw = super::gzip::decompress(bytes)?;
    let mut r = PbReader::new(&raw);
    let mut proto = MergableDataProto::default();
    while !r.at_end() {
        let head = r.next_field()?;
        if head.field == 2 && head.wire == WIRE_LEN {
            proto.mergable_data_object = Some(read_message(&mut r, parse_mergable_data_object)?);
        } else {
            r.skip(head.wire)?;
        }
    }
    Ok(proto)
}

fn parse_mergable_data_object(r: &mut PbReader<'_>) -> Result<MergableDataObject> {
    let mut object = MergableDataObject::default();
    while !r.at_end() {
        let head = r.next_field()?;
        if head.field == 3 && head.wire == WIRE_LEN {
            object.data = Some(read_message(r, parse_data)?);
        } else {
            r.skip(head.wire)?;
        }
    }
    Ok(object)
}

fn parse_data(r: &mut PbReader<'_>) -> Result<MergeableDataObjectData> {
    let mut data = MergeableDataObjectData::default();
    while !r.at_end() {
        let head = r.next_field()?;
        match (head.field, head.wire) {
            (3, WIRE_LEN) => data.entries.push(read_message(r, parse_entry)?),
            (4, WIRE_LEN) => data.key_items.push(r.string()?),
            (5, WIRE_LEN) => data.type_items.push(r.string()?),
            (6, WIRE_LEN) => data.uuid_items.push(r.bytes()?.to_vec()),
            _ => r.skip(head.wire)?,
        }
    }
    Ok(data)
}

fn parse_entry(r: &mut PbReader<'_>) -> Result<MergeableDataObjectEntry> {
    let mut entry = MergeableDataObjectEntry::default();
    while !r.at_end() {
        let head = r.next_field()?;
        match (head.field, head.wire) {
            (6, WIRE_LEN) => entry.dictionary = message_field(r, head.wire, parse_dictionary)?,
            (10, WIRE_LEN) => entry.note = message_field(r, head.wire, parse_note)?,
            (13, WIRE_LEN) => {
                entry.custom_map = message_field(r, head.wire, parse_custom_map)?;
            }
            (16, WIRE_LEN) => entry.ordered_set = message_field(r, head.wire, parse_ordered_set)?,
            _ => r.skip(head.wire)?,
        }
    }
    Ok(entry)
}

fn parse_dictionary(r: &mut PbReader<'_>) -> Result<Dictionary> {
    let mut dictionary = Dictionary::default();
    while !r.at_end() {
        let head = r.next_field()?;
        if head.field == 1 && head.wire == WIRE_LEN {
            dictionary.elements.push(read_message(r, |r| {
                let mut element = DictionaryElement::default();
                while !r.at_end() {
                    let head = r.next_field()?;
                    match (head.field, head.wire) {
                        (1, WIRE_LEN) => {
                            element.key = message_field(r, head.wire, parse_object_id)?
                        }
                        (2, WIRE_LEN) => {
                            element.value = message_field(r, head.wire, parse_object_id)?;
                        }
                        _ => r.skip(head.wire)?,
                    }
                }
                Ok(element)
            })?);
        } else {
            r.skip(head.wire)?;
        }
    }
    Ok(dictionary)
}

fn parse_object_id(r: &mut PbReader<'_>) -> Result<ObjectId> {
    let mut id = ObjectId::default();
    while !r.at_end() {
        let head = r.next_field()?;
        match (head.field, head.wire) {
            (2, WIRE_VARINT) => id.unsigned_integer_value = Some(r.varint()?),
            (4, WIRE_LEN) => id.string_value = Some(r.string()?),
            (6, WIRE_VARINT) => id.object_index = Some(read_i32(r)?),
            _ => r.skip(head.wire)?,
        }
    }
    Ok(id)
}

fn parse_custom_map(r: &mut PbReader<'_>) -> Result<MergeableDataObjectMap> {
    let mut map = MergeableDataObjectMap::default();
    while !r.at_end() {
        let head = r.next_field()?;
        match (head.field, head.wire) {
            (1, WIRE_VARINT) => map.kind = Some(read_i32(r)?),
            (3, WIRE_LEN) => map.map_entries.push(read_message(r, |r| {
                let mut entry = MapEntry::default();
                while !r.at_end() {
                    let head = r.next_field()?;
                    match (head.field, head.wire) {
                        (1, WIRE_VARINT) => entry.key = Some(read_i32(r)?),
                        (2, WIRE_LEN) => {
                            entry.value = message_field(r, head.wire, parse_object_id)?
                        }
                        _ => r.skip(head.wire)?,
                    }
                }
                Ok(entry)
            })?),
            _ => r.skip(head.wire)?,
        }
    }
    Ok(map)
}

fn parse_ordered_set(r: &mut PbReader<'_>) -> Result<OrderedSet> {
    let mut set = OrderedSet::default();
    while !r.at_end() {
        let head = r.next_field()?;
        match (head.field, head.wire) {
            (1, WIRE_LEN) => {
                set.ordering = message_field(r, head.wire, |r| {
                    let mut ordering = OrderedSetOrdering::default();
                    while !r.at_end() {
                        let head = r.next_field()?;
                        match (head.field, head.wire) {
                            (1, WIRE_LEN) => {
                                ordering.array = message_field(r, head.wire, |r| {
                                    let mut array = OrderedSetOrderingArray::default();
                                    while !r.at_end() {
                                        let head = r.next_field()?;
                                        if head.field == 2 && head.wire == WIRE_LEN {
                                            array.attachments.push(read_message(r, |r| {
                                                let mut a =
                                                    OrderedSetOrderingArrayAttachment::default();
                                                while !r.at_end() {
                                                    let head = r.next_field()?;
                                                    match (head.field, head.wire) {
                                                        (1, WIRE_VARINT) => {
                                                            a.index = Some(read_i32(r)?)
                                                        }
                                                        (2, WIRE_LEN) => {
                                                            a.uuid = Some(r.bytes()?.to_vec())
                                                        }
                                                        _ => r.skip(head.wire)?,
                                                    }
                                                }
                                                Ok(a)
                                            })?);
                                        } else {
                                            r.skip(head.wire)?;
                                        }
                                    }
                                    Ok(array)
                                })?;
                            }
                            (2, WIRE_LEN) => {
                                ordering.contents = message_field(r, head.wire, parse_dictionary)?;
                            }
                            _ => r.skip(head.wire)?,
                        }
                    }
                    Ok(ordering)
                })?;
            }
            (2, WIRE_LEN) => set.elements = message_field(r, head.wire, parse_dictionary)?,
            _ => r.skip(head.wire)?,
        }
    }
    Ok(set)
}

#[cfg(test)]
mod tests {
    use super::super::gzip::deflate_stored;
    use super::*;

    fn varint(mut v: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
        out
    }

    fn key(field: u32, wire: u8) -> Vec<u8> {
        varint(((field as u64) << 3) | wire as u64)
    }

    fn len_field(field: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = key(field, WIRE_LEN);
        out.extend(varint(payload.len() as u64));
        out.extend_from_slice(payload);
        out
    }

    fn i32_field(field: u32, value: i32) -> Vec<u8> {
        let mut out = key(field, WIRE_VARINT);
        out.extend(varint(value as i64 as u64));
        out
    }

    fn string_field(field: u32, s: &str) -> Vec<u8> {
        len_field(field, s.as_bytes())
    }

    /// A minimal Document: version 1, note "Hi\n" with one bold run.
    fn sample_document() -> Vec<u8> {
        let run = {
            let mut run = i32_field(1, 3); // length
            run.extend(i32_field(5, 1)); // fontWeight bold
            run
        };
        let note = {
            let mut note = string_field(2, "Hi\n");
            note.extend(len_field(5, &run));
            note
        };
        let mut doc = i32_field(2, 1); // version
        doc.extend(len_field(3, &note));
        doc
    }

    #[test]
    fn decodes_document() {
        let blob = super::super::gzip::gzip_container(
            &deflate_stored(&sample_document()),
            &sample_document(),
        );
        let doc = decode_document(&blob).unwrap();
        assert_eq!(doc.version, Some(1));
        let note = doc.note.unwrap();
        assert_eq!(note.note_text, "Hi\n");
        assert_eq!(note.attribute_runs.len(), 1);
        assert_eq!(note.attribute_runs[0].length, 3);
        assert_eq!(note.attribute_runs[0].font_weight, 1);
    }

    #[test]
    fn decodes_negative_style_types() {
        let mut style = i32_field(1, -1); // styleType default marker
        style.extend(i32_field(4, 2)); // indentAmount
        let run = {
            let mut run = i32_field(1, 1);
            run.extend(len_field(2, &style));
            run
        };
        let note = {
            let mut n = string_field(2, "x");
            n.extend(len_field(5, &run));
            n
        };
        let blob = super::super::gzip::gzip_container(
            &deflate_stored(&len_field(3, &note)),
            &len_field(3, &note),
        );
        let doc = decode_document(&blob).unwrap();
        let run = doc.note.unwrap().attribute_runs.remove(0);
        let style = run.paragraph_style.unwrap();
        assert_eq!(style.style_type, -1);
        assert_eq!(style.indent_amount, 2);
    }

    #[test]
    fn skips_unknown_fields() {
        let mut buf = key(9, 5); // unknown fixed32
        buf.extend_from_slice(&[1, 2, 3, 4]);
        buf.extend(sample_document());
        let blob = super::super::gzip::gzip_container(&deflate_stored(&buf), &buf);
        assert!(decode_document(&blob).is_ok());
    }

    #[test]
    fn rejects_corrupt_input() {
        // Valid gzip wrapper, garbage payload: the step budget/bounds error.
        let gz = super::super::gzip::gzip_container(&[0xff, 0xff, 0xff], &[1, 2, 3]);
        assert!(decode_document(&gz).is_err());
    }
}
