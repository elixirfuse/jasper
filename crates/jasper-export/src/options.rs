//! Options controlling an export run.

use serde::{Deserialize, Serialize};

/// Which vault notes are included in an export.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "kebab-case")]
pub enum ExportScope {
    /// Export a single vault-relative note path (e.g. `"Folder/Note.md"`).
    SingleNote(String),
    /// Export all notes under a vault-relative folder prefix (e.g. `"Projects"`).
    Folder(String),
    /// Export an explicit list of vault-relative note paths.
    Notes(Vec<String>),
    /// Export the entire vault.
    #[default]
    Vault,
}

/// How `[[wikilinks]]` and `![[embeds]]` are formatted on export.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WikilinkMode {
    /// Rewrite `[[Target|Alias]]` and `![[img.png]]` to standard relative Markdown links.
    #[default]
    StandardMarkdown,
    /// Preserve `[[wikilinks]]` and `![[embeds]]` verbatim.
    KeepWikilinks,
    /// Render wikilinks as plain text (alias or target name) while keeping attachment embeds.
    PlainText,
}

/// Whether YAML frontmatter blocks are preserved or stripped from exported notes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FrontmatterMode {
    #[default]
    Keep,
    Strip,
}

fn default_true() -> bool {
    true
}

/// Options shared across export formats.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportOptions {
    #[serde(default)]
    pub scope: ExportScope,

    #[serde(default, alias = "wikilinkMode")]
    pub wikilink_mode: WikilinkMode,

    #[serde(default, alias = "frontmatterMode")]
    pub frontmatter_mode: FrontmatterMode,

    #[serde(default = "default_true", alias = "includeAttachments")]
    pub include_attachments: bool,

    #[serde(default, alias = "flattenFolders")]
    pub flatten_folders: bool,

    #[serde(default, alias = "titleAsH1")]
    pub title_as_h1: bool,

    #[serde(default, alias = "attachmentsFolder")]
    pub attachments_folder: Option<String>,

    #[serde(default, alias = "formatOptions")]
    pub format_options: serde_json::Map<String, serde_json::Value>,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            scope: ExportScope::Vault,
            wikilink_mode: WikilinkMode::StandardMarkdown,
            frontmatter_mode: FrontmatterMode::Keep,
            include_attachments: true,
            flatten_folders: false,
            title_as_h1: false,
            attachments_folder: None,
            format_options: serde_json::Map::new(),
        }
    }
}

impl ExportOptions {
    pub fn options_for(&self, key: &str) -> serde_json::Map<String, serde_json::Value> {
        match self.format_options.get(key) {
            Some(serde_json::Value::Object(map)) => map.clone(),
            _ => serde_json::Map::new(),
        }
    }

    pub fn bool_option(
        map: &serde_json::Map<String, serde_json::Value>,
        key: &str,
        default: bool,
    ) -> bool {
        map.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
    }

    pub fn string_option(
        map: &serde_json::Map<String, serde_json::Value>,
        key: &str,
    ) -> Option<String> {
        map.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
    }
}
