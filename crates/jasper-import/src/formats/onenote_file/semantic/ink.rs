//! Decodes dimension-major, delta-encoded OneNote ink packets (port of
//! `ink.ts`).

use super::super::errors::{OneNoteError, OrResult};
use super::super::onestore::binary::{read_guid, read_uint32};

pub const NATIVE_UNITS_PER_HALF_INCH: f64 = 1270.0;

const X_DIMENSION: &str = "598a6a8f-52c0-4ba0-93af-af357411a561";
const Y_DIMENSION: &str = "b53f9f75-04e0-4498-a7ee-c30dbb5a9011";
#[allow(dead_code)]
const PRESSURE_DIMENSION: &str = "2d500773-f4f9-4e18-b3f2-2ce1b1a3610c";

/// Which packet dimension a stream holds, named by its GUID.
pub mod ink_dimension_id {
    pub const X: &str = super::X_DIMENSION;
    pub const Y: &str = super::Y_DIMENSION;
    #[allow(dead_code)]
    pub const PRESSURE: &str = super::PRESSURE_DIMENSION;
}

#[derive(Debug, Clone)]
pub struct InkDimension {
    pub id: String,
    pub lower: i32,
    pub upper: i32,
}

pub fn decode_dimensions(data: Option<&[u8]>) -> Vec<InkDimension> {
    let Some(data) = data else {
        return Vec::new();
    };
    if data.is_empty() {
        return Vec::new();
    }

    let mut dimensions = Vec::new();
    let mut offset = 0usize;
    while offset + 32 <= data.len() {
        dimensions.push(InkDimension {
            id: read_guid(data, offset as u64).unwrap_or_default(),
            lower: read_uint32(data, (offset + 16) as u64).unwrap_or(0) as i32,
            upper: read_uint32(data, (offset + 20) as u64).unwrap_or(0) as i32,
        });
        offset += 32;
    }

    dimensions
}

fn read_var_uint(data: &[u8], cursor: &mut usize) -> OrResult<u64> {
    let mut value: u64 = 0;
    let mut shift: u64 = 1;

    for _ in 0..10 {
        if *cursor >= data.len() {
            return Err(OneNoteError::new(
                "ONENOTE_INK_VARINT",
                "The ink path contains a truncated multi-byte integer.",
            ));
        }

        let current = data[*cursor];
        *cursor += 1;
        value += ((current & 0x7f) as u64) * shift;
        if current & 0x80 == 0 {
            return Ok(value);
        }

        shift *= 128;
        if shift > (1u64 << 53) - 1 {
            return Err(OneNoteError::new(
                "ONENOTE_INK_VARINT",
                "The ink path contains a multi-byte integer wider than supported.",
            ));
        }
    }

    Err(OneNoteError::new(
        "ONENOTE_INK_VARINT",
        "The ink path contains an invalid multi-byte integer.",
    ))
}

pub fn decode_signed_vector(data: Option<&[u8]>, maximum_values: usize) -> OrResult<Vec<i64>> {
    let Some(data) = data else {
        return Ok(Vec::new());
    };
    if data.is_empty() {
        return Ok(Vec::new());
    }

    let mut cursor = 0usize;
    let count = (read_var_uint(data, &mut cursor)? / 2) as usize;

    if count > maximum_values {
        return Err(OneNoteError::new(
            "ONENOTE_INK_PATH_LIMIT",
            "The ink path exceeds the configured property value limit.",
        ));
    }

    let mut values = Vec::with_capacity(count.min(4_096));
    for _ in 0..count {
        if cursor >= data.len() {
            return Err(OneNoteError::new(
                "ONENOTE_INK_PATH_TRUNCATED",
                "The ink path ends before all declared coordinates were decoded.",
            ));
        }

        let encoded = read_var_uint(data, &mut cursor)?;
        let magnitude = (encoded / 2) as i64;
        values.push(if encoded & 1 == 0 {
            magnitude
        } else {
            -magnitude
        });
    }

    Ok(values)
}

pub fn decode_packet_values(encoded: &[i64], start: usize, count: usize) -> Vec<i64> {
    let mut values = Vec::with_capacity(count.min(4_096));
    if count == 0 {
        return values;
    }

    let mut value = encoded[start];
    values.push(value);

    for packet in 1..count {
        // Deltas are each under 2^56, so a few hundred of them can sum
        // past i64::MAX; saturate rather than panic (debug) or wrap.
        value = value.saturating_add(encoded[start + packet]);
        values.push(value);
    }

    values
}

pub fn index_of_dimension(dimensions: &[InkDimension], id: &str) -> Option<usize> {
    dimensions.iter().position(|dimension| dimension.id == id)
}

pub fn decode_ink_color(color: Option<u32>) -> String {
    let Some(color) = color else {
        return "#000000".to_string();
    };

    let red = color & 0xff;
    let green = (color >> 8) & 0xff;
    let blue = (color >> 16) & 0xff;

    format!("#{red:02x}{green:02x}{blue:02x}")
}

pub fn decode_recognition_alternatives(data: Option<&[u8]>) -> Vec<String> {
    let Some(data) = data else {
        return Vec::new();
    };
    if data.len() < 2 {
        return Vec::new();
    }

    let text =
        super::super::onestore::objects::utf16le_decode(&data[..data.len() - (data.len() % 2)]);
    text.split('\0')
        .filter(|part| !part.is_empty())
        .map(|part| part.to_string())
        .collect()
}
