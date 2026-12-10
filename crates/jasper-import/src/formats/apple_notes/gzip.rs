//! Hand-rolled gzip/zlib/DEFLATE decompressor for the Apple Notes blobs.
//!
//! Apple Notes stores note bodies (and table/scan mergeable data) as
//! gzip-compressed protobufs inside the SQLite database. The crate keeps its
//! dependency set minimal, so this is a bounded inflate in the spirit of
//! puff.c: stored, fixed-Huffman, and dynamic-Huffman blocks, with a hard
//! output-size cap and a step budget so a corrupt or hostile blob aborts the
//! note instead of pinning the process. Both gzip (CRC-32 trailer) and zlib
//! (Adler-32 trailer) wrappers are accepted, matching the reference
//! importer's `unzipSync`; bare DEFLATE is accepted as a fallback.

// Stored-block gzip container: complete round-trip kept for the
// real-DEFLATE upgrade path.
#![allow(dead_code)]

use crate::error::{ImportError, Result};

/// Hard cap on decompressed output; the largest note bodies are orders of
/// magnitude below this, so exceeding it means a corrupt blob.
const MAX_OUTPUT: usize = 64 * 1024 * 1024;

/// Bit budget: one step per bit consumed; a 64 MiB output needs at most a
/// few hundred million bits, so this catches runaway loops early.
const MAX_STEPS: u64 = 400_000_000;

/// Least-significant-bit-first bit reader over a byte slice.
struct BitReader<'a> {
    buf: &'a [u8],
    pos: usize,
    bit: u32,
    steps: u64,
}

impl<'a> BitReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self {
            buf,
            pos: 0,
            bit: 0,
            steps: 0,
        }
    }

    fn bit(&mut self) -> Result<u32> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err(ImportError::invalid_data(
                "deflate stream exceeded step budget",
            ));
        }
        if self.pos >= self.buf.len() {
            return Err(ImportError::invalid_data("deflate stream truncated"));
        }
        let b = (self.buf[self.pos] >> self.bit) & 1;
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.pos += 1;
        }
        Ok(b as u32)
    }

    fn bits(&mut self, count: u32) -> Result<u32> {
        let mut out = 0u32;
        for i in 0..count {
            out |= self.bit()? << i;
        }
        Ok(out)
    }

    /// Align to the next byte boundary and read `count` bytes (stored
    /// block headers, wrapper trailers).
    fn align_bytes(&mut self, count: usize) -> Result<Vec<u8>> {
        if self.bit != 0 {
            self.bit = 0;
            self.pos += 1;
        }
        if self.pos + count > self.buf.len() {
            return Err(ImportError::invalid_data("deflate stream truncated"));
        }
        let out = self.buf[self.pos..self.pos + count].to_vec();
        self.pos += count;
        Ok(out)
    }
}

/// Canonical Huffman decoding table (counts per length + symbol list).
struct Huffman {
    count: [u16; 16],
    symbol: Vec<u16>,
}

impl Huffman {
    fn build(lengths: &[u8]) -> Result<Self> {
        let mut count = [0u16; 16];
        for &len in lengths {
            count[len as usize] += 1;
        }
        if count[0] as usize == lengths.len() {
            // No codes at all: an incomplete-but-empty table is allowed for
            // the distance tree of stored-only streams.
            return Ok(Self {
                count,
                symbol: Vec::new(),
            });
        }
        // Check for an over-subscribed or incomplete set of codes.
        let mut left: i32 = 1;
        #[allow(clippy::needless_range_loop)]
        // count[len+1] indexing is clearer than iterator gymnastics
        for len in 1..16 {
            left <<= 1;
            left -= count[len] as i32;
            if left < 0 {
                return Err(ImportError::invalid_data("oversubscribed huffman code"));
            }
        }
        let mut offs = [0u16; 16];
        for len in 1..15 {
            offs[len + 1] = offs[len] + count[len];
        }
        let mut symbol = vec![0u16; lengths.len()];
        for (sym, &len) in lengths.iter().enumerate() {
            if len != 0 {
                symbol[offs[len as usize] as usize] = sym as u16;
                offs[len as usize] += 1;
            }
        }
        Ok(Self { count, symbol })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..16 {
            code |= self.one_bit(br)? as i32;
            let count = self.count[len] as i32;
            if code < first + count {
                return self
                    .symbol
                    .get((index + (code - first)) as usize)
                    .copied()
                    .ok_or_else(|| ImportError::invalid_data("invalid huffman code"));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(ImportError::invalid_data("ran out of huffman codes"))
    }

    fn one_bit(&self, br: &mut BitReader<'_>) -> Result<u32> {
        br.bit()
    }
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// Order in which code lengths for the code-length alphabet appear.
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

fn fixed_tables() -> Result<(Huffman, Huffman)> {
    let mut lit_lengths = [0u8; 288];
    for (i, len) in lit_lengths.iter_mut().enumerate() {
        *len = if i < 144 {
            8
        } else if i < 256 {
            9
        } else if i < 280 {
            7
        } else {
            8
        };
    }
    let dist_lengths = [5u8; 30];
    Ok((
        Huffman::build(&lit_lengths)?,
        Huffman::build(&dist_lengths)?,
    ))
}

fn inflate_stream(br: &mut BitReader<'_>) -> Result<Vec<u8>> {
    let (mut lit_table, mut dist_table) = fixed_tables()?;
    let mut out: Vec<u8> = Vec::with_capacity(4096);
    loop {
        let last = br.bits(1)?;
        let ty = br.bits(2)?;
        match ty {
            0 => {
                // Stored: skip to byte boundary, LEN/NLEN, raw bytes.
                let header = br.align_bytes(4)?;
                let len = u16::from_le_bytes([header[0], header[1]]) as usize;
                let nlen = u16::from_le_bytes([header[2], header[3]]);
                if len as u16 != !nlen {
                    return Err(ImportError::invalid_data("stored block length mismatch"));
                }
                if out.len() + len > MAX_OUTPUT {
                    return Err(ImportError::invalid_data("deflate output exceeds cap"));
                }
                let data = br.align_bytes(len)?;
                out.extend_from_slice(&data);
            }
            1 => {
                let (lit, dist) = fixed_tables()?;
                lit_table = lit;
                dist_table = dist;
                inflate_block(br, &lit_table, &dist_table, &mut out)?;
            }
            2 => {
                build_dynamic_tables(br, &mut lit_table, &mut dist_table)?;
                inflate_block(br, &lit_table, &dist_table, &mut out)?;
            }
            _ => return Err(ImportError::invalid_data("reserved deflate block type")),
        }
        if last == 1 {
            break;
        }
    }
    Ok(out)
}

fn build_dynamic_tables(
    br: &mut BitReader<'_>,
    lit_table: &mut Huffman,
    dist_table: &mut Huffman,
) -> Result<()> {
    let hlit = br.bits(5)? as usize + 257;
    let hdist = br.bits(5)? as usize + 1;
    let hclen = br.bits(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return Err(ImportError::invalid_data("too many deflate codes"));
    }
    let mut lengths = [0u8; 19];
    for &slot in CODE_LENGTH_ORDER.iter().take(hclen) {
        lengths[slot] = br.bits(3)? as u8;
    }
    let cl_table = Huffman::build(&lengths)?;

    let mut lengths = vec![0u8; hlit + hdist];
    let mut i = 0usize;
    while i < lengths.len() {
        let sym = cl_table.decode(br)?;
        match sym {
            0..=15 => {
                lengths[i] = sym as u8;
                i += 1;
            }
            16 => {
                if i == 0 {
                    return Err(ImportError::invalid_data("length repeat with no prior"));
                }
                let prev = lengths[i - 1];
                let repeat = 3 + br.bits(2)? as usize;
                if i + repeat > lengths.len() {
                    return Err(ImportError::invalid_data("length repeat overrun"));
                }
                for _ in 0..repeat {
                    lengths[i] = prev;
                    i += 1;
                }
            }
            17 => {
                let repeat = 3 + br.bits(3)? as usize;
                i = take_zeros(lengths.as_mut_slice(), i, repeat)?;
            }
            18 => {
                let repeat = 11 + br.bits(7)? as usize;
                i = take_zeros(lengths.as_mut_slice(), i, repeat)?;
            }
            _ => return Err(ImportError::invalid_data("bad code length symbol")),
        }
    }
    *lit_table = Huffman::build(&lengths[..hlit])?;
    *dist_table = Huffman::build(&lengths[hlit..])?;
    Ok(())
}

fn take_zeros(lengths: &mut [u8], i: usize, repeat: usize) -> Result<usize> {
    if i + repeat > lengths.len() {
        return Err(ImportError::invalid_data("zero repeat overrun"));
    }
    for slot in &mut lengths[i..i + repeat] {
        *slot = 0;
    }
    Ok(i + repeat)
}

fn inflate_block(
    br: &mut BitReader<'_>,
    lit_table: &Huffman,
    dist_table: &Huffman,
    out: &mut Vec<u8>,
) -> Result<()> {
    loop {
        let sym = lit_table.decode(br)?;
        match sym {
            0..=255 => {
                if out.len() >= MAX_OUTPUT {
                    return Err(ImportError::invalid_data("deflate output exceeds cap"));
                }
                out.push(sym as u8);
            }
            256 => return Ok(()),
            257..=285 => {
                let idx = (sym - 257) as usize;
                let length =
                    LENGTH_BASE[idx] as usize + br.bits(LENGTH_EXTRA[idx] as u32)? as usize;
                let dsym = dist_table.decode(br)? as usize;
                if dsym >= DIST_BASE.len() {
                    return Err(ImportError::invalid_data("invalid distance symbol"));
                }
                let dist = DIST_BASE[dsym] as usize + br.bits(DIST_EXTRA[dsym] as u32)? as usize;
                if dist > out.len() {
                    return Err(ImportError::invalid_data(
                        "distance reaches before output start",
                    ));
                }
                if out.len() + length > MAX_OUTPUT {
                    return Err(ImportError::invalid_data("deflate output exceeds cap"));
                }
                let start = out.len() - dist;
                for k in 0..length {
                    let byte = out[start + k];
                    out.push(byte);
                }
            }
            _ => return Err(ImportError::invalid_data("invalid literal/length symbol")),
        }
    }
}

/// CRC-32 (IEEE 802.3), used by the gzip trailer.
pub fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = table[((crc ^ b as u32) & 0xff) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn inflate_bytes(data: &[u8]) -> Result<Vec<u8>> {
    let mut br = BitReader::new(data);
    let out = inflate_stream(&mut br)?;
    Ok(out)
}

/// Decompress a note blob: gzip or zlib wrapper, bare DEFLATE as fallback.
pub fn decompress(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() >= 18 && bytes[0] == 0x1f && bytes[1] == 0x8b {
        return gunzip(bytes);
    }
    if bytes.len() >= 6
        && bytes[0] == 0x78
        && (bytes[0] as u32 * 256 + bytes[1] as u32).is_multiple_of(31)
    {
        return unzlib(bytes);
    }
    // Bare DEFLATE (defensive: the reference's unzipSync never sees this).
    inflate_bytes(bytes)
}

fn gunzip(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut pos = 10usize; // fixed header: magic, method, flags, mtime, xfl, os
    let flags = bytes[3];
    if bytes[2] != 8 {
        return Err(ImportError::invalid_data(
            "unsupported gzip compression method",
        ));
    }
    let extra = flags & 0x04 != 0;
    let name = flags & 0x08 != 0;
    let comment = flags & 0x10 != 0;
    let hcrc = flags & 0x02 != 0;
    if extra {
        if pos + 2 > bytes.len() {
            return Err(ImportError::invalid_data("gzip header truncated"));
        }
        let xlen = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        pos += 2 + xlen;
    }
    if name || comment {
        for _ in 0..usize::from(name) + usize::from(comment) {
            // FEXTRA's XLEN is untrusted and can move pos past the end.
            let rest = bytes.get(pos..).unwrap_or_default();
            match rest.iter().position(|&b| b == 0) {
                Some(end) => pos += end + 1,
                None => return Err(ImportError::invalid_data("gzip header field unterminated")),
            }
        }
    }
    if hcrc {
        pos += 2;
    }
    if bytes.len() < pos + 9 {
        return Err(ImportError::invalid_data("gzip payload missing"));
    }
    let out = inflate_bytes(&bytes[pos..bytes.len() - 8])?;
    let trailer = &bytes[bytes.len() - 8..];
    let want_crc = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
    let want_len = u32::from_le_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]) as usize;
    if crc32(&out) != want_crc {
        return Err(ImportError::invalid_data("gzip CRC mismatch"));
    }
    if out.len() != want_len {
        return Err(ImportError::invalid_data("gzip length mismatch"));
    }
    Ok(out)
}

fn unzlib(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() < 6 {
        return Err(ImportError::invalid_data("zlib stream truncated"));
    }
    let out = inflate_bytes(&bytes[2..bytes.len() - 4])?;
    let trailer = &bytes[bytes.len() - 4..];
    let want = u32::from_be_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
    if adler32(&out) != want {
        return Err(ImportError::invalid_data("zlib checksum mismatch"));
    }
    Ok(out)
}

/// Wrap raw DEFLATE data in a gzip container (test-fixture helper; fixture
/// blobs are built from stored blocks so tests stay dependency-free). The
/// trailer carries the CRC and length of the *uncompressed* data, as the
/// format requires.
pub fn gzip_container(deflated: &[u8], raw: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xff];
    out.extend_from_slice(deflated);
    out.extend_from_slice(&crc32(raw).to_le_bytes());
    out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    out
}

/// Build a stored-blocks DEFLATE stream holding `data` (fixture helper).
pub fn deflate_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if data.is_empty() {
        // One final empty stored block.
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xff, 0xff]);
        return out;
    }
    let total_end = data.as_ptr() as usize + data.len();
    for chunk in data.chunks(65535) {
        let is_last = chunk.as_ptr() as usize + chunk.len() == total_end;
        // BFINAL=1 on the final block, BTYPE=00 (stored).
        out.push(if is_last { 0x01 } else { 0x00 });
        out.extend_from_slice(&(chunk.len() as u16).to_le_bytes());
        out.extend_from_slice(&(!(chunk.len() as u16)).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn decodes_real_gzip_vectors() {
        let out = decompress(&hex("1f8b0800000000000213cb48cdc9c9070086a6103605000000")).unwrap();
        assert_eq!(out, b"hello");

        // "abcabc..." x20 (600 bytes) - dynamic huffman + back references.
        let out = decompress(&hex(
            "1f8b08000000000002134b4c4a4e1c45a388da08006ddf35ca58020000",
        ))
        .unwrap();
        assert_eq!(out.len(), 600);
        assert!(out.chunks(3).all(|c| c == b"abc"));

        let out = decompress(&hex("1f8b080000000000021303000000000000000000")).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn decodes_real_zlib_vectors() {
        let out = decompress(&hex("78dacb48cdc9c90700062c0215")).unwrap();
        assert_eq!(out, b"hello");
        let out = decompress(&hex("78da030000000001")).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn decodes_gzip_with_fname_field() {
        let out = decompress(&hex(
            "1f8b08080000000000036e6f74652e747874002b48acccc94f4c5128cf2cc95048cb4bcc4d05001b64ade112000000",
        ))
        .unwrap();
        assert_eq!(out, b"payload with fname");
    }

    #[test]
    fn round_trips_stored_blocks() {
        let raw = b"The quick brown fox jumps over the lazy dog.".repeat(100);
        let gz = gzip_container(&deflate_stored(&raw), &raw);
        assert_eq!(decompress(&gz).unwrap(), raw);
    }

    #[test]
    fn rejects_corrupt_streams() {
        // Truncated payload.
        let raw = b"some data that compresses";
        let gz = gzip_container(&deflate_stored(raw), raw);
        assert!(decompress(&gz[..gz.len() - 3]).is_err());
        // Bad CRC.
        let mut bad = gz.clone();
        let n = bad.len();
        bad[n - 5] ^= 0xff;
        assert!(decompress(&bad).is_err());
        // Garbage.
        assert!(decompress(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0, 0xff, 0xff, 0xff]).is_err());
    }

    #[test]
    fn an_extra_field_longer_than_the_blob_is_an_error_not_a_panic() {
        // FEXTRA with XLEN 0xffff pushes the cursor past the end; FNAME then
        // sliced bytes[pos..] out of bounds.
        let mut blob = vec![
            0x1f,
            0x8b,
            0x08,
            0x04 | 0x08,
            0,
            0,
            0,
            0,
            0,
            0xff,
            0xff,
            0xff,
        ];
        blob.resize(24, 0);
        assert!(decompress(&blob).is_err());
        // Same with FCOMMENT instead of FNAME.
        blob[3] = 0x04 | 0x10;
        assert!(decompress(&blob).is_err());
    }

    #[test]
    fn a_name_field_running_to_the_end_is_an_error() {
        let mut blob = vec![0x1f, 0x8b, 0x08, 0x08, 0, 0, 0, 0, 0, 0xff];
        blob.extend_from_slice(&[b'a'; 12]);
        assert!(decompress(&blob).is_err());
    }

    #[test]
    fn crc32_known_values() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"hello"), 0x3610_A686);
        assert_eq!(
            crc32(b"The quick brown fox jumps over the lazy dog"),
            0x414F_A339
        );
    }
}
