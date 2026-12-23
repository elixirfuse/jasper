//! Minimal YAML support for frontmatter round-tripping.
//!
//! Hand-rolled subset (matching the repo's precedent for bounded
//! hand-written parsers) covering what note frontmatter actually contains:
//! block maps (nested), block lists of scalars and of maps, literal (`|`,
//! `|-`, `|+`) and folded (`>`, `>-`) multi-line strings, inline flow
//! collections, quoted scalars, and the quoting rules needed to emit
//! strings that re-parse to themselves.
//!
//! Parsing is bounded: a depth cap ([`MAX_YAML_DEPTH`]), line cap, input
//! size cap, and inline-collection width cap. Anything outside the subset
//! fails closed (`None`), which callers treat as "no frontmatter" rather
//! than truncating data silently.

use serde_json::{Map, Number, Value as Json};

/// A YAML value.
#[derive(Debug, Clone, PartialEq)]
pub enum Yaml {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Yaml>),
    Map(Vec<(String, Yaml)>),
}

// Bounds for untrusted input. A Rust stack overflow or unbounded scan on a
// synced/attacker-written note is a process abort / DoS, not a returnable
// error, so every structure below is capped.
const MAX_YAML_DEPTH: usize = 32;
const MAX_YAML_LINES: usize = 100_000;
const MAX_YAML_BYTES: usize = 1 << 20;
const MAX_FLOW_ITEMS: usize = 4_096;

impl Yaml {
    /// Build from a JSON object map (the frontmatter representation used
    /// across the crate).
    pub fn from_json_map(map: Map<String, Json>) -> Yaml {
        Yaml::Map(
            map.into_iter()
                .map(|(k, v)| (k, Yaml::from_json(v)))
                .collect(),
        )
    }

    /// Convert from a JSON value.
    pub fn from_json(value: Json) -> Yaml {
        match value {
            Json::Null => Yaml::Null,
            Json::Bool(b) => Yaml::Bool(b),
            Json::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Yaml::Int(i)
                } else {
                    Yaml::Float(n.as_f64().unwrap_or(0.0))
                }
            }
            Json::String(s) => Yaml::Str(s),
            Json::Array(items) => Yaml::List(items.into_iter().map(Yaml::from_json).collect()),
            Json::Object(map) => Yaml::from_json_map(map),
        }
    }

    /// Convert to a JSON value (frontmatter maps are JSON-shaped).
    pub fn to_json(&self) -> Json {
        match self {
            Yaml::Null => Json::Null,
            Yaml::Bool(b) => Json::Bool(*b),
            Yaml::Int(i) => Json::Number((*i).into()),
            Yaml::Float(f) => Number::from_f64(*f).map(Json::Number).unwrap_or(Json::Null),
            Yaml::Str(s) => Json::String(s.clone()),
            Yaml::List(items) => Json::Array(items.iter().map(|i| i.to_json()).collect()),
            Yaml::Map(entries) => {
                let mut map = Map::new();
                for (k, v) in entries {
                    map.insert(k.clone(), v.to_json());
                }
                Json::Object(map)
            }
        }
    }

    /// Parse YAML text into a JSON object map.
    pub fn to_json_map(&self) -> Option<Map<String, Json>> {
        match self {
            Yaml::Map(entries) => {
                let mut map = Map::new();
                for (k, v) in entries {
                    map.insert(k.clone(), v.to_json());
                }
                Some(map)
            }
            _ => None,
        }
    }
}

/// Convert a parsed [`Yaml`] into a JSON object map (frontmatter shape).
pub fn yaml_to_json_map(value: &Yaml) -> Option<Map<String, Json>> {
    value.to_json_map()
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// Parse a YAML block into a [`Yaml`] value; `None` on anything outside the
/// supported subset (including depth/size overflow).
pub fn parse_yaml(text: &str) -> Option<Yaml> {
    if text.len() > MAX_YAML_BYTES {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() > MAX_YAML_LINES {
        return None;
    }
    let mut pos = 0usize;
    let value = parse_block(&lines, &mut pos, 0)?;
    skip_blanks(&lines, &mut pos);
    // Anything left over is a shape we did not understand: fail closed
    // rather than silently dropping it.
    if pos < lines.len() {
        return None;
    }
    Some(value)
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn is_blank(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

fn skip_blanks(lines: &[&str], pos: &mut usize) {
    while *pos < lines.len() && is_blank(lines[*pos]) {
        *pos += 1;
    }
}

fn parse_block(lines: &[&str], pos: &mut usize, depth: usize) -> Option<Yaml> {
    if depth > MAX_YAML_DEPTH {
        return None;
    }
    skip_blanks(lines, pos);
    if *pos >= lines.len() {
        return Some(Yaml::Null);
    }
    let base = indent_of(lines[*pos]);
    let content = lines[*pos].trim_start();
    if content == "-" || content.starts_with("- ") {
        parse_list(lines, pos, base, depth)
    } else {
        let mut entries = Vec::new();
        parse_map_entries(lines, pos, base, depth, &mut entries)?;
        Some(Yaml::Map(entries))
    }
}

fn parse_list(lines: &[&str], pos: &mut usize, base: usize, depth: usize) -> Option<Yaml> {
    let mut items = Vec::new();
    while *pos < lines.len() {
        let line = lines[*pos];
        if is_blank(line) {
            // Blank lines between items are allowed; anything else after
            // them ends the list.
            let mut peek = *pos;
            skip_blanks(lines, &mut peek);
            let continues = peek < lines.len() && indent_of(lines[peek]) == base && {
                let c = lines[peek].trim_start();
                c == "-" || c.starts_with("- ")
            };
            if !continues {
                break;
            }
            *pos = peek;
            continue;
        }
        let ind = indent_of(line);
        if ind < base {
            break;
        }
        if ind > base {
            return None;
        }
        let content = line.trim_start();
        if !(content == "-" || content.starts_with("- ")) {
            break;
        }
        let rest = content[1..].trim_start();
        *pos += 1;
        let item = if rest.is_empty() {
            skip_blanks(lines, pos);
            if *pos < lines.len() && indent_of(lines[*pos]) > base {
                parse_block(lines, pos, depth + 1)?
            } else {
                Yaml::Null
            }
        } else if let Some((folded, chomp)) = block_indicator(rest) {
            collect_block_scalar(lines, pos, base, folded, chomp)
        } else if find_mapping_colon(rest).is_some() {
            // A map whose first key sits inline after the dash; further
            // keys follow on deeper-indented lines.
            let colon = find_mapping_colon(rest)?;
            let key = decode_key(rest[..colon].trim());
            let value_text = rest[colon + 1..].trim().to_string();
            let mut entries = Vec::new();
            push_entry_value(lines, pos, base, &key, &value_text, depth, &mut entries)?;
            skip_blanks(lines, pos);
            if *pos < lines.len()
                && indent_of(lines[*pos]) > base
                && !lines[*pos].trim_start().starts_with("- ")
            {
                let entry_indent = indent_of(lines[*pos]);
                parse_map_entries(lines, pos, entry_indent, depth + 1, &mut entries)?;
            }
            Yaml::Map(entries)
        } else {
            parse_scalar(rest, depth + 1)?
        };
        items.push(item);
    }
    Some(Yaml::List(items))
}

fn parse_map_entries(
    lines: &[&str],
    pos: &mut usize,
    entry_indent: usize,
    depth: usize,
    entries: &mut Vec<(String, Yaml)>,
) -> Option<()> {
    while *pos < lines.len() {
        let line = lines[*pos];
        if is_blank(line) {
            *pos += 1;
            continue;
        }
        let ind = indent_of(line);
        if ind < entry_indent {
            break;
        }
        if ind > entry_indent {
            // A deeper line we did not consume as a nested value (e.g. a
            // multi-line plain scalar): unsupported shape, fail loudly.
            return None;
        }
        let content = line.trim();
        let colon = find_mapping_colon(content)?;
        let key = decode_key(content[..colon].trim());
        let value_text = content[colon + 1..].trim().to_string();
        *pos += 1;
        push_entry_value(lines, pos, entry_indent, &key, &value_text, depth, entries)?;
    }
    Some(())
}

/// Consume the value for one `key:` entry (or an inline-after-dash entry).
/// `parent_indent` is the indent nested block content must exceed.
fn push_entry_value(
    lines: &[&str],
    pos: &mut usize,
    parent_indent: usize,
    key: &str,
    value_text: &str,
    depth: usize,
    entries: &mut Vec<(String, Yaml)>,
) -> Option<()> {
    let value = if value_text.is_empty() || value_text.starts_with('#') {
        // `key:` with nothing after it, or only a comment.
        skip_blanks(lines, pos);
        if *pos < lines.len() && indent_of(lines[*pos]) > parent_indent {
            parse_block(lines, pos, depth + 1)?
        } else {
            Yaml::Null
        }
    } else if let Some((folded, chomp)) = block_indicator(value_text) {
        collect_block_scalar(lines, pos, parent_indent, folded, chomp)
    } else {
        parse_scalar(value_text, depth + 1)?
    };
    entries.push((key.to_string(), value));
    Some(())
}

#[derive(Clone, Copy, PartialEq)]
enum Chomp {
    /// `|` — a single trailing newline (default).
    Clip,
    /// `|-` — no trailing newline.
    Strip,
    /// `|+` — keep every trailing newline.
    Keep,
}

/// Recognize a block-scalar header (`|`, `|-`, `|+`, `>`, `>-`, `>+`, with
/// an optional single indent indicator digit). Returns `(folded, chomp)`.
fn block_indicator(text: &str) -> Option<(bool, Chomp)> {
    let b = text.as_bytes();
    let folded = match b.first()? {
        b'|' => false,
        b'>' => true,
        _ => return None,
    };
    let mut chomp = Chomp::Clip;
    let mut seen_digit = false;
    for &c in &b[1..] {
        match c {
            b'+' if chomp == Chomp::Clip => chomp = Chomp::Keep,
            b'-' if chomp == Chomp::Clip => chomp = Chomp::Strip,
            b'1'..=b'9' if !seen_digit => seen_digit = true,
            _ => return None,
        }
    }
    Some((folded, chomp))
}

/// Collect a literal/folded block scalar body. The block's indentation unit
/// is taken from its first non-empty line; deeper indentation inside the
/// block is preserved, blank lines are content, and trailing blank lines
/// are handled per the chomping indicator.
fn collect_block_scalar(
    lines: &[&str],
    pos: &mut usize,
    parent_indent: usize,
    folded: bool,
    chomp: Chomp,
) -> Yaml {
    let mut collected: Vec<String> = Vec::new();
    let mut unit: Option<usize> = None;
    while *pos < lines.len() {
        let l = lines[*pos];
        if l.trim().is_empty() {
            collected.push(String::new());
            *pos += 1;
            continue;
        }
        let ind = indent_of(l);
        if ind <= parent_indent {
            break;
        }
        let u = *unit.get_or_insert(ind);
        collected.push(l[u.min(ind)..].to_string());
        *pos += 1;
    }
    let mut trailing = 0usize;
    while collected.last().map(|s| s.is_empty()).unwrap_or(false) {
        collected.pop();
        trailing += 1;
    }
    let mut body = if folded {
        fold_lines(&collected)
    } else {
        collected.join("\n")
    };
    match chomp {
        Chomp::Clip => {
            if !body.is_empty() {
                body.push('\n');
            }
        }
        Chomp::Strip => {}
        Chomp::Keep => {
            if !body.is_empty() || trailing > 0 {
                body.push('\n');
                for _ in 1..trailing {
                    body.push('\n');
                }
            }
        }
    }
    Yaml::Str(body)
}

/// Folded scalar lines: consecutive non-empty lines join with a space, a
/// blank line becomes a newline.
fn fold_lines(lines: &[String]) -> String {
    let mut out = String::new();
    for l in lines {
        if l.is_empty() {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
        } else {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push(' ');
            }
            out.push_str(l);
        }
    }
    out
}

/// Locate the `key:` separator colon (not inside quotes; a mapping colon
/// must be followed by a space or end the line).
fn find_mapping_colon(line: &str) -> Option<usize> {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        // A quote opens a quoted key only as the key's first character; one
        // inside a plain key (`it's: x`) is literal and must not hide the colon.
        let can_open = i == 0;
        match c {
            '\\' if in_double && !escaped => escaped = true,
            _ if escaped => escaped = false,
            '\'' if !in_double && (in_single || can_open) => in_single = !in_single,
            '"' if !in_single && (in_double || can_open) => in_double = !in_double,
            ':' if !in_single && !in_double => {
                let rest = &line[i + 1..];
                if rest.is_empty() || rest.starts_with(' ') {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// First colon outside quotes (flow maps allow `a:1` without a space).
fn find_colon_flow(line: &str) -> Option<usize> {
    let mut in_single = false;
    let mut in_double = false;
    for (i, c) in line.char_indices() {
        match c {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            ':' if !in_single && !in_double => return Some(i),
            _ => {}
        }
    }
    None
}

/// Decode a mapping key: quoted keys are unescaped, plain keys verbatim.
fn decode_key(s: &str) -> String {
    let t = s.trim();
    if t.starts_with('"') {
        if let Some((decoded, rest)) = decode_double_quoted(t) {
            if rest.trim().is_empty() || rest.trim().starts_with('#') {
                return decoded;
            }
        }
    }
    if t.starts_with('\'') {
        if let Some((decoded, rest)) = decode_single_quoted(t) {
            if rest.trim().is_empty() || rest.trim().starts_with('#') {
                return decoded;
            }
        }
    }
    t.to_string()
}

/// Strip a trailing ` # comment` (outside quotes).
fn strip_trailing_comment(text: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < text.len() {
        let c = text[i..].chars().next().unwrap();
        match c {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single
                && !in_double
                && i > 0
                && (bytes[i - 1] == b' ' || bytes[i - 1] == b'\t') =>
            {
                return &text[..i];
            }
            _ => {}
        }
        i += c.len_utf8();
    }
    text
}

/// Parse a scalar value: quoted strings, plain typed scalars, wikilink
/// text, and inline flow collections.
fn parse_scalar(text: &str, depth: usize) -> Option<Yaml> {
    if depth > MAX_YAML_DEPTH {
        return None;
    }
    let t = strip_trailing_comment(text).trim();
    if t.is_empty() {
        return Some(Yaml::Null);
    }
    if t.starts_with('"') {
        let (s, rest) = decode_double_quoted(t)?;
        let rest = rest.trim();
        if !(rest.is_empty() || rest.starts_with('#')) {
            return None;
        }
        return Some(Yaml::Str(s));
    }
    if t.starts_with('\'') {
        let (s, rest) = decode_single_quoted(t)?;
        let rest = rest.trim();
        if !(rest.is_empty() || rest.starts_with('#')) {
            return None;
        }
        return Some(Yaml::Str(s));
    }
    // `[[wikilink]]`-shaped text stays a string, not a flow sequence.
    if is_wikilink_plain(t) {
        return Some(Yaml::Str(t.to_string()));
    }
    if t.starts_with('[') && t.ends_with(']') {
        let parts = split_flow(&t[1..t.len() - 1])?;
        let mut items = Vec::new();
        for p in parts {
            items.push(parse_scalar(&p, depth + 1)?);
        }
        return Some(Yaml::List(items));
    }
    if t.starts_with('{') && t.ends_with('}') {
        let parts = split_flow(&t[1..t.len() - 1])?;
        let mut entries = Vec::new();
        for p in parts {
            let colon = find_colon_flow(&p)?;
            let key = decode_key(p[..colon].trim());
            let value = parse_scalar(p[colon + 1..].trim(), depth + 1)?;
            entries.push((key, value));
        }
        return Some(Yaml::Map(entries));
    }
    plain_scalar(t)
}

/// Plain (unquoted) scalars: the typed forms YAML recognizes, everything
/// else stays a string.
fn plain_scalar(t: &str) -> Option<Yaml> {
    match t {
        "null" | "Null" | "NULL" | "~" => return Some(Yaml::Null),
        "true" | "True" | "TRUE" => return Some(Yaml::Bool(true)),
        "false" | "False" | "FALSE" => return Some(Yaml::Bool(false)),
        _ => {}
    }
    if let Ok(i) = t.parse::<i64>() {
        return Some(Yaml::Int(i));
    }
    // Rust's f64 parser also accepts `inf`/`Infinity`/`NaN`, which YAML
    // spells `.inf`/`.nan`; those words are strings (and a non-finite float
    // would become JSON null, erasing the value).
    if let Ok(f) = t.parse::<f64>() {
        if f.is_finite() && t.contains(['.', 'e', 'E']) {
            return Some(Yaml::Float(f));
        }
    }
    Some(Yaml::Str(t.to_string()))
}

/// Split an inline flow collection body on top-level commas (quote- and
/// nesting-aware), capped at [`MAX_FLOW_ITEMS`] pieces.
fn split_flow(text: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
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
            '[' | '{' if !in_single && !in_double => {
                depth += 1;
                current.push(c);
            }
            ']' | '}' if !in_single && !in_double => {
                depth -= 1;
                current.push(c);
            }
            ',' if depth == 0 && !in_single && !in_double => {
                parts.push(std::mem::take(&mut current));
                if parts.len() > MAX_FLOW_ITEMS {
                    return None;
                }
            }
            _ => current.push(c),
        }
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    Some(parts)
}

/// Whether a plain scalar is wikilink-shaped (`[[text]]`, no brackets or
/// quotes inside). Notes written by hand or by older imports hold these
/// unquoted; other YAML readers see a nested list, so the emitter quotes.
fn is_wikilink_plain(s: &str) -> bool {
    s.starts_with("[[")
        && s.ends_with("]]")
        && s.len() > 4
        && !s[2..s.len() - 2].contains(['[', ']', '"', '\'', '\n'])
}

/// Decode a double-quoted scalar with YAML escapes; returns the string and
/// the unconsumed remainder.
fn decode_double_quoted(t: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut iter = t[1..].char_indices();
    while let Some((i, c)) = iter.next() {
        match c {
            '"' => return Some((out, &t[1 + i + 1..])),
            '\\' => match iter.next() {
                Some((_, e)) => match e {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    'v' => out.push('\u{b}'),
                    '0' => out.push('\0'),
                    'a' => out.push('\u{7}'),
                    'e' => out.push('\u{1b}'),
                    '"' | '\\' | '/' | ' ' => out.push(e),
                    'x' | 'u' | 'U' => {
                        let width = match e {
                            'x' => 2,
                            'u' => 4,
                            _ => 8,
                        };
                        let mut value = 0u32;
                        for _ in 0..width {
                            let (ci, hc) = iter.next()?;
                            let d = hc.to_digit(16)?;
                            let _ = ci;
                            value = value * 16 + d;
                        }
                        out.push(char::from_u32(value).unwrap_or('\u{fffd}'));
                    }
                    other => out.push(other),
                },
                None => return None,
            },
            c => out.push(c),
        }
    }
    None
}

/// Decode a single-quoted scalar (`''` escapes a quote).
fn decode_single_quoted(t: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut iter = t[1..].char_indices();
    while let Some((i, c)) = iter.next() {
        match c {
            '\'' => match iter.next() {
                Some((_, '\'')) => out.push('\''),
                Some((_, _)) => return None,
                None => return Some((out, &t[1 + i + 1..])),
            },
            c => out.push(c),
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Emission
// ---------------------------------------------------------------------------

/// Emit a YAML value as a document (block style), without a trailing
/// newline.
pub fn emit_document(value: &Yaml) -> String {
    match value {
        Yaml::Map(entries) => emit_map_entries(entries, 0),
        Yaml::List(items) => emit_list_items(items, 0),
        _ => emit_scalar_str_of(value),
    }
    .trim_end_matches('\n')
    .to_string()
}

fn emit_map_entries(entries: &[(String, Yaml)], indent: usize) -> String {
    let pad = "  ".repeat(indent);
    let mut out = String::new();
    for (k, v) in entries {
        let key = emit_key(k);
        match v {
            Yaml::Map(sub) if sub.is_empty() => out += &format!("{pad}{key}: {{}}\n"),
            Yaml::List(items) if items.is_empty() => out += &format!("{pad}{key}: []\n"),
            Yaml::Map(_) | Yaml::List(_) => {
                out += &format!("{pad}{key}:\n");
                out += &emit_nested(v, indent + 1);
            }
            Yaml::Str(s) if s.contains('\n') => match literal_block(s, indent + 1) {
                Some(rendered) => out += &format!("{pad}{key}: {rendered}\n"),
                None => out += &format!("{pad}{key}: {}\n", quote_double(s)),
            },
            _ => out += &format!("{pad}{key}: {}\n", emit_scalar_str_of(v)),
        }
    }
    out
}

fn emit_list_items(items: &[Yaml], indent: usize) -> String {
    let pad = "  ".repeat(indent);
    let mut out = String::new();
    for item in items {
        match item {
            Yaml::Map(m) if m.is_empty() => out += &format!("{pad}- {{}}\n"),
            Yaml::List(l) if l.is_empty() => out += &format!("{pad}- []\n"),
            Yaml::List(_) => {
                // A list cannot start on the dash's own line (`- - a`): the
                // parser reads that as the plain string `- a`. Nest it below.
                out += &format!("{pad}-\n{}", emit_nested(item, indent + 1));
            }
            Yaml::Map(_) => {
                // Splice the nested block's first line after the dash;
                // its remaining lines already align underneath.
                let rendered = emit_nested(item, indent + 1);
                let mut lines = rendered.splitn(2, '\n');
                let first = lines.next().unwrap_or("");
                let rest = lines.next().unwrap_or("");
                out += &format!("{pad}- {}\n{rest}", first.trim_start());
                if !rest.is_empty() && !rest.ends_with('\n') {
                    out.push('\n');
                }
            }
            Yaml::Str(s) if s.contains('\n') => match literal_block(s, indent + 1) {
                Some(rendered) => out += &format!("{pad}- {rendered}\n"),
                None => out += &format!("{pad}- {}\n", quote_double(s)),
            },
            _ => out += &format!("{pad}- {}\n", emit_scalar_str_of(item)),
        }
    }
    out
}

fn emit_nested(value: &Yaml, indent: usize) -> String {
    match value {
        Yaml::Map(entries) => emit_map_entries(entries, indent),
        Yaml::List(items) => emit_list_items(items, indent),
        _ => format!("{}{}\n", "  ".repeat(indent), emit_scalar_str_of(value)),
    }
}

fn emit_scalar_str_of(value: &Yaml) -> String {
    match value {
        Yaml::Null => "null".to_string(),
        Yaml::Bool(b) => b.to_string(),
        Yaml::Int(i) => i.to_string(),
        Yaml::Float(f) => {
            let s = f.to_string();
            if s.contains('.') || s.contains('e') || s.contains("inf") || s.contains("NaN") {
                s
            } else {
                format!("{s}.0")
            }
        }
        Yaml::Str(s) => emit_scalar_str(s),
        _ => String::new(),
    }
}

fn emit_scalar_str(s: &str) -> String {
    if s.contains('\n') {
        return quote_double(s);
    }
    if needs_quoting(s) {
        quote_double(s)
    } else {
        s.to_string()
    }
}

pub(crate) fn emit_key(k: &str) -> String {
    if needs_quoting(k) || k.contains('\n') {
        quote_double(k)
    } else {
        k.to_string()
    }
}

/// Render a multi-line string as a literal block (`|` / `|-`) with content
/// lines at `content_indent`. Returns `None` when the string needs
/// double-quoting instead (repeated trailing newlines, whitespace-only
/// interior lines).
fn literal_block(s: &str, content_indent: usize) -> Option<String> {
    let (header, text) = if let Some(t) = s.strip_suffix('\n') {
        if t.ends_with('\n') || t.is_empty() {
            return None;
        }
        ("|", t)
    } else {
        ("|-", s)
    };
    if s.split('\n').any(|l| !l.is_empty() && l.trim().is_empty()) {
        return None;
    }
    // The parser takes the block's indent from its first non-empty line, so
    // leading spaces there would be eaten; and a raw CR or other control
    // character cannot survive a line-based block.
    if s.split('\n')
        .find(|l| !l.is_empty())
        .is_some_and(|l| l.starts_with(' '))
        || s.chars()
            .any(|c| (c < ' ' && c != '\n' && c != '\t') || c == '\u{7f}')
    {
        return None;
    }
    let pad = "  ".repeat(content_indent);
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

/// Whether a plain (unquoted) rendering would re-parse to something other
/// than this exact string.
fn needs_quoting(s: &str) -> bool {
    if s.is_empty() {
        return true;
    }
    let first = s.chars().next().unwrap();
    if first.is_whitespace() || s.ends_with(|c: char| c.is_whitespace()) {
        return true;
    }
    if s.chars().any(|c| (c < ' ' && c != ' ') || c == '\u{7f}') {
        return true;
    }
    if s.contains(": ") || s.ends_with(':') || s.contains(" #") {
        return true;
    }
    match first {
        '-' | '?' | ':' => {
            let second = s[1..].chars().next();
            if second.is_none() || second == Some(' ') {
                return true;
            }
        }
        ',' | ']' | '}' | '[' | '{' | '#' | '&' | '*' | '!' | '|' | '>' | '\'' | '"' | '%'
        | '@' | '`' | '+' | '=' => return true,
        _ => {}
    }
    // Strings that would re-parse as another type stay quoted.
    if s.parse::<i64>().is_ok()
        || s.parse::<f64>().is_ok()
        || matches!(
            s,
            "true"
                | "True"
                | "TRUE"
                | "false"
                | "False"
                | "FALSE"
                | "null"
                | "Null"
                | "NULL"
                | "~"
                | "y"
                | "Y"
                | "n"
                | "N"
                | "yes"
                | "Yes"
                | "YES"
                | "no"
                | "No"
                | "NO"
                | "on"
                | "On"
                | "ON"
                | "off"
                | "Off"
                | "OFF"
        )
    {
        return true;
    }
    // Hex/octal-looking integers (YAML 1.1 styles).
    if s.len() > 2
        && (s.starts_with("0x") || s.starts_with("0X") || s.starts_with("0o"))
        && s[2..].chars().all(|c| c.is_ascii_alphanumeric())
    {
        return true;
    }
    false
}

/// Double-quote a scalar, escaping backslash, quote, control characters,
/// and line breaks.
fn quote_double(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\u{b}' => out.push_str("\\v"),
            '\u{7}' => out.push_str("\\a"),
            '\u{1b}' => out.push_str("\\e"),
            '\0' => out.push_str("\\0"),
            c if c < ' ' || c == '\u{7f}' => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn roundtrip(text: &str) -> Map<String, Json> {
        let parsed = parse_yaml(text).expect("parses");
        yaml_to_json_map(&parsed).expect("is a map")
    }

    fn rt_emit(map: &Map<String, Json>) -> Map<String, Json> {
        let yaml_value = Yaml::from_json_map(map.clone());
        roundtrip(&emit_document(&yaml_value))
    }

    #[test]
    fn parses_scalars_and_types() {
        let m = roundtrip("s: text\nn: 42\nf: 1.5\nb: true\nx: null\nd: 2024-01-01");
        assert_eq!(m["s"], "text");
        assert_eq!(m["n"], 42);
        assert_eq!(m["f"], 1.5);
        assert_eq!(m["b"], true);
        assert_eq!(m["x"], Json::Null);
        // Date-like strings stay strings so emit/parse round-trip exactly.
        assert_eq!(m["d"], "2024-01-01");
    }

    #[test]
    fn parses_nested_maps() {
        let m = roundtrip("outer:\n  inner:\n    deep: 1\n  other: two\nflat: 3");
        assert_eq!(m["outer"]["inner"]["deep"], 1);
        assert_eq!(m["outer"]["other"], "two");
        assert_eq!(m["flat"], 3);
    }

    #[test]
    fn parses_lists_of_scalars_and_maps() {
        let m = roundtrip("tags:\n  - a\n  - b\nitems:\n  - k: v\n    k2: 2\n  - k: w\nempty: []");
        assert_eq!(m["tags"][0], "a");
        assert_eq!(m["tags"][1], "b");
        assert_eq!(m["items"][0]["k"], "v");
        assert_eq!(m["items"][0]["k2"], 2);
        assert_eq!(m["items"][1]["k"], "w");
        assert_eq!(m["empty"], json!([]));
    }

    #[test]
    fn parses_literal_and_folded_blocks() {
        let m = roundtrip(
            "keep: |\n  line one\n  line two\nstrip: |-\n  no newline\nfold: >\n  joined\n  text\nfoldstrip: >-\n  tight\n  text\n",
        );
        assert_eq!(m["keep"], "line one\nline two\n");
        assert_eq!(m["strip"], "no newline");
        assert_eq!(m["fold"], "joined text\n");
        assert_eq!(m["foldstrip"], "tight text");
    }

    #[test]
    fn literal_blocks_preserve_inner_indentation_and_blanks() {
        let m = roundtrip("text: |\n  first\n\n    indented\n  last");
        assert_eq!(m["text"], "first\n\n  indented\nlast\n");
    }

    #[test]
    fn parses_quoted_scalars() {
        let m = roundtrip(
            "a: \"with: colon\"\nb: 'it''s'\nc: \"line\\nbreak\"\nd: \"quote\\\"inside\"\nplain: http://example.com/x",
        );
        assert_eq!(m["a"], "with: colon");
        assert_eq!(m["b"], "it's");
        assert_eq!(m["c"], "line\nbreak");
        assert_eq!(m["d"], "quote\"inside");
        assert_eq!(m["plain"], "http://example.com/x");
    }

    #[test]
    fn parses_inline_flow_collections() {
        let m = roundtrip(
            "list: [1, two, \"three: x\"]\nmap: {k: 1, other: \"v: 2\"}\nnested: [[1, 2], [3]]",
        );
        assert_eq!(m["list"][0], 1);
        assert_eq!(m["list"][1], "two");
        assert_eq!(m["list"][2], "three: x");
        assert_eq!(m["map"]["k"], 1);
        assert_eq!(m["map"]["other"], "v: 2");
        assert_eq!(m["nested"][1][0], 3);
    }

    #[test]
    fn wikilinks_stay_strings() {
        let m = roundtrip("up: [[Some Note]]\nraw: \"[[A]] and [[B]]\"");
        assert_eq!(m["up"], "[[Some Note]]");
        assert_eq!(m["raw"], "[[A]] and [[B]]");
    }

    #[test]
    fn comments_and_blank_lines_are_skipped() {
        let m = roundtrip("# header comment\n\nkey: value # trailing\n\n# another\nk2: v2");
        assert_eq!(m["key"], "value");
        assert_eq!(m["k2"], "v2");
    }

    #[test]
    fn crlf_blocks_parse() {
        let m = roundtrip("title: A\r\nnumber: 3\r\n");
        assert_eq!(m["title"], "A");
        assert_eq!(m["number"], 3);
    }

    #[test]
    fn malformed_and_oversized_input_fails_closed() {
        assert_eq!(parse_yaml(""), Some(Yaml::Null));
        assert_eq!(parse_yaml("key: \"unterminated"), None);
        // 40 levels deep exceeds MAX_YAML_DEPTH (32).
        let mut deep = String::new();
        for i in 0..40 {
            deep += &" ".repeat(i * 2);
            deep += "k:\n";
        }
        deep += &" ".repeat(80);
        deep += "leaf: 1";
        assert_eq!(parse_yaml(&deep), None);
        // 30 levels still parses.
        let mut ok = String::new();
        for i in 0..30 {
            ok += &" ".repeat(i * 2);
            ok += "k:\n";
        }
        ok += &" ".repeat(60);
        ok += "leaf: 1";
        assert!(parse_yaml(&ok).is_some());
        // Deep inline flow is capped too.
        let flow = "[".repeat(40) + &"]".repeat(40);
        assert_eq!(parse_yaml(&format!("k: {flow}")), None);
        // Byte cap.
        let huge = format!("k: {}", "x".repeat(MAX_YAML_BYTES + 1));
        assert_eq!(parse_yaml(&huge), None);
    }

    #[test]
    fn emit_quoting_rules() {
        let yaml_value = Yaml::from_json_map(
            [
                ("plain", json!("hello world")),
                ("colon", json!("a: b")),
                ("hash", json!("a #b")),
                ("lead_space", json!(" padded")),
                ("trail_space", json!("padded ")),
                ("num", json!("42")),
                ("bool", json!("true")),
                ("special", json!("[bracket")),
                ("url", json!("http://example.com")),
                ("date", json!("2024-01-01")),
                ("empty", json!("")),
                ("wiki", json!("[[Some Note]]")),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        );
        let doc = emit_document(&yaml_value);
        assert!(doc.contains("plain: hello world\n"));
        assert!(doc.contains("colon: \"a: b\"\n"));
        assert!(doc.contains("hash: \"a #b\"\n"));
        assert!(doc.contains("lead_space: \" padded\"\n"));
        assert!(doc.contains("trail_space: \"padded \"\n"));
        assert!(doc.contains("num: \"42\"\n"));
        assert!(doc.contains("bool: \"true\"\n"));
        assert!(doc.contains("special: \"[bracket\"\n"));
        assert!(doc.contains("url: http://example.com\n"));
        assert!(doc.contains("date: 2024-01-01\n"));
        assert!(doc.contains("empty: \"\"\n"));
        // Unquoted, other YAML readers take a wikilink for a nested list
        // (last sorted entry: no trailing newline after emit_document's
        // trim).
        assert!(doc.contains("wiki: \"[[Some Note]]\""));
    }

    #[test]
    fn emit_multiline_and_nested_roundtrip() {
        let mut m = Map::new();
        m.insert("multi".into(), json!("first\nsecond\n"));
        m.insert("no_newline".into(), json!("first\nsecond"));
        m.insert("nested".into(), json!({"inner": {"deep": [1, "two"]}}));
        m.insert("empty_map".into(), json!({}));
        m.insert(
            "list_of_maps".into(),
            json!([{"k": "v", "n": 2}, {"k": "w"}]),
        );
        let back = rt_emit(&m);
        assert_eq!(back["multi"], "first\nsecond\n");
        assert_eq!(back["no_newline"], "first\nsecond");
        assert_eq!(back["nested"]["inner"]["deep"][0], 1);
        assert_eq!(back["nested"]["inner"]["deep"][1], "two");
        assert_eq!(back["empty_map"], json!({}));
        assert_eq!(back["list_of_maps"][0]["n"], 2);
        assert_eq!(back["list_of_maps"][1]["k"], "w");
    }

    #[test]
    fn emit_keys_with_specials_are_quoted() {
        let yaml_value =
            Yaml::from_json_map([("my key: x".to_string(), json!(1))].into_iter().collect());
        let doc = emit_document(&yaml_value);
        assert!(doc.contains("\"my key: x\": 1"));
        assert_eq!(roundtrip(&doc)["my key: x"], 1);
    }

    #[test]
    fn emitted_docs_roundtrip_through_parse() {
        let mut m = Map::new();
        m.insert("title".into(), json!("My Note"));
        m.insert("tags".into(), json!(["a", "b c", "42"]));
        m.insert(
            "meta".into(),
            json!({"created": "2024-01-01", "by": "someone"}),
        );
        m.insert("summary".into(), json!("has: colon and #hash"));
        m.insert("body_ref".into(), json!("[[Other Note]]"));
        m.insert("city".into(), json!("[[Paris, France]]"));
        m.insert("links".into(), json!(["[[A]]", "[[n|Re: x]]"]));
        m.insert("long_id".into(), json!("12345678901234567890123"));
        let back = rt_emit(&m);
        assert_eq!(back, m);
    }

    #[test]
    fn json_conversion_helpers() {
        let yaml_value = Yaml::from_json(json!({"a": [1, true, null], "b": "x"}));
        assert_eq!(
            yaml_value.to_json(),
            json!({"a": [1, true, null], "b": "x"})
        );
        assert!(yaml_value.to_json_map().is_some());
        assert_eq!(Yaml::Int(3).to_json_map(), None);
        assert_eq!(Yaml::Float(2.0).to_json().to_string(), "2.0");
    }
}

#[cfg(test)]
#[path = "yaml_hostile_tests.rs"]
mod hostile_tests;
