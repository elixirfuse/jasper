//! Reads `.onepkg` Cabinet archives (exact port of the reference
//! `cabinet/cabinet.ts`).

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

use super::errors::{OneNoteError, OrResult};
use super::lzx::lzx_decompress;

const COMPRESSION_NONE: u16 = 0x0000;
const COMPRESSION_MSZIP: u16 = 0x0001;
const COMPRESSION_LZX: u16 = 0x0003;
const COMPRESSION_MASK: u16 = 0x000f;
const FLAG_PREVIOUS_CABINET: u16 = 0x0001;
const FLAG_NEXT_CABINET: u16 = 0x0002;
const FLAG_RESERVE_PRESENT: u16 = 0x0004;
const UTF_NAME_ATTRIBUTE: u16 = 0x0080;
/// Maximum allowed expanded-to-compressed ratio once a compressed CAB folder
/// exceeds 10 MiB, preventing zip/LZX-bomb amplification.
const MAX_COMPRESSION_RATIO: i64 = 100;
const RATIO_CHECK_FLOOR_BYTES: i64 = 10 * 1024 * 1024;

/// Budgets bounding how much of a hostile archive is expanded.
#[derive(Debug, Clone)]
pub(crate) struct CabinetLimits {
    pub max_expanded_bytes: i64,
    pub max_entry_bytes: i64,
    pub max_entries: usize,
}

impl Default for CabinetLimits {
    fn default() -> Self {
        Self {
            max_expanded_bytes: 2 * 1024 * 1024 * 1024,
            max_entry_bytes: 512 * 1024 * 1024,
            max_entries: 4096,
        }
    }
}

/// One expanded archive entry.
#[derive(Debug, Clone)]
pub(crate) struct CabinetEntry {
    pub name: String,
    pub data: Vec<u8>,
}

/// Entry metadata from [`read_cabinet_index`].
#[derive(Debug, Clone)]
pub(crate) struct CabinetIndexEntry {
    pub name: String,
    pub length: u32,
    pub folder_index: u16,
    pub folder_offset: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct CabinetIndex {
    pub entries: Vec<CabinetIndexEntry>,
}

#[derive(Debug, Clone, Copy)]
struct FolderHeader {
    data_offset: u32,
    block_count: u16,
    compression: u16,
}

#[derive(Debug, Clone)]
struct FileHeader {
    length: u32,
    folder_offset: u32,
    folder_index: u16,
    name: String,
}

fn cabinet_checksum(data: &[u8], offset: usize, count: usize) -> u32 {
    let end = offset + count;
    let mut checksum: u32 = 0;
    let mut offset = offset;

    while offset + 4 <= end {
        checksum ^= u32::from_le_bytes([
            data[offset],
            data[offset + 1],
            data[offset + 2],
            data[offset + 3],
        ]);
        offset += 4;
    }

    let mut remainder: u32 = 0;
    while offset < end {
        remainder = (remainder << 8) | data[offset] as u32;
        offset += 1;
    }
    checksum ^ remainder
}

fn ensure(data: &[u8], offset: usize, length: usize, structure: &str) -> OrResult<()> {
    if length > data.len() || offset > data.len() - length {
        return Err(OneNoteError::at(
            "ONENOTE_CAB_TRUNCATED",
            format!("The .onepkg archive ended inside {structure}."),
            offset as u64,
        ));
    }
    Ok(())
}

fn read_uint16(data: &[u8], offset: usize) -> OrResult<u16> {
    ensure(data, offset, 2, "integer")?;
    Ok(u16::from_le_bytes([data[offset], data[offset + 1]]))
}

fn read_uint32(data: &[u8], offset: usize) -> OrResult<u32> {
    ensure(data, offset, 4, "integer")?;
    Ok(u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ]))
}

fn read_c_string(data: &[u8], offset: usize, utf8: bool) -> OrResult<(String, usize)> {
    let mut end = offset;
    while end < data.len() && data[end] != 0 {
        end += 1;
    }
    if end >= data.len() {
        return Err(OneNoteError::at(
            "ONENOTE_CAB_STRING",
            "A CAB string is not null-terminated.",
            offset as u64,
        ));
    }

    let bytes = &data[offset..end];
    let value = if utf8 {
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        // `String.fromCharCode(...bytes)`: each byte becomes a UTF-16 unit.
        bytes.iter().map(|&b| b as char).collect()
    };

    Ok((value, end + 1))
}

fn decompress_folder(
    cabinet: &[u8],
    folder: &FolderHeader,
    data_reserve: usize,
    max_expanded_bytes: i64,
    required_bytes: i64,
) -> OrResult<Vec<u8>> {
    let mut offset = folder.data_offset as usize;
    let mut blocks: Vec<&[u8]> = Vec::new();
    let mut sizes: Vec<usize> = Vec::new();
    let mut total: i64 = 0;
    let mut total_compressed: i64 = 0;
    let is_compressed = (folder.compression & COMPRESSION_MASK) != COMPRESSION_NONE;

    for _ in 0..folder.block_count {
        ensure(cabinet, offset, 8, "CFDATA")?;
        let declared_checksum = read_uint32(cabinet, offset)?;
        let compressed_length = read_uint16(cabinet, offset + 4)? as usize;
        let expanded_length = read_uint16(cabinet, offset + 6)? as usize;
        let data_offset = offset
            .checked_add(8)
            .and_then(|v| v.checked_add(data_reserve))
            .ok_or_else(|| {
                OneNoteError::at(
                    "ONENOTE_CAB_TRUNCATED",
                    "The CAB data block offset overflows.",
                    offset as u64,
                )
            })?;
        ensure(cabinet, data_offset, compressed_length, "CFDATA payload")?;

        // Undecoded blocks cannot be checksummed.
        if declared_checksum != 0 && total < required_bytes {
            let actual =
                cabinet_checksum(cabinet, offset + 4, 4 + data_reserve + compressed_length);
            if actual != declared_checksum {
                return Err(OneNoteError::at(
                    "ONENOTE_CAB_CHECKSUM",
                    "A CAB data block has an invalid checksum.",
                    offset as u64,
                ));
            }
        }

        blocks.push(&cabinet[data_offset..data_offset + compressed_length]);
        sizes.push(expanded_length);
        total += expanded_length as i64;
        total_compressed += compressed_length as i64;
        if total > max_expanded_bytes
            || (is_compressed
                && total > RATIO_CHECK_FLOOR_BYTES
                && total > total_compressed.saturating_mul(MAX_COMPRESSION_RATIO))
        {
            return Err(OneNoteError::new(
                "ONENOTE_CAB_EXPANDED_LIMIT",
                "The expanded CAB folder exceeds the configured size limit.",
            ));
        }
        offset = data_offset + compressed_length;
    }

    match folder.compression & COMPRESSION_MASK {
        COMPRESSION_NONE => {
            for (index, block) in blocks.iter().enumerate() {
                if block.len() != sizes[index] {
                    return Err(OneNoteError::new(
                        "ONENOTE_CAB_UNCOMPRESSED",
                        "An uncompressed CAB block has inconsistent sizes.",
                    ));
                }
            }
            let mut output = vec![0u8; total as usize];
            let mut output_offset = 0usize;
            for block in &blocks {
                output[output_offset..output_offset + block.len()].copy_from_slice(block);
                output_offset += block.len();
            }
            Ok(output)
        }
        COMPRESSION_LZX => lzx_decompress(
            &blocks,
            &sizes,
            ((folder.compression >> 8) & 0x1f) as u32,
            max_expanded_bytes,
            Some(required_bytes.max(0) as usize),
        ),
        COMPRESSION_MSZIP => Err(OneNoteError::new(
            "ONENOTE_CAB_MSZIP",
            "MSZIP-compressed .onepkg archives are not supported yet.",
        )),
        _ => Err(OneNoteError::new(
            "ONENOTE_CAB_COMPRESSION",
            "The .onepkg CAB uses an unsupported compression method.",
        )),
    }
}

struct CabinetLayout {
    folders: Vec<FolderHeader>,
    files: Vec<FileHeader>,
    data_reserve: usize,
}

fn read_layout(data: &[u8], limits: &CabinetLimits) -> OrResult<CabinetLayout> {
    if data.len() < 36 || data[0] != 0x4d || data[1] != 0x53 || data[2] != 0x43 || data[3] != 0x46 {
        return Err(OneNoteError::new(
            "ONENOTE_CAB_SIGNATURE",
            "The .onepkg file is not a Microsoft Cabinet archive.",
        ));
    }

    let declared_size = read_uint32(data, 8)?;
    let files_offset = read_uint32(data, 16)?;
    let folder_count = read_uint16(data, 26)?;
    let file_count = read_uint16(data, 28)?;
    let flags = read_uint16(data, 30)?;

    if declared_size as usize > data.len()
        || folder_count < 1
        || file_count as usize > limits.max_entries
    {
        return Err(OneNoteError::new(
            "ONENOTE_CAB_HEADER",
            "The CAB header contains invalid sizes or entry counts.",
        ));
    }

    let mut offset = 36usize;
    let mut folder_reserve = 0usize;
    let mut data_reserve = 0usize;

    if flags & FLAG_RESERVE_PRESENT != 0 {
        ensure(data, offset, 4, "CAB reserve header")?;
        let header_reserve = read_uint16(data, offset)? as usize;
        folder_reserve = data[offset + 2] as usize;
        data_reserve = data[offset + 3] as usize;
        offset += 4 + header_reserve;
        ensure(data, offset, 0, "CAB reserve header")?;
    }
    if flags & FLAG_PREVIOUS_CABINET != 0 {
        offset = read_c_string(data, offset, false)?.1;
        offset = read_c_string(data, offset, false)?.1;
    }
    if flags & FLAG_NEXT_CABINET != 0 {
        offset = read_c_string(data, offset, false)?.1;
        offset = read_c_string(data, offset, false)?.1;
    }

    let mut folders = Vec::new();
    for _ in 0..folder_count {
        ensure(data, offset, 8, "CFFOLDER")?;
        folders.push(FolderHeader {
            data_offset: read_uint32(data, offset)?,
            block_count: read_uint16(data, offset + 4)?,
            compression: read_uint16(data, offset + 6)?,
        });
        offset += 8 + folder_reserve;
    }

    offset = files_offset as usize;
    let mut files = Vec::new();
    for _ in 0..file_count {
        ensure(data, offset, 16, "CFFILE")?;
        let length = read_uint32(data, offset)?;
        let folder_offset = read_uint32(data, offset + 4)?;
        let folder_index = read_uint16(data, offset + 8)?;
        let attributes = read_uint16(data, offset + 14)?;
        let (name, next_offset) =
            read_c_string(data, offset + 16, attributes & UTF_NAME_ATTRIBUTE != 0)?;

        if length as i64 > limits.max_entry_bytes {
            return Err(OneNoteError::new(
                "ONENOTE_CAB_ENTRY_LIMIT",
                "A .onepkg entry exceeds the configured size limit.",
            ));
        }

        files.push(FileHeader {
            length,
            folder_offset,
            folder_index,
            name,
        });
        offset = next_offset;
    }

    Ok(CabinetLayout {
        folders,
        files,
        data_reserve,
    })
}

/// Names every entry without expanding any of them.
pub(crate) fn read_cabinet_index(data: &[u8], limits: &CabinetLimits) -> OrResult<CabinetIndex> {
    let layout = read_layout(data, limits)?;

    Ok(CabinetIndex {
        entries: layout
            .files
            .iter()
            .map(|file| CabinetIndexEntry {
                name: file.name.clone(),
                length: file.length,
                folder_index: file.folder_index,
                folder_offset: file.folder_offset,
            })
            .collect(),
    })
}

/// Expands selected entries, stopping after the last needed LZX byte.
pub(crate) fn read_cabinet(
    data: &[u8],
    limits: &CabinetLimits,
    wanted: Option<&dyn Fn(&str) -> bool>,
) -> OrResult<Vec<CabinetEntry>> {
    let layout = read_layout(data, limits)?;
    let selected: Vec<&FileHeader> = layout
        .files
        .iter()
        .filter(|file| wanted.is_none_or(|wanted| wanted(&file.name)))
        .collect();

    let mut required_bytes = vec![0i64; layout.folders.len()];
    let mut files_by_folder: Vec<Vec<(usize, &FileHeader)>> =
        vec![Vec::new(); layout.folders.len()];
    for (sel_idx, &file) in selected.iter().enumerate() {
        let index = file.folder_index as usize;
        if index >= layout.folders.len() {
            return Err(OneNoteError::new(
                "ONENOTE_CAB_FOLDER",
                "A .onepkg entry references a missing or continued CAB folder.",
            ));
        }
        required_bytes[index] =
            required_bytes[index].max(file.folder_offset as i64 + file.length as i64);
        files_by_folder[index].push((sel_idx, file));
    }

    let mut ordered_entries: Vec<Option<CabinetEntry>> = vec![None; selected.len()];
    let mut total_expanded: i64 = 0;
    let mut total_extracted_bytes: i64 = 0;
    for (index, folder) in layout.folders.iter().enumerate() {
        if files_by_folder[index].is_empty() || required_bytes[index] == 0 {
            continue;
        }

        let expanded = decompress_folder(
            data,
            folder,
            layout.data_reserve,
            limits.max_expanded_bytes - total_expanded,
            required_bytes[index],
        )?;
        total_expanded += expanded.len() as i64;
        if total_expanded > limits.max_expanded_bytes {
            return Err(OneNoteError::new(
                "ONENOTE_CAB_EXPANDED_LIMIT",
                "The expanded .onepkg archive exceeds the configured size limit.",
            ));
        }

        for &(sel_idx, file) in &files_by_folder[index] {
            let start = file.folder_offset as usize;
            let Some(end) = start.checked_add(file.length as usize) else {
                return Err(OneNoteError::new(
                    "ONENOTE_CAB_ENTRY_RANGE",
                    "A .onepkg entry extends past its CAB folder.",
                ));
            };
            if start > expanded.len() || end > expanded.len() {
                return Err(OneNoteError::new(
                    "ONENOTE_CAB_ENTRY_RANGE",
                    "A .onepkg entry extends past its CAB folder.",
                ));
            }
            if file.length as i64 > limits.max_expanded_bytes - total_extracted_bytes {
                return Err(OneNoteError::new(
                    "ONENOTE_CAB_EXPANDED_LIMIT",
                    "The extracted .onepkg entries exceed the configured size limit.",
                ));
            }

            total_extracted_bytes += file.length as i64;
            ordered_entries[sel_idx] = Some(CabinetEntry {
                name: file.name.clone(),
                data: expanded[start..end].to_vec(),
            });
        }
        // `expanded` is dropped here before the next folder is decompressed.
    }

    Ok(ordered_entries.into_iter().flatten().collect())
}
