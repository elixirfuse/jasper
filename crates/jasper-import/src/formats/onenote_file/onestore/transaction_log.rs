//! Finds committed nodes in the append-only log (port of `transaction-log.ts`).

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

use super::super::errors::{OneNoteError, OrResult};
use super::binary::{read_file_chunk_reference_64x32, read_uint32, FileChunkReference};
use super::constants::FileKind;
use super::file_header::FileHeader;
use super::options::ReaderOptions;
use std::collections::{HashMap, HashSet};

const TRANSACTION_ENTRY_LENGTH: u64 = 8;
const NEXT_FRAGMENT_LENGTH: u64 = 12;

const ONE_POLYNOMIAL: u32 = 0xedb88320;
const MSO_POLYNOMIAL: u32 = 0x000000af;

fn continue_crc(crc: u32, data: &[u8], offset: usize, count: usize, file_kind: FileKind) -> u32 {
    let end = offset + count;

    if file_kind == FileKind::Section {
        let mut state = !crc;
        #[allow(clippy::needless_range_loop)] // the index IS the byte offset
        for index in offset..end {
            state ^= data[index] as u32;
            for _ in 0..8 {
                state = (state >> 1) ^ (if state & 1 != 0 { ONE_POLYNOMIAL } else { 0 });
            }
        }
        return !state;
    }

    let mut state = crc;
    #[allow(clippy::needless_range_loop)] // the index IS the byte offset
    for index in offset..end {
        state ^= (data[index] as u32) << 24;
        for _ in 0..8 {
            state = (state << 1)
                ^ (if state & 0x8000_0000 != 0 {
                    MSO_POLYNOMIAL
                } else {
                    0
                });
        }
    }
    state
}

/// Maps each committed file-node-list identity to its declared node count.
pub fn read_transaction_log(
    file: &[u8],
    header: &FileHeader,
    options: &ReaderOptions,
) -> OrResult<HashMap<u32, u32>> {
    let Some(current_first) = header.transaction_log else {
        return Err(OneNoteError::new(
            "ONENOTE_TRANSACTION_LOG_HEADER",
            "The revision-store header does not expose a complete transaction log reference.",
        ));
    };
    let Some(transaction_count) = header.transaction_count else {
        return Err(OneNoteError::new(
            "ONENOTE_TRANSACTION_LOG_HEADER",
            "The revision-store header does not expose a complete transaction log reference.",
        ));
    };
    let Some(expected_file_length) = header.expected_file_length else {
        return Err(OneNoteError::new(
            "ONENOTE_TRANSACTION_LOG_HEADER",
            "The revision-store header does not expose a complete transaction log reference.",
        ));
    };

    let mut current: FileChunkReference = current_first;
    let mut completed_transactions: u64 = 0;
    let mut fragment_count: u64 = 0;
    let mut entry_count: u64 = 0;
    let mut running_crc: u32 = 0;
    let mut visited_offsets: HashSet<u64> = HashSet::new();
    let mut node_counts: HashMap<u32, u32> = HashMap::new();

    while completed_transactions < transaction_count as u64 {
        if current.is_nil
            || (current.offset == 0 && current.length == 0)
            || (current.length as u64) < TRANSACTION_ENTRY_LENGTH + NEXT_FRAGMENT_LENGTH
        {
            return Err(OneNoteError::at(
                "ONENOTE_TRANSACTION_LOG_TRUNCATED",
                "The transaction log ended before all committed transactions were found.",
                current.offset,
            ));
        }
        fragment_count += 1;
        if fragment_count > options.max_transaction_log_fragments {
            return Err(OneNoteError::at(
                "ONENOTE_TRANSACTION_FRAGMENT_LIMIT",
                "The transaction-log fragment limit was exceeded.",
                current.offset,
            ));
        }
        if visited_offsets.contains(&current.offset) {
            return Err(OneNoteError::at(
                "ONENOTE_TRANSACTION_FRAGMENT_CYCLE",
                "The transaction-log fragment chain contains a cycle.",
                current.offset,
            ));
        }
        visited_offsets.insert(current.offset);

        if current.offset > expected_file_length
            || (current.length as u64) > expected_file_length - current.offset
        {
            return Err(OneNoteError::at(
                "ONENOTE_TRANSACTION_FRAGMENT_BOUNDS",
                "A transaction-log fragment lies outside the declared file length.",
                current.offset,
            ));
        }
        if current.offset + current.length as u64 > file.len() as u64 {
            return Err(OneNoteError::at(
                "ONENOTE_TRANSACTION_FRAGMENT_TRUNCATED",
                "The file ended while reading a transaction-log fragment.",
                current.offset,
            ));
        }

        let data =
            &file[current.offset as usize..(current.offset + current.length as u64) as usize];
        let entry_bytes = ((data.len() as u64 - NEXT_FRAGMENT_LENGTH) / TRANSACTION_ENTRY_LENGTH)
            * TRANSACTION_ENTRY_LENGTH;
        let mut offset: u64 = 0;

        while offset < entry_bytes && completed_transactions < transaction_count as u64 {
            entry_count += 1;
            if entry_count > options.max_transaction_entries {
                return Err(OneNoteError::at(
                    "ONENOTE_TRANSACTION_ENTRY_LIMIT",
                    "The transaction-entry limit was exceeded.",
                    current.offset + offset,
                ));
            }

            let source_id = read_uint32(data, offset)?;
            let value = read_uint32(data, offset + 4)?;

            if source_id == 1 {
                if options.validate_transaction_checksums && value != running_crc {
                    return Err(OneNoteError::at(
                        "ONENOTE_TRANSACTION_CHECKSUM",
                        "A committed transaction has an invalid sentinel checksum.",
                        current.offset + offset + 4,
                    ));
                }
                completed_transactions += 1;
                running_crc = continue_crc(
                    running_crc,
                    data,
                    offset as usize,
                    TRANSACTION_ENTRY_LENGTH as usize,
                    header.file_kind,
                );
                offset += TRANSACTION_ENTRY_LENGTH;
                continue;
            }

            if source_id < 0x10 {
                return Err(OneNoteError::at(
                    "ONENOTE_TRANSACTION_SOURCE_ID",
                    "A transaction entry contains an invalid file-node-list identity.",
                    current.offset + offset,
                ));
            }
            if value as u64 > options.max_file_nodes {
                return Err(OneNoteError::at(
                    "ONENOTE_TRANSACTION_FILE_NODE_COUNT",
                    "A transaction entry contains an invalid file-node count.",
                    current.offset + offset + 4,
                ));
            }

            if let Some(previous_count) = node_counts.get(&source_id) {
                if value <= *previous_count {
                    return Err(OneNoteError::at(
                        "ONENOTE_TRANSACTION_FILE_NODE_SEQUENCE",
                        "A transaction entry does not increase its file-node-list count.",
                        current.offset + offset + 4,
                    ));
                }
            }

            node_counts.insert(source_id, value);
            running_crc = continue_crc(
                running_crc,
                data,
                offset as usize,
                TRANSACTION_ENTRY_LENGTH as usize,
                header.file_kind,
            );
            offset += TRANSACTION_ENTRY_LENGTH;
        }

        if completed_transactions >= transaction_count as u64 {
            break;
        }
        current = read_file_chunk_reference_64x32(data, entry_bytes)?;
    }

    if node_counts.is_empty() {
        return Err(OneNoteError::new(
            "ONENOTE_TRANSACTION_LOG_EMPTY",
            "The committed transaction log declares no file-node lists.",
        ));
    }

    Ok(node_counts)
}
