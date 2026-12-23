//! Tests for the HTML importer (port of the reference html import.test.ts,
//! zip.test.ts, and the headless parts of html/convert.test.ts, plus the
//! fixture recordings under tests/fixtures/html, compared structurally).
//!
//! Two deliberate divergences from the reference recordings, both visible
//! in these tests: identical-byte attachments are reused instead of
//! duplicated (the shared base's attachment write dedupes), and this
//! portable core never fetches remote media (their elements stay as
//! converted and the sources are reported skipped).

use super::*;
use crate::context::{ImportContext, ImportHooks, ImportLogEntry};
use crate::model::{SourceEntry, SourceFile, SourceFolder, SourceLoader};
use crate::options::DuplicateHandling;
use crate::vault::MemoryVaultWriter;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

// ---------------------------------------------------------------------------
// Helpers.
// ---------------------------------------------------------------------------

fn page(name: &str, html: &str) -> SourceEntry {
    SourceEntry::File(SourceFile::from_bytes(name, html.as_bytes().to_vec()))
}

fn folder(name: &str, children: Vec<SourceEntry>) -> SourceEntry {
    SourceEntry::Folder(SourceFolder::new(name, name, children))
}

fn import_opts(duplicates: DuplicateHandling) -> ImportOptions {
    ImportOptions {
        output_folder: "Import".into(),
        duplicates,
        ..Default::default()
    }
}

fn run_import(
    entries: Vec<SourceEntry>,
    opts: &ImportOptions,
) -> (Arc<ImportContext>, MemoryVaultWriter) {
    let ctx = Arc::new(ImportContext::new());
    let vault = MemoryVaultWriter::new();
    let source = SourceRoot::new(entries);
    HtmlImporter
        .import(&ctx, &source, opts, &vault)
        .expect("import should not fail fatally");
    (ctx, vault)
}

fn note(vault: &MemoryVaultWriter, path: &str) -> String {
    String::from_utf8(vault.read_file(path).expect(path)).unwrap()
}

fn vault_paths(vault: &MemoryVaultWriter) -> Vec<String> {
    vault
        .snapshot()
        .into_iter()
        .map(|(path, _)| path)
        .filter(|path| path.ends_with(".md"))
        .collect()
}

fn fixture_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/html")
        .join(rel)
}

fn fixture_root() -> SourceRoot {
    SourceRoot::new(vec![SourceEntry::Folder(
        SourceFolder::from_disk(fixture_path("")).expect("fixture folder"),
    )])
}

/// The TS suite's `site()` fixture.
fn site() -> SourceEntry {
    folder(
        "Site",
        vec![
            page(
                "Index.html",
                "<p><a href=\"Pages/About.html\">About</a></p>",
            ),
            folder("Pages", vec![page("About.html", "<h1>About</h1>")]),
        ],
    )
}

// ---------------------------------------------------------------------------
// Ported from import.test.ts.
// ---------------------------------------------------------------------------

#[test]
fn a_chosen_html_folder_keeps_its_source_structure() {
    let (_ctx, vault) = run_import(vec![site()], &import_opts(DuplicateHandling::CreateCopy));
    let mut paths = vault_paths(&vault);
    paths.sort();
    assert_eq!(
        paths,
        vec![
            "Import/Site/Index.md".to_string(),
            "Import/Site/Pages/About.md".to_string(),
        ]
    );
}

#[test]
fn the_document_title_names_the_imported_note() {
    let (_ctx, vault) = run_import(
        vec![page(
            "page-012345.html",
            "<title>A useful title</title><main><p>Body</p></main>",
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert_eq!(vault_paths(&vault), vec!["Import/A useful title.md"]);
}

#[test]
fn links_follow_a_target_renamed_from_its_document_title() {
    let (_ctx, vault) = run_import(
        vec![folder(
            "Site",
            vec![
                page(
                    "Index.html",
                    "<main><a href=\"page-012345.html\">Read it</a></main>",
                ),
                page(
                    "page-012345.html",
                    "<title>A useful title</title><main><p>Body</p></main>",
                ),
            ],
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert_eq!(
        note(&vault, "Import/Site/Index.md"),
        "[[A useful title|Read it]]"
    );
}

#[test]
fn cross_page_heading_links_use_the_target_heading_text() {
    let (_ctx, vault) = run_import(
        vec![folder(
            "Site",
            vec![
                page("A.html", "<main><a href=\"B.html#sec\">to B sec</a></main>"),
                page("B.html", "<main><h2 id=\"sec\">Section Two</h2></main>"),
            ],
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert_eq!(
        note(&vault, "Import/Site/A.md"),
        "[[B#Section Two|to B sec]]"
    );
}

#[test]
fn a_link_in_a_table_cell_has_no_pipe() {
    let (_ctx, vault) = run_import(
        vec![folder(
            "Site",
            vec![
                page(
                    "A.html",
                    "<main><table><tr><th>N</th><th>L</th></tr><tr><td>1</td>\
                     <td><a href=\"B.html#sec\">bee</a> <a href=\"B.html\">B</a></td></tr></table>\
                     <p><a href=\"B.html\">bee</a></p></main>",
                ),
                page("B.html", "<main><h2 id=\"sec\">Section Two</h2></main>"),
            ],
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let text = note(&vault, "Import/Site/A.md");
    let row = text
        .lines()
        .find(|line| line.contains("bee") && line.starts_with('|'))
        .expect("the row");
    assert!(
        row.contains("[bee](<Import/Site/B.md#Section Two>) [[B]]"),
        "{text}"
    );
    assert_eq!(row.matches('|').count(), 3, "{text}");
    // Outside a table the wikilink keeps its alias.
    assert!(text.ends_with("[[B|bee]]"), "{text}");
}

#[test]
fn a_same_page_heading_does_not_resolve_to_a_sibling_page_named_after_its_folder() {
    let (_ctx, vault) = run_import(
        vec![
            page(
                "Site.html",
                "<title>Site Page</title><main><p>Other page</p></main>",
            ),
            folder(
                "Site",
                vec![page(
                    "A.html",
                    "<main><a href=\"#own\">own</a><h2 id=\"own\">Own Heading</h2></main>",
                )],
            ),
        ],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert_eq!(
        note(&vault, "Import/Site/A.md"),
        "[[#Own Heading|own]]\n\n## Own Heading"
    );
}

#[test]
fn an_html_looking_document_title_does_not_leave_two_extensions() {
    let (_ctx, vault) = run_import(
        vec![page(
            "Page.html",
            "<title>index.html</title><main><p>Body</p></main>",
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert_eq!(vault_paths(&vault), vec!["Import/index.md"]);
}

#[test]
fn a_root_relative_link_resolves_within_the_chosen_site_root() {
    let (_ctx, vault) = run_import(
        vec![folder(
            "Site",
            vec![
                page("Index.html", "<p><a href=\"/About.html\">About</a></p>"),
                page("About.html", "<h1>About</h1>"),
            ],
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert_eq!(note(&vault, "Import/Site/Index.md"), "[[About]]");
}

#[test]
fn asset_only_source_folders_are_not_reproduced_as_empty_vault_folders() {
    let source = folder(
        "Site",
        vec![
            page("Index.html", "<p>Home</p>"),
            folder(
                "Index_files",
                vec![
                    page("style.css", "body {}"),
                    folder("images", vec![page("logo.png", "png")]),
                ],
            ),
        ],
    );
    let (_ctx, vault) = run_import(vec![source], &import_opts(DuplicateHandling::CreateCopy));
    assert_eq!(vault_paths(&vault), vec!["Import/Site/Index.md"]);
    assert!(!vault.is_folder("Import/Site/Index_files"));
}

#[test]
fn an_ignored_source_folder_does_not_reserve_a_copy_number() {
    let (_ctx, vault) = run_import(
        vec![
            folder("Site", vec![page("style.css", "body {}")]),
            folder("Site", vec![page("Index.html", "<p>Home</p>")]),
        ],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert_eq!(vault_paths(&vault), vec!["Import/Site/Index.md"]);
}

#[test]
fn a_genuinely_empty_selected_folder_is_preserved() {
    let (_ctx, vault) = run_import(
        vec![folder("Site", vec![folder("Empty", vec![])])],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert!(vault.is_folder("Import/Site/Empty"));
    assert!(vault_paths(&vault).is_empty());
}

#[test]
fn hidden_descendant_folders_are_ignored() {
    let (_ctx, vault) = run_import(
        vec![folder(
            "Site",
            vec![
                page("Index.html", "<p>Home</p>"),
                folder(".git", vec![page("History.html", "<p>History</p>")]),
            ],
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert_eq!(vault_paths(&vault), vec!["Import/Site/Index.md"]);
}

/// Case-sensitive vault note: the reference vault (case-insensitive
/// filesystem) records `a 1.md` for the second page; this in-memory vault
/// distinguishes `A.md` from `a.md`, so both keep their source casing.
#[test]
fn case_distinct_source_pages_resolve_to_their_respective_planned_notes() {
    let (_ctx, vault) = run_import(
        vec![folder(
            "Site",
            vec![
                page(
                    "Index.html",
                    "<p><a href=\"A.html\">upper</a> and <a href=\"a.html\">lower</a></p>",
                ),
                page("A.html", "<p>upper</p>"),
                page("a.html", "<p>lower</p>"),
            ],
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let mut paths = vault_paths(&vault);
    paths.sort();
    assert_eq!(
        paths,
        vec![
            "Import/Site/A.md".to_string(),
            "Import/Site/Index.md".to_string(),
            // `A.md` and `a.md` are one file on a case-insensitive vault
            // (macOS, Windows); the reference expects `a 1.md` here too.
            "Import/Site/a 1.md".to_string(),
        ]
    );
    assert_eq!(
        note(&vault, "Import/Site/Index.md"),
        "[[A|upper]] and [[a 1|lower]]"
    );
}

#[test]
fn re_importing_the_same_folder_reuses_the_notes_it_planned_before_conversion() {
    let opts = import_opts(DuplicateHandling::Skip);
    let (first, vault) = run_import(vec![site()], &opts);
    assert_eq!(first.stats().notes, 2);
    let (second, vault) = {
        let ctx = Arc::new(ImportContext::new());
        let source = SourceRoot::new(vec![site()]);
        HtmlImporter
            .import(&ctx, &source, &opts, &vault)
            .expect("second import");
        (ctx, vault)
    };
    let mut paths = vault_paths(&vault);
    paths.sort();
    assert_eq!(
        paths,
        vec![
            "Import/Site/Index.md".to_string(),
            "Import/Site/Pages/About.md".to_string(),
        ]
    );
    assert_eq!(second.stats().notes, 0);
    assert_eq!(second.stats().skipped, 2);
}

#[test]
fn skip_mode_keeps_same_titled_pages_and_stays_stable_on_reimport() {
    let source = || {
        folder(
            "Site",
            vec![
                page("a.html", "<title>Same</title><p>first</p>"),
                page("b.html", "<title>Same</title><p>second</p>"),
            ],
        )
    };
    let opts = import_opts(DuplicateHandling::Skip);
    let (_ctx, vault) = run_import(vec![source()], &opts);
    assert!(note(&vault, "Import/Site/Same.md").contains("first"));
    assert!(note(&vault, "Import/Site/Same 1.md").contains("second"));

    // The second run finds both notes instead of adding a third.
    let ctx = Arc::new(ImportContext::new());
    HtmlImporter
        .import(&ctx, &SourceRoot::new(vec![source()]), &opts, &vault)
        .expect("second import");
    assert_eq!(vault_paths(&vault).len(), 2);
    assert_eq!(ctx.stats().notes, 0);
}

#[test]
fn update_mode_keeps_links_to_a_same_titled_page() {
    let source = || {
        vec![
            page(
                "a.html",
                "<title>Same</title><p><a href=\"b.html\">next</a></p>",
            ),
            page("b.html", "<title>Same</title><p>second</p>"),
        ]
    };
    let mut opts = import_opts(DuplicateHandling::Update);
    opts.format_options
        .insert("html".into(), serde_json::json!({ "saveSourceId": true }));
    let (_ctx, vault) = run_import(source(), &opts);
    HtmlImporter
        .import(
            &ImportContext::new(),
            &SourceRoot::new(source()),
            &opts,
            &vault,
        )
        .expect("second import");
    // The second page is planned onto the note recording its id, so the
    // link names a file that exists.
    let first = note(&vault, "Import/Same.md");
    assert!(first.contains("[[Same 1|next]]"), "{first}");
}

#[test]
fn same_named_chosen_roots_merge_consistently_across_re_imports() {
    let roots = || {
        vec![
            folder("Site", vec![page("A.html", "<p>A</p>")]),
            folder("Site", vec![page("B.html", "<p>B</p>")]),
        ]
    };
    let opts = import_opts(DuplicateHandling::Skip);
    let (_first, vault) = run_import(roots(), &opts);
    let (ctx, vault) = {
        let ctx = Arc::new(ImportContext::new());
        let source = SourceRoot::new(roots());
        HtmlImporter
            .import(&ctx, &source, &opts, &vault)
            .expect("second import");
        (ctx, vault)
    };
    let mut paths = vault_paths(&vault);
    paths.sort();
    assert_eq!(
        paths,
        vec![
            "Import/Site/A.md".to_string(),
            "Import/Site/B.md".to_string()
        ]
    );
    assert_eq!(ctx.stats().notes, 0, "the re-import reuses the notes");
}

#[test]
fn source_folder_casing_follows_an_existing_vault_folder() {
    let vault = MemoryVaultWriter::new();
    vault.create_folder("Import").unwrap();
    vault.create_folder("Import/Site").unwrap();

    let ctx = ImportContext::new();
    let source = SourceRoot::new(vec![folder(
        "site",
        vec![page("Index.html", "<p>Home</p>")],
    )]);
    HtmlImporter
        .import(
            &ctx,
            &source,
            &import_opts(DuplicateHandling::CreateCopy),
            &vault,
        )
        .expect("import");
    assert_eq!(vault_paths(&vault), vec!["Import/Site/Index.md"]);
}

#[test]
fn planning_and_writing_share_one_progress_range() {
    struct Recorder {
        events: Mutex<Vec<(u64, u64)>>,
    }
    impl ImportHooks for Recorder {
        fn on_progress(&self, current: u64, total: u64) {
            self.events.lock().unwrap().push((current, total));
        }
    }
    let recorder = Arc::new(Recorder {
        events: Mutex::new(Vec::new()),
    });
    let ctx = ImportContext::new();
    ctx.set_hooks(recorder.clone());
    let vault = MemoryVaultWriter::new();
    let source = SourceRoot::new(vec![page("A.html", "<p>A</p>"), page("B.html", "<p>B</p>")]);
    HtmlImporter
        .import(
            &ctx,
            &source,
            &import_opts(DuplicateHandling::CreateCopy),
            &vault,
        )
        .expect("import");
    assert_eq!(
        *recorder.events.lock().unwrap(),
        vec![(0, 4), (1, 4), (2, 4), (3, 4), (4, 4)]
    );
}

/// The TS suite cancels inside the first page's read; the second page is
/// never read and nothing is written.
#[test]
fn cancelling_metadata_planning_stops_before_the_next_document_is_read() {
    struct CancelAfterRead {
        ctx: Weak<ImportContext>,
    }
    impl SourceLoader for CancelAfterRead {
        fn read(&self) -> crate::error::Result<Vec<u8>> {
            if let Some(ctx) = self.ctx.upgrade() {
                ctx.cancel();
            }
            Ok(b"<title>A</title><p>A</p>".to_vec())
        }
    }
    struct CountingLoader {
        reads: AtomicUsize,
    }
    impl SourceLoader for CountingLoader {
        fn read(&self) -> crate::error::Result<Vec<u8>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            Ok(b"<title>B</title><p>B</p>".to_vec())
        }
    }

    let ctx = Arc::new(ImportContext::new());
    let counting = Arc::new(CountingLoader {
        reads: AtomicUsize::new(0),
    });
    let vault = MemoryVaultWriter::new();
    let source = SourceRoot::new(vec![
        SourceEntry::File(SourceFile::new(
            "A.html",
            Arc::new(CancelAfterRead {
                ctx: Arc::downgrade(&ctx),
            }),
        )),
        SourceEntry::File(SourceFile::new("B.html", counting.clone())),
    ]);
    HtmlImporter
        .import(
            &ctx,
            &source,
            &import_opts(DuplicateHandling::CreateCopy),
            &vault,
        )
        .expect("import");

    assert_eq!(counting.reads.load(Ordering::SeqCst), 0);
    assert_eq!(ctx.stats().progress_current, 1);
    assert_eq!(ctx.stats().progress_total, 4);
    assert!(vault_paths(&vault).is_empty());
}

/// The reference's attachment-embed final pass: a local media source ends
/// up as a wikilink embed, not a path link.
#[test]
fn the_final_link_pass_rewrites_imported_attachment_embeds() {
    let (_ctx, vault) = run_import(
        vec![
            page("Page.html", "<p><img src=\"image.png\"></p>"),
            page("image.png", "png bytes"),
        ],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let markdown = note(&vault, "Import/Page.md");
    assert!(markdown.starts_with("![["), "got: {markdown}");
    assert!(!markdown.contains("Import/Attachments/image.png"));
}

// ---------------------------------------------------------------------------
// Ported from zip.test.ts.
// ---------------------------------------------------------------------------

#[test]
fn a_zip_is_imported_as_the_html_tree_it_holds() {
    let bytes = crate::zipio::write_zip(&[
        (
            "Site/Index.html".to_string(),
            b"<main><a href=\"Pages/About.html\">About</a></main>".to_vec(),
        ),
        (
            "Site/Pages/About.html".to_string(),
            b"<main><p>About this site.</p></main>".to_vec(),
        ),
        ("Site/style.css".to_string(), b"body {}".to_vec()),
    ])
    .expect("zip fixture");
    let (_ctx, vault) = run_import(
        vec![SourceEntry::File(SourceFile::from_bytes(
            "Export.zip",
            bytes,
        ))],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let mut paths = vault_paths(&vault);
    paths.sort();
    assert_eq!(
        paths,
        vec![
            "Import/Site/Index.md".to_string(),
            "Import/Site/Pages/About.md".to_string(),
        ]
    );
    assert_eq!(note(&vault, "Import/Site/Index.md"), "[[About]]");
}

#[test]
fn attachments_beside_zipped_pages_are_imported_from_the_archive() {
    let bytes = crate::zipio::write_zip(&[
        (
            "Site/Index.html".to_string(),
            b"<main><p>Home</p><img src=\"cover.png\"></main>".to_vec(),
        ),
        ("Site/cover.png".to_string(), b"image bytes".to_vec()),
    ])
    .expect("zip fixture");
    let (_ctx, vault) = run_import(
        vec![SourceEntry::File(SourceFile::from_bytes(
            "Export.zip",
            bytes,
        ))],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert!(
        vault
            .snapshot()
            .iter()
            .any(|(path, _)| path.ends_with("cover.png")),
        "the archive attachment was written"
    );
    let markdown = note(&vault, "Import/Site/Index.md");
    assert!(markdown.contains("![[cover.png]]"), "got: {markdown}");
}

// ---------------------------------------------------------------------------
// Extension fallbacks, size limits, and the extraction toggle (importer
// level).
// ---------------------------------------------------------------------------

#[test]
fn extensionless_media_falls_back_by_element_kind() {
    let (_ctx, vault) = run_import(
        vec![
            page(
                "Page.html",
                "<main><audio src=\"media/audio\"></audio><img src=\"media/image\"></main>",
            ),
            page("media/audio", "audio bytes"),
            page("media/image", "image bytes"),
        ],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert!(vault.exists("Import/Attachments/audio.mp3"));
    assert!(vault.exists("Import/Attachments/image.png"));
    let markdown = note(&vault, "Import/Page.md");
    assert!(markdown.contains("![[audio.mp3]]"), "got: {markdown}");
    assert!(markdown.contains("![[image.png]]"), "got: {markdown}");
}

#[test]
fn a_source_missing_from_the_tree_is_skipped_and_kept() {
    let (ctx, vault) = run_import(
        vec![page(
            "Page.html",
            "<main><img src=\"missing.png\"><p>text</p></main>",
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert!(vault_paths(&vault).len() == 1);
    let markdown = note(&vault, "Import/Page.md");
    assert!(markdown.contains("![](missing.png)"), "got: {markdown}");
    assert_eq!(ctx.stats().skipped, 1);
    assert_eq!(ctx.log()[0].name, "missing.png");
}

#[test]
fn root_anchored_images_resolve_from_the_site_root() {
    let (ctx, vault) = run_import(
        vec![folder(
            "Site",
            vec![
                folder(
                    "pages",
                    vec![page(
                        "a.html",
                        "<main><img src=\"/img/r.png\"><img src=\"/img/gone.png\"></main>",
                    )],
                ),
                folder("img", vec![page("r.png", "png")]),
            ],
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert!(vault.exists("Import/Attachments/r.png"));
    assert_eq!(
        note(&vault, "Import/Site/pages/a.md"),
        "![[r.png]]![](/img/gone.png)"
    );
    // The missing one is in the log.
    assert_eq!(ctx.stats().skipped, 1);
    assert!(ctx.log().iter().any(|entry| entry.name == "/img/gone.png"));
}

#[test]
fn an_image_named_like_its_page_does_not_embed_the_page() {
    let (_ctx, vault) = run_import(
        vec![folder(
            "Site",
            vec![
                page("t.html", "<p><img src=\"t.png\"></p>"),
                page("t.png", "png"),
            ],
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert_eq!(note(&vault, "Import/Site/t.md"), "![[t.png]]");
}

#[test]
fn linked_images_keep_both_the_image_and_the_link() {
    let (_ctx, vault) = run_import(
        vec![folder(
            "Site",
            vec![
                page(
                    "a.html",
                    "<p><a href=\"b.html\"><img src=\"t.png\" alt=\"thumb\"></a></p>\
                     <a href=\"https://x.com\"><div><img src=\"t.png\"></div></a>",
                ),
                page("b.html", "<p>b</p>"),
                page("t.png", "png"),
            ],
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert_eq!(
        note(&vault, "Import/Site/a.md"),
        "[![[t.png]]](<Import/Site/b.md>)\n\n[![[t.png]]](https://x.com)"
    );
}

#[test]
fn media_named_in_source_elements_is_imported() {
    let (ctx, vault) = run_import(
        vec![folder(
            "Site",
            vec![
                page(
                    "a.html",
                    "<main><p>x</p><video controls><source src=\"v.webm\">\
                     <source src=\"v.mp4\">no video</video>\
                     <audio><source src=\"gone.mp3\"></audio></main>",
                ),
                page("v.webm", "webm"),
                page("v.mp4", "mp4"),
            ],
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    // One embed per player: its first source that is there.
    assert_eq!(note(&vault, "Import/Site/a.md"), "x\n\n![[v.webm]]");
    assert_eq!(ctx.stats().attachments, 1);
    assert!(ctx.log().iter().any(|entry| entry.name == "gone.mp3"));
}

#[test]
fn a_page_of_several_articles_keeps_them_all() {
    let import = |html: &str| {
        let (_ctx, vault) = run_import(
            vec![page("p.html", html)],
            &import_opts(DuplicateHandling::CreateCopy),
        );
        let paths = vault_paths(&vault);
        note(&vault, &paths[0])
    };
    let archive = import(
        "<title>Blog</title><article><h1>One</h1><p>first</p></article>\
         <article><h1>Two</h1><p>second</p></article>",
    );
    assert_eq!(archive, "## One\n\nfirst\n\n## Two\n\nsecond");
    // An article inside the page's article is a comment, not a sibling.
    let post = import(
        "<title>Post</title><div>chrome</div>\
         <article><p>body</p><article><p>comment</p></article></article>",
    );
    assert_eq!(post, "body\n\ncomment");
}

#[test]
fn script_and_style_source_never_reaches_the_note() {
    let noise = "<style>p{color:red}</style><p>Hi</p><script>var a=1;</script>\
                 <noscript><img src=x.png></noscript>";
    let mut whole_page = import_opts(DuplicateHandling::CreateCopy);
    whole_page.format_options = serde_json::json!({"html": {"extractMainContent": false}})
        .as_object()
        .cloned()
        .unwrap_or_default();
    for (html, opts) in [
        (noise.to_string(), whole_page),
        // Extraction drops the form, finds nothing left, and falls back to
        // the page as it was.
        (
            format!("<body><form>{noise}</form></body>"),
            import_opts(DuplicateHandling::CreateCopy),
        ),
    ] {
        let (_ctx, vault) = run_import(vec![page("p.html", &html)], &opts);
        assert_eq!(note(&vault, "Import/p.md"), "Hi", "{html}");
    }
}

#[test]
fn the_attachment_size_limit_skips_large_media() {
    let opts = ImportOptions {
        output_folder: "Import".into(),
        format_options: serde_json::json!({"html": {"attachmentSizeLimit": 0.000001}})
            .as_object()
            .cloned()
            .unwrap_or_default(),
        ..Default::default()
    };
    let (ctx, vault) = run_import(
        vec![
            page("Page.html", "<main><img src=\"image.png\"></main>"),
            page("image.png", "not actually small"),
        ],
        &opts,
    );
    assert!(!vault.exists("Import/Attachments/image.png"));
    assert_eq!(ctx.stats().skipped, 1);
    assert!(note(&vault, "Import/Page.md").contains("![](image.png)"));
}

#[test]
fn main_content_extraction_can_be_disabled() {
    let html = "<html><head><title>Article</title></head><body>\
		<nav><img src=\"https://example.com/logo.png\">Navigation noise</nav>\
		<main><article><h1>Article</h1>\
		<p>This is the primary article body.</p>\
		</article></main>\
		<footer>Footer noise</footer></body></html>";

    let mut opts = import_opts(DuplicateHandling::CreateCopy);
    opts.format_options = serde_json::json!({"html": {"extractMainContent": false}})
        .as_object()
        .cloned()
        .unwrap_or_default();
    let (_, vault) = run_import(vec![page("Article.html", html)], &opts);
    let complete = note(&vault, "Import/Article.md");
    assert!(complete.contains("Navigation noise"));
    assert!(complete.contains("Footer noise"));
    assert!(
        complete.contains("# Article"),
        "headings untouched: {complete}"
    );

    let opts = import_opts(DuplicateHandling::CreateCopy);
    let (_, vault) = run_import(vec![page("Article.html", html)], &opts);
    let extracted = note(&vault, "Import/Article.md");
    assert!(!extracted.contains("Navigation noise"));
    assert!(!extracted.contains("Footer noise"));
    // The page title duplicates the h1, so the heading is dropped rather
    // than demoted (the note title is the only H1).
    assert!(!extracted.contains("# Article"), "got: {extracted}");
    assert!(extracted.contains("This is the primary article body."));
    // The remote logo lived inside the dropped nav; it is gone entirely.
    assert!(!extracted.contains("logo.png"));
}

#[test]
fn a_page_read_failure_is_reported_and_not_fatal() {
    struct BrokenLoader;
    impl SourceLoader for BrokenLoader {
        fn read(&self) -> crate::error::Result<Vec<u8>> {
            Err(std::io::Error::other("disk on fire").into())
        }
    }
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    let source = SourceRoot::new(vec![
        SourceEntry::File(SourceFile::new("Bad.html", Arc::new(BrokenLoader))),
        page("Good.html", "<title>Fine</title><p>ok</p>"),
    ]);
    HtmlImporter
        .import(
            &ctx,
            &source,
            &import_opts(DuplicateHandling::CreateCopy),
            &vault,
        )
        .expect("non-fatal");
    assert_eq!(ctx.stats().failed, 1);
    assert_eq!(vault_paths(&vault), vec!["Import/Fine.md"]);
}

#[test]
fn corrupt_zip_is_reported_not_fatal() {
    let (ctx, _vault) = run_import(
        vec![SourceEntry::File(SourceFile::from_bytes(
            "Broken.zip",
            b"not a zip".to_vec(),
        ))],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert_eq!(ctx.stats().failed, 1);
}

// ---------------------------------------------------------------------------
// The recorded fixtures, compared structurally (the reference recordings
// come from a Defuddle pipeline; see the module comment for the deltas).
// ---------------------------------------------------------------------------

#[test]
fn there_are_fixtures_to_convert() {
    assert!(fixture_path("links.html").is_file());
    assert!(fixture_path("attachments/image.png").is_file());
}

#[test]
fn converts_dup_example_fixture() {
    let (_ctx, vault) = run_import(
        fixture_entries(),
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let markdown = note(&vault, "Import/html/dup-example.md");
    assert!(markdown.contains("The goal of this file"));
    // Two same-named source images from different folders land as two
    // files; the second reference reuses the first's target.
    assert_eq!(markdown.matches("![[image.jpg]]").count(), 2);
    assert_eq!(markdown.matches("![[image 1.jpg]]").count(), 1);
    // The duplicate-title h1 is dropped during extraction.
    assert!(!markdown.contains("## dup-example"));
}

#[test]
fn converts_embeds_fixture() {
    let (ctx, vault) = run_import(
        fixture_entries(),
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let markdown = note(&vault, "Import/html/embeds.md");
    // Local media became wikilink embeds. The extension-less sources have
    // the bytes of their named twins and share the twins' file.
    for (embed, count) in [
        ("![[audio.mp3]]", 2),
        ("![[audio.badext]]", 1),
        ("![[image.png]]", 2),
        ("![[image.badext]]", 1),
        ("![[video.mp4]]", 2),
        ("![[video.badext]]", 1),
    ] {
        assert_eq!(markdown.matches(embed).count(), count, "{embed}");
    }
    assert_eq!(markdown.matches("![[icon.png]]").count(), 2);
    // Remote media stays as converted (no network in this core).
    assert!(
        markdown.contains("![](https://upload.wikimedia.org/wikipedia/commons/7/70/Example.png)")
    );
    assert!(markdown.contains("[download](https://upload.wikimedia.org"));
    // Local attachments written: mp3, badext audio, png, badext image,
    // icon, mp4, badext video (the extension-less sources dedupe onto
    // their byte-identical named twins), plus dup-example's two jpgs.
    assert_eq!(ctx.stats().attachments, 9);
    // Remote media skipped: embeds' three plus extracted-article's image.
    assert_eq!(ctx.stats().skipped, 4);
}

#[test]
fn converts_extracted_article_fixture() {
    let (_ctx, vault) = run_import(
        fixture_entries(),
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let markdown = note(&vault, "Import/html/Defuddle extraction.md");
    assert!(markdown.contains("## A useful article"));
    assert!(markdown.contains("primary article body"));
    assert!(markdown.contains("![Article illustration](https://example.com/article.jpg)"));
    assert!(markdown.contains("The illustration belongs to the article."));
    assert!(!markdown.contains("Navigation noise"));
    assert!(!markdown.contains("Sidebar promotion"));
    assert!(!markdown.contains("Footer noise"));
    assert!(!markdown.contains("logo.png"));
}

#[test]
fn converts_links_fixture() {
    let (_ctx, vault) = run_import(
        fixture_entries(),
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let markdown = note(&vault, "Import/html/links.md");
    // Every spelling of the sibling page resolves to its planned note.
    assert!(markdown.contains("[[embeds|embeds.html]]"));
    assert!(markdown.contains("[[embeds|./embeds.html]]"));
    assert!(markdown.contains("[[embeds|../html/embeds.html]]"));
    assert!(markdown.contains("[[embeds|../html/embeds.html#]]"));
    assert!(markdown.contains("[[embeds|../html/embeds.html?]]"));
    // Percent-encoded and plain spellings of the `#`-named page.
    assert!(markdown.contains("[[special filename|special%20filename%23.html]]"));
    assert!(markdown.contains("[[special filename|special filename%23.html]]"));
    assert!(markdown.contains("[[special filename|%73%70%65%63%69%61%6C"));
    // Unresolvable and external links stay markdown.
    assert!(markdown.contains("[404.html](404.html)"));
    assert!(markdown.contains("<https://example.com>"));
    assert!(markdown.contains("<http://example.com>"));
    assert!(markdown.contains("[//example.com](//example.com)"));
    assert!(markdown.contains("<https://example.com#example>"));
    assert!(markdown.contains("<https://example.com?example>"));
}

#[test]
fn converts_tables_fixture() {
    let (_ctx, vault) = run_import(
        fixture_entries(),
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let markdown = note(&vault, "Import/html/Tables.md");
    assert!(markdown.contains("## Reading list"));
    assert!(markdown.contains("| The Dispossessed | Le Guin | 1974 |"));
    assert!(markdown.contains("| _Piranesi_ | Clarke | 2020 |"));
    assert!(markdown.contains("| A \\| in a title | Someone |  |"));
    assert!(markdown.contains("| Kyoto | 3 nights |"));
    assert!(markdown.contains("| Nara | Deer park.<br><br>Go early. |"));
    assert!(markdown.contains("| Kobe | - Harbour<br>- Beef |"));
    // A layout table's cells become the paragraphs they wrap.
    assert!(markdown.contains("Exported pages often wrap a paragraph"));
    assert!(markdown.contains("After the tables."));
}

#[test]
fn converts_special_filename_fixture() {
    let (_ctx, vault) = run_import(
        fixture_entries(),
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert!(vault.exists("Import/html/special filename.md"));
    assert_eq!(
        note(&vault, "Import/html/special filename.md"),
        "[[links|links.html]]"
    );
}

fn fixture_entries() -> Vec<SourceEntry> {
    fixture_root().entries
}

// ---------------------------------------------------------------------------
// Title extraction (the reference's htmlNoteTitle precedence).
// ---------------------------------------------------------------------------

#[test]
fn title_precedence_tag_then_heading_then_filename() {
    use super::convert::{html_note_title, inspect_document};

    let meta = inspect_document(
        "<html><head><title>  From tag </title></head><body><h1>From heading</h1></body></html>",
    );
    assert_eq!(meta.title_tag, "From tag");
    assert_eq!(meta.first_heading, "From heading");
    assert_eq!(
        html_note_title(&meta.title_tag, &meta.first_heading, "file.html"),
        "From tag"
    );

    // Only an h1 promotes to the title; an h2-only page falls back to its
    // file name (matching the reference recordings).
    let meta = inspect_document("<body><h1>Top heading</h1><h2>Sub</h2></body>");
    assert_eq!(meta.first_heading, "Top heading");
    assert_eq!(
        html_note_title("", &meta.first_heading, "file.html"),
        "Top heading"
    );

    let meta = inspect_document("<body><h2>Only an h2</h2><p>x</p></body>");
    assert_eq!(meta.first_heading, "");
    assert_eq!(
        html_note_title("", &meta.first_heading, "file.html"),
        "file"
    );

    let _meta = inspect_document("<p>no headings</p>");
    assert_eq!(html_note_title("", "", "my page.html"), "my page");

    // A title that is only the extension falls back to the file name.
    assert_eq!(html_note_title(".html", "", "fallback"), "fallback");
}

#[test]
fn heading_anchors_are_indexed_by_id() {
    use super::convert::inspect_document;
    let meta = inspect_document(
        "<body><h2 id=\"lexical-analysis\">1.1 - Lexical Analysis</h2>\
		 <h3 id=\"appendix\">Appendix</h3></body>",
    );
    assert_eq!(
        meta.headings.get("lexical-analysis").map(String::as_str),
        Some("1.1 - Lexical Analysis")
    );
    assert_eq!(
        meta.headings.get("appendix").map(String::as_str),
        Some("Appendix")
    );
}

// ---------------------------------------------------------------------------
// Conversion-level ports from html/convert.test.ts.
// ---------------------------------------------------------------------------

#[test]
fn resolves_an_attachment_referred_to_twice_only_once() {
    use super::convert::{convert_document, ConvertOptions};

    let mut calls = 0;
    {
        let mut resolve = |_src: &str, _tag: &str| -> Option<String> {
            calls += 1;
            Some("Attachments/a.png".to_string())
        };
        let options = ConvertOptions {
            extract_main: true,
            note_title: "",
            title_from_tag: false,
            resolve_attachment: &mut resolve,
        };
        let converted = convert_document("<p><img src=\"a.png\"><img src=\"a.png\"></p>", options);
        assert!(converted.markdown.matches("Attachments/a.png").count() >= 2);
    }
    assert_eq!(calls, 1);
}

#[test]
fn leaves_a_declined_inline_data_image_alone() {
    use super::convert::{convert_document, ConvertOptions};

    let mut resolve = |_src: &str, _tag: &str| -> Option<String> { None };
    let options = ConvertOptions {
        extract_main: true,
        note_title: "",
        title_from_tag: false,
        resolve_attachment: &mut resolve,
    };
    let converted = convert_document(
        "<p><img src=\"data:image/png;base64,iVBORw0KGgo=\"></p>",
        options,
    );
    assert!(converted
        .markdown
        .contains("data:image/png;base64,iVBORw0KGgo="));
    // Nor is it reported: nothing was lost.
    assert!(converted.skipped.is_empty());
}

#[test]
fn reports_a_source_it_could_not_resolve_rather_than_throwing() {
    use super::convert::{convert_document, ConvertOptions};

    let mut resolve = |_src: &str, _tag: &str| -> Option<String> { None };
    let options = ConvertOptions {
        extract_main: true,
        note_title: "",
        title_from_tag: false,
        resolve_attachment: &mut resolve,
    };
    let converted = convert_document("<p><img src=\"a.png\"></p>", options);
    assert_eq!(converted.skipped, vec!["a.png".to_string()]);
}

#[test]
fn carries_audio_and_video_through_as_embeds() {
    use super::convert::{convert_document, ConvertOptions};

    let mut resolve = |src: &str, _tag: &str| -> Option<String> {
        let name = src.rsplit('/').next().unwrap_or(src);
        Some(format!("Attachments/{name}"))
    };
    let options = ConvertOptions {
        extract_main: true,
        note_title: "",
        title_from_tag: false,
        resolve_attachment: &mut resolve,
    };
    let converted = convert_document(
        "<p><audio src=\"a.mp3\"></audio><video src=\"b.mp4\"></video></p>",
        options,
    );
    assert!(
        converted.markdown.contains("![](Attachments/a.mp3)"),
        "got: {}",
        converted.markdown
    );
    assert!(
        converted.markdown.contains("![](Attachments/b.mp4)"),
        "got: {}",
        converted.markdown
    );
}

#[test]
fn same_page_heading_anchor_uses_the_heading_text() {
    let (_ctx, vault) = run_import(
        vec![page(
            "book.html",
            "<main><a href=\"#lexical-analysis\">Lexical analysis</a>\
			 <h2 id=\"lexical-analysis\">1.1 - Lexical Analysis</h2></main>",
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let markdown = note(&vault, "Import/book.md");
    assert!(
        markdown.contains("[[#1.1 - Lexical Analysis|Lexical analysis]]"),
        "got: {markdown}"
    );
}

#[test]
fn standardizes_bootstrap_alerts_without_dropping_their_content() {
    let (_ctx, vault) = run_import(
        vec![page(
            "alerts.html",
            "<html><head><title>Bootstrap alerts</title></head><body><article>\
			 <p>Content before the alerts.</p>\
			 <div class=\"alert alert-info\"><p class=\"alert-heading\">Important</p>\
			 <p>This is an informational alert.</p></div>\
			 <div class=\"alert alert-warning\"><p>This is a warning.</p></div>\
			 <p>Content after the alerts.</p></article></body></html>",
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let markdown = note(&vault, "Import/Bootstrap alerts.md");
    assert!(markdown.contains("This is an informational alert"));
    assert!(markdown.contains("This is a warning."));
}

#[test]
fn extracts_react_streaming_content_whose_generated_ids_need_css_escaping() {
    let (_ctx, vault) = run_import(
        vec![page(
            "airports.html",
            "<html><head><title>How Many Airports Are There?</title></head><body>\
			 <header><nav>Home Guides About Contact</nav></header>\
			 <template id=\"B:0\"></template>\
			 <div hidden id=\"S:a\"><h1>How Many Airports Are There?</h1>\
			 <p>Counting airports sounds simple, but the number depends on what counts as an airport.</p>\
			 <p>Strict definitions include only certified facilities with scheduled passenger service.</p>\
			 <p>Two sources can therefore be correct while reporting very different totals.</p></div>\
			 <template id=\"P:8\"></template>\
			 <footer>Copyright Example Travel. Privacy Policy and Terms of Service.</footer>\
			 </body></html>",
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let markdown = note(&vault, "Import/How Many Airports Are There.md");
    assert!(markdown.contains("Counting airports sounds simple"));
    assert!(markdown.contains("reporting very different totals"));
    assert!(!markdown.contains("Home Guides About Contact"));
    assert!(!markdown.contains("Privacy Policy"));
}

#[test]
fn format_specific_pages_keep_their_body_content() {
    let (_ctx, vault) = run_import(
        vec![page(
            "pull-42.html",
            "<html><head>\
			 <title>Improve the importer by test-owner · Pull Request #42</title>\
			 <meta name=\"expected-hostname\" content=\"github.com\">\
			 <meta property=\"og:url\" content=\"https://github.com/test-owner/test-repo/pull/42\">\
			 </head><body>\
			 <div class=\"pull-discussion-timeline\">\
			 <div id=\"pullrequest-42\" class=\"timeline-comment\">\
			 <a class=\"author\">original-author</a>\
			 <div class=\"comment-body markdown-body\"><p>The pull request description survives extraction.</p></div>\
			 </div>\
			 <div class=\"review-comment\">\
			 <a class=\"author\">reviewer</a>\
			 <div class=\"comment-body markdown-body\"><p>The review comment must survive too.</p></div>\
			 </div></div></body></html>",
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    // Note titles carry the page's own characters; find the note by scan.
    let paths = vault_paths(&vault);
    assert_eq!(paths.len(), 1, "{paths:?}");
    let markdown = note(&vault, &paths[0]);
    assert!(markdown.contains("The pull request description survives extraction"));
    assert!(markdown.contains("The review comment must survive too"));
}

// ---------------------------------------------------------------------------
// Log hygiene: skipped/failed entries carry the source they name.
// ---------------------------------------------------------------------------

#[test]
fn skipped_remote_media_names_its_source() {
    let (ctx, _vault) = run_import(
        vec![page(
            "Page.html",
            "<main><img src=\"https://example.com/pic.png\"></main>",
        )],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let entries = ctx.log();
    assert!(entries.iter().any(|entry: &ImportLogEntry| matches!(
        entry.outcome,
        crate::error::LogOutcome::Skipped
    ) && entry.name.contains("example.com")));
}

#[test]
fn extraction_that_leaves_nothing_falls_back_to_the_whole_page() {
    // ASP.NET-style pages wrap the whole body in `<form>`, and some pages
    // put everything in `<header>`/`<aside>`: stripping those noise tags
    // left an empty note. The reference converts the original page when
    // the extracted result is unusable (`convert.ts` `usable`).
    use super::convert::{convert_document, ConvertOptions};

    for page in [
        "<body><form><p>Real content</p></form></body>",
        "<body><header><p>Real content</p></header><aside>side</aside></body>",
    ] {
        let mut resolve = |_src: &str, _tag: &str| -> Option<String> { None };
        let options = ConvertOptions {
            extract_main: true,
            note_title: "",
            title_from_tag: false,
            resolve_attachment: &mut resolve,
        };
        let converted = convert_document(page, options);
        assert!(
            converted.markdown.contains("Real content"),
            "{page}: {:?}",
            converted.markdown
        );
    }
}

#[test]
fn extraction_that_keeps_only_media_is_used_as_is() {
    // An image-only result is usable (the reference counts img, audio,
    // video, iframe, table, pre, hr): no fallback, the noise stays out.
    use super::convert::{convert_document, ConvertOptions};

    let mut resolve = |_src: &str, _tag: &str| -> Option<String> { None };
    let options = ConvertOptions {
        extract_main: true,
        note_title: "",
        title_from_tag: false,
        resolve_attachment: &mut resolve,
    };
    let converted = convert_document(
        "<body><nav>Menu</nav><p><img src=\"a.png\"></p></body>",
        options,
    );
    assert!(
        converted.markdown.contains("a.png"),
        "{}",
        converted.markdown
    );
    assert!(
        !converted.markdown.contains("Menu"),
        "{}",
        converted.markdown
    );
}

// ---------------------------------------------------------------------------
// Inline (`data:`) images and the converter's input limit.
// ---------------------------------------------------------------------------

fn log_reasons(ctx: &ImportContext) -> Vec<String> {
    ctx.log().into_iter().filter_map(|e| e.reason).collect()
}

#[test]
fn a_page_of_large_inline_images_keeps_its_formatting_and_images() {
    // The base64 pushed the page past the converter's 16 MiB input limit, so
    // the note silently lost its formatting and every image.
    let payload = "QUJD".repeat(17 * 1024 * 1024 / 4);
    let html = format!(
        "<h2>Intro</h2><p>Some <strong>bold</strong> text</p>\
         <p><img src=\"data:image/png;base64,{payload}\"></p>\
         <p><img src=\"data:image/png;base64,REVG\"></p>"
    );
    let (ctx, vault) = run_import(
        vec![page("Big.html", &html)],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    let text = note(&vault, "Import/Big.md");
    assert!(text.len() < 1_000, "{} bytes", text.len());
    assert!(text.contains("**bold**"), "{text}");
    assert!(text.contains("![[embedded.png]]"), "{text}");
    assert!(text.contains("![[embedded 1.png]]"), "{text}");
    let first = vault.read_file("Import/Attachments/embedded.png").unwrap();
    assert_eq!(first.len(), payload.len() / 4 * 3);
    let second = vault.read_file("Import/Attachments/embedded 1.png");
    assert_eq!(second.unwrap(), b"DEF");
    assert_eq!(log_reasons(&ctx), Vec::<String>::new());
}

#[test]
fn a_page_still_over_the_limit_is_reported() {
    let html = format!("<p><b>x</b> {}</p>", "word ".repeat(17 * 1024 * 1024 / 5));
    let (ctx, vault) = run_import(
        vec![page("Huge.html", &html)],
        &import_opts(DuplicateHandling::CreateCopy),
    );
    assert!(vault.exists("Import/Huge.md"));
    let reasons = log_reasons(&ctx);
    assert!(
        reasons.iter().any(|r| r.contains("plain text")),
        "{reasons:?}"
    );
}
