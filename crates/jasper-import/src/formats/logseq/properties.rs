//! Page properties: leading `key:: value` lines become frontmatter,
//! block properties that cannot translate are dropped, and
//! `heading::` becomes a heading (port of `properties.ts`).

use crate::markdown_output::outside_markdown_fences;
use std::collections::HashSet;

/// One emitted property: a scalar, a list, or a literal (already
/// YAML-safe) value, under its key.
#[derive(Debug, Clone)]
pub(crate) struct PageProperty {
    pub key: String,
    pub kind: PropertyKind,
}

#[derive(Debug, Clone)]
pub(crate) enum PropertyKind {
    Value(String),
    Items(Vec<String>),
    Literal(String),
}

/// `(key, value)` of a `key:: value` line at the start of a line.
pub(crate) fn parse_property_line(line: &str) -> Option<(&str, &str)> {
    let key_end = line
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        .map(|(idx, c)| idx + c.len_utf8())
        .last()?;
    if key_end == 0 || !line[key_end..].starts_with("::") {
        return None;
    }
    let value = &line[key_end + 2..];
    let value = value.strip_prefix(' ').unwrap_or(value);
    Some((&line[..key_end], value))
}

/// Key of a `(\s*)(- )?(key):: value` block-level property line.
fn parse_block_property_line(line: &str) -> Option<&str> {
    let indented = line.trim_start_matches([' ', '\t']);
    let after_bullet = indented.strip_prefix("- ").unwrap_or(indented);
    parse_property_line(after_bullet).map(|(key, _)| key)
}

const ALWAYS_DROP_BLOCK_PROPS: [&str; 15] = [
    "alias",
    "aliases",
    "collapsed",
    "background-color",
    "heading",
    "query-table",
    "query-properties",
    "query-sort-by",
    "query-sort-desc",
    "query-flag",
    "filters",
    "public",
    "exclude-from-graph-view",
    "template",
    "template-including-parent",
];

const ALWAYS_DROP_PAGE_PROPS: [&str; 9] = [
    "collapsed",
    "filters",
    "background-color",
    "heading",
    "public",
    "exclude-from-graph-view",
    "icon",
    "template",
    "template-including-parent",
];

fn is_always_dropped_by_prefix(key: &str) -> bool {
    key.starts_with("hl-")
        || key.starts_with("ls-")
        || key.starts_with("logseq.")
        || key.starts_with("query-")
}

fn is_always_dropped_block_prop(key: &str) -> bool {
    is_always_dropped_by_prefix(key) || ALWAYS_DROP_BLOCK_PROPS.contains(&key)
}

fn is_always_dropped_page_prop(key: &str) -> bool {
    is_always_dropped_by_prefix(key) || ALWAYS_DROP_PAGE_PROPS.contains(&key)
}

/// Split a comma-separated property value on commas that sit outside
/// `[[...]]` pairs.
pub(crate) fn split_list(value: &str) -> Vec<String> {
    let bytes = value.as_bytes();
    let mut items = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = bytes[i];
        if ch == b'[' && bytes.get(i + 1) == Some(&b'[') {
            depth += 1;
            current.push('[');
            i += 1;
            continue;
        }
        if ch == b']' && i > 0 && bytes[i - 1] == b']' && depth > 0 {
            depth -= 1;
            current.push(']');
            i += 1;
            continue;
        }
        if ch == b',' && depth == 0 {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                items.push(trimmed.to_string());
            }
            current.clear();
        } else {
            let ch_len = value[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            current.push_str(&value[i..i + ch_len]);
            i += ch_len;
            continue;
        }
        i += 1;
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        items.push(trimmed.to_string());
    }
    items
}

fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        if c == '\\' || c == '"' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn is_yaml_bool(value: &str) -> bool {
    matches!(
        value.to_lowercase().as_str(),
        "yes" | "no" | "true" | "false" | "on" | "off"
    )
}

fn is_yaml_number(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut at = 0usize;
    if matches!(bytes.first(), Some(b'-') | Some(b'+')) {
        at = 1;
    }
    // `0x`/`0o`/`0b` prefixes count as numeric-looking.
    if bytes.len() >= at + 2
        && bytes[at] == b'0'
        && matches!(bytes[at + 1], b'x' | b'X' | b'o' | b'O' | b'b' | b'B')
    {
        return true;
    }
    let mut int_digits = 0usize;
    while at < bytes.len() && bytes[at].is_ascii_digit() {
        at += 1;
        int_digits += 1;
    }
    let mut frac_digits = 0usize;
    if bytes.get(at) == Some(&b'.') {
        at += 1;
        while at < bytes.len() && bytes[at].is_ascii_digit() {
            at += 1;
            frac_digits += 1;
        }
    }
    if int_digits == 0 && frac_digits == 0 {
        return false;
    }
    if bytes.get(at) == Some(&b'.') {
        // `1.` style trailing dot still matches the pattern.
        at += 1;
    }
    if matches!(bytes.get(at), Some(b'e') | Some(b'E')) {
        at += 1;
        if matches!(bytes.get(at), Some(b'-') | Some(b'+')) {
            at += 1;
        }
        let mut exp_digits = 0usize;
        while at < bytes.len() && bytes[at].is_ascii_digit() {
            at += 1;
            exp_digits += 1;
        }
        if exp_digits == 0 {
            return false;
        }
    }
    at == bytes.len()
}

fn needs_quoting(value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    let first = value.chars().next().unwrap();
    if "#[]{},>|*&!@`%".contains(first) {
        return true;
    }
    if first == '"' || first == '\'' {
        return true;
    }
    let mut chars = value.chars();
    if matches!(chars.next(), Some('-' | '?'))
        && matches!(chars.next(), None | Some(' ') | Some('\t'))
    {
        return true;
    }
    if value.ends_with(':') || value.contains(": ") {
        return true;
    }
    // `value.replace(/\s#/.test)` — whitespace followed by `#`.
    let bytes = value.as_bytes();
    for idx in 1..bytes.len() {
        if bytes[idx] == b'#' && (bytes[idx - 1] == b' ' || bytes[idx - 1] == b'\t') {
            return true;
        }
    }
    if is_yaml_bool(value) {
        return true;
    }
    if is_yaml_number(value) {
        return true;
    }
    // A zero before another digit.
    if bytes.len() >= 2 && bytes[0] == b'0' && bytes[1].is_ascii_digit() {
        return true;
    }
    false
}

fn yaml_list_item(value: &str) -> String {
    if needs_quoting(value) {
        format!("  - {}", quote(value))
    } else {
        format!("  - {value}")
    }
}

fn extract_iso_date(value: &str) -> Option<String> {
    let clean = value.trim_start_matches("[[").trim_end_matches("]]").trim();
    if clean.contains("{{") {
        return None;
    }
    let b = clean.as_bytes();
    if b.len() == 10
        && b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[4] == b'-'
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[7] == b'-'
        && b[8..10].iter().all(|c| c.is_ascii_digit())
    {
        return Some(clean.to_string());
    }
    None
}

fn strip_wiki_brackets(value: &str) -> String {
    if let Some(inner) = value.strip_prefix("[[") {
        if let Some(inner) = inner.strip_suffix("]]") {
            return inner.to_string();
        }
    }
    value.to_string()
}

fn tags_from_item(item: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut rest = String::new();
    let bytes = item.as_bytes();
    let mut closer = crate::scan::ForwardFind::new("]]");
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'[' && bytes.get(i + 1) == Some(&b'[') {
            if let Some(end_abs) = closer.find(item, i + 2) {
                tokens.push(item[i + 2..end_abs].trim().to_string());
                rest.push(' ');
                i = end_abs + 2;
                continue;
            }
        }
        let ch_len = item[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        rest.push_str(&item[i..i + ch_len]);
        i += ch_len;
    }
    for part in rest.split_whitespace() {
        let t = part.trim_start_matches('#').trim();
        if !t.is_empty() {
            tokens.push(t.to_string());
        }
    }
    tokens
}

fn emit_property(
    key: &str,
    value: &str,
    aliases: &mut Vec<String>,
    drop_tags: &HashSet<String>,
    comma_separated_properties: &HashSet<String>,
) -> Option<PropertyKind> {
    if value.trim().is_empty() {
        return None;
    }

    if key == "alias" || key == "aliases" {
        for item in split_list(value) {
            aliases.push(strip_wiki_brackets(&item));
        }
        return None;
    }
    if key == "tags" {
        let mut items: Vec<String> = Vec::new();
        for item in split_list(value) {
            for tag in tags_from_item(&item) {
                if !drop_tags.contains(&tag) {
                    items.push(tag);
                }
            }
        }
        if items.is_empty() {
            return None;
        }
        return Some(PropertyKind::Items(items));
    }
    if is_always_dropped_page_prop(key) {
        return None;
    }

    if (key == "created" || key == "updated") && value.contains("[[") {
        if let Some(iso) = extract_iso_date(value) {
            return Some(PropertyKind::Literal(iso));
        }
    }

    let parts = split_list(value);
    if (value.contains("[[") || comma_separated_properties.contains(&key.to_lowercase()))
        && parts.len() > 1
    {
        return Some(PropertyKind::Items(parts));
    }
    Some(PropertyKind::Value(value.to_string()))
}

/// Render properties as a frontmatter block. Links are rewritten before
/// quoting, since a page name may hold a character the quoting must
/// escape.
pub(crate) fn properties_yaml(
    properties: &[PageProperty],
    rewrite: &mut dyn FnMut(&str) -> String,
) -> String {
    if properties.is_empty() {
        return String::new();
    }
    let mut lines: Vec<String> = Vec::new();
    for property in properties {
        match &property.kind {
            PropertyKind::Items(items) => {
                lines.push(format!("{}:", property.key));
                for item in items {
                    lines.push(yaml_list_item(&rewrite(item)));
                }
            }
            PropertyKind::Literal(literal) => {
                lines.push(format!("{}: {literal}", property.key));
            }
            PropertyKind::Value(value) => {
                let value = rewrite(value);
                if value.contains("[[") || needs_quoting(&value) {
                    lines.push(format!("{}: {}", property.key, quote(&value)));
                } else {
                    lines.push(format!("{}: {value}", property.key));
                }
            }
        }
    }
    let mut out = String::from("---\n");
    for line in lines {
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("---");
    out
}

/// A page's leading property lines and their extracted shapes.
pub(crate) struct PageProperties {
    /// The frontmatter the properties render to (kept for parity with
    /// the reference's `LocalResult.yaml`; the final note re-renders
    /// with rewritten links).
    #[allow(dead_code)]
    pub yaml: String,
    pub properties: Vec<PageProperty>,
    pub body: String,
    pub raw: Vec<(String, String)>,
}

pub(crate) struct ExtractOptions<'a> {
    pub drop_tags: &'a HashSet<String>,
    pub comma_separated_properties: &'a HashSet<String>,
}

pub(crate) fn extract_page_properties(content: &str, opts: ExtractOptions<'_>) -> PageProperties {
    let lines: Vec<&str> = content.split('\n').collect();
    let mut raw: Vec<(String, String)> = Vec::new();
    let mut prop_slots: Vec<PageProperty> = Vec::new();
    let mut aliases: Vec<String> = Vec::new();

    let mut i = 0usize;
    while i < lines.len() {
        let Some((key, value)) = parse_property_line(lines[i]) else {
            break;
        };
        let value = value.trim().to_string();
        if let Some(slot) = raw.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = value.clone();
        } else {
            raw.push((key.to_string(), value.clone()));
        }
        if key == "title" {
            i += 1;
            continue;
        }
        if let Some(emitted) = emit_property(
            key,
            &value,
            &mut aliases,
            opts.drop_tags,
            opts.comma_separated_properties,
        ) {
            // First occurrence wins the position, the last value wins
            // the slot.
            if let Some(slot) = prop_slots.iter_mut().find(|p| p.key == key) {
                slot.kind = emitted;
            } else {
                prop_slots.push(PageProperty {
                    key: key.to_string(),
                    kind: emitted,
                });
            }
        }
        i += 1;
    }

    if let Some((_, title)) = raw.iter().find(|(k, _)| k == "title") {
        let title_alias = strip_wiki_brackets(title).trim().to_string();
        if !title_alias.is_empty() {
            aliases.push(title_alias);
        }
    }

    while i < lines.len() && lines[i].trim().is_empty() {
        i += 1;
    }
    let body = lines[i..].join("\n");

    let mut properties: Vec<PageProperty> = Vec::new();
    if !aliases.is_empty() {
        properties.push(PageProperty {
            key: "aliases".to_string(),
            kind: PropertyKind::Items(aliases),
        });
    }
    properties.extend(prop_slots);

    let yaml = properties_yaml(&properties, &mut |value| value.to_string());
    PageProperties {
        yaml,
        properties,
        body,
        raw,
    }
}

/// Whether [`remove_leftover_block_properties`] removes this line.
pub(crate) fn is_dropped_block_property_line(line: &str) -> bool {
    parse_block_property_line(line).is_some_and(is_always_dropped_block_prop)
}

/// Drop block properties that have no destination-vault meaning.
pub(crate) fn remove_leftover_block_properties(content: &str) -> String {
    outside_markdown_fences(content, &mut |segment| {
        segment
            .split('\n')
            .filter(|line| !is_dropped_block_property_line(line))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// `heading:: 2` turns the preceding bullet into a heading.
pub(crate) fn convert_heading_property(content: &str) -> String {
    outside_markdown_fences(content, &mut |segment| {
        let lines: Vec<&str> = segment.split('\n').collect();
        let mut out: Vec<String> = Vec::with_capacity(lines.len());
        let mut last_bullet_index: isize = -1;
        for line in lines {
            // `^\s*heading:: ?(.*)$` — every match drops its line.
            let trimmed = line.trim_start();
            if let Some(value) = trimmed.strip_prefix("heading::") {
                let value = value.strip_prefix(' ').unwrap_or(value);
                let digits: String = value.chars().take_while(|c| c.is_ascii_digit()).collect();
                if let Ok(level) = digits.parse::<usize>() {
                    if (1..=6).contains(&level) && last_bullet_index >= 0 {
                        let idx = last_bullet_index as usize;
                        // `^(\s*)- ` -> `$1- ### ` (the dash is part of
                        // the marker, not the indent).
                        let trimmed_bullet = out[idx].trim_start_matches([' ', '\t']);
                        if let Some(stripped) = trimmed_bullet.strip_prefix("- ") {
                            let indent = &out[idx][..out[idx].len() - trimmed_bullet.len()];
                            out[idx] = format!("{indent}- {} {stripped}", "#".repeat(level));
                        }
                    }
                }
                continue;
            }
            if line.trim_start().starts_with("- ") {
                last_bullet_index = out.len() as isize;
            }
            out.push(line.to_string());
        }
        out.join("\n")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract(content: &str) -> PageProperties {
        extract_page_properties(
            content,
            ExtractOptions {
                drop_tags: &HashSet::new(),
                comma_separated_properties: &HashSet::new(),
            },
        )
    }

    #[test]
    fn splits_lists_on_top_level_commas() {
        assert_eq!(split_list("a, b"), vec!["a", "b"]);
        assert_eq!(split_list("[[a, b]], c"), vec!["[[a, b]]", "c"]);
        assert_eq!(split_list("solo"), vec!["solo"]);
        assert_eq!(split_list(""), Vec::<String>::new());
    }

    #[test]
    fn extracts_leading_properties_into_yaml() {
        let props = extract("title:: T\ntags:: #a, [[b c]]\nalias:: [[X]], y\n\n- body");
        assert!(props.yaml.contains("aliases:"));
        assert!(props.yaml.contains("  - X"));
        assert!(props.yaml.contains("  - y"));
        assert!(props.yaml.contains("tags:"));
        assert!(props.yaml.contains("  - a"));
        assert!(props.yaml.contains("  - b c"));
        assert_eq!(props.body, "- body");
        assert_eq!(props.raw.iter().find(|(k, _)| k == "title").unwrap().1, "T");
    }

    #[test]
    fn title_becomes_alias_only() {
        let props = extract("title:: [[Real Page]]\n\n- body");
        assert!(props.yaml.contains("- Real Page"));
        assert!(!props.yaml.contains("title:"));
    }

    #[test]
    fn dropped_page_properties() {
        let props = extract("collapsed:: true\nicon:: x\nlogseq.foo:: 1\nkept:: yes\n\n- b");
        assert!(props.yaml.contains("kept:"));
        assert!(!props.yaml.contains("collapsed"));
        assert!(!props.yaml.contains("icon"));
        assert!(!props.yaml.contains("logseq.foo"));
    }

    #[test]
    fn yaml_quoting_rules() {
        let props = extract("num:: 42\nflag:: true\ntext:: hello world\nlink:: [[Page]]\n\n- b");
        // YAML-ambiguous scalars quote, numbers included.
        assert!(props.yaml.contains("num: \"42\""));
        assert!(props.yaml.contains("flag: \"true\""));
        assert!(props.yaml.contains("text: hello world"));
        assert!(props.yaml.contains("link: \"[[Page]]\""));
    }

    #[test]
    fn created_uses_literal_date() {
        let props = extract("created:: [[2024-06-01]]\n\n- b");
        assert!(props.yaml.contains("created: 2024-06-01"));
    }

    #[test]
    fn comma_separated_config_makes_lists() {
        let mut separated = HashSet::new();
        separated.insert("authors".to_string());
        let props = extract_page_properties(
            "authors:: Alice, Bob\n\n- b",
            ExtractOptions {
                drop_tags: &HashSet::new(),
                comma_separated_properties: &separated,
            },
        );
        assert!(props.yaml.contains("authors:\n  - Alice\n  - Bob"));
    }

    #[test]
    fn removes_leftover_block_properties() {
        let content =
            "- item\n  template:: x\n  hl-color:: red\n  custom:: kept\n```\n  alias:: stays\n```";
        let out = remove_leftover_block_properties(content);
        assert!(!out.contains("template::"));
        assert!(!out.contains("hl-color::"));
        assert!(out.contains("custom:: kept"));
        // Fenced content untouched.
        assert!(out.contains("  alias:: stays"));
    }

    #[test]
    fn heading_property_upgrades_bullets() {
        let out = convert_heading_property("- Title\n  heading:: 2\n- plain");
        assert_eq!(out, "- ## Title\n- plain");
        // Out of range levels drop the line but keep the bullet.
        let out = convert_heading_property("- Title\n  heading:: 9\n- plain");
        assert_eq!(out, "- Title\n- plain");
    }

    #[test]
    fn values_that_start_with_a_yaml_indicator_are_quoted() {
        let props = extract("discount:: %50\nodd:: ,x\nmood:: ? unsure\n\n- b");
        assert!(props.yaml.contains("discount: \"%50\""), "{}", props.yaml);
        assert!(props.yaml.contains("odd: \",x\""), "{}", props.yaml);
        assert!(props.yaml.contains("mood: \"? unsure\""), "{}", props.yaml);
    }
}
