use super::*;

#[test]
fn path_key_is_readable_stable_and_short() {
    let key = path_key("Notes/Book Ideas.md");
    assert_eq!(key, "Notes_Book_Ideas.md-4c62b6b70ce02b6f");
    assert_eq!(
        key,
        path_key("Notes/Book Ideas.md"),
        "must be deterministic"
    );
    assert!(key.len() <= 65);
    assert!(key.is_ascii());
    assert!(is_valid_store_key(&format!(
        "jasper-sync/devices/0123456789abcdef/v/{key}/x"
    )));
}

#[test]
fn path_key_separates_paths_that_sanitizing_alone_would_merge() {
    let a = path_key("a/b.md");
    let b = path_key("a_b.md");
    let c = path_key("a/b/c.md");
    assert_ne!(a, b);
    assert_ne!(a, c);
    assert_ne!(b, c);
    // Case-variant paths are distinct files on some vaults.
    assert_ne!(path_key("Notes/A.md"), path_key("Notes/a.md"));
}

#[test]
fn path_key_handles_odd_paths() {
    // Nothing survives sanitizing: the hash alone is the key.
    assert_eq!(path_key("///").len(), 16);
    assert_eq!(path_key("你好"), "670d9743542cae3e");
    assert!(path_key("你好").chars().all(|c| c.is_ascii_alphanumeric()));
    // A very long path is truncated to a bounded stem.
    let long = "x".repeat(5_000);
    let key = path_key(&long);
    assert!(key.len() <= 65, "{}", key.len());
    assert_ne!(
        key,
        path_key(&format!("{long}y")),
        "truncation must not merge"
    );
    // Must not start with a dot, or it would be a hidden directory.
    assert!(!path_key(".well-known/x").starts_with('.'));
}

#[test]
fn store_key_rejects_anything_that_could_escape_or_hide() {
    assert!(is_valid_store_key(
        "jasper-sync/devices/0123456789abcdef.json"
    ));
    assert!(is_valid_store_key("a-b_c.d/e"));
    for bad in [
        "",
        "/abs",
        "a/",
        "a//b",
        "../a",
        "a/../b",
        ".hidden",
        "a/.b",
        "a/..",
        "sp ace",
        "héllo",
        "a:b",
        "a\\b",
        "a\nb",
        &"x".repeat(600),
    ] {
        assert!(!is_valid_store_key(bad), "{bad:?} must be rejected");
    }
    // A vault path may be used as a mirror key but is not a store key.
    assert!(is_allowed_key("Notes/Book Ideas.md"));
    assert!(!is_valid_store_key("Notes/Book Ideas.md"));
    assert!(!is_allowed_key(".jasper/plugins/x/main.js"));
}

#[test]
fn hidden_and_unsafe_paths_never_sync() {
    for good in [
        "a.md",
        "Notes/Book Ideas.md",
        "attachments/img 1.png",
        "a.b/c.d.e.md",
    ] {
        assert!(is_syncable(good), "{good}");
    }
    for bad in [
        ".jasper/app.json",
        ".obsidian/x.json",
        "a/.hidden.md",
        ".trash/x.md",
        "a/b/.env",
        "",
        "/a.md",
        "../a.md",
        "a/../b.md",
        "a\\b.md",
        "a//b.md",
        "CON.txt",
        "a:b.md",
        "trailing.",
        "trailing ",
    ] {
        assert!(!is_syncable(bad), "{bad:?} must never sync");
    }
}

#[test]
fn device_ids_and_shards() {
    let id = new_device_id().unwrap();
    assert!(is_device_id(&id), "{id}");
    assert_eq!(id.len(), 16);
    assert_ne!(id, new_device_id().unwrap());
    for bad in [
        "",
        "0123456789ABCDEF",
        "0123456789abcdeg",
        "0123456789abcdef0",
        "../..",
    ] {
        assert!(!is_device_id(bad), "{bad:?}");
    }
    for shard in 0..16u8 {
        let s = format!("{shard:x}");
        assert!(is_shard(&s));
    }
    assert!(!is_shard("") && !is_shard("A") && !is_shard("10"));
    assert_eq!(shard_of("Notes/a.md"), shard_of("Notes/a.md"));
    assert!(is_shard(&shard_of("x")));
}

#[test]
fn default_filter_syncs_notes_and_media_but_nothing_unknown() {
    let f = SyncFilter::default();
    for on in [
        "a.md", "A.MD", "x.canvas", "y.base", "p.png", "p.JPG", "a.pdf", "v.mp4", "s.mp3",
    ] {
        assert!(f.allows(on), "{on} should sync by default");
    }
    for off in [
        "a.xyz",
        "noext",
        "script.js",
        "lib/main.js",
        "node_modules/x/index.js",
        ".jasper/app.json",
    ] {
        assert!(!f.allows(off), "{off} should not sync by default");
    }
}

#[test]
fn filter_toggles_and_excluded_folders() {
    let mut f = SyncFilter::default();
    f.types.image = false;
    assert!(!f.allows("a.png"));
    assert!(f.allows("a.md"));
    f.types.other = true;
    assert!(f.allows("a.xyz"));

    let f = SyncFilter {
        excluded_folders: SyncFilter::normalize_folders([
            "Templates".to_string(),
            " /Daily/ ".to_string(),
            "no/..".to_string(),
            "  ".to_string(),
        ]),
        ..SyncFilter::default()
    };
    assert!(!f.allows("Templates/a.md"));
    assert!(
        !f.allows("templates/sub/b.md"),
        "folders match case-insensitively"
    );
    assert!(!f.allows("Daily/2026-01-01.md"));
    // A same-prefixed sibling is a different folder.
    assert!(f.allows("Templates Old/a.md"));
    assert!(f.allows("Daily Notes/a.md"));
    assert!(f.allows("Templates.md"));
    assert_eq!(f.excluded_folders.len(), 2);

    // Any alphabet, and an accent typed as one character or found on disk as
    // a letter and a mark.
    let f = SyncFilter {
        excluded_folders: SyncFilter::normalize_folders([
            "архив".to_string(),
            "\u{c9}t\u{e9}".to_string(),
        ]),
        ..SyncFilter::default()
    };
    assert!(!f.allows("Архив/a.md"));
    assert!(!f.allows("E\u{301}te\u{301}/a.md"));
    assert!(f.allows("Архивы/a.md"));
}

#[test]
fn markdown_detection_is_case_insensitive_and_name_scoped() {
    assert!(is_markdown("a.md"));
    assert!(is_markdown("Notes/README.MD"));
    assert!(!is_markdown("a.mda"));
    assert!(!is_markdown("a.md/x.png"));
    assert!(!is_markdown("md"));
    assert!(!is_markdown("mdx"));
    // The third byte from the end can be inside a character.
    assert!(!is_markdown("заметка"));
    assert!(!is_markdown("a\u{1f600}"));
    assert!(is_markdown("заметка.md"));
    assert!(is_markdown("x.MD"));
    // Only the file name's own suffix counts.
    assert!(!is_markdown("notes.md/attached.txt"));
}

#[test]
fn key_builders_share_one_layout() {
    let dev = "0123456789abcdef";
    assert_eq!(
        device_index(dev),
        "jasper-sync/devices/0123456789abcdef.json"
    );
    assert_eq!(
        table_key(dev, "a"),
        "jasper-sync/devices/0123456789abcdef/t/a.json"
    );
    assert_eq!(table_prefix(dev), "jasper-sync/devices/0123456789abcdef/t/");
    let pk = path_key("a.md");
    assert_eq!(
        version_key(dev, &pk, "01ARZ3NDEKTSV4RRFFQ69G5FAV"),
        format!("jasper-sync/devices/{dev}/v/{pk}/01ARZ3NDEKTSV4RRFFQ69G5FAV")
    );
    assert!(
        version_key(dev, &pk, "01ARZ3NDEKTSV4RRFFQ69G5FAV").starts_with(&versions_prefix(dev, &pk))
    );
}

#[test]
fn the_sync_area_is_never_a_vault_path() {
    for path in [
        "jasper-sync",
        "jasper-sync/devices.json",
        "Jasper-Sync/a.md",
        "jasper-sync/devices/0123456789abcdef/t/3.json",
    ] {
        assert!(!is_syncable(path), "{path}");
        assert!(!SyncFilter::default().allows(path), "{path}");
    }
    // Only the top-level folder is reserved.
    assert!(is_syncable("jasper-sync-notes/a.md"));
    assert!(is_syncable("notes/jasper-sync/a.md"));
}

#[test]
fn conflict_copies_keep_the_folder_and_extension() {
    assert_eq!(
        conflict_copy_path("Notes/a.md", "Phone", "2026-12-12 10-30"),
        "Notes/a (Conflicted copy Phone 2026-12-12 10-30).md"
    );
    assert_eq!(
        conflict_copy_path("a", "Phone", "x"),
        "a (Conflicted copy Phone x)"
    );
    // Only the file name's own suffix is kept.
    assert_eq!(
        conflict_copy_path("notes.md/attached.txt", "P", "x"),
        "notes.md/attached (Conflicted copy P x).txt"
    );
    // Characters a file name cannot hold are replaced.
    assert_eq!(
        conflict_copy_path("a.md", "My:Phone?", "x"),
        "a (Conflicted copy My_Phone_ x).md"
    );
    assert_eq!(
        conflict_copy_path(".md", "P", "x"),
        " (Conflicted copy P x).md"
    );
    // A long name is shortened, never the suffix.
    let out = conflict_copy_path(
        &format!("{}.md", "n".repeat(250)),
        "Phone",
        "2026-12-12 10-30",
    );
    assert!(is_syncable(&out), "{out}");
    assert!(out.len() <= 255);
    assert!(out.ends_with("(Conflicted copy Phone 2026-12-12 10-30).md"));
    let out = conflict_copy_path(
        &format!("{}.md", "é".repeat(250)),
        "Phone",
        "2026-12-12 10-30",
    );
    assert!(is_syncable(&out) && out.len() <= 255 && out.ends_with(".md"));
}

#[test]
fn throttle_grows_with_file_size() {
    assert_eq!(throttle_secs(0), 10);
    assert_eq!(throttle_secs(10 * 1024 - 1), 10);
    assert_eq!(throttle_secs(10 * 1024), 20);
    assert_eq!(throttle_secs(100 * 1024 - 1), 20);
    assert_eq!(throttle_secs(100 * 1024), 30);
}

#[test]
fn local_stamp_is_a_readable_date_time() {
    let stamp = local_stamp();
    assert_eq!(stamp.len(), 16, "{stamp}");
    assert_eq!(&stamp[4..5], "-");
    assert_eq!(&stamp[10..11], " ");
    assert!(stamp[11..].starts_with(|c: char| c.is_ascii_digit()));
}
