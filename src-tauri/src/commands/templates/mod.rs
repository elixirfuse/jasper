//! Tauri command handlers for the template system.
//!
//! Mirrors Obsidian's built-in template engine (QD substitution, EH-0020):
//!   - `{{title}}` → active file basename (without .md)
//!   - `{{date}}` / `{{date:format}}` → current date (default YYYY-MM-DD)
//!   - `{{time}}` / `{{time:format}}` → current time (default HH:mm)

use crate::session::Session;
use serde::{Deserialize, Serialize};

use super::helpers::with_root;
use crate::{fsio, VaultError};

/// The template engine logic for expanding templates, substituting variables, and parsing frontmatter.
pub mod engine;

/// Result of expanding a template file.
#[derive(Debug, Serialize)]
pub struct TemplateExpansion {
    /// The expanded body text (everything after frontmatter, or the full text
    /// if there is no frontmatter).
    pub body: String,
    /// The template's top-level frontmatter keys with their values (empty if
    /// the template has no frontmatter).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub frontmatter: Vec<TemplateFrontmatterEntry>,
}

/// A single frontmatter entry for template-property injection.
#[derive(Debug, Serialize, Deserialize)]
pub struct TemplateFrontmatterEntry {
    /// The key's YAML as the template has it: its line plus the lines that
    /// continue the value (list items, a nested map, block text).
    pub raw: String,
}

/// Expand a template file: read it, substitute `{{title}}`/`{{date}}`/`{{time}}`,
/// and return the body + any parsed frontmatter.
#[tauri::command]
pub async fn expand_template(
    rel: String,
    title: String,
    at_cursor_start: bool,
    state: Session,
) -> Result<TemplateExpansion, VaultError> {
    // Reads a vault file: off the main thread (see helpers::blocking).
    super::helpers::blocking(move || expand_template_in(&state, &rel, &title, at_cursor_start))
        .await
}

fn expand_template_in(
    state: &Session,
    rel: &str,
    title: &str,
    at_cursor_start: bool,
) -> Result<TemplateExpansion, VaultError> {
    with_root(state, |root| {
        let raw = fsio::read_file_at(root, rel)?;
        let (_folder, date_fmt, time_fmt) = engine::template_config(state);
        let expanded = engine::substitute_template_vars(&raw, title, &date_fmt, &time_fmt);

        if at_cursor_start {
            // Replace entire document — frontmatter stays inline.
            Ok(TemplateExpansion {
                body: expanded,
                frontmatter: Vec::new(),
            })
        } else {
            // Split frontmatter so the caller can merge it into existing properties.
            let (fm, body) = engine::split_frontmatter(&expanded);
            let entries = if fm.is_empty() {
                Vec::new()
            } else {
                engine::parse_simple_frontmatter(fm)
            };
            Ok(TemplateExpansion {
                body: body.to_owned(),
                frontmatter: entries,
            })
        }
    })
}

/// Merge template frontmatter `entries` into the LIVE editor buffer
/// `content` (not disk, which is stale until autosave). Additive only; see
/// [`crate::bases::frontmatter_set::add_missing_frontmatter_keys`]. Returns
/// `None` when no key was added.
#[tauri::command]
pub fn merge_template_frontmatter(
    content: String,
    entries: Vec<TemplateFrontmatterEntry>,
) -> Result<Option<String>, VaultError> {
    let entries: Vec<String> = entries.into_iter().map(|e| e.raw).collect();
    crate::bases::frontmatter_set::add_missing_frontmatter_keys(&content, &entries)
        .map_err(VaultError::Bases)
}

/// A single template file entry returned to the frontend.
#[derive(Debug, Serialize)]
pub struct TemplateEntry {
    /// Vault-relative path of the template file.
    pub path: String,
    /// Display name (relative to template folder, without .md extension).
    pub name: String,
}

/// List all .md files inside the configured template folder.
/// Returns an empty Vec if no template folder is configured.
#[tauri::command]
pub async fn list_template_files(state: Session) -> Result<Vec<TemplateEntry>, VaultError> {
    crate::commands::helpers::blocking(move || {
        with_root(&state, |root| {
            let guard = state
                .active_vault_config
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let folder = guard
                .get("template_folder_location")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            drop(guard);

            if folder.is_empty() {
                return Ok(Vec::new());
            }

            // Walk only the template folder (not the whole vault) and filter for
            // .md files. A missing/misconfigured folder yields an empty list.
            let nodes = fsio::read_tree_under(root, &folder).unwrap_or_default();
            let folder_prefix = if folder.ends_with('/') {
                folder.clone()
            } else {
                format!("{}/", folder)
            };

            let mut templates: Vec<TemplateEntry> = nodes
                .iter()
                .filter(|n| {
                    n.kind == "file"
                        && n.rel_path.starts_with(&folder_prefix)
                        && n.name.ends_with(".md")
                })
                .map(|n| {
                    let name = n
                        .rel_path
                        .strip_prefix(&folder_prefix)
                        .unwrap_or(&n.rel_path)
                        .strip_suffix(".md")
                        .unwrap_or(&n.rel_path)
                        .to_owned();
                    TemplateEntry {
                        path: n.rel_path.clone(),
                        name,
                    }
                })
                .collect();

            templates.sort_by_key(|a| a.name.to_lowercase());
            Ok(templates)
        })
    })
    .await
}
