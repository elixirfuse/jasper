//! Table-level formula computation (port of `table-formulas.ts`): the
//! fields of one table that a `.base` file computes instead of carrying
//! Airtable's snapshot — formula fields, counts over link fields, lookups,
//! and rollups whose aggregation Airtable reports.

use super::formula::convert_airtable_formula;
use super::model::FieldSchema;
use std::collections::{BTreeMap, BTreeSet};

/// The aggregations a rollup's formula can be translated with. Airtable's
/// metadata API does not report which aggregation a rollup uses (checked
/// against real bases by the reference), so these are reachable only if
/// that ever changes — kept working, matching the reference.
const ROLLUP_AGGREGATIONS: [(&str, &str); 14] = [
    ("SUM(VALUES)", "{v}.sum()"),
    ("AVERAGE(VALUES)", "{v}.mean()"),
    ("AVG(VALUES)", "{v}.mean()"),
    ("MAX(VALUES)", "max({v})"),
    ("MIN(VALUES)", "min({v})"),
    (
        "COUNT(VALUES)",
        "{v}.filter(value.isType(\"number\")).length",
    ),
    ("COUNTA(VALUES)", "{v}.filter(!value.isEmpty()).length"),
    ("COUNTALL(VALUES)", "{v}.length"),
    ("ARRAYJOIN(VALUES)", "{v}.join(\", \")"),
    ("ARRAYUNIQUE(VALUES)", "{v}.unique()"),
    ("ARRAYCOMPACT(VALUES)", "{v}.filter(!value.isEmpty())"),
    ("ARRAYFLATTEN(VALUES)", "{v}.flat()"),
    ("AND(VALUES)", "{v}.map(value.isTruthy()).every(value)"),
    ("OR(VALUES)", "{v}.map(value.isTruthy()).some(value)"),
];

/// Options for [`compute_table_formulas`], mirroring the reference's
/// parameter object.
pub struct TableFormulaOptions<'a> {
    pub fields: &'a [FieldSchema],
    pub primary_field_id: &'a str,
    /// Field id -> field name across the imported tables of the base (a
    /// lookup can point at a field in another table).
    pub field_name_by_id: &'a BTreeMap<String, String>,
    /// Field name -> the property name its note values are written under.
    pub property_name_for_field: &'a dyn Fn(&str) -> String,
}

/// The fields a table's `.base` file defines formulas for: field name ->
/// Bases formula. Callers use the same map to omit those fields' static
/// values from the notes.
pub fn compute_table_formulas(options: TableFormulaOptions<'_>) -> BTreeMap<String, String> {
    let mut formulas = BTreeMap::new();

    for field in options.fields {
        if field.id == options.primary_field_id {
            continue;
        }

        let linked_field_id = field.option_str("recordLinkFieldId");
        let target_field_id = field.option_str("fieldIdInLinkedTable");

        if field.kind == "formula" {
            let Some(expression) = field.formula() else {
                continue;
            };
            if let Some(converted) = convert_airtable_formula(expression, options.field_name_by_id)
            {
                formulas.insert(field.name.clone(), converted);
            }
        } else if let Some(linked_field_id) = linked_field_id {
            let Some(linked_field_name) = options.field_name_by_id.get(linked_field_id) else {
                continue;
            };

            if field.kind == "count" {
                let sanitized = (options.property_name_for_field)(linked_field_name);
                formulas.insert(field.name.clone(), format!("note[\"{sanitized}\"].length"));
            } else if let Some(target_field_id) = target_field_id {
                let Some(target_field_name) = options.field_name_by_id.get(target_field_id) else {
                    continue;
                };
                let sanitized_linked = (options.property_name_for_field)(linked_field_name);
                let sanitized_target = (options.property_name_for_field)(target_field_name);
                let map_expression = format!(
                    "note[\"{sanitized_linked}\"].map(value.asFile().properties[\"{sanitized_target}\"])"
                );

                if field.kind == "multipleLookupValues" {
                    formulas.insert(field.name.clone(), map_expression);
                } else if field.kind == "rollup" {
                    if let Some(converted) = convert_rollup_formula(
                        field.formula(),
                        &map_expression,
                        options.field_name_by_id,
                    ) {
                        formulas.insert(field.name.clone(), converted);
                    }
                }
            }
        }
    }

    formulas
}

/// Convert a rollup's aggregation formula over the lookup map expression.
/// `None` leaves the rollup as Airtable's computed value, which is right
/// whatever the aggregation was.
fn convert_rollup_formula(
    rollup_formula: Option<&str>,
    map_expression: &str,
    field_name_by_id: &BTreeMap<String, String>,
) -> Option<String> {
    let rollup_formula = rollup_formula?;
    let upper = rollup_formula.trim().to_ascii_uppercase();

    for (aggregation, template) in &ROLLUP_AGGREGATIONS {
        if upper == *aggregation {
            return Some(template.replace("{v}", map_expression));
        }
    }

    // ARRAYJOIN(VALUES, "sep") with a custom separator.
    if upper.starts_with("ARRAYJOIN(VALUES,") {
        let separator = join_separator(rollup_formula.trim()).unwrap_or(", ".to_string());
        return Some(format!("{map_expression}.join(\"{separator}\")"));
    }

    if rollup_formula.len() > super::formula::MAX_FORMULA_LEN
        || map_expression.len() > super::formula::MAX_FORMULA_LEN
    {
        return None;
    }
    let formula_with_map_expr = replace_values_word(rollup_formula, map_expression)?;
    convert_airtable_formula(&formula_with_map_expr, field_name_by_id)
}

/// The separator of an `ARRAYJOIN(VALUES, "sep")` formula: the text between
/// the first and last quote after the comma.
fn join_separator(formula: &str) -> Option<String> {
    let comma = formula.find(',')?;
    let rest = formula[comma + 1..].trim();
    let first = rest.chars().next()?;
    if first != '"' && first != '\'' {
        return None;
    }
    let last = rest.chars().last()?;
    if last != first || rest.len() < 2 {
        return None;
    }
    Some(rest[1..rest.len() - 1].to_string())
}

/// Replace the word `values` (any case) with the map expression, outside
/// string literals and only at word boundaries.
fn replace_values_word(formula: &str, map_expression: &str) -> Option<String> {
    let mut out = String::with_capacity(formula.len());
    let bytes = formula.as_bytes();
    let mut i = 0usize;
    let mut in_string: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_string {
            let ch = formula[i..].chars().next()?;
            if out.len().saturating_add(ch.len_utf8()) > super::formula::MAX_EXPANDED_FORMULA_LEN {
                return None;
            }
            out.push(ch);
            let escaped = i > 0 && bytes[i - 1] == b'\\';
            if b == q && !escaped {
                in_string = None;
            }
            i += ch.len_utf8();
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_string = Some(b);
            if out.len().saturating_add(1) > super::formula::MAX_EXPANDED_FORMULA_LEN {
                return None;
            }
            out.push(b as char);
            i += 1;
            continue;
        }
        if b == b'v' || b == b'V' {
            let is_word_start =
                i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            let candidate = &formula.as_bytes()[i..];
            if is_word_start
                && candidate.len() >= 6
                && candidate[..6].eq_ignore_ascii_case(b"values")
                && (candidate.len() == 6
                    || !(candidate[6].is_ascii_alphanumeric() || candidate[6] == b'_'))
            {
                if out.len().saturating_add(map_expression.len())
                    > super::formula::MAX_EXPANDED_FORMULA_LEN
                {
                    return None;
                }
                out.push_str(map_expression);
                i += 6;
                continue;
            }
        }
        let ch = formula[i..].chars().next()?;
        if out.len().saturating_add(ch.len_utf8()) > super::formula::MAX_EXPANDED_FORMULA_LEN {
            return None;
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    Some(out)
}

/// The set of field names a table's notes must not carry static values for.
pub fn formula_field_names(formulas: &BTreeMap<String, String>) -> BTreeSet<String> {
    formulas.keys().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use serde_json::Value as Json;

    fn field(id: &str, name: &str, kind: &str, options: Json) -> FieldSchema {
        FieldSchema {
            id: id.into(),
            name: name.into(),
            kind: kind.into(),
            options,
        }
    }

    fn identity(name: &str) -> String {
        name.to_string()
    }

    fn compute<'a>(
        fields: &'a [FieldSchema],
        primary: &'a str,
        names: &'a BTreeMap<String, String>,
    ) -> BTreeMap<String, String> {
        compute_table_formulas(TableFormulaOptions {
            fields,
            primary_field_id: primary,
            field_name_by_id: names,
            property_name_for_field: &identity,
        })
    }

    #[test]
    fn formula_fields_convert() {
        let fields = [
            field("fldT", "Title", "singleLineText", Json::Null),
            field(
                "fldS",
                "Slug",
                "formula",
                json!({"formula": "LOWER({fldT})", "result": {"type": "singleLineText"}}),
            ),
        ];
        let names = BTreeMap::from([("fldT".to_string(), "Title".to_string())]);
        let formulas = compute(&fields, "fldT", &names);
        assert_eq!(
            formulas.get("Slug").map(String::as_str),
            Some("(note[\"Title\"]).lower()")
        );
    }

    #[test]
    fn count_and_lookup_build_map_expressions() {
        let fields = [
            field(
                "fldLink",
                "Authors",
                "multipleRecordLinks",
                json!({"linkedTableId": "tblA"}),
            ),
            field(
                "fldCount",
                "Author count",
                "count",
                json!({"recordLinkFieldId": "fldLink"}),
            ),
            field(
                "fldLookup",
                "Author names",
                "multipleLookupValues",
                json!({"recordLinkFieldId": "fldLink", "fieldIdInLinkedTable": "fldName"}),
            ),
        ];
        let names = BTreeMap::from([
            ("fldLink".to_string(), "Authors".to_string()),
            ("fldName".to_string(), "Name".to_string()),
        ]);
        let formulas = compute(&fields, "fldPrimary", &names);
        assert_eq!(
            formulas.get("Author count").map(String::as_str),
            Some("note[\"Authors\"].length")
        );
        assert_eq!(
            formulas.get("Author names").map(String::as_str),
            Some("note[\"Authors\"].map(value.asFile().properties[\"Name\"])")
        );
    }

    #[test]
    fn rollup_without_aggregation_gets_no_formula() {
        // Listing every rolled-up value was the old answer, which showed an
        // average as all of its inputs.
        let fields = [
            field(
                "fldLink",
                "Movies",
                "multipleRecordLinks",
                json!({"linkedTableId": "tblMovies"}),
            ),
            field(
                "fldRollup",
                "Average score",
                "rollup",
                json!({"recordLinkFieldId": "fldLink", "fieldIdInLinkedTable": "fldScore",
                       "result": {"type": "number"}}),
            ),
        ];
        let names = BTreeMap::from([
            ("fldLink".to_string(), "Movies".to_string()),
            ("fldScore".to_string(), "Score".to_string()),
        ]);
        let formulas = compute(&fields, "fldPrimary", &names);
        assert!(!formulas.contains_key("Average score"));
    }

    #[test]
    fn rollup_with_reported_aggregation_converts() {
        let map_expression = "note[\"Movies\"].map(value.asFile().properties[\"Score\"])";
        for (aggregation, expected) in [
            ("AVERAGE(values)", format!("{map_expression}.mean()")),
            ("SUM(values)", format!("{map_expression}.sum()")),
            ("MAX(values)", format!("max({map_expression})")),
            ("COUNTALL(values)", format!("{map_expression}.length")),
        ] {
            let fields = [
                field(
                    "fldLink",
                    "Movies",
                    "multipleRecordLinks",
                    json!({"linkedTableId": "tblMovies"}),
                ),
                field(
                    "fldRollup",
                    "Average score",
                    "rollup",
                    json!({"recordLinkFieldId": "fldLink", "fieldIdInLinkedTable": "fldScore",
                           "result": {"type": "number"}, "formula": aggregation}),
                ),
            ];
            let names = BTreeMap::from([
                ("fldLink".to_string(), "Movies".to_string()),
                ("fldScore".to_string(), "Score".to_string()),
            ]);
            let formulas = compute(&fields, "fldPrimary", &names);
            assert_eq!(
                formulas.get("Average score").map(String::as_str),
                Some(expected.as_str()),
                "{aggregation}"
            );
        }
    }

    #[test]
    fn lookup_without_a_resolvable_field_gets_no_formula() {
        // The linked table's field is unknown when that table was not
        // imported; the lookup keeps its static value instead.
        let fields = [
            field(
                "fldLink",
                "Authors",
                "multipleRecordLinks",
                json!({"linkedTableId": "tblA"}),
            ),
            field(
                "fldLookup",
                "Author names",
                "multipleLookupValues",
                json!({"recordLinkFieldId": "fldLink", "fieldIdInLinkedTable": "fldMissing"}),
            ),
        ];
        let names = BTreeMap::from([("fldLink".to_string(), "Authors".to_string())]);
        let formulas = compute(&fields, "fldPrimary", &names);
        assert!(formulas.is_empty());
    }

    #[test]
    fn primary_field_is_never_a_formula() {
        let fields = [field(
            "fldP",
            "Name",
            "formula",
            json!({"formula": "LOWER(\"x\")"}),
        )];
        let names = BTreeMap::new();
        let formulas = compute(&fields, "fldP", &names);
        assert!(formulas.is_empty());
    }
}
