use super::{BaseParseError, MAX_NESTING_DEPTH};

/// A minimal YAML value: enough to represent the block-style subset `.base`
/// files use. Maps preserve insertion order (small documents; no need for a
/// `HashMap`'s hashing cost or lost ordering).
#[derive(Debug, Clone, PartialEq)]
pub enum Yaml {
    Null,
    Scalar(String),
    Seq(Vec<Yaml>),
    Map(Vec<(String, Yaml)>),
}

/// A single line of the tokenized document: 1-based source line number,
/// leading-whitespace column count, and the trimmed (both ends) content.
pub struct Line<'a> {
    pub no: usize,
    pub indent: usize,
    pub text: &'a str,
}

/// Tokenizes the input string into a list of non-empty, non-comment lines
/// along with their 1-based line numbers and indentation levels.
pub fn tokenize(input: &str) -> Vec<Line<'_>> {
    input
        .lines()
        .enumerate()
        .filter_map(|(i, raw)| {
            let trimmed_end = raw.trim_end();
            if trimmed_end.trim().is_empty() {
                return None; // blank line
            }
            let indent = trimmed_end.len() - trimmed_end.trim_start().len();
            let text = trimmed_end.trim_start();
            if text.starts_with('#') {
                return None; // full-line comment
            }
            Some(Line {
                no: i + 1,
                indent,
                text,
            })
        })
        .collect()
}

/// Parse the whole document starting at `lines[*pos]`, which must be
/// indented exactly `indent` (a shallower/absent line yields `Yaml::Null`; a
/// deeper one is an indentation error — a sibling can't suddenly indent more
/// without a preceding `key:`/`-` to introduce the nesting).
pub fn parse_lines(
    lines: &[Line],
    pos: &mut usize,
    indent: usize,
    depth: usize,
) -> Result<Yaml, BaseParseError> {
    if depth > MAX_NESTING_DEPTH {
        return Err(BaseParseError::Schema(
            "maximum nesting depth exceeded".to_string(),
        ));
    }
    if *pos >= lines.len() || lines[*pos].indent < indent {
        return Ok(Yaml::Null);
    }
    if lines[*pos].indent != indent {
        return Err(BaseParseError::BadIndent {
            line: lines[*pos].no,
        });
    }
    if lines[*pos].text.starts_with("- ") || lines[*pos].text == "-" {
        parse_seq(lines, pos, indent, depth)
    } else {
        parse_map(lines, pos, indent, depth)
    }
}

/// Value after a `key:` or `- `: an inline scalar if `inline` is non-empty,
/// otherwise a nested block if the next line indents deeper than
/// `parent_indent`, otherwise `Null` (an explicitly empty value).
pub fn parse_scalar_or_nested(
    lines: &[Line],
    pos: &mut usize,
    parent_indent: usize,
    inline: &str,
    depth: usize,
) -> Result<Yaml, BaseParseError> {
    if !inline.is_empty() {
        return Ok(Yaml::Scalar(unquote_scalar(inline)));
    }
    if *pos < lines.len() && lines[*pos].indent > parent_indent {
        let child_indent = lines[*pos].indent;
        return parse_lines(lines, pos, child_indent, depth + 1);
    }
    Ok(Yaml::Null)
}

/// Parses a mapping (key-value pairs) starting at the current line index `pos`
/// with the specified indentation level.
pub fn parse_map(
    lines: &[Line],
    pos: &mut usize,
    indent: usize,
    depth: usize,
) -> Result<Yaml, BaseParseError> {
    let mut entries = Vec::new();
    while *pos < lines.len() && lines[*pos].indent == indent && !lines[*pos].text.starts_with("- ")
    {
        let line_no = lines[*pos].no;
        let (key, val) =
            split_key_value(lines[*pos].text).ok_or(BaseParseError::Malformed { line: line_no })?;
        let key = key.to_string();
        *pos += 1;
        let value = parse_scalar_or_nested(lines, pos, indent, val, depth)?;
        entries.push((key, value));
    }
    Ok(Yaml::Map(entries))
}

/// Parses a sequence (list of items) starting at the current line index `pos`
/// with the specified indentation level.
pub fn parse_seq(
    lines: &[Line],
    pos: &mut usize,
    indent: usize,
    depth: usize,
) -> Result<Yaml, BaseParseError> {
    let mut items = Vec::new();
    while *pos < lines.len() && lines[*pos].indent == indent && lines[*pos].text.starts_with('-') {
        let text = lines[*pos].text;
        let rest = text.strip_prefix('-').unwrap_or(text).trim_start();
        if rest.is_empty() {
            *pos += 1;
            if *pos < lines.len() && lines[*pos].indent > indent {
                let child_indent = lines[*pos].indent;
                items.push(parse_lines(lines, pos, child_indent, depth + 1)?);
            } else {
                items.push(Yaml::Null);
            }
        } else if let Some((key, val)) = split_key_value(rest) {
            // `- key: value` shorthand for a map item: sibling keys continue
            // at the column the first key started on.
            let key_col = indent + (text.len() - rest.len());
            *pos += 1;
            let mut map_entries = vec![(
                key.to_string(),
                parse_scalar_or_nested(lines, pos, key_col, val, depth)?,
            )];
            while *pos < lines.len()
                && lines[*pos].indent == key_col
                && !lines[*pos].text.starts_with('-')
            {
                let line_no = lines[*pos].no;
                let (k2, v2) = split_key_value(lines[*pos].text)
                    .ok_or(BaseParseError::Malformed { line: line_no })?;
                let k2 = k2.to_string();
                *pos += 1;
                map_entries.push((k2, parse_scalar_or_nested(lines, pos, key_col, v2, depth)?));
            }
            items.push(Yaml::Map(map_entries));
        } else {
            items.push(Yaml::Scalar(unquote_scalar(rest)));
            *pos += 1;
        }
    }
    Ok(Yaml::Seq(items))
}

/// Split `text` on the first top-level `:` (not inside a quoted string)
/// followed by a space or end-of-line, e.g. `"name: Table"` -> `("name",
/// "Table")`, `"and:"` -> `("and", "")`. Returns `None` if there's no such
/// colon (not a `key: value` line).
pub fn split_key_value(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    let mut in_quote: Option<u8> = None;
    let mut escaped = false;
    for (i, &c) in bytes.iter().enumerate() {
        match in_quote {
            // An escaped `\"` does not end a double-quoted region.
            Some(_) if escaped => escaped = false,
            Some(b'"') if c == b'\\' => escaped = true,
            Some(q) => {
                if c == q {
                    in_quote = None;
                }
            }
            None => {
                if c == b'"' || c == b'\'' {
                    in_quote = Some(c);
                } else if c == b':' {
                    let after = &text[i + 1..];
                    if after.is_empty() || after.starts_with(' ') {
                        return Some((text[..i].trim(), after.trim()));
                    }
                }
            }
        }
    }
    None
}

/// Removes surrounding single or double quotes from a string if present.
pub fn unquote(s: &str) -> String {
    let t = s.trim();
    let bytes = t.as_bytes();
    if t.len() >= 2 {
        let quote = bytes[0];
        if (quote == b'"' || quote == b'\'') && bytes[t.len() - 1] == quote {
            return t[1..t.len() - 1].to_string();
        }
    }
    t.to_string()
}

/// Text of a YAML scalar: [`unquote`] plus the escapes its quote style
/// defines. An escape not listed here stays as written (`"\d+"` is not valid
/// YAML, but its meaning is clear). [`unquote`] itself leaves escapes alone,
/// because filter literals inside a scalar have their own rules.
fn unquote_scalar(s: &str) -> String {
    let t = s.trim();
    let inner = unquote(t);
    if inner.len() == t.len() {
        return inner;
    }
    if t.starts_with('\'') {
        return inner.replace("''", "'");
    }
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(n @ ('"' | '\\' | '/')) => out.push(n),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            other => {
                out.push('\\');
                out.extend(other);
            }
        }
    }
    out
}

/// Parse a `.base` file's raw YAML text into a [`Yaml`] tree.
pub fn parse_yaml(text: &str) -> Result<Yaml, BaseParseError> {
    let lines = tokenize(text);
    if lines.is_empty() {
        return Ok(Yaml::Null);
    }
    let mut pos = 0;
    let indent = lines[0].indent;
    let doc = parse_lines(&lines, &mut pos, indent, 0)?;
    if pos != lines.len() {
        return Err(BaseParseError::BadIndent {
            line: lines[pos].no,
        });
    }
    Ok(doc)
}
