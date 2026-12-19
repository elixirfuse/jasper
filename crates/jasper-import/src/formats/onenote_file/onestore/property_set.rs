//! Reads ordered property-reference streams (port of `property-set.ts`).

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

use super::super::errors::{OneNoteError, OrResult};
use super::binary::read_uint16 as read_le_uint16;
use super::binary::read_uint32 as read_le_uint32;
use super::file_header::ExtendedGuid;
use super::options::ReaderOptions;
use std::collections::HashMap;

/// One parsed property value.
#[derive(Debug, Clone, Default)]
pub struct PropertyValue {
    pub raw_id: u32,
    pub index: usize,
    pub boolean_value: Option<bool>,
    pub scalar_value: Option<u64>,
    pub data: Option<Vec<u8>>,
    pub referenced_ids: Option<Vec<ExtendedGuid>>,
    pub child_property_id: Option<u32>,
    pub child_property_sets: Option<Vec<PropertySet>>,
}

/// A parsed property set: an ordered list of properties.
#[derive(Debug, Clone, Default)]
pub struct PropertySet {
    pub properties: Vec<PropertyValue>,
    pub encoded_length: usize,
}

#[derive(Debug, Clone)]
struct ReferenceStream {
    ids: Vec<ExtendedGuid>,
    #[allow(dead_code)]
    extended_streams_present: bool,
    osid_stream_not_present: bool,
}

fn empty_stream() -> ReferenceStream {
    ReferenceStream {
        ids: Vec::new(),
        extended_streams_present: false,
        osid_stream_not_present: true,
    }
}

struct Cursor<'a> {
    data: &'a [u8],
    global_ids: &'a HashMap<u32, String>,
    options: &'a ReaderOptions,
    absolute_offset: u64,
    position: usize,
    total_properties: u64,
}

impl<'a> Cursor<'a> {
    fn error(&self, code: &'static str, message: impl Into<String>) -> OneNoteError {
        OneNoteError::at(code, message, self.absolute_offset + self.position as u64)
    }

    fn read_reference_stream(&mut self) -> OrResult<ReferenceStream> {
        let header = self.read_uint32()?;
        let count = header & 0x00ff_ffff;

        if (header & 0x3f00_0000) != 0 || count as u64 > self.options.max_objects {
            return Err(self.error(
                "ONENOTE_OBJECT_STREAM_HEADER",
                "An object-reference stream header is invalid or exceeds the object limit.",
            ));
        }

        let remaining = self.data.len().saturating_sub(self.position);
        let mut ids = Vec::with_capacity((count as usize).min(remaining).min(1_024));
        for _ in 0..count {
            ids.push(self.read_compact_id()?);
        }

        Ok(ReferenceStream {
            ids,
            extended_streams_present: (header & 0x4000_0000) != 0,
            osid_stream_not_present: (header & 0x8000_0000) != 0,
        })
    }

    fn read_property_set(
        &mut self,
        counters: &mut ReferenceCounters,
        depth: u32,
    ) -> OrResult<PropertySet> {
        if depth >= self.options.max_property_set_depth {
            return Err(self.error(
                "ONENOTE_PROPERTY_DEPTH",
                "The nested property-set depth limit was exceeded.",
            ));
        }

        let start = self.position;
        let count = self.read_uint16()?;
        if count as u64 > self.options.max_properties_per_object
            || self.total_properties
                > self
                    .options
                    .max_properties_per_object
                    .saturating_sub(count as u64)
        {
            return Err(self.error(
                "ONENOTE_PROPERTY_LIMIT",
                "The property count exceeds the configured per-object limit.",
            ));
        }
        self.total_properties += count as u64;

        let mut raw_ids = Vec::with_capacity((count as usize).min(1_024));
        for _ in 0..count {
            raw_ids.push(self.read_uint32()?);
        }

        let mut properties: Vec<PropertyValue> = Vec::with_capacity((count as usize).min(1_024));
        for (index, raw_id) in raw_ids.into_iter().enumerate() {
            let mut property = PropertyValue {
                raw_id,
                index,
                ..Default::default()
            };
            let representation = (raw_id >> 26) & 0x1f;

            match representation {
                0x01 => {}
                0x02 => {
                    property.boolean_value = Some((raw_id & 0x8000_0000) != 0);
                }
                0x03 => self.set_scalar(&mut property, 1)?,
                0x04 => self.set_scalar(&mut property, 2)?,
                0x05 => self.set_scalar(&mut property, 4)?,
                0x06 => self.set_scalar(&mut property, 8)?,
                0x07 => {
                    let length = self.read_uint32()?;
                    if length >= 0x4000_0000 {
                        return Err(self.error(
                            "ONENOTE_PROPERTY_DATA_LENGTH",
                            "A length-prefixed property value is too large.",
                        ));
                    }
                    property.data = Some(self.read_bytes(length as usize)?.to_vec());
                }
                0x08 => property.referenced_ids = Some(counters.take_oids(1, self)?),
                0x09 => {
                    let count = self.read_reference_count()?;
                    property.referenced_ids = Some(counters.take_oids(count, self)?);
                }
                0x0a => property.referenced_ids = Some(counters.take_osids(1, self)?),
                0x0b => {
                    let count = self.read_reference_count()?;
                    property.referenced_ids = Some(counters.take_osids(count, self)?);
                }
                0x0c => property.referenced_ids = Some(counters.take_contexts(1, self)?),
                0x0d => {
                    let count = self.read_reference_count()?;
                    property.referenced_ids = Some(counters.take_contexts(count, self)?);
                }
                0x10 => {
                    let child_count = self.read_reference_count()?;
                    if child_count == 0 {
                        property.child_property_sets = Some(Vec::new());
                    } else {
                        let child_property_id = self.read_uint32()?;
                        if ((child_property_id >> 26) & 0x1f) != 0x11 {
                            return Err(self.error(
                                "ONENOTE_PROPERTY_ARRAY_TYPE",
                                "A property-set array does not declare PropertySet element values.",
                            ));
                        }

                        property.child_property_id = Some(child_property_id);
                        let remaining = self.data.len().saturating_sub(self.position);
                        let mut children =
                            Vec::with_capacity((child_count as usize).min(remaining).min(256));
                        for _ in 0..child_count {
                            children.push(self.read_property_set(counters, depth + 1)?);
                        }
                        property.child_property_sets = Some(children);
                    }
                }
                0x11 => {
                    property.child_property_sets =
                        Some(vec![self.read_property_set(counters, depth + 1)?]);
                }
                _ => {
                    return Err(self.error(
                        "ONENOTE_PROPERTY_TYPE",
                        format!(
                            "The property set contains an unsupported representation type 0x{representation:02x}."
                        ),
                    ));
                }
            }

            properties.push(property);
        }

        Ok(PropertySet {
            encoded_length: self.position - start,
            properties,
        })
    }

    fn set_scalar(&mut self, property: &mut PropertyValue, byte_count: usize) -> OrResult<()> {
        let bytes = self.read_bytes(byte_count)?;

        let mut value: u64 = 0;
        for index in (0..bytes.len()).rev() {
            value = (value << 8) | bytes[index] as u64;
        }
        property.scalar_value = Some(value);
        property.data = Some(bytes.to_vec());
        Ok(())
    }

    fn read_reference_count(&mut self) -> OrResult<u32> {
        let count = self.read_uint32()?;
        if count as u64 > self.options.max_objects {
            return Err(self.error(
                "ONENOTE_REFERENCE_COUNT",
                "A property reference count exceeds the configured object limit.",
            ));
        }
        Ok(count)
    }

    fn read_compact_id(&mut self) -> OrResult<ExtendedGuid> {
        let compact = self.read_uint32()?;
        let value = compact & 0xff;
        let index = compact >> 8;
        let identifier = self
            .global_ids
            .get(&index)
            .ok_or_else(|| {
                self.error(
                    "ONENOTE_COMPACT_ID",
                    "A property reference uses a missing global-identification table entry.",
                )
            })?
            .clone();

        Ok(ExtendedGuid {
            identifier,
            value,
            encoded_length: 4,
        })
    }

    fn read_uint16(&mut self) -> OrResult<u16> {
        self.ensure(2)?;
        let value = read_le_uint16(self.data, self.position as u64)?;
        self.position += 2;
        Ok(value)
    }

    fn read_uint32(&mut self) -> OrResult<u32> {
        self.ensure(4)?;
        let value = read_le_uint32(self.data, self.position as u64)?;
        self.position += 4;
        Ok(value)
    }

    fn read_bytes(&mut self, length: usize) -> OrResult<&'a [u8]> {
        self.ensure(length)?;
        let slice = &self.data[self.position..self.position + length];
        self.position += length;
        Ok(slice)
    }

    fn ensure(&self, length: usize) -> OrResult<()> {
        if length as u64 > self.data.len() as u64
            || (self.position as u64) > self.data.len() as u64 - length as u64
        {
            return Err(self.error(
                "ONENOTE_TRUNCATED_PROPERTY_SET",
                "The object data ended inside a property set.",
            ));
        }
        Ok(())
    }
}

struct ReferenceCounters {
    oids: Vec<ExtendedGuid>,
    osids: Vec<ExtendedGuid>,
    contexts: Vec<ExtendedGuid>,
    oid_index: usize,
    osid_index: usize,
    context_index: usize,
}

impl ReferenceCounters {
    fn take_oids(&mut self, count: u32, cursor: &Cursor<'_>) -> OrResult<Vec<ExtendedGuid>> {
        let taken = self.take(&self.oids, self.oid_index, count, cursor, "object")?;
        self.oid_index += count as usize;
        Ok(taken)
    }

    fn take_osids(&mut self, count: u32, cursor: &Cursor<'_>) -> OrResult<Vec<ExtendedGuid>> {
        let taken = self.take(&self.osids, self.osid_index, count, cursor, "object-space")?;
        self.osid_index += count as usize;
        Ok(taken)
    }

    fn take_contexts(&mut self, count: u32, cursor: &Cursor<'_>) -> OrResult<Vec<ExtendedGuid>> {
        let taken = self.take(&self.contexts, self.context_index, count, cursor, "context")?;
        self.context_index += count as usize;
        Ok(taken)
    }

    fn take(
        &self,
        source: &[ExtendedGuid],
        index: usize,
        count: u32,
        cursor: &Cursor<'_>,
        kind: &str,
    ) -> OrResult<Vec<ExtendedGuid>> {
        // `saturating_sub` alone lets a count larger than the whole stream
        // pass at index 0 and then slice past its end.
        if count as usize > source.len() || index > source.len() - count as usize {
            return Err(cursor.error(
                "ONENOTE_REFERENCE_STREAM",
                format!(
                    "A property consumes more {kind} identifiers than its object stream contains."
                ),
            ));
        }
        Ok(source[index..index + count as usize].to_vec())
    }
}

/// Parses one object's property set from its object-data bytes.
pub fn read_property_set(
    data: &[u8],
    global_ids: &HashMap<u32, String>,
    options: &ReaderOptions,
    absolute_offset: u64,
) -> OrResult<PropertySet> {
    let mut cursor = Cursor {
        data,
        global_ids,
        options,
        absolute_offset,
        position: 0,
        total_properties: 0,
    };
    let oids = cursor.read_reference_stream()?;
    let mut osids = empty_stream();
    let mut contexts = empty_stream();

    if !oids.osid_stream_not_present {
        osids = cursor.read_reference_stream()?;
        if osids.extended_streams_present {
            contexts = cursor.read_reference_stream()?;
        }
    }

    let mut counters = ReferenceCounters {
        oids: oids.ids,
        osids: osids.ids,
        contexts: contexts.ids,
        oid_index: 0,
        osid_index: 0,
        context_index: 0,
    };
    cursor.read_property_set(&mut counters, 0)
}
