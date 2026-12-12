//! JCID object classes and property identifiers (port of `schema.ts`).

// Binary-format parity layer: constants and structures mirror the
// reference format documentation wholesale; not every entry has a wired
// reader yet, and the unwired ones are kept for completeness.
#![allow(dead_code)]

/// Object class identifiers a section store declares.
pub mod jcid {
    pub const SECTION_NODE: u32 = 0x0006_0007;
    pub const PAGE_SERIES_NODE: u32 = 0x0006_0008;
    pub const PAGE_NODE: u32 = 0x0006_000b;
    pub const OUTLINE_NODE: u32 = 0x0006_000c;
    pub const OUTLINE_ELEMENT_NODE: u32 = 0x0006_000d;
    pub const RICH_TEXT_NODE: u32 = 0x0006_000e;
    pub const IMAGE_NODE: u32 = 0x0006_0011;
    pub const NUMBER_LIST_NODE: u32 = 0x0006_0012;
    pub const OUTLINE_GROUP: u32 = 0x0006_0019;
    pub const TABLE_NODE: u32 = 0x0006_0022;
    pub const TABLE_ROW_NODE: u32 = 0x0006_0023;
    pub const TABLE_CELL_NODE: u32 = 0x0006_0024;
    pub const TITLE_NODE: u32 = 0x0006_002c;
    pub const PAGE_METADATA: u32 = 0x0002_0030;
    pub const SECTION_METADATA: u32 = 0x0002_0031;
    pub const EMBEDDED_FILE_NODE: u32 = 0x0006_0035;
    pub const PAGE_MANIFEST_NODE: u32 = 0x0006_0037;
    pub const CONFLICT_PAGE_METADATA: u32 = 0x0002_0038;
    pub const AUTHOR: u32 = 0x0012_0001;
    pub const INK_CONTAINER: u32 = 0x0006_0014;
    pub const INK_DATA_NODE: u32 = 0x0002_003b;
    pub const INK_STROKE_NODE: u32 = 0x0002_0047;
    pub const STROKE_PROPERTIES_NODE: u32 = 0x0012_0048;
    pub const RECOGNIZED_TEXT_WORD: u32 = 0x0002_0057;
    pub const NOTE_TAG_SHARED_DEFINITION: u32 = 0x0012_0043;
}

/// Property identifiers a semantic object carries.
pub mod property {
    pub const CONTENT_CHILD_NODES: u32 = 0x2400_1c1f;
    pub const ELEMENT_CHILD_NODES: u32 = 0x2400_1c20;
    pub const STRUCTURE_ELEMENT_CHILD_NODES: u32 = 0x2400_1d5f;
    pub const LIST_NODES: u32 = 0x2400_1c26;
    pub const RICH_EDIT_TEXT_UNICODE: u32 = 0x1c00_1c22;
    pub const TEXT_EXTENDED_ASCII: u32 = 0x1c00_3498;
    pub const CHILD_GRAPH_SPACE_ELEMENT_NODES: u32 = 0x2c00_1d63;
    pub const CACHED_TITLE_STRING: u32 = 0x1c00_1cf3;
    pub const CACHED_TITLE_STRING_FROM_PAGE: u32 = 0x1c00_1d3c;
    pub const AUTHOR: u32 = 0x1c00_1d75;
    pub const SECTION_DISPLAY_NAME: u32 = 0x1c00_349b;
    pub const NOTEBOOK_COLOR: u32 = 0x1400_1cbe;
    pub const PAGE_LEVEL: u32 = 0x1400_1dff;
    pub const TOPOLOGY_CREATION_TIMESTAMP: u32 = 0x1800_1c65;
    pub const LAST_MODIFIED_TIMESTAMP: u32 = 0x1800_1d77;
    pub const LAST_MODIFIED_TIME: u32 = 0x1400_1d7a;
    pub const IS_CONFLICT_PAGE: u32 = 0x0800_1d7c;
    pub const IS_DELETED_GRAPH_SPACE_CONTENT: u32 = 0x1c00_1de9;

    pub const TEXT_RUN_INDEX: u32 = 0x1c00_1e12;
    pub const TEXT_RUN_FORMATTING: u32 = 0x2400_1e13;
    pub const HYPERLINK: u32 = 0x0800_1e14;
    pub const HYPERLINK_URL: u32 = 0x1c00_1e20;
    pub const MATH_FORMATTING: u32 = 0x0800_3401;
    pub const HIGHLIGHT: u32 = 0x1400_1c0d;

    pub const ACTION_ITEM_TYPE: u32 = 0x1000_3463;
    pub const NOTE_TAG_SHAPE: u32 = 0x1000_3464;
    pub const NOTE_TAG_LABEL: u32 = 0x1c00_3468;
    pub const ACTION_ITEM_STATUS: u32 = 0x1000_3470;
    pub const NOTE_TAG_DEFINITION_OID: u32 = 0x2000_3488;
    pub const NOTE_TAG_STATES: u32 = 0x4000_3489;
    pub const BOLD: u32 = 0x0800_1c04;
    pub const ITALIC: u32 = 0x0800_1c05;
    pub const UNDERLINE: u32 = 0x0800_1c06;
    pub const STRIKETHROUGH: u32 = 0x0800_1c07;
    pub const SUPERSCRIPT: u32 = 0x0800_1c08;
    pub const SUBSCRIPT: u32 = 0x0800_1c09;
    pub const FONT: u32 = 0x1c00_1c0a;
    pub const FONT_SIZE: u32 = 0x1000_1c0b;

    pub const OUTLINE_ELEMENT_CHILD_LEVEL: u32 = 0x0c00_1c03;
    pub const NUMBER_LIST_FORMAT: u32 = 0x1c00_1c1a;
    pub const PARAGRAPH_STYLE: u32 = 0x2000_342c;
    pub const PARAGRAPH_STYLE_ID: u32 = 0x1c00_345a;

    pub const TABLE_BORDERS_VISIBLE: u32 = 0x0800_1d5e;
    pub const TABLE_COLUMN_WIDTHS: u32 = 0x1c00_1d66;

    pub const PICTURE_CONTAINER: u32 = 0x2000_1c3f;
    pub const EMBEDDED_FILE_CONTAINER: u32 = 0x2000_1d9b;
    pub const EMBEDDED_FILE_NAME: u32 = 0x1c00_1d9c;
    pub const SOURCE_FILE_PATH: u32 = 0x1c00_1d9d;
    pub const IMAGE_FILENAME: u32 = 0x1c00_1dd7;
    pub const IMAGE_ALT_TEXT: u32 = 0x1c00_1e58;
    pub const FILE_DATA_REFERENCE: u32 = 0x1c00_343e;
    pub const FILE_DATA_EXTENSION: u32 = 0x1c00_3424;

    pub const INK_STROKE_PROPERTIES: u32 = 0x2000_3409;
    pub const INK_DIMENSIONS: u32 = 0x1c00_340a;
    pub const INK_PATH: u32 = 0x1c00_340b;
    pub const INK_WIDTH: u32 = 0x1400_340d;
    pub const INK_COLOR: u32 = 0x1400_340f;
    pub const INK_TRANSPARENCY: u32 = 0x0c00_3414;
    pub const INK_DATA: u32 = 0x2000_3415;
    pub const INK_STROKES: u32 = 0x2400_3416;
    pub const INK_SCALING_X: u32 = 0x1400_1c46;
    pub const INK_SCALING_Y: u32 = 0x1400_1c47;
    pub const PAGE_RECOGNIZED_TEXT_CONTAINER: u32 = 0x2000_35d7;
    pub const RECOGNIZED_TEXT_CHILD_NODES: u32 = 0x2400_35d9;
    pub const RECOGNIZED_TEXT: u32 = 0x1c00_35da;
    pub const RECOGNIZED_TEXT_STROKE_REFERENCES: u32 = 0x1c00_35df;
}

pub const HEADER_CELL_OBJECT_SPACE_ID: &str = "111e4cf3-7fef-4087-af6a-b9544acd334d";
