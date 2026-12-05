//! Google Keep note model (port of `keep/models.ts`).
//!
//! Loose extraction mirroring the reference's structural typing: fields of
//! the wrong shape are treated as absent rather than failing the note.

use serde_json::Value;

// ---------------------------------------------------------------------------
// Model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct KeepListItem {
    pub text: Option<String>,
    pub text_html: Option<String>,
    pub is_checked: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct KeepAttachment {
    pub file_path: String,
    pub mimetype: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct KeepLabel {
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct KeepTask {
    pub id: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct KeepAnnotation {
    pub description: Option<String>,
    pub source: Option<String>,
    pub title: Option<String>,
    pub url: Option<String>,
}

/// The subset of a Takeout note the conversion reads. `sharees` and the raw
/// annotation values stay untyped because they only flow into template
/// variables verbatim.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeepJson {
    pub created_timestamp_usec: f64,
    pub user_edited_timestamp_usec: f64,
    pub is_archived: Option<bool>,
    pub is_pinned: Option<bool>,
    pub is_trashed: Option<bool>,
    pub title: Option<String>,
    pub text_content: Option<String>,
    pub text_content_html: Option<String>,
    pub list_content: Option<Vec<KeepListItem>>,
    pub attachments: Option<Vec<KeepAttachment>>,
    pub color: Option<String>,
    pub labels: Option<Vec<KeepLabel>>,
    pub sharees: Option<Value>,
    pub tasks: Option<Vec<KeepTask>>,
    pub annotations: Option<Vec<KeepAnnotation>>,
    pub annotations_raw: Option<Value>,
}

fn opt_string(value: &Value, key: &str) -> Option<String> {
    value.get(key)?.as_str().map(str::to_string)
}

fn opt_bool(value: &Value, key: &str) -> Option<bool> {
    value.get(key)?.as_bool()
}

fn opt_array<'a>(value: &'a Value, key: &str) -> Option<&'a Vec<Value>> {
    value.get(key)?.as_array()
}

/// Loose extraction mirroring the reference's structural typing: fields of
/// the wrong shape are treated as absent rather than failing the note.
pub(crate) fn parse_keep_json(value: &Value) -> KeepJson {
    let note = KeepJson {
        created_timestamp_usec: value
            .get("createdTimestampUsec")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        user_edited_timestamp_usec: value
            .get("userEditedTimestampUsec")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        is_archived: opt_bool(value, "isArchived"),
        is_pinned: opt_bool(value, "isPinned"),
        is_trashed: opt_bool(value, "isTrashed"),
        title: opt_string(value, "title"),
        text_content: opt_string(value, "textContent"),
        text_content_html: opt_string(value, "textContentHtml"),
        list_content: opt_array(value, "listContent").map(|items| {
            items
                .iter()
                .map(|item| KeepListItem {
                    text: opt_string(item, "text"),
                    text_html: opt_string(item, "textHtml"),
                    is_checked: opt_bool(item, "isChecked").unwrap_or(false),
                })
                .collect()
        }),
        attachments: opt_array(value, "attachments").map(|items| {
            items
                .iter()
                .map(|item| KeepAttachment {
                    file_path: opt_string(item, "filePath").unwrap_or_default(),
                    mimetype: opt_string(item, "mimetype").unwrap_or_default(),
                })
                .collect()
        }),
        color: opt_string(value, "color"),
        labels: opt_array(value, "labels").map(|items| {
            items
                .iter()
                .map(|item| KeepLabel {
                    name: opt_string(item, "name").unwrap_or_default(),
                })
                .collect()
        }),
        sharees: value.get("sharees").cloned(),
        tasks: opt_array(value, "tasks").map(|items| {
            items
                .iter()
                .map(|item| KeepTask {
                    id: opt_string(item, "id").unwrap_or_default(),
                })
                .collect()
        }),
        annotations: opt_array(value, "annotations").map(|items| {
            items
                .iter()
                .map(|item| KeepAnnotation {
                    description: opt_string(item, "description"),
                    source: opt_string(item, "source"),
                    title: opt_string(item, "title"),
                    url: opt_string(item, "url"),
                })
                .collect()
        }),
        annotations_raw: value.get("annotations").cloned(),
    };
    note
}

fn is_finite_number(value: Option<&Value>) -> bool {
    value
        .and_then(|v| v.as_f64())
        .map(|n| n.is_finite())
        .unwrap_or(false)
}

/// A Takeout file without both positive-ish timestamps is not a Keep note.
pub(crate) fn has_valid_keep_timestamps(value: &Value) -> bool {
    if !value.is_object() {
        return false;
    }
    is_finite_number(value.get("createdTimestampUsec"))
        && value
            .get("createdTimestampUsec")
            .and_then(|v| v.as_f64())
            .map(|created| created > 0.0)
            .unwrap_or(false)
        && is_finite_number(value.get("userEditedTimestampUsec"))
        && value
            .get("userEditedTimestampUsec")
            .and_then(|v| v.as_f64())
            .map(|edited| edited >= 0.0)
            .unwrap_or(false)
}
