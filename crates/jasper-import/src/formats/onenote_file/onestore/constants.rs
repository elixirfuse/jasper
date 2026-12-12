//! MS-ONESTORE constants and file-node identifiers (port of `constants.ts`).

// Binary-format parity layer: constants and structures mirror the
// reference format documentation wholesale; not every entry has a wired
// reader yet, and the unwired ones are kept for completeness.
#![allow(dead_code)]

pub const REVISION_STORE_HEADER_LENGTH: u64 = 1024;
pub const PACKAGE_STORE_FIXED_PREFIX_LENGTH: u64 = 72;

pub const SECTION_FILE_TYPE: &str = "7b5c52e4-d88c-4da7-aeb1-5378d02996d3";
pub const TABLE_OF_CONTENTS_FILE_TYPE: &str = "43ff2fa1-efd9-4c76-9ee2-10ea5722765f";
pub const REVISION_STORE_FORMAT: &str = "109add3f-911b-49f5-a5d0-1791edc8aed8";
pub const PACKAGE_STORE_FORMAT: &str = "638de92f-a6d4-4bc1-9a36-b3fc2511a5b7";
pub const SECTION_CELL_SCHEMA: &str = "1f937cb4-b26f-445f-b9f8-17e20160e461";
pub const TABLE_OF_CONTENTS_CELL_SCHEMA: &str = "e4dbfd38-e5c7-408b-a8a1-0e7b421e1f5f";

/// Which kind of OneNote artifact a file header declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Unknown,
    Section,
    TableOfContents,
    NotebookPackage,
}

/// How the file body is packaged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageFormat {
    Unknown,
    RevisionStore,
    FileSynchronizationPackage,
    NotebookPackage,
}

/// File-node identifiers (`FileNodeId`).
pub mod file_node_id {
    pub const OBJECT_SPACE_MANIFEST_ROOT: u32 = 0x004;
    pub const OBJECT_SPACE_MANIFEST_LIST_REFERENCE: u32 = 0x008;
    pub const OBJECT_SPACE_MANIFEST_LIST_START: u32 = 0x00c;
    pub const REVISION_MANIFEST_LIST_REFERENCE: u32 = 0x010;
    pub const REVISION_MANIFEST_LIST_START: u32 = 0x014;
    pub const REVISION_MANIFEST_START4: u32 = 0x01b;
    pub const REVISION_MANIFEST_END: u32 = 0x01c;
    pub const REVISION_MANIFEST_START6: u32 = 0x01e;
    pub const REVISION_MANIFEST_START7: u32 = 0x01f;
    pub const GLOBAL_ID_TABLE_START: u32 = 0x021;
    pub const GLOBAL_ID_TABLE_START2: u32 = 0x022;
    pub const GLOBAL_ID_TABLE_ENTRY: u32 = 0x024;
    pub const GLOBAL_ID_TABLE_ENTRY2: u32 = 0x025;
    pub const GLOBAL_ID_TABLE_ENTRY3: u32 = 0x026;
    pub const GLOBAL_ID_TABLE_END: u32 = 0x028;
    pub const OBJECT_DECLARATION_WITH_REF_COUNT: u32 = 0x02d;
    pub const OBJECT_DECLARATION_WITH_REF_COUNT2: u32 = 0x02e;
    pub const OBJECT_REVISION_WITH_REF_COUNT: u32 = 0x041;
    pub const OBJECT_REVISION_WITH_REF_COUNT2: u32 = 0x042;
    pub const ROOT_OBJECT_REFERENCE2: u32 = 0x059;
    pub const ROOT_OBJECT_REFERENCE3: u32 = 0x05a;
    pub const REVISION_ROLE_DECLARATION: u32 = 0x05c;
    pub const REVISION_ROLE_AND_CONTEXT_DECLARATION: u32 = 0x05d;
    pub const OBJECT_DECLARATION_FILE_DATA3_REF_COUNT: u32 = 0x072;
    pub const OBJECT_DECLARATION_FILE_DATA3_LARGE_REF_COUNT: u32 = 0x073;
    pub const OBJECT_DATA_ENCRYPTION_KEY_V2: u32 = 0x07c;
    pub const OBJECT_INFO_DEPENDENCY_OVERRIDES: u32 = 0x084;
    pub const DATA_SIGNATURE_GROUP_DEFINITION: u32 = 0x08c;
    pub const FILE_DATA_STORE_LIST_REFERENCE: u32 = 0x090;
    pub const FILE_DATA_STORE_OBJECT_REFERENCE: u32 = 0x094;
    pub const OBJECT_DECLARATION2_REF_COUNT: u32 = 0x0a4;
    pub const OBJECT_DECLARATION2_LARGE_REF_COUNT: u32 = 0x0a5;
    pub const OBJECT_GROUP_LIST_REFERENCE: u32 = 0x0b0;
    pub const OBJECT_GROUP_START: u32 = 0x0b4;
    pub const OBJECT_GROUP_END: u32 = 0x0b8;
    pub const READ_ONLY_OBJECT_DECLARATION2_REF_COUNT: u32 = 0x0c4;
    pub const READ_ONLY_OBJECT_DECLARATION2_LARGE_REF_COUNT: u32 = 0x0c5;
    pub const CHUNK_TERMINATOR: u32 = 0x0ff;
}

pub const FILE_NODE_LIST_HEADER_MAGIC: [u8; 8] = [0xc4, 0xf4, 0xf7, 0xf5, 0xb1, 0x7a, 0x56, 0xa4];
pub const FILE_NODE_LIST_FOOTER_MAGIC: [u8; 8] = [0x4b, 0xba, 0x33, 0x82, 0xc3, 0x15, 0xc2, 0x8b];

/// How a file node stores its start offset and byte count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileNodeBaseType {
    Inline,
    DataReference,
    FileNodeListReference,
}
