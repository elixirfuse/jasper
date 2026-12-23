//! Hostile-input regression tests for the OneNote local-file importer:
//! each case is a minimal crafted buffer (or an in-memory edit of a real
//! fixture's object graph) that used to panic, abort, or blow up.

use super::convert::{convert_page, ConvertOptions};
use super::onestore::constants::{file_node_id, FileNodeBaseType};
use super::onestore::file_header::ExtendedGuid;
use super::onestore::file_node_list::{FileNode, FileNodeChunkReference, FileNodeList};
use super::onestore::objects::{read_object_graph, FileDataStoreObject, RevisionStoreObject};
use super::onestore::options::ReaderOptions;
use super::onestore::property_set::{read_property_set, PropertySet, PropertyValue};
use super::onestore::revision_store::{read_revision_store, RevisionStore};
use super::onex::inspect_onex;
use super::semantic::content::{Element, ListInfo, Page, Paragraph, TextRun};
use super::semantic::ink::decode_packet_values;
use super::semantic::map::map_section;
use super::semantic::schema::{jcid, property};
use std::collections::HashMap;
use std::path::Path;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/onenote-file/fixtures")
            .join(name),
    )
    .expect("fixture present")
}

// ---------------------------------------------------------------------------
// Property sets
// ---------------------------------------------------------------------------

#[test]
fn property_taking_more_ids_than_its_stream_holds_is_an_error_not_a_panic() {
    // Object-ID stream: zero ids, OSID stream absent (bit 31).
    let mut data = 0x8000_0000u32.to_le_bytes().to_vec();
    // One property: a single ObjectID reference (representation 0x08),
    // which the empty stream cannot satisfy.
    data.extend_from_slice(&1u16.to_le_bytes());
    data.extend_from_slice(&(0x08u32 << 26).to_le_bytes());

    let err = read_property_set(&data, &HashMap::new(), &ReaderOptions::default(), 0)
        .expect_err("an over-long reference must be refused");
    assert_eq!(err.code, "ONENOTE_REFERENCE_STREAM");
}

// ---------------------------------------------------------------------------
// .onex compound-file sniffing
// ---------------------------------------------------------------------------

fn compound_header(sector_shift: u16, first_directory_sector: u32) -> Vec<u8> {
    let mut data = vec![0u8; 1024];
    data[..8].copy_from_slice(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]);
    data[30..32].copy_from_slice(&sector_shift.to_le_bytes());
    data[48..52].copy_from_slice(&first_directory_sector.to_le_bytes());
    data
}

#[test]
fn onex_with_oversized_sector_shift_is_an_error_not_a_panic() {
    // A shift of 64 or more overflows `1u64 << shift`; 63 overflows the
    // sector-base multiplication instead.
    for (shift, sector) in [(0xffffu16, 0u32), (64, 0), (63, 1), (40, 0xffff_fff0)] {
        assert!(
            inspect_onex(&compound_header(shift, sector)).is_err(),
            "shift {shift} must be refused"
        );
    }
}

#[test]
fn onex_with_standard_sector_shift_still_inspects() {
    assert!(inspect_onex(&compound_header(9, 0xffff_fffe)).is_ok());
    assert!(inspect_onex(&compound_header(12, 0xffff_fffe)).is_ok());
}

// ---------------------------------------------------------------------------
// Ink
// ---------------------------------------------------------------------------

#[test]
fn ink_deltas_that_overflow_i64_do_not_panic() {
    // Each delta is a legal decoded magnitude (under 2^56); 300 of them
    // sum past i64::MAX.
    let deltas = vec![1i64 << 55; 300];
    let values = decode_packet_values(&deltas, 0, deltas.len());
    assert_eq!(values.len(), 300);
    assert_eq!(*values.last().unwrap(), i64::MAX);
}

// ---------------------------------------------------------------------------
// Conversion
// ---------------------------------------------------------------------------

fn convert(page: &Page) -> String {
    let mut options = ConvertOptions {
        save_attachment: &mut |_bytes, _name| None,
        resolve_internal_link: None,
        on_skipped: None,
        note_name: None,
        is_cancelled: None,
    };
    convert_page(page, &mut options).markdown
}

fn page_with(direct_content: Vec<Element>) -> Page {
    Page {
        id: "page".to_string(),
        title: "page".to_string(),
        level: 0,
        created_utc: None,
        last_modified_utc: None,
        is_conflict_page: false,
        is_deleted: false,
        outlines: Vec::new(),
        direct_content,
    }
}

#[test]
fn hostile_list_level_does_not_allocate_gigabytes_of_indent() {
    // The level is read straight from a u32 property; `u32::MAX` used to
    // become a 4 GiB run of tabs per line.
    let paragraph = Paragraph {
        runs: vec![TextRun {
            text: "first\nsecond".to_string(),
            ..Default::default()
        }],
        children: Vec::new(),
        list: Some(ListInfo {
            level: u32::MAX,
            ordered: false,
            format: None,
        }),
        style_id: None,
        tags: None,
    };
    let markdown = convert(&page_with(vec![Element::Paragraph(paragraph)]));
    assert!(markdown.len() < 1024, "{} bytes", markdown.len());
    assert!(markdown.contains("- first"));
}

// ---------------------------------------------------------------------------
// Semantic mapping over a fixture whose object graph is edited in memory
// ---------------------------------------------------------------------------

fn fixture_store() -> RevisionStore {
    read_revision_store(&fixture("testOneNote2016.one"), &ReaderOptions::default())
        .expect("fixture reads")
}

fn object_id(name: &str) -> ExtendedGuid {
    ExtendedGuid {
        identifier: name.to_string(),
        value: 0,
        encoded_length: 20,
    }
}

fn references(raw_id: u32, ids: Vec<ExtendedGuid>) -> PropertyValue {
    PropertyValue {
        raw_id,
        referenced_ids: Some(ids),
        ..Default::default()
    }
}

fn object(
    name: &str,
    jcid: u32,
    revision_id: &Option<ExtendedGuid>,
    properties: Vec<PropertyValue>,
) -> RevisionStoreObject {
    RevisionStoreObject {
        id: object_id(name),
        jcid,
        reference_count: 1,
        revision_id: revision_id.clone(),
        is_revision: false,
        property_set: Some(PropertySet {
            properties,
            encoded_length: 0,
        }),
        file_data_reference: None,
        file_extension: None,
    }
}

/// Points every revision of the fixture's page node at `children` (the
/// last matching property wins, so appending overrides the original
/// children) and answers the newest page revision, which new objects join.
fn reparent_page(store: &mut RevisionStore, children: Vec<ExtendedGuid>) -> Option<ExtendedGuid> {
    let mut revision = None;
    for page_node in store
        .graph
        .objects
        .iter_mut()
        .filter(|object| object.jcid == jcid::PAGE_NODE)
    {
        page_node
            .property_set
            .as_mut()
            .expect("page node has properties")
            .properties
            .push(references(property::ELEMENT_CHILD_NODES, children.clone()));
        revision = page_node.revision_id.clone();
    }
    assert!(revision.is_some(), "fixture has a page node");
    revision
}

#[test]
fn shared_subtrees_cannot_expand_a_page_exponentially() {
    // Every outline lists the next one twice: a 40-level DAG of 81 objects
    // that a per-path cycle check alone expands into 2^40 elements.
    let mut store = fixture_store();
    let revision = reparent_page(&mut store, vec![object_id("dag-0")]);
    const LEVELS: usize = 40;
    for level in 0..LEVELS {
        let next = object_id(&format!("dag-{}", level + 1));
        store.graph.objects.push(object(
            &format!("dag-{level}"),
            jcid::OUTLINE_NODE,
            &revision,
            vec![references(
                property::ELEMENT_CHILD_NODES,
                vec![next.clone(), next],
            )],
        ));
    }
    store.graph.objects.push(object(
        &format!("dag-{LEVELS}"),
        jcid::RICH_TEXT_NODE,
        &revision,
        Vec::new(),
    ));

    // The store is already read, so the object limit here only budgets
    // the mapping.
    let options = ReaderOptions {
        max_objects: 10_000,
        ..ReaderOptions::default()
    };
    let started = std::time::Instant::now();
    let err = map_section(&store, &options).expect_err("the element budget must trip");
    assert_eq!(err.code, "ONENOTE_PAGE_GRAPH_LIMIT");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

#[test]
fn one_image_referenced_many_times_is_materialized_within_the_asset_budget() {
    let mut store = fixture_store();
    const PAYLOAD: usize = 64 * 1024;
    const REFERENCES: usize = 64;
    store.graph.file_data_objects.push(FileDataStoreObject {
        reference_id: "11111111-2222-3333-4444-555555555555".to_string(),
        payload: vec![0xab; PAYLOAD],
    });
    let page_children = vec![object_id("image"); REFERENCES];
    let revision = reparent_page(&mut store, page_children);
    store.graph.objects.push(object(
        "image",
        jcid::IMAGE_NODE,
        &revision,
        vec![references(
            property::PICTURE_CONTAINER,
            vec![object_id("container")],
        )],
    ));
    let mut container = object("container", 0x0002_0001, &revision, Vec::new());
    container.file_data_reference =
        Some("<ifndf>{11111111-2222-3333-4444-555555555555}".to_string());
    store.graph.objects.push(container);

    // The budget holds exactly four copies of the payload.
    let options = ReaderOptions {
        max_total_asset_bytes: 4 * PAYLOAD as u64,
        ..ReaderOptions::default()
    };
    let section = map_section(&store, &options).expect("section maps");
    let mut materialized = 0usize;
    let mut images = 0usize;
    for page in &section.pages {
        for element in &page.direct_content {
            if let Element::Image(image) = element {
                images += 1;
                materialized += image.data.as_ref().map_or(0, Vec::len);
            }
        }
    }
    assert_eq!(images, REFERENCES, "every reference still maps");
    assert_eq!(materialized, 4 * PAYLOAD, "copies stop at the budget");
}

fn data(raw_id: u32, bytes: Vec<u8>) -> PropertyValue {
    PropertyValue {
        raw_id,
        data: Some(bytes),
        ..Default::default()
    }
}

/// A `GUID` in its on-disk byte order.
fn guid_bytes(guid: &str) -> Vec<u8> {
    let hex: String = guid.chars().filter(|c| *c != '-').collect();
    let raw: Vec<u8> = (0..16)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15]
        .iter()
        .map(|&i| raw[i])
        .collect()
}

#[test]
fn ink_past_the_section_limit_is_reported_and_the_page_still_maps() {
    use super::semantic::ink::ink_dimension_id;
    const POINTS: usize = 4;
    let mut store = fixture_store();
    let revision = reparent_page(&mut store, vec![object_id("ink"), object_id("late-ink")]);
    let mut dimensions = Vec::new();
    for id in [ink_dimension_id::X, ink_dimension_id::Y] {
        dimensions.extend(guid_bytes(id));
        dimensions.extend([0u8; 16]);
    }
    // A count (doubled, as every value is), then one delta per coordinate.
    let mut path = vec![(POINTS * 2 * 2) as u8];
    path.extend([2u8; POINTS * 2]);
    for name in ["ink", "late-ink"] {
        store.graph.objects.push(object(
            name,
            jcid::INK_CONTAINER,
            &revision,
            vec![references(property::INK_DATA, vec![object_id("ink-data")])],
        ));
    }
    store.graph.objects.extend([
        object(
            "ink-data",
            jcid::INK_DATA_NODE,
            &revision,
            vec![references(
                property::INK_STROKES,
                vec![object_id("stroke"); 5],
            )],
        ),
        object(
            "stroke",
            jcid::INK_STROKE_NODE,
            &revision,
            vec![
                references(
                    property::INK_STROKE_PROPERTIES,
                    vec![object_id("stroke-style")],
                ),
                data(property::INK_PATH, path),
            ],
        ),
        object(
            "stroke-style",
            jcid::STROKE_PROPERTIES_NODE,
            &revision,
            vec![data(property::INK_DIMENSIONS, dimensions)],
        ),
    ]);

    let map = |max_ink_points: usize| {
        let options = ReaderOptions {
            max_ink_points,
            ..ReaderOptions::default()
        };
        let section = map_section(&store, &options).expect("section maps");
        let page = section
            .pages
            .into_iter()
            .find(|page| {
                page.direct_content
                    .iter()
                    .any(|element| matches!(element, Element::Ink(_)))
            })
            .expect("the page keeps its ink");
        let strokes: Vec<usize> = page
            .direct_content
            .iter()
            .filter_map(|element| match element {
                Element::Ink(ink) => Some(ink.strokes.len()),
                _ => None,
            })
            .collect();
        let mut reports = Vec::new();
        let mut on_skipped =
            |name: &str, reason: &str| reports.push((name.to_string(), reason.to_string()));
        let mut options = ConvertOptions {
            save_attachment: &mut |_bytes, _name| {
                Some(super::convert::ResolvedAttachment {
                    path: "ink.svg".to_string(),
                    name: "ink.svg".to_string(),
                })
            },
            resolve_internal_link: None,
            on_skipped: Some(&mut on_skipped),
            note_name: Some("Lecture".to_string()),
            is_cancelled: None,
        };
        convert_page(&page, &mut options);
        (strokes, reports)
    };

    let (strokes, reports) = map(10 * POINTS);
    assert_eq!(strokes, vec![5, 5]);
    assert!(reports.is_empty(), "{reports:?}");

    // Room for three strokes: the first drawing is cut off, the second gets
    // nothing, and the page says so once.
    let (strokes, reports) = map(3 * POINTS);
    assert_eq!(strokes, vec![3, 0]);
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert_eq!(reports[0].0, "Lecture - Ink.svg");
    assert!(reports[0].1.contains("handwriting"), "{reports:?}");
}

// ---------------------------------------------------------------------------
// Object graph
// ---------------------------------------------------------------------------

#[test]
fn an_attachment_over_the_size_limits_is_left_out_not_the_section() {
    // Two framed file-data objects of 100 bytes each.
    const PAYLOAD: usize = 100;
    let mut file = Vec::new();
    let mut nodes = Vec::new();
    for index in 1..=2u8 {
        let offset = file.len();
        file.extend(guid_bytes("bde316e7-2665-4511-a4c4-8d4d0b7a9eac"));
        file.extend((PAYLOAD as u64).to_le_bytes());
        file.extend([0u8; 12]);
        file.extend([index; PAYLOAD]);
        file.extend(guid_bytes("71fba722-0f79-4a0b-bb13-899256426b24"));
        let reference = FileNodeChunkReference {
            offset: offset as u64,
            length: (file.len() - offset) as u64,
            is_nil: false,
            encoded_length: 12,
        };
        let start = file.len();
        file.extend([0u8; 12]); // the encoded reference
        file.extend([index; 16]); // the reference id
        nodes.push(FileNode {
            id: file_node_id::FILE_DATA_STORE_OBJECT_REFERENCE,
            size: (file.len() - start + 4) as u32,
            stp_format: 0,
            cb_format: 0,
            base_type: FileNodeBaseType::DataReference,
            file_offset: start as u64,
            chunk_reference: Some(reference),
            data: start..file.len(),
            referenced_list: None,
        });
    }
    let lists = vec![FileNodeList {
        id: 0x10,
        offset: 0,
        nodes,
    }];
    let kept = |max_asset_bytes: u64, max_total_asset_bytes: u64| -> Vec<u8> {
        let options = ReaderOptions {
            max_asset_bytes,
            max_total_asset_bytes,
            ..ReaderOptions::default()
        };
        read_object_graph(&file, &lists[0], &lists, file.len() as u64, &options)
            .expect("the graph reads without the attachment")
            .file_data_objects
            .iter()
            .map(|object| object.payload[0])
            .collect()
    };
    let size = PAYLOAD as u64;
    assert_eq!(kept(size, 2 * size), vec![1, 2]);
    assert!(kept(size - 1, 2 * size).is_empty());
    assert_eq!(kept(size, size), vec![1], "the earlier payload is kept");
}

/// A file whose one property-set chunk is declared as the object data of
/// `declarations` separate objects.
fn shared_property_set_graph(declarations: usize, chunk_bytes: usize) -> (Vec<u8>, FileNodeList) {
    let mut file = Vec::new();
    let mut nodes = Vec::new();
    let node =
        |id: u32, start: usize, end: usize, reference: Option<FileNodeChunkReference>| FileNode {
            id,
            size: (end - start + 4) as u32,
            stp_format: 0,
            cb_format: 0,
            base_type: if reference.is_some() {
                FileNodeBaseType::DataReference
            } else {
                FileNodeBaseType::Inline
            },
            file_offset: start as u64,
            chunk_reference: reference,
            data: start..end,
            referenced_list: None,
        };

    // Global-ID table entry 0.
    let start = file.len();
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&[0x42; 16]);
    nodes.push(node(
        file_node_id::GLOBAL_ID_TABLE_ENTRY,
        start,
        file.len(),
        None,
    ));

    // The shared chunk: no OIDs, one length-prefixed data property.
    let chunk_offset = file.len();
    file.extend_from_slice(&0x8000_0000u32.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&((0x07u32 << 26) | 0x1234).to_le_bytes());
    let payload = chunk_bytes - (file.len() - chunk_offset) - 4;
    file.extend_from_slice(&(payload as u32).to_le_bytes());
    file.resize(file.len() + payload, 0x5a);
    let reference = FileNodeChunkReference {
        offset: chunk_offset as u64,
        length: chunk_bytes as u64,
        is_nil: false,
        encoded_length: 12,
    };

    for index in 0..declarations {
        let start = file.len();
        file.extend_from_slice(&[0u8; 12]); // the encoded reference
        file.extend_from_slice(&(index as u32 & 0xff).to_le_bytes()); // CompactID
        file.extend_from_slice(&0x0006_000eu32.to_le_bytes()); // jcid
        file.extend_from_slice(&[0, 1]); // flags, reference count
        nodes.push(node(
            file_node_id::OBJECT_DECLARATION2_REF_COUNT,
            start,
            file.len(),
            Some(reference),
        ));
    }

    (
        file,
        FileNodeList {
            id: 0x10,
            offset: 0,
            nodes,
        },
    )
}

#[test]
fn one_property_set_shared_by_many_objects_is_bounded() {
    const CHUNK: usize = 64 * 1024;
    let (file, list) = shared_property_set_graph(256, CHUNK);
    let lists = vec![list];
    let result = read_object_graph(
        &file,
        &lists[0],
        &lists,
        file.len() as u64,
        &ReaderOptions::default(),
    );

    // 256 copies of a 64 KiB chunk is 16 MiB out of a ~70 KiB file.
    let err = result.expect_err("re-parsing one chunk for every object must be bounded");
    assert_eq!(err.code, "ONENOTE_OBJECT_DATA_LIMIT");
}

#[test]
fn a_chunk_declared_twice_within_the_file_size_still_reads() {
    // Two declarations of one small chunk parse no more bytes than the
    // file holds, so the budget lets them through.
    let (file, list) = shared_property_set_graph(2, 64);
    let lists = vec![list];
    let graph = read_object_graph(
        &file,
        &lists[0],
        &lists,
        file.len() as u64,
        &ReaderOptions::default(),
    )
    .expect("small graph reads");
    assert_eq!(graph.objects.len(), 2);
}

#[test]
fn nested_property_set_array_does_not_preallocate_gigabytes() {
    // 100 levels of representation 0x10 claiming 1,000,000 children each
    // (~1.4 KiB input). Without capping Vec::with_capacity this pre-allocated
    // ~3.2 GiB before failing on EOF.
    let mut data = 0x8000_0000u32.to_le_bytes().to_vec();
    for _ in 0..64 {
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&(0x10u32 << 26).to_le_bytes());
        data.extend_from_slice(&1_000_000u32.to_le_bytes());
        data.extend_from_slice(&(0x11u32 << 26).to_le_bytes());
    }
    let result = read_property_set(&data, &HashMap::new(), &ReaderOptions::default(), 0);
    assert!(result.is_err());
}

#[test]
fn onex_ignores_oversized_directory_name_lengths() {
    let mut data = compound_header(9, 0);
    // Sector 0 sits at offset 1024; place a directory entry with name_length = 65534.
    data.resize(70_000, 0x41);
    let entry = 1024usize;
    data[entry + 64..entry + 66].copy_from_slice(&65_534u16.to_le_bytes());
    data[entry + 66] = 2; // stream object type
    assert!(inspect_onex(&data).is_ok());
}

#[test]
fn cab_none_rejects_zero_payload_huge_declared_size_without_allocating() {
    use super::cabinet::{read_cabinet, CabinetLimits};
    // Minimal CAB header with 1 folder (COMPRESSION_NONE), 1 file, 1 CFDATA block
    // claiming compressed_length = 0 and expanded_length = 65535.
    let mut cab = Vec::new();
    let files_off = 44u32;
    let file_entry_len = 16u32 + 6;
    let data_off = files_off + file_entry_len;
    let total_len = data_off + 8;
    cab.extend_from_slice(b"MSCF");
    cab.extend_from_slice(&0u32.to_le_bytes());
    cab.extend_from_slice(&total_len.to_le_bytes());
    cab.extend_from_slice(&0u32.to_le_bytes());
    cab.extend_from_slice(&files_off.to_le_bytes());
    cab.extend_from_slice(&0u32.to_le_bytes());
    cab.push(3);
    cab.push(1);
    cab.extend_from_slice(&1u16.to_le_bytes());
    cab.extend_from_slice(&1u16.to_le_bytes());
    cab.extend_from_slice(&0u16.to_le_bytes());
    cab.extend_from_slice(&0u16.to_le_bytes());
    cab.extend_from_slice(&0u16.to_le_bytes());
    // CFFOLDER
    cab.extend_from_slice(&data_off.to_le_bytes());
    cab.extend_from_slice(&1u16.to_le_bytes());
    cab.extend_from_slice(&0u16.to_le_bytes());
    // CFFILE
    cab.extend_from_slice(&1u32.to_le_bytes()); // cbFile
    cab.extend_from_slice(&0u32.to_le_bytes()); // uoffFolderStart
    cab.extend_from_slice(&0u16.to_le_bytes()); // iFolder
    cab.extend_from_slice(&0u16.to_le_bytes()); // date
    cab.extend_from_slice(&0u16.to_le_bytes()); // time
    cab.extend_from_slice(&0u16.to_le_bytes()); // attribs
    cab.extend_from_slice(b"a.one\0");
    // CFDATA claiming 0 compressed, 65535 expanded
    cab.extend_from_slice(&0u32.to_le_bytes());
    cab.extend_from_slice(&0u16.to_le_bytes());
    cab.extend_from_slice(&65_535u16.to_le_bytes());
    let err = read_cabinet(&cab, &CabinetLimits::default(), None).unwrap_err();
    assert_eq!(err.code, "ONENOTE_CAB_UNCOMPRESSED");
}

#[test]
fn aliased_table_rows_and_cells_hit_the_budget() {
    let mut store = fixture_store();
    let revision = reparent_page(&mut store, vec![object_id("table")]);
    store.graph.objects.push(object(
        "table",
        jcid::TABLE_NODE,
        &revision,
        vec![references(
            property::ELEMENT_CHILD_NODES,
            vec![object_id("row"); 1_000],
        )],
    ));
    store.graph.objects.push(object(
        "row",
        jcid::TABLE_ROW_NODE,
        &revision,
        vec![references(
            property::ELEMENT_CHILD_NODES,
            vec![object_id("cell"); 1_000],
        )],
    ));
    store
        .graph
        .objects
        .push(object("cell", jcid::TABLE_CELL_NODE, &revision, Vec::new()));
    let err = map_section(&store, &ReaderOptions::default()).expect_err("table must hit cell cap");
    assert_eq!(err.code, "ONENOTE_PAGE_GRAPH_LIMIT");
}

#[test]
fn ragged_table_does_not_pad_every_row_to_widest_row() {
    use super::semantic::content::{Table, TableCell, TableRow};
    let wide = TableRow {
        cells: vec![
            TableCell {
                children: Vec::new()
            };
            2_000
        ],
    };
    let short = TableRow {
        cells: vec![TableCell {
            children: Vec::new(),
        }],
    };
    let mut rows = vec![wide];
    rows.extend(std::iter::repeat_n(short, 2_000));
    let md = convert(&page_with(vec![Element::Table(Table { rows })]));
    assert!(md.len() < 100_000, "table blew up to {} bytes", md.len());
}
