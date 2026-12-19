//! Inspects OLE compound documents (.onex) far enough to tell a
//! rights-protected file from one this importer does not recognise (port
//! of `onex.ts`).

use super::errors::{OneNoteError, OrResult};
use super::onestore::binary::{read_uint16, read_uint32};
use super::onestore::objects::utf16le_decode;

const SIGNATURE: [u8; 8] = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
const DIRECTORY_ENTRY_LENGTH: u64 = 128;
const MAX_DIRECTORY_SECTORS: usize = 4096;

/// What a compound document turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OnexKind {
    RightsProtected,
    Unrecognised,
}

pub(crate) fn is_compound_file(data: &[u8]) -> bool {
    data.len() >= SIGNATURE.len() && data[..SIGNATURE.len()] == SIGNATURE
}

pub(crate) fn inspect_onex(data: &[u8]) -> OrResult<OnexKind> {
    if !is_compound_file(data) {
        return Err(OneNoteError::new(
            "ONENOTE_ONEX_SIGNATURE",
            "The .onex file is not an OLE compound file.",
        ));
    }

    // MS-CFB allows only 512- or 4096-byte sectors (shift 9 or 12). Any
    // other shift either overflows `1 << shift` (64 and up) or the
    // `(sector + 1) * sector_size` offsets below, and both panic.
    let sector_shift = read_uint16(data, 30)?;
    if sector_shift != 9 && sector_shift != 12 {
        return Err(OneNoteError::new(
            "ONENOTE_ONEX_SECTOR_SIZE",
            "The .onex file declares an invalid compound-file sector size.",
        ));
    }
    let sector_size = 1u64 << sector_shift;
    let fat_sector_count = read_uint32(data, 44)?;
    let first_directory_sector = read_uint32(data, 48)?;

    let mut fat: Vec<u32> = Vec::new();
    for index in 0..fat_sector_count.min(109) {
        let sector = read_uint32(data, 76 + index as u64 * 4)?;
        let base = (sector as u64 + 1) * sector_size;
        if base + sector_size > data.len() as u64 {
            break;
        }
        let mut offset = 0u64;
        while offset < sector_size {
            fat.push(read_uint32(data, base + offset)?);
            offset += 4;
        }
    }

    const PROTECTED_BY: [&str; 3] = [
        "EncryptedPackage",
        "DRMEncryptedTransform",
        "DRMEncryptedDataSpace",
    ];
    let mut seen = std::collections::HashSet::new();
    let mut sector = first_directory_sector;

    while (sector as u64) < 0xffff_fffa
        && !seen.contains(&sector)
        && seen.len() < MAX_DIRECTORY_SECTORS
    {
        seen.insert(sector);

        let base = (sector as u64 + 1) * sector_size;
        if base + sector_size > data.len() as u64 {
            break;
        }

        let mut offset = 0u64;
        while offset < sector_size {
            let name_length = read_uint16(data, base + offset + 64)?;
            // MS-CFB DirectoryEntryName is a fixed 64-byte slot before offset +64.
            if (2..=64).contains(&name_length)
                && name_length.is_multiple_of(2)
                && data[(base + offset + 66) as usize] != 0
            {
                let start = (base + offset) as usize;
                let end = start + name_length as usize - 2;
                if end <= data.len() {
                    let name = utf16le_decode(&data[start..end]);
                    if PROTECTED_BY.contains(&name.as_str()) {
                        return Ok(OnexKind::RightsProtected);
                    }
                }
            }
            offset += DIRECTORY_ENTRY_LENGTH;
        }

        sector = fat.get(sector as usize).copied().unwrap_or(0xffff_fffe);
    }

    Ok(OnexKind::Unrecognised)
}
