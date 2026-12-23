//! Test fixture: builds a Notes database to convert, rather than capturing
//! one (a real database is somebody's private notes). Mirrors the reference
//! test suite's `store.ts`: the same tables, the same gzipped protobuf
//! bodies, holding made-up notes. The blobs are DEFLATE stored-blocks in a
//! gzip wrapper, which exercises the real decode path.

#![cfg(all(test, feature = "sqlite"))]

use super::gzip;
use rusqlite::Connection;
use std::path::Path;

/// The Core Data entities the importer looks up by name.
const ENTITIES: [&str; 5] = ["ICAccount", "ICFolder", "ICNote", "ICAttachment", "ICMedia"];

/// Seconds between the Unix epoch and Apple's CoreTime epoch.
#[allow(dead_code)]
pub const CORETIME_OFFSET: f64 = 978_307_200.0;

/// An Apple timestamp, so the dates are fixed.
pub const CREATED: f64 = 700_000_000.0;

/// One styled run of a note's text.
#[derive(Default, Clone)]
pub struct Run {
    pub text: String,
    pub style: Option<i32>,
    /// Nesting depth for a list, as Apple counts it.
    pub indent: Option<i32>,
    pub checked: Option<bool>,
    pub bold: bool,
    pub italic: bool,
    pub underlined: bool,
    pub strikethrough: bool,
    /// -1 subscript, 1 superscript.
    pub baseline: Option<i32>,
    /// 0 left, 1 centre, 2 right, 3 justify.
    pub alignment: Option<i32>,
    pub blockquote: bool,
    pub link: Option<String>,
    pub color: Option<(f32, f32, f32, f32)>,
    /// A highlight: 1 purple, 2 pink, 3 orange, 4 mint, 5 blue.
    pub emphasis: Option<i32>,
    pub font_name: Option<String>,
    /// An attachment stands in the text as one character.
    pub attachment: Option<(String, String)>,
}

impl Run {
    pub fn text(text: &str) -> Self {
        Self {
            text: text.to_string(),
            ..Default::default()
        }
    }

    pub fn style(mut self, style: i32) -> Self {
        self.style = Some(style);
        self
    }

    pub fn indent(mut self, indent: i32) -> Self {
        self.indent = Some(indent);
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    pub fn italic(mut self) -> Self {
        self.italic = true;
        self
    }

    pub fn underlined(mut self) -> Self {
        self.underlined = true;
        self
    }

    pub fn strikethrough(mut self) -> Self {
        self.strikethrough = true;
        self
    }

    pub fn baseline(mut self, baseline: i32) -> Self {
        self.baseline = Some(baseline);
        self
    }

    pub fn alignment(mut self, alignment: i32) -> Self {
        self.alignment = Some(alignment);
        self
    }

    pub fn blockquote(mut self) -> Self {
        self.blockquote = true;
        self
    }

    pub fn link(mut self, link: &str) -> Self {
        self.link = Some(link.to_string());
        self
    }

    pub fn emphasis(mut self, emphasis: i32) -> Self {
        self.emphasis = Some(emphasis);
        self
    }

    #[allow(dead_code)]
    pub fn font(mut self, name: &str) -> Self {
        self.font_name = Some(name.to_string());
        self
    }

    pub fn attachment(mut self, identifier: &str, uti: &str) -> Self {
        self.attachment = Some((identifier.to_string(), uti.to_string()));
        self
    }
}

/// One note in the fixture store.
#[derive(Clone, Default)]
pub struct NoteSpec {
    pub title: String,
    pub runs: Vec<Run>,
    pub pinned: bool,
    /// The note's zidentifier; None generates `NOTE-<pk>`.
    pub identifier: Option<String>,
    /// The folder pk the note belongs to (the shared folder by default).
    pub folder: Option<i64>,
    /// Password-protected (skipped on import).
    pub protected: bool,
    /// The note's CoreTime creation date override.
    pub creation_date: Option<f64>,
}

pub fn note(title: &str, runs: Vec<Run>) -> NoteSpec {
    NoteSpec {
        title: title.to_string(),
        runs,
        ..Default::default()
    }
}

impl NoteSpec {
    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    pub fn identifier(mut self, identifier: Option<String>) -> Self {
        self.identifier = identifier;
        self
    }

    pub fn protected(mut self, protected: bool) -> Self {
        self.protected = protected;
        self
    }
}

/// Something a note's text points at: an attachment row, or another note.
#[derive(Clone, Default)]
pub struct AttachmentSpec {
    pub identifier: String,
    pub uti: String,
    /// Shown for a hashtag or mention.
    pub alt_text: Option<String>,
    /// Title and url of a link card.
    pub title: Option<String>,
    pub url: Option<String>,
    /// The note an internal link points at.
    pub token_content_identifier: Option<String>,
    /// A media row pk the attachment points at.
    pub media: Option<i64>,
    /// Create a media row with this file name and point the attachment to it.
    pub media_filename: Option<String>,
    /// Which note it hangs off, as an index into the spec's notes.
    pub note_index: Option<usize>,
    /// A drawing's transcription.
    pub handwriting: Option<String>,
    /// A table or scan, as its own protobuf.
    pub mergeable_data: Option<Vec<u8>>,
    /// A rendered drawing's generation directory.
    pub fallback_image_generation: Option<String>,
    /// An edited scan's PDF generation directory.
    pub fallback_pdf_generation: Option<String>,
    pub size: Option<(i64, i64)>,
    /// UTI for the generated media row (when `media_filename` is set).
    pub media_uti: Option<String>,
}

pub fn attachment(identifier: &str, uti: &str) -> AttachmentSpec {
    AttachmentSpec {
        identifier: identifier.to_string(),
        uti: uti.to_string(),
        ..Default::default()
    }
}

impl AttachmentSpec {
    pub fn alt(mut self, alt_text: impl Into<String>) -> Self {
        self.alt_text = Some(alt_text.into());
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }

    pub fn token(mut self, token: impl Into<String>) -> Self {
        self.token_content_identifier = Some(token.into());
        self
    }

    pub fn media(mut self, media: i64) -> Self {
        self.media = Some(media);
        self
    }

    pub fn media_filename(mut self, name: Option<String>) -> Self {
        self.media_filename = name;
        self
    }

    pub fn media_uti(mut self, uti: Option<String>) -> Self {
        self.media_uti = uti;
        self
    }

    #[allow(dead_code)]
    pub fn note_index(mut self, index: usize) -> Self {
        self.note_index = Some(index);
        self
    }

    pub fn handwriting(mut self, text: impl Into<String>) -> Self {
        self.handwriting = Some(text.into());
        self
    }

    pub fn mergeable(mut self, data: Vec<u8>) -> Self {
        self.mergeable_data = Some(data);
        self
    }

    pub fn fallback_image_generation(mut self, gen: Option<String>) -> Self {
        self.fallback_image_generation = gen;
        self
    }

    pub fn fallback_pdf_generation(mut self, gen: impl Into<String>) -> Self {
        self.fallback_pdf_generation = Some(gen.into());
        self
    }

    pub fn size(mut self, size: Option<(i64, i64)>) -> Self {
        self.size = size;
        self
    }
}

// --- Hand protobuf encoding (fixture blobs are built, not captured) ---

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
    let mut out = key(field, 2);
    out.extend(varint(payload.len() as u64));
    out.extend_from_slice(payload);
    out
}

fn i32_field(field: u32, value: i32) -> Vec<u8> {
    let mut out = key(field, 0);
    out.extend(varint(value as i64 as u64));
    out
}

fn string_field(field: u32, s: &str) -> Vec<u8> {
    len_field(field, s.as_bytes())
}

fn float_field(field: u32, value: f32) -> Vec<u8> {
    let mut out = key(field, 5);
    out.extend_from_slice(&value.to_bits().to_le_bytes());
    out
}

fn run_paragraph_style(run: &Run) -> Option<Vec<u8>> {
    let mut style = Vec::new();
    let mut has_any = false;
    if let Some(style_type) = run.style {
        style.extend(i32_field(1, style_type));
        has_any = true;
    }
    if let Some(alignment) = run.alignment {
        style.extend(i32_field(2, alignment));
        has_any = true;
    }
    if let Some(indent) = run.indent {
        style.extend(i32_field(4, indent));
        has_any = true;
    }
    if let Some(checked) = run.checked {
        let mut checklist = len_field(1, &[1]);
        checklist.extend(i32_field(2, if checked { 1 } else { 0 }));
        style.extend(len_field(5, &checklist));
        has_any = true;
    }
    if run.blockquote {
        style.extend(i32_field(8, 1));
        has_any = true;
    }
    has_any.then_some(style)
}

fn run_attachment_info(run: &Run) -> Option<Vec<u8>> {
    let (identifier, uti) = run.attachment.as_ref()?;
    let mut info = string_field(1, identifier);
    info.extend(string_field(2, uti));
    Some(info)
}

/// Encode one note as the gzipped protobuf the database holds.
pub fn encode_note(spec: &NoteSpec) -> Vec<u8> {
    let mut note_text = String::new();
    let mut runs = Vec::new();

    for run in &spec.runs {
        // A run carrying both text and an attachment is two runs in the
        // real format: the text first, then the one-character token.
        let pieces: Vec<(String, bool)> = if run.attachment.is_some() {
            let mut pieces = Vec::new();
            if !run.text.is_empty() {
                note_text.push_str(&run.text);
                pieces.push((run.text.clone(), false));
            }
            note_text.push('\u{FFFC}');
            pieces.push(("\u{FFFC}".to_string(), true));
            pieces
        } else {
            note_text.push_str(&run.text);
            vec![(run.text.clone(), false)]
        };

        for (text, is_token) in pieces {
            runs.push(encode_run(&text, run, is_token));
        }
    }

    let mut note_msg = string_field(2, &note_text);
    for run in runs {
        note_msg.extend(len_field(5, &run));
    }
    let mut document = i32_field(2, 1); // version
    document.extend(len_field(3, &note_msg));
    gzip_container(&document)
}

/// Encode one attribute run for `encode_note`. Run lengths count UTF-16
/// code units, as NSString does in the real store.
fn encode_run(text: &str, run: &Run, is_token: bool) -> Vec<u8> {
    {
        let mut encoded = i32_field(1, text.encode_utf16().count() as i32);
        if let Some(style) = run_paragraph_style(run) {
            encoded.extend(len_field(2, &style));
        }
        if let Some(name) = &run.font_name {
            encoded.extend(len_field(3, &string_field(1, name)));
        }
        let weight = match (run.bold, run.italic) {
            (true, true) => Some(3),
            (true, false) => Some(1),
            (false, true) => Some(2),
            (false, false) => None,
        };
        if let Some(weight) = weight {
            encoded.extend(i32_field(5, weight));
        }
        if run.underlined {
            encoded.extend(i32_field(6, 1));
        }
        if run.strikethrough {
            encoded.extend(i32_field(7, 1));
        }
        if let Some(baseline) = run.baseline {
            encoded.extend(i32_field(8, baseline));
        }
        if let Some(link) = &run.link {
            encoded.extend(string_field(9, link));
        }
        if let Some((r, g, b, a)) = run.color {
            let mut color = float_field(1, r);
            color.extend(float_field(2, g));
            color.extend(float_field(3, b));
            color.extend(float_field(4, a));
            encoded.extend(len_field(10, &color));
        }
        if let Some(emphasis) = run.emphasis {
            encoded.extend(i32_field(14, emphasis));
        }
        if is_token {
            if let Some(info) = run_attachment_info(run) {
                encoded.extend(len_field(12, &info));
            }
        }
        encoded
    }
}

/// Wrap a raw payload in a gzip container over stored blocks.
fn gzip_container(payload: &[u8]) -> Vec<u8> {
    let deflated = gzip::deflate_stored(payload);
    gzip::gzip_container(&deflated, payload)
}

/// Encode a note's Document message WITHOUT the gzip wrapper (for nesting).
#[allow(dead_code)] // table cells encode through the nested-note path
fn encode_note_raw(spec: &NoteSpec) -> Vec<u8> {
    let mut note_text = String::new();
    let mut runs = Vec::new();
    for run in &spec.runs {
        let text = run.text.clone();
        note_text.push_str(&text);
        let mut encoded = i32_field(1, text.encode_utf16().count() as i32);
        if let Some(style) = run_paragraph_style(run) {
            encoded.extend(len_field(2, &style));
        }
        runs.push(encoded);
    }
    let mut note_msg = string_field(2, &note_text);
    for run in runs {
        note_msg.extend(len_field(5, &run));
    }
    let mut document = i32_field(2, 1);
    document.extend(len_field(3, &note_msg));
    document
}

fn object_id_index(index: u64) -> Vec<u8> {
    i32_field(6, index as i32)
}

#[allow(dead_code)]
fn object_id_uuid(uuid: &[u8]) -> Vec<u8> {
    len_field(4, uuid)
}

fn object_id_string(s: &str) -> Vec<u8> {
    string_field(4, s)
}

/// A wrapper object: an entry whose customMap's first map entry carries the
/// uuid index (what `getTargetUuid` reads).
fn uuid_wrapper_object(uuid_index: u64) -> Vec<u8> {
    let entry_value = i32_field(2, uuid_index as i32);
    let map_entry = len_field(2, &entry_value);
    let mut custom_map = i32_field(1, 0);
    custom_map.extend(len_field(3, &map_entry));
    len_field(13, &custom_map)
}

fn dict_element(key: &[u8], value: &[u8]) -> Vec<u8> {
    let mut element = len_field(1, key);
    element.extend(len_field(2, value));
    element
}

/// Encode a table's mergeable data as the `MergableDataProto` the database
/// holds: keys/types/uuids plus the referenced object graph.
///
/// Object index layout (positional in `mergeableDataObjectEntry`):
/// - 0: the `ICTable` customMap pointing at rows/columns/cellColumns
/// - 1: rows orderedSet, 2: columns orderedSet
/// - 3: the cellColumns dictionary
/// - 4..4+C: one dictionary per column (row uuid -> cell object)
/// - 4+C..4+C+R+C: uuid wrapper objects (row wrappers, then column wrappers)
/// - then the cell note objects, column-major
pub fn encode_table(rows: &[&[&str]], table_type: &str) -> Vec<u8> {
    encode_table_with_cell_fields(rows, table_type, &[])
}

/// [`encode_table`], with every cell's run also carrying an attachment
/// `(identifier, uti)` (hostile-input tests: a table nested in its cells).
pub fn encode_table_with_cell_attachment(
    rows: &[&[&str]],
    table_type: &str,
    (identifier, uti): (&str, &str),
) -> Vec<u8> {
    let mut info = string_field(1, identifier);
    info.extend(string_field(2, uti));
    encode_table_with_cell_fields(rows, table_type, &len_field(12, &info))
}

/// [`encode_table`], with every cell's run linking to `link`.
pub fn encode_table_with_cell_link(rows: &[&[&str]], table_type: &str, link: &str) -> Vec<u8> {
    encode_table_with_cell_fields(rows, table_type, &string_field(9, link))
}

/// [`encode_table`], with `cell_fields` appended to every cell's run.
fn encode_table_with_cell_fields(
    rows: &[&[&str]],
    table_type: &str,
    cell_fields: &[u8],
) -> Vec<u8> {
    let row_count = rows.len() as u64;
    let column_count = rows.first().map(|r| r.len()).unwrap_or(0) as u64;

    // UUID items: index 0 filler, 1+i row uuids, 1+R+i column uuids.
    let mut uuids: Vec<Vec<u8>> = vec![vec![0xAA]];
    for i in 0..row_count + column_count {
        uuids.push(vec![0xB0 + (i as u8), 0x10]);
    }
    let row_uuid = |r: u64| 1 + r;
    let column_uuid = |c: u64| 1 + row_count + c;

    let keys = ["identity", "crRows", "crColumns", "cellColumns"];
    let types = [table_type, "com.apple.CRDT.other"];

    // Ordered set for one axis: ordering uuids + a contents dictionary
    // mapping each uuid wrapper to itself (indices[value] = position[key]).
    let ordered_set = |uuid_base: u64, count: u64, wrapper_base: u64| -> Vec<u8> {
        // ordering.array.attachment entries (field 2 of the array message).
        let mut ordering_array = Vec::new();
        for i in 0..count {
            let mut att = i32_field(1, i as i32);
            att.extend(len_field(2, &uuids[uuid_base as usize + i as usize]));
            ordering_array.extend(len_field(2, &att));
        }
        let mut contents = Vec::new();
        for i in 0..count {
            let element = dict_element(
                &object_id_index(wrapper_base + i),
                &object_id_index(wrapper_base + i),
            );
            contents.extend(len_field(1, &element));
        }
        let mut ordering = len_field(1, &ordering_array);
        ordering.extend(len_field(2, &contents));
        let mut set = len_field(1, &ordering);
        set.extend(len_field(2, &[])); // elements: empty dictionary
        set
    };

    let column_dict_base = 4u64;
    let row_wrapper_base = column_dict_base + column_count;
    let column_wrapper_base = row_wrapper_base + row_count;
    let cell_note_base = column_wrapper_base + column_count;

    // Object 0: root customMap.
    let mut custom_map = i32_field(1, 0); // kind -> types[0] = ICTable
    for (key_index, object_index) in [(1u64, 1u64), (2, 2), (3, 3)] {
        let mut entry = i32_field(1, key_index as i32);
        entry.extend(len_field(2, &object_id_index(object_index)));
        custom_map.extend(len_field(3, &entry));
    }
    let root = len_field(13, &custom_map);

    // Objects 1 and 2: row and column ordered sets.
    let rows_set = ordered_set(row_uuid(0), row_count, row_wrapper_base);
    let columns_set = ordered_set(column_uuid(0), column_count, column_wrapper_base);

    // Object 3: cellColumns dictionary: column uuid wrapper -> column dict.
    let mut cell_columns = Vec::new();
    for c in 0..column_count {
        let element = dict_element(
            &object_id_index(column_wrapper_base + c),
            &object_id_index(column_dict_base + c),
        );
        cell_columns.extend(len_field(1, &element));
    }

    // Objects 4..4+C: per-column dictionaries: row uuid wrapper -> cell note.
    let mut column_dicts = Vec::new();
    for c in 0..column_count {
        let mut dict = Vec::new();
        for r in 0..row_count {
            let cell_object = cell_note_base + c * row_count + r;
            let element = dict_element(
                &object_id_index(row_wrapper_base + r),
                &object_id_index(cell_object),
            );
            dict.extend(len_field(1, &element));
        }
        column_dicts.push(dict);
    }

    // Wrapper objects: rows first, then columns.
    let mut wrappers = Vec::new();
    for r in 0..row_count {
        wrappers.push(uuid_wrapper_object(row_uuid(r)));
    }
    for c in 0..column_count {
        wrappers.push(uuid_wrapper_object(column_uuid(c)));
    }

    // Assemble entries in index order.
    let mut all_entries: Vec<Vec<u8>> = vec![
        root,
        len_field(16, &rows_set),    // entry.orderedSet (rows)
        len_field(16, &columns_set), // entry.orderedSet (columns)
        len_field(6, &cell_columns), // entry.dictionary (cellColumns)
    ];
    for dict in &column_dicts {
        all_entries.push(len_field(6, dict));
    }
    all_entries.extend(wrappers);

    // Cell notes: column-major so cell_object = base + r*C + c. In the
    // mergeable graph, entry.note is the bare Note message (the reference
    // decodes it with the Note type, not a Document wrapper).
    for c in 0..column_count as usize {
        for row in rows.iter().take(row_count as usize) {
            let text = row[c];
            let mut note_msg = string_field(2, text);
            let mut run = i32_field(1, text.encode_utf16().count() as i32);
            run.extend(i32_field(2, 1)); // style -> Title, like the reference fixtures
            run.extend_from_slice(cell_fields);
            note_msg.extend(len_field(5, &run));
            all_entries.push(len_field(10, &note_msg)); // entry.note
        }
    }

    let mut data = Vec::new();
    for entry in &all_entries {
        data.extend(len_field(3, entry));
    }
    for key in &keys {
        data.extend(string_field(4, key));
    }
    for ty in &types {
        data.extend(string_field(5, ty));
    }
    for uuid in &uuids {
        data.extend(len_field(6, uuid));
    }

    let mut object_data = i32_field(2, 1); // version
    object_data.extend(len_field(3, &data));
    let proto = len_field(2, &object_data); // mergableDataObject
    gzip_container(&proto)
}

/// Encode a scan's mergeable data: one entry per page image, whose first
/// map entry carries the image's uuid as a string.
pub fn encode_scan(image_uuids: &[&str]) -> Vec<u8> {
    let mut all_entries = Vec::new();
    for uuid in image_uuids {
        let entry_value = object_id_string(uuid);
        let map_entry = len_field(2, &entry_value);
        let mut custom_map = i32_field(1, 0);
        custom_map.extend(len_field(3, &map_entry));
        all_entries.push(len_field(13, &custom_map));
    }

    let mut data = Vec::new();
    for entry in &all_entries {
        data.extend(len_field(3, entry));
    }
    data.extend(string_field(4, "identity"));
    data.extend(string_field(5, "com.apple.CRDT.other"));

    let mut object_data = i32_field(2, 1);
    object_data.extend(len_field(3, &data));
    let proto = len_field(2, &object_data);
    gzip_container(&proto)
}

/// One built store, ready to open the way the importer would.
pub struct BuiltStore {
    pub path: std::path::PathBuf,
    pub dir: std::path::PathBuf,
    /// Primary key of each note, in the order they were given.
    pub note_pks: Vec<i64>,
    /// Primary key of the one folder every note is in.
    pub folder_pk: i64,
    /// Primary key of the account.
    #[allow(dead_code)]
    pub account_pk: i64,
    /// (media identifier, file name) for media rows created from specs.
    pub media_files: Vec<(String, String)>,
}

impl BuiltStore {
    /// An attachment directory mirroring Apple's layout, under `base`.
    pub fn materialize_attachments(
        &self,
        base: &Path,
        files: &[(&str, Vec<u8>)],
    ) -> std::path::PathBuf {
        let account = base.join("Accounts").join("ACCOUNT-1");
        std::fs::create_dir_all(&account).unwrap();
        for (rel, bytes) in files {
            let path = account.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        account
    }
}

impl Drop for BuiltStore {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Build the database at a temp path from the spec.
pub fn build_store(spec: &StoreSpec) -> BuiltStore {
    use std::sync::atomic::{AtomicU64, Ordering};
    static FIXTURE_SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "jasper-import-apple-notes-fixture-{}-{}",
        std::process::id(),
        FIXTURE_SEQ.fetch_add(1, Ordering::Relaxed),
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("NoteStore.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(SCHEMA).unwrap();

    let mut entity = std::collections::HashMap::new();
    for (i, name) in ENTITIES.iter().enumerate() {
        entity.insert(name.to_string(), (i + 1) as i64);
    }
    for (name, id) in &entity {
        db.execute(
            "INSERT INTO z_primarykey (Z_ENT, Z_NAME) VALUES (?1, ?2)",
            rusqlite::params![*id, name.as_str()],
        )
        .unwrap();
    }

    let mut pk: i64 = 1;
    let account_pk = pk;
    pk += 1;
    db.execute(
        "INSERT INTO ziccloudsyncingobject (Z_PK, Z_ENT, ZTITLE2, ZNAME, ZIDENTIFIER, ZCREATIONDATE1, ZMODIFICATIONDATE1, ZISPINNED) \
         VALUES (?1, ?2, NULL, 'Test account', 'ACCOUNT-1', ?3, ?3, 0)",
        rusqlite::params![account_pk, entity["ICAccount"], CREATED],
    )
    .unwrap();
    let folder_pk = pk;
    pk += 1;
    db.execute(
        "INSERT INTO ziccloudsyncingobject (Z_PK, Z_ENT, ZTITLE2, ZIDENTIFIER, ZFOLDERTYPE, ZOWNER, ZCREATIONDATE1, ZMODIFICATIONDATE1, ZISPINNED) \
         VALUES (?1, ?2, 'Notes', 'DefaultFolder-0000000000000000000000000001', 0, ?3, ?4, ?4, 0)",
        rusqlite::params![folder_pk, entity["ICFolder"], account_pk, CREATED],
    )
    .unwrap();

    let mut note_pks = Vec::new();
    for note_spec in &spec.notes {
        let note_pk = pk;
        pk += 1;
        note_pks.push(note_pk);
        let identifier = note_spec
            .identifier
            .clone()
            .unwrap_or_else(|| format!("NOTE-{note_pk}"));
        let folder = note_spec.folder.unwrap_or(folder_pk);
        let creation = note_spec.creation_date.unwrap_or(CREATED);
        db.execute(
            "INSERT INTO ziccloudsyncingobject (Z_PK, Z_ENT, ZTITLE1, ZIDENTIFIER, ZFOLDER, ZCREATIONDATE1, ZMODIFICATIONDATE1, ZISPINNED, ZISPASSWORDPROTECTED) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?8)",
            rusqlite::params![
                note_pk,
                entity["ICNote"],
                note_spec.title,
                identifier,
                folder,
                creation,
                i64::from(note_spec.pinned),
                i64::from(note_spec.protected),
            ],
        )
        .unwrap();
        let body = encode_note(note_spec);
        db.execute(
            "INSERT INTO zicnotedata (Z_PK, ZNOTE, ZDATA) VALUES (?1, ?2, ?3)",
            rusqlite::params![note_pk, note_pk, body],
        )
        .unwrap();
    }

    let mut media_files = Vec::new();
    for attachment in &spec.attachments {
        let mut media = attachment.media;
        if let Some(filename) = &attachment.media_filename {
            let media_pk = pk;
            pk += 1;
            media = Some(media_pk);
            let media_identifier = format!("MEDIA-{media_pk}");
            db.execute(
                "INSERT INTO ziccloudsyncingobject (Z_PK, Z_ENT, ZIDENTIFIER, ZFILENAME) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![media_pk, entity["ICMedia"], media_identifier, filename],
            )
            .unwrap();
            if !filename.is_empty() {
                media_files.push((media_identifier, filename.clone()));
            }
        }

        let attachment_pk = pk;
        pk += 1;
        db.execute(
            "INSERT INTO ziccloudsyncingobject (Z_PK, Z_ENT, ZIDENTIFIER, ZALTTEXT, ZTOKENCONTENTIDENTIFIER, ZURLSTRING, ZTITLE, ZTYPEUTI, ZMEDIA, ZMERGEABLEDATA1, ZHANDWRITINGSUMMARY, ZNOTE, ZCREATIONDATE, ZMODIFICATIONDATE, ZFALLBACKIMAGEGENERATION, ZSIZEWIDTH, ZSIZEHEIGHT, ZFALLBACKPDFGENERATION) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13, ?14, ?15, ?16, ?17)",
            rusqlite::params![
                attachment_pk,
                entity["ICAttachment"],
                attachment.identifier,
                attachment.alt_text,
                attachment.token_content_identifier,
                attachment.url,
                attachment.title,
                attachment.uti,
                media,
                attachment.mergeable_data,
                attachment.handwriting,
                attachment.note_index.map(|i| note_pks[i]),
                CREATED,
                attachment.fallback_image_generation,
                attachment.size.map(|s| s.0).unwrap_or(0),
                attachment.size.map(|s| s.1).unwrap_or(0),
                attachment.fallback_pdf_generation,
            ],
        )
        .unwrap();
    }

    BuiltStore {
        path,
        dir,
        note_pks,
        folder_pk,
        account_pk,
        media_files,
    }
}

/// A whole store's worth of notes and attachments.
#[derive(Default)]
pub struct StoreSpec {
    pub notes: Vec<NoteSpec>,
    pub attachments: Vec<AttachmentSpec>,
}

const SCHEMA: &str = "
    CREATE TABLE z_primarykey (Z_ENT INTEGER, Z_NAME TEXT);

    CREATE TABLE ziccloudsyncingobject (
        Z_PK INTEGER PRIMARY KEY,
        Z_ENT INTEGER,
        ZTITLE1 TEXT, ZTITLE2 TEXT, ZNAME TEXT,
        ZIDENTIFIER TEXT, ZALTTEXT TEXT, ZTOKENCONTENTIDENTIFIER TEXT,
        ZURLSTRING TEXT, ZTITLE TEXT,
        ZFOLDER INTEGER, ZFOLDERTYPE INTEGER, ZPARENT INTEGER, ZOWNER INTEGER,
        ZACCOUNT3 INTEGER, ZACCOUNT4 INTEGER, ZNOTE INTEGER, ZMEDIA INTEGER,
        ZMERGEABLEDATA1 BLOB, ZHANDWRITINGSUMMARY TEXT,
        ZFILENAME TEXT, ZTYPEUTI TEXT, ZIDENTIFIER1 TEXT,
        ZGENERATION1 TEXT,
        ZCREATIONDATE REAL, ZMODIFICATIONDATE REAL,
        ZCREATIONDATE1 REAL, ZMODIFICATIONDATE1 REAL,
        ZISPASSWORDPROTECTED INTEGER, ZISPINNED INTEGER, ZMARKEDFORDELETION INTEGER,
        ZFALLBACKIMAGEGENERATION TEXT, ZFALLBACKPDFGENERATION TEXT,
        ZSIZEWIDTH FLOAT, ZSIZEHEIGHT FLOAT
    );

    CREATE TABLE zicnotedata (
        Z_PK INTEGER PRIMARY KEY,
        ZNOTE INTEGER,
        ZDATA BLOB
    );
";

/// A table blob whose row and column orderings claim `rows` x `columns`
/// positions but carry no cells (hostile-input tests: the grid size comes
/// straight from the ordering lengths).
pub fn encode_table_axes(rows: usize, columns: usize, table_type: &str) -> Vec<u8> {
    let ordered_set = |count: usize| -> Vec<u8> {
        let mut ordering_array = Vec::new();
        // Smallest possible attachment (an empty uuid), so a large count
        // stays under the protobuf reader's submessage cap.
        for _ in 0..count {
            ordering_array.extend(len_field(2, &len_field(2, &[])));
        }
        let mut ordering = len_field(1, &ordering_array);
        ordering.extend(len_field(2, &[]));
        let mut set = len_field(1, &ordering);
        set.extend(len_field(2, &[]));
        set
    };
    let mut custom_map = i32_field(1, 0);
    for (key_index, object_index) in [(1u64, 1u64), (2, 2), (3, 3)] {
        let mut entry = i32_field(1, key_index as i32);
        entry.extend(len_field(2, &object_id_index(object_index)));
        custom_map.extend(len_field(3, &entry));
    }
    let entries = [
        len_field(13, &custom_map),
        len_field(16, &ordered_set(rows)),
        len_field(16, &ordered_set(columns)),
        len_field(6, &[]),
    ];
    let mut data = Vec::new();
    for entry in &entries {
        data.extend(len_field(3, entry));
    }
    for key in ["identity", "crRows", "crColumns", "cellColumns"] {
        data.extend(string_field(4, key));
    }
    for ty in [table_type, "com.apple.CRDT.other"] {
        data.extend(string_field(5, ty));
    }
    let mut object_data = i32_field(2, 1);
    object_data.extend(len_field(3, &data));
    gzip_container(&len_field(2, &object_data))
}
