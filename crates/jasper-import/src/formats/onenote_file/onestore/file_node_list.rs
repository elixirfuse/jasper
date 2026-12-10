//! Reads committed file-node fragments (port of `file-node-list.ts`).

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

use super::super::errors::{OneNoteError, OrResult};
use super::binary::{bytes_equal, is_all_ones, read_uint32, read_unsigned};
use super::constants::{
    file_node_id, FileNodeBaseType, FILE_NODE_LIST_FOOTER_MAGIC, FILE_NODE_LIST_HEADER_MAGIC,
};
use super::options::ReaderOptions;
use std::collections::HashSet;

const FRAGMENT_HEADER_LENGTH: u64 = 16;
const FRAGMENT_TRAILER_LENGTH: u64 = 20;

/// The encoded start/length pair of a file-node chunk reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileNodeChunkReference {
    pub offset: u64,
    pub length: u64,
    pub is_nil: bool,
    pub encoded_length: usize,
}

/// One file node read out of a fragment.
#[derive(Debug, Clone)]
pub struct FileNode {
    pub id: u32,
    pub size: u32,
    pub stp_format: u32,
    pub cb_format: u32,
    pub base_type: FileNodeBaseType,
    /// Absolute file offset of the node header.
    pub file_offset: u64,
    pub chunk_reference: Option<FileNodeChunkReference>,
    /// The node body (header size bytes omitted), borrowed from the file.
    pub data: Range,
    /// The list this node references, linked by [`super::revision_store`].
    pub referenced_list: Option<usize>,
}

/// A byte range into the containing file (keeps structures borrow-free).
pub type Range = std::ops::Range<usize>;

/// One fragment chain of file nodes.
#[derive(Debug, Clone)]
pub struct FileNodeList {
    pub id: u32,
    /// Absolute offset of the first fragment (identity for cycle checks).
    pub offset: u64,
    pub nodes: Vec<FileNode>,
}

impl FileNodeList {
    /// Slice the node body out of the whole file.
    pub fn node_data<'a>(&self, node: &FileNode, file: &'a [u8]) -> &'a [u8] {
        &file[node.data.start..node.data.end]
    }
}

fn base_type_of(raw: u32) -> FileNodeBaseType {
    match raw {
        0 => FileNodeBaseType::Inline,
        1 => FileNodeBaseType::DataReference,
        _ => FileNodeBaseType::FileNodeListReference,
    }
}

pub fn read_file_node_list(
    file: &[u8],
    first_fragment: super::binary::FileChunkReference,
    declared_file_length: u64,
    committed_node_counts: &std::collections::HashMap<u32, u32>,
    options: &ReaderOptions,
) -> OrResult<FileNodeList> {
    let mut nodes: Vec<FileNode> = Vec::new();
    let mut visited_offsets: HashSet<u64> = HashSet::new();
    let mut current = first_fragment;
    let mut list_id: Option<u32> = None;
    let mut committed_node_count: u64 = 0;
    let mut counted_nodes: u64 = 0;
    let mut expected_sequence: u32 = 0;
    let mut fragment_count: u64 = 0;

    while !current.is_nil {
        if (current.offset == 0 && current.length == 0)
            || (current.length as u64) < FRAGMENT_HEADER_LENGTH + FRAGMENT_TRAILER_LENGTH
        {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_NODE_FRAGMENT_REFERENCE",
                "A file-node-list fragment reference is empty or too short.",
                current.offset,
            ));
        }
        if fragment_count >= options.max_file_node_list_fragments {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_NODE_FRAGMENT_LIMIT",
                "The file-node-list fragment limit was exceeded.",
                current.offset,
            ));
        }
        if visited_offsets.contains(&current.offset) {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_NODE_FRAGMENT_CYCLE",
                "The file-node-list fragment chain contains a cycle.",
                current.offset,
            ));
        }
        visited_offsets.insert(current.offset);
        validate_bounds(
            current.offset,
            current.length as u64,
            declared_file_length,
            "file-node-list fragment",
        )?;

        if current.offset + current.length as u64 > file.len() as u64 {
            return Err(OneNoteError::at(
                "ONENOTE_TRUNCATED_STRUCTURE",
                "The OneNote file ended while reading a referenced structure.",
                current.offset,
            ));
        }

        let data =
            &file[current.offset as usize..(current.offset + current.length as u64) as usize];
        if !bytes_equal(data, 0, &FILE_NODE_LIST_HEADER_MAGIC)? {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_NODE_HEADER_MAGIC",
                "The file-node-list fragment header magic is invalid.",
                current.offset,
            ));
        }

        let current_list_id = read_uint32(data, 8)?;
        let sequence = read_uint32(data, 12)?;

        if current_list_id < 0x10 {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_NODE_LIST_ID",
                "The file-node-list identity is below the minimum valid value.",
                current.offset + 8,
            ));
        }
        if let Some(list_id) = list_id {
            if list_id != current_list_id {
                return Err(OneNoteError::at(
                    "ONENOTE_FILE_NODE_LIST_MISMATCH",
                    "A fragment belongs to a different file-node list.",
                    current.offset + 8,
                ));
            }
        }
        if list_id.is_none() {
            let count = committed_node_counts
                .get(&current_list_id)
                .copied()
                .ok_or_else(|| {
                    OneNoteError::at(
                        "ONENOTE_TRANSACTION_FILE_NODE_LIST",
                        "The transaction log does not declare the referenced file-node list.",
                        current.offset + 8,
                    )
                })?;
            if count < 1 || count as u64 > options.max_file_nodes {
                return Err(OneNoteError::at(
                    "ONENOTE_TRANSACTION_FILE_NODE_COUNT",
                    "The transaction log declares an invalid file-node count.",
                    current.offset + 8,
                ));
            }
            committed_node_count = count as u64;
        }
        if sequence != expected_sequence {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_NODE_SEQUENCE",
                "The file-node-list fragment sequence is not contiguous.",
                current.offset + 12,
            ));
        }
        if !bytes_equal(data, (data.len() - 8) as u64, &FILE_NODE_LIST_FOOTER_MAGIC)? {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_NODE_FOOTER_MAGIC",
                "The file-node-list fragment footer magic is invalid.",
                current.offset + (data.len() - 8) as u64,
            ));
        }

        list_id = Some(current_list_id);
        fragment_count += 1;

        let remaining_nodes = committed_node_count - counted_nodes;
        if remaining_nodes == 0 {
            break;
        }

        let fragment_nodes = read_nodes(
            data,
            FRAGMENT_HEADER_LENGTH,
            data.len() as u64 - FRAGMENT_TRAILER_LENGTH,
            current.offset,
            declared_file_length,
            options,
            nodes.len() as u64,
            remaining_nodes,
        )?;

        if nodes.len() as u64 + fragment_nodes.len() as u64 > options.max_file_nodes {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_NODE_LIMIT",
                "The file-node limit was exceeded.",
                current.offset,
            ));
        }
        for mut node in fragment_nodes {
            // A chunk terminator closes its fragment rather than carrying
            // content, so the transaction log does not count it. Spending a
            // committed node on one silently drops the tail of a list that
            // continues into a later fragment.
            if node.id != file_node_id::CHUNK_TERMINATOR {
                counted_nodes += 1;
            }
            node.referenced_list = None;
            nodes.push(node);
        }

        current = read_fragment_reference(data, data.len() as u64 - FRAGMENT_TRAILER_LENGTH)?;
        expected_sequence += 1;
        if counted_nodes == committed_node_count {
            break;
        }
    }

    let Some(list_id) = list_id else {
        return Err(OneNoteError::new(
            "ONENOTE_FILE_NODE_LIST_EMPTY",
            "The file-node list contains no fragments.",
        ));
    };
    if counted_nodes != committed_node_count {
        return Err(OneNoteError::at(
            "ONENOTE_FILE_NODE_COUNT",
            "The file-node list ended before its committed transaction-log count was reached.",
            first_fragment.offset,
        ));
    }

    Ok(FileNodeList {
        id: list_id,
        offset: first_fragment.offset,
        nodes,
    })
}

fn read_fragment_reference(
    data: &[u8],
    offset: u64,
) -> OrResult<super::binary::FileChunkReference> {
    let length = read_uint32(data, offset + 8)?;
    if is_all_ones(data, offset, 8)? && length == 0 {
        return Ok(super::binary::FileChunkReference {
            offset: 0,
            length: 0,
            is_nil: true,
        });
    }
    Ok(super::binary::FileChunkReference {
        offset: read_unsigned(data, offset, 8)?,
        length,
        is_nil: false,
    })
}

#[allow(clippy::too_many_arguments)]
fn read_nodes(
    data: &[u8],
    start: u64,
    limit: u64,
    fragment_offset: u64,
    declared_file_length: u64,
    options: &ReaderOptions,
    prior_node_count: u64,
    maximum_nodes: u64,
) -> OrResult<Vec<FileNode>> {
    let mut nodes: Vec<FileNode> = Vec::new();
    let mut offset = start;

    while limit >= offset + 4 && (nodes.len() as u64) < maximum_nodes {
        if prior_node_count + nodes.len() as u64 >= options.max_file_nodes {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_NODE_LIMIT",
                "The file-node limit was exceeded.",
                fragment_offset + offset,
            ));
        }

        let header = read_uint32(data, offset)?;
        let id = header & 0x3ff;

        if id == 0 {
            break;
        }

        let size = (header >> 10) & 0x1fff;
        let stp_format = (header >> 23) & 0x03;
        let cb_format = (header >> 25) & 0x03;
        let raw_base_type = (header >> 27) & 0x0f;

        if (header & 0x8000_0000) == 0 {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_NODE_RESERVED_BIT",
                "The required file-node reserved bit is not set.",
                fragment_offset + offset,
            ));
        }
        if size < 4 || size as u64 > limit - offset {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_NODE_SIZE",
                "The file-node size is invalid or crosses the fragment trailer.",
                fragment_offset + offset,
            ));
        }
        if raw_base_type > 2 {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_NODE_BASE_TYPE",
                "The file-node base type is invalid.",
                fragment_offset + offset,
            ));
        }

        let base_type = base_type_of(raw_base_type);
        // Node bodies are stored as ranges into the WHOLE file, matching
        // every consumer (`objects.rs`, `FileNodeList::node_data`); the
        // fragment-local slice is only used to decode the chunk reference.
        let local_data = Range {
            start: (offset + 4) as usize,
            end: (offset + size as u64) as usize,
        };
        let node_data = Range {
            start: (fragment_offset + offset + 4) as usize,
            end: (fragment_offset + offset + size as u64) as usize,
        };
        let mut chunk_reference: Option<FileNodeChunkReference> = None;

        if base_type != FileNodeBaseType::Inline {
            let reference = read_chunk_reference(
                &data[local_data.start..local_data.end],
                stp_format,
                cb_format,
                fragment_offset + offset + 4,
            )?;
            if !reference.is_nil && (reference.offset != 0 || reference.length != 0) {
                validate_bounds(
                    reference.offset,
                    reference.length,
                    declared_file_length,
                    "file-node chunk reference",
                )?;
            }
            chunk_reference = Some(reference);
        } else if cb_format != 0 {
            return Err(OneNoteError::at(
                "ONENOTE_INLINE_CB_FORMAT",
                "An inline file node has a nonzero byte-count format.",
                fragment_offset + offset,
            ));
        }

        nodes.push(FileNode {
            id,
            size,
            stp_format,
            cb_format,
            base_type,
            file_offset: fragment_offset + offset,
            chunk_reference,
            data: node_data,
            referenced_list: None,
        });

        offset += size as u64;
        if id == file_node_id::CHUNK_TERMINATOR {
            break;
        }
    }

    Ok(nodes)
}

fn read_chunk_reference(
    data: &[u8],
    stp_format: u32,
    cb_format: u32,
    absolute_offset: u64,
) -> OrResult<FileNodeChunkReference> {
    let stp_bytes: u64 = match stp_format {
        0 => 8,
        2 => 2,
        _ => 4,
    };
    let cb_bytes: u64 = match cb_format {
        0 => 4,
        1 => 8,
        2 => 1,
        _ => 2,
    };
    let encoded_length = (stp_bytes + cb_bytes) as usize;

    let is_nil = is_all_ones(data, 0, stp_bytes)? && read_unsigned(data, stp_bytes, cb_bytes)? == 0;
    if is_nil {
        return Ok(FileNodeChunkReference {
            offset: 0,
            length: 0,
            is_nil: true,
            encoded_length,
        });
    }

    let raw_offset = read_unsigned(data, 0, stp_bytes)?;
    let raw_length = read_unsigned(data, stp_bytes, cb_bytes)?;

    Ok(FileNodeChunkReference {
        offset: if stp_format >= 2 {
            multiply_by_eight(raw_offset, absolute_offset)?
        } else {
            raw_offset
        },
        length: if cb_format >= 2 {
            multiply_by_eight(raw_length, absolute_offset + stp_bytes)?
        } else {
            raw_length
        },
        is_nil: false,
        encoded_length,
    })
}

fn multiply_by_eight(value: u64, offset: u64) -> OrResult<u64> {
    if value > super::binary::MAX_SAFE_INTEGER / 8 {
        return Err(OneNoteError::at(
            "ONENOTE_COMPRESSED_REFERENCE_OVERFLOW",
            "A compressed chunk reference overflows its decoded range.",
            offset,
        ));
    }
    Ok(value * 8)
}

fn validate_bounds(offset: u64, length: u64, file_length: u64, name: &str) -> OrResult<()> {
    if offset > file_length || length > file_length - offset {
        return Err(OneNoteError::at(
            "ONENOTE_CHUNK_REFERENCE_BOUNDS",
            format!("The {name} lies outside the declared file length."),
            offset,
        ));
    }
    Ok(())
}
