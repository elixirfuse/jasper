//! LZX decompression for `.onepkg` archives (exact port of the reference
//! `cabinet/lzx.ts`).

use super::errors::{OneNoteError, OrResult};

const LITERAL_SYMBOLS: usize = 256;
const PRIMARY_LENGTH_SYMBOLS: usize = 8;
const LENGTH_TREE_SYMBOLS: usize = 249;
const ALIGNED_TREE_SYMBOLS: usize = 8;
const PRETREE_SYMBOLS: usize = 20;
const MAXIMUM_PATH_LENGTH: usize = 16;
const VERBATIM_BLOCK: u32 = 1;
const ALIGNED_OFFSET_BLOCK: u32 = 2;
const UNCOMPRESSED_BLOCK: u32 = 3;
const MAXIMUM_TRANSLATED_FRAMES: usize = 32768;

fn corrupt(message: impl Into<String>) -> OneNoteError {
    OneNoteError::new("ONENOTE_CAB_LZX_CORRUPT", message)
}

/// Reads an LZX bitstream: 16-bit little-endian words consumed from the
/// top bit down, with raw byte mode entered only when word-aligned.
struct BitReader<'a> {
    data: &'a [u8],
    next_word_offset: usize,
    word: u32,
    bits_remaining: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            next_word_offset: 0,
            word: 0,
            bits_remaining: 0,
        }
    }

    fn remaining_byte_count(&mut self) -> OrResult<usize> {
        self.ensure_byte_aligned()?;
        Ok(self.data.len() - self.next_word_offset)
    }

    fn read_bits(&mut self, count: u32) -> OrResult<u32> {
        let mut value: u32 = 0;
        let mut remaining = count;

        while remaining > 0 {
            if self.bits_remaining == 0 {
                self.load_word()?;
            }
            let take = remaining.min(self.bits_remaining);
            let shift = self.bits_remaining - take;
            let mask = (1u32 << take) - 1;
            value = (value << take) | ((self.word >> shift) & mask);
            self.bits_remaining -= take;
            remaining -= take;
        }

        Ok(value)
    }

    fn read_bit(&mut self) -> OrResult<u32> {
        if self.bits_remaining == 0 {
            self.load_word()?;
        }
        self.bits_remaining -= 1;
        Ok((self.word >> self.bits_remaining) & 1)
    }

    fn align_to_word(&mut self) -> OrResult<()> {
        // Uncompressed blocks require 1-16 padding bits, even when already
        // aligned.
        if self.bits_remaining == 0 {
            self.load_word()?;
        }
        self.bits_remaining = 0;
        Ok(())
    }

    fn read_raw_byte(&mut self) -> OrResult<u8> {
        self.ensure_byte_aligned()?;
        self.ensure_raw_bytes(1)?;
        let byte = self.data[self.next_word_offset];
        self.next_word_offset += 1;
        Ok(byte)
    }

    fn read_raw_uint32(&mut self) -> OrResult<u32> {
        self.ensure_byte_aligned()?;
        self.ensure_raw_bytes(4)?;
        let at = self.next_word_offset;
        let value = u32::from_le_bytes([
            self.data[at],
            self.data[at + 1],
            self.data[at + 2],
            self.data[at + 3],
        ]);
        self.next_word_offset += 4;
        Ok(value)
    }

    fn copy_raw_bytes(&mut self, destination: (&mut [u8], usize), count: usize) -> OrResult<()> {
        self.ensure_byte_aligned()?;
        self.ensure_raw_bytes(count)?;
        let (out, destination_offset) = destination;
        out[destination_offset..destination_offset + count]
            .copy_from_slice(&self.data[self.next_word_offset..self.next_word_offset + count]);
        self.next_word_offset += count;
        Ok(())
    }

    fn load_word(&mut self) -> OrResult<()> {
        if self.data.len() < self.next_word_offset + 2 {
            return Err(OneNoteError::new(
                "ONENOTE_CAB_LZX_TRUNCATED",
                "The CAB LZX bitstream ended inside a 16-bit word.",
            ));
        }
        let at = self.next_word_offset;
        self.word = u16::from_le_bytes([self.data[at], self.data[at + 1]]) as u32;
        self.next_word_offset += 2;
        self.bits_remaining = 16;
        Ok(())
    }

    fn ensure_byte_aligned(&self) -> OrResult<()> {
        if self.bits_remaining != 0 {
            return Err(corrupt(
                "The CAB LZX stream entered byte mode without word alignment.",
            ));
        }
        Ok(())
    }

    fn ensure_raw_bytes(&self, count: usize) -> OrResult<()> {
        if count > self.data.len() || self.next_word_offset > self.data.len() - count {
            return Err(OneNoteError::new(
                "ONENOTE_CAB_LZX_TRUNCATED",
                "The CAB LZX byte stream ended unexpectedly.",
            ));
        }
        Ok(())
    }
}

/// Canonical Huffman decoder over path lengths.
struct HuffmanTree {
    counts: [i32; MAXIMUM_PATH_LENGTH + 1],
    first_codes: [i32; MAXIMUM_PATH_LENGTH + 1],
    first_symbol_indexes: [i32; MAXIMUM_PATH_LENGTH + 1],
    symbols: Vec<u32>,
}

impl HuffmanTree {
    fn empty() -> Self {
        Self {
            counts: [0; MAXIMUM_PATH_LENGTH + 1],
            first_codes: [0; MAXIMUM_PATH_LENGTH + 1],
            first_symbol_indexes: [0; MAXIMUM_PATH_LENGTH + 1],
            symbols: Vec::new(),
        }
    }

    fn create(path_lengths: &[u8], allow_empty: bool, tree_name: &str) -> OrResult<Self> {
        let mut counts = [0i32; MAXIMUM_PATH_LENGTH + 1];

        for &length in path_lengths {
            if length as usize > MAXIMUM_PATH_LENGTH {
                return Err(corrupt(format!(
                    "{tree_name} tree contains an invalid path length."
                )));
            }
            if length != 0 {
                counts[length as usize] += 1;
            }
        }

        let mut symbol_count: i32 = 0;
        for &count in &counts {
            symbol_count += count;
        }
        if symbol_count == 0 {
            if allow_empty {
                return Ok(Self::empty());
            }
            return Err(corrupt(format!("{tree_name} tree is empty.")));
        }
        if symbol_count == 1 {
            return Err(corrupt(format!(
                "{tree_name} tree contains only one symbol."
            )));
        }

        let mut first_codes = [0i32; MAXIMUM_PATH_LENGTH + 1];
        let mut first_symbol_indexes = [0i32; MAXIMUM_PATH_LENGTH + 1];
        let mut code = 0i32;
        let mut symbol_index = 0i32;

        for length in 1..=MAXIMUM_PATH_LENGTH {
            code = (code + counts[length - 1]) << 1;
            first_codes[length] = code;
            first_symbol_indexes[length] = symbol_index;
            if code + counts[length] > 1 << length {
                return Err(corrupt(format!("{tree_name} tree is oversubscribed.")));
            }
            symbol_index += counts[length];
        }

        let mut symbols = vec![0u32; symbol_count as usize];
        let mut next_indexes = first_symbol_indexes;
        for (symbol, &length) in path_lengths.iter().enumerate() {
            if length != 0 {
                let at = next_indexes[length as usize] as usize;
                symbols[at] = symbol as u32;
                next_indexes[length as usize] += 1;
            }
        }

        Ok(Self {
            counts,
            first_codes,
            first_symbol_indexes,
            symbols,
        })
    }

    fn decode(&self, reader: &mut BitReader<'_>) -> OrResult<u32> {
        if self.symbols.is_empty() {
            return Err(corrupt("The LZX stream uses an empty Huffman tree."));
        }

        let mut code = 0i32;
        for length in 1..=MAXIMUM_PATH_LENGTH {
            code = (code << 1) | reader.read_bit()? as i32;
            let offset = code - self.first_codes[length];
            if offset >= 0 && offset < self.counts[length] {
                return Ok(
                    self.symbols[self.first_symbol_indexes[length] as usize + offset as usize]
                );
            }
        }

        Err(corrupt(
            "The LZX stream contains a Huffman code that is absent from its tree.",
        ))
    }
}

/// One folder's LZX state: window, slot tables, trees, and the shared
/// output buffer.
struct LzxDecoder {
    window_size: u64,
    position_base: Vec<i32>,
    position_footer_bits: Vec<i32>,
    main_path_lengths: Vec<u8>,
    length_path_lengths: Vec<u8>,
    decoded: Vec<u8>,
    main_tree: Option<HuffmanTree>,
    length_tree: Option<HuffmanTree>,
    aligned_tree: Option<HuffmanTree>,
    recent_offset0: u32,
    recent_offset1: u32,
    recent_offset2: u32,
    output_offset: usize,
    block_type: u32,
    block_bytes_remaining: u32,
    stream_header_read: bool,
    translation_file_size: u32,
    uncompressed_block_needs_padding: bool,
    uncompressed_padding_pending: bool,
}

impl LzxDecoder {
    fn new(output_length: usize, window_bits: u32) -> OrResult<Self> {
        if !(15..=21).contains(&window_bits) {
            return Err(OneNoteError::new(
                "ONENOTE_CAB_LZX_WINDOW",
                "The CAB uses an unsupported LZX window size.",
            ));
        }

        let window_size = 1u64 << window_bits;

        let mut bases: Vec<i32> = Vec::new();
        let mut bits: Vec<i32> = Vec::new();
        let mut slot = 0usize;
        let mut next_base = 0i64;
        while (next_base as u64) < window_size {
            let footer_bits: i64 = if slot < 4 {
                0
            } else if slot < 36 {
                (slot >> 1) as i64 - 1
            } else {
                17
            };
            bases.push(next_base as i32);
            bits.push(footer_bits as i32);
            next_base += 1i64 << footer_bits;
            slot += 1;
        }
        let main_path_lengths = vec![0u8; LITERAL_SYMBOLS + PRIMARY_LENGTH_SYMBOLS * bases.len()];

        Ok(Self {
            window_size,
            position_base: bases,
            position_footer_bits: bits,
            main_path_lengths,
            length_path_lengths: vec![0u8; LENGTH_TREE_SYMBOLS],
            decoded: Vec::with_capacity(output_length.min(1 << 20)),
            main_tree: None,
            length_tree: None,
            aligned_tree: None,
            recent_offset0: 1,
            recent_offset1: 1,
            recent_offset2: 1,
            output_offset: 0,
            block_type: 0,
            block_bytes_remaining: 0,
            stream_header_read: false,
            translation_file_size: 0,
            uncompressed_block_needs_padding: false,
            uncompressed_padding_pending: false,
        })
    }

    fn decode(
        &mut self,
        chunks: &[&[u8]],
        sizes: &[usize],
        required_bytes: usize,
    ) -> OrResult<Vec<u8>> {
        let mut frame_starts = vec![0usize; sizes.len()];
        let mut frames = 0usize;

        while frames < chunks.len() && self.output_offset < required_bytes {
            frame_starts[frames] = self.output_offset;
            self.decode_frame(chunks[frames], sizes[frames])?;
            frames += 1;
        }

        let complete = frames == chunks.len();
        let expected_output: usize = sizes.iter().sum();
        if complete && (self.output_offset != expected_output || self.block_bytes_remaining != 0) {
            return Err(corrupt(
                "The LZX stream does not describe the expected expanded size.",
            ));
        }

        if self.translation_file_size > 0 {
            for frame in 0..frames.min(MAXIMUM_TRANSLATED_FRAMES) {
                reverse_e8_translation(
                    &mut self.decoded,
                    frame_starts[frame],
                    sizes[frame],
                    self.translation_file_size,
                );
            }
        }

        self.decoded.resize(expected_output, 0);
        Ok(std::mem::take(&mut self.decoded))
    }

    fn decode_frame(&mut self, chunk: &[u8], expanded_size: usize) -> OrResult<()> {
        let frame_end = self.output_offset + expanded_size;
        if chunk.is_empty() && expanded_size > 0 {
            return Err(OneNoteError::new(
                "ONENOTE_CAB_LZX_TRUNCATED",
                "The LZX stream ended before the expected frame data.",
            ));
        }
        if self.decoded.len() < frame_end {
            self.decoded.resize(frame_end, 0);
        }
        let mut reader = BitReader::new(chunk);

        if self.uncompressed_padding_pending {
            if reader.remaining_byte_count()? < 1 {
                return Err(OneNoteError::new(
                    "ONENOTE_CAB_LZX_TRUNCATED",
                    "The LZX uncompressed-block padding byte is missing.",
                ));
            }
            reader.read_raw_byte()?;
            self.uncompressed_padding_pending = false;
        }

        while self.output_offset < frame_end {
            if self.block_bytes_remaining == 0 {
                self.read_block_header(&mut reader)?;
            }

            if self.block_type == UNCOMPRESSED_BLOCK {
                self.decode_uncompressed_slice(&mut reader, frame_end)?;
            } else {
                self.decode_compressed_slice(&mut reader, frame_end)?;
            }

            if self.block_bytes_remaining == 0 && self.block_type == UNCOMPRESSED_BLOCK {
                self.consume_uncompressed_padding(&mut reader)?;
            }
        }

        if self.output_offset != frame_end {
            return Err(corrupt(
                "An LZX token crosses a 32-KB CFDATA output boundary.",
            ));
        }
        Ok(())
    }

    fn read_block_header(&mut self, reader: &mut BitReader<'_>) -> OrResult<()> {
        if !self.stream_header_read {
            self.stream_header_read = true;
            if reader.read_bits(1)? != 0 {
                let high = reader.read_bits(16)?;
                let low = reader.read_bits(16)?;
                self.translation_file_size = (high << 16) | low;
                if self.translation_file_size > 0x7fff_ffff {
                    return Err(corrupt(
                        "The LZX E8 translation size is outside the supported range.",
                    ));
                }
            }
        }

        self.block_type = reader.read_bits(3)?;
        self.block_bytes_remaining = (reader.read_bits(16)? << 8) | reader.read_bits(8)?;

        if self.block_bytes_remaining == 0
            || (self.block_type != VERBATIM_BLOCK
                && self.block_type != ALIGNED_OFFSET_BLOCK
                && self.block_type != UNCOMPRESSED_BLOCK)
        {
            return Err(corrupt(
                "The LZX block header contains an invalid type or size.",
            ));
        }

        if self.block_type == UNCOMPRESSED_BLOCK {
            self.uncompressed_block_needs_padding = self.block_bytes_remaining & 1 != 0;
            reader.align_to_word()?;
            self.recent_offset0 = reader.read_raw_uint32()?;
            self.recent_offset1 = reader.read_raw_uint32()?;
            self.recent_offset2 = reader.read_raw_uint32()?;
            self.validate_repeated_offset(self.recent_offset0)?;
            self.validate_repeated_offset(self.recent_offset1)?;
            self.validate_repeated_offset(self.recent_offset2)?;
            return Ok(());
        }

        if self.block_type == ALIGNED_OFFSET_BLOCK {
            let mut aligned_lengths = [0u8; ALIGNED_TREE_SYMBOLS];
            for length in aligned_lengths.iter_mut() {
                *length = reader.read_bits(3)? as u8;
            }
            self.aligned_tree = Some(HuffmanTree::create(
                &aligned_lengths,
                false,
                "aligned-offset",
            )?);
        }

        {
            let mut main_path_lengths = std::mem::take(&mut self.main_path_lengths);
            let main_len = main_path_lengths.len();
            read_path_lengths(reader, &mut main_path_lengths, 0, LITERAL_SYMBOLS)?;
            read_path_lengths(reader, &mut main_path_lengths, LITERAL_SYMBOLS, main_len)?;
            self.main_tree = Some(HuffmanTree::create(&main_path_lengths, false, "main")?);
            self.main_path_lengths = main_path_lengths;
        }

        {
            let mut length_path_lengths = std::mem::take(&mut self.length_path_lengths);
            let length_len = length_path_lengths.len();
            read_path_lengths(reader, &mut length_path_lengths, 0, length_len)?;
            self.length_tree = Some(HuffmanTree::create(&length_path_lengths, true, "length")?);
            self.length_path_lengths = length_path_lengths;
        }
        Ok(())
    }

    fn decode_uncompressed_slice(
        &mut self,
        reader: &mut BitReader<'_>,
        frame_end: usize,
    ) -> OrResult<()> {
        let copy_length = (self.block_bytes_remaining as usize).min(frame_end - self.output_offset);
        let decoded = &mut self.decoded;
        reader.copy_raw_bytes((decoded, self.output_offset), copy_length)?;
        self.output_offset += copy_length;
        self.block_bytes_remaining -= copy_length as u32;
        Ok(())
    }

    fn decode_compressed_slice(
        &mut self,
        reader: &mut BitReader<'_>,
        frame_end: usize,
    ) -> OrResult<()> {
        while self.block_bytes_remaining > 0 && self.output_offset < frame_end {
            let symbol = self.main_tree.as_ref().expect("main tree").decode(reader)?;
            if (symbol as usize) < LITERAL_SYMBOLS {
                self.decoded[self.output_offset] = symbol as u8;
                self.output_offset += 1;
                self.block_bytes_remaining -= 1;
                continue;
            }

            let match_header = symbol - LITERAL_SYMBOLS as u32;
            let position_slot = (match_header >> 3) as usize;
            let length_header = match_header & 7;
            if position_slot >= self.position_base.len() {
                return Err(corrupt(
                    "The LZX match references an invalid position slot.",
                ));
            }

            let mut match_length = length_header + 2;
            if length_header == 7 {
                match_length += self
                    .length_tree
                    .as_ref()
                    .expect("length tree")
                    .decode(reader)?;
            }
            let match_offset = self.decode_match_offset(reader, position_slot)?;

            if match_length > self.block_bytes_remaining
                || match_length as usize > frame_end - self.output_offset
            {
                return Err(corrupt(
                    "An LZX match crosses a block or CFDATA output boundary.",
                ));
            }
            if match_offset == 0
                || match_offset as u64 > self.window_size
                || match_offset as usize > self.output_offset
            {
                return Err(corrupt(
                    "An LZX match references bytes outside the available window.",
                ));
            }

            let source = self.output_offset - match_offset as usize;
            let match_length = match_length as usize;

            // Overlapping matches require bytewise copying.
            if match_offset as usize >= match_length && match_length >= 16 {
                self.decoded
                    .copy_within(source..source + match_length, self.output_offset);
                self.output_offset += match_length;
            } else {
                for index in 0..match_length {
                    self.decoded[self.output_offset] = self.decoded[source + index];
                    self.output_offset += 1;
                }
            }
            self.block_bytes_remaining -= match_length as u32;
        }
        Ok(())
    }

    fn decode_match_offset(
        &mut self,
        reader: &mut BitReader<'_>,
        position_slot: usize,
    ) -> OrResult<u32> {
        if position_slot == 0 {
            return Ok(self.recent_offset0);
        }
        if position_slot == 1 {
            std::mem::swap(&mut self.recent_offset1, &mut self.recent_offset0);
            return Ok(self.recent_offset0);
        }
        if position_slot == 2 {
            std::mem::swap(&mut self.recent_offset2, &mut self.recent_offset0);
            return Ok(self.recent_offset0);
        }

        let footer_bits = self.position_footer_bits[position_slot] as u32;

        let footer: u32 = if self.block_type == ALIGNED_OFFSET_BLOCK && footer_bits >= 3 {
            let high = if footer_bits == 3 {
                0
            } else {
                reader.read_bits(footer_bits - 3)? << 3
            };
            high | self
                .aligned_tree
                .as_ref()
                .expect("aligned tree")
                .decode(reader)?
        } else {
            reader.read_bits(footer_bits)?
        };

        let formatted_offset = self.position_base[position_slot] as i64 + footer as i64;
        if formatted_offset < 3 {
            return Err(corrupt(
                "The LZX match contains an invalid formatted offset.",
            ));
        }

        let match_offset = (formatted_offset - 2) as u32;
        self.validate_repeated_offset(match_offset)?;
        self.recent_offset2 = self.recent_offset1;
        self.recent_offset1 = self.recent_offset0;
        self.recent_offset0 = match_offset;
        Ok(match_offset)
    }

    fn consume_uncompressed_padding(&mut self, reader: &mut BitReader<'_>) -> OrResult<()> {
        if !self.uncompressed_block_needs_padding {
            return Ok(());
        }
        self.uncompressed_block_needs_padding = false;
        if reader.remaining_byte_count()? > 0 {
            reader.read_raw_byte()?;
        } else {
            self.uncompressed_padding_pending = true;
        }
        Ok(())
    }

    fn validate_repeated_offset(&self, offset: u32) -> OrResult<()> {
        if offset == 0 || offset as u64 > self.window_size {
            return Err(corrupt(
                "The LZX repeated-offset state is outside the configured window.",
            ));
        }
        Ok(())
    }
}

fn read_path_lengths(
    reader: &mut BitReader<'_>,
    lengths: &mut [u8],
    start: usize,
    end: usize,
) -> OrResult<()> {
    let mut pretree_lengths = [0u8; PRETREE_SYMBOLS];
    for length in pretree_lengths.iter_mut() {
        *length = reader.read_bits(4)? as u8;
    }
    let pretree = HuffmanTree::create(&pretree_lengths, false, "pretree")?;

    let mut cursor = start;
    while cursor < end {
        let code = pretree.decode(reader)?;
        if (code as usize) <= MAXIMUM_PATH_LENGTH {
            lengths[cursor] = ((lengths[cursor] as i32 - code as i32 + 17) % 17) as u8;
            cursor += 1;
            continue;
        }

        let repeat: usize;
        let value: u8;
        if code == 17 {
            repeat = (reader.read_bits(4)? + 4) as usize;
            value = 0;
        } else if code == 18 {
            repeat = (reader.read_bits(5)? + 20) as usize;
            value = 0;
        } else if code == 19 {
            repeat = (reader.read_bits(1)? + 4) as usize;
            let delta = pretree.decode(reader)?;
            if delta as usize > MAXIMUM_PATH_LENGTH {
                return Err(corrupt(
                    "The LZX path-length repeat contains an invalid delta.",
                ));
            }
            value = ((lengths[cursor] as i32 - delta as i32 + 17) % 17) as u8;
        } else {
            return Err(corrupt("The LZX pretree contains an invalid symbol."));
        }

        if repeat > end - cursor {
            return Err(corrupt(
                "The LZX path-length repeat exceeds its target tree.",
            ));
        }
        for _ in 0..repeat {
            lengths[cursor] = value;
            cursor += 1;
        }
    }
    Ok(())
}

/// Reverses LZX x86 call-target translation.
fn reverse_e8_translation(
    data: &mut [u8],
    frame_offset: usize,
    frame_length: usize,
    file_size: u32,
) {
    if frame_offset >= 0x4000_0000 || frame_length <= 10 {
        return;
    }

    let scan_end = frame_offset + frame_length - 10;
    let file_size = file_size as i64;
    let mut cursor = frame_offset;
    while cursor < scan_end {
        if data[cursor] != 0xe8 {
            cursor += 1;
            continue;
        }

        let value = i32::from_le_bytes([
            data[cursor + 1],
            data[cursor + 2],
            data[cursor + 3],
            data[cursor + 4],
        ]) as i64;
        let cursor_position = cursor as i64;
        if value >= -cursor_position && value < file_size {
            let displacement = if value >= 0 {
                value - cursor_position
            } else {
                value + file_size
            };
            let bytes = (displacement as i32).to_le_bytes();
            data[cursor + 1..cursor + 5].copy_from_slice(&bytes);
        }
        cursor += 5;
    }
}

/// Decodes through `required_bytes`; the returned buffer remains full
/// length.
pub(crate) fn lzx_decompress(
    chunks: &[&[u8]],
    sizes: &[usize],
    window_bits: u32,
    max_output_bytes: i64,
    required_bytes: Option<usize>,
) -> OrResult<Vec<u8>> {
    if chunks.len() != sizes.len() {
        return Err(OneNoteError::new(
            "ONENOTE_CAB_LZX_BLOCKS",
            "CAB LZX block metadata is inconsistent.",
        ));
    }

    let mut output_length: i64 = 0;
    for &size in sizes {
        if output_length > max_output_bytes - size as i64 {
            return Err(OneNoteError::new(
                "ONENOTE_CAB_EXPANDED_LIMIT",
                "The expanded CAB folder exceeds the configured size limit.",
            ));
        }
        output_length += size as i64;
    }

    let required = required_bytes.unwrap_or(output_length as usize);
    LzxDecoder::new(output_length as usize, window_bits)?.decode(chunks, sizes, required)
}
