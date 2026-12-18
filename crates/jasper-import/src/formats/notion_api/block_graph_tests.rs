//! Hostile-server block graphs: cycles, shared children, endless child
//! page chains and deep nesting must terminate without exponential work or
//! a stack overflow. Pagination and Retry-After live in `hardening_tests.rs`.

use super::*;

// ---------------------------------------------------------------------------
// Block graphs: cycles, fan-out, depth
// ---------------------------------------------------------------------------

fn import_one_page(
    router: &Router,
    page_id: &str,
) -> (ImportContext, MemoryVaultWriter, Result<Option<String>>) {
    let (waits, clock) = time_hooks();
    let client = client_with_time(router, &waits, &clock);
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    let base = ImporterBase::new(FormatId::NotionApi, &base_options());
    let run = Run::new(
        NotionOptions::from_format_options(&base_options()),
        "Notion".into(),
    );
    let params = FetchParams {
        page_id,
        parent_path: "Notion",
        database_tag: None,
        custom_file_name: None,
        page: None,
        blocks: None,
    };
    let result = fetch_and_import_page(&run, &client, &ctx, &vault, &base, &params);
    (ctx, vault, result)
}

fn note_text(vault: &MemoryVaultWriter, path: &str) -> String {
    vault
        .snapshot()
        .into_iter()
        .find(|(p, _)| p == path)
        .map(|(_, bytes)| String::from_utf8(bytes).unwrap())
        .unwrap_or_else(|| panic!("{path} missing"))
}

fn para(id: &str, text: &str) -> Json {
    block(id, "paragraph", json!({ "rich_text": [rich(text)] }))
}

#[test]
fn a_block_that_is_its_own_child_terminates() {
    // `loop` lists itself as its child: the children walk and the
    // converter both recursed until the stack overflowed.
    let router = Router::new(|req| {
        let path = path_of(req);
        if path == "pages/root" {
            return Some(ok_json(workspace_page("root", "Root")));
        }
        if path == "blocks/root/children" || path == "blocks/loop/children" {
            return Some(ok_json(list_page(
                vec![with_children(para("loop", "Loop"))],
                false,
                None,
            )));
        }
        None
    });
    let (_ctx, vault, result) = import_one_page(&router, "root");
    result.unwrap();
    let note = note_text(&vault, "Notion/Root.md");
    assert!(note.contains("Loop"), "{note}");
    assert!(note.matches("Loop").count() <= 3, "{note}");
}

#[test]
fn a_toggle_heading_that_contains_itself_terminates() {
    // A toggleable heading's children are spliced in as siblings; a
    // heading listing itself as its child spliced forever (OOM).
    let router = Router::new(|req| {
        if path_of(req) == "blocks/h1/children" {
            let mut heading = block(
                "h1",
                "heading_1",
                json!({ "rich_text": [rich("Again")], "is_toggleable": true }),
            );
            heading["has_children"] = json!(true);
            return Some(ok_json(list_page(vec![heading], false, None)));
        }
        None
    });
    let client = NotionClient::new(&router, "t");
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    make_ctx!(&client, &ctx, &vault, cc);
    let mut heading = block(
        "h1",
        "heading_1",
        json!({ "rich_text": [rich("Again")], "is_toggleable": true }),
    );
    heading["has_children"] = json!(true);
    let counters = RefCell::new(HashMap::new());
    let markdown = blocks::convert_blocks(&[heading], &cc, &mut counters.borrow_mut());
    assert!(markdown.matches("Again").count() <= 2, "{markdown}");
}

#[test]
fn shared_children_are_expanded_once_not_exponentially() {
    // Level k lists level k+1 twice. Every id is fetched once (cache), but
    // the converter re-expanded each copy: 2^depth output lines.
    const LEVELS: usize = 16;
    let router = Router::new(|req| {
        let path = path_of(req);
        let id = path
            .strip_prefix("blocks/n")
            .and_then(|rest| rest.strip_suffix("/children"))?;
        let level: usize = id.parse().ok()?;
        if level >= LEVELS {
            return Some(ok_json(list_page(vec![para("leaf", "leaf")], false, None)));
        }
        let child = with_children(para(&format!("n{}", level + 1), "x"));
        Some(ok_json(list_page(vec![child.clone(), child], false, None)))
    });
    let client = NotionClient::new(&router, "t");
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    make_ctx!(&client, &ctx, &vault, cc);
    let counters = RefCell::new(HashMap::new());
    let top = with_children(para("n0", "top"));
    let markdown = blocks::convert_blocks(&[top], &cc, &mut counters.borrow_mut());
    assert!(
        markdown.lines().count() < 200,
        "{} lines",
        markdown.lines().count()
    );
}

#[test]
fn an_endless_chain_of_child_pages_stops_at_the_depth_cap() {
    // Page k holds child page k+1, forever, with fresh ids each level:
    // `processed_pages` never fires, so the page -> blocks -> page
    // recursion overflowed the stack.
    let router = Router::new(|req| {
        let path = path_of(req);
        if let Some(id) = path.strip_prefix("pages/") {
            return Some(ok_json(workspace_page(id, &format!("Page {id}"))));
        }
        let id = path
            .strip_prefix("blocks/")
            .and_then(|rest| rest.strip_suffix("/children"))?;
        let level: u64 = id.strip_prefix('c')?.parse().ok()?;
        let next = format!("c{}", level + 1);
        let child = block(
            &next,
            "child_page",
            json!({ "title": format!("Page {next}") }),
        );
        Some(ok_json(list_page(vec![child], false, None)))
    });
    // Half the stack of a host import thread (tokio blocking threads get
    // 2 MiB), so a debug build passing here leaves a margin there.
    let handle = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || {
            let (ctx, vault, result) = import_one_page(&router, "c0");
            result.unwrap();
            let notes = vault.snapshot().len();
            let capped = ctx.log().iter().any(|e| {
                e.reason
                    .as_deref()
                    .is_some_and(|r| r.contains("levels deep"))
            });
            (notes, capped)
        })
        .unwrap();
    let (notes, capped) = handle.join().expect("no stack overflow");
    assert!(capped, "the cap is reported");
    assert_eq!(notes, MAX_PAGE_DEPTH);
}

/// Router for a chain of pages `p0 -> p1 -> ...`: each page body nests
/// `levels` paragraphs, and the deepest one holds the next child page.
/// Page `last` holds a plain `deep text` paragraph instead (`None`: the
/// chain never ends).
fn nested_page_chain(levels: u64, last: Option<u64>) -> Router {
    Router::new(move |req| {
        let path = path_of(req);
        if let Some(id) = path.strip_prefix("pages/") {
            return Some(ok_json(workspace_page(id, &format!("Page {id}"))));
        }
        let id = path
            .strip_prefix("blocks/")
            .and_then(|rest| rest.strip_suffix("/children"))?;
        // `L` separates page and level: ids are compared without dashes,
        // so `p1-15` and `p11-5` would collide.
        let (page, level) = match id.split_once('L') {
            Some((page, level)) => (page, Some(level.parse::<u64>().ok()?)),
            None => (id, None),
        };
        let k: u64 = page.strip_prefix('p')?.parse().ok()?;
        if last == Some(k) {
            return Some(ok_json(list_page(
                vec![para(&format!("{page}Lend"), "deep text")],
                false,
                None,
            )));
        }
        let next = level.map_or(0, |l| l + 1);
        let child = if next < levels {
            with_children(para(
                &format!("{page}L{next}"),
                &format!("{page} level {next}"),
            ))
        } else {
            let id = format!("p{}", k + 1);
            block(&id, "child_page", json!({ "title": format!("Page {id}") }))
        };
        Some(ok_json(list_page(vec![child], false, None)))
    })
}

#[test]
fn block_depth_counts_per_page_not_across_child_pages() {
    // Six pages, each nesting 15 levels before its child page: 90 levels
    // in total but only 16 within any one page. A run-wide counter blanked
    // the deep pages' bodies and never fetched the last child page.
    let router = nested_page_chain(15, Some(6));
    let (ctx, vault, result) = import_one_page(&router, "p0");
    result.unwrap();
    let texts: Vec<String> = vault
        .snapshot()
        .into_iter()
        .map(|(_, bytes)| String::from_utf8(bytes).unwrap_or_default())
        .collect();
    assert!(
        texts.iter().any(|t| t.contains("p5 level 14")),
        "deep page body missing"
    );
    assert!(
        texts.iter().any(|t| t.contains("deep text")),
        "last child page never imported"
    );
    assert!(
        !ctx.log().iter().any(|e| e
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("levels deep"))),
        "no cap should fire"
    );
}

#[test]
fn an_endless_chain_of_deeply_nested_pages_does_not_overflow() {
    // Worst case for a per-page block cap: every page nests just under
    // the cap before its child page, so the total block cap must bound the stack.
    let router = nested_page_chain(blocks::MAX_BLOCK_DEPTH as u64 - 2, None);
    let handle = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let (ctx, _vault, result) = import_one_page(&router, "p0");
            result.unwrap();
            ctx.log().iter().any(|e| {
                e.reason
                    .as_deref()
                    .is_some_and(|r| r.contains("levels deep"))
            })
        })
        .unwrap();
    assert!(
        handle.join().expect("no stack overflow"),
        "the cap is reported"
    );
}

/// Router for an endless chain `r0 -> database d0 -> row r1 -> database d1
/// -> ...`, fresh ids at every level. Rows import after `convert_blocks`
/// has returned, so no block-depth counter is live on that recursion.
fn database_row_chain() -> Router {
    Router::new(|req| {
        let path = path_of(req);
        if let Some(id) = path.strip_prefix("pages/") {
            return Some(ok_json(workspace_page(id, &format!("Row {id}"))));
        }
        if let Some(id) = path
            .strip_prefix("blocks/")
            .and_then(|rest| rest.strip_suffix("/children"))
        {
            let k: u64 = id.strip_prefix('r')?.parse().ok()?;
            let db = block(
                &format!("d{k}"),
                "child_database",
                json!({ "title": format!("Db {k}") }),
            );
            return Some(ok_json(list_page(vec![db], false, None)));
        }
        if let Some(id) = path.strip_prefix("databases/") {
            return Some(ok_json(json!({
                "object": "database",
                "id": id,
                "title": [ { "type": "text", "plain_text": format!("Db {id}") } ],
                "data_sources": [ { "id": id } ]
            })));
        }
        let rest = path.strip_prefix("data_sources/")?;
        if let Some(id) = rest.strip_suffix("/query") {
            let k: u64 = id.strip_prefix('d')?.parse().ok()?;
            let row = workspace_page(&format!("r{}", k + 1), &format!("Row {}", k + 1));
            return Some(ok_json(list_page(vec![row], false, None)));
        }
        Some(ok_json(json!({
            "object": "data_source",
            "id": rest,
            "title": [ { "type": "text", "plain_text": format!("Db {rest}") } ],
            "properties": { "Name": { "id": "title", "type": "title", "title": {} } },
            "parent": { "type": "database_id", "database_id": rest }
        })))
    })
}

#[test]
fn an_endless_chain_of_database_rows_stops_at_the_page_cap() {
    let router = database_row_chain();
    let handle = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let (ctx, vault, result) = import_one_page(&router, "r0");
            result.unwrap();
            let notes = vault
                .snapshot()
                .iter()
                .filter(|(p, _)| p.ends_with(".md"))
                .count();
            let capped = ctx.log().iter().any(|e| {
                e.reason
                    .as_deref()
                    .is_some_and(|r| r.contains("levels deep"))
            });
            (notes, capped)
        })
        .unwrap();
    let (notes, capped) = handle.join().expect("no stack overflow");
    assert!(capped, "the cap is reported");
    assert_eq!(notes, MAX_PAGE_DEPTH);
}
