use super::*;
use tempfile::tempdir;

fn make_site() -> PublishSite {
    PublishSite {
        id: "site1".into(),
        slug: "docs".into(),
        name: "My Docs".into(),
        base_url: "https://docs.example.com".into(),
        options: SiteOptions {
            site_name: "My Docs".into(),
            index_file: "Home.md".into(),
            navigation_hidden_items: vec!["Hidden.md".into()],
            navigation_order: vec!["Guide".into(), "Home.md".into()],
            ..SiteOptions::default()
        },
        included_folders: Vec::new(),
        excluded_folders: Vec::new(),
    }
}

#[test]
fn apply_publish_changes_builds_sanitized_site_indexes_and_unpublishes() {
    let tmp = tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let vault = base.join("vault");
    let out = base.join("out");
    std::fs::create_dir_all(vault.join("Guide")).unwrap();
    std::fs::create_dir_all(&out).unwrap();

    std::fs::write(
        vault.join("Home.md"),
        "# Welcome\nLink to [[Getting Started]]\n<script>alert(1)</script>\n<img src=x onerror=alert(2)>",
    )
    .unwrap();
    std::fs::write(
        vault.join("Guide/Getting Started.md"),
        "---\npermalink: start-here\ntags: [intro]\n---\n## Step One\nBack to [[Home]] and [[Unpublished]]",
    )
    .unwrap();
    std::fs::write(vault.join("Hidden.md"), "Secret nav page").unwrap();

    let site = make_site();
    let cache = MetadataCache::build(&vault).unwrap();
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();
    let actions = vec![
        ChangeAction {
            path: "Home.md".into(),
            action: "publish".into(),
        },
        ChangeAction {
            path: "Guide/Getting Started.md".into(),
            action: "publish".into(),
        },
        ChangeAction {
            path: "Hidden.md".into(),
            action: "publish".into(),
        },
    ];

    let summary = apply_publish_changes(&vault, &out, &site, &cache, &actions, &cancel, |ev| {
        events.push(ev);
    })
    .unwrap();
    assert_eq!(summary.published, 3);
    assert!(summary.failed.is_empty());
    assert!(!summary.cancelled);

    // Homepage generated at index.html and Home.html
    let home_html = std::fs::read_to_string(out.join("index.html")).unwrap();
    assert!(home_html.contains("start-here.html"));
    assert!(!home_html.contains("<script>"));
    assert!(!home_html.contains("onerror"));

    // Permalink output + unresolved link preserved cleanly
    let start_html = std::fs::read_to_string(out.join("start-here.html")).unwrap();
    assert!(start_html.contains("Home.html"));
    assert!(start_html.contains("wikilink-unresolved"));
    assert!(start_html.contains("On this page"));

    // Search index + site-data + robots + sitemap exist
    let site_data: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("assets/site-data.json")).unwrap())
            .unwrap();
    let nav_paths: Vec<&str> = site_data["nav"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["path"].as_str())
        .collect();
    assert_eq!(nav_paths, vec!["Guide", "Home.md"]); // Hidden.md omitted, Guide ordered first
    assert!(
        site_data["backlinks"]["Home.html"]
            .as_array()
            .unwrap()
            .len()
            == 1
    );

    let sitemap = std::fs::read_to_string(out.join("sitemap.xml")).unwrap();
    assert!(sitemap.contains("https://docs.example.com/start-here.html"));

    // Unpublish Hidden.md
    let del_summary = apply_publish_changes(
        &vault,
        &out,
        &site,
        &cache,
        &[ChangeAction {
            path: "Hidden.md".into(),
            action: "delete".into(),
        }],
        &cancel,
        |_| {},
    )
    .unwrap();
    assert_eq!(del_summary.deleted, 1);
    assert!(!out.join("Hidden.html").exists());
}
