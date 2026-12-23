//! Loose-typed accessors over Notion API JSON: titles, block payloads,
//! attachment extraction, and the page-property-to-frontmatter mapping.
//!
//! The API's response shapes are large unions; the importer reads only a
//! handful of keys from each, so every accessor tolerates missing keys and
//! returns empty defaults rather than erroring (per-item failures are
//! reported, not fatal).

use crate::time;
use serde_json::{Value, Value as Json};

/// A block's type name, `None` for partial blocks (re-exported from the
/// client for loose accessors).
pub fn block_type(block: &Json) -> Option<&str> {
    super::client::block_type(block)
}

/// `plain_text` of every item in a rich-text array, joined.
pub fn plain_text(rich: &[Json]) -> String {
    rich.iter()
        .filter_map(|t| t.get("plain_text").and_then(Value::as_str))
        .collect()
}

/// An array field as a slice, or an empty slice when absent or not an array.
pub fn array_of<'a>(value: &'a Json, key: &str) -> &'a [Json] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or(&[])
}

/// A nested object field, or null when absent.
pub fn object_of<'a>(value: &'a Json, key: &str) -> &'a Json {
    value.get(key).unwrap_or(&Json::Null)
}

/// The value itself as an array (table cells are bare arrays).
pub fn entries(value: &Json) -> &[Json] {
    match value {
        Json::Array(items) => items.as_slice(),
        _ => &[],
    }
}

/// A string field, or empty.
pub fn string_of(value: &Json, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Title out of a search/discovery item: a `title` array, or the page's
/// `title`-typed property. Falls back to `default_title`.
pub fn item_title(item: &Json, default_title: &str) -> String {
    let title_array = if !array_of(item, "title").is_empty() {
        Some(array_of(item, "title"))
    } else {
        object_of(item, "properties")
            .as_object()
            .and_then(|props| {
                props.values().find(|prop| {
                    prop.get("type").and_then(Value::as_str) == Some("title")
                        && !array_of(prop, "title").is_empty()
                })
            })
            .map(|prop| array_of(prop, "title"))
    };
    let Some(title_array) = title_array else {
        return default_title.to_string();
    };
    // Discovery items carry `text.content` more often than `plain_text`.
    let title: String = title_array
        .iter()
        .map(|t| {
            t.get("text")
                .and_then(|t| t.get("content"))
                .and_then(Value::as_str)
                .or_else(|| t.get("plain_text").and_then(Value::as_str))
                .unwrap_or_default()
        })
        .collect();
    let title = title.trim().to_string();
    if title.is_empty() {
        default_title.to_string()
    } else {
        title
    }
}

/// The page's title-property text, or `Untitled`.
pub fn page_title(page: &Json) -> String {
    let properties = object_of(page, "properties");
    let Some(props) = properties.as_object() else {
        return "Untitled".to_string();
    };
    for prop in props.values() {
        if prop.get("type").and_then(Value::as_str) == Some("title") {
            let rich = array_of(prop, "title");
            if !rich.is_empty() {
                return plain_text(rich);
            }
        }
    }
    "Untitled".to_string()
}

/// A data source's display name: `name`, or a `title` array.
pub fn data_source_title(data_source: &Json) -> String {
    let named = string_of(data_source, "name");
    if !named.trim().is_empty() {
        return named;
    }
    if !array_of(data_source, "title").is_empty() {
        return item_title(data_source, "Untitled Database");
    }
    "Untitled Database".to_string()
}

/// A database object's title-array name.
pub fn database_title(database: &Json) -> String {
    if !array_of(database, "title").is_empty() {
        return item_title(database, "Untitled Database");
    }
    "Untitled Database".to_string()
}

/// The per-type payload of a block (`block[type]`), when the type matches.
pub fn payload<'a>(block: &'a Json, block_type: &str) -> Option<&'a Json> {
    if block.get("type").and_then(Value::as_str) == Some(block_type) {
        Some(block.get(block_type).unwrap_or(&Json::Null))
    } else {
        None
    }
}

/// Whether a block carries children worth fetching.
pub fn has_children(block: &Json) -> bool {
    block
        .get("has_children")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// A block id, or empty.
pub fn block_id(block: &Json) -> String {
    string_of(block, "id")
}

/// The rich-text array of a block payload (`callout.rich_text` etc.).
pub fn payload_rich_text(payload: &Json) -> &[Json] {
    array_of(payload, "rich_text")
}

/// A block's caption (image/video/file/pdf/bookmark/embed/link_preview).
pub fn caption_of(block: &Json) -> String {
    for key in [
        "image",
        "video",
        "file",
        "pdf",
        "bookmark",
        "link_preview",
        "embed",
    ] {
        if let Some(part) = block.get(key) {
            let caption = array_of(part, "caption");
            if !caption.is_empty() {
                return plain_text(caption);
            }
        }
    }
    String::new()
}

/// One downloadable URL Notion points at (block media, cover, files
/// property entry).
#[derive(Debug, Clone)]
pub struct MediaRef {
    /// `file` = Notion-hosted (presigned), `external` = any URL.
    pub hosted: bool,
    pub url: String,
    pub name: Option<String>,
    /// `name` is a page title: right for the file's stem, but whatever
    /// follows its last dot is not an extension ("Main Node.js").
    pub name_is_title: bool,
    pub created_ms: Option<i64>,
    pub modified_ms: Option<i64>,
}

impl MediaRef {
    pub(crate) fn from_file_entry(entry: &Json, block: Option<&Json>) -> Option<Self> {
        let url = object_of(entry, "file")
            .get("url")
            .and_then(Value::as_str)?;
        let name = string_of(entry, "name");
        Some(Self {
            hosted: true,
            url: url.to_string(),
            name: (!name.is_empty()).then_some(name),
            name_is_title: false,
            created_ms: block.and_then(|b| iso_ms_of(b, "created_time")),
            modified_ms: block.and_then(|b| iso_ms_of(b, "last_edited_time")),
        })
    }

    pub(crate) fn from_external_entry(entry: &Json, block: Option<&Json>) -> Option<Self> {
        let url = object_of(entry, "external")
            .get("url")
            .and_then(Value::as_str)?;
        let name = string_of(entry, "name");
        Some(Self {
            hosted: false,
            url: url.to_string(),
            name: (!name.is_empty()).then_some(name),
            name_is_title: false,
            created_ms: block.and_then(|b| iso_ms_of(b, "created_time")),
            modified_ms: block.and_then(|b| iso_ms_of(b, "last_edited_time")),
        })
    }
}

/// Extract the media a media block (image/video/file/pdf) points at.
pub fn media_of_block(block: &Json) -> Option<MediaRef> {
    let block_type = block.get("type").and_then(Value::as_str)?;
    if !matches!(block_type, "image" | "video" | "file" | "pdf") {
        return None;
    }
    let part = block.get(block_type)?;
    match part.get("type").and_then(Value::as_str) {
        Some("file") => MediaRef::from_file_entry(part, Some(block)),
        Some("external") => MediaRef::from_external_entry(part, Some(block)),
        _ => None,
    }
}

/// A URL field of an object (`external.url` or `file.url`), e.g. a cover.
pub fn url_of(value: &Json) -> Option<String> {
    match value.get("type").and_then(Value::as_str) {
        Some("external") => object_of(value, "external")
            .get("url")
            .and_then(Value::as_str),
        Some("file") => object_of(value, "file").get("url").and_then(Value::as_str),
        _ => None,
    }
    .map(str::to_string)
}

/// Millis for an ISO-8601 field of an object.
pub fn iso_ms_of(value: &Json, key: &str) -> Option<i64> {
    value
        .get(key)
        .and_then(Value::as_str)
        .and_then(time::unix_ms_from_iso8601)
}

/// Notion ISO-8601 date to the note format: date-only strings pass
/// through; datetimes render as `YYYY-MM-DDTHH:MM:SS`, the clock time
/// written in the string. That is the time Notion shows: converting it to
/// UTC by its offset could move it to another day. Failures keep the
/// original string.
pub fn date_to_note_string(date: &str) -> String {
    let trimmed = date.trim();
    if trimmed.len() == 10 && trimmed.as_bytes().get(4) == Some(&b'-') {
        return trimmed.to_string();
    }
    let clock = time::unix_ms_from_iso8601(trimmed)
        .and_then(|_| Some((trimmed.get(..10)?, trimmed.get(11..19)?)));
    match clock {
        // "2024-06-01T09:00:00.000-04:00" -> "2024-06-01T09:00:00"
        Some((day, time)) => format!("{}T{time}", day.replace('/', "-")),
        None => trimmed.to_string(),
    }
}

/// Map one page property to a frontmatter value, `None` to omit it.
/// Follows the reference mapping for every property type the API
/// currently returns (unknown types degrade to their raw string).
pub fn property_to_frontmatter(prop: &Json) -> Option<Json> {
    let prop_type = prop.get("type").and_then(Value::as_str)?;
    match prop_type {
        "number" => prop.get("number").cloned().filter(|v| !v.is_null()),
        "checkbox" => Some(prop.get("checkbox").cloned().unwrap_or(Json::Bool(false))),
        "select" => prop
            .get("select")
            .and_then(|s| s.get("name"))
            .and_then(Value::as_str)
            .map(Json::from),
        "multi_select" => Some(Json::Array(
            array_of(prop, "multi_select")
                .iter()
                .filter_map(|s| s.get("name").and_then(Value::as_str))
                .map(Json::from)
                .collect(),
        )),
        "status" => object_of(prop, "status")
            .get("name")
            .and_then(Value::as_str)
            .map(Json::from),
        "date" => {
            let date = object_of(prop, "date");
            if date.is_null() {
                return None;
            }
            let start = string_of(date, "start");
            if start.is_empty() {
                return None;
            }
            let start = date_to_note_string(&start);
            let end = string_of(date, "end");
            if end.is_empty() {
                Some(Json::from(start))
            } else {
                Some(Json::from(format!(
                    "{} to {}",
                    start,
                    date_to_note_string(&end)
                )))
            }
        }
        "email" => prop.get("email").cloned().filter(|v| !v.is_null()),
        "url" => prop.get("url").cloned().filter(|v| !v.is_null()),
        "phone_number" => prop.get("phone_number").cloned().filter(|v| !v.is_null()),
        "rich_text" => Some(Json::from(plain_text(array_of(prop, "rich_text")))),
        "people" => Some(Json::Array(
            array_of(prop, "people")
                .iter()
                .map(person_display_name)
                .collect(),
        )),
        "files" => Some(Json::Array(
            array_of(prop, "files")
                .iter()
                .filter_map(|f| {
                    url_of(f).or_else(|| MediaRef::from_file_entry(f, None).map(|m| m.url))
                })
                .map(Json::from)
                .collect(),
        )),
        "formula" => {
            let formula = object_of(prop, "formula");
            if formula.is_null() {
                return None;
            }
            match formula.get("type").and_then(Value::as_str) {
                Some("string") => formula.get("string").cloned().filter(|v| !v.is_null()),
                Some("number") => formula.get("number").cloned().filter(|v| !v.is_null()),
                Some("boolean") => formula.get("boolean").cloned().filter(|v| !v.is_null()),
                Some("date") => object_of(formula, "date")
                    .get("start")
                    .and_then(Value::as_str)
                    .map(Json::from),
                _ => None,
            }
        }
        "relation" => Some(Json::Array(
            array_of(prop, "relation")
                .iter()
                .filter_map(|r| r.get("id").and_then(Value::as_str))
                .map(Json::from)
                .collect(),
        )),
        // Rollups are computed in the imported database view, not stored.
        "rollup" => None,
        "created_time" => prop
            .get("created_time")
            .and_then(Value::as_str)
            .map(|s| Json::from(date_to_note_string(s))),
        "created_by" => prop.get("created_by").map(person_display_name),
        "last_edited_time" => prop
            .get("last_edited_time")
            .and_then(Value::as_str)
            .map(|s| Json::from(date_to_note_string(s))),
        "last_edited_by" => prop.get("last_edited_by").map(person_display_name),
        "unique_id" => {
            let unique = object_of(prop, "unique_id");
            let prefix = string_of(unique, "prefix");
            if prefix.is_empty() {
                unique.get("number").cloned().filter(|v| !v.is_null())
            } else {
                Some(Json::from(format!(
                    "{prefix}-{}",
                    unique.get("number").and_then(Value::as_i64).unwrap_or(0)
                )))
            }
        }
        "verification" => object_of(prop, "verification")
            .get("state")
            .and_then(Value::as_str)
            .map(Json::from),
        // Buttons are UI, not data.
        "button" => None,
        "place" => {
            let place = object_of(prop, "place");
            match (place.get("lat"), place.get("lon")) {
                (Some(lat), Some(lon)) if !lat.is_null() && !lon.is_null() => {
                    Some(Json::Array(vec![
                        Json::from(lat.to_string()),
                        Json::from(lon.to_string()),
                    ]))
                }
                _ => None,
            }
        }
        other => {
            let raw = prop.get(other).cloned().unwrap_or(Json::Null);
            match raw {
                Json::Null => Some(Json::from(String::new())),
                Json::String(s) => Some(Json::from(s)),
                Json::Number(n) => Some(Json::from(n.to_string())),
                Json::Bool(b) => Some(Json::from(b.to_string())),
                _ => Some(Json::from(String::new())),
            }
        }
    }
}

/// A user object's display name: name, then email, then id.
pub fn person_display_name(user: &Json) -> Json {
    if let Some(name) = user
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Json::from(name);
    }
    if user.get("type").and_then(Value::as_str) == Some("person") {
        if let Some(email) = object_of(user, "person")
            .get("email")
            .and_then(Value::as_str)
        {
            return Json::from(email);
        }
    }
    Json::from(string_of(user, "id"))
}

/// Strip dashes and lowercase a Notion id, for identity comparisons.
pub fn bare_id(id: &str) -> String {
    id.replace('-', "").to_ascii_lowercase()
}
