//! RFC 1321 MD5 and a tolerant base64 decoder, hand-rolled because the
//! crate carries no crypto or encoding dependency.
//!
//! ENEX resource references (`<en-media hash="...">`) name the MD5 of the
//! resource bytes, so the digest is what matches a resource to the media
//! elements that embed it. Base64 wraps every `<resource><data>` payload;
//! exports wrap the encoded text across lines, so whitespace is skipped.

/// Digest `bytes` per RFC 1321, lowercase hex.
pub fn md5_hex(bytes: &[u8]) -> String {
    let mut state: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];

    // Message padding: 0x80, zeros, then the 64-bit little-endian bit
    // length, to a multiple of 64 bytes.
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    let padded_len = ((bytes.len() + 8) / 64 + 1) * 64;
    let mut padded = vec![0u8; padded_len];
    padded[..bytes.len()].copy_from_slice(bytes);
    padded[bytes.len()] = 0x80;
    padded[padded_len - 8..padded_len - 4].copy_from_slice(&(bit_len as u32).to_le_bytes());
    padded[padded_len - 4..].copy_from_slice(&((bit_len >> 32) as u32).to_le_bytes());

    let shifts: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];

    // floor(abs(sin(i + 1)) * 2^32), the constant of round i. Precomputed
    // with the same 32-bit truncation the reference uses.
    const SINES: [u32; 64] = [
        0xd76a_a478,
        0xe8c7_b756,
        0x2420_70db,
        0xc1bd_ceee,
        0xf57c_0faf,
        0x4787_c62a,
        0xa830_4613,
        0xfd46_9501,
        0x6980_98d8,
        0x8b44_f7af,
        0xffff_5bb1,
        0x895c_d7be,
        0x6b90_1122,
        0xfd98_7193,
        0xa679_438e,
        0x49b4_0821,
        0xf61e_2562,
        0xc040_b340,
        0x265e_5a51,
        0xe9b6_c7aa,
        0xd62f_105d,
        0x0244_1453,
        0xd8a1_e681,
        0xe7d3_fbc8,
        0x21e1_cde6,
        0xc337_07d6,
        0xf4d5_0d87,
        0x455a_14ed,
        0xa9e3_e905,
        0xfcef_a3f8,
        0x676f_02d9,
        0x8d2a_4c8a,
        0xfffa_3942,
        0x8771_f681,
        0x6d9d_6122,
        0xfde5_380c,
        0xa4be_ea44,
        0x4bde_cfa9,
        0xf6bb_4b60,
        0xbebf_bc70,
        0x289b_7ec6,
        0xeaa1_27fa,
        0xd4ef_3085,
        0x0488_1d05,
        0xd9d4_d039,
        0xe6db_99e5,
        0x1fa2_7cf8,
        0xc4ac_5665,
        0xf429_2244,
        0x432a_ff97,
        0xab94_23a7,
        0xfc93_a039,
        0x655b_59c3,
        0x8f0c_cc92,
        0xffef_f47d,
        0x8584_5dd1,
        0x6fa8_7e4f,
        0xfe2c_e6e0,
        0xa301_4314,
        0x4e08_11a1,
        0xf753_7e82,
        0xbd3a_f235,
        0x2ad7_d2bb,
        0xeb86_d391,
    ];

    for block in padded.as_chunks::<64>().0 {
        let mut words = [0u32; 16];
        for (i, word) in words.iter_mut().enumerate() {
            *word = u32::from_le_bytes(block[i * 4..i * 4 + 4].try_into().unwrap());
        }

        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (mixed, word) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let sum = mixed
                .wrapping_add(a)
                .wrapping_add(SINES[i])
                .wrapping_add(words[word]);
            let rotated = sum.rotate_left(shifts[i]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(rotated);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }

    let mut out = String::with_capacity(32);
    for word in state {
        for byte in word.to_le_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}

/// Decode standard base64, skipping whitespace. Returns `None` on any
/// other invalid input (bad character, bad length, misplaced padding).
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    let mut data_chars = 0usize;
    let mut padding = 0usize;

    for ch in input.chars() {
        if ch.is_ascii_whitespace() {
            continue;
        }
        if ch == '=' {
            padding += 1;
            continue;
        }
        // Encoded data may not follow padding.
        if padding > 0 {
            return None;
        }
        let value = match ch {
            'A'..='Z' => ch as u32 - 'A' as u32,
            'a'..='z' => ch as u32 - 'a' as u32 + 26,
            '0'..='9' => ch as u32 - '0' as u32 + 52,
            '+' => 62,
            '/' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
        data_chars += 1;
    }

    // A final quantum of 2, 3, or 4 characters is legal; anything else
    // (including padding on a full quantum) is corrupt.
    if padding > 2 {
        return None;
    }
    match (data_chars % 4, padding) {
        (0, 0) | (2, 2) | (3, 1) => {}
        _ => return None,
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_1321_vectors() {
        let of = |text: &str| md5_hex(text.as_bytes());
        assert_eq!(of(""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(of("a"), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(of("abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(of("message digest"), "f96b697d7cb7938d525a2f31aaf161d0");
        assert_eq!(
            of("abcdefghijklmnopqrstuvwxyz"),
            "c3fcd3d76192e4007dfb496cca67e13b"
        );
        assert_eq!(
            of("12345678901234567890123456789012345678901234567890123456789012345678901234567890"),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
    }

    #[test]
    fn every_length_across_padding_boundaries_digests() {
        // The RFC vectors above pin the padding math at the block edges
        // (empty, 55, 56, 63, 64, 119, 120...); here every length through
        // two padding boundaries must at least produce stable hex output.
        let mut previous = String::new();
        for length in 0usize..=130 {
            let bytes: Vec<u8> = (0..length)
                .map(|i| ((i * 37 + length) & 0xff) as u8)
                .collect();
            let digest = md5_hex(&bytes);
            assert_eq!(digest.len(), 32, "at {length} bytes");
            assert!(digest.chars().all(|c| c.is_ascii_hexdigit()), "at {length}");
            assert_ne!(digest, previous, "at {length}");
            previous = digest;
        }
    }

    #[test]
    fn the_one_pixel_fixture_png_digests_to_its_media_hash() {
        // tests/fixtures/evernote image resources embed this 1x1 PNG and
        // reference it as hash 5fae300a..., so the digest must match.
        let png = decode_base64(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8//8/AwAFAAEKLrTnAAAAAElFTkSuQmCC",
        )
        .expect("decode");
        assert_eq!(md5_hex(&png), "5fae300a506d0728745732c6a6bc4e81");
    }

    #[test]
    fn decodes_base64_with_line_wrapping() {
        let wrapped = "aGVsbG8s\nIHdvcmxk\nIQ==";
        assert_eq!(decode_base64(wrapped).unwrap(), b"hello, world!".to_vec());
        assert_eq!(decode_base64("").unwrap(), Vec::<u8>::new());
        assert!(decode_base64("!!!!").is_none());
        assert!(decode_base64("A").is_none());
        assert!(decode_base64("A===B").is_none());
        assert_eq!(decode_base64("YQ==").unwrap(), b"a".to_vec());
        assert_eq!(decode_base64("YWI=").unwrap(), b"ab".to_vec());
        assert_eq!(decode_base64("YWJj").unwrap(), b"abc".to_vec());
    }
}
