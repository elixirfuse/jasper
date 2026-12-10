//! Reads OneNote file headers (port of `file-header.ts`).

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

use super::super::errors::{OneNoteError, OrResult};
use super::binary::{
    ensure_range, is_zero_reference, read_file_chunk_reference_64x32, read_guid, read_uint16,
    read_uint32, read_uint64, FileChunkReference, EMPTY_GUID,
};
use super::constants::{
    FileKind, StorageFormat, PACKAGE_STORE_FIXED_PREFIX_LENGTH, PACKAGE_STORE_FORMAT,
    REVISION_STORE_FORMAT, REVISION_STORE_HEADER_LENGTH, SECTION_CELL_SCHEMA, SECTION_FILE_TYPE,
    TABLE_OF_CONTENTS_CELL_SCHEMA, TABLE_OF_CONTENTS_FILE_TYPE,
};
use super::options::{Diagnostic, ReaderOptions};

/// An ExtendedGUID: GUID plus an 8-bit index.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExtendedGuid {
    pub identifier: String,
    pub value: u32,
    pub encoded_length: usize,
}

/// The parsed header of one OneNote artifact.
#[derive(Debug, Clone)]
pub struct FileHeader {
    pub file_kind: FileKind,
    pub storage_format: StorageFormat,
    pub file_type_id: String,
    pub file_id: String,
    pub legacy_file_version_id: String,
    pub file_format_id: String,
    pub actual_file_length: Option<u64>,
    pub expected_file_length: Option<u64>,
    pub transaction_count: Option<u32>,
    pub ancestor_id: Option<String>,
    pub file_version_id: Option<String>,
    pub file_version_generation: Option<u64>,
    pub deny_read_file_version_id: Option<String>,
    pub hashed_chunk_list: Option<FileChunkReference>,
    pub transaction_log: Option<FileChunkReference>,
    pub root_file_node_list: Option<FileChunkReference>,
    pub free_chunk_list: Option<FileChunkReference>,
    pub storage_index_id: Option<ExtendedGuid>,
    pub cell_schema_id: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn read_extended_guid(data: &[u8], offset: u64) -> OrResult<ExtendedGuid> {
    ensure_range(data, offset, 1)?;
    let first = data[offset as usize];

    if first == 0 {
        return Ok(ExtendedGuid {
            identifier: EMPTY_GUID.to_string(),
            value: 0,
            encoded_length: 1,
        });
    }

    if (first & 0x07) == 0x04 {
        ensure_range(data, offset, 17)?;
        return Ok(ExtendedGuid {
            identifier: read_guid(data, offset + 1)?,
            value: (first >> 3) as u32,
            encoded_length: 17,
        });
    }

    let first_two = read_uint16(data, offset)? as u32;
    if (first_two & 0x3f) == 0x20 {
        ensure_range(data, offset, 18)?;
        return Ok(ExtendedGuid {
            identifier: read_guid(data, offset + 2)?,
            value: first_two >> 6,
            encoded_length: 18,
        });
    }

    ensure_range(data, offset, 3)?;
    let first_three = (data[offset as usize] as u32)
        | ((data[offset as usize + 1] as u32) << 8)
        | ((data[offset as usize + 2] as u32) << 16);
    if (first_three & 0x7f) == 0x40 {
        ensure_range(data, offset, 19)?;
        return Ok(ExtendedGuid {
            identifier: read_guid(data, offset + 3)?,
            value: first_three >> 7,
            encoded_length: 19,
        });
    }

    if first == 0x80 {
        ensure_range(data, offset, 21)?;
        return Ok(ExtendedGuid {
            identifier: read_guid(data, offset + 5)?,
            value: read_uint32(data, offset + 1)?,
            encoded_length: 21,
        });
    }

    Err(OneNoteError::at(
        "ONENOTE_FSSHTTP_EXTENDED_GUID",
        "The package contains an invalid MS-FSSHTTPB extended GUID encoding.",
        offset,
    ))
}

pub fn read_file_header(
    data: &[u8],
    actual_file_length: Option<u64>,
    options: &ReaderOptions,
) -> OrResult<FileHeader> {
    if data.len() >= 4 && data[0] == 0x4d && data[1] == 0x53 && data[2] == 0x43 && data[3] == 0x46 {
        return Ok(FileHeader {
            file_kind: FileKind::NotebookPackage,
            storage_format: StorageFormat::NotebookPackage,
            file_type_id: EMPTY_GUID.to_string(),
            file_id: EMPTY_GUID.to_string(),
            legacy_file_version_id: EMPTY_GUID.to_string(),
            file_format_id: EMPTY_GUID.to_string(),
            actual_file_length,
            expected_file_length: None,
            transaction_count: None,
            ancestor_id: None,
            file_version_id: None,
            file_version_generation: None,
            deny_read_file_version_id: None,
            hashed_chunk_list: None,
            transaction_log: None,
            root_file_node_list: None,
            free_chunk_list: None,
            storage_index_id: None,
            cell_schema_id: None,
            diagnostics: Vec::new(),
        });
    }

    ensure_range(data, 0, 64)?;
    let file_format = read_guid(data, 48)?;

    if file_format == REVISION_STORE_FORMAT {
        return read_revision_store_header(data, actual_file_length, options);
    }
    if file_format == PACKAGE_STORE_FORMAT {
        return read_package_store_header(data, actual_file_length, options);
    }

    Err(OneNoteError::at(
        "ONENOTE_UNKNOWN_FILE_FORMAT",
        "The file does not contain a recognized MS-ONESTORE or package-store format identifier.",
        48,
    ))
}

fn read_revision_store_header(
    data: &[u8],
    actual_file_length: Option<u64>,
    options: &ReaderOptions,
) -> OrResult<FileHeader> {
    ensure_range(data, 0, REVISION_STORE_HEADER_LENGTH)?;

    let file_type = read_guid(data, 0)?;
    let mut header = FileHeader {
        file_kind: resolve_desktop_file_kind(&file_type)?,
        storage_format: StorageFormat::RevisionStore,
        file_type_id: file_type,
        file_id: read_guid(data, 16)?,
        legacy_file_version_id: read_guid(data, 32)?,
        file_format_id: read_guid(data, 48)?,
        actual_file_length,
        expected_file_length: Some(read_uint64(data, 196)?),
        transaction_count: Some(read_uint32(data, 96)?),
        ancestor_id: Some(read_guid(data, 128)?),
        file_version_id: Some(read_guid(data, 212)?),
        file_version_generation: Some(read_uint64(data, 228)?),
        deny_read_file_version_id: Some(read_guid(data, 236)?),
        hashed_chunk_list: Some(read_file_chunk_reference_64x32(data, 148)?),
        transaction_log: Some(read_file_chunk_reference_64x32(data, 160)?),
        root_file_node_list: Some(read_file_chunk_reference_64x32(data, 172)?),
        free_chunk_list: Some(read_file_chunk_reference_64x32(data, 184)?),
        storage_index_id: None,
        cell_schema_id: None,
        diagnostics: Vec::new(),
    };

    validate_revision_store_header(data, &mut header, options)?;
    Ok(header)
}

fn read_package_store_header(
    data: &[u8],
    actual_file_length: Option<u64>,
    options: &ReaderOptions,
) -> OrResult<FileHeader> {
    ensure_range(data, 0, PACKAGE_STORE_FIXED_PREFIX_LENGTH + 1)?;

    let file_type = read_guid(data, 0)?;
    if file_type != SECTION_FILE_TYPE {
        return Err(OneNoteError::at(
            "ONENOTE_PACKAGE_FILE_TYPE",
            "The package-store header does not contain the required OneNote file-type identifier.",
            0,
        ));
    }

    let stream_header = read_uint32(data, 68)?;
    let header_type = stream_header & 0x03;
    let compound = (stream_header & 0x04) != 0;
    let stream_object_type = (stream_header >> 3) & 0x3fff;
    let declared_length = stream_header >> 17;

    if header_type != 0x02 || !compound || stream_object_type != 0x7a {
        return Err(OneNoteError::at(
            "ONENOTE_PACKAGE_START",
            "The package-store header does not begin with the required packaging stream object.",
            68,
        ));
    }
    if declared_length == 0x7fff {
        return Err(OneNoteError::at(
            "ONENOTE_PACKAGE_LARGE_HEADER",
            "A package-store header with a large-length packaging prefix is not valid for the fixed OneNote envelope.",
            68,
        ));
    }

    let storage_index = read_extended_guid(data, 72)?;
    if storage_index.identifier == EMPTY_GUID {
        return Err(OneNoteError::at(
            "ONENOTE_PACKAGE_STORAGE_INDEX",
            "The package-store storage index identifier cannot be empty.",
            72,
        ));
    }

    let cell_schema = read_guid(data, 72 + storage_index.encoded_length as u64)?;
    let mut header = FileHeader {
        file_kind: resolve_cell_schema_kind(&cell_schema)?,
        storage_format: StorageFormat::FileSynchronizationPackage,
        file_type_id: file_type,
        file_id: read_guid(data, 16)?,
        legacy_file_version_id: read_guid(data, 32)?,
        file_format_id: read_guid(data, 48)?,
        actual_file_length,
        expected_file_length: None,
        transaction_count: None,
        ancestor_id: None,
        file_version_id: None,
        file_version_generation: None,
        deny_read_file_version_id: None,
        hashed_chunk_list: None,
        transaction_log: None,
        root_file_node_list: None,
        free_chunk_list: None,
        storage_index_id: Some(storage_index.clone()),
        cell_schema_id: Some(cell_schema),
        diagnostics: Vec::new(),
    };

    if declared_length as usize != storage_index.encoded_length + 16 {
        report_or_throw(
            &mut header,
            options,
            "ONENOTE_PACKAGE_PREFIX_LENGTH",
            "The packaging stream object length does not match the storage-index and cell-schema payload.",
            68,
        )?;
    }

    Ok(header)
}

fn validate_revision_store_header(
    data: &[u8],
    header: &mut FileHeader,
    options: &ReaderOptions,
) -> OrResult<()> {
    let expected_version = if header.file_kind == FileKind::Section {
        0x2a
    } else {
        0x1b
    };
    let mut offset = 64u64;
    while offset <= 76 {
        if read_uint32(data, offset)? != expected_version {
            report_or_throw(
                header,
                options,
                "ONENOTE_FILE_VERSION",
                "The revision-store header contains a file-format version that does not match its file type.",
                offset,
            )?;
        }
        offset += 4;
    }

    if header.legacy_file_version_id != EMPTY_GUID {
        report_or_throw(
            header,
            options,
            "ONENOTE_LEGACY_VERSION_GUID",
            "The desktop revision-store legacy file-version identifier is not empty.",
            32,
        )?;
    }

    if header.transaction_count.is_none_or(|count| count == 0) {
        return Err(OneNoteError::at(
            "ONENOTE_TRANSACTION_COUNT",
            "The revision-store header declares no complete transactions.",
            96,
        ));
    }

    let expected = header.expected_file_length.unwrap_or(0);
    if expected < REVISION_STORE_HEADER_LENGTH {
        return Err(OneNoteError::at(
            "ONENOTE_EXPECTED_FILE_LENGTH",
            "The revision-store header declares an invalid expected file length.",
            196,
        ));
    }

    if let Some(actual) = header.actual_file_length {
        if actual < expected {
            return Err(OneNoteError::at(
                "ONENOTE_TRUNCATED_FILE",
                "The source is shorter than the file length declared by its revision-store header.",
                actual,
            ));
        }
        if actual > expected {
            header.diagnostics.push(Diagnostic {
                code: "ONENOTE_TRAILING_DATA",
                message:
                    "The source contains trailing bytes beyond the file length declared by its revision-store header."
                        .to_string(),
                offset: Some(expected),
            });
        }
    }

    let expected_length = header.expected_file_length.unwrap_or(0);
    validate_required_reference(
        &header.transaction_log,
        "transaction log",
        160,
        expected_length,
    )?;
    validate_required_reference(
        &header.root_file_node_list,
        "root file-node list",
        172,
        expected_length,
    )?;
    validate_optional_reference(
        &header.hashed_chunk_list,
        "hashed chunk list",
        148,
        expected_length,
    )?;
    validate_optional_reference(
        &header.free_chunk_list,
        "free chunk list",
        184,
        expected_length,
    )?;
    Ok(())
}

fn resolve_desktop_file_kind(file_type: &str) -> OrResult<FileKind> {
    if file_type == SECTION_FILE_TYPE {
        return Ok(FileKind::Section);
    }
    if file_type == TABLE_OF_CONTENTS_FILE_TYPE {
        return Ok(FileKind::TableOfContents);
    }
    Err(OneNoteError::at(
        "ONENOTE_FILE_TYPE",
        "The revision-store header contains an unsupported OneNote file-type identifier.",
        0,
    ))
}

fn resolve_cell_schema_kind(schema: &str) -> OrResult<FileKind> {
    if schema == SECTION_CELL_SCHEMA {
        return Ok(FileKind::Section);
    }
    if schema == TABLE_OF_CONTENTS_CELL_SCHEMA {
        return Ok(FileKind::TableOfContents);
    }
    Err(OneNoteError::new(
        "ONENOTE_CELL_SCHEMA",
        "The package-store header contains an unsupported OneNote cell-schema identifier.",
    ))
}

fn validate_required_reference(
    reference: &Option<FileChunkReference>,
    name: &str,
    offset: u64,
    expected_file_length: u64,
) -> OrResult<()> {
    let usable = reference.as_ref().is_some_and(|reference| {
        !reference.is_nil && !is_zero_reference(reference) && reference.length != 0
    });
    if !usable {
        return Err(OneNoteError::at(
            "ONENOTE_REQUIRED_CHUNK_REFERENCE",
            format!("The revision-store {name} reference is missing."),
            offset,
        ));
    }
    validate_reference_bounds(
        reference.as_ref().unwrap(),
        name,
        offset,
        expected_file_length,
    )
}

fn validate_optional_reference(
    reference: &Option<FileChunkReference>,
    name: &str,
    offset: u64,
    expected_file_length: u64,
) -> OrResult<()> {
    let Some(reference) = reference else {
        return Ok(());
    };
    if reference.is_nil || is_zero_reference(reference) {
        return Ok(());
    }
    validate_reference_bounds(reference, name, offset, expected_file_length)
}

fn validate_reference_bounds(
    reference: &FileChunkReference,
    name: &str,
    offset: u64,
    expected_file_length: u64,
) -> OrResult<()> {
    if reference.offset > expected_file_length
        || reference.length as u64 > expected_file_length - reference.offset
    {
        return Err(OneNoteError::at(
            "ONENOTE_CHUNK_REFERENCE_BOUNDS",
            format!("The revision-store {name} reference lies outside the declared file length."),
            offset,
        ));
    }
    Ok(())
}

/// Records a header anomaly, or raises it when strict validation is on.
fn report_or_throw(
    header: &mut FileHeader,
    options: &ReaderOptions,
    code: &'static str,
    message: &str,
    offset: u64,
) -> OrResult<()> {
    if options.strict_header_validation {
        return Err(OneNoteError::at(code, message, offset));
    }
    header.diagnostics.push(Diagnostic {
        code,
        message: message.to_string(),
        offset: Some(offset),
    });
    Ok(())
}
