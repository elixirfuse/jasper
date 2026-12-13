use super::*;

const ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";

fn entry(hash: &str) -> TableEntry {
    TableEntry {
        id: ID.to_owned(),
        hash: hash.to_owned(),
        mtime: 7,
        deleted: false,
    }
}

#[test]
fn table_round_trips() {
    let mut table = Table::new();
    table.insert("Notes/a.md".into(), entry(&"a".repeat(64)));
    table.insert(
        "b.md".into(),
        TableEntry {
            id: ID.into(),
            hash: String::new(),
            mtime: 0,
            deleted: true,
        },
    );
    assert_eq!(decode_table(&encode_table(&table)).unwrap(), table);
}

#[test]
fn table_rejects_unsafe_paths_and_malformed_entries() {
    let bad = |path: &str, e: TableEntry| {
        decode_table(&encode_table(&Table::from([(path.to_owned(), e)])))
    };
    let good_hash = "a".repeat(64);
    assert_eq!(
        bad(".jasper/plugins/x/main.js", entry(&good_hash)).unwrap_err(),
        ObjectError::NotSyncablePath(".jasper/plugins/x/main.js".into())
    );
    assert!(matches!(
        bad("a.md", entry("short")).unwrap_err(),
        ObjectError::BadHeader(_)
    ));
    assert!(matches!(
        bad("a.md", entry(&"A".repeat(64))).unwrap_err(),
        ObjectError::BadHeader(_)
    ));
    assert!(matches!(
        bad(
            "a.md",
            TableEntry {
                deleted: true,
                hash: good_hash.clone(),
                ..entry(&good_hash)
            }
        )
        .unwrap_err(),
        ObjectError::BadHeader(_)
    ));
    let mut bad_id = entry(&good_hash);
    bad_id.id = "not a ulid".into();
    assert!(matches!(
        bad("a.md", bad_id).unwrap_err(),
        ObjectError::BadHeader(_)
    ));
    assert!(matches!(
        decode_table(b"nope"),
        Err(ObjectError::BadHeader(_))
    ));
}

#[test]
fn table_caps_apply_before_parsing() {
    let mut oversized = vec![b' '; MAX_TABLE_BYTES + 1];
    oversized[0] = b'{';
    assert_eq!(
        decode_table(&oversized).unwrap_err(),
        ObjectError::TooLarge(MAX_TABLE_BYTES + 1, MAX_TABLE_BYTES)
    );
    // serde_json's own 128-deep recursion limit bounds hostile nesting.
    let deep = format!("{}\"a\"{}", "[".repeat(200), "]".repeat(200));
    assert!(matches!(
        decode_table(deep.as_bytes()),
        Err(ObjectError::BadHeader(_))
    ));
}

#[test]
fn device_index_round_trips_and_validates() {
    let index = DeviceIndex {
        device: "Work laptop".into(),
        label: "Notes".into(),
        created: ID.into(),
        app: "0.1.0".into(),
    };
    assert_eq!(decode_index(&encode_index(&index)).unwrap(), index);
    let legacy: DeviceIndex = serde_json::from_slice(
        br#"{"device":"d","label":"l","created":"01ARZ3NDEKTSV4RRFFQ69G5FAV"}"#,
    )
    .unwrap();
    assert_eq!(legacy.app, "");
    for broken in [
        DeviceIndex {
            device: String::new(),
            ..index.clone()
        },
        DeviceIndex {
            device: "d".repeat(MAX_DEVICE_NAME + 1),
            ..index.clone()
        },
        DeviceIndex {
            label: "l".repeat(MAX_LABEL + 1),
            ..index.clone()
        },
        DeviceIndex {
            created: "yesterday".into(),
            ..index.clone()
        },
    ] {
        assert_eq!(
            decode_index(&encode_index(&broken)).unwrap_err(),
            ObjectError::BadHeader("invalid device index".into())
        );
    }
}
