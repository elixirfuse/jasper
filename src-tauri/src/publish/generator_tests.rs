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

    let summary = apply_publish_changes(&vault, &out, &site, &actions, &cancel, |ev| {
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
        let actions: Vec<_> = names
            .iter()
            .map(|n| ChangeAction {
                path: (*n).into(),
                action: "publish".into(),
            })
            .collect();
        let cancel = AtomicBool::new(false);
        apply_publish_changes(&vault, &out, &site, &actions, &cancel, |_| {}).unwrap();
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

/// A vault and an output folder, with a site that has no home note.
struct Fixture {
    _tmp: tempfile::TempDir,
    vault: std::path::PathBuf,
    out: std::path::PathBuf,
    site: PublishSite,
}

impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let tmp = tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let (vault, out) = (base.join("vault"), base.join("out"));
        std::fs::create_dir_all(&vault).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let mut site = make_site();
        site.options.index_file.clear();
        let fx = Self {
            _tmp: tmp,
            vault,
            out,
            site,
        };
        for (rel, text) in files {
            fx.write(rel, text);
        }
        fx
    }

    fn write(&self, rel: &str, bytes: impl AsRef<[u8]>) {
        let path = self.vault.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn run(&self, action: &str, rels: &[&str]) -> PublishApplySummary {
        let actions: Vec<_> = rels
            .iter()
            .map(|rel| ChangeAction {
                path: (*rel).into(),
                action: action.into(),
            })
            .collect();
        let cancel = AtomicBool::new(false);
        apply_publish_changes(
            &self.vault,
            &self.out,
            &self.site,
            &actions,
            &cancel,
            |_| {},
        )
        .unwrap()
    }

    fn publish(&self, rels: &[&str]) {
        assert_eq!(self.run("publish", rels).failed, Vec::<String>::new());
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.out.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    /// `.html` files at the top of the site, by their exact names.
    fn root_pages(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.out)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.ends_with(".html"))
            .collect();
        names.sort();
        names
    }
}

fn assert_has(html: &str, part: &str) {
    assert!(html.contains(part), "{part} missing in {html}");
}

#[test]
fn changing_a_permalink_removes_the_old_page() {
    let fx = Fixture::new(&[("Note.md", "---\npermalink: secret-draft\n---\none")]);
    fx.publish(&["Note.md"]);
    assert_eq!(fx.root_pages(), ["index.html", "secret-draft.html"]);
    fx.write("Note.md", "---\npermalink: final\n---\ntwo");
    fx.publish(&["Note.md"]);
    assert_eq!(fx.root_pages(), ["final.html", "index.html"]);
    fx.write("Note.md", "three");
    fx.publish(&["Note.md"]);
    assert_eq!(fx.root_pages(), ["Note.html", "index.html"]);
    fx.run("delete", &["Note.md"]);
    assert_eq!(fx.root_pages(), ["index.html"]);
}

#[test]
fn a_page_name_taken_over_by_another_note_survives_the_move() {
    let fx = Fixture::new(&[
        ("A.md", "---\npermalink: start\n---\nfrom a"),
        ("B.md", "from b"),
    ]);
    fx.publish(&["A.md", "B.md"]);
    fx.write("A.md", "from a");
    fx.write("B.md", "---\npermalink: start\n---\nfrom b");
    fx.publish(&["B.md", "A.md"]);
    assert_eq!(fx.root_pages(), ["A.html", "index.html", "start.html"]);
    assert_has(&fx.read("start.html"), "from b");
}

#[test]
fn heading_links_point_at_the_ids_on_the_page() {
    let fx = Fixture::new(&[
        (
            "A.md",
            "[[B#Step One]] [[B#Part#Step One]] [[B#^block]] [[#Own Part]]\n\n## Own Part",
        ),
        ("B.md", "## Part\n### Step One\ntext ^block"),
    ]);
    fx.publish(&["A.md", "B.md"]);
    let a = fx.read("A.html");
    let to_step = "href=\"B.html#user-content-h-step-one\"";
    assert_eq!(a.matches(to_step).count(), 2, "{a}");
    assert_has(&a, "href=\"B.html\"");
    // In the text and in the outline.
    assert_eq!(a.matches("href=\"#user-content-h-own-part\"").count(), 2);
    assert_has(&a, "id=\"user-content-h-own-part\"");
    assert_has(&fx.read("B.html"), "id=\"user-content-h-step-one\"");
}

#[test]
fn a_home_note_in_a_subfolder_works_from_the_site_root() {
    let mut fx = Fixture::new(&[
        (
            "Public/Home.md",
            "[[About]] ![[pic.png]] [md](About.md) ![alt](pic.png)",
        ),
        ("Public/About.md", "about"),
        ("Public/pic.png", "PNG"),
    ]);
    fx.site.options.index_file = "Public/Home.md".into();
    fx.publish(&["Public/Home.md", "Public/About.md", "Public/pic.png"]);
    let (root, own) = (fx.read("index.html"), fx.read("Public/Home.html"));
    assert_eq!(root.matches("href=\"Public/About.html\"").count(), 2);
    assert_eq!(root.matches("src=\"Public/pic.png\"").count(), 2);
    assert_eq!(own.matches("href=\"About.html\"").count(), 2);
    assert_eq!(own.matches("src=\"pic.png\"").count(), 2);
}

#[test]
fn urls_are_percent_encoded_and_data_keys_are_not() {
    let mut names = vec!["A.md", "C# notes.md", "50%20 off.md"];
    // Windows cannot have a `?` in a file name.
    if cfg!(not(windows)) {
        names.push("Why?.md");
    }
    let fx = Fixture::new(&[]);
    for name in &names {
        fx.write(name, "[[Why?]] [[50%20 off]] [c](C%23%20notes.md#Top)");
    }
    fx.publish(&names);
    let (page, index, sitemap) = (
        fx.read("A.html"),
        fx.read("index.html"),
        fx.read("sitemap.xml"),
    );
    assert_has(&page, "href=\"50%2520%20off.html\"");
    assert_has(&page, "href=\"C%23%20notes.html#user-content-h-top\"");
    assert_has(&index, "href=\"C%23%20notes.html\"");
    assert_has(&sitemap, "/C%23%20notes.html</loc>");
    if cfg!(not(windows)) {
        assert_has(&page, "href=\"Why%3F.html\"");
        assert_has(&index, "href=\"Why%3F.html\"");
    }
    assert_has(&fx.read("assets/site-data.json"), "\"C# notes.html\"");
    assert_has(&fx.read("C# notes.html"), "data-page-url=\"C# notes.html\"");
}

#[test]
fn page_and_pdf_embeds_and_markdown_links_lead_to_published_files() {
    let fx = Fixture::new(&[
        (
            "Sub/A.md",
            "![[Other]] ![[doc.pdf]] [[doc.pdf]] [up](../Other.md#Top) [own](B.md) \
             [by name](Other.md) [no](Missing.md) [web](https://e.com/x.md) [h](#Top)",
        ),
        ("Sub/B.md", "b"),
        ("B.md", "root b"),
        ("Other.md", "o"),
        ("doc.pdf", "PDF"),
    ]);
    fx.publish(&["Sub/A.md", "Sub/B.md", "B.md", "Other.md", "doc.pdf"]);
    let a = fx.read("Sub/A.html");
    assert!(!a.contains("<img"), "{a}");
    assert!(!a.contains("wikilink-unresolved"), "{a}");
    assert_has(&a, "<a class=\"wikilink\" href=\"../Other.html\"");
    assert_eq!(a.matches("href=\"../doc.pdf\"").count(), 2, "{a}");
    for href in [
        "../Other.html#user-content-h-top",
        "B.html",
        "Missing.md",
        "https://e.com/x.md",
        "#user-content-h-top",
    ] {
        assert_has(&a, &format!("href=\"{href}\""));
    }
    assert_eq!(a.matches("href=\"../Other.html\"").count(), 2, "{a}");
}

#[test]
fn markdown_links_never_lead_to_another_file_than_written() {
    let fx = Fixture::new(&[
        (
            "Sub/A.md",
            "[web](https://e.com/../../../Other.md) [cut](C%23%20notes.md) [ok](../Deep/C%23%20notes.md)",
        ),
        ("Other.md", "o"),
        ("C.md", "c"),
        ("Deep/C# notes.md", "sharp"),
    ]);
    fx.publish(&["Sub/A.md", "Other.md", "C.md", "Deep/C# notes.md"]);
    let a = fx.read("Sub/A.html");
    assert_has(&a, "href=\"https://e.com/../../../Other.md\"");
    assert_has(&a, "href=\"C%23%20notes.md\"");
    assert_has(&a, "href=\"../Deep/C%23%20notes.html\"");
}

/// The second build starts while the first is open, and must see its result.
#[test]
fn overlapping_builds_keep_each_others_pages() {
    use crate::publish::{save_publish_config, PublishConfig, PublishSlots};
    let fx = Fixture::new(&[("A.md", "a"), ("B.md", "b")]);
    let cfg = PublishConfig {
        active_site_id: Some(fx.site.id.clone()),
        sites: vec![fx.site.clone()],
    };
    save_publish_config(&fx.vault, &cfg).unwrap();
    let slots = PublishSlots::default();
    let cancel = AtomicBool::new(false);
    let build = |rel: &str, on_start: &dyn Fn()| {
        let actions = [ChangeAction {
            path: rel.into(),
            action: "publish".into(),
        }];
        slots
            .build(&fx.vault, &fx.site.id, |site| {
                apply_publish_changes(&fx.vault, &fx.out, site, &actions, &cancel, |ev| {
                    if ev.status == "uploading" {
                        on_start();
                    }
                })
            })
            .unwrap();
    };
    let (started, first_open) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        let build = &build;
        s.spawn(move || {
            build("A.md", &|| {
                started.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(100));
            })
        });
        first_open.recv().unwrap();
        build("B.md", &|| {});
    });
    let manifest = load_manifest(&fx.out, &fx.site.id).unwrap();
    let files: Vec<&str> = manifest.files.keys().map(String::as_str).collect();
    assert_eq!(files, ["A.md", "B.md"]);
    let unknown = slots.build(&fx.vault, "gone", |_| Ok(()));
    assert!(matches!(unknown, Err(VaultError::NotFound)));
}

#[test]
fn the_sitemap_goes_when_the_site_should_not_have_one() {
    let mut fx = Fixture::new(&[("A.md", "a")]);
    let sitemap = fx.out.join("sitemap.xml");
    fx.publish(&["A.md"]);
    assert!(sitemap.exists());
    fx.site.options.noindex = true;
    rebuild_site(&fx.vault, &fx.out, &fx.site).unwrap();
    assert!(!sitemap.exists());
    fx.site.options.noindex = false;
    rebuild_site(&fx.vault, &fx.out, &fx.site).unwrap();
    assert!(sitemap.exists());
    fx.site.base_url.clear();
    rebuild_site(&fx.vault, &fx.out, &fx.site).unwrap();
    assert!(!sitemap.exists());
}

#[test]
fn a_root_index_note_is_the_front_page_whatever_its_case() {
    for name in ["Index.md", "index.md"] {
        let mut fx = Fixture::new(&[(name, "MY HOME"), ("B.md", "[[index]]")]);
        fx.publish(&[name, "B.md"]);
        // One file, by the only name every web host serves for `/`.
        assert_eq!(fx.root_pages(), ["B.html", "index.html"]);
        assert_has(&fx.read("index.html"), "MY HOME");
        assert_has(&fx.read("B.html"), "href=\"index.html\"");
        // A home note that is not published must not bring the list back.
        fx.site.options.index_file = "Missing.md".into();
        rebuild_site(&fx.vault, &fx.out, &fx.site).unwrap();
        assert_has(&fx.read("index.html"), "MY HOME");
        fx.run("delete", &[name]);
        assert!(!fx.read("index.html").contains("MY HOME"));
    }
}

#[test]
fn notes_that_cannot_get_a_page_fail_and_keep_the_published_one() {
    let fx = Fixture::new(&[("Latin.md", "first version")]);
    fx.publish(&["Latin.md"]);
    fx.write("Latin.md", b"caf\xe9");
    std::fs::File::create(fx.vault.join("Big.md"))
        .unwrap()
        .set_len(MAX_TEXT_FILE_SIZE + 1)
        .unwrap();
    let summary = fx.run("publish", &["Latin.md", "Big.md"]);
    assert_eq!(summary.failed, ["Latin.md", "Big.md"]);
    assert_eq!(summary.published, 0);
    let manifest = load_manifest(&fx.out, &fx.site.id).unwrap();
    assert!(!manifest.files.contains_key("Big.md"));
    assert_has(&fx.read("Latin.html"), "first version");
}

#[test]
fn comments_do_not_reach_the_search_index_or_the_graph() {
    let fx = Fixture::new(&[
        ("A.md", "hi #seen %% ask #client-acme, see [[Salary]] %%"),
        ("Salary.md", "s"),
    ]);
    fx.publish(&["A.md", "Salary.md"]);
    let search = fx.read("assets/search-index.json");
    assert!(search.contains("seen") && !search.contains("client-acme"));
    let data: serde_json::Value = serde_json::from_str(&fx.read("assets/site-data.json")).unwrap();
    assert_eq!(data["graph"]["edges"], serde_json::json!([]));
    assert_eq!(data["backlinks"], serde_json::json!({}));
}
