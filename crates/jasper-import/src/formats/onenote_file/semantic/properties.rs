//! Typed property readers over parsed property sets (port of
//! `properties.ts`).

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

use super::super::onestore::binary::read_uint32;
use super::super::onestore::file_header::ExtendedGuid;
use super::super::onestore::objects::utf16le_decode;
use super::super::onestore::objects::RevisionStoreObject;
use super::super::onestore::property_set::{PropertySet, PropertyValue};

pub fn find_property(set: Option<&PropertySet>, property_id: u32) -> Option<&PropertyValue> {
    let set = set?;
    let normalized = property_id & 0x7fff_ffff;
    set.properties
        .iter()
        .rev()
        .find(|property| property.raw_id & 0x7fff_ffff == normalized)
}

pub fn read_data(item: Option<&RevisionStoreObject>, property_id: u32) -> Option<&[u8]> {
    find_property(item?.property_set.as_ref(), property_id)?
        .data
        .as_deref()
}

pub fn read_references(item: Option<&RevisionStoreObject>, property_id: u32) -> Vec<ExtendedGuid> {
    let Some(item) = item else {
        return Vec::new();
    };
    find_property(item.property_set.as_ref(), property_id)
        .and_then(|property| property.referenced_ids.clone())
        .unwrap_or_default()
}

pub fn read_string(item: Option<&RevisionStoreObject>, property_id: u32) -> Option<String> {
    let data = read_data(item, property_id)?;
    if data.is_empty() {
        return None;
    }

    let even = data.len() - (data.len() % 2);
    Some(trim_trailing_nulls(utf16le_decode(&data[..even])))
}

pub fn read_single_byte_string(
    item: Option<&RevisionStoreObject>,
    property_id: u32,
) -> Option<String> {
    let data = read_data(item, property_id)?;
    if data.is_empty() {
        return None;
    }

    let value: String = data.iter().map(|&byte| byte as char).collect();
    Some(trim_trailing_nulls(value))
}

pub fn read_boolean(item: Option<&RevisionStoreObject>, property_id: u32) -> Option<bool> {
    find_property(item?.property_set.as_ref(), property_id)?.boolean_value
}

pub fn read_uint32_property(item: Option<&RevisionStoreObject>, property_id: u32) -> Option<u32> {
    find_property(item?.property_set.as_ref(), property_id)?
        .scalar_value
        .map(|value| value as u32)
}

pub fn read_float(item: Option<&RevisionStoreObject>, property_id: u32) -> Option<f32> {
    let data = read_data(item, property_id)?;
    if data.len() != 4 {
        return None;
    }
    Some(f32::from_le_bytes([data[0], data[1], data[2], data[3]]))
}

pub fn read_uint32_array(item: Option<&RevisionStoreObject>, property_id: u32) -> Vec<u32> {
    let Some(data) = read_data(item, property_id) else {
        return Vec::new();
    };
    if data.len() % 4 != 0 {
        return Vec::new();
    }

    (0..data.len())
        .step_by(4)
        .map(|index| read_uint32(data, index as u64).unwrap_or(0))
        .collect()
}

/// A Windows FILETIME, which counts 100ns ticks from 1601. Returns Unix
/// epoch milliseconds.
pub fn read_file_time(item: Option<&RevisionStoreObject>, property_id: u32) -> Option<i64> {
    let value = find_property(item?.property_set.as_ref(), property_id)?.scalar_value?;
    if value == 0 {
        return None;
    }

    Some((value / 10_000) as i64 - 11_644_473_600_000)
}

/// Seconds from 1980-01-01. Returns Unix epoch milliseconds.
pub fn read_time32(item: Option<&RevisionStoreObject>, property_id: u32) -> Option<i64> {
    read_uint32_property(item, property_id).map(|value| 315_532_800_000 + value as i64 * 1000)
}

fn trim_trailing_nulls(value: String) -> String {
    let trimmed = value.trim_end_matches('\0');
    if trimmed.len() == value.len() {
        value
    } else {
        trimmed.to_string()
    }
}
