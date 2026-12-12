//! Declarative description of each format's options, for hosts that build
//! an options UI and validate user input before a run.
//!
//! The importers still parse their own `format_options` map (see each
//! format module); this table is the host-facing contract. A test below
//! checks every declared key appears as a literal in the module that reads
//! it, so a renamed key cannot silently drift from the UI.

use serde::Serialize;
use serde_json::{Map, Value};

use crate::formats::FormatId;

/// Longest string a host may pass for any text option.
pub const MAX_TEXT_OPTION_LEN: usize = 4096;

/// The value shape of one option.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum OptionKind {
    /// A checkbox.
    Bool { default: bool },
    /// Free text (length-capped at [`MAX_TEXT_OPTION_LEN`]).
    Text { default: &'static str },
    /// One of a fixed set of strings.
    Choice {
        values: &'static [&'static str],
        default: &'static str,
    },
    /// A finite number no smaller than `min`.
    Number { default: f64, min: f64 },
}

/// One option a format reads from its `format_options` map. A dotted key
/// (`nestedTags.separatorInEN`) names a field of a nested object.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct OptionSpec {
    pub key: &'static str,
    #[serde(flatten)]
    pub kind: OptionKind,
}

/// Which of the shared [`crate::ImportOptions`] fields a format honors.
/// `output_folder` and `duplicates` are honored by every format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedSupport {
    pub note_template: bool,
    pub title_template: bool,
    pub attachments_subfolder: bool,
}

/// How a host may pick the source for a format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PickKind {
    File,
    Folder,
}

/// Everything a host needs to offer one format.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatSpec {
    /// Key under `format_options` the importer reads. Not always the
    /// format id (Evernote reads `evernote`, Keep reads `keep`).
    pub options_key: &'static str,
    pub options: &'static [OptionSpec],
    pub shared: SharedSupport,
    /// Empty for API formats, which read no local source.
    pub picks: &'static [PickKind],
    /// The host must supply `format_options[options_key]["token"]`.
    pub requires_token: bool,
}

// Macros, not const fns: a struct literal inside `&[...]` is promoted to
// `'static`, a const fn call is not.
macro_rules! b {
    ($key:literal, $default:literal) => {
        OptionSpec {
            key: $key,
            kind: OptionKind::Bool { default: $default },
        }
    };
}

macro_rules! t {
    ($key:literal, $default:literal) => {
        OptionSpec {
            key: $key,
            kind: OptionKind::Text { default: $default },
        }
    };
}

const NOTE: SharedSupport = SharedSupport {
    note_template: true,
    title_template: false,
    attachments_subfolder: false,
};
const NOTE_ATTACH: SharedSupport = SharedSupport {
    note_template: true,
    title_template: false,
    attachments_subfolder: true,
};
const ALL_SHARED: SharedSupport = SharedSupport {
    note_template: true,
    title_template: true,
    attachments_subfolder: true,
};
const NOTE_TITLE: SharedSupport = SharedSupport {
    note_template: true,
    title_template: true,
    attachments_subfolder: false,
};

const FILE_OR_FOLDER: &[PickKind] = &[PickKind::File, PickKind::Folder];
const FOLDER_ONLY: &[PickKind] = &[PickKind::Folder];
const NO_SOURCE: &[PickKind] = &[];

const fn local(
    options_key: &'static str,
    options: &'static [OptionSpec],
    shared: SharedSupport,
    picks: &'static [PickKind],
) -> FormatSpec {
    FormatSpec {
        options_key,
        options,
        shared,
        picks,
        requires_token: false,
    }
}

/// The host-facing spec for a format.
pub fn spec_for(id: FormatId) -> FormatSpec {
    match id {
        FormatId::AirtableApi => FormatSpec {
            options_key: "airtable",
            options: &[
                t!("baseId", ""),
                b!("download_attachments", true),
                b!("record_id", false),
                b!("views", false),
                b!("table_formulas", true),
            ],
            shared: NOTE,
            picks: NO_SOURCE,
            requires_token: true,
        },
        FormatId::AppleJournal => local(
            "apple-journal",
            &[b!("frontMatterEnabled", true)],
            NOTE,
            FILE_OR_FOLDER,
        ),
        // Folder only: the WAL file (recent edits) and the Media tree sit
        // beside NoteStore.sqlite and are lost when only the database is
        // picked.
        FormatId::AppleNotes => local(
            "apple-notes",
            &[
                b!("omitFirstLine", true),
                b!("includeHandwriting", false),
                b!("strictLineBreaks", false),
                b!("saveSourceId", true),
            ],
            ALL_SHARED,
            FOLDER_ONLY,
        ),
        FormatId::Bear => local(
            "bear",
            &[
                b!("flattenTags", false),
                b!("tagsAsProperties", false),
                b!("saveSourceId", true),
            ],
            NOTE_ATTACH,
            FILE_OR_FOLDER,
        ),
        FormatId::Csv => local(
            "csv",
            &[b!("hasHeaderRow", true), t!("locationTemplate", "")],
            NOTE_TITLE,
            FILE_OR_FOLDER,
        ),
        FormatId::EvernoteEnex => local(
            "evernote",
            &[
                b!("skipWebClips", false),
                t!("taskTag", ""),
                t!("nestedTags.separatorInEN", "_"),
                t!("nestedTags.replaceSeparatorWith", "/"),
                t!("nestedTags.replaceSpaceWith", "-"),
            ],
            NOTE,
            FILE_OR_FOLDER,
        ),
        FormatId::Html => local(
            "html",
            &[
                b!("extractMainContent", true),
                b!("saveSourceId", false),
                OptionSpec {
                    key: "attachmentSizeLimit",
                    kind: OptionKind::Number {
                        default: 0.0,
                        min: 0.0,
                    },
                },
            ],
            NOTE_ATTACH,
            FILE_OR_FOLDER,
        ),
        FormatId::KeepJson => local(
            "keep",
            &[b!("importArchived", false), b!("importTrashed", false)],
            NOTE,
            FILE_OR_FOLDER,
        ),
        // Folder only: the importer needs exactly one graph folder.
        FormatId::Logseq => local(
            "logseq",
            &[
                b!("useDailyNotes", true),
                b!("flattenOutlines", false),
                b!("queries", true),
                b!("flashcards", true),
                b!("timeTracking", false),
            ],
            NOTE_ATTACH,
            FOLDER_ONLY,
        ),
        FormatId::MarkdownFolder => local(
            "markdown",
            &[
                b!("standardizeFormatting", true),
                b!("tagsAsProperties", false),
                b!("useTab", false),
            ],
            NOTE,
            FILE_OR_FOLDER,
        ),
        FormatId::Notion => local(
            "notion",
            &[
                b!("parentsInSubfolders", true),
                b!("singleLineBreaks", false),
                b!("saveSourceId", true),
            ],
            NOTE_ATTACH,
            FILE_OR_FOLDER,
        ),
        FormatId::NotionApi => FormatSpec {
            options_key: "notion-api",
            options: &[
                t!("root_page_id", ""),
                b!("download_external_attachments", false),
                b!("single_line_breaks", false),
                OptionSpec {
                    key: "formula_strategy",
                    kind: OptionKind::Choice {
                        values: &["hybrid", "static"],
                        default: "hybrid",
                    },
                },
                t!("cover_property", "cover"),
                t!("database_property", "base"),
                b!("kanban", false),
                b!("import_linked_databases", false),
            ],
            shared: NOTE_ATTACH,
            picks: NO_SOURCE,
            requires_token: true,
        },
        FormatId::OneNoteFile => local("onenote-file", &[], NOTE, FILE_OR_FOLDER),
        FormatId::OneNote => FormatSpec {
            options_key: "onenote",
            options: &[b!("import_incompatible_attachments", false)],
            shared: NOTE,
            picks: NO_SOURCE,
            requires_token: true,
        },
        FormatId::RoamJson => local(
            "roam-json",
            &[
                t!("dnpFormat", "YYYY-MM-DD"),
                b!("deOutline", true),
                b!("embedBlockReferences", true),
                b!("dropUnresolvedReferences", false),
                b!("keepAttributesInOutline", false),
                b!("dropQueries", false),
                b!("tagsAsLinks", false),
            ],
            NOTE,
            FILE_OR_FOLDER,
        ),
        FormatId::SamsungNotes => local("samsung-notes", &[], ALL_SHARED, FILE_OR_FOLDER),
        FormatId::Textbundle => local("textbundle", &[], NOTE, FILE_OR_FOLDER),
        FormatId::Tomboy => local(
            "tomboy",
            &[
                b!("todo", true),
                OptionSpec {
                    key: "keepTitle",
                    kind: OptionKind::Choice {
                        values: &["auto", "yes", "no"],
                        default: "auto",
                    },
                },
                b!("saveSourceId", true),
            ],
            NOTE,
            FILE_OR_FOLDER,
        ),
    }
}

/// Validate a flat, host-supplied option map against the format's spec
/// and return the nested map to store under
/// `format_options[spec.options_key]`. Unknown keys, wrong types, text
/// over [`MAX_TEXT_OPTION_LEN`], choices outside the set and non-finite or
/// too-small numbers are rejected with a message naming the key.
pub fn validate_format_options(
    id: FormatId,
    input: &Map<String, Value>,
) -> std::result::Result<Map<String, Value>, String> {
    let spec = spec_for(id);
    let mut out = Map::new();
    for (key, value) in input {
        let Some(opt) = spec.options.iter().find(|o| o.key == key) else {
            return Err(format!("unknown option for {}: {key}", id.id()));
        };
        let ok = match (&opt.kind, value) {
            (OptionKind::Bool { .. }, Value::Bool(_)) => true,
            (OptionKind::Text { .. }, Value::String(s)) => s.len() <= MAX_TEXT_OPTION_LEN,
            (OptionKind::Choice { values, .. }, Value::String(s)) => values.contains(&s.as_str()),
            (OptionKind::Number { min, .. }, Value::Number(n)) => {
                n.as_f64().is_some_and(|f| f.is_finite() && f >= *min)
            }
            _ => false,
        };
        if !ok {
            return Err(format!("invalid value for option {key}"));
        }
        insert_dotted(&mut out, key, value.clone());
    }
    Ok(out)
}

fn insert_dotted(map: &mut Map<String, Value>, key: &str, value: Value) {
    match key.split_once('.') {
        None => {
            map.insert(key.to_string(), value);
        }
        Some((head, rest)) => {
            let child = map
                .entry(head.to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(inner) = child {
                insert_dotted(inner, rest, value);
            }
        }
    }
}

#[cfg(test)]
#[path = "options_spec_tests.rs"]
mod tests;
