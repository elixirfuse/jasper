use serde::Serialize;
use tauri::State;

use super::helpers::{with_cache, with_root};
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
#[tauri::command]
pub fn render_markdown(rel: String, state: State<AppState>) -> Result<String, VaultError> {
    let markdown = with_root(&state, |root| crate::fsio::read_file_at(root, &rel))?;
    let vault_files: Vec<String> = with_cache(&state, |c| Ok(c.files.keys().cloned().collect()))?;
    let html = parse::render(&markdown, |target| {
        metadata::resolve_target(target, &vault_files)
    });
    Ok(html)
}

/// Return the backlinks for a file.
#[tauri::command]
pub fn get_backlinks(
    rel: String,
    state: State<AppState>,
) -> Result<Vec<metadata::BacklinkHit>, VaultError> {
    with_cache(&state, |c| Ok(c.backlinks(&rel)))
}

/// Return every resolved link edge in the vault.
#[tauri::command]
pub fn get_graph_edges(state: State<AppState>) -> Result<Vec<GraphEdge>, VaultError> {
    with_cache(&state, |c| {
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

/// Return the parsed metadata (tags, links, frontmatter) for a single file.
#[tauri::command]
pub fn get_file_metadata(
    rel: String,
    state: State<AppState>,
) -> Result<FileMetadataView, VaultError> {
    with_cache(&state, |c| {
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
