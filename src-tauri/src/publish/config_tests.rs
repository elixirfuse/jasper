use super::*;
use tempfile::tempdir;

#[test]
fn site_options_defaults_preserve_true_booleans_when_missing() {
    let parsed: SiteOptions = serde_json::from_str("{}").unwrap();
    assert!(parsed.show_theme_toggle);
    assert!(parsed.show_hover_preview);
    assert!(parsed.readable_line_length);
    assert!(parsed.show_navigation);
    assert!(parsed.show_search);
    assert!(parsed.show_graph);
    assert!(parsed.show_outline);
    assert!(parsed.show_backlinks);
    assert!(!parsed.noindex);
    assert!(!parsed.hide_title);
    assert!(!parsed.strict_line_breaks);
    assert!(!parsed.sliding_window_mode);
    assert_eq!(parsed.default_theme, "system");
}

#[test]
fn validate_slug_enforces_charset_and_edges() {
    assert_eq!(validate_slug("My-Site-1").unwrap(), "my-site-1");
    assert!(validate_slug("").is_err());
    assert!(validate_slug("-bad").is_err());
    assert!(validate_slug("bad-").is_err());
    assert!(validate_slug("bad_slug").is_err());
    assert!(validate_slug("bad/slug").is_err());
    assert!(validate_slug(&"a".repeat(65)).is_err());
}

#[test]
fn validate_base_url_accepts_https_and_rejects_javascript() {
    assert_eq!(validate_base_url("").unwrap(), "");
    assert_eq!(
        validate_base_url("docs.example.com/").unwrap(),
        "https://docs.example.com"
    );
    assert_eq!(
        validate_base_url("http://localhost:8080/").unwrap(),
        "http://localhost:8080"
    );
    assert!(validate_base_url("javascript:alert(1)").is_err());
    assert!(validate_base_url("file:///etc/passwd").is_err());
}

#[test]
fn normalize_folder_filter_cleans_and_rejects_traversal() {
    assert_eq!(
        normalize_folder_filter("/Public/Notes/").unwrap(),
        "Public/Notes"
    );
    assert_eq!(normalize_folder_filter("docs\\sub").unwrap(), "docs/sub");
    assert!(normalize_folder_filter("../secret").is_err());
    assert!(normalize_folder_filter(".jasper").is_err());
    assert!(normalize_folder_filter("/").is_err());
}

#[test]
fn validate_output_dir_rejects_vault_root_and_jasper_dir() {
    let tmp = tempdir().unwrap();
    let vault = tmp.path().join("vault");
    let jasper = vault.join(".jasper");
    let out = tmp.path().join("site-out");
    std::fs::create_dir_all(&jasper).unwrap();
    std::fs::create_dir_all(&out).unwrap();

    assert!(validate_output_dir(&vault, &vault).is_err());
    assert!(validate_output_dir(&vault, &jasper).is_err());
    assert!(validate_output_dir(&vault, &jasper.join("sub")).is_err());
    assert_eq!(
        validate_output_dir(&vault, &out).unwrap(),
        out.canonicalize().unwrap()
    );
}

#[test]
fn config_round_trip_and_corrupt_fallback() {
    let tmp = tempdir().unwrap();
    let vault = tmp.path();
    std::fs::create_dir_all(vault.join(".jasper")).unwrap();

    // Missing file returns default
    assert!(load_publish_config(vault).sites.is_empty());

    // Corrupt file returns default
    std::fs::write(publish_config_path(vault), "{broken json").unwrap();
    assert!(load_publish_config(vault).sites.is_empty());

    let cfg = PublishConfig {
        active_site_id: Some("site1".into()),
        sites: vec![PublishSite {
            id: "site1".into(),
            slug: "my-notes".into(),
            name: "My Notes".into(),
            base_url: "https://notes.example.com".into(),
            options: SiteOptions::default(),
            included_folders: vec!["Public".into()],
            excluded_folders: vec!["Private".into()],
        }],
    };
    save_publish_config(vault, &cfg).unwrap();
    let loaded = load_publish_config(vault);
    assert_eq!(loaded.sites.len(), 1);
    assert_eq!(loaded.sites[0].slug, "my-notes");
    assert_eq!(loaded.sites[0].options.site_name, "My Notes");
}

/// Two publish commands that overlap (they run on different threads) must
/// both land. The first edit is held open while the second runs, which is
/// the interleaving that used to drop the second one's change.
#[test]
fn overlapping_config_updates_both_survive() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let lock = std::sync::Mutex::new(());
    let site = |id: &str| PublishSite {
        id: id.into(),
        slug: id.into(),
        name: id.into(),
        base_url: String::new(),
        options: SiteOptions::default(),
        included_folders: Vec::new(),
        excluded_folders: Vec::new(),
    };
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        s.spawn(|| {
            update_publish_config(root, &lock, |cfg| {
                cfg.sites.push(site("first"));
                entered_tx.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(100));
                Ok(())
            })
            .unwrap();
        });
        entered_rx.recv().unwrap();
        update_publish_config(root, &lock, |cfg| {
            cfg.sites.push(site("second"));
            Ok(())
        })
        .unwrap();
    });
    let ids: Vec<String> = load_publish_config(root)
        .sites
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, ["first", "second"]);
}
