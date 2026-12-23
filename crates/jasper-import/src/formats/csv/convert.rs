//! Row-to-note-content conversion: every column a frontmatter property in
//! CSV column order, with the reference's scalar-quoting semantics, then
//! the destination vault's list-property normalization pass applied to the
//! whole note (tags / aliases / cssclasses string values become YAML
//! lists; whenever one changes, the frontmatter is re-serialized, which
//! is what makes plain strings come back unquoted and empty keys come
//! back bare).

use crate::template::{
    apply_template, is_numeric_literal, sanitize_yaml_key, source_variable_expression,
};
use crate::yaml::{self, Yaml};
use serde_json::{Map, Value as Json};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The frontmatter properties whose string values are read as lists.
const LIST_PROPERTIES: [&str; 3] = ["aliases", "cssclasses", "tags"];

/// The note content for one row: the row rendered into frontmatter (the
/// default note template's shape), the list-property pass applied, and a
/// blank line left for the body.
pub fn convert_note_content(row: &Map<String, Json>, headers: &[String]) -> String {
    let frontmatter = generate_frontmatter(row, headers);
    let content = if frontmatter.is_empty() {
        String::new()
    } else {
        format!("{frontmatter}\n\n")
    };
    normalize_list_properties(&content)
}

/// The property each column is written as, in the order of `headers`: the
/// sanitized header on one line. A header with nothing usable in it becomes
/// `Column N`, and one that reads like an earlier column's gets a number
/// (properties ignore case), so no column is lost. An empty header names a
/// column without data and has no property (an empty name here).
pub fn property_names(headers: &[String]) -> Vec<String> {
    let bases: Vec<String> = headers
        .iter()
        .enumerate()
        .map(|(index, header)| {
            if header.is_empty() {
                return String::new();
            }
            let clean = sanitize_yaml_key(header);
            let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
            // A leading `-` starts a YAML list item.
            let clean = clean.trim_start_matches(['-', ' ']);
            if clean.is_empty() {
                format!("Column {}", index + 1)
            } else {
                clean.to_string()
            }
        })
        .collect();

    // Every unnumbered name is spoken for, so a numbered one cannot take
    // the name of a column that comes later.
    let reserved: HashSet<String> = bases.iter().map(|base| base.to_lowercase()).collect();
    let mut last_number: HashMap<String, usize> = HashMap::new();
    bases
        .into_iter()
        .map(|base| {
            if base.is_empty() {
                return base;
            }
            let key = base.to_lowercase();
            let Some(number) = last_number.get_mut(&key) else {
                last_number.insert(key, 1);
                return base;
            };
            loop {
                *number += 1;
                if !reserved.contains(&format!("{key} {number}")) {
                    return format!("{base} {number}");
                }
            }
        })
        .collect()
}

/// Frontmatter for one row: every column a property, in CSV column order.
/// Property names come from [`property_names`]; values go through the
/// reference's scalar rules (empty stays empty, booleans and numbers stay
/// bare, everything else is quoted).
pub fn generate_frontmatter(row: &Map<String, Json>, headers: &[String]) -> String {
    let data = row_strings(row);
    let mut lines = vec!["---".to_string()];
    let mut seen = HashSet::new();
    for (header, property) in headers.iter().zip(property_names(headers)) {
        if !seen.insert(header.clone()) || property.is_empty() {
            continue;
        }
        let value_template = format!("{{{{{}}}}}", source_variable_expression(header));
        let value = apply_template(&value_template, &data);
        lines.push(format!("{}: {}", property, frontmatter_scalar(&value)));
    }
    lines.push("---".to_string());
    lines.join("\n")
}

/// The row's values as plain strings, for template application.
fn row_strings(row: &Map<String, Json>) -> BTreeMap<String, String> {
    row.iter()
        .map(|(key, value)| (key.clone(), scalar_string(value)))
        .collect()
}

fn scalar_string(value: &Json) -> String {
    match value {
        Json::String(s) => s.clone(),
        Json::Number(n) => n.to_string(),
        Json::Bool(b) => b.to_string(),
        Json::Null => String::new(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// Quote a plain scalar for the raw frontmatter block: empty and null-ish
/// stay empty, booleans stay bare lowercase, numbers stay bare, everything
/// else (codes made of digits included) is JSON-quoted.
fn frontmatter_scalar(value: &str) -> String {
    let lower = value.trim().to_lowercase();
    if lower == "null" || lower == "undefined" || value.is_empty() {
        return String::new();
    }
    if lower == "true" || lower == "false" {
        return lower;
    }
    if is_numeric_literal(value) {
        return value.to_string();
    }
    serde_json::to_string(value).unwrap_or_default()
}

/// Split a leading `---` frontmatter block off a note (same slicing rules
/// as the crate's frontmatter parser), returning the block text and body.
fn split_front_matter(content: &str) -> Option<(&str, &str)> {
    let rest = content
        .strip_prefix("---\r\n")
        .or_else(|| content.strip_prefix("---\n"))?;
    let end = rest.find("\n---")?;
    let block = rest[..end].strip_suffix('\r').unwrap_or(&rest[..end]);
    let after = &rest[end + 4..];
    let after = after.strip_prefix('\r').unwrap_or(after);
    let after = after.strip_prefix('\n').unwrap_or(after);
    Some((block, after))
}

/// Enforce the destination vault's built-in list-property types on a
/// complete note. Content without frontmatter, without a change to one of
/// the list properties, or whose frontmatter is not a mapping is returned
/// unchanged.
pub fn normalize_list_properties(content: &str) -> String {
    let Some((block, body)) = split_front_matter(content) else {
        return content.to_string();
    };
    let Some(Yaml::Map(entries)) = yaml::parse_yaml(block) else {
        return content.to_string();
    };

    let written = number_texts(block);
    let mut changed = false;
    let mut out = Vec::with_capacity(entries.len());
    for (key, value) in &entries {
        let property = key.to_lowercase();
        if !LIST_PROPERTIES.contains(&property.as_str()) || matches!(value, Yaml::Null) {
            out.push((key.clone(), value.clone()));
            continue;
        }
        // A tag `1.10` is the text `1.10`, not the number 1.1.
        let value = &match (value, written.get(key.as_str())) {
            (Yaml::Int(_) | Yaml::Float(_), Some(text)) => Yaml::Str(text.to_string()),
            _ => value.clone(),
        };
        let Some(normalized) = list_property_values(value, &property) else {
            out.push((key.clone(), value.clone()));
            continue;
        };
        if is_same_string_list(value, &normalized) {
            out.push((key.clone(), value.clone()));
            continue;
        }
        out.push((
            key.clone(),
            Yaml::List(normalized.into_iter().map(Yaml::Str).collect()),
        ));
        changed = true;
    }

    if !changed {
        return content.to_string();
    }
    format!("{}{}", serialize_entries(&out, &written), body)
}

/// The numbers among a block's top-level `key: value` lines, as written: a
/// parsed number no longer knows it was `1.10` or `10.00`.
fn number_texts(block: &str) -> HashMap<&str, &str> {
    block
        .lines()
        .filter(|line| !line.starts_with([' ', '\t']))
        .filter_map(|line| line.split_once(": "))
        .map(|(key, value)| (key, value.trim()))
        .filter(|(_, value)| value.parse::<f64>().is_ok())
        .collect()
}

/// The list a property's value normalizes to, or `None` to keep the value
/// as it is (maps, or list items that are themselves collections).
fn list_property_values(value: &Yaml, property: &str) -> Option<Vec<String>> {
    let values: Vec<String> = match value {
        Yaml::Str(s) => string_list(s, property),
        Yaml::Bool(b) => vec![b.to_string()],
        Yaml::Int(i) => vec![i.to_string()],
        Yaml::Float(f) => vec![float_text(*f)],
        Yaml::List(items) => {
            if items
                .iter()
                .any(|item| matches!(item, Yaml::Map(_) | Yaml::List(_)))
            {
                return None;
            }
            let mut values: Vec<String> = items
                .iter()
                .filter(|item| !matches!(item, Yaml::Null))
                .map(scalar_text)
                .collect();
            if property == "cssclasses" {
                values = values
                    .into_iter()
                    .flat_map(|item| split_on_separators(&item, property))
                    .collect();
            } else if property == "tags" {
                values = values
                    .into_iter()
                    .map(|item| compact_tag_item(&item))
                    .collect();
            }
            values
        }
        _ => return None,
    };

    let mut out = Vec::new();
    for item in values {
        let mut item = item.trim().to_string();
        if property == "tags" {
            let trimmed = item.trim_start_matches('#');
            if trimmed.len() != item.len() {
                item = trimmed.to_string();
            }
        }
        if !item.is_empty() {
            out.push(item);
        }
    }
    Some(out)
}

/// Split a string value into list items: a bracketed flow list is split
/// quote-aware (unbalanced quotes fall back to plain splitting), otherwise
/// aliases split on newlines and commas and the rest on whitespace and
/// commas.
fn string_list(value: &str, property: &str) -> Vec<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let flow_body = if trimmed.len() >= 2 && trimmed.starts_with('[') && trimmed.ends_with(']') {
        Some(&trimmed[1..trimmed.len() - 1])
    } else {
        None
    };
    match flow_body.map(split_flow_list) {
        Some(Some(items)) => {
            if property == "aliases" {
                items
            } else {
                items
                    .into_iter()
                    .flat_map(|item| split_on_separators(&item, property))
                    .collect()
            }
        }
        _ => split_on_separators(flow_body.unwrap_or(trimmed), property),
    }
}

/// Split on a run of separators: aliases on newlines and commas, tags and
/// cssclasses on whitespace and commas.
fn split_on_separators(text: &str, property: &str) -> Vec<String> {
    let is_separator = |c: char| {
        if property == "aliases" {
            c == '\n' || c == ','
        } else {
            c.is_whitespace() || c == ','
        }
    };
    text.split(is_separator)
        .filter(|piece| !piece.is_empty())
        .map(str::to_string)
        .collect()
}

/// Quote-aware split of a flow-list body: `[a, "b, c"]` -> `a`, `b, c`.
/// Returns `None` for an unterminated quote.
fn split_flow_list(body: &str) -> Option<Vec<String>> {
    let mut items: Vec<String> = Vec::new();
    let mut start = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut item_start = true;
    let indexed: Vec<(usize, char)> = body.char_indices().collect();
    let mut i = 0usize;
    while i < indexed.len() {
        let (byte, c) = indexed[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if let Some(q) = quote {
            if q == '"' && c == '\\' {
                escaped = true;
            } else if c == q {
                if q == '\'' && indexed.get(i + 1).map(|(_, n)| *n) == Some('\'') {
                    i += 1;
                } else {
                    quote = None;
                }
            }
        } else if item_start && (c == '"' || c == '\'') {
            quote = Some(c);
            item_start = false;
        } else if c == ',' {
            items.push(unquote_list_item(&body[start..byte]));
            start = indexed.get(i + 1).map(|(b, _)| *b).unwrap_or(body.len());
            item_start = true;
        } else if !c.is_whitespace() {
            item_start = false;
        }
        i += 1;
    }
    if quote.is_some() {
        return None;
    }
    items.push(unquote_list_item(&body[start..]));
    Some(items)
}

/// Strip one layer of matching quotes from a list item.
fn unquote_list_item(value: &str) -> String {
    let trimmed = value.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() < 2 || chars[0] != chars[chars.len() - 1] {
        return trimmed.to_string();
    }
    if chars[0] == '\'' {
        return trimmed[1..trimmed.len() - 1].replace("''", "'");
    }
    if chars[0] != '"' {
        return trimmed.to_string();
    }
    if let Ok(parsed) = serde_json::from_str::<String>(trimmed) {
        return parsed;
    }
    let inner: String = chars[1..chars.len() - 1].iter().collect();
    let mut out = String::with_capacity(inner.len());
    let mut iter = inner.chars();
    while let Some(c) = iter.next() {
        if c == '\\' {
            match iter.next() {
                Some(e @ ('"' | '\\')) => out.push(e),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A YAML sequence's tag item: whitespace around hyphens collapses into
/// the hyphen and remaining whitespace runs become hyphens, so the tag
/// stays one word.
fn compact_tag_item(item: &str) -> String {
    // Pass 1: whitespace hugging a hyphen is absorbed by it.
    let mut collapsed = String::with_capacity(item.len());
    let mut chars = item.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '-' {
            while collapsed.ends_with(char::is_whitespace) {
                collapsed.pop();
            }
            collapsed.push('-');
            while chars.peek().is_some_and(|next| next.is_whitespace()) {
                chars.next();
            }
        } else {
            collapsed.push(c);
        }
    }
    // Pass 2: remaining whitespace runs become hyphens.
    let mut out = String::with_capacity(collapsed.len());
    let mut pending_ws = false;
    for c in collapsed.chars() {
        if c.is_whitespace() {
            pending_ws = true;
        } else {
            if pending_ws && !out.is_empty() {
                out.push('-');
            }
            out.push(c);
            pending_ws = false;
        }
    }
    out
}

fn is_same_string_list(value: &Yaml, normalized: &[String]) -> bool {
    match value {
        Yaml::List(items) => {
            items.len() == normalized.len()
                && items
                    .iter()
                    .zip(normalized)
                    .all(|(item, n)| matches!(item, Yaml::Str(s) if s == n))
        }
        _ => false,
    }
}

/// The text of a scalar inside the re-serialized block. Strings go through
/// the YAML emitter's quoting rules, with multi-line strings rendered as
/// literal blocks the way the block emitter does; floats keep their
/// decimal point.
fn scalar_text(value: &Yaml) -> String {
    match value {
        Yaml::Str(s) => {
            if s.contains('\n') {
                match literal_block_text(s, 1) {
                    Some(rendered) => rendered,
                    None => yaml::emit_document(&Yaml::Str(s.clone())),
                }
            } else {
                yaml::emit_document(&Yaml::Str(s.clone()))
            }
        }
        Yaml::Bool(b) => b.to_string(),
        Yaml::Int(i) => i.to_string(),
        Yaml::Float(f) => float_text(*f),
        Yaml::Null => "null".to_string(),
        other => yaml::emit_document(other),
    }
}

/// Render a multi-line string as a literal block (`|` / `|-`) with content
/// lines indented one level. Returns `None` when the string needs
/// double-quoting instead (repeated trailing newlines, whitespace-only
/// interior lines) — mirroring the shared YAML emitter's rules.
fn literal_block_text(s: &str, indent: usize) -> Option<String> {
    let (header, text) = if let Some(trimmed) = s.strip_suffix('\n') {
        if trimmed.ends_with('\n') || trimmed.is_empty() {
            return None;
        }
        ("|", trimmed)
    } else {
        ("|-", s)
    };
    if s.split('\n')
        .any(|line| !line.is_empty() && line.trim().is_empty())
    {
        return None;
    }
    let pad = "  ".repeat(indent);
    let mut out = String::from(header);
    for line in text.split('\n') {
        out.push('\n');
        if !line.is_empty() {
            out.push_str(&pad);
            out.push_str(line);
        }
    }
    Some(out)
}

fn float_text(f: f64) -> String {
    let s = f.to_string();
    if s.contains('.') || s.contains('e') || s.contains("inf") || s.contains("NaN") {
        s
    } else {
        format!("{s}.0")
    }
}

/// Serialize frontmatter entries back to a `---` block. Nulls come back
/// bare (`Key:`), strings through the emitter's quoting rules, lists as
/// block sequences, and numbers as they were `written`.
fn serialize_entries(entries: &[(String, Yaml)], written: &HashMap<&str, &str>) -> String {
    let mut out = String::from("---\n");
    for (key, value) in entries {
        match value {
            Yaml::Null => out += &format!("{key}:\n"),
            Yaml::List(items) => {
                out += &format!("{key}:\n");
                for item in items {
                    out += &format!("  - {}\n", scalar_text(item));
                }
            }
            Yaml::Map(sub) => {
                out += &format!("{key}:\n");
                for line in yaml::emit_document(&Yaml::Map(sub.clone())).lines() {
                    out += &format!("  {line}\n");
                }
            }
            other => {
                let text = match (other, written.get(key.as_str())) {
                    (Yaml::Int(_) | Yaml::Float(_), Some(text)) => text.to_string(),
                    _ => scalar_text(other),
                };
                out += &format!("{key}: {text}\n");
            }
        }
    }
    out + "---\n"
}

#[cfg(all(test, feature = "csv"))]
mod tests {
    use super::*;
    use serde_json::json;

    fn hs(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    fn row(pairs: &[(&str, &str)]) -> Map<String, Json> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), json!(v)))
            .collect()
    }

    #[test]
    fn frontmatter_keeps_column_order_and_scalar_rules() {
        let row = row(&[
            ("Title", "My First Note"),
            ("Completed", "true"),
            ("Priority", ""),
            ("Rating", "8.5"),
            ("Count", "42"),
            ("Date", "2024-01-15"),
            ("Tags", "a b"),
        ]);
        let headers = [
            "Title",
            "Completed",
            "Priority",
            "Rating",
            "Count",
            "Date",
            "Tags",
        ];
        let text = generate_frontmatter(&row, &hs(&headers));
        assert_eq!(
            text,
            [
                "---",
                "Title: \"My First Note\"",
                "Completed: true",
                "Priority: ",
                "Rating: 8.5",
                "Count: 42",
                "Date: \"2024-01-15\"",
                "Tags: \"a b\"",
                "---",
            ]
            .join("\n")
        );
    }

    #[test]
    fn frontmatter_matches_the_shared_template_generator_up_to_order() {
        let row = row(&[
            ("Title", "Example"),
            ("Notes/Extra", "Ready"),
            ("Price ($)", "12"),
        ]);
        let headers = ["Price ($)", "Notes/Extra", "Title"];
        let header_refs: Vec<&str> = headers.to_vec();
        let config = crate::template::default_template_config(&header_refs, |header| {
            sanitize_yaml_key(header).trim().to_string()
        });
        let shared = crate::template::generate_frontmatter(
            &row_strings(&row),
            &config.property_names,
            &config.property_values,
        );
        let mine = generate_frontmatter(&row, &hs(&headers));
        assert_eq!(mine.lines().count(), shared.lines().count());
        let mut a: Vec<&str> = mine.lines().collect();
        let mut b: Vec<&str> = shared.lines().collect();
        a.sort_unstable();
        b.sort_unstable();
        assert_eq!(a, b);
    }

    #[test]
    fn every_column_gets_a_property_of_its_own() {
        assert_eq!(
            property_names(&hs(&[
                "Имя",
                "Город у",
                "Größe",
                "Price ($)",
                "Price (€)",
                "price 2",
                "PRICE",
                "Two\nlines",
                "- dash",
                "%",
                "",
            ])),
            [
                "Имя",
                "Город у",
                "Größe",
                "Price",
                "Price 3",
                "price 2",
                "PRICE 4",
                "Two lines",
                "dash",
                "Column 10",
                "",
            ]
        );
        let row = row(&[("Город у", "Paris"), ("Price ($)", "1"), ("Price (€)", "2")]);
        assert_eq!(
            generate_frontmatter(&row, &hs(&["Город у", "Price ($)", "Price (€)"])),
            "---\nГород у: \"Paris\"\nPrice: 1\nPrice 2: 2\n---"
        );
    }

    #[test]
    fn codes_keep_their_zeros_and_signs() {
        // With a tag the block is re-serialized, without one it is not.
        for (tags, end) in [("a b", "Tags:\n  - a\n  - b\n"), ("", "Tags: \n")] {
            let row = row(&[
                ("Zip", "01234"),
                ("Phone", "+15551234567"),
                ("Id", "12345678901234567890123"),
                ("Ver", "1.10"),
                ("Cost", "10.00"),
                ("Count", "3"),
                ("Tags", tags),
            ]);
            let headers = hs(&["Zip", "Phone", "Id", "Ver", "Cost", "Count", "Tags"]);
            assert_eq!(
                convert_note_content(&row, &headers),
                format!(
                    "---\nZip: \"01234\"\nPhone: \"+15551234567\"\n\
                     Id: \"12345678901234567890123\"\nVer: 1.10\nCost: 10.00\n\
                     Count: 3\n{end}---\n\n"
                )
            );
        }
        let row = row(&[("Tags", "1.10")]);
        let content = convert_note_content(&row, &hs(&["Tags"]));
        assert_eq!(content, "---\nTags:\n  - \"1.10\"\n---\n\n");
    }

    #[test]
    fn normalization_splits_tags_and_requotes_nothing() {
        let row = row(&[
            ("Title", "My First Note"),
            ("Category", "Work"),
            ("Tags", "project planning"),
            ("Priority", ""),
            ("Completed", "true"),
        ]);
        let content = convert_note_content(
            &row,
            &hs(&["Title", "Category", "Tags", "Priority", "Completed"]),
        );
        assert_eq!(
            content,
            "---\n\
             Title: My First Note\n\
             Category: Work\n\
             Tags:\n\
             \x20 - project\n\
             \x20 - planning\n\
             Priority:\n\
             Completed: true\n\
             ---\n\n"
        );
    }

    #[test]
    fn content_without_list_changes_stays_raw() {
        let row = row(&[("Product", "Cheese"), ("Price", "1,50")]);
        let content = convert_note_content(&row, &hs(&["Product", "Price"]));
        assert_eq!(
            content,
            "---\nProduct: \"Cheese\"\nPrice: \"1,50\"\n---\n\n"
        );
    }

    #[test]
    fn an_empty_list_property_leaves_the_file_raw() {
        let row = row(&[("Title", "T"), ("Tags", "")]);
        let content = convert_note_content(&row, &hs(&["Title", "Tags"]));
        assert_eq!(content, "---\nTitle: \"T\"\nTags: \n---\n\n");
    }

    #[test]
    fn flow_lists_split_quote_aware() {
        let row = row(&[("Aliases", "[\"Doe, John\", \"John Doe\"]")]);
        let content = convert_note_content(&row, &hs(&["Aliases"]));
        // Block-sequence items keep plain style; commas only quote in flow
        // context, which is how the shared YAML emitter writes them.
        assert!(content.contains("Aliases:\n  - Doe, John\n  - John Doe\n"));
    }

    #[test]
    fn tags_strip_hashes_and_split_on_commas() {
        let row = row(&[("Tags", "#travel, #wishlist #reference")]);
        let content = convert_note_content(&row, &hs(&["Tags"]));
        assert!(content.contains("Tags:\n  - travel\n  - wishlist\n  - reference\n"));
    }

    #[test]
    fn cssclasses_split_on_spaces_and_commas() {
        let row = row(&[("cssclasses", "wide, dashboard compact")]);
        let content = convert_note_content(&row, &hs(&["cssclasses"]));
        assert!(content.contains("cssclasses:\n  - wide\n  - dashboard\n  - compact\n"));
    }

    #[test]
    fn multiline_content_becomes_a_literal_block_when_reserialized() {
        let row = row(&[
            ("Title", "Planning"),
            ("Tags", "planning strategy"),
            ("Content", "Multi-line\ncontent goes\nhere."),
        ]);
        let content = convert_note_content(&row, &hs(&["Title", "Tags", "Content"]));
        assert!(content.contains("Content: |-\n  Multi-line\n  content goes\n  here.\n"));
        assert!(content.starts_with("---\nTitle: Planning\nTags:"));
    }

    #[test]
    fn content_without_frontmatter_is_untouched() {
        assert_eq!(normalize_list_properties("plain body"), "plain body");
        assert_eq!(
            normalize_list_properties("---\n[1, 2]\n---\nbody"),
            "---\n[1, 2]\n---\nbody"
        );
    }

    #[test]
    fn split_flow_list_handles_escapes_and_unbalanced_quotes() {
        assert_eq!(
            split_flow_list("\"a\", 'it''s', b"),
            Some(vec!["a".into(), "it's".into(), "b".into()])
        );
        assert_eq!(split_flow_list("\"unterminated"), None);
    }

    #[test]
    fn tag_items_collapse_whitespace_around_hyphens() {
        assert_eq!(compact_tag_item("a b"), "a-b");
        assert_eq!(compact_tag_item("a - b"), "a-b");
        assert_eq!(compact_tag_item("a -b"), "a-b");
        assert_eq!(compact_tag_item(" - x"), "-x");
        assert_eq!(compact_tag_item("new zealand"), "new-zealand");
    }
}
