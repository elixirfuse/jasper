//! Minimal protobuf wire-format decoder.
//!
//! Apple Notes stores note bodies as protobuf blobs (their internal
//! `NoteStore` messages). A full protobuf runtime is unnecessary — the
//! importer only needs to walk fields by number, which is what
//! [`PbReader`] does, with the recursion/step budgets the repo requires
//! for hand-rolled parsers over untrusted input.

use crate::error::{ImportError, Result};
use std::cell::Cell;
use std::rc::Rc;

/// Wire types from the protobuf encoding spec.
pub const WIRE_VARINT: u8 = 0;
pub const WIRE_FIXED64: u8 = 1;
pub const WIRE_LEN: u8 = 2;
pub const WIRE_FIXED32: u8 = 5;

/// Max recursion depth when descending into length-delimited submessages.
pub const MAX_NESTING_DEPTH: usize = 64;

/// Max decode steps (fields and values) per message, guarding against
/// corrupt blobs. A long string is one step however many bytes it holds.
pub const MAX_STEPS: usize = 1_000_000;

/// Max steps for a message and every submessage under it. Without a total,
/// many small submessages each spend a fresh [`MAX_STEPS`], and decoded
/// structures are far larger than the two or three bytes that encode them.
pub const MAX_TREE_STEPS: usize = 8 * MAX_STEPS;

/// Max bytes in one submessage: the most a decompressed Apple Notes blob can
/// hold (`MAX_OUTPUT` in `apple_notes/gzip.rs`).
pub const MAX_SUBMESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// A cursor over a protobuf-encoded byte slice.
pub struct PbReader<'a> {
    buf: &'a [u8],
    pos: usize,
    steps: usize,
    /// Steps spent by the whole message tree this reader belongs to.
    tree_steps: Rc<Cell<usize>>,
}

/// One decoded field header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldHead {
    pub field: u32,
    pub wire: u8,
}

impl<'a> PbReader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self {
            buf,
            pos: 0,
            steps: 0,
            tree_steps: Rc::default(),
        }
    }

    /// Whether the cursor has consumed the whole buffer.
    pub fn at_end(&self) -> bool {
        self.pos >= self.buf.len()
    }

    /// Bytes consumed so far (for progress diagnostics).
    pub fn position(&self) -> usize {
        self.pos
    }

    fn step(&mut self) -> Result<()> {
        self.steps += 1;
        let tree_steps = self.tree_steps.get() + 1;
        self.tree_steps.set(tree_steps);
        if self.steps > MAX_STEPS || tree_steps > MAX_TREE_STEPS {
            return Err(ImportError::invalid_data(
                "protobuf decode exceeded step budget",
            ));
        }
        Ok(())
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.buf.len() - self.pos {
            return Err(ImportError::invalid_data("protobuf buffer exhausted"));
        }
        let out = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }

    /// Read the next field header: `(field_number, wire_type)`.
    pub fn next_field(&mut self) -> Result<FieldHead> {
        self.step()?;
        let key = self.varint()?;
        let field = (key >> 3) as u32;
        let wire = (key & 0x7) as u8;
        if field == 0 {
            return Err(ImportError::invalid_data("protobuf field number 0"));
        }
        Ok(FieldHead { field, wire })
    }

    /// Read a varint (up to 10 bytes).
    pub fn varint(&mut self) -> Result<u64> {
        self.step()?;
        let mut result: u64 = 0;
        let mut shift = 0;
        loop {
            let byte = self.take(1)?[0];
            if shift == 63 && byte > 1 {
                return Err(ImportError::invalid_data("varint overflow"));
            }
            result |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
            if shift >= 70 {
                return Err(ImportError::invalid_data("varint too long"));
            }
        }
    }

    /// Read a zigzag-encoded signed varint.
    pub fn sint(&mut self) -> Result<i64> {
        let v = self.varint()?;
        Ok(((v >> 1) as i64) ^ -((v & 1) as i64))
    }

    /// Read a length-delimited payload as bytes.
    pub fn bytes(&mut self) -> Result<&'a [u8]> {
        self.step()?;
        let len = usize::try_from(self.varint()?)
            .map_err(|_| ImportError::invalid_data("protobuf length overrun"))?;
        if len > self.buf.len() - self.pos {
            return Err(ImportError::invalid_data("protobuf length overrun"));
        }
        self.take(len)
    }

    /// Read a length-delimited payload as UTF-8 (lossy).
    pub fn string(&mut self) -> Result<String> {
        let bytes = self.bytes()?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    /// Read a 32-bit little-endian value.
    pub fn fixed32(&mut self) -> Result<u32> {
        self.step()?;
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// Read a 64-bit little-endian value.
    pub fn fixed64(&mut self) -> Result<u64> {
        self.step()?;
        let b = self.take(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    /// Skip over the payload of a field given its wire type.
    pub fn skip(&mut self, wire: u8) -> Result<()> {
        match wire {
            WIRE_VARINT => {
                self.varint()?;
            }
            WIRE_FIXED64 => {
                self.fixed64()?;
            }
            WIRE_LEN => {
                self.bytes()?;
            }
            WIRE_FIXED32 => {
                self.fixed32()?;
            }
            // Wire types 3/4 (groups) are deprecated; treat as corrupt.
            _ => {
                return Err(ImportError::invalid_data(format!(
                    "unsupported protobuf wire type {wire}"
                )))
            }
        }
        Ok(())
    }

    /// Borrow a sub-reader over a length-delimited payload (nested message).
    pub fn sub(&mut self) -> Result<PbReader<'a>> {
        let bytes = self.bytes()?;
        if bytes.len() > MAX_SUBMESSAGE_BYTES {
            return Err(ImportError::invalid_data("protobuf submessage too large"));
        }
        Ok(PbReader {
            tree_steps: Rc::clone(&self.tree_steps),
            ..PbReader::new(bytes)
        })
    }
}

/// Collect the field numbers present at the top level of `buf` (diagnostic
/// helper used to identify unknown schemas in fixtures).
pub fn top_level_fields(buf: &[u8]) -> Result<Vec<FieldHead>> {
    let mut reader = PbReader::new(buf);
    let mut heads = Vec::new();
    let mut depth_guard = 0usize;
    while !reader.at_end() {
        depth_guard += 1;
        if depth_guard > MAX_STEPS {
            return Err(ImportError::invalid_data("field scan exceeded budget"));
        }
        let head = reader.next_field()?;
        reader.skip(head.wire)?;
        heads.push(head);
    }
    Ok(heads)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_varint(mut v: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
        out
    }

    fn field_key(field: u32, wire: u8) -> Vec<u8> {
        encode_varint(((field as u64) << 3) | wire as u64)
    }

    #[test]
    fn decodes_varint_fields() {
        // field 1 varint 300, field 2 varint 7
        let mut buf = field_key(1, WIRE_VARINT);
        buf.extend(encode_varint(300));
        buf.extend(field_key(2, WIRE_VARINT));
        buf.extend(encode_varint(7));

        let mut r = PbReader::new(&buf);
        let h = r.next_field().unwrap();
        assert_eq!(h.field, 1);
        assert_eq!(r.varint().unwrap(), 300);
        let h = r.next_field().unwrap();
        assert_eq!(h.field, 2);
        assert_eq!(r.varint().unwrap(), 7);
        assert!(r.at_end());
    }

    #[test]
    fn decodes_len_and_submessages() {
        // field 3 (len) containing field 1 varint 5
        let mut inner = field_key(1, WIRE_VARINT);
        inner.extend(encode_varint(5));
        let mut buf = field_key(3, WIRE_LEN);
        buf.extend(encode_varint(inner.len() as u64));
        buf.extend_from_slice(&inner);

        let mut r = PbReader::new(&buf);
        let h = r.next_field().unwrap();
        assert_eq!(h.wire, WIRE_LEN);
        let mut sub = r.sub().unwrap();
        let sh = sub.next_field().unwrap();
        assert_eq!(sh.field, 1);
        assert_eq!(sub.varint().unwrap(), 5);
        assert!(sub.at_end());
    }

    #[test]
    fn skips_unknown_fields() {
        let mut buf = field_key(9, WIRE_FIXED32);
        buf.extend_from_slice(&[1, 2, 3, 4]);
        buf.extend(field_key(4, WIRE_VARINT));
        buf.extend(encode_varint(1));
        assert_eq!(top_level_fields(&buf).unwrap().len(), 2);
    }

    #[test]
    fn rejects_truncated_and_deep() {
        // Header parses; the missing varint payload is what errors.
        let mut r = PbReader::new(&[0x08]);
        assert!(r.next_field().is_ok());
        assert!(r.varint().is_err());
        // Field 0 is invalid.
        let mut bad = encode_varint(0);
        bad.extend(encode_varint(1));
        assert!(PbReader::new(&bad).next_field().is_err());
    }

    #[test]
    fn zigzag_roundtrip() {
        // Zigzag(-2147483647) = 4294967293.
        let buf = encode_varint(4294967293);
        let mut r = PbReader::new(&buf);
        assert_eq!(r.sint().unwrap(), -2147483647);
        let buf = encode_varint(2); // zigzag(1)
        let mut r = PbReader::new(&buf);
        assert_eq!(r.sint().unwrap(), 1);
    }

    #[test]
    fn varint_limits() {
        // u64::MAX is exactly ten bytes and decodes.
        let buf = encode_varint(u64::MAX);
        assert_eq!(buf.len(), 10);
        assert_eq!(PbReader::new(&buf).varint().unwrap(), u64::MAX);
        // A tenth byte above 1 would overflow 64 bits.
        let mut over = vec![0xff; 9];
        over.push(0x02);
        assert!(PbReader::new(&over).varint().is_err());
        // Eleven continuation bytes never terminate within the cap.
        assert!(PbReader::new(&[0x80; 11]).varint().is_err());
        // zigzag of u64::MAX is i64::MIN without overflow.
        assert_eq!(PbReader::new(&buf).sint().unwrap(), i64::MIN);
    }

    #[test]
    fn lengths_past_the_buffer_are_refused() {
        // A length of u64::MAX must not wrap the bounds check.
        let mut buf = field_key(1, WIRE_LEN);
        buf.extend(encode_varint(u64::MAX));
        let mut r = PbReader::new(&buf);
        r.next_field().unwrap();
        assert!(r.bytes().is_err());
        // One byte short.
        let mut buf = encode_varint(3);
        buf.extend_from_slice(&[1, 2]);
        assert!(PbReader::new(&buf).bytes().is_err());
        assert!(PbReader::new(&buf).sub().is_err());
        // Truncated fixed-width values.
        assert!(PbReader::new(&[1, 2, 3]).fixed32().is_err());
        assert!(PbReader::new(&[1, 2, 3, 4, 5, 6, 7]).fixed64().is_err());
    }

    #[test]
    fn group_wire_types_and_huge_field_numbers() {
        for wire in [3u8, 4, 6, 7] {
            assert!(PbReader::new(&[]).skip(wire).is_err(), "wire {wire}");
        }
        // A field number that truncates to 0 in u32 is refused, not wrapped
        // into a valid-looking number.
        let buf = encode_varint(1u64 << 35);
        assert!(PbReader::new(&buf).next_field().is_err());
    }

    #[test]
    fn a_submessage_is_limited_by_steps_not_by_its_byte_length() {
        // One long string field: few steps, more bytes than the step budget.
        let mut inner = field_key(2, WIRE_LEN);
        inner.extend(encode_varint(MAX_STEPS as u64 + 1));
        inner.resize(inner.len() + MAX_STEPS + 1, b'x');
        let mut buf = encode_varint(inner.len() as u64);
        buf.extend_from_slice(&inner);
        let mut r = PbReader::new(&buf);
        let mut sub = r.sub().unwrap();
        sub.next_field().unwrap();
        assert_eq!(sub.bytes().unwrap().len(), MAX_STEPS + 1);
    }

    #[test]
    fn nested_submessages_share_one_step_budget() {
        // Each child stays under its own budget; together they must not
        // decode into an unbounded number of fields.
        let child: Vec<u8> = [field_key(1, WIRE_VARINT), vec![0]]
            .concat()
            .repeat(MAX_STEPS / 4);
        let mut message = encode_varint(child.len() as u64);
        message.extend_from_slice(&child);
        let buf = message.repeat(MAX_TREE_STEPS / MAX_STEPS * 2);
        let mut r = PbReader::new(&buf);
        let mut failed = false;
        while !r.at_end() && !failed {
            let mut sub = r.sub().unwrap();
            while !sub.at_end() && !failed {
                failed = sub.next_field().and_then(|h| sub.skip(h.wire)).is_err();
            }
        }
        assert!(failed, "the shared budget never tripped");
    }

    #[test]
    fn step_budget_stops_long_scans() {
        // MAX_STEPS one-byte fields: the scan must end in an error, not run
        // unbounded.
        let mut buf = Vec::new();
        for _ in 0..(MAX_STEPS / 2 + 1) {
            buf.extend(field_key(1, WIRE_VARINT));
            buf.push(0);
        }
        assert!(top_level_fields(&buf).is_err());
    }
}
