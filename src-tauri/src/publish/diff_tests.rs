use super::*;
use crate::publish::config::SiteOptions;
use crate::publish::manifest::{save_manifest, write_snapshot, PublishManifest, PublishedEntry};
use tempfile::tempdir;

fn test_site(included: Vec<&str>, excluded: Vec<&str>) -> PublishSite {
    PublishSite {
        id: "site1".into(),
        slug: "test-site".into(),
        name: "Test Site".into(),
        base_url: String::new(),
        options: SiteOptions::default(),
        included_folders: included.into_iter().map(String::from).collect(),
        excluded_folders: excluded.into_iter().map(String::from).collect(),
    }
}

#[test]
fn publish_flag_precedence_frontmatter_beats_exclude_beats_include() {
    let inc = vec!["Public".to_owned()];
    let exc = vec!["Public/Secret".to_owned()];

    let mut fm_true = HashMap::new();
    fm_true.insert("publish".to_owned(), "true".to_owned());
    let mut fm_false = HashMap::new();
    fm_false.insert("publish".to_owned(), "no".to_owned());

    // Frontmatter publish:true overrides excluded folder
    assert_eq!(
        evaluate_publish_flag("Public/Secret/Override.md", Some(&fm_true), &inc, &exc),
        Some(true)
    );
    // Frontmatter publish:no overrides included folder
    assert_eq!(
        evaluate_publish_flag("Public/Draft.md", Some(&fm_false), &inc, &exc),
        Some(false)
    );
    // Excluded overrides included
    assert_eq!(
        evaluate_publish_flag("Public/Secret/Hidden.md", None, &inc, &exc),
        Some(false)
    );
    // Included folder defaults to true
    assert_eq!(
        evaluate_publish_flag("Public/Home.md", None, &inc, &exc),
        Some(true)
    );
    // Unlisted folder returns None
    assert_eq!(
        evaluate_publish_flag("Other/Note.md", None, &inc, &exc),
        None
    );
}

#[test]
fn scan_changes_classifies_new_changed_unchanged_deleted_and_dotfiles() {
    let tmp = tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let vault = base.join("vault");
    let out = base.join("out");
    std::fs::create_dir_all(vault.join("Public")).unwrap();
    std::fs::create_dir_all(vault.join(".jasper")).unwrap();
    std::fs::create_dir_all(&out).unwrap();

    std::fs::write(vault.join("Public/A.md"), "alpha v2").unwrap();
    std::fs::write(vault.join("Public/B.md"), "bravo").unwrap();
    std::fs::write(vault.join("NewNote.md"), "---\npublish: true\n---\nhi").unwrap();
    std::fs::write(vault.join("Draft.md"), "---\npublish: false\n---\nsecret").unwrap();
    std::fs::write(vault.join("publish.css"), "body { color: red; }").unwrap();
    std::fs::write(vault.join(".jasper/app.json"), "{}").unwrap();

    let mut manifest = PublishManifest::new("site1");
    manifest.files.insert(
        "Public/A.md".into(),
        PublishedEntry {
            path: "Public/A.md".into(),
            sha256: sha256_hex(b"alpha v1"),
            size: 8,
            mtime_ms: 1,
            output_rel: "Public/A.html".into(),
            is_note: true,
            permalink: None,
        },
    );
    manifest.files.insert(
        "Public/B.md".into(),
        PublishedEntry {
            path: "Public/B.md".into(),
            sha256: sha256_hex(b"bravo"),
            size: 5,
            mtime_ms: 1,
            output_rel: "Public/B.html".into(),
            is_note: true,
            permalink: None,
        },
    );
    manifest.files.insert(
        "Removed.md".into(),
        PublishedEntry {
            path: "Removed.md".into(),
            sha256: sha256_hex(b"gone"),
            size: 4,
            mtime_ms: 1,
            output_rel: "Removed.html".into(),
            is_note: true,
            permalink: None,
        },
    );
    save_manifest(&out, &manifest).unwrap();

    let site = test_site(vec!["Public"], vec![]);
    let cache = MetadataCache::build(&vault).unwrap();
    let scan = scan_changes(&vault, &out, &site, &cache).unwrap();

    let by_path: HashMap<_, _> = scan.items.iter().map(|i| (i.path.as_str(), i)).collect();
    assert_eq!(by_path["Public/A.md"].status, "changed");
    assert!(by_path["Public/A.md"].checked);
    assert_eq!(by_path["Public/B.md"].status, "to-delete");
    assert!(!by_path["Public/B.md"].checked);
    assert_eq!(by_path["Removed.md"].status, "deleted");
    assert_eq!(by_path["NewNote.md"].status, "new");
    assert!(by_path["NewNote.md"].checked);
    assert_eq!(by_path["publish.css"].status, "new");
    assert!(!by_path.contains_key("Draft.md"));
    assert!(!by_path.contains_key(".jasper/app.json"));
}

#[test]
fn find_linked_files_discovers_notes_and_media_embeds() {
    let tmp = tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let vault = base.join("vault");
    let out = base.join("out");
    std::fs::create_dir_all(vault.join("assets")).unwrap();
    std::fs::create_dir_all(&out).unwrap();

    std::fs::write(vault.join("Index.md"), "See [[Child]] and ![[pic.png]]").unwrap();
    std::fs::write(vault.join("Child.md"), "Link to [[Grandchild]]").unwrap();
    std::fs::write(vault.join("Grandchild.md"), "leaf").unwrap();
    std::fs::write(vault.join("assets/pic.png"), b"PNGDATA").unwrap();
    std::fs::write(vault.join("Unrelated.md"), "isolated").unwrap();

    let site = test_site(vec![], vec![]);
    let cache = MetadataCache::build(&vault).unwrap();
    let scan = scan_changes(&vault, &out, &site, &cache).unwrap();

    let linked = find_linked_files(&["Index.md".into()], &scan.items, &cache);
    assert_eq!(
        linked,
        vec![
            "Child.md".to_owned(),
            "Grandchild.md".to_owned(),
            "assets/pic.png".to_owned()
        ]
    );
}

#[test]
fn compare_published_file_returns_text_diff_and_image_data_urls() {
    let tmp = tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let vault = base.join("vault");
    let out = base.join("out");
    std::fs::create_dir_all(&vault).unwrap();
    std::fs::create_dir_all(&out).unwrap();

    std::fs::write(vault.join("Note.md"), "line 1\nline 2 updated\n").unwrap();
    write_snapshot(&out, "Note.md", b"line 1\nline 2 old\n").unwrap();

    let cmp = compare_published_file(&vault, &out, "Note.md").unwrap();
    match cmp {
        CompareResult::Text { lines, .. } => {
            assert!(lines.iter().any(|l| l.kind == "same" && l.text == "line 1"));
            assert!(lines
                .iter()
                .any(|l| l.kind == "del" && l.text == "line 2 old"));
            assert!(lines
                .iter()
                .any(|l| l.kind == "add" && l.text == "line 2 updated"));
        }
        _ => panic!("expected text diff"),
    }

    std::fs::write(vault.join("logo.png"), b"NEWPNG").unwrap();
    write_snapshot(&out, "logo.png", b"OLDPNG").unwrap();
    let img_cmp = compare_published_file(&vault, &out, "logo.png").unwrap();
    match img_cmp {
        CompareResult::Image {
            local_data_url,
            live_data_url,
            ..
        } => {
            assert!(local_data_url.starts_with("data:image/png;base64,"));
            assert!(live_data_url.starts_with("data:image/png;base64,"));
            assert_ne!(local_data_url, live_data_url);
        }
        _ => panic!("expected image diff"),
    }
}

#[test]
fn publish_values_that_mean_no_are_not_published() {
    let flag = |value: &str| {
        let fm = extract_frontmatter(&format!("---\npublish: {value}\n---\nx")).unwrap();
        evaluate_publish_flag("N.md", Some(&fm), &["N.md".to_owned()], &[]).unwrap()
    };
    for no in [
        "false",
        "False # not ready",
        "false\t# c",
        "\"false\"",
        "\"false\" # c",
        "'no' # c",
        "off",
        "0",
        "n",
        "null",
        "~",
        "",
        "# todo",
    ] {
        assert!(!flag(no), "publish: {no}");
    }
    for yes in ["true", "yes # go", "\"true\" # c", "on", "1", "a#b"] {
        assert!(flag(yes), "publish: {yes}");
    }
}
