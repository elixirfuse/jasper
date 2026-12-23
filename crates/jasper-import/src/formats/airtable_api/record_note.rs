//! Record to note conversion (port of `record-note.ts`): the frontmatter a
//! record's note carries, its template variables, and the title it files
//! under.

use super::attachments::{
    format_attachments_for_body, format_attachments_for_yaml, AttachmentResult,
};
use super::fields::{convert_field_value, string_coerce};
use super::model::{Attachment, Record};
use crate::time::{unix_ms_from_iso8601, FileTimes};
use crate::util::{sanitize_file_name, serialize_front_matter};
use serde_json::{Map, Value as Json};
use std::collections::{BTreeMap, BTreeSet};

/// The property a record note is recognised by when hosts persist source
/// ids (`record-id` writes it into the frontmatter; the reference's default
/// flow leaves it off, matching the importer's own calls).
pub const RECORD_ID_PROPERTY: &str = "airtable-id";

/// The times to write onto a record's note: ctime only.
///
/// Airtable reports when a record was created and nothing about when it
/// last changed, and a modification time that is wrong about a record
/// having changed is worse than none, so an import writes none.
pub fn record_timestamps(record: &Record) -> FileTimes {
    let created = record
        .created_time
        .as_deref()
        .and_then(unix_ms_from_iso8601);
    FileTimes {
        created_ms: created,
        modified_ms: None,
    }
}

/// A display string for one cell value (`extractStringValue`).
pub fn extract_string_value(value: &Json) -> String {
    match value {
        Json::Null => String::new(),
        // Barcode-style objects read their text; other objects keep their
        // JSON form.
        Json::Object(obj) => match obj.get("text") {
            Some(text) => string_coerce(text),
            None => value.to_string(),
        },
        Json::Array(items) => items
            .iter()
            .map(string_coerce)
            .collect::<Vec<_>>()
            .join(", "),
        other => string_coerce(other),
    }
}

/// Whether a record has no value in any field, and so becomes no note.
pub fn is_empty_record(record: &Record) -> bool {
    !record.fields.values().any(|value| {
        if value.is_null() {
            return false;
        }
        if let Json::String(s) = value {
            return !s.trim().is_empty();
        }
        if let Json::Object(obj) = value {
            // AI-text style state objects: a generated value counts, other
            // states do not.
            if let Some(state) = obj.get("state").and_then(Json::as_str) {
                if state != "generated" {
                    return false;
                }
                let has_value = obj.get("value").map(|v| !v.is_null()).unwrap_or(false);
                if !has_value {
                    return false;
                }
            }
        }
        if let Json::Array(items) = value {
            return !items.is_empty();
        }
        true
    })
}

/// A record's note title: its primary field's value, or the default when
/// that is empty.
pub fn record_title(record: &Record, primary_field_name: &str) -> String {
    let title = record
        .fields
        .get(primary_field_name)
        .map(extract_string_value)
        .unwrap_or_default();
    if title.trim().is_empty() {
        "Untitled Record".to_string()
    } else {
        title
    }
}

/// One field that gets a frontmatter property, with the property name it is
/// written under.
#[derive(Debug, Clone)]
pub struct FrontMatterField {
    pub field_name: String,
    pub property_name: String,
}

/// The fields of one table that get a frontmatter property: every
/// configured field except the primary (the title) and the view property,
/// in schema order.
pub fn front_matter_fields_for_table(
    fields: &[super::model::FieldSchema],
    primary_field_name: &str,
    property_names: &BTreeMap<String, String>,
    property_values: &BTreeMap<String, String>,
    view_property_name: &str,
) -> Vec<FrontMatterField> {
    let mut out = Vec::new();
    for field in fields {
        if field.name == primary_field_name {
            continue;
        }
        let Some(configured) = property_names.get(&field.name) else {
            continue;
        };
        if configured.trim().is_empty() {
            continue;
        }
        if configured.to_lowercase() == view_property_name.to_lowercase() {
            continue;
        }
        if property_values
            .get(&field.name)
            .map(|v| v.is_empty())
            .unwrap_or(true)
        {
            continue;
        }
        out.push(FrontMatterField {
            field_name: field.name.clone(),
            property_name: sanitize_property_name(configured),
        });
    }
    out
}

/// The default property configuration: every field becomes a property under
/// its sanitized name with a `{{Field}}` value expression. A field named
/// like a property the importer writes itself (`reserved`, any case) gets a
/// free name (`base 1`), so neither value replaces the other.
pub fn default_property_config(
    fields: impl Iterator<Item = super::model::FieldSchema>,
    reserved: &[&str],
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let fields: Vec<_> = fields.collect();
    let reserved: BTreeSet<String> = reserved.iter().map(|name| name.to_lowercase()).collect();
    let mut taken = reserved.clone();
    taken.extend(
        fields
            .iter()
            .map(|field| sanitize_property_name(&field.name).to_lowercase()),
    );
    let mut property_names = BTreeMap::new();
    let mut property_values = BTreeMap::new();
    for field in fields {
        let mut sanitized = sanitize_property_name(&field.name);
        if reserved.contains(&sanitized.to_lowercase()) {
            let free = (1..)
                .map(|n| format!("{sanitized} {n}"))
                .find(|name| !taken.contains(&name.to_lowercase()));
            sanitized = free.unwrap_or(sanitized);
            taken.insert(sanitized.to_lowercase());
        }
        property_names.insert(field.name.clone(), sanitized);
        property_values.insert(field.name.clone(), format!("{{{{{}}}}}", field.name));
    }
    (property_names, property_values)
}

/// Property names are embedded in quoted `note["..."]` expressions.
pub fn sanitize_property_name(name: &str) -> String {
    name.replace(['"', '\\'], "")
}

/// Inputs for building one record's note.
pub struct RecordNoteContext<'a> {
    pub fields: &'a [super::model::FieldSchema],
    pub primary_field_name: &'a str,
    /// View tokens this record belongs to, already sanitized.
    pub view_references: Vec<String>,
    pub view_property_name: &'a str,
    /// Fields the table's `.base` file computes.
    pub formula_field_names: &'a BTreeSet<String>,
    pub front_matter_fields: &'a [FrontMatterField],
    /// Write the record id into the frontmatter (off by default).
    pub record_id: bool,
    /// Resolve a linked record id to link text (`path` or `basename`) for
    /// records planned in this run; `None` when there is no such note.
    pub resolve_record_link: &'a dyn Fn(&str) -> Option<String>,
    /// Title of a linked record that was not planned (a table the run did
    /// not import), read from the linked table's primary field.
    pub external_record_title: &'a dyn Fn(&str) -> Option<String>,
    /// Download/place one attachment field's attachments, producing the
    /// results both renderings (body and YAML) reference.
    pub resolve_attachments: &'a mut dyn FnMut(&[Attachment]) -> Vec<AttachmentResult>,
}

/// Build one record's note: frontmatter plus (optionally) a rendered body,
/// and the template variables the note was rendered from.
#[allow(dead_code)] // template data exposed for host-side previews
pub struct BuiltRecordNote {
    pub content: String,
    pub template_variables: BTreeMap<String, String>,
}

pub fn build_record_note(
    record: &Record,
    record_ctx: RecordNoteContext<'_>,
    body_template: Option<&str>,
) -> BuiltRecordNote {
    let mut template_variables: BTreeMap<String, String> = BTreeMap::new();
    let mut converted_cache: BTreeMap<String, Json> = BTreeMap::new();
    let mut attachment_field_names: BTreeSet<String> = BTreeSet::new();
    let mut attachment_results: BTreeMap<String, Vec<AttachmentResult>> = BTreeMap::new();

    for field in record_ctx.fields {
        let Some(field_value) = record.fields.get(&field.name) else {
            template_variables.insert(field.name.clone(), String::new());
            continue;
        };
        if field_value.is_null() {
            template_variables.insert(field.name.clone(), String::new());
            continue;
        }

        if field.kind == "multipleRecordLinks" {
            if let Json::Array(ids) = field_value {
                let links: Vec<String> = ids
                    .iter()
                    .map(|id| {
                        let id_str = match id {
                            Json::String(s) => s.clone(),
                            other => other
                                .get("id")
                                .and_then(Json::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        };
                        if let Some(target) = (record_ctx.resolve_record_link)(&id_str) {
                            return format!("[[{target}]]");
                        }
                        match (record_ctx.external_record_title)(&id_str) {
                            Some(title) => sanitize_file_name(&title, ""),
                            None => format!("Unknown record {id_str}"),
                        }
                    })
                    .collect();
                converted_cache.insert(
                    field.name.clone(),
                    Json::Array(links.iter().map(|l| Json::String(l.clone())).collect()),
                );
                template_variables.insert(field.name.clone(), links.join(", "));
                continue;
            }
        }

        if field.kind == "multipleAttachments" {
            if let Json::Array(items) = field_value {
                let attachments: Vec<Attachment> =
                    items.iter().filter_map(Attachment::from_json).collect();
                let downloaded = (record_ctx.resolve_attachments)(&attachments);
                attachment_field_names.insert(field.name.clone());
                template_variables.insert(
                    field.name.clone(),
                    format_attachments_for_body(&downloaded).join("\n"),
                );
                converted_cache.insert(
                    field.name.clone(),
                    Json::Array(
                        downloaded
                            .iter()
                            .map(|r| Json::String(r.yaml_value()))
                            .collect(),
                    ),
                );
                attachment_results.insert(field.name.clone(), downloaded);
                continue;
            }
        }

        let converted = convert_field_value(
            field_value,
            field,
            record_ctx.formula_field_names.contains(&field.name),
        );
        if let Some(value) = &converted {
            converted_cache.insert(field.name.clone(), value.clone());
        }

        // Template data keeps Airtable's raw value when the .base file
        // recomputes the field, so the template can still reach it.
        let template_value = match (
            &converted,
            record_ctx.formula_field_names.contains(&field.name),
        ) {
            (None, true) => field_value.clone(),
            (Some(value), _) => value.clone(),
            (None, false) => Json::Null,
        };
        template_variables.insert(field.name.clone(), render_template_string(&template_value));
    }

    let mut frontmatter = Map::new();
    if record_ctx.record_id {
        frontmatter.insert(
            RECORD_ID_PROPERTY.to_string(),
            Json::String(record.id.clone()),
        );
    }

    let title = record_title(record, record_ctx.primary_field_name);
    let sanitized_title = sanitize_file_name(&title, "");
    let alias = if title == sanitized_title {
        None
    } else {
        Some(title.clone())
    };

    if !record_ctx.view_references.is_empty() {
        frontmatter.insert(
            record_ctx.view_property_name.to_string(),
            Json::Array(
                record_ctx
                    .view_references
                    .iter()
                    .map(|v| Json::String(v.clone()))
                    .collect(),
            ),
        );
    }

    for entry in record_ctx.front_matter_fields {
        let Some(converted_value) = converted_cache.get(&entry.field_name) else {
            continue;
        };
        if converted_value.is_null() {
            continue;
        }
        if converted_value == &Json::String(String::new()) {
            continue;
        }

        let property_value = if attachment_field_names.contains(&entry.field_name) {
            let results = attachment_results
                .get(&entry.field_name)
                .cloned()
                .unwrap_or_default();
            Json::Array(
                format_attachments_for_yaml(&results)
                    .into_iter()
                    .map(Json::String)
                    .collect(),
            )
        } else {
            converted_value.clone()
        };

        // Complex objects have no frontmatter form; skip them. (No stderr
        // print: a library must not leak record data to the host's stderr.)
        if matches!(&property_value, Json::Object(_)) {
            continue;
        }

        frontmatter.insert(entry.property_name.clone(), property_value);
    }

    if let Some(alias) = alias {
        frontmatter.insert(
            "aliases".to_string(),
            Json::Array(vec![Json::String(alias)]),
        );
    }

    let body = match body_template.map(str::trim) {
        Some(t) if !t.is_empty() => crate::template::apply_template(t, &template_variables),
        _ => String::new(),
    };

    BuiltRecordNote {
        content: format!("{}{}", serialize_front_matter(&frontmatter), body)
            .trim()
            .to_string(),
        template_variables,
    }
}

/// The string form of a converted value for template data.
fn render_template_string(value: &Json) -> String {
    match value {
        Json::Null => String::new(),
        Json::String(s) => s.clone(),
        Json::Array(items) => items
            .iter()
            .map(|item| match item {
                Json::String(s) => s.clone(),
                other => string_coerce(other),
            })
            .collect::<Vec<_>>()
            .join(", "),
        other => string_coerce(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::airtable_api::model::FieldSchema;
    use crate::time::unix_ms_from_iso8601;
    use serde_json::json;

    fn record(id: &str, created: &str, fields: Json) -> Record {
        Record {
            id: id.into(),
            fields: fields.as_object().cloned().unwrap_or_default(),
            created_time: Some(created.into()),
        }
    }

    fn schema_field(id: &str, name: &str, kind: &str) -> FieldSchema {
        FieldSchema {
            id: id.into(),
            name: name.into(),
            kind: kind.into(),
            options: Json::Null,
        }
    }

    #[test]
    fn stamps_creation_time_only() {
        let r = record("rec1", "2024-01-01T00:00:00.000Z", json!({"Name": "Dune"}));
        let times = record_timestamps(&r);
        assert_eq!(
            times.created_ms,
            unix_ms_from_iso8601("2024-01-01T00:00:00.000Z")
        );
        assert_eq!(times.modified_ms, None);

        // No time, or a time Airtable would fail to parse, writes nothing.
        let bare = Record {
            id: "rec1".into(),
            fields: Map::new(),
            created_time: None,
        };
        assert_eq!(record_timestamps(&bare), FileTimes::default());
        let bad = record("rec1", "not a date", json!({}));
        assert_eq!(record_timestamps(&bad), FileTimes::default());
    }

    #[test]
    fn empty_records_are_passed_over() {
        let empty = record("rec1", "2024-01-01T00:00:00.000Z", json!({}));
        assert!(is_empty_record(&empty));

        let generated = record(
            "rec2",
            "2024-01-01T00:00:00.000Z",
            json!({"AI": {"state": "generated", "value": "text"}}),
        );
        assert!(!is_empty_record(&generated));

        let errored = record(
            "rec3",
            "2024-01-01T00:00:00.000Z",
            json!({"AI": {"state": "error"}}),
        );
        assert!(is_empty_record(&errored));

        let empty_list = record("rec4", "2024-01-01T00:00:00.000Z", json!({"Tags": []}));
        assert!(is_empty_record(&empty_list));

        let whitespace = record("rec5", "2024-01-01T00:00:00.000Z", json!({"T": "  "}));
        assert!(is_empty_record(&whitespace));

        let zero = record("rec6", "2024-01-01T00:00:00.000Z", json!({"N": 0}));
        assert!(!is_empty_record(&zero));
    }

    #[test]
    fn titles_fall_back_when_primary_is_blank() {
        let r = record("rec1", "2024-01-01T00:00:00.000Z", json!({"Name": "Dune"}));
        assert_eq!(record_title(&r, "Name"), "Dune");
        let blank = record("rec2", "2024-01-01T00:00:00.000Z", json!({"Name": "  "}));
        assert_eq!(record_title(&blank, "Name"), "Untitled Record");
    }

    #[test]
    fn extract_string_value_shapes() {
        assert_eq!(extract_string_value(&json!("text")), "text");
        assert_eq!(extract_string_value(&json!(42)), "42");
        assert_eq!(extract_string_value(&json!([1, "a"])), "1, a");
        assert_eq!(
            extract_string_value(&json!({"text": "9780000000001", "type": "isbn"})),
            "9780000000001"
        );
        assert_eq!(extract_string_value(&Json::Null), "");
    }

    #[test]
    fn the_view_property_wins_case_insensitively_over_a_field_property() {
        let fields = [
            schema_field("fld1", "Name", "singleLineText"),
            schema_field("fld2", "Source views", "singleLineText"),
        ];
        let property_names = BTreeMap::from([
            ("Name".to_string(), "Name".to_string()),
            ("Source views".to_string(), "views".to_string()),
        ]);
        let property_values = BTreeMap::from([
            ("Name".to_string(), "{{Name}}".to_string()),
            ("Source views".to_string(), "{{Source views}}".to_string()),
        ]);

        let out = front_matter_fields_for_table(
            &fields,
            "Name",
            &property_names,
            &property_values,
            "Views",
        );
        assert!(out.is_empty());
    }

    #[test]
    fn a_field_named_like_an_importer_property_gets_a_free_name() {
        let fields = [
            schema_field("fld1", "Name", "singleLineText"),
            schema_field("fld2", "Base", "singleLineText"),
            schema_field("fld3", "base 1", "singleLineText"),
            schema_field("fld4", "Views", "number"),
        ];
        let (names, _) = default_property_config(fields.iter().cloned(), &["base"]);
        assert_eq!(names["Base"], "Base 2");
        assert_eq!(names["base 1"], "base 1");
        assert_eq!(names["Views"], "Views");
    }

    #[test]
    fn front_matter_skips_the_primary_field() {
        let fields = [
            schema_field("fld1", "Name", "singleLineText"),
            schema_field("fld2", "Pages", "number"),
        ];
        let (names, values) = default_property_config(fields.iter().cloned(), &[]);
        let out = front_matter_fields_for_table(&fields, "Name", &names, &values, "Views");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].field_name, "Pages");
        assert_eq!(out[0].property_name, "Pages");
    }
}
