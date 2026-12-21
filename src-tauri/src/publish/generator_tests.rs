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

/// Publishing one note must not push the unpublished edits of the others.
#[test]
fn publishing_one_note_leaves_other_drafts_unpublished() {
    let tmp = tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let (vault, out) = (base.join("vault"), base.join("out"));
    std::fs::create_dir_all(&vault).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(vault.join("A.md"), "a one").unwrap();
    std::fs::write(vault.join("B.md"), "b one").unwrap();
    std::fs::write(vault.join("Gone.md"), "still live").unwrap();
    let site = make_site();
    let publish = |names: &[&str]| {
        let cache = MetadataCache::build(&vault).unwrap();
        let actions: Vec<_> = names
            .iter()
            .map(|n| ChangeAction {
                path: (*n).into(),
                action: "publish".into(),
            })
            .collect();
        let cancel = AtomicBool::new(false);
        apply_publish_changes(&vault, &out, &site, &cache, &actions, &cancel, |_| {}).unwrap();
    };
    publish(&["A.md", "B.md", "Gone.md"]);
    std::fs::write(vault.join("A.md"), "a two").unwrap();
    std::fs::write(vault.join("B.md"), "b PRIVATE DRAFT").unwrap();
    std::fs::remove_file(vault.join("Gone.md")).unwrap();
    publish(&["A.md"]);

    let read = |rel: &str| std::fs::read_to_string(out.join(rel)).unwrap();
    assert!(read("A.html").contains("a two"));
    assert!(read("B.html").contains("b one") && !read("B.html").contains("DRAFT"));
    let index = read("assets/search-index.json");
    assert!(!index.contains("DRAFT"));
    assert!(index.contains("still live"), "not unpublished yet");
}

#[test]
fn an_unreadable_manifest_stops_a_publish_instead_of_starting_over() {
    let tmp = tempdir().unwrap();
    let out = tmp.path().canonicalize().unwrap();
    let path = crate::publish::manifest::manifest_path(&out);
    assert!(load_manifest(&out, "s").unwrap().files.is_empty());
    std::fs::write(&path, "{ cut off").unwrap();
    assert!(load_manifest(&out, "s").is_err());
    std::fs::File::create(&path)
        .unwrap()
        .set_len(64 * 1024 * 1024)
        .unwrap();
    assert!(load_manifest(&out, "s").is_err());
}

#[test]
fn a_finished_publish_frees_only_its_own_slot() {
    let slots = std::sync::Arc::new(crate::publish::PublishSlots::default());
    let first = slots.begin_run().unwrap();
    assert!(slots.begin_run().is_none(), "one publish at a time");
    slots.reset(); // the vault closed; the first run is still winding down
    assert!(first.load(Ordering::Relaxed));
    let second = slots.begin_run().unwrap();
    slots.end_run(&first);
    assert!(slots.begin_run().is_none(), "the second run still holds it");
    slots.end_run(&second);
    assert!(slots.begin_run().is_some());
}
