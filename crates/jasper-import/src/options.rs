//! Options controlling an import run.

use serde::{Deserialize, Serialize};

/// What to do when a note already exists at the destination path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DuplicateHandling {
    /// Write a `note 1.md` style sibling when the target name is taken.
    #[default]
    CreateCopy,
    /// Leave the existing file untouched; the source item is skipped.
    Skip,
    /// Overwrite the existing file's content.
    Update,
}

/// Import settings shared by every format. Format-specific knobs
/// (API tokens, per-format toggles) live in [`format_options`] keyed by
/// the format id, so the options struct stays serializable end-to-end
/// across the FFI boundary.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImportOptions {
    /// Vault-relative destination folder for imported notes. When empty,
    /// importers use their own default folder (`Evernote`, `Bear`, ...);
    /// otherwise this folder is used as is, with no default appended.
    #[serde(default)]
    pub output_folder: String,

    /// How existing destination notes are treated.
    #[serde(default)]
    pub duplicates: DuplicateHandling,

    /// Optional note-template string (`{{title}}`, `{{created}}`,
    /// `{{content}}`, and source variables) rendered around each note body.
    #[serde(default)]
    pub note_template: Option<String>,

    /// Optional title template used to derive note names from source data.
    #[serde(default)]
    pub title_template: Option<String>,

    /// Where attachments go. Meaning is per format (see
    /// [`crate::options_spec::SharedSupport::attachments_subfolder`] for
    /// which formats read it): Apple Notes, Bear and HTML put it under the
    /// output folder; Logseq, Samsung Notes and Notion treat it as a
    /// vault path. Unset means the format's default location.
    #[serde(default)]
    pub attachments_subfolder: Option<String>,

    /// Format-specific options; each importer reads and validates its own
    /// keys (e.g. `{"notionApi": {"token": "..."}}`).
    #[serde(default)]
    pub format_options: serde_json::Map<String, serde_json::Value>,
}

impl ImportOptions {
    /// Read a format-specific option map, returning `{}` when absent.
    pub fn options_for(&self, key: &str) -> serde_json::Map<String, serde_json::Value> {
        match self.format_options.get(key) {
            Some(serde_json::Value::Object(map)) => map.clone(),
            _ => serde_json::Map::new(),
        }
    }

    /// Read a string option from a format-specific map.
    pub fn string_option(
        map: &serde_json::Map<String, serde_json::Value>,
        key: &str,
    ) -> Option<String> {
        map.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
    }

    /// Read a boolean option from a format-specific map with a default.
    pub fn bool_option(
        map: &serde_json::Map<String, serde_json::Value>,
        key: &str,
        default: bool,
    ) -> bool {
        map.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
    }
}
