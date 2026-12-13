use super::*;

fn header(path: &str, content: &[u8]) -> VersionHeader {
    VersionHeader {
        path: path.to_owned(),
        prev: None,
        prev_path: None,
        ts: 1_700_000_000_000,
        mtime: 1_699_999_000_000,
        size: content.len() as u64,
        hash: hash_hex(content),
        device: "MacBook Pro".into(),
        deleted: false,
    }
}

#[test]
fn round_trips_text_binary_and_empty_content() {
    for content in [&b"hello\n"[..], &b"\x00\xff\x10nonsense\x00"[..], &b""[..]] {
        let bytes = encode(&header("Notes/a.md", content), content);
        assert!(bytes.starts_with(MAGIC));
        let (parsed, body) = split(&bytes).unwrap();
        assert_eq!(parsed, header("Notes/a.md", content));
        assert_eq!(body, content);
    }
}

#[test]
fn header_is_readable_json_followed_by_raw_content() {
    let bytes = encode(&header("a.md", b"body"), b"body");
    let len = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let json: serde_json::Value = serde_json::from_slice(&bytes[8..8 + len]).unwrap();
    assert_eq!(json["path"], "a.md");
    assert_eq!(json["size"], 4);
    assert_eq!(json["deleted"], false);
    assert_eq!(&bytes[8 + len..], b"body");
}

#[test]
fn tombstone_has_no_content_and_no_hash() {
    let t = VersionHeader::tombstone("a.md", None, 5, 4, "Phone");
    assert!(t.deleted && t.hash.is_empty() && t.size == 0);
    let bytes = encode(&t, b"");
    let (parsed, body) = split(&bytes).unwrap();
    assert!(parsed.deleted);
    assert!(body.is_empty());
    // A tombstone smuggling content is refused.
    assert!(matches!(
        split(&encode(&t, b"not empty")).unwrap_err(),
        ObjectError::BadHeader(_)
    ));
}

#[test]
fn rejects_truncated_and_malformed_objects() {
    let good = encode(&header("a.md", b"body"), b"body");
    for cut in 0..good.len() {
        assert_eq!(
            split(&good[..cut]).unwrap_err(),
            ObjectError::Truncated,
            "cut at {cut}"
        );
    }
    assert_eq!(split(b"").unwrap_err(), ObjectError::Truncated);
    let mut wrong_magic = good.clone();
    wrong_magic[0] = b'X';
    assert_eq!(split(&wrong_magic).unwrap_err(), ObjectError::BadMagic);

    let mut huge_len = good.clone();
    huge_len[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        split(&huge_len).unwrap_err(),
        ObjectError::HeaderTooLarge(u32::MAX as usize)
    );

    let mut bad_json = good.clone();
    bad_json[8] = b'x';
    assert!(matches!(split(&bad_json), Err(ObjectError::BadHeader(_))));
}

#[test]
fn rejects_objects_above_the_size_cap_without_reading_them() {
    let mut huge = vec![0u8; MAX_OBJECT_BYTES + 1];
    huge[..4].copy_from_slice(MAGIC);
    assert_eq!(
        split(&huge).unwrap_err(),
        ObjectError::TooLarge(MAX_OBJECT_BYTES + 1, MAX_OBJECT_BYTES)
    );
    assert_eq!(MAX_OBJECT_BYTES, 100 * 1024 * 1024 + 8 + MAX_HEADER_BYTES);
}

#[test]
fn content_must_match_its_declared_size_and_hash() {
    let h = header("a.md", b"body");
    // Trailing bytes beyond the declared size.
    let mut tampered = h.clone();
    tampered.size = 3;
    assert_eq!(
        split(&encode(&tampered, b"body")).unwrap_err(),
        ObjectError::SizeMismatch(4, 3)
    );
    // Content shorter than declared is reported as a cut-off object.
    let mut short = h.clone();
    short.size = 5;
    assert_eq!(
        split(&encode(&short, b"body")).unwrap_err(),
        ObjectError::Truncated
    );
    let mut wrong_hash = h.clone();
    wrong_hash.hash = hash_hex(b"other");
    assert_eq!(
        split(&encode(&wrong_hash, b"body")).unwrap_err(),
        ObjectError::HashMismatch
    );
    let mut short_hash = h.clone();
    short_hash.hash = "abc".into();
    assert_eq!(
        split(&encode(&short_hash, b"body")).unwrap_err(),
        ObjectError::HashMismatch
    );
    // A header whose hash field is absent (older or foreign writer) is empty.
    let mut no_hash = h.clone();
    no_hash.hash.clear();
    assert_eq!(
        split(&encode(&no_hash, b"body")).unwrap_err(),
        ObjectError::HashMismatch
    );
}

#[test]
fn paths_in_objects_must_be_syncable() {
    for path in [
        ".jasper/plugins/evil/main.js",
        "../a.md",
        "a/../../b.md",
        "/etc/passwd",
        ".hidden/a.md",
    ] {
        let err = split(&encode(&header(path, b"x"), b"x")).unwrap_err();
        assert_eq!(err, ObjectError::NotSyncablePath(path.to_owned()), "{path}");
    }
    let mut h = header("a.md", b"x");
    for path in [
        ".jasper/x",
        "../a.md",
        "/etc/passwd",
        "jasper-sync/devices.json",
    ] {
        h.prev_path = Some(path.into());
        assert_eq!(
            split(&encode(&h, b"x")).unwrap_err(),
            ObjectError::NotSyncablePath(path.into()),
            "{path}"
        );
    }
}

#[test]
fn a_version_links_to_the_version_it_replaces_and_the_path_it_moved_from() {
    let mut h = header("Notes/New.md", b"x");
    h.prev = Some("01ARZ3NDEKTSV4RRFFQ69G5FAV".into());
    h.prev_path = Some("Notes/Old.md".into());
    let (decoded, _) = split(&encode(&h, b"x")).unwrap();
    assert_eq!(decoded, h);
    // Neither link is set on a first version, and neither is written as null.
    let json = serde_json::to_value(header("a.md", b"x")).unwrap();
    assert!(json.get("prev").is_none() && json.get("prev_path").is_none());
}

#[test]
fn the_replaced_version_must_be_an_id_not_a_path() {
    let mut h = header("a.md", b"x");
    h.prev = Some("Notes/Old.md".into());
    assert!(matches!(
        split(&encode(&h, b"x")),
        Err(ObjectError::BadHeader(_))
    ));
}

#[test]
fn tombstones_carry_nothing_but_the_deletion() {
    let h = VersionHeader::tombstone(
        "Notes/a.md",
        Some("01ARZ3NDEKTSV4RRFFQ69G5FAV"),
        7,
        5,
        "Phone",
    );
    let bytes = encode(&h, b"");
    assert_eq!(
        bytes.len(),
        8 + 4 + (bytes.len() - 8 - 4),
        "no content bytes"
    );
    let (decoded, content) = split(&bytes).unwrap();
    assert!(decoded.deleted && content.is_empty());
    assert_eq!(decoded.prev.as_deref(), Some("01ARZ3NDEKTSV4RRFFQ69G5FAV"));
    assert_eq!(decoded.ts, 7);
    assert_eq!(decoded.mtime, 5);
}

#[test]
fn device_names_are_bounded() {
    let mut h = header("a.md", b"x");
    h.device = "d".repeat(MAX_DEVICE_NAME + 1);
    assert!(matches!(
        split(&encode(&h, b"x")),
        Err(ObjectError::BadHeader(_))
    ));
    h.device = "d".repeat(MAX_DEVICE_NAME);
    assert!(split(&encode(&h, b"x")).is_ok());
}

#[test]
fn hash_is_lowercase_sha256_hex() {
    assert_eq!(
        hash_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert!(is_hash(&hash_hex(b"x")));
    assert!(!is_hash("ABC") && !is_hash(&"g".repeat(64)));
}
