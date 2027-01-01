use crate::session::Session;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

use super::helpers::{with_cache, with_cache_read, with_root};
use jasper_core::link_resolver::LinkIndex;

use crate::search::SearchResults;
use crate::{metadata, parse, search, SearchHit, VaultError};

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
    /// Vault-relative path the link resolves to (same resolver and file set as
    /// `resolve_wikilink`), or `None` when unresolved. Lets the outgoing-links
    /// panel render without one `resolve_wikilink` IPC call per link.
    pub resolved: Option<String>,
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
    /// `frontmatter`'s keys in file order (a JSON object's key order is not
    /// the file's: the map is a `HashMap`).
    pub frontmatter_keys: Vec<String>,
    /// Each key's inferred type (`text`, `list`, `number`, `checkbox`, `date`,
    /// `datetime`), for the properties panel's type icons.
    pub frontmatter_kinds: std::collections::HashMap<String, String>,
    pub link_count: usize,
}

/// Search the open vault with a structured query string. Stops the window's
/// earlier search, which then answers `cancelled`.
#[tauri::command]
pub async fn search_vault(query: String, state: Session) -> Result<SearchResults, VaultError> {
    use std::sync::atomic::Ordering;
    let mine = state.search_seq.fetch_add(1, Ordering::SeqCst) + 1;
    crate::commands::helpers::blocking(move || {
        let parsed = search::parse_query(&query);
        let excluded = excluded(&state);
        let stop = || state.search_seq.load(Ordering::SeqCst) != mine;
        with_root(&state, |root| {
            Ok(search::search_vault(root, &parsed, &excluded, &stop))
        })
    })
    .await
}

/// The open vault's excluded-file patterns.
fn excluded(state: &Session) -> Vec<String> {
    search::excluded_patterns(&state.active_vault_config.lock().unwrap())
}

/// Reads a markdown file, renders it to sanitized HTML, and returns the result.
///
/// Resolves `[[wikilink]]`/`![[embed]]` targets against all vault files
/// (attachments, canvases, notes) rather than just the markdown metadata cache.
/// The file list comes from the session's cached `file_index`, not a per-call
/// vault walk.
#[tauri::command]
pub async fn render_markdown(
    rel: String,
    subpath: Option<String>,
    state: Session,
) -> Result<String, VaultError> {
    crate::commands::helpers::blocking(move || {
        let mut markdown = with_root(&state, |root| crate::fsio::read_file_at(root, &rel))?;
        if let Some(subpath) = subpath {
            markdown = parse::slice_subpath(&markdown, &subpath);
        }
        let vault_files = with_root(&state, |root| Ok(state.file_index.get(root)))?;
        Ok(parse::render_note(&markdown, &rel, &vault_files))
    })
    .await
}

/// Resolve a raw `[[wikilink]]` target to its vault-relative path via the same
/// cache-backed resolver that feeds `render_markdown`, backlinks, and graph
/// edges — so a clicked link always opens exactly what the backend considers it
/// to point at. Returns `None` when nothing matches (frontend then no-ops).
/// Strips `#heading` / `^block` / `|alias` suffixes and honors exact rel-path
/// matches, both of which the old linear JS stem scan missed.
///
/// `source` is the note the link stands in, which a `../` link needs.
/// `markdown` says that `target` is the decoded path of a `[text](path)` link.
#[tauri::command]
pub async fn resolve_wikilink(
    target: String,
    source: Option<String>,
    markdown: Option<bool>,
    state: Session,
) -> Result<Option<String>, VaultError> {
    crate::commands::helpers::blocking(move || {
        // Resolve against the whole vault (notes + canvases + attachments), not the
        // `.md`-only cache, so a `[[MyCanvas]]` click opens the canvas instead of
        // no-oping. Same file set `render_markdown` uses, so click and render agree.
        let vault_files = with_root(&state, |root| Ok(state.file_index.get(root)))?;
        let index = LinkIndex::new(&vault_files);
        let source = source.unwrap_or_default();
        Ok(if markdown == Some(true) {
            index.resolve_path_from(&target, &source)
        } else {
            index.resolve_from(&target, &source)
        })
    })
    .await
}

/// Return the backlinks for a file.
///
/// The cache stores no file content, so each hit's `snippet` (its source line)
/// is filled here by reading the source files (#25). Backlink sets are small
/// and a source that links many times is read once (memoised by path).
#[tauri::command]
pub async fn get_backlinks(
    rel: String,
    want_snippets: Option<bool>,
    state: Session,
) -> Result<Vec<metadata::BacklinkHit>, VaultError> {
    crate::commands::helpers::blocking(move || {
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
    })
    .await
}

/// Lines that mention `rel`'s file name without linking to it.
#[tauri::command]
pub async fn get_unlinked_mentions(
    rel: String,
    state: Session,
) -> Result<Vec<SearchHit>, VaultError> {
    crate::commands::helpers::blocking(move || {
        let excluded = excluded(&state);
        with_root(&state, |root| {
            Ok(search::unlinked_mentions(root, &rel, &excluded))
        })
    })
    .await
}

/// Creation time (ms since the epoch) of every note, for the graph timelapse.
/// Falls back to mtime where the filesystem records no birth time.
#[tauri::command]
pub async fn get_file_times(state: Session) -> Result<HashMap<String, u64>, VaultError> {
    crate::commands::helpers::blocking(move || {
        with_root(&state, |root| {
            Ok(crate::fsio::collect_md_files(root)
                .into_iter()
                .filter_map(|path| {
                    let rel = path.strip_prefix(root).ok()?;
                    let meta = std::fs::metadata(&path).ok()?;
                    let time = meta.created().or_else(|_| meta.modified()).ok()?;
                    let ms = time.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
                    Some((rel.to_string_lossy().replace('\\', "/"), ms as u64))
                })
                .collect())
        })
    })
    .await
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
pub async fn overlay_draft_links(
    rel: String,
    content: String,
    state: Session,
) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        with_cache(&state, |c| {
            c.overlay_draft(&rel, &content);
            Ok(())
        })
    })
    .await
}

/// Clear every draft overlay from the cache's separate draft store.
///
/// Because overlays no longer mutate the on-disk link maps (the #A fix),
/// clearing is a wipe of the draft store only — no per-source rebuild needed.
/// The frontend calls this before each backlinks batch and re-pushes only the
/// still-dirty tabs, so a discarded/closed draft's links vanish on the next
/// read (Finding 5).
#[tauri::command]
pub async fn clear_draft_overlays(state: Session) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        with_cache(&state, |c| {
            c.clear_draft_overlays();
            Ok(())
        })
    })
    .await
}

/// Return every resolved link edge in the vault.
#[tauri::command]
pub async fn get_graph_edges(state: Session) -> Result<Vec<GraphEdge>, VaultError> {
    crate::commands::helpers::blocking(move || {
        let excluded = excluded(&state);
        with_cache_read(&state, |c| {
            Ok(c.graph_edges()
                .into_iter()
                .filter(|(source, target, _)| {
                    !search::is_excluded(source, &excluded)
                        && !search::is_excluded(target, &excluded)
                })
                .map(|(source, target, weight)| GraphEdge {
                    source,
                    target,
                    weight,
                })
                .collect())
        })
    })
    .await
}

/// Return every `(path, tags)` pair for indexed `.md` files, for graph
/// tag-coloring (§12). One batched fetch instead of N `get_file_metadata`
/// round-trips — the graph needs every file's tags at once to assign a stable
/// palette. Tags come back verbatim (no `#`, case preserved); the frontend
/// lowercases for grouping.
#[tauri::command]
pub async fn get_file_tags(state: Session) -> Result<Vec<FileTagsView>, VaultError> {
    crate::commands::helpers::blocking(move || {
        with_cache_read(&state, |c| {
            Ok(c.file_tags()
                .into_iter()
                .map(|(path, tags)| FileTagsView { path, tags })
                .collect())
        })
    })
    .await
}

/// Return the parsed metadata (tags, links, frontmatter) for a single file.
#[tauri::command]
pub async fn get_file_metadata(
    rel: String,
    state: Session,
) -> Result<FileMetadataView, VaultError> {
    crate::commands::helpers::blocking(move || {
        // Fetched before the cache read guard so a cold-index walk never runs
        // while holding the metadata lock.
        let vault_files = with_root(&state, |root| Ok(state.file_index.get(root)))?;
        with_cache_read(&state, |c| {
            let Some(file_meta) = c.files.get(&rel) else {
                return Ok(FileMetadataView {
                    tags: Vec::new(),
                    links: Vec::new(),
                    frontmatter: None,
                    frontmatter_keys: Vec::new(),
                    frontmatter_kinds: Default::default(),
                    link_count: 0,
                });
            };
            let Some(md) = c.meta.get(&file_meta.hash) else {
                return Ok(FileMetadataView {
                    tags: Vec::new(),
                    links: Vec::new(),
                    frontmatter: None,
                    frontmatter_keys: Vec::new(),
                    frontmatter_kinds: Default::default(),
                    link_count: 0,
                });
            };
            let index = LinkIndex::new(&vault_files);
            Ok(FileMetadataView {
                link_count: md.links.len(),
                links: md
                    .links
                    .iter()
                    .map(|l| LinkRefView {
                        link: l.link.clone(),
                        display: l.display.clone(),
                        line_no: l.line,
                        resolved: resolve_from(&rel, l, &index),
                    })
                    .collect(),
                tags: md.tags.clone(),
                frontmatter_keys: md
                    .frontmatter
                    .as_ref()
                    .map(|fm| parse::frontmatter_key_order(md.frontmatter_raw.as_deref(), fm))
                    .unwrap_or_default(),
                frontmatter_kinds: md
                    .frontmatter
                    .as_ref()
                    .map(|fm| parse::frontmatter_key_kinds(md.frontmatter_raw.as_deref(), fm))
                    .unwrap_or_default(),
                frontmatter: md.frontmatter.clone(),
            })
        })
    })
    .await
}

/// The file a link in the note `rel` opens. `[[#Heading]]` is a link to `rel`
/// itself: the resolver knows no source note (and must not, or every such link
/// became a backlink), so without this it was listed as unresolved.
fn resolve_from(rel: &str, link: &metadata::LinkRef, index: &LinkIndex) -> Option<String> {
    if link.link.len() > 1 && link.link.starts_with('#') {
        return Some(rel.to_owned());
    }
    link.resolve(index, rel)
}

const LIVE_PREVIEW_MAX_BYTES: usize = 10 * 1024 * 1024;
const FRAGMENT_MAX_BYTES: usize = 1024 * 1024;

/// Response for `parse_live_preview`: parsed UTF-16 AST plus vault link resolution.
#[derive(Debug, Clone, Serialize)]
pub struct LivePreviewResponse {
    pub doc: jasper_core::live_preview::LivePreviewDoc,
    pub resolved_links: HashMap<String, Option<String>>,
    pub resource_prefix: Option<String>,
}

/// Pure helper for parsing a live preview document and resolving its wikilinks.
pub(crate) fn parse_live_preview_with_files(
    content: &str,
    source_rel: Option<&str>,
    vault_files: Option<&[String]>,
    resource_prefix: Option<String>,
) -> Result<LivePreviewResponse, VaultError> {
    if content.len() > LIVE_PREVIEW_MAX_BYTES {
        return Err(VaultError::Io("document exceeds 10 MB limit".into()));
    }
    let doc = jasper_core::live_preview::parse_document(content);
    let mut resolved_links = HashMap::new();
    if let Some(files) = vault_files {
        let index = LinkIndex::new(files);
        let mut seen = HashSet::new();
        for inline in &doc.inlines {
            if let jasper_core::live_preview::LpInline::Wikilink { target, .. } = inline {
                if seen.insert(target.clone()) {
                    let resolved = index.resolve_from(target, source_rel.unwrap_or_default());
                    resolved_links.insert(target.clone(), resolved);
                }
            }
        }
    }
    Ok(LivePreviewResponse {
        doc,
        resolved_links,
        resource_prefix,
    })
}

/// Pure helper for rendering a small markdown fragment (callouts/embeds) safely.
pub(crate) fn render_markdown_fragment_with_files(
    markdown: &str,
    source_rel: Option<&str>,
    vault_files: &[String],
) -> Result<String, VaultError> {
    if markdown.len() > FRAGMENT_MAX_BYTES {
        return Err(VaultError::Io("fragment exceeds 1 MB limit".into()));
    }
    Ok(parse::render_note(
        markdown,
        source_rel.unwrap_or_default(),
        vault_files,
    ))
}

/// Parse an editor buffer into Live Preview spans (UTF-16) and resolve vault links.
#[tauri::command]
pub async fn parse_live_preview(
    content: String,
    source_rel: Option<String>,
    state: Session,
) -> Result<LivePreviewResponse, VaultError> {
    crate::commands::helpers::blocking(move || {
        let vault_files = state.vault_root().map(|root| state.file_index.get(&root));
        let resource_prefix = state
            .session_token()
            .map(|token| crate::protocol::resource_prefix(&token));
        parse_live_preview_with_files(
            &content,
            source_rel.as_deref(),
            vault_files.as_deref().map(Vec::as_slice),
            resource_prefix,
        )
    })
    .await
}

/// Render a markdown fragment (callout body / embed preview) to sanitized HTML.
#[tauri::command]
pub async fn render_markdown_fragment(
    markdown: String,
    source_rel: Option<String>,
    state: Session,
) -> Result<String, VaultError> {
    crate::commands::helpers::blocking(move || {
        let vault_files = state
            .vault_root()
            .map(|root| state.file_index.get(&root))
            .unwrap_or_default();
        render_markdown_fragment_with_files(&markdown, source_rel.as_deref(), &vault_files)
    })
    .await
}

#[cfg(test)]
mod live_preview_cmd_tests {
    use super::*;

    #[test]
    fn resolves_present_and_missing_wikilinks() {
        let files = vec!["Notes/Target.md".to_string(), "Assets/pic.png".to_string()];
        let resp = parse_live_preview_with_files(
            "See [[Target|Alias]] and [[Missing]] and ![[pic.png]]",
            Some("Notes/Index.md"),
            Some(&files),
            Some("jasper-vault://tok/".to_string()),
        )
        .unwrap();
        assert_eq!(
            resp.resolved_links.get("Target"),
            Some(&Some("Notes/Target.md".to_string()))
        );
        assert_eq!(resp.resolved_links.get("Missing"), Some(&None));
        assert_eq!(
            resp.resolved_links.get("pic.png"),
            Some(&Some("Assets/pic.png".to_string()))
        );
        assert_eq!(resp.resource_prefix.as_deref(), Some("jasper-vault://tok/"));
    }

    #[test]
    fn a_same_note_heading_link_resolves_to_its_own_note() {
        let files = ["Notes/Target.md"];
        let index = LinkIndex::new(&files);
        let hit = |link: &str| {
            let meta = metadata::LinkRef {
                link: link.to_owned(),
                md_path: None,
                display: String::new(),
                line: 1,
            };
            resolve_from("a/Note.md", &meta, &index)
        };
        assert_eq!(hit("#Local").as_deref(), Some("a/Note.md"));
        assert_eq!(hit("#"), None);
        assert_eq!(hit("Missing#Local"), None);
        assert_eq!(hit("Target#X").as_deref(), Some("Notes/Target.md"));
    }

    #[test]
    fn rendered_links_name_their_file_by_vault_path() {
        let files = ["README.md", "A/README.md", "B/My Note.md", "B/a b.png"].map(String::from);
        let html =
            |md: &str| render_markdown_fragment_with_files(md, Some("A/Index.md"), &files).unwrap();
        for (md, want) in [
            ("[x](README.md)", "href=\"A/README.md\""),
            ("[x](../README.md#Part%20A)", "href=\"README.md#Part%20A\""),
            ("[x](../B/My%20Note.md)", "href=\"B/My%20Note.md\""),
            ("![x](../B/a%20b.png)", "src=\"B/a%20b.png\""),
            ("[[../B/My Note#P|x]]", "href=\"B/My Note.md#P\""),
            ("[x](../Missing.md)", "href=\"../Missing.md\""),
            (
                "[x](https://a.b/README.md)",
                "href=\"https://a.b/README.md\"",
            ),
        ] {
            assert!(html(md).contains(want), "{md}: {}", html(md));
        }
    }

    #[test]
    fn live_preview_resolves_from_the_note() {
        let files = ["B/Target.md".to_string()];
        let resp = parse_live_preview_with_files(
            "[[../B/Target]]",
            Some("A/Index.md"),
            Some(&files),
            None,
        )
        .unwrap();
        assert_eq!(
            resp.resolved_links["../B/Target"].as_deref(),
            Some("B/Target.md")
        );
    }

    #[test]
    fn renders_and_sanitizes_fragment_html() {
        let files = vec!["Notes/Target.md".to_string()];
        let html = render_markdown_fragment_with_files(
            "Hello [[Target]] <script>alert(1)</script> ==🔴 hi==",
            None,
            &files,
        )
        .unwrap();
        assert!(!html.contains("<script>"));
        assert!(html.contains("Notes/Target.md"));
        assert!(html.contains("hl-red"));
    }
}
