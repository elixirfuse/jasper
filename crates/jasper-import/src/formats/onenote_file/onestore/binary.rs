//! Little-endian MS-ONESTORE reads over borrowed byte slices; offsets that
//! a 53-bit-safe reader would reject are refused (port of `binary.ts`).

use super::super::errors::{OneNoteError, OrResult};

/// Upper bound kept from the reference reader's safe-integer budget.
pub const MAX_SAFE_INTEGER: u64 = (1u64 << 53) - 1;

pub fn ensure_range(data: &[u8], offset: u64, length: u64) -> OrResult<()> {
    if length > data.len() as u64 || offset > data.len() as u64 - length {
        return Err(OneNoteError::at(
            "ONENOTE_TRUNCATED_STRUCTURE",
            "The OneNote file ended before a required structure could be read.",
            offset,
        ));
    }
    Ok(())
}

pub fn read_uint16(data: &[u8], offset: u64) -> OrResult<u16> {
    ensure_range(data, offset, 2)?;
    Ok(u16::from_le_bytes([
        data[offset as usize],
        data[offset as usize + 1],
    ]))
}

pub fn read_uint32(data: &[u8], offset: u64) -> OrResult<u32> {
    ensure_range(data, offset, 4)?;
    let at = offset as usize;
    Ok(u32::from_le_bytes([
        data[at],
        data[at + 1],
        data[at + 2],
        data[at + 3],
    ]))
}

pub fn read_uint64(data: &[u8], offset: u64) -> OrResult<u64> {
    let low = read_uint32(data, offset)? as u64;
    let high = read_uint32(data, offset + 4)? as u64;

    if high > 0x1fffff {
        return Err(OneNoteError::at(
            "ONENOTE_OFFSET_RANGE",
            "A OneNote file offset exceeds the supported range.",
            offset,
        ));
    }

    Ok(high << 32 | low)
}

pub fn is_all_ones(data: &[u8], offset: u64, length: u64) -> OrResult<bool> {
    ensure_range(data, offset, length)?;
    let at = offset as usize;
    let end = at + length as usize;
    Ok(data[at..end].iter().all(|byte| *byte == 0xff))
}

pub fn read_unsigned(data: &[u8], offset: u64, length: u64) -> OrResult<u64> {
    ensure_range(data, offset, length)?;
    let mut value: u64 = 0;
    for index in (0..length).rev() {
        value = (value << 8) | data[offset as usize + index as usize] as u64;
    }
    if value > MAX_SAFE_INTEGER {
        return Err(OneNoteError::at(
            "ONENOTE_OFFSET_RANGE",
            "A OneNote file offset exceeds the supported range.",
            offset,
        ));
    }
    Ok(value)
}

pub fn bytes_equal(data: &[u8], offset: u64, expected: &[u8]) -> OrResult<bool> {
    ensure_range(data, offset, expected.len() as u64)?;
    let at = offset as usize;
    Ok(&data[at..at + expected.len()] == expected)
}

/// Reads the mixed-endian GUID layout used by .NET.
pub fn read_guid(data: &[u8], offset: u64) -> OrResult<String> {
    ensure_range(data, offset, 16)?;
    let at = offset as usize;
    let hex = |index: usize| format!("{:02x}", data[at + index]);
    Ok(format!(
        "{}{}{}{}-{}{}-{}{}-{}{}-{}{}{}{}{}{}",
        hex(3),
        hex(2),
        hex(1),
        hex(0),
        hex(5),
        hex(4),
        hex(7),
        hex(6),
        hex(8),
        hex(9),
        hex(10),
        hex(11),
        hex(12),
        hex(13),
        hex(14),
        hex(15),
    ))
}

pub const EMPTY_GUID: &str = "00000000-0000-0000-0000-000000000000";

/// A 64-bit offset / 32-bit length chunk reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileChunkReference {
    pub offset: u64,
    pub length: u32,
    pub is_nil: bool,
}

pub fn read_file_chunk_reference_64x32(data: &[u8], offset: u64) -> OrResult<FileChunkReference> {
    let length = read_uint32(data, offset + 8)?;

    if is_all_ones(data, offset, 8)? && length == 0 {
        return Ok(FileChunkReference {
            offset: 0,
            length: 0,
            is_nil: true,
        });
    }

    Ok(FileChunkReference {
        offset: read_uint64(data, offset)?,
        length,
        is_nil: false,
    })
}

pub fn is_zero_reference(reference: &FileChunkReference) -> bool {
    !reference.is_nil && reference.offset == 0 && reference.length == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_le_primitives() {
        let data = [0x34, 0x12, 0xcd, 0xab, 0xef, 0x01, 0x00, 0x00];
        assert_eq!(read_uint16(&data, 0).unwrap(), 0x1234);
        assert_eq!(read_uint32(&data, 0).unwrap(), 0xabcd1234);
        assert_eq!(read_uint64(&data, 0).unwrap(), 0x0000_01ef_abcd_1234);
    }

    #[test]
    fn guid_layout_is_mixed_endian() {
        let mut data = [0u8; 16];
        data[0] = 0x01;
        data[1] = 0x02;
        data[2] = 0x03;
        data[3] = 0x04;
        data[4] = 0xaa;
        data[5] = 0xbb;
        data[6] = 0xcc;
        data[7] = 0xdd;
        assert_eq!(
            read_guid(&data, 0).unwrap(),
            "04030201-bbaa-ddcc-0000-000000000000"
        );
    }

    #[test]
    fn nil_reference_is_all_ones() {
        let mut data = [0u8; 12];
        for byte in data.iter_mut().take(8) {
            *byte = 0xff;
        }
        let reference = read_file_chunk_reference_64x32(&data, 0).unwrap();
        assert!(reference.is_nil);
    }

    #[test]
    fn truncated_reads_error() {
        let data = [0u8; 4];
        assert!(read_uint32(&data, 2).is_err());
        assert!(read_guid(&data, 8).is_err());
    }

    #[test]
    fn oversized_offsets_are_refused() {
        let mut data = [0u8; 12];
        data[4] = 0x20; // high word 0x20 > 0x1fffff? no; use a bigger value
        data[7] = 0x20;
        assert!(read_uint64(&data, 0).is_err());
        let wide = [0xffu8; 9];
        assert!(read_unsigned(&wide, 0, 9).is_err());
    }
}
