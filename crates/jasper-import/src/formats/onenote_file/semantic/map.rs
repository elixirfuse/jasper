//! Maps object spaces to importable content (port of `map.ts`).

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

use super::super::errors::{OneNoteError, OrResult};
use super::super::onestore::binary::read_uint32;
use super::super::onestore::file_header::ExtendedGuid;
use super::super::onestore::objects::{key_of, RevisionStoreObject};
use super::super::onestore::options::ReaderOptions;
use super::super::onestore::property_set::PropertySet;
use super::super::onestore::revision_store::RevisionStore;
use super::content::{
    Element, EmbeddedFile, Image, Ink, InkStroke, ListInfo, Outline, Page, Paragraph, Section,
    Table, TableCell, TableRow, Tag, TextRun,
};
use super::ink::{
    decode_dimensions, decode_ink_color, decode_packet_values, decode_recognition_alternatives,
    decode_signed_vector, index_of_dimension, ink_dimension_id, NATIVE_UNITS_PER_HALF_INCH,
};
use super::object_space::{space_key, MaterializedObjectSpace, ObjectSpaceMaterializer};
use super::properties::{
    find_property, read_boolean, read_data, read_file_time, read_float, read_references,
    read_single_byte_string, read_string, read_time32, read_uint32_array, read_uint32_property,
};
use super::schema::{jcid, property};
use std::collections::{HashMap, HashSet};

pub fn map_section(store: &RevisionStore, options: &ReaderOptions) -> OrResult<Section> {
    let mut materializer = ObjectSpaceMaterializer::new(store);
    let section_space = materializer
        .find_current_space_by_root_jcid(jcid::SECTION_NODE)
        .ok_or_else(|| {
            OneNoteError::new(
                "ONENOTE_SECTION_OBJECT_SPACE",
                "No current section object space could be materialized.",
            )
        })?;

    let mut section = Section {
        name: String::new(),
        color_argb: None,
        pages: Vec::new(),
    };
    let metadata = section_space.get_root(2);

    if metadata.map(|metadata| metadata.jcid) == Some(jcid::SECTION_METADATA) {
        section.name = read_string(metadata, property::SECTION_DISPLAY_NAME).unwrap_or_default();
        section.color_argb = read_uint32_property(metadata, property::NOTEBOOK_COLOR);
    }

    let section_root = section_space.get_root(1);
    let section_root = match section_root {
        Some(root) if root.jcid == jcid::SECTION_NODE => root,
        _ => {
            return Err(OneNoteError::new(
                "ONENOTE_SECTION_ROOT",
                "The current root object space does not resolve to a section node.",
            ));
        }
    };

    let mut visited_pages = HashSet::new();
    let mut visited_series = HashSet::new();
    let budget = MapBudget::default();
    for page_series_id in read_references(Some(section_root), property::ELEMENT_CHILD_NODES) {
        if !visited_series.insert(key_of(&page_series_id)) {
            continue;
        }
        let page_series = section_space.get_object(&page_series_id);
        let Some(page_series) = page_series.filter(|item| item.jcid == jcid::PAGE_SERIES_NODE)
        else {
            continue;
        };

        for object_space_id in
            read_references(Some(page_series), property::CHILD_GRAPH_SPACE_ELEMENT_NODES)
        {
            if let Some(page) = map_page(
                &mut materializer,
                &object_space_id,
                options,
                &mut visited_pages,
                &budget,
            )? {
                section.pages.push(page);
            }
        }
    }

    Ok(section)
}

fn map_page(
    materializer: &mut ObjectSpaceMaterializer<'_>,
    object_space_id: &ExtendedGuid,
    options: &ReaderOptions,
    visited_pages: &mut HashSet<String>,
    budget: &MapBudget,
) -> OrResult<Option<Page>> {
    let key = space_key(object_space_id, None);
    if visited_pages.contains(&key) || visited_pages.len() >= options.max_page_graph_nodes {
        return Ok(None);
    }
    visited_pages.insert(key);

    let Some(space) = materializer.try_get_space(object_space_id, None) else {
        return Ok(None);
    };

    let manifest = space.get_root(1);
    let Some(manifest) = manifest.filter(|manifest| manifest.jcid == jcid::PAGE_MANIFEST_NODE)
    else {
        return Ok(None);
    };

    let metadata = space.get_root(2);
    let revision_metadata = space.get_root(4);

    let mut page_node: Option<&RevisionStoreObject> = None;
    for child_id in read_references(Some(manifest), property::CONTENT_CHILD_NODES) {
        let candidate = space.get_object(&child_id);
        if candidate.map(|candidate| candidate.jcid) == Some(jcid::PAGE_NODE) {
            page_node = candidate;
            break;
        }
    }
    let Some(page_node) = page_node else {
        return Ok(None);
    };

    let mut page = Page {
        id: key_of(object_space_id),
        title: read_string(metadata, property::CACHED_TITLE_STRING)
            .or_else(|| read_string(Some(page_node), property::CACHED_TITLE_STRING_FROM_PAGE))
            .unwrap_or_default(),
        level: read_uint32_property(metadata, property::PAGE_LEVEL)
            .unwrap_or(1)
            .saturating_sub(1),
        created_utc: read_file_time(metadata, property::TOPOLOGY_CREATION_TIMESTAMP),
        last_modified_utc: read_file_time(revision_metadata, property::LAST_MODIFIED_TIMESTAMP)
            .or_else(|| read_time32(Some(page_node), property::LAST_MODIFIED_TIME)),
        is_conflict_page: read_boolean(metadata, property::IS_CONFLICT_PAGE).unwrap_or_else(|| {
            metadata.map(|metadata| metadata.jcid) == Some(jcid::CONFLICT_PAGE_METADATA)
        }),
        is_deleted: read_data(metadata, property::IS_DELETED_GRAPH_SPACE_CONTENT).is_some(),
        outlines: Vec::new(),
        direct_content: Vec::new(),
    };

    let context = MapContext {
        space: &space,
        materializer: &*materializer,
        options,
        recognition: &collect_recognition(&space, page_node),
        budget,
    };

    for child_id in read_references(Some(page_node), property::ELEMENT_CHILD_NODES) {
        let mut path = HashSet::new();
        match build_element(&context, &child_id, 0, &mut path)? {
            Some(Element::Outline(outline)) => page.outlines.push(outline),
            Some(element) => page.direct_content.push(element),
            None => {}
        }
    }

    if page.title.trim().is_empty() {
        for title_id in read_references(Some(page_node), property::STRUCTURE_ELEMENT_CHILD_NODES) {
            let title = space.get_object(&title_id);
            let Some(title) = title.filter(|title| title.jcid == jcid::TITLE_NODE) else {
                continue;
            };

            let mut parts: Vec<String> = Vec::new();
            for child_id in read_references(Some(title), property::ELEMENT_CHILD_NODES) {
                let mut path = HashSet::new();
                if let Some(element) = build_element(&context, &child_id, 0, &mut path)? {
                    collect_text(&element, &mut parts);
                }
            }
            page.title = parts
                .iter()
                .filter(|part| !part.trim().is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(" ")
                .trim()
                .to_string();
        }
    }

    Ok(Some(page))
}

struct MapContext<'a> {
    space: &'a MaterializedObjectSpace<'a>,
    #[allow(dead_code)]
    materializer: &'a ObjectSpaceMaterializer<'a>,
    options: &'a ReaderOptions,
    recognition: &'a HashMap<String, std::rc::Rc<str>>,
    budget: &'a MapBudget,
}

const MAX_TEXT_BYTES: usize = 128 << 20;
const MAX_TABLE_CELLS: usize = 100_000;
const MAX_RECOGNITION_BYTES: usize = 16 << 20;

/// Section-wide mapping budgets. The cycle check in `build_element` only
/// covers the current path, so an object graph that lists one subtree
/// twice per level is a DAG that expands exponentially, and one asset
/// object referenced many times is copied once per reference. A whole
/// section is held in memory before conversion, so both are counted per
/// section rather than per page.
#[derive(Default)]
struct MapBudget {
    elements: std::cell::Cell<u64>,
    asset_bytes: std::cell::Cell<u64>,
    text_bytes: std::cell::Cell<usize>,
    ink_points: std::cell::Cell<usize>,
}

impl MapBudget {
    fn admit_element(&self, options: &ReaderOptions) -> OrResult<()> {
        let visited = self.elements.get() + 1;
        if visited > options.max_objects {
            return Err(OneNoteError::new(
                "ONENOTE_PAGE_GRAPH_LIMIT",
                "The page content graph expands beyond the configured element limit.",
            ));
        }
        self.elements.set(visited);
        Ok(())
    }

    fn admit_text(&self, bytes: usize) -> bool {
        let Some(total) = self.text_bytes.get().checked_add(bytes) else {
            return false;
        };
        if total > MAX_TEXT_BYTES {
            return false;
        }
        self.text_bytes.set(total);
        true
    }

    fn admit_ink_points(&self, points: usize, options: &ReaderOptions) -> bool {
        let Some(total) = self.ink_points.get().checked_add(points) else {
            return false;
        };
        if total > options.max_ink_points {
            return false;
        }
        self.ink_points.set(total);
        true
    }

    /// Admits one asset copy, or answers `None` once the section has
    /// materialized `max_total_asset_bytes` (the asset is then reported as
    /// having no bytes, like any other missing payload).
    fn admit_asset(&self, data: Option<&[u8]>, options: &ReaderOptions) -> Option<Vec<u8>> {
        let data = data?;
        let total = self.asset_bytes.get().checked_add(data.len() as u64)?;
        if total > options.max_total_asset_bytes {
            return None;
        }
        self.asset_bytes.set(total);
        Some(data.to_vec())
    }
}

fn build_element(
    context: &MapContext<'_>,
    id: &ExtendedGuid,
    depth: u32,
    path: &mut HashSet<String>,
) -> OrResult<Option<Element>> {
    let path_key = key_of(id);
    if depth >= context.options.max_property_set_depth || path.contains(&path_key) {
        return Ok(None);
    }
    // A section never legitimately maps more elements than its store may
    // declare objects; past that the graph is re-expanding shared nodes.
    context.budget.admit_element(context.options)?;
    path.insert(path_key.clone());

    let result = build_element_inner(context, id, depth, path);
    path.remove(&path_key);
    result
}

fn build_element_inner(
    context: &MapContext<'_>,
    id: &ExtendedGuid,
    depth: u32,
    path: &mut HashSet<String>,
) -> OrResult<Option<Element>> {
    let Some(item) = context.space.get_object(id) else {
        return Ok(None);
    };

    match item.jcid {
        jcid::OUTLINE_NODE | jcid::OUTLINE_GROUP => {
            let mut outline = Outline {
                children: Vec::new(),
                list: None,
            };
            for child_id in read_references(Some(item), property::ELEMENT_CHILD_NODES) {
                if let Some(child) = build_element(context, &child_id, depth + 1, path)? {
                    outline.children.push(child);
                }
            }
            Ok(Some(Element::Outline(outline)))
        }

        jcid::OUTLINE_ELEMENT_NODE => Ok(Some(build_outline_element(context, item, depth, path)?)),

        jcid::RICH_TEXT_NODE => {
            let paragraph = build_paragraph(context.space, item);
            let bytes: usize = paragraph.runs.iter().map(|r| r.text.len()).sum();
            if !context.budget.admit_text(bytes) {
                return Err(OneNoteError::new(
                    "ONENOTE_PAGE_GRAPH_LIMIT",
                    "The page text exceeds the configured section text limit.",
                ));
            }
            Ok(Some(Element::Paragraph(paragraph)))
        }

        jcid::IMAGE_NODE => Ok(Some(Element::Image(build_image(context, item)))),

        jcid::EMBEDDED_FILE_NODE => Ok(Some(Element::EmbeddedFile(build_embedded_file(
            context, item,
        )))),

        jcid::TABLE_NODE => Ok(Some(Element::Table(build_table(
            context, item, depth, path,
        )?))),

        jcid::INK_CONTAINER => Ok(build_ink(context, item)?.map(Element::Ink)),

        _ => Ok(None),
    }
}

fn build_outline_element(
    context: &MapContext<'_>,
    item: &RevisionStoreObject,
    depth: u32,
    path: &mut HashSet<String>,
) -> OrResult<Element> {
    let mut primary: Option<Element> = None;
    for content_id in read_references(Some(item), property::CONTENT_CHILD_NODES) {
        primary = build_element(context, &content_id, depth + 1, path)?;
        if primary.is_some() {
            break;
        }
    }

    let list = build_list_info(context.space, item);
    let mut children: Vec<Element> = Vec::new();
    for child_id in read_references(Some(item), property::ELEMENT_CHILD_NODES) {
        if let Some(child) = build_element(context, &child_id, depth + 1, path)? {
            children.push(child);
        }
    }

    let tags = build_tags(context.space, item);

    match primary {
        Some(Element::Paragraph(mut paragraph)) => {
            paragraph.list = list;
            if paragraph.tags.is_none() {
                paragraph.tags = tags;
            }
            paragraph.children.extend(children);
            Ok(Element::Paragraph(paragraph))
        }
        Some(primary) => {
            let mut nested = vec![primary];
            nested.extend(children);
            Ok(Element::Outline(Outline {
                children: nested,
                list,
            }))
        }
        None => Ok(Element::Paragraph(Paragraph {
            runs: Vec::new(),
            children,
            list,
            style_id: None,
            tags: None,
        })),
    }
}

fn build_paragraph(space: &MaterializedObjectSpace<'_>, item: &RevisionStoreObject) -> Paragraph {
    let text = read_string(Some(item), property::RICH_EDIT_TEXT_UNICODE)
        .or_else(|| read_single_byte_string(Some(item), property::TEXT_EXTENDED_ASCII))
        .unwrap_or_default();
    let boundaries = read_uint32_array(Some(item), property::TEXT_RUN_INDEX);
    let styles = read_references(Some(item), property::TEXT_RUN_FORMATTING);

    // Run boundaries are UTF-16 offsets; map them to char boundaries.
    let mut utf16_to_byte: Vec<usize> = Vec::with_capacity(text.len() + 1);
    for (byte_offset, ch) in text.char_indices() {
        utf16_to_byte.push(byte_offset);
        for _ in 1..ch.len_utf16() {
            utf16_to_byte.push(byte_offset);
        }
    }
    utf16_to_byte.push(text.len());

    let mut runs: Vec<TextRun> = Vec::new();
    let mut start = 0usize;
    let run_count = (boundaries.len() + 1).max(1);

    for index in 0..run_count {
        let end = if index < boundaries.len() {
            utf16_to_byte
                .get(boundaries[index] as usize)
                .copied()
                .unwrap_or(text.len())
        } else {
            text.len()
        };
        let end = end.max(start);

        let mut run = TextRun {
            text: text[start..end].to_string(),
            ..Default::default()
        };
        if index < styles.len() {
            apply_text_style(&mut run, space.get_object(&styles[index]));
        }
        runs.push(run);
        start = end;
    }

    lift_hyperlink_fields(&mut runs);

    let mut paragraph = Paragraph {
        runs,
        children: Vec::new(),
        list: None,
        style_id: None,
        tags: build_tags(space, item),
    };

    for style_id in read_references(Some(item), property::PARAGRAPH_STYLE) {
        let style = space.get_object(&style_id);
        if style.is_none() {
            continue;
        }
        paragraph.style_id = read_string(style, property::PARAGRAPH_STYLE_ID);
        break;
    }

    paragraph
}

/// Finds Word HYPERLINK fields embedded in text:
/// `\uFDDF\s*HYPERLINK\s+"([^"]*)"\s*`, returning `(start, end, url)`.
fn hyperlink_field(text: &str) -> Option<(usize, usize, String)> {
    let marker = '\u{FDDF}';
    let mut search_from = 0usize;

    loop {
        let start = text[search_from..].find(marker)? + search_from;
        let mut cursor = start + marker.len_utf8();

        cursor = skip_whitespace(text, cursor); // \s*
        if !text[cursor..].starts_with("HYPERLINK") {
            search_from = start + marker.len_utf8();
            continue;
        }
        cursor += "HYPERLINK".len();

        let before_space = cursor;
        cursor = skip_whitespace(text, cursor); // \s+
        if cursor == before_space {
            search_from = start + marker.len_utf8();
            continue;
        }

        if !text[cursor..].starts_with('"') {
            search_from = start + marker.len_utf8();
            continue;
        }
        cursor += 1;

        let Some(close) = text[cursor..].find('"') else {
            search_from = start + marker.len_utf8();
            continue;
        };
        let url = text[cursor..cursor + close].to_string();
        cursor += close + 1;
        cursor = skip_whitespace(text, cursor); // \s*

        return Some((start, cursor, url));
    }
}

fn skip_whitespace(text: &str, mut cursor: usize) -> usize {
    while let Some(ch) = text[cursor..].chars().next() {
        if ch.is_whitespace() {
            cursor += ch.len_utf8();
        } else {
            break;
        }
    }
    cursor
}

fn lift_hyperlink_fields(runs: &mut [TextRun]) {
    let mut pending: Option<String> = None;

    for run in runs.iter_mut() {
        if let Some((start, end, url)) = hyperlink_field(&run.text) {
            run.text = format!("{}{}", &run.text[..start], &run.text[end..]);
            pending = Some(url);
        }

        let Some(url) = pending.clone() else {
            continue;
        };
        if run.text.is_empty() {
            continue;
        }

        if run.hyperlink_url.is_none() {
            run.hyperlink_url = Some(url);
        }
        pending = None;
    }
}

fn apply_text_style(run: &mut TextRun, style: Option<&RevisionStoreObject>) {
    let Some(style) = style else {
        return;
    };

    if read_boolean(Some(style), property::MATH_FORMATTING) == Some(true) {
        run.math = true;
    }
    if let Some(highlight) = highlight_color(read_uint32_property(Some(style), property::HIGHLIGHT))
    {
        run.highlight = Some(highlight);
    }
    if read_boolean(Some(style), property::BOLD) == Some(true) {
        run.bold = true;
    }
    if read_boolean(Some(style), property::ITALIC) == Some(true) {
        run.italic = true;
    }
    if read_boolean(Some(style), property::UNDERLINE) == Some(true) {
        run.underline = true;
    }
    if read_boolean(Some(style), property::STRIKETHROUGH) == Some(true) {
        run.strikethrough = true;
    }
    if read_boolean(Some(style), property::SUPERSCRIPT) == Some(true) {
        run.superscript = true;
    }
    if read_boolean(Some(style), property::SUBSCRIPT) == Some(true) {
        run.subscript = true;
    }

    if read_boolean(Some(style), property::HYPERLINK) == Some(true) {
        if let Some(url) = read_string(Some(style), property::HYPERLINK_URL) {
            run.hyperlink_url = Some(url);
        }
    }
}

/// OneNote stores colors as 0x00BBGGRR.
fn highlight_color(color: Option<u32>) -> Option<String> {
    let color = color?;
    if color & 0xff00_0000 != 0 {
        return None;
    }
    if color & 0x00ff_ffff == 0x00ff_ffff {
        return None;
    }

    let channel = |shift: u32| format!("{:02x}", (color >> shift) & 0xff);
    Some(format!("#{}{}{}", channel(0), channel(8), channel(16)))
}

/// Maps tags by shape because labels are localized.
fn build_tags(space: &MaterializedObjectSpace<'_>, item: &RevisionStoreObject) -> Option<Vec<Tag>> {
    let states = find_property(item.property_set.as_ref(), property::NOTE_TAG_STATES)?
        .child_property_sets
        .as_ref()?;
    if states.is_empty() {
        return None;
    }

    let mut tags: Vec<Tag> = Vec::new();
    for state in states.iter().take(MAX_TAGS_PER_PARAGRAPH) {
        let status = read_set_uint32(state, property::ACTION_ITEM_STATUS).unwrap_or(0);

        if status & 0x10 != 0 {
            continue;
        }

        let definition_id = find_property(Some(state), property::NOTE_TAG_DEFINITION_OID)
            .and_then(|property| property.referenced_ids.as_ref())
            .and_then(|ids| ids.first());
        let definition = definition_id.and_then(|id| space.get_object(id));
        let shape = read_set_uint32(state, property::NOTE_TAG_SHAPE).or_else(|| {
            definition
                .filter(|definition| definition.jcid == jcid::NOTE_TAG_SHARED_DEFINITION)
                .and_then(|definition| {
                    read_uint32_property(Some(definition), property::NOTE_TAG_SHAPE)
                })
        });

        let checkable = shape.is_some_and(is_checkable_shape);

        tags.push(Tag {
            checkable,
            completed: status & 0x01 != 0,
            label: if checkable {
                None
            } else {
                read_string(definition, property::NOTE_TAG_LABEL)
            },
            shape,
        });
    }

    if tags.is_empty() {
        None
    } else {
        Some(tags)
    }
}

fn is_checkable_shape(shape: u32) -> bool {
    if (1..=12).contains(&shape) {
        return true;
    }
    if shape == 28 || shape == 30 || shape == 32 {
        return true;
    }
    if shape == 48 || shape == 50 || shape == 52 {
        return true;
    }
    if shape == 69 || shape == 71 || shape == 73 {
        return true;
    }
    (89..=99).contains(&shape)
}

fn read_set_uint32(set: &PropertySet, property_id: u32) -> Option<u32> {
    find_property(Some(set), property_id)?
        .scalar_value
        .map(|v| v as u32)
}

const MAX_TAGS_PER_PARAGRAPH: usize = 9;

fn build_list_info(
    space: &MaterializedObjectSpace<'_>,
    item: &RevisionStoreObject,
) -> Option<ListInfo> {
    let mut list_node: Option<&RevisionStoreObject> = None;
    for list_id in read_references(Some(item), property::LIST_NODES) {
        let candidate = space.get_object(&list_id);
        if candidate.map(|candidate| candidate.jcid) == Some(jcid::NUMBER_LIST_NODE) {
            list_node = candidate;
        }
    }
    let list_node = list_node?;

    let format = read_number_list_format(list_node);

    // Ordered-list formats contain a number placeholder.
    let marker = format.find('\u{FFFD}');

    Some(ListInfo {
        level: read_uint32_property(Some(item), property::OUTLINE_ELEMENT_CHILD_LEVEL)
            .unwrap_or(1)
            .saturating_sub(1),
        ordered: marker.is_some(),
        format: if format.is_empty() {
            None
        } else {
            Some(format)
        },
    })
}

fn read_number_list_format(list_node: &RevisionStoreObject) -> String {
    let Some(data) = read_data(Some(list_node), property::NUMBER_LIST_FORMAT) else {
        return String::new();
    };
    if data.len() < 2 {
        return String::new();
    }

    let even = data.len() - (data.len() % 2);
    let value = super::super::onestore::objects::utf16le_decode(&data[..even]);
    if value.is_empty() {
        return String::new();
    }

    let chars: Vec<char> = value.chars().collect();
    let take = (chars[0] as usize).min(chars.len() - 1);
    chars[1..1 + take].iter().collect()
}

fn build_table(
    context: &MapContext<'_>,
    item: &RevisionStoreObject,
    depth: u32,
    path: &mut HashSet<String>,
) -> OrResult<Table> {
    let mut table = Table { rows: Vec::new() };

    let mut cell_count = 0usize;
    for row_id in read_references(Some(item), property::ELEMENT_CHILD_NODES) {
        context.budget.admit_element(context.options)?;
        let row_item = context.space.get_object(&row_id);
        let Some(row_item) = row_item.filter(|item| item.jcid == jcid::TABLE_ROW_NODE) else {
            continue;
        };

        let mut row = TableRow { cells: Vec::new() };
        for cell_id in read_references(Some(row_item), property::ELEMENT_CHILD_NODES) {
            cell_count += 1;
            if cell_count > MAX_TABLE_CELLS {
                return Err(OneNoteError::new(
                    "ONENOTE_PAGE_GRAPH_LIMIT",
                    "The table expands beyond the configured cell limit.",
                ));
            }
            context.budget.admit_element(context.options)?;
            let cell_item = context.space.get_object(&cell_id);
            let Some(cell_item) = cell_item.filter(|item| item.jcid == jcid::TABLE_CELL_NODE)
            else {
                continue;
            };

            let mut children: Vec<Element> = Vec::new();
            for child_id in read_references(Some(cell_item), property::ELEMENT_CHILD_NODES) {
                if let Some(child) = build_element(context, &child_id, depth + 1, path)? {
                    children.push(child);
                }
            }
            row.cells.push(TableCell { children });
        }

        table.rows.push(row);
    }

    Ok(table)
}

fn build_ink(context: &MapContext<'_>, container: &RevisionStoreObject) -> OrResult<Option<Ink>> {
    let Some(ink_data_id) = read_references(Some(container), property::INK_DATA)
        .into_iter()
        .next()
    else {
        return Ok(None);
    };

    let ink_data = context.space.get_object(&ink_data_id);
    let Some(ink_data) = ink_data.filter(|item| item.jcid == jcid::INK_DATA_NODE) else {
        return Ok(None);
    };

    let scale_x = read_float(Some(container), property::INK_SCALING_X).unwrap_or(1.0);
    let scale_y = read_float(Some(container), property::INK_SCALING_Y).unwrap_or(1.0);

    let mut ink = Ink {
        strokes: Vec::new(),
        recognized_text: None,
        truncated: false,
    };
    let mut words: Vec<String> = Vec::new();

    for stroke_id in read_references(Some(ink_data), property::INK_STROKES) {
        context.budget.admit_element(context.options)?;
        let stroke_object = context.space.get_object(&stroke_id);
        let Some(stroke_object) = stroke_object.filter(|item| item.jcid == jcid::INK_STROKE_NODE)
        else {
            continue;
        };

        let Some(mut stroke) = decode_stroke(
            context.space,
            stroke_object,
            scale_x,
            scale_y,
            context.options,
        )?
        else {
            continue;
        };

        if !context
            .budget
            .admit_ink_points(stroke.points.len(), context.options)
        {
            ink.truncated = true;
            break;
        }
        stroke.recognized_text = context
            .recognition
            .get(&key_of(&stroke_id))
            .map(|s| s.to_string());
        if let Some(text) = stroke.recognized_text.clone() {
            words.push(text);
        }
        ink.strokes.push(stroke);
    }

    if ink.strokes.is_empty() && !ink.truncated {
        return Ok(None);
    }
    if !words.is_empty() {
        ink.recognized_text = Some(words.join(" "));
    }
    Ok(Some(ink))
}

fn decode_stroke(
    space: &MaterializedObjectSpace<'_>,
    source: &RevisionStoreObject,
    scale_x: f32,
    scale_y: f32,
    options: &ReaderOptions,
) -> OrResult<Option<InkStroke>> {
    let properties_id = read_references(Some(source), property::INK_STROKE_PROPERTIES)
        .into_iter()
        .next();
    let properties = properties_id.and_then(|id| space.get_object(&id));
    let Some(properties) = properties.filter(|item| item.jcid == jcid::STROKE_PROPERTIES_NODE)
    else {
        return Ok(None);
    };

    let Some(path_data) = read_data(Some(source), property::INK_PATH) else {
        return Ok(None);
    };

    let dimensions = decode_dimensions(read_data(Some(properties), property::INK_DIMENSIONS));
    let Some(x_index) = index_of_dimension(&dimensions, ink_dimension_id::X) else {
        return Ok(None);
    };
    let Some(y_index) = index_of_dimension(&dimensions, ink_dimension_id::Y) else {
        return Ok(None);
    };

    let values = decode_signed_vector(
        Some(path_data),
        (options.max_ink_path_values as usize).min(path_data.len()),
    )?;
    if values.is_empty() || values.len() % dimensions.len() != 0 {
        return Ok(None);
    }

    let point_count = values.len() / dimensions.len();
    let xs = decode_packet_values(&values, x_index * point_count, point_count);
    let ys = decode_packet_values(&values, y_index * point_count, point_count);

    let points: Vec<(f64, f64)> = (0..point_count)
        .map(|index| {
            (
                xs[index] as f64 * scale_x as f64 / NATIVE_UNITS_PER_HALF_INCH,
                ys[index] as f64 * scale_y as f64 / NATIVE_UNITS_PER_HALF_INCH,
            )
        })
        .collect();

    let transparency =
        read_uint32_property(Some(properties), property::INK_TRANSPARENCY).unwrap_or(0);

    Ok(Some(InkStroke {
        points,
        color: decode_ink_color(read_uint32_property(Some(properties), property::INK_COLOR)),
        width: (read_float(Some(properties), property::INK_WIDTH).unwrap_or(1.0) as f64
            * (scale_x as f64).abs()
            / NATIVE_UNITS_PER_HALF_INCH)
            .max(0.000001),
        opacity: 1.0 - transparency.min(255) as f64 / 255.0,
        recognized_text: None,
    }))
}

fn collect_recognition(
    space: &MaterializedObjectSpace<'_>,
    page_node: &RevisionStoreObject,
) -> HashMap<String, std::rc::Rc<str>> {
    let mut recognition: HashMap<String, std::rc::Rc<str>> = HashMap::new();
    let Some(root_id) = read_references(Some(page_node), property::PAGE_RECOGNIZED_TEXT_CONTAINER)
        .into_iter()
        .next()
    else {
        return recognition;
    };

    let mut visited = HashSet::new();
    let mut stack: Vec<(ExtendedGuid, u32)> = vec![(root_id, 0)];
    let mut total_bytes = 0usize;

    while let Some((id, depth)) = stack.pop() {
        if depth > 8 || !visited.insert(key_of(&id)) {
            continue;
        }

        let Some(item) = space.get_object(&id) else {
            continue;
        };

        if item.jcid == jcid::RECOGNIZED_TEXT_WORD {
            let word =
                decode_recognition_alternatives(read_data(Some(item), property::RECOGNIZED_TEXT))
                    .into_iter()
                    .next();
            let references = read_data(Some(item), property::RECOGNIZED_TEXT_STROKE_REFERENCES);
            let (Some(word), Some(references)) = (word, references) else {
                continue;
            };
            total_bytes = total_bytes.saturating_add(word.len());
            if total_bytes > MAX_RECOGNITION_BYTES {
                break;
            }
            let shared: std::rc::Rc<str> = std::rc::Rc::from(word.as_str());

            let mut offset = 0usize;
            while offset + 20 <= references.len() {
                let value = read_uint32(references, (offset + 16) as u64).unwrap_or(0);
                recognition.insert(
                    key_of(&ExtendedGuid {
                        identifier: id.identifier.clone(),
                        value,
                        encoded_length: 17,
                    }),
                    std::rc::Rc::clone(&shared),
                );
                offset += 20;
            }
            continue;
        }

        for child_id in read_references(Some(item), property::RECOGNIZED_TEXT_CHILD_NODES) {
            stack.push((child_id, depth + 1));
        }
    }

    recognition
}

fn build_image(context: &MapContext<'_>, item: &RevisionStoreObject) -> Image {
    let mut image = Image {
        file_name: read_string(Some(item), property::IMAGE_FILENAME),
        extension: None,
        data: None,
    };

    for container_id in read_references(Some(item), property::PICTURE_CONTAINER) {
        let container = context.space.get_object(&container_id);
        let Some(container) = container else {
            continue;
        };

        image.extension = read_string(Some(container), property::FILE_DATA_EXTENSION)
            .or_else(|| container.file_extension.clone());
        image.data = context.budget.admit_asset(
            context.materializer.resolve_file_data(container),
            context.options,
        );
        break;
    }

    image
}

fn build_embedded_file(context: &MapContext<'_>, item: &RevisionStoreObject) -> EmbeddedFile {
    let mut embedded = EmbeddedFile {
        file_name: read_string(Some(item), property::EMBEDDED_FILE_NAME),
        source_path: read_string(Some(item), property::SOURCE_FILE_PATH),
        extension: None,
        data: None,
    };

    for container_id in read_references(Some(item), property::EMBEDDED_FILE_CONTAINER) {
        let container = context.space.get_object(&container_id);
        let Some(container) = container else {
            continue;
        };

        embedded.extension = read_string(Some(container), property::FILE_DATA_EXTENSION)
            .or_else(|| container.file_extension.clone());
        embedded.data = context.budget.admit_asset(
            context.materializer.resolve_file_data(container),
            context.options,
        );
        break;
    }

    embedded
}

/// Flattens an element's human-readable text.
pub fn collect_text(element: &Element, into: &mut Vec<String>) {
    match element {
        Element::Paragraph(paragraph) => {
            for run in &paragraph.runs {
                into.push(run.text.clone());
            }
            for child in &paragraph.children {
                collect_text(child, into);
            }
        }
        Element::Outline(outline) => {
            for child in &outline.children {
                collect_text(child, into);
            }
        }
        Element::Table(table) => {
            for row in &table.rows {
                for cell in &row.cells {
                    for child in &cell.children {
                        collect_text(child, into);
                    }
                }
            }
        }
        Element::Ink(ink) => {
            if let Some(text) = &ink.recognized_text {
                into.push(text.clone());
            }
        }
        _ => {}
    }
}
