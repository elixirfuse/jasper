//! One test per reported data loss or wrong output, each through a whole
//! import so the note in the vault is what is checked.

use super::*;

const SOURCE: &str = "33333333-3333-3333-3333-333333333333";

fn empty_list() -> HttpResponse {
    ok_json(list_page(vec![], false, None))
}

fn bold(content: &str) -> Json {
    let mut item = rich(content);
    item["annotations"]["bold"] = json!(true);
    item
}

fn paragraph(id: &str, content: &str) -> Json {
    block(id, "paragraph", json!({ "rich_text": [rich(content)] }))
}

fn numbered(id: &str, content: &str) -> Json {
    block(
        id,
        "numbered_list_item",
        json!({ "rich_text": [rich(content)] }),
    )
}

/// The children of each named block; any other request finds nothing.
type Tree = Vec<(&'static str, Vec<Json>)>;

fn import(router: &Router, options: &ImportOptions) -> (MemoryVaultWriter, ImportContext) {
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    run_import(&ctx, router, options, &vault).unwrap();
    (vault, ctx)
}

fn paths(vault: &MemoryVaultWriter) -> Vec<String> {
    vault.snapshot().into_iter().map(|(path, _)| path).collect()
}

fn read(vault: &MemoryVaultWriter, path: &str) -> String {
    let bytes = vault.read_file(path).unwrap_or_else(|_| {
        panic!("{path} is missing from {:?}", paths(vault));
    });
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A workspace with one page `p1` ("Main") and the given block tree.
fn page_router(tree: Tree) -> Router {
    Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            let results = vec![workspace_page("p1", "Main")];
            return Some(ok_json(list_page(results, false, None)));
        }
        if path == "pages/p1" {
            return Some(ok_json(workspace_page("p1", "Main")));
        }
        let (_, children) = tree
            .iter()
            .find(|(id, _)| path == format!("blocks/{id}/children"))?;
        Some(ok_json(list_page(children.clone(), false, None)))
    })
}

/// The body of "Main" for a block tree.
fn main_body(tree: Tree) -> (String, ImportContext) {
    let (vault, ctx) = import(&page_router(tree), &notion_options("t"));
    let note = read(&vault, "Notion/Main.md");
    let body = note.split_once("\n---\n").expect("frontmatter").1;
    (body.to_string(), ctx)
}

fn failures(ctx: &ImportContext) -> Vec<String> {
    ctx.log()
        .into_iter()
        .filter(|entry| entry.outcome == crate::error::LogOutcome::Failed)
        .map(|entry| format!("{}: {}", entry.name, entry.reason.unwrap_or_default()))
        .collect()
}

/// A "Movies" database with these rows and extra schema properties; row
/// bodies are empty except for `unreadable`, which is not found.
fn database_router(
    schema: Json,
    rows: Vec<Json>,
    unreadable: &'static str,
    more: impl Fn(&str, &HttpRequest) -> Option<HttpResponse> + Send + Sync + 'static,
) -> Router {
    let mut properties = json!({
        "Title": { "id": "title", "name": "Title", "type": "title", "title": {} }
    });
    for (key, value) in schema.as_object().unwrap() {
        properties[key] = value.clone();
    }
    Router::new(move |req| {
        let path = path_of(req);
        if let Some(response) = more(path, req) {
            return Some(response);
        }
        if path == "search" {
            return Some(ok_json(list_page(vec![movies_search_item()], false, None)));
        }
        if path == format!("data_sources/{DS_ID}/query") {
            return Some(ok_json(list_page(rows.clone(), false, None)));
        }
        if path == format!("data_sources/{DS_ID}") {
            return Some(ok_json(json!({
                "object": "data_source",
                "id": DS_ID,
                "name": "Movies",
                "parent": { "type": "database_id", "database_id": DB_ID },
                "properties": properties.clone()
            })));
        }
        (path.ends_with("/children") && path != format!("blocks/{unreadable}/children"))
            .then(empty_list)
    })
}

#[test]
fn an_unreadable_row_does_not_end_its_database() {
    let rows = vec![
        movie_row("row-1", "Broken", 1),
        movie_row("row-2", "Second", 2),
        movie_row("row-3", "Third", 3),
    ];
    let router = database_router(json!({}), rows, "row-1", |_, _| None);
    let (vault, ctx) = import(&router, &notion_options("t"));

    assert!(vault.exists("Notion/Movies/Second.md"));
    assert!(vault.exists("Notion/Movies/Third.md"));
    assert_eq!(ctx.stats().notes, 2);
    let failed = failures(&ctx);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(failed[0].starts_with("Broken: "), "{failed:?}");
}

#[test]
fn a_formula_without_an_equivalent_keeps_its_stored_value() {
    let schema = json!({ "Left": { "id": "f1", "name": "Left", "type": "formula",
        "formula": { "expression": "prop(\"Done\") ? \"yes\" : \"no\"" } } });
    let mut row = movie_row("row-1", "Row", 1);
    row["properties"]["Left"] = json!({ "id": "f1", "type": "formula",
        "formula": { "type": "string", "string": "yes" } });
    let router = database_router(schema, vec![row], "", |_, _| None);
    let (vault, _) = import(&router, &notion_options("t"));

    let view = read(&vault, "Notion/Movies/Movies.base");
    assert!(!view.contains("formulas:"), "{view}");
    assert!(view.contains("- Left"), "{view}");
    assert!(read(&vault, "Notion/Movies/Row.md").contains("Left: \"yes\""));
}

fn mention(id: &str, title: &str, href: Json) -> Json {
    json!({
        "type": "mention",
        "mention": { "type": "page", "page": { "id": id } },
        "plain_text": title,
        "href": href
    })
}

#[test]
fn mentions_of_pages_that_are_not_imported_keep_their_title() {
    let (body, _) = main_body(vec![
        (
            "p1",
            vec![
                block(
                    "b1",
                    "paragraph",
                    json!({ "rich_text": [
                    rich("See "),
                    mention("0777-aa", "Secret plan", json!("https://www.notion.so/0777aa")),
                    rich(" and "),
                    mention("0888-bb", "Other", Json::Null),
                ] }),
                ),
                block("b2", "table", json!({ "table_width": 2 })),
            ],
        ),
        (
            "b2",
            vec![block(
                "r1",
                "table_row",
                json!({ "cells": [
            [mention("0999-cc", "x | y", Json::Null)], [rich("z")]
        ] }),
            )],
        ),
    ]);
    assert!(
        body.contains("See [Secret plan](https://www.notion.so/0777aa) and Other"),
        "{body}"
    );
    assert!(body.contains("| x \\| y | z |"), "{body}");
    assert!(!body.contains("NOTION_PAGE"), "{body}");
}

fn relation_schema(name: &str) -> Json {
    let mut schema = json!({});
    schema[name] = json!({ "id": "rel%3E", "name": name, "type": "relation",
        "relation": { "database_id": DS_ID, "type": "single_property" } });
    schema
}

fn row_with_relation(name: &str, ids: &[&str], has_more: bool) -> Json {
    let ids: Vec<Json> = ids.iter().map(|id| json!({ "id": id })).collect();
    let mut row = movie_row("row-1", "First", 1);
    row["properties"][name] = json!({ "id": "rel%3E", "type": "relation",
        "relation": ids, "has_more": has_more });
    row
}

#[test]
fn a_long_relation_is_read_to_its_end() {
    let rows = vec![
        row_with_relation("Rel", &["row-2"], true),
        movie_row("row-2", "Second", 2),
        movie_row("row-3", "Third", 3),
    ];
    let router = database_router(relation_schema("Rel"), rows, "", |path, req| {
        if path != "pages/row-1/properties/rel%3E" {
            return None;
        }
        let entry = |id: &str| {
            json!({ "object": "property_item", "type": "relation",
            "relation": { "id": id } })
        };
        Some(ok_json(if req.url.contains("start_cursor=next") {
            list_page(vec![entry("row-3")], false, None)
        } else {
            list_page(vec![entry("row-2")], true, Some("next"))
        }))
    });
    let (vault, ctx) = import(&router, &notion_options("t"));
    let row = read(&vault, "Notion/Movies/First.md");
    assert!(row.contains("[[Notion/Movies/Second|Second]]"), "{row}");
    assert!(row.contains("[[Notion/Movies/Third|Third]]"), "{row}");
    assert!(failures(&ctx).is_empty(), "{:?}", failures(&ctx));
}

#[test]
fn a_relation_that_cannot_be_completed_is_reported() {
    let rows = vec![
        row_with_relation("Rel", &["row-2"], true),
        movie_row("row-2", "Second", 2),
    ];
    let router = database_router(relation_schema("Rel"), rows, "", |_, _| None);
    let (vault, ctx) = import(&router, &notion_options("t"));
    let row = read(&vault, "Notion/Movies/First.md");
    assert!(row.contains("[[Notion/Movies/Second|Second]]"), "{row}");
    let failed = failures(&ctx);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(failed[0].contains("Relation Rel of First"), "{failed:?}");
}

#[test]
fn relations_are_linked_whatever_their_property_is_called() {
    for name in ["Rel", "Rel: x", "#Tag", "it's \"here\""] {
        let rows = vec![
            row_with_relation(name, &["row-2"], false),
            movie_row("row-2", "Second", 2),
        ];
        let router = database_router(relation_schema(name), rows, "", |_, _| None);
        let (vault, _) = import(&router, &notion_options("t"));
        let row = read(&vault, "Notion/Movies/First.md");
        assert!(
            row.contains("[[Notion/Movies/Second|Second]]") && !row.contains("row-2"),
            "{name}: {row}"
        );
    }
}

#[test]
fn dates_keep_the_time_notion_shows() {
    let mut row = movie_row("row-1", "Row", 1);
    row["properties"]["When"] = json!({ "id": "d1", "type": "date", "date": {
        "start": "2024-06-01T22:00:00.000-04:00",
        "end": "2024-06-03T01:30:00.000+09:00" } });
    let schema = json!({ "When": { "id": "d1", "name": "When", "type": "date", "date": {} } });
    let (vault, _) = import(
        &database_router(schema, vec![row], "", |_, _| None),
        &notion_options("t"),
    );
    let row = read(&vault, "Notion/Movies/Row.md");
    assert!(
        row.contains("2024-06-01T22:00:00 to 2024-06-03T01:30:00"),
        "{row}"
    );
}

#[test]
fn every_numbered_list_starts_at_one() {
    let (body, _) = main_body(vec![
        (
            "p1",
            vec![
                with_children(numbered("a", "one")),
                with_children(numbered("b", "two")),
                paragraph("c", "between"),
                with_children(numbered("d", "again one")),
                numbered("e", "again two"),
            ],
        ),
        ("a", vec![numbered("a1", "x"), numbered("a2", "y")]),
        ("b", vec![numbered("b1", "z")]),
        // A quote's children restart at indent 0, beside the outer list.
        (
            "d",
            vec![with_children(block(
                "q",
                "quote",
                json!({ "rich_text": [rich("q")] }),
            ))],
        ),
        (
            "q",
            vec![numbered("q1", "quoted"), numbered("q2", "quoted")],
        ),
    ]);
    assert_eq!(
        body.trim(),
        "1. one\n    1. x\n    2. y\n2. two\n    1. z\n\nbetween\n\n\
         1. again one\n> q\n> 1. quoted\n> 2. quoted\n2. again two"
    );
}

#[test]
fn an_unreadable_block_does_not_hide_the_database_after_it() {
    let tree: Tree = vec![
        (
            "p1",
            vec![
                with_children(block(
                    "t1",
                    "toggle",
                    json!({ "rich_text": [rich("Shut")] }),
                )),
                with_children(block(
                    "t2",
                    "toggle",
                    json!({ "rich_text": [rich("Open")] }),
                )),
            ],
        ),
        (
            "t2",
            vec![block(DB_ID, "child_database", json!({ "title": "Movies" }))],
        ),
    ];
    let pages = page_router(tree);
    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == format!("databases/{DB_ID}") {
            return Some(ok_json(json!({
                "object": "database", "id": DB_ID,
                "title": [{ "plain_text": "Movies" }],
                "data_sources": [{ "id": DS_ID, "name": "Movies" }]
            })));
        }
        if path == format!("data_sources/{DS_ID}") {
            return Some(ok_json(json!({
                "object": "data_source", "id": DS_ID, "name": "Movies",
                "parent": { "type": "database_id", "database_id": DB_ID },
                "properties": {}
            })));
        }
        if path == format!("data_sources/{DS_ID}/query") {
            return Some(empty_list());
        }
        (pages.routes)(req)
    });
    let (vault, _) = import(&router, &notion_options("t"));
    let note = read(&vault, "Notion/Main/Main.md");
    assert!(
        note.contains("![[Notion/Main/Movies/Movies.base]]"),
        "{note}"
    );
    assert!(!note.contains("DATABASE_PLACEHOLDER"), "{note}");
}

#[test]
fn a_pipe_in_a_table_cell_stays_in_its_cell() {
    let row = |id: &str, a: &str, b: &str| {
        block(id, "table_row", json!({ "cells": [[rich(a)], [rich(b)]] }))
    };
    let (body, _) = main_body(vec![
        ("p1", vec![block("t", "table", json!({ "table_width": 2 }))]),
        (
            "t",
            vec![row("r1", "a | b", "c"), row("r2", "d\\|e", "f\ng")],
        ),
    ]);
    assert_eq!(
        body.trim(),
        "| a \\| b | c |\n| --- | --- |\n| d\\|e | f<br>g |"
    );
}

#[test]
fn code_and_multi_line_blocks_stay_whole() {
    let text = |content: &str| json!({ "rich_text": [rich(content)] });
    let (body, _) = main_body(vec![(
        "p1",
        vec![
            block(
                "c",
                "code",
                json!({ "language": "markdown",
                "rich_text": [rich("```js\nx\n```")] }),
            ),
            block("q", "quote", text("one\n\ntwo")),
            block("o", "callout", text("three\nfour")),
            block("t", "toggle", text("five\nsix")),
            block("h", "heading_2", text("seven\neight")),
        ],
    )]);
    assert!(body.contains("````markdown\n```js\nx\n```\n````"), "{body}");
    assert!(body.contains("> one\n> \n> two"), "{body}");
    assert!(body.contains("\n> three\n> four"), "{body}");
    assert!(body.contains("> [!note]+ five\n> six"), "{body}");
    assert!(body.contains("## seven eight"), "{body}");
}

#[test]
fn styled_runs_render_beside_plain_text() {
    let (body, _) = main_body(vec![(
        "p1",
        vec![block(
            "b",
            "paragraph",
            json!({ "rich_text": [bold("Bold "), rich("then")] }),
        )],
    )]);
    assert_eq!(body.trim(), "**Bold** then");
}

#[test]
fn page_links_and_unknown_blocks_leave_a_trace() {
    let (body, ctx) = main_body(vec![(
        "p1",
        vec![
            block(
                "l1",
                "link_to_page",
                json!({ "type": "page_id", "page_id": "p1" }),
            ),
            block(
                "l2",
                "link_to_page",
                json!({ "type": "database_id", "database_id": SOURCE }),
            ),
            block("u1", "unsupported", json!({})),
            block("u2", "unsupported", json!({})),
            block("toc", "table_of_contents", json!({})),
        ],
    )]);
    assert!(body.contains("[[Notion/Main]]"), "{body}");
    assert!(
        body.contains("[Notion page](https://www.notion.so/33333333333333333333333333333333)"),
        "{body}"
    );
    let skipped: Vec<String> = ctx
        .log()
        .into_iter()
        .filter(|entry| entry.outcome == crate::error::LogOutcome::Skipped)
        .map(|entry| entry.name)
        .collect();
    assert_eq!(skipped, ["Block type unsupported in Notion/Main.md"]);
}

#[test]
fn a_cover_takes_its_extension_from_the_file_not_the_title() {
    for (title, content_type, expected) in [
        ("Main Node.js", Some("image/jpeg"), "Main Node.js.jpg"),
        ("Main Node.js", None, "Main Node.js.png"),
        ("Main", Some("image/jpeg"), "Main.jpg"),
    ] {
        let router = Router::new(move |req| {
            if req.url == "https://img.example.com/pic.png" {
                let headers = content_type
                    .map(|t| ("Content-Type".to_string(), t.to_string()))
                    .into_iter()
                    .collect();
                return Some(HttpResponse {
                    status: 200,
                    headers,
                    body: b"img".to_vec(),
                });
            }
            let mut page = workspace_page("p1", title);
            page["cover"] = json!({ "type": "external",
                "external": { "url": "https://img.example.com/pic.png" } });
            match path_of(req) {
                "search" => Some(ok_json(list_page(vec![page], false, None))),
                "pages/p1" => Some(ok_json(page)),
                "blocks/p1/children" => Some(empty_list()),
                _ => None,
            }
        });
        let (vault, _) = import(&router, &notion_options("t"));
        assert!(
            vault.exists(&format!("Notion/{expected}")),
            "{expected}: {:?}",
            paths(&vault)
        );
    }
}

#[test]
fn a_page_below_a_block_of_another_page_lands_under_its_parent() {
    let nested = |id: &str, title: &str, parent: Json| {
        let mut page = workspace_page(id, title);
        page["parent"] = parent;
        page
    };
    // "Zed" sits in a toggle of "Main"; "Child" is a page of "Zed" and
    // sorts before "Main". "Aside" is below a page nothing leads to.
    let pages = vec![
        nested(
            "zed",
            "Zed",
            json!({ "type": "block_id", "block_id": "t1" }),
        ),
        nested(
            "child",
            "Child",
            json!({ "type": "page_id", "page_id": "zed" }),
        ),
        nested(
            "lost",
            "Lost",
            json!({ "type": "block_id", "block_id": "t9" }),
        ),
        nested(
            "aside",
            "Aside",
            json!({ "type": "page_id", "page_id": "lost" }),
        ),
        workspace_page("p1", "Main"),
    ];
    let child_page = |id: &str, title: &str| block(id, "child_page", json!({ "title": title }));
    let tree: Tree = vec![
        (
            "p1",
            vec![with_children(block(
                "t1",
                "toggle",
                json!({ "rich_text": [rich("T")] }),
            ))],
        ),
        ("t1", vec![child_page("zed", "Zed")]),
        ("zed", vec![child_page("child", "Child")]),
        ("child", vec![paragraph("c1", "text")]),
        ("aside", vec![paragraph("a1", "text")]),
    ];
    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(pages.clone(), false, None)));
        }
        if let Some(id) = path.strip_prefix("pages/") {
            let page = pages.iter().find(|page| page["id"] == id)?;
            return Some(ok_json(page.clone()));
        }
        let (_, children) = tree
            .iter()
            .find(|(id, _)| path == format!("blocks/{id}/children"))?;
        Some(ok_json(list_page(children.clone(), false, None)))
    });
    let (vault, ctx) = import(&router, &notion_options("t"));
    assert!(
        vault.exists("Notion/Main/Zed/Child.md"),
        "{:?}",
        paths(&vault)
    );
    assert!(!vault.exists("Notion/Child.md"));
    assert!(vault.exists("Notion/Aside.md"));
    assert_eq!(ctx.stats().notes, 4);
}

/// Fails the first `failures` requests on the connection level.
fn flaky(failures: usize, answer: HttpResponse) -> (MockTransport, Arc<Mutex<usize>>) {
    let calls = Arc::new(Mutex::new(0));
    let counter = Arc::clone(&calls);
    let transport = MockTransport::new(move |_req| {
        let mut count = counter.lock().unwrap();
        *count += 1;
        if *count <= failures {
            return Err(ImportError::Network("connection reset".into()));
        }
        Ok(answer.clone())
    });
    (transport, calls)
}

#[test]
fn a_dropped_connection_does_not_lose_an_attachment() {
    let bytes = HttpResponse {
        status: 200,
        headers: vec![],
        body: b"file".to_vec(),
    };
    let (waits, clock) = time_hooks();
    let ctx = ImportContext::new();
    let (transport, _) = flaky(2, bytes.clone());
    let client = client_with_time(&transport, &waits, &clock);
    let response = client.download(&ctx, "https://files.example.com/a", true);
    assert_eq!(response.unwrap().body, b"file");

    // Bounded, and much shorter for a link that stays in the note anyway.
    for (hosted, attempts) in [(true, 4), (false, 2)] {
        let (transport, calls) = flaky(usize::MAX, bytes.clone());
        let client = client_with_time(&transport, &waits, &clock);
        let response = client.download(&ctx, "https://files.example.com/a", hosted);
        assert!(response.is_err());
        assert_eq!(*calls.lock().unwrap(), attempts, "hosted: {hosted}");
    }

    // An answer that will not change is not asked for again.
    let transport = MockTransport::new(|_req| Err(ImportError::InvalidData("too large".into())));
    let client = client_with_time(&transport, &waits, &clock);
    waits.lock().unwrap().clear();
    assert!(client
        .download(&ctx, "https://files.example.com/a", true)
        .is_err());
    assert!(waits.lock().unwrap().is_empty());
}

#[test]
fn an_expired_file_link_is_asked_for_again() {
    let image = |signature: &str| {
        block(
            "img",
            "image",
            json!({ "type": "file", "caption": [],
            "file": { "url": format!("https://files.example.com/a.png?{signature}") } }),
        )
    };
    let pages = page_router(vec![("p1", vec![image("old")])]);
    let router = Router::new(move |req| match req.url.as_str() {
        "https://files.example.com/a.png?old" => Some(error_response(403, "expired", "expired")),
        "https://files.example.com/a.png?new" => Some(HttpResponse {
            status: 200,
            headers: vec![("Content-Type".into(), "image/png".into())],
            body: b"img".to_vec(),
        }),
        _ if path_of(req) == "blocks/img" => Some(ok_json(image("new"))),
        _ => (pages.routes)(req),
    });
    let (vault, ctx) = import(&router, &notion_options("t"));
    assert_eq!(vault.read_file("Notion/a.png").unwrap(), b"img");
    assert!(read(&vault, "Notion/Main.md").contains("![[Notion/a.png]]"));
    assert!(failures(&ctx).is_empty(), "{:?}", failures(&ctx));
}

#[test]
fn expired_links_of_a_row_are_asked_for_again() {
    // The rows' links are read with the database; the page itself has the
    // new ones.
    let row = |signature: &str| {
        let hosted = |name: &str| {
            json!({ "type": "file", "name": name,
                "file": { "url": format!("https://files.example.com/{name}?{signature}") } })
        };
        let mut row = movie_row("row-1", "Row", 1);
        row["cover"] = hosted("cover.png");
        row["properties"]["Docs"] = json!({ "id": "f1", "type": "files",
            "files": [hosted("a.pdf"), hosted("b.pdf")] });
        row
    };
    let schema = json!({ "Docs": { "id": "f1", "name": "Docs", "type": "files", "files": {} } });
    let router = database_router(schema, vec![row("old")], "", move |path, req| {
        if path == "pages/row-1" {
            return Some(ok_json(row("new")));
        }
        let file = req.url.strip_prefix("https://files.example.com/")?;
        Some(match file.strip_suffix("?new") {
            Some(name) => HttpResponse {
                status: 200,
                headers: vec![],
                body: name.as_bytes().to_vec(),
            },
            None => error_response(403, "expired", "expired"),
        })
    });
    let (vault, ctx) = import(&router, &notion_options("t"));
    assert!(failures(&ctx).is_empty(), "{:?}", failures(&ctx));
    for (path, bytes) in [
        ("Notion/Movies/a.pdf", "a.pdf"),
        ("Notion/Movies/b.pdf", "b.pdf"),
        ("Notion/Movies/Row.png", "cover.png"),
    ] {
        assert_eq!(read(&vault, path), bytes);
    }
}

#[test]
fn mentions_around_a_database_in_a_synced_block_are_links() {
    // That database is imported after everything else, so its rows are the
    // last notes to hold a mention or to be mentioned.
    let original = with_children(block(
        "orig",
        "synced_block",
        json!({ "synced_from": null }),
    ));
    let says = |id: &str, target: &str| {
        let text = mention(target, "Title", Json::Null);
        block(id, "paragraph", json!({ "rich_text": [text] }))
    };
    let router = database_router(
        json!({}),
        vec![movie_row("row-1", "Row", 1)],
        "",
        move |path, _| {
            let list = |items: Vec<Json>| Some(ok_json(list_page(items, false, None)));
            match path {
                "search" => list(vec![workspace_page("p1", "Main")]),
                "pages/p1" => Some(ok_json(workspace_page("p1", "Main"))),
                "blocks/p1/children" => list(vec![original.clone(), says("m1", "row-1")]),
                "blocks/orig" => Some(ok_json(original.clone())),
                "blocks/orig/children" => list(vec![block(
                    DB_ID,
                    "child_database",
                    json!({ "title": "Movies" }),
                )]),
                "blocks/row-1/children" => list(vec![says("m2", "p1")]),
                _ if path == format!("databases/{DB_ID}") => Some(ok_json(json!({
                    "object": "database", "id": DB_ID,
                    "title": [{ "plain_text": "Movies" }],
                    "data_sources": [{ "id": DS_ID, "name": "Movies" }]
                }))),
                _ => None,
            }
        },
    );
    let (vault, _) = import(&router, &notion_options("t"));
    let main = read(&vault, "Notion/Main/Main.md");
    assert!(main.contains("[[Notion/Movies/Row]]"), "{main}");
    let row = read(&vault, "Notion/Movies/Row.md");
    assert!(row.contains("[[Notion/Main/Main]]"), "{row}");
}

#[test]
fn a_page_link_uses_the_title_a_mention_knows() {
    let link = |id: &str, target: Json| block(id, "link_to_page", target);
    let page = json!({ "type": "page_id", "page_id": "0777-aa" });
    let (body, ctx) = main_body(vec![(
        "p1",
        vec![
            link("l1", page.clone()),
            block(
                "b1",
                "paragraph",
                json!({ "rich_text": [mention("0777-aa", "Secret plan", Json::Null)] }),
            ),
            link("l2", page),
            link("l3", json!({ "type": "comment_id", "comment_id": "c" })),
        ],
    )]);
    assert_eq!(body.matches("Secret plan").count(), 3, "{body}");
    assert!(
        ctx.log()
            .iter()
            .any(|entry| entry.name == "Block type link_to_page in Notion/Main.md"),
        "{:?}",
        ctx.log()
    );
}

#[test]
fn a_database_marker_without_its_block_does_not_reach_the_note() {
    let router = Router::new(|_| None);
    let client = NotionClient::new(&router, "t");
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    make_ctx!(&client, &ctx, &vault, cc);
    let marker = richtext::placeholder("DATABASE_PLACEHOLDER", DB_ID);
    let markdown = process_database_placeholders(&format!("a\n{marker}"), &[], &cc).unwrap();
    assert_eq!(markdown, "a\n<!-- Failed to import database -->");
    assert_eq!(failures(&ctx).len(), 1);
}
