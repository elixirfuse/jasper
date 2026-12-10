//! Field conversion: Airtable cell values into frontmatter property values
//! (port of `field-converter.ts`).
//!
//! [`convert_field_value`] returns the value a note carries for one cell:
//! `None` means "write nothing" (empty, computed elsewhere, or a value
//! Airtable has no usable form of). The property-type map is used by hosts
//! to declare the imported properties' types.

use super::model::FieldSchema;
use serde_json::Value as Json;

/// Property type each Airtable field type maps to; `None` means the field
/// is computed by a formula (rollup/lookup) and has no fixed type.
#[allow(dead_code)] // property-type table kept for parity
pub fn property_type_for_field_type(airtable_type: &str) -> Option<&'static str> {
    match airtable_type {
        "checkbox" => Some("checkbox"),
        "date" => Some("date"),
        "dateTime" | "createdTime" | "lastModifiedTime" => Some("datetime"),
        "number" | "percent" | "duration" | "autoNumber" | "currency" | "rating" => Some("number"),
        "singleSelect" | "singleLineText" | "multilineText" | "richText" | "email" | "url"
        | "phoneNumber" | "barcode" | "aiText" | "singleCollaborator" | "createdBy"
        | "lastModifiedBy" => Some("text"),
        "multipleSelects"
        | "multipleCollaborators"
        | "multipleRecordLinks"
        | "multipleAttachments" => Some("multitext"),
        "formula" | "rollup" | "multipleLookupValues" | "count" => None,
        _ => {
            // Unknown field types are treated as text.
            Some("text")
        }
    }
}

/// Convert one cell value into a note property value; `None` writes
/// nothing. `computed_by_base` is set when the table's `.base` file defines
/// a formula for this field, in which case the note deliberately carries no
/// snapshot of Airtable's value.
pub fn convert_field_value(
    field_value: &Json,
    field: &FieldSchema,
    computed_by_base: bool,
) -> Option<Json> {
    // Airtable's count fields read `Number(x) || 0`: a missing count is 0,
    // not nothing (the reference converts before the null guard).
    if field.kind == "count" && !computed_by_base {
        return Some(number_of(field_value).unwrap_or(Json::Number(0.into())));
    }
    if field_value.is_null() {
        return None;
    }
    if computed_by_base {
        return None;
    }

    match field.kind.as_str() {
        // AI-generated text carries a state object: only a generated value
        // is real text; empty/loading/error write nothing.
        "aiText" => {
            if let Some(obj) = field_value.as_object() {
                let generated = obj.get("state").and_then(Json::as_str) == Some("generated");
                let value = obj.get("value");
                if generated {
                    return non_empty_string(value);
                }
                return None;
            }
            truthy_string(field_value)
        }

        "singleLineText" | "multilineText" | "richText" | "email" | "url" | "phoneNumber" => {
            Some(Json::String(string_coerce(field_value)))
        }

        "number" | "percent" | "duration" | "autoNumber" => number_of(field_value),

        "currency" | "rating" => number_of(field_value),

        "singleSelect" => truthy_string(field_value),

        "multipleSelects" => Some(match field_value {
            Json::Array(items) => Json::Array(
                items
                    .iter()
                    .map(|v| Json::String(string_coerce(v)))
                    .collect(),
            ),
            other => other.clone(),
        }),

        "singleCollaborator" | "createdBy" | "lastModifiedBy" => collaborator_name(field_value),

        "multipleCollaborators" => match field_value {
            Json::Array(items) => Some(Json::Array(
                items.iter().filter_map(collaborator_name).collect(),
            )),
            _ => None,
        },

        "date" | "dateTime" | "createdTime" | "lastModifiedTime" => truthy_string(field_value),

        "checkbox" => Some(Json::Bool(is_truthy(field_value))),

        // Linked record ids; the importer resolves them to note links when
        // the linked record was planned in the same run.
        "multipleRecordLinks" => match field_value {
            Json::Array(items) => Some(Json::Array(
                items
                    .iter()
                    .map(|link| match link {
                        Json::String(s) => Json::String(s.clone()),
                        other => Json::String(
                            other
                                .get("id")
                                .and_then(Json::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        ),
                    })
                    .collect(),
            )),
            _ => None,
        },

        // Raw attachment objects; the note builder processes them.
        "multipleAttachments" => match field_value {
            Json::Array(_) => Some(field_value.clone()),
            _ => None,
        },

        "formula" | "rollup" => convert_formula_result(field_value, field),

        "count" => Some(number_of(field_value).unwrap_or(Json::Number(0.into()))),

        "button" => None,

        "barcode" => {
            if let Some(obj) = field_value.as_object() {
                return non_empty_string(obj.get("text"));
            }
            Some(Json::String(string_coerce(field_value)))
        }

        // Lookups keep Airtable's value as it stands.
        "multipleLookupValues" => Some(field_value.clone()),

        // Unknown field type: pass the value through.
        _ => Some(field_value.clone()),
    }
}

/// A formula/rollup result, shaped by the field's declared result type when
/// it has one, auto-detected otherwise. Airtable writes invalid results
/// (`{specialValue: "NaN"}`) as objects; those write nothing.
fn convert_formula_result(value: &Json, field: &FieldSchema) -> Option<Json> {
    if value.is_null() {
        return None;
    }
    if let Some(special) = value.get("specialValue") {
        if !special.is_null() {
            return None;
        }
    }

    let Some(result_type) = field.result_type() else {
        // Auto-detect: primitives and arrays stand, anything else is text.
        return Some(match value {
            Json::Number(_) | Json::Bool(_) | Json::Array(_) => value.clone(),
            Json::String(s) if s.is_empty() => return None,
            other => Json::String(string_coerce(other)),
        });
    };

    match result_type {
        "number" | "currency" | "percent" | "duration" => number_of(value),
        "date" | "dateTime" => truthy_string(value),
        "singleSelect" => truthy_string(value),
        "multipleSelects" => Some(match value {
            Json::Array(items) => Json::Array(
                items
                    .iter()
                    .map(|v| Json::String(string_coerce(v)))
                    .collect(),
            ),
            other => Json::Array(vec![Json::String(string_coerce(other))]),
        }),
        _ => Some(Json::String(string_coerce(value))),
    }
}

fn collaborator_name(value: &Json) -> Option<Json> {
    let obj = value.as_object()?;
    obj.get("name")
        .and_then(Json::as_str)
        .or_else(|| obj.get("email").and_then(Json::as_str))
        .map(|s| Json::String(s.to_string()))
}

fn truthy_string(value: &Json) -> Option<Json> {
    if value.is_null() {
        return None;
    }
    let s = string_coerce(value);
    if s.is_empty() {
        None
    } else {
        Some(Json::String(s))
    }
}

fn non_empty_string(value: Option<&Json>) -> Option<Json> {
    let value = value?;
    truthy_string(value)
}

/// Coerce a JSON value to its string form the way JavaScript's `String()`
/// does for the shapes Airtable sends (arrays join with commas).
pub fn string_coerce(value: &Json) -> String {
    match value {
        Json::Null => String::new(),
        Json::String(s) => s.clone(),
        Json::Bool(b) => b.to_string(),
        Json::Number(n) => n.to_string(),
        Json::Array(items) => items
            .iter()
            .map(string_coerce)
            .collect::<Vec<_>>()
            .join(","),
        Json::Object(_) => "[object Object]".to_string(),
    }
}

/// `Number(value)`: JSON numbers pass through (int-ness preserved so YAML
/// emits `512`, not `512.0`); numeric strings parse.
fn number_of(value: &Json) -> Option<Json> {
    match value {
        Json::Number(n) => Some(Json::Number(n.clone())),
        Json::String(s) => {
            let s = s.trim();
            if let Ok(i) = s.parse::<i64>() {
                Some(Json::Number(i.into()))
            } else {
                s.parse::<f64>()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
                    .map(Json::Number)
            }
        }
        Json::Bool(b) => Some(Json::Number((*b as u8).into())),
        _ => None,
    }
}

fn is_truthy(value: &Json) -> bool {
    match value {
        Json::Null => false,
        Json::Bool(b) => *b,
        Json::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Json::String(s) => !s.is_empty(),
        Json::Array(items) => !items.is_empty(),
        Json::Object(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn field(kind: &str, options: Json) -> FieldSchema {
        FieldSchema {
            id: "fld1".into(),
            name: "F".into(),
            kind: kind.into(),
            options,
        }
    }

    #[test]
    fn text_and_number_shapes() {
        let text = field("singleLineText", Json::Null);
        assert_eq!(
            convert_field_value(&json!("hello"), &text, false),
            Some(json!("hello"))
        );
        let number = field("number", Json::Null);
        assert_eq!(
            convert_field_value(&json!(512), &number, false),
            Some(json!(512))
        );
        assert_eq!(
            convert_field_value(&json!(0.42), &number, false),
            Some(json!(0.42))
        );
        // Numeric strings still number-ify.
        assert_eq!(
            convert_field_value(&json!("42"), &number, false),
            Some(json!(42))
        );
    }

    #[test]
    fn checkbox_and_count() {
        let checkbox = field("checkbox", Json::Null);
        assert_eq!(
            convert_field_value(&json!(true), &checkbox, false),
            Some(json!(true))
        );
        let count = field("count", Json::Null);
        // `Number(x) || 0`: a missing count is 0, not nothing.
        assert_eq!(
            convert_field_value(&json!(null), &count, false),
            Some(json!(0))
        );
    }

    #[test]
    fn collaborators() {
        let single = field("singleCollaborator", Json::Null);
        let ada = json!({"id": "usr1", "email": "a@x.test", "name": "Ada"});
        assert_eq!(
            convert_field_value(&ada, &single, false),
            Some(json!("Ada"))
        );
        // Falls back to email when there is no name.
        assert_eq!(
            convert_field_value(&json!({"email": "a@x.test"}), &single, false),
            Some(json!("a@x.test"))
        );
        assert_eq!(convert_field_value(&json!({}), &single, false), None);

        let multi = field("multipleCollaborators", Json::Null);
        assert_eq!(
            convert_field_value(&json!([{"name": "Ada"}, {"name": "Grace"}]), &multi, false),
            Some(json!(["Ada", "Grace"]))
        );
    }

    #[test]
    fn barcode_reads_the_text() {
        let barcode = field("barcode", Json::Null);
        assert_eq!(
            convert_field_value(
                &json!({"text": "9780000000001", "type": "isbn"}),
                &barcode,
                false
            ),
            Some(json!("9780000000001"))
        );
    }

    #[test]
    fn ai_text_states() {
        let ai = field("aiText", Json::Null);
        assert_eq!(
            convert_field_value(
                &json!({"state": "generated", "value": "A long journey."}),
                &ai,
                false
            ),
            Some(json!("A long journey."))
        );
        assert_eq!(
            convert_field_value(&json!({"state": "error"}), &ai, false),
            None
        );
        assert_eq!(
            convert_field_value(&json!({"state": "generated", "value": ""}), &ai, false),
            None
        );
    }

    #[test]
    fn formula_results_follow_the_declared_type() {
        let numeric = field("formula", json!({"result": {"type": "number"}}));
        assert_eq!(
            convert_field_value(&json!(75.96), &numeric, false),
            Some(json!(75.96))
        );
        let dated = field("formula", json!({"result": {"type": "dateTime"}}));
        assert_eq!(
            convert_field_value(&json!("2024-01-05"), &dated, false),
            Some(json!("2024-01-05"))
        );
    }

    #[test]
    fn special_values_write_nothing() {
        let rollup = field("rollup", json!({"result": {"type": "number"}}));
        assert_eq!(
            convert_field_value(&json!({"specialValue": "NaN"}), &rollup, false),
            None
        );
        // A rollup value Airtable computed stands as-is.
        assert_eq!(
            convert_field_value(&json!(8.5), &rollup, false),
            Some(json!(8.5))
        );
    }

    #[test]
    fn computed_by_base_writes_nothing() {
        let text = field("singleLineText", Json::Null);
        assert_eq!(convert_field_value(&json!("x"), &text, true), None);
    }

    #[test]
    fn unknown_types_pass_through() {
        let mystery = field("someFutureFieldType", Json::Null);
        assert_eq!(
            convert_field_value(&json!({"shape": "x"}), &mystery, false),
            Some(json!({"shape": "x"}))
        );
    }

    #[test]
    fn property_types_map() {
        assert_eq!(property_type_for_field_type("currency"), Some("number"));
        assert_eq!(
            property_type_for_field_type("multipleSelects"),
            Some("multitext")
        );
        assert_eq!(property_type_for_field_type("rollup"), None);
        assert_eq!(property_type_for_field_type("whoKnows"), Some("text"));
    }
}
