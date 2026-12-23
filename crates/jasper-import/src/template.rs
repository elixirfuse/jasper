//! Note template engine: renders `{{variable}}` placeholders against source
//! data when notes are written (port of the reference `note-template.ts`
//! variable model and `template.ts` field/config model).
//!
//! Placeholder semantics: unknown variables render as empty, unmatched or
//! escaped braces stay literal, dotted paths traverse nested maps (an exact
//! variable name always wins over dot traversal), and `source["column
//! name"]` reaches source keys that are not valid dotted paths. A `|`
//! chain applies the small filter set the default templates rely on
//! (`trim`, `upper`, `lower`, `yaml`, `yaml_property:"…"`, `date:"…"`);
//! unknown filters pass the value through.

use crate::time::{iso8601_from_unix_ms, FileTimes};
use serde_json::{Map, Value as Json};
use std::collections::BTreeMap;

/// Build the base variable namespace for a note about to be written.
/// Common variables override source collisions; source values remain
/// reachable under `{{source.*}}` / `{{properties.*}}`.
pub fn base_variables(
    title: &str,
    target_path: &str,
    content: &str,
    times: FileTimes,
    importer_id: &str,
) -> Map<String, Json> {
    let now = iso8601_from_unix_ms(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
    );
    let (parent, basename) = match target_path.rfind('/') {
        Some(idx) => (
            target_path[..idx].to_string(),
            target_path[idx + 1..].to_string(),
        ),
        None => (String::new(), target_path.to_string()),
    };

    let (parsed_frontmatter, body) = parse_front_matter_or_content(content);

    let mut vars = Map::new();
    vars.insert("title".into(), Json::String(title.to_string()));
    vars.insert("noteName".into(), Json::String(basename));
    vars.insert("path".into(), Json::String(target_path.to_string()));
    vars.insert("folder".into(), Json::String(parent));
    vars.insert("content".into(), Json::String(content.to_string()));
    vars.insert("body".into(), Json::String(body));
    vars.insert("properties".into(), Json::Object(parsed_frontmatter));
    vars.insert("date".into(), Json::String(now.clone()));
    vars.insert("time".into(), Json::String(now));
    vars.insert(
        "ctime".into(),
        Json::String(
            times
                .created_ms
                .map(iso8601_from_unix_ms)
                .unwrap_or_default(),
        ),
    );
    vars.insert(
        "mtime".into(),
        Json::String(
            times
                .modified_ms
                .map(iso8601_from_unix_ms)
                .unwrap_or_default(),
        ),
    );
    vars.insert("importer".into(), Json::String(importer_id.to_string()));
    vars.insert("sourceId".into(), Json::String(String::new()));
    vars
}

fn parse_front_matter_or_content(content: &str) -> (Map<String, Json>, String) {
    match crate::util::parse_front_matter_block(content) {
        Some((front_matter, body)) => (front_matter, body),
        None => (Map::new(), content.to_string()),
    }
}

/// The full variable namespace a note template renders against: source
/// values (frontmatter properties overlaid with importer-provided fields)
/// spread at top level first, then the common variables above them.
#[allow(clippy::too_many_arguments)]
pub fn note_template_variables(
    title: &str,
    target_path: &str,
    content: &str,
    provided: &Map<String, Json>,
    source_id: &str,
    times: FileTimes,
    importer_id: &str,
) -> Map<String, Json> {
    let (properties, _) = parse_front_matter_or_content(content);
    let mut source = properties.clone();
    for (k, v) in provided {
        source.insert(k.clone(), v.clone());
    }
    let mut vars = Map::new();
    for (k, v) in &source {
        vars.insert(k.clone(), v.clone());
        vars.insert(format!("source.{k}"), v.clone());
    }
    let common = base_variables(title, target_path, content, times, importer_id);
    vars.extend(common);
    vars.insert("properties".into(), Json::Object(properties));
    vars.insert("source".into(), Json::Object(source));
    vars.insert("sourceId".into(), Json::String(source_id.to_string()));
    vars
}

/// Render a note template against the full namespace for one note
/// (the reference `applyNoteTemplate` flow in one call).
#[allow(clippy::too_many_arguments)]
pub fn render_note_template(
    template: &str,
    title: &str,
    target_path: &str,
    content: &str,
    provided: &Map<String, Json>,
    source_id: &str,
    times: FileTimes,
    importer_id: &str,
) -> String {
    let vars = note_template_variables(
        title,
        target_path,
        content,
        provided,
        source_id,
        times,
        importer_id,
    );
    render_template(template, &vars)
}

/// Merge source variables into a namespace: keys land at top level and
/// under `source` / `source.<key>`.
pub fn merge_variables(target: &mut Map<String, Json>, source: &Map<String, Json>) {
    let source_obj = Json::Object(source.clone());
    target.insert("source".into(), source_obj);
    for (k, v) in source {
        target.insert(k.clone(), v.clone());
        let sub_key = format!("source.{k}");
        target.insert(sub_key, v.clone());
    }
}

/// Look up a variable: an exact name (which may itself contain dots) wins
/// over treating dots as nested paths.
fn lookup<'a>(vars: &'a Map<String, Json>, path: &str) -> Option<&'a Json> {
    if let Some(value) = vars.get(path) {
        return Some(value);
    }
    let mut parts = path.split('.');
    let first = parts.next()?;
    if first.is_empty() {
        return None;
    }
    let mut value = vars.get(first)?;
    for part in parts {
        value = value.as_object()?.get(part)?;
    }
    Some(value)
}

fn lookup_owned(vars: &Map<String, Json>, path: &str) -> Option<Json> {
    lookup(vars, path).cloned()
}

/// Locates `{{...}}` placeholders in one left-to-right pass. The next `}}`
/// and next `}` are cached by absolute offset: searching from every `{{`
/// afresh was quadratic on templates with many unclosed `{{` (CSV headers
/// reach templates verbatim).
#[derive(Default)]
struct PlaceholderScan {
    next_close: Option<Option<usize>>,
    next_brace: Option<Option<usize>>,
}

impl PlaceholderScan {
    /// For a `{{` at byte `open`: `Ok(Some(end))` when `template[open+2..end]`
    /// is a candidate body with no `}` inside, `Ok(None)` when this `{{` is
    /// literal, `Err(())` when no `}}` remains anywhere after it.
    fn body_end(&mut self, template: &str, open: usize) -> std::result::Result<Option<usize>, ()> {
        let from = open + 2;
        if self.next_close.is_none_or(|c| c.is_some_and(|c| c < from)) {
            self.next_close = Some(template[from..].find("}}").map(|r| from + r));
        }
        let Some(Some(close)) = self.next_close else {
            return Err(());
        };
        if self.next_brace.is_none_or(|b| b.is_some_and(|b| b < from)) {
            self.next_brace = Some(template[from..].find('}').map(|r| from + r));
        }
        // A `}` before the closing `}}` means the body holds a brace.
        let brace_inside = matches!(self.next_brace, Some(Some(b)) if b < close);
        Ok(if brace_inside { None } else { Some(close) })
    }
}

/// Render a template string, replacing `{{var}}`, `{{ source.key }}` and
/// `{{source["column name"] | filter}}` placeholders. Unknown variables
/// render as empty strings; a missing closing brace leaves the text
/// unchanged.
pub fn render_template(template: &str, vars: &Map<String, Json>) -> String {
    render_with_title(template, vars, None)
}

/// Cap on rendered template output size so repeating `{{content}}` cannot OOM.
const MAX_TEMPLATE_OUTPUT_BYTES: usize = 32 * 1024 * 1024; // 32 MiB

/// Render with an explicit `{{title}}` override (used for title templates
/// where the fallback title should not leak into the output).
pub fn render_with_title(
    template: &str,
    vars: &Map<String, Json>,
    title_override: Option<&str>,
) -> String {
    let mut out = String::with_capacity(template.len().min(MAX_TEMPLATE_OUTPUT_BYTES));
    let bytes = template.as_bytes();
    let mut scan = PlaceholderScan::default();
    let mut i = 0usize;
    while i < bytes.len() && out.len() < MAX_TEMPLATE_OUTPUT_BYTES {
        if bytes[i] == b'{' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            match scan.body_end(template, i) {
                Err(()) => {
                    // No `}}` remains: the rest is literal text.
                    let rest = &template[i..];
                    let take = rest.len().min(MAX_TEMPLATE_OUTPUT_BYTES - out.len());
                    let mut end = take;
                    while !rest.is_char_boundary(end) {
                        end -= 1;
                    }
                    out.push_str(&rest[..end]);
                    break;
                }
                Ok(Some(end)) => {
                    let trimmed = template[i + 2..end].trim();
                    // An empty placeholder or one holding a bare `}` is not
                    // a variable; leave the braces literal.
                    if !trimmed.is_empty() {
                        let rendered = render_placeholder(trimmed, vars, title_override);
                        let avail = MAX_TEMPLATE_OUTPUT_BYTES.saturating_sub(out.len());
                        if rendered.len() <= avail {
                            out.push_str(&rendered);
                        } else {
                            let mut cut = avail;
                            while !rendered.is_char_boundary(cut) {
                                cut -= 1;
                            }
                            out.push_str(&rendered[..cut]);
                            break;
                        }
                        i = end + 2;
                        continue;
                    }
                }
                Ok(None) => {}
            }
        }
        // Advance one char (respect UTF-8 boundaries).
        let ch_len = template[i..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        out.push_str(&template[i..i + ch_len]);
        i += ch_len;
    }
    out
}

fn render_placeholder(
    inner: &str,
    vars: &Map<String, Json>,
    title_override: Option<&str>,
) -> String {
    let segments = split_filter_segments(inner);
    let expression = segments[0].trim();
    let Some(value) = resolve_value(expression, vars, title_override) else {
        return String::new();
    };
    let mut current = value;
    for segment in &segments[1..] {
        current = apply_filter(current, segment.trim());
    }
    scalar_string(&current)
}

/// Resolve one variable expression: `source["column name"]` indexes the
/// source namespace, `title` honors the override, anything else is looked
/// up by exact name first and dot path second.
fn resolve_value(
    expression: &str,
    vars: &Map<String, Json>,
    title_override: Option<&str>,
) -> Option<Json> {
    if let Some(inner) = expression
        .strip_prefix("source[")
        .and_then(|rest| rest.strip_suffix(']'))
    {
        if let Ok(key) = serde_json::from_str::<String>(inner.trim()) {
            let from_source = vars
                .get("source")
                .and_then(|v| v.as_object())
                .and_then(|m| m.get(&key))
                .cloned();
            if from_source.is_some() {
                return from_source;
            }
            // Not in the source namespace: fall through to a flat lookup.
        }
        // An invalid quoted escape stays available as a literal field name.
    }
    if expression == "title" {
        if let Some(t) = title_override {
            return Some(Json::String(t.to_string()));
        }
    }
    lookup_owned(vars, expression)
}

/// Split a placeholder on `|`, ignoring separators inside quoted strings.
fn split_filter_segments(inner: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    for c in inner.chars() {
        match c {
            '\'' if !in_double => {
                in_single = !in_single;
                current.push(c);
            }
            '"' if !in_single => {
                in_double = !in_double;
                current.push(c);
            }
            '|' if !in_single && !in_double => {
                parts.push(current.clone());
                current.clear();
            }
            _ => current.push(c),
        }
    }
    parts.push(current);
    parts
}

/// How a non-string variable renders when a filter or output needs text.
fn scalar_string(value: &Json) -> String {
    match value {
        Json::String(s) => s.clone(),
        Json::Number(n) => n.to_string(),
        Json::Bool(b) => b.to_string(),
        Json::Null => String::new(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// Apply one `|`-segment filter to a variable value. Unknown filters are
/// non-fatal and pass the value through.
fn apply_filter(value: Json, spec: &str) -> Json {
    let (name, param) = filter_name_param(spec);
    match name.as_str() {
        "trim" => Json::String(scalar_string(&value).trim().to_string()),
        "upper" => Json::String(scalar_string(&value).to_uppercase()),
        "lower" => Json::String(scalar_string(&value).to_lowercase()),
        "yaml" => yaml_scalar(&value),
        "yaml_property" => Json::String(yaml_property_line(
            &param.unwrap_or_default(),
            &scalar_string(&value),
        )),
        "date" => Json::String(format_date(
            &scalar_string(&value),
            &param.unwrap_or_default(),
        )),
        _ => value,
    }
}

/// `filter` or `filter:"param"` / `filter:'param'`.
fn filter_name_param(spec: &str) -> (String, Option<String>) {
    let Some((name, raw)) = spec.split_once(':') else {
        return (spec.trim().to_string(), None);
    };
    let trimmed = raw.trim();
    let param = if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        let body = &trimmed[1..trimmed.len() - 1];
        if trimmed.starts_with('"') {
            serde_json::from_str::<String>(trimmed).unwrap_or_else(|_| unescape(body))
        } else {
            unescape(body)
        }
    } else {
        raw.to_string()
    };
    (name.trim().to_string(), Some(param))
}

/// Unescape `\\` and quote escapes left by a non-JSON quoted parameter.
fn unescape(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(e @ ('\\' | '"' | '\'')) => out.push(e),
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

/// The `yaml` filter's scalar form: strings are quoted, booleans and
/// numbers stay bare, and null renders as a YAML null.
fn yaml_scalar(value: &Json) -> Json {
    match value {
        Json::String(s) => Json::String(serde_json::to_string(s).unwrap_or_default()),
        Json::Number(_) | Json::Bool(_) => value.clone(),
        Json::Null => Json::String("null".to_string()),
        other => Json::String(serde_json::to_string(other).unwrap_or_default()),
    }
}

/// The `yaml_property` filter: one frontmatter property line, where a
/// list-shaped value (a bracketed or comma-separated string) becomes a
/// block list under the property name.
fn yaml_property_line(property: &str, value: &str) -> String {
    if property.is_empty() {
        return String::new();
    }
    let items = list_like_items(value);
    match items.len() {
        0 => format!("{property}:"),
        1 => format!("{}: {}", property, yaml_scalar_text(&items[0])),
        _ => {
            let mut out = format!("{property}:");
            for item in &items {
                out.push_str(&format!("\n  - {}", yaml_scalar_text(item)));
            }
            out
        }
    }
}

/// Split a value into list items: a bracketed list is parsed respecting
/// quotes, a comma-separated string splits on its commas.
fn list_like_items(value: &str) -> Vec<String> {
    let trimmed = value.trim();
    if let Some(inner) = trimmed
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        return split_inline_items(inner)
            .into_iter()
            .map(|item| {
                let piece = item.trim();
                serde_json::from_str::<String>(piece).unwrap_or_else(|_| piece.to_string())
            })
            .collect();
    }
    if trimmed.contains(',') {
        return split_inline_items(trimmed)
            .into_iter()
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect();
    }
    if trimmed.is_empty() {
        Vec::new()
    } else {
        vec![trimmed.to_string()]
    }
}

fn split_inline_items(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    for c in text.chars() {
        match c {
            '\'' if !in_double => {
                in_single = !in_single;
                current.push(c);
            }
            '"' if !in_single => {
                in_double = !in_double;
                current.push(c);
            }
            ',' if !in_single && !in_double => {
                parts.push(current.clone());
                current.clear();
            }
            _ => current.push(c),
        }
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    parts
}

/// Quote a plain scalar when writing it as YAML would otherwise change it
/// (numbers, booleans, flow syntax, comment and mapping markers, commas).
fn yaml_scalar_text(s: &str) -> String {
    let needs = s.is_empty()
        || s.parse::<i64>().is_ok()
        || s.parse::<f64>().is_ok()
        || matches!(s, "true" | "false" | "null" | "~" | "True" | "False")
        || s.starts_with([
            '&', '*', '?', '|', '-', '%', '@', '!', '#', '>', '{', '[', '\'', '"', ' ',
        ])
        || s.ends_with([' ', ':'])
        || s.contains(": ")
        || s.contains(" #")
        || s.contains([',', ' ', '\t'])
        || s.contains('\n')
        // A bare CR ends a plain scalar; other controls are not allowed in one.
        || s.chars().any(|c| c.is_control())
        || s.starts_with(['[', '{'])
        || s.ends_with([']', '}']);
    if needs {
        serde_json::to_string(s).unwrap_or_default()
    } else {
        s.to_string()
    }
}

/// The `date` filter: render a parsed timestamp through a token pattern
/// (`YYYY`, `MM`, `DD`, `HH`, `mm`, `ss`). Unparseable input passes through.
fn format_date(value: &str, pattern: &str) -> String {
    let Some(ms) = crate::time::unix_ms_from_iso8601(value) else {
        return value.to_string();
    };
    // iso8601_from_unix_ms renders fixed-width UTC: YYYY-MM-DDTHH:MM:SS[.fff]Z
    let iso = iso8601_from_unix_ms(ms);
    let (year, month, day, hour, minute, second) = (
        &iso[0..4],
        &iso[5..7],
        &iso[8..10],
        &iso[11..13],
        &iso[14..16],
        &iso[17..19],
    );
    let mut out = String::with_capacity(pattern.len() + 4);
    let bytes = pattern.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &pattern[i..];
        let matched = [
            ("YYYY", year),
            ("MM", month),
            ("DD", day),
            ("HH", hour),
            ("mm", minute),
            ("ss", second),
        ]
        .into_iter()
        .find(|(token, _)| rest.starts_with(token));
        match matched {
            Some((token, replacement)) => {
                out.push_str(replacement);
                i += token.len();
            }
            None => {
                let ch = rest.chars().next().unwrap_or(' ');
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// The field/config data model (port of the reference `template.ts` and the
// CSV default-template helpers).
// ---------------------------------------------------------------------------

/// A field that can be used in templates; each corresponds to a piece of
/// data insertable with placeholder syntax.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TemplateField {
    /// Unique identifier for the field (used in placeholders like `{{title}}`).
    pub id: String,
    /// Human-readable label for the field.
    pub label: String,
    /// The source column the field draws from, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_name: Option<String>,
    /// Optional example value for preview UIs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example_value: Option<String>,
}

/// How a source key is spelled inside a placeholder: `source["name"]`,
/// with the name JSON-quoted so punctuation survives.
pub fn source_variable_expression(name: &str) -> String {
    // A raw `}` (from a hostile CSV header like `a}}b`) would close the
    // surrounding `{{...}}` early; the JSON escape decodes back to `}`.
    let quoted = serde_json::to_string(name)
        .unwrap_or_default()
        .replace('}', "\\u007d");
    format!("source[{quoted}]")
}

/// Configuration for how templates are applied during an import.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct TemplateConfig {
    /// Template for generating note titles.
    #[serde(default)]
    pub title_template: String,
    /// Template for generating note locations/paths.
    #[serde(default)]
    pub location_template: String,
    /// Maps field IDs to property names in frontmatter.
    #[serde(default)]
    pub property_names: BTreeMap<String, String>,
    /// Maps field IDs to property value templates in frontmatter.
    #[serde(default)]
    pub property_values: BTreeMap<String, String>,
    /// Template for generating note body content.
    #[serde(default)]
    pub body_template: String,
}

/// The default configuration an importer offers: every column a property,
/// the first column naming the note.
pub fn default_template_config(
    headers: &[&str],
    sanitize_key: impl Fn(&str) -> String,
) -> TemplateConfig {
    let mut property_names = BTreeMap::new();
    let mut property_values = BTreeMap::new();
    for header in headers {
        property_names.insert(header.to_string(), sanitize_key(header));
        property_values.insert(
            header.to_string(),
            format!("{{{{{}}}}}", source_variable_expression(header)),
        );
    }
    TemplateConfig {
        title_template: headers
            .first()
            .map(|h| format!("{{{{{}}}}}", source_variable_expression(h)))
            .unwrap_or_default(),
        location_template: String::new(),
        property_names,
        property_values,
        body_template: String::new(),
    }
}

/// The default note template an importer offers: every column a frontmatter
/// property, or plain content when no sanitized column name survives.
pub fn default_note_template(headers: &[&str], sanitize_key: impl Fn(&str) -> String) -> String {
    let mut lines = vec!["---".to_string()];
    for header in headers {
        let property = sanitize_key(header).trim().to_string();
        if property.is_empty() {
            continue;
        }
        lines.push(format!(
            "{{{{{} | yaml_property:{}}}}}",
            source_variable_expression(header),
            serde_json::to_string(&property).unwrap_or_default()
        ));
    }
    if lines.len() == 1 {
        return "{{content}}".to_string();
    }
    lines.push("---".to_string());
    lines.join("\n")
}

/// Keep only the characters safe for a template-generated frontmatter key:
/// word characters of any script, whitespace, and hyphens.
pub fn sanitize_yaml_key(key: &str) -> String {
    key.chars()
        .filter(|c| {
            c.is_alphanumeric()
                || matches!(c, '_' | '-')
                || c.is_whitespace()
                || is_combining_mark(*c)
        })
        .collect()
}

/// Marks that belong to the letter before them but do not count as
/// alphabetic: accents, vowel signs, viramas and nuktas, and the joiners
/// written between letters. Dropping one changes the word. The South and
/// Southeast Asian ranges are whole blocks, whose only other characters are
/// letters, digits and signs without a meaning in YAML.
fn is_combining_mark(c: char) -> bool {
    matches!(c,
        '\u{0300}'..='\u{036F}' | '\u{0483}'..='\u{0487}' | '\u{0591}'..='\u{05C7}'
        | '\u{0610}'..='\u{061A}' | '\u{064B}'..='\u{065F}' | '\u{06D6}'..='\u{06ED}'
        | '\u{0900}'..='\u{109F}' | '\u{1700}'..='\u{17FF}' | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}' | '\u{200C}' | '\u{200D}' | '\u{20D0}'..='\u{20F0}'
        | '\u{302A}'..='\u{302F}' | '\u{3099}' | '\u{309A}' | '\u{FE20}'..='\u{FE2F}'
    )
}

/// Apply a template string to a row of plain values, replacing
/// `{{fieldName}}` placeholders. Unlike the note-template renderer, an
/// unknown field keeps the whole placeholder verbatim (it may belong to a
/// later stage that knows the field).
pub fn apply_template(template: &str, data: &BTreeMap<String, String>) -> String {
    if template.is_empty() {
        return String::new();
    }
    let bytes = template.as_bytes();
    let mut out = String::with_capacity(template.len());
    let mut scan = PlaceholderScan::default();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'{' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            match scan.body_end(template, i) {
                Err(()) => {
                    // No `}}` remains: the rest is literal text.
                    out.push_str(&template[i..]);
                    break;
                }
                // The name may not contain a closing brace itself.
                Ok(Some(end)) => {
                    let field_name = template[i + 2..end].trim();
                    let resolved =
                        source_bracket_key(field_name).unwrap_or_else(|| field_name.to_string());
                    match data.get(&resolved) {
                        Some(value) => out.push_str(value),
                        None => out.push_str(&template[i..end + 2]),
                    }
                    i = end + 2;
                    continue;
                }
                Ok(None) => {}
            }
        }
        let ch_len = template[i..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        out.push_str(&template[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// The key inside `source["…"]`, when the expression has that shape.
fn source_bracket_key(expression: &str) -> Option<String> {
    let inner = expression
        .strip_prefix("source[")
        .and_then(|rest| rest.strip_suffix(']'))?;
    serde_json::from_str::<String>(inner.trim()).ok()
}

/// A string value's YAML form: empty and null-ish stay empty, booleans and
/// numbers stay bare, everything else is quoted. Complex types are not
/// supported and arrive as strings.
fn convert_to_yaml_scalar(value: &str) -> String {
    let lower = value.trim().to_lowercase();
    if lower == "null" || lower == "undefined" || value.is_empty() {
        return String::new();
    }
    if lower == "true" || lower == "false" {
        return lower;
    }
    if is_numeric_literal(value) {
        // Trimmed: the check ignores surrounding whitespace, and a newline
        // left in a bare scalar splits the property line.
        return value.trim().to_string();
    }
    serde_json::to_string(value).unwrap_or_default()
}

/// Whether a value is a number, and not a code made of digits that a
/// number would lose part of: a postal code's leading zero, a phone
/// number's `+`, a hex id, an id too long for a double. A trailing zero
/// (`10.00`) is kept by the bare text and does not make it a code.
pub(crate) fn is_numeric_literal(value: &str) -> bool {
    /// The largest integer up to which a double holds every one.
    const MAX_EXACT_INTEGER: u64 = 1 << 53;
    let trimmed = value.trim();
    let digits = trimmed.strip_prefix('-').unwrap_or(trimmed);
    // Rust's parser also takes `inf` and `nan`, and a leading `+`.
    if !digits.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return false;
    }
    if digits.len() > 1 && digits.starts_with('0') && digits.as_bytes()[1].is_ascii_digit() {
        return false;
    }
    if digits.bytes().all(|b| b.is_ascii_digit()) {
        return digits.parse().is_ok_and(|n: u64| n <= MAX_EXACT_INTEGER);
    }
    trimmed.parse::<f64>().is_ok_and(f64::is_finite)
}

/// Generate YAML frontmatter from row data using property mappings: a
/// `---`-delimited block, or the empty string when nothing maps.
pub fn generate_frontmatter(
    data: &BTreeMap<String, String>,
    property_names: &BTreeMap<String, String>,
    property_values: &BTreeMap<String, String>,
) -> String {
    if property_names.is_empty() {
        return String::new();
    }
    let mut lines = vec!["---".to_string()];
    for (field_id, property_name) in property_names {
        if property_name.is_empty() {
            continue;
        }
        let Some(value_template) = property_values.get(field_id).filter(|t| !t.is_empty()) else {
            continue;
        };
        let value = apply_template(value_template, data);
        lines.push(format!(
            "{}: {}",
            property_name,
            convert_to_yaml_scalar(&value)
        ));
    }
    lines.push("---".to_string());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn vars() -> Map<String, Json> {
        let mut v = base_variables(
            "My Note",
            "Import/My Note.md",
            "body text",
            FileTimes::default(),
            "csv",
        );
        let mut source = Map::new();
        source.insert("name".into(), json!("Row Name"));
        source.insert("qty".into(), json!(4));
        merge_variables(&mut v, &source);
        v
    }

    #[test]
    fn renders_common_variables() {
        let v = vars();
        assert_eq!(render_template("{{title}}", &v), "My Note");
        assert_eq!(render_template("{{noteName}}", &v), "My Note.md");
        assert_eq!(render_template("{{folder}}", &v), "Import");
        assert_eq!(render_template("{{body}}", &v), "body text");
        assert!(render_template("{{date}}", &v).contains("T"));
        assert_eq!(render_template("{{importer}}", &v), "csv");
        assert_eq!(render_template("{{ctime}}", &v), "");
    }

    #[test]
    fn renders_source_variables_both_ways() {
        let v = vars();
        assert_eq!(render_template("{{source.name}}", &v), "Row Name");
        assert_eq!(render_template("{{name}}", &v), "Row Name");
        assert_eq!(render_template("{{qty}}", &v), "4");
    }

    #[test]
    fn unknown_variables_render_empty() {
        let v = vars();
        assert_eq!(render_template("a{{nope}}b", &v), "ab");
    }

    #[test]
    fn unbalanced_braces_survive() {
        let v = vars();
        assert_eq!(render_template("a{{title b", &v), "a{{title b");
        assert_eq!(render_template("{{}}", &v), "{{}}");
        assert_eq!(render_template("{{a}b}}", &v), "{{a}b}}");
    }

    #[test]
    fn title_override() {
        let v = vars();
        assert_eq!(
            render_with_title("{{title}} note", &v, Some("Overridden")),
            "Overridden note"
        );
    }

    #[test]
    fn lookup_finds_dotted() {
        let v = vars();
        assert!(lookup(&v, "source.name").is_some());
        assert!(lookup(&v, "source.missing").is_none());
    }

    #[test]
    fn resolves_exact_names_before_dot_paths() {
        let mut v = Map::new();
        v.insert("First name".into(), json!("Ada"));
        v.insert("field.with.dots".into(), json!("kept whole"));
        assert_eq!(
            render_template("{{First name}} / {{field.with.dots}}", &v),
            "Ada / kept whole"
        );
    }

    #[test]
    fn resolves_quoted_source_expressions() {
        let mut v = Map::new();
        let mut source = Map::new();
        source.insert("Project: status".into(), json!("Ready"));
        v.insert("source".into(), Json::Object(source.clone()));
        assert_eq!(
            render_template("{{ source[\"Project: status\"] }}", &v),
            "Ready"
        );
        assert_eq!(
            render_template(
                "{{source[\"Project: status\"] | yaml_property:\"Project status\"}}",
                &v
            ),
            "Project status: Ready"
        );
    }

    #[test]
    fn applies_filters() {
        let mut v = Map::new();
        v.insert("title".into(), json!("  Mixed case  "));
        v.insert("published".into(), json!("2026-08-20T12:30:00Z"));
        assert_eq!(
            render_template(
                "{{ title | trim | upper }} / {{published|date:\"YYYY/MM/DD\"}}",
                &v
            ),
            "MIXED CASE / 2026/08/20"
        );
        assert_eq!(render_template("{{published|date:\"HH:mm\"}}", &v), "12:30");
        assert_eq!(render_template("{{title|lower}}", &v), "  mixed case  ");
        // Unknown filters pass the value through.
        assert_eq!(render_template("{{title|fancy}}", &v), "  Mixed case  ");
    }

    #[test]
    fn yaml_filter_quotes_string_scalars() {
        let mut v = Map::new();
        v.insert("name".into(), json!("A: value #1"));
        v.insert("count".into(), json!("42"));
        v.insert("complete".into(), json!("true"));
        v.insert("empty".into(), json!(""));
        v.insert("spaces".into(), json!(" "));
        v.insert("zip".into(), json!("007"));
        v.insert("exponent".into(), json!("1e5"));
        assert_eq!(render_template("{{name | yaml}}", &v), "\"A: value #1\"");
        assert_eq!(render_template("{{count | yaml}}", &v), "\"42\"");
        assert_eq!(render_template("{{complete | yaml}}", &v), "\"true\"");
        assert_eq!(render_template("{{empty | yaml}}", &v), "\"\"");
        assert_eq!(render_template("{{spaces | yaml}}", &v), "\" \"");
        assert_eq!(render_template("{{zip | yaml}}", &v), "\"007\"");
        assert_eq!(render_template("{{exponent | yaml}}", &v), "\"1e5\"");
    }

    #[test]
    fn yaml_property_emits_block_lists() {
        let mut v = Map::new();
        let mut source = Map::new();
        source.insert("Aliases".into(), json!("[\"Doe, John\", \"John Doe\"]"));
        v.insert("source".into(), Json::Object(source));
        let rendered = render_template("{{source[\"Aliases\"] | yaml_property:\"Aliases\"}}", &v);
        assert_eq!(rendered, "Aliases:\n  - \"Doe, John\"\n  - \"John Doe\"");
    }

    #[test]
    fn sanitize_yaml_key_strips_punctuation() {
        assert_eq!(sanitize_yaml_key("Price ($)"), "Price ");
        assert_eq!(sanitize_yaml_key("Notes/Extra"), "NotesExtra");
        assert_eq!(sanitize_yaml_key("Project: status"), "Project status");
        assert_eq!(sanitize_yaml_key("ALIASES"), "ALIASES");
        // Letters of every script stay, with the marks that belong to them.
        for key in [
            "Größe",
            "Имя",
            "名前",
            "हिन्दी",
            "e\u{301}te\u{301}",
            "می\u{200c}شود",
        ] {
            assert_eq!(sanitize_yaml_key(key), key);
        }
        assert_eq!(sanitize_yaml_key("Price (€) ⭐"), "Price  ");
    }

    #[test]
    fn generates_the_csv_note_template() {
        assert_eq!(
            default_note_template(
                &[
                    "Name",
                    "Project: status",
                    "Tags",
                    "ALIASES",
                    "cssclasses",
                    ""
                ],
                sanitize_yaml_key,
            ),
            [
                "---",
                "{{source[\"Name\"] | yaml_property:\"Name\"}}",
                "{{source[\"Project: status\"] | yaml_property:\"Project status\"}}",
                "{{source[\"Tags\"] | yaml_property:\"Tags\"}}",
                "{{source[\"ALIASES\"] | yaml_property:\"ALIASES\"}}",
                "{{source[\"cssclasses\"] | yaml_property:\"cssclasses\"}}",
                "---",
            ]
            .join("\n")
        );
        // An empty header sanitizes away, and no columns means plain content.
        assert_eq!(
            default_note_template(&[""], sanitize_yaml_key),
            "{{content}}"
        );
    }

    #[test]
    fn default_config_resolves_safe_expressions_for_punctuated_headers() {
        let config = default_template_config(&["Price ($)", "Notes/Extra"], sanitize_yaml_key);
        assert_eq!(config.title_template, "{{source[\"Price ($)\"]}}");
        assert_eq!(config.property_names["Price ($)"], "Price ");
        assert_eq!(config.property_names["Notes/Extra"], "NotesExtra");
        assert_eq!(
            config.property_values["Price ($)"],
            "{{source[\"Price ($)\"]}}"
        );

        let mut row = Map::new();
        row.insert("Price ($)".into(), Json::String("12".into()));
        row.insert("Notes/Extra".into(), Json::String("Ready".into()));
        let mut vars = Map::new();
        merge_variables(&mut vars, &row);
        assert_eq!(render_template(&config.title_template, &vars), "12");
    }

    #[test]
    fn generates_frontmatter_from_row_data() {
        let config = default_template_config(&["Title", "Notes"], sanitize_yaml_key);
        let mut data = BTreeMap::new();
        data.insert("Title".into(), "Example".to_string());
        data.insert("Notes".into(), "Ready".to_string());
        let frontmatter =
            generate_frontmatter(&data, &config.property_names, &config.property_values);
        assert_eq!(
            frontmatter,
            "---\nNotes: \"Ready\"\nTitle: \"Example\"\n---"
        );
        // Numeric and boolean values stay bare; empty ones stay empty.
        let mut names = BTreeMap::new();
        names.insert("n".into(), "count".to_string());
        names.insert("b".into(), "done".to_string());
        names.insert("e".into(), "blank".to_string());
        let mut values = BTreeMap::new();
        values.insert("n".into(), "{{n}}".to_string());
        values.insert("b".into(), "{{b}}".to_string());
        values.insert("e".into(), "{{e}}".to_string());
        let mut data = BTreeMap::new();
        data.insert("n".into(), "42".to_string());
        data.insert("b".into(), "true".to_string());
        data.insert("e".into(), String::new());
        assert_eq!(
            generate_frontmatter(&data, &names, &values),
            "---\ndone: true\nblank: \ncount: 42\n---"
        );
        assert_eq!(generate_frontmatter(&data, &BTreeMap::new(), &values), "");
    }

    #[test]
    fn codes_made_of_digits_are_not_numbers() {
        for number in [
            "0",
            "-0",
            "42",
            "-7",
            "0.5",
            ".5",
            "10.00",
            "1e5",
            "9007199254740992",
        ] {
            assert_eq!(convert_to_yaml_scalar(number), number);
        }
        for code in [
            "01234",
            "-01",
            "00.5",
            "+15551234567",
            "0x1F",
            "inf",
            "nan",
            "-Infinity",
            "1e999",
            "9007199254740993",
            "123456789012345678901234567890",
        ] {
            assert_eq!(convert_to_yaml_scalar(code), format!("\"{code}\""));
        }
    }

    #[test]
    fn apply_template_keeps_unknown_placeholders_verbatim() {
        let mut data = BTreeMap::new();
        data.insert("name".into(), "World".to_string());
        assert_eq!(apply_template("Hello {{name}}!", &data), "Hello World!");
        assert_eq!(apply_template("Hello {{nope}}!", &data), "Hello {{nope}}!");
        assert_eq!(apply_template("", &data), "");
    }

    #[test]
    fn an_invalid_quoted_source_escape_falls_back_to_its_literal_field_name() {
        let expression = "source[\"\\q\"]";
        let mut data = BTreeMap::new();
        data.insert(expression.to_string(), "literal".to_string());
        assert_eq!(
            apply_template(&format!("{{{{{}}}}}", expression), &data),
            "literal"
        );
    }

    #[test]
    fn source_variable_expression_quotes_the_name() {
        assert_eq!(source_variable_expression("Name"), "source[\"Name\"]");
        assert_eq!(
            source_variable_expression("Project: status"),
            "source[\"Project: status\"]"
        );
    }

    #[test]
    fn note_variables_overlay_provided_on_properties() {
        let content = "---\ntags: imported\nauthor: Source\n---\nbody";
        let mut provided = Map::new();
        provided.insert("author".into(), json!("Provided"));
        provided.insert("extra".into(), json!("field"));
        let v = note_template_variables(
            "T",
            "Folder/T.md",
            content,
            &provided,
            "sid-1",
            FileTimes::default(),
            "csv",
        );
        // Provided values overlay frontmatter properties in the source namespace.
        assert_eq!(v["source"]["author"], "Provided");
        assert_eq!(v["source"]["tags"], "imported");
        assert_eq!(v["extra"], "field");
        assert_eq!(v["source.extra"], "field");
        // Common variables win collisions and carry the ids.
        assert_eq!(v["title"], "T");
        assert_eq!(v["noteName"], "T.md");
        assert_eq!(v["importer"], "csv");
        assert_eq!(v["sourceId"], "sid-1");
        assert_eq!(v["properties"]["tags"], "imported");
    }

    #[test]
    fn renders_a_note_template_end_to_end() {
        let headers = ["Title", "Tags"];
        let template = default_note_template(&headers, sanitize_yaml_key);
        let mut provided = Map::new();
        provided.insert("Title".into(), json!("Example"));
        provided.insert("Tags".into(), json!("[#travel, #wishlist]"));
        let rendered = render_note_template(
            &template,
            "Example",
            "Import/Example.md",
            "",
            &provided,
            "",
            FileTimes::default(),
            "csv",
        );
        // Tags is a bracketed list: it emits a block list under its property.
        assert_eq!(
            rendered,
            "---\nTitle: Example\nTags:\n  - \"#travel\"\n  - \"#wishlist\"\n---"
        );
        // And the title template names the note from the first column.
        let title_config = default_template_config(&headers, sanitize_yaml_key);
        assert_eq!(
            render_template(
                &title_config.title_template,
                &note_template_variables(
                    "Example",
                    "Import/Example.md",
                    "",
                    &provided,
                    "",
                    FileTimes::default(),
                    "csv",
                )
            ),
            "Example"
        );
    }

    #[test]
    fn template_field_round_trips() {
        let field = TemplateField {
            id: "title".into(),
            label: "Title".into(),
            source_name: Some("Name".into()),
            example_value: Some("My Note".into()),
        };
        let text = serde_json::to_string(&field).unwrap();
        assert_eq!(serde_json::from_str::<TemplateField>(&text).unwrap(), field);
        let config = TemplateConfig::default();
        assert_eq!(config.title_template, "");
        assert!(config.property_names.is_empty());
    }
}

#[cfg(test)]
#[path = "template_hostile_tests.rs"]
mod hostile_tests;
