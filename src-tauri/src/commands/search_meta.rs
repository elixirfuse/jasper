use serde::Serialize;
use tauri::State;

use super::helpers::{with_cache, with_cache_read, with_root};
use crate::{metadata, parse, search, AppState, SearchHit, VaultError};

/// One resolved link edge in the vault graph.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GraphEdge {
    pub source: String,
    pub target: String,
    pub weight: usize,
}

/// One `[[wikilink]]` occurrence, surfaced to the frontend.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LinkRefView {
    pub link: String,
    pub display: String,
    pub line_no: usize,
}

/// One file's tags, surfaced to the frontend for graph tag-coloring (§12).
/// `tags` is verbatim from the cache: no `#` prefix, case preserved; the
/// frontend lowercases for grouping. Untagged files carry an empty vec so the
/// graph's folder-fallback decision sees them.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileTagsView {
    pub path: String,
    pub tags: Vec<String>,
}

/// A file's parsed metadata, surfaced to the frontend for the properties panel.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileMetadataView {
    pub tags: Vec<String>,
    pub links: Vec<LinkRefView>,
    pub frontmatter: Option<std::collections::HashMap<String, String>>,
    pub link_count: usize,
}

/// Search the open vault with a structured query string.
#[tauri::command]
pub fn search_vault(query: String, state: State<AppState>) -> Result<Vec<SearchHit>, VaultError> {
    let parsed = search::parse_query(&query);
    with_root(&state, |root| Ok(search::search_vault(root, &parsed)))
}

/// Read, render to sanitized HTML, and return markdown file.
///
/// Resolves `[[wikilink]]`/`![[embed]]` targets against the WHOLE vault file
/// set (attachments + canvases + notes), not just the `.md` metadata cache, so
/// a pasted image embed `![[Pasted-1.png]]` resolves to its attachment and
/// renders as an `<img>` — Obsidian resolves links against every vault file.
/// Containment is still enforced downstream (the frontend only rewrites vault-
/// relative `src`s and the protocol handler re-checks the path), so widening
/// the resolution set adds no escape.
// ponytail: walks the vault per render (reading-view toggle is user-speed, not
// a hot path); upgrade to a cache-maintained all-files index if it shows up in
// profiling on very large vaults.
#[tauri::command]
pub fn render_markdown(rel: String, state: State<AppState>) -> Result<String, VaultError> {
    let markdown = with_root(&state, |root| crate::fsio::read_file_at(root, &rel))?;
    let vault_files = with_root(&state, |root| Ok(crate::fsio::collect_all_files(root)))?;
    let html = parse::render(&markdown, |target| {
        metadata::resolve_target(target, &vault_files)
    });
    Ok(html)
}

/// Resolve a raw `[[wikilink]]` target to its vault-relative path via the same
/// cache-backed resolver that feeds `render_markdown`, backlinks, and graph
/// edges — so a clicked link always opens exactly what the backend considers it
/// to point at. Returns `None` when nothing matches (frontend then no-ops).
/// Strips `#heading` / `^block` / `|alias` suffixes and honors exact rel-path
/// matches, both of which the old linear JS stem scan missed.
#[tauri::command]
pub fn resolve_wikilink(
    target: String,
    state: State<AppState>,
) -> Result<Option<String>, VaultError> {
    // Resolve against the whole vault (notes + canvases + attachments), not the
    // `.md`-only cache, so a `[[MyCanvas]]` click opens the canvas instead of
    // no-oping. Same file set `render_markdown` uses, so click and render agree.
    let vault_files = with_root(&state, |root| Ok(crate::fsio::collect_all_files(root)))?;
    Ok(metadata::resolve_target(&target, &vault_files))
}

/// Return the backlinks for a file.
///
/// The cache stores no file content, so each hit's `snippet` (its source line)
/// is filled here by reading the source files (#25). Backlink sets are small
/// and a source that links many times is read once (memoised by path).
#[tauri::command]
pub fn get_backlinks(
    rel: String,
    want_snippets: Option<bool>,
    state: State<AppState>,
) -> Result<Vec<metadata::BacklinkHit>, VaultError> {
    let mut hits = with_cache_read(&state, |c| Ok(c.backlinks(&rel)))?;
    // The count badge (updateBacklinkCount) only needs `.length`, so it passes
    // `want_snippets: false` to skip the per-source file reads below entirely.
    if want_snippets == Some(false) {
        return Ok(hits);
    }
    with_root(&state, |root| {
        let mut file_lines: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        for hit in &mut hits {
            if hit.line_no == 0 {
                continue;
            }
            // A draft-overlay hit already carries its snippet captured from the
            // unsaved buffer (#8). Its `line_no` is in the draft's coordinate
            // space, so re-reading disk at that line would yield a wrong/blank
            // preview (or read a file that doesn't exist yet). Trust the
            // overlay's snippet and skip the disk read for this hit.
            if !hit.snippet.is_empty() {
                continue;
            }
            let lines = file_lines
                .entry(hit.source_path.clone())
                .or_insert_with(|| {
                    crate::fsio::read_file_at(root, &hit.source_path)
                        .unwrap_or_default()
                        .lines()
                        .map(str::to_owned)
                        .collect()
                });
            if let Some(line) = lines.get(hit.line_no - 1) {
                hit.snippet = line.trim().to_owned();
            }
        }
        Ok(())
    })?;
    Ok(hits)
}

/// Overlay an unsaved editor buffer's `[[wikilink]]`s into the metadata
/// cache's SEPARATE draft store, so `get_backlinks` reflects a draft edit
/// before it's saved to disk (TODO.md §9, EH-0012). `rel` need not exist on
/// disk yet.
///
/// Writes only the draft store — never the on-disk `resolved`/
/// `backlink_index` — so the graph view (`get_graph_edges`, which reads only
/// on-disk truth) never serves phantom draft edges, while the backlinks read
/// path merges the draft at read time. A real save (`index_path`/
/// `recompute_source`) supersedes the draft with on-disk truth. The frontend
/// should call this with the active editor's current buffer before it
/// re-fetches backlinks for any target.
#[tauri::command]
pub fn overlay_draft_links(
    rel: String,
    content: String,
    state: State<AppState>,
) -> Result<(), VaultError> {
    with_cache(&state, |c| {
        c.overlay_draft(&rel, &content);
        Ok(())
    })
}

/// Clear every draft overlay from the cache's separate draft store.
///
/// Because overlays no longer mutate the on-disk link maps (the #A fix),
/// clearing is a wipe of the draft store only — no per-source rebuild needed.
/// The frontend calls this before each backlinks batch and re-pushes only the
/// still-dirty tabs, so a discarded/closed draft's links vanish on the next
/// read (Finding 5).
#[tauri::command]
pub fn clear_draft_overlays(state: State<AppState>) -> Result<(), VaultError> {
    with_cache(&state, |c| {
        c.clear_draft_overlays();
        Ok(())
    })
}

/// Return every resolved link edge in the vault.
#[tauri::command]
pub fn get_graph_edges(state: State<AppState>) -> Result<Vec<GraphEdge>, VaultError> {
    with_cache_read(&state, |c| {
        Ok(c.graph_edges()
            .into_iter()
            .map(|(source, target, weight)| GraphEdge {
                source,
                target,
                weight,
            })
            .collect())
    })
}

/// Return every `(path, tags)` pair for indexed `.md` files, for graph
/// tag-coloring (§12). One batched fetch instead of N `get_file_metadata`
/// round-trips — the graph needs every file's tags at once to assign a stable
/// palette. Tags come back verbatim (no `#`, case preserved); the frontend
/// lowercases for grouping.
#[tauri::command]
pub fn get_file_tags(state: State<AppState>) -> Result<Vec<FileTagsView>, VaultError> {
    with_cache_read(&state, |c| {
        Ok(c.file_tags()
            .into_iter()
            .map(|(path, tags)| FileTagsView { path, tags })
            .collect())
    })
}

/// Return the parsed metadata (tags, links, frontmatter) for a single file.
#[tauri::command]
pub fn get_file_metadata(
    rel: String,
    state: State<AppState>,
) -> Result<FileMetadataView, VaultError> {
    with_cache_read(&state, |c| {
        let Some(file_meta) = c.files.get(&rel) else {
            return Ok(FileMetadataView {
                tags: Vec::new(),
                links: Vec::new(),
                frontmatter: None,
                link_count: 0,
            });
        };
        let Some(md) = c.meta.get(&file_meta.hash) else {
            return Ok(FileMetadataView {
                tags: Vec::new(),
                links: Vec::new(),
                frontmatter: None,
                link_count: 0,
            });
        };
        Ok(FileMetadataView {
            link_count: md.links.len(),
            links: md
                .links
                .iter()
                .map(|l| LinkRefView {
                    link: l.link.clone(),
                    display: l.display.clone(),
                    line_no: l.line,
                })
                .collect(),
            tags: md.tags.clone(),
            frontmatter: md.frontmatter.clone(),
        })
    })
}
