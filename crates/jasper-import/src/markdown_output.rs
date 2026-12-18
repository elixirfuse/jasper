//! Markdown note output helpers: the pass that puts every importer's
//! markdown in the vault's form, frontmatter merging and standardization,
//! and link path resolution between imported notes (port of the reference
//! `markdown-output.ts`, plus the pure notebook helpers from its
//! `markdown.ts`).
//!
//! Conversions produce whatever indentation they find natural - four spaces
//! a level, or tabs - and the vault's preferences are applied here instead,
//! so the same note does not import differently depending on where it came
//! from.

use crate::error::Result;
use crate::time::FileTimes;
use crate::vault::VaultWriter;
use serde_json::{Map, Value as Json};

/// Vault formatting preferences applied to converted notes before writing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownOutput {
    /// One level of list indentation, as the vault writes it (`"\t"` or
    /// four spaces; not `tabSize`, which is only how wide a tab is drawn).
    pub indent_unit: String,
}

/// The step a conversion indents by before this runs. A tab counts as one too.
const CONVERSION_STEP: usize = 4;

/// Indenting this far past its item's text makes a line code, not a nested list.
const CODE_INDENT: usize = 4;

/// The bullet the destination vault itself writes.
const BULLET: char = '-';

/// Formatting for a vault that indents lists with tabs, or with spaces.
pub fn markdown_output_for(use_tab: bool) -> MarkdownOutput {
    MarkdownOutput {
        indent_unit: if use_tab { "\t" } else { "    " }.to_string(),
    }
}

/// What writing this content would put in the file. `None` preserves the
/// source markdown verbatim. Compare against this rather than the
/// converter's own output, or a note that was formatted on the way in never
/// matches and is rewritten every import.
pub fn formatted_markdown(content: &str, formatting: Option<&MarkdownOutput>) -> String {
    match formatting {
        Some(out) => format_markdown(content, &out.indent_unit),
        None => content.to_string(),
    }
}

/// Create a markdown file at a vault-relative path, creating parents, with
/// the vault's formatting applied (pass `None` to keep source formatting).
pub fn create_markdown(
    vault: &dyn VaultWriter,
    path: &str,
    content: &str,
    times: FileTimes,
    formatting: Option<&MarkdownOutput>,
) -> Result<String> {
    let written = formatted_markdown(content, formatting);
    vault.write_file(path, written.as_bytes(), times)?;
    Ok(path.to_string())
}

/// Overwrite an existing markdown file, applying the same formatting pass.
pub fn modify_markdown(
    vault: &dyn VaultWriter,
    path: &str,
    content: &str,
    times: FileTimes,
    formatting: Option<&MarkdownOutput>,
) -> Result<()> {
    let written = formatted_markdown(content, formatting);
    vault.write_file(path, written.as_bytes(), times)
}

/// Standardize one document for writing: normalize line endings, make the
/// frontmatter block's closing `---` stand on its own line, and trim
/// trailing whitespace at end of file. Code fence contents are never
/// touched. A best-effort tidy pass so imported notes look hand-authored.
pub fn standardize_markdown(content: &str) -> String {
    let unified = content.replace("\r\n", "\n").replace('\r', "\n");
    let shaped = normalize_front_matter_shape(&unified);
    let trimmed_end = shaped.trim_end_matches(['\n', ' ', '\t']);
    let mut out = String::with_capacity(trimmed_end.len() + 2);
    out.push_str(trimmed_end);
    out.push('\n');
    out
}

/// Make a frontmatter block's closing delimiter stand on its own line
/// (`---\nkey: v\n--- trailer` becomes `---\nkey: v\n---\ntrailer`), which
/// is the shape every downstream parser agrees on. Content whose opening
/// `---` never closes is not frontmatter and is returned untouched.
fn normalize_front_matter_shape(content: &str) -> String {
    let first_line = content.split('\n').next().unwrap_or("");
    if first_line != "---" {
        return content.to_string();
    }
    let lines: Vec<&str> = content.split('\n').collect();
    let close = lines
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, line)| line.starts_with("---"))
        .map(|(i, _)| i);
    let Some(close) = close else {
        return content.to_string();
    };
    if lines[close] == "---" {
        return content.to_string();
    }
    let trailer = lines[close][3..].trim_start();
    let mut rebuilt: Vec<String> = lines[..close].iter().map(|l| l.to_string()).collect();
    rebuilt.push("---".to_string());
    if !trailer.is_empty() {
        rebuilt.push(trailer.to_string());
    }
    rebuilt.extend(lines[close + 1..].iter().map(|l| l.to_string()));
    rebuilt.join("\n")
}

/// Merge additional frontmatter into a note body: existing keys are kept
/// unless their value is null, and only missing/null keys are filled from
/// `extra`. Lists and nested maps serialize through the crate's yaml
/// emitter, so structured values survive the round trip. A note without a
/// (parseable) frontmatter block keeps its whole content as the body and
/// gains a fresh block only when `extra` is non-empty.
pub fn merge_note_frontmatter(content: &str, extra: Map<String, Json>) -> String {
    let (mut existing, body) = match crate::util::parse_front_matter_block(content) {
        Some((front_matter, body)) => (front_matter, body),
        None => (Map::new(), content.to_string()),
    };
    for (k, v) in extra {
        let should_set = match existing.get(&k) {
            Some(value) => value.is_null(),
            None => true,
        };
        if should_set {
            existing.insert(k, v);
        }
    }
    if existing.is_empty() {
        return body;
    }
    format!("{}{}", crate::util::serialize_front_matter(&existing), body)
}

/// Extract the heading title of a document, if the first non-empty line is
/// an H1; used when formats must infer note titles from content.
pub fn title_from_content(content: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("# ") {
            return Some(rest.trim().to_string());
        }
        return None;
    }
    None
}

/// Rewrite wikilinks in `content` from their source-tree paths to their new
/// vault paths, using the `remap` closure (`old path -> new path`). Links
/// whose target was not imported are left verbatim, as are links inside
/// fenced code (which are code, not links).
pub fn remap_wikilinks(content: &str, remap: &dyn Fn(&str) -> Option<String>) -> String {
    outside_markdown_fences(content, &mut |segment| {
        remap_wikilinks_plain(segment, remap)
    })
}

fn remap_wikilinks_plain(content: &str, remap: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(content.len());
    let bytes = content.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'[' && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            let Some(close_rel) = content[i + 2..].find("]]") else {
                // No `]]` remains, so no later `[[` can close either; copying
                // the rest now avoids rescanning it from every `[[` (O(n^2)).
                out.push_str(&content[i..]);
                break;
            };
            let inner = &content[i + 2..i + 2 + close_rel];
            // Split alias: [[path|alias]].
            let (target_part, alias_part) = match inner.find('|') {
                Some(idx) => (&inner[..idx], Some(&inner[idx + 1..])),
                None => (inner, None),
            };
            // Split heading/anchor: [[path#heading]].
            let (target, anchor) = match target_part.find('#') {
                Some(idx) => (&target_part[..idx], Some(&target_part[idx..])),
                None => (target_part, None),
            };
            if let Some(new_target) = remap(target.trim()) {
                out.push_str("[[");
                out.push_str(&new_target);
                if let Some(anchor) = anchor {
                    out.push_str(anchor);
                }
                if let Some(alias) = alias_part {
                    out.push('|');
                    out.push_str(alias);
                }
                out.push_str("]]");
                i += 2 + close_rel + 2;
                continue;
            }
        }
        let ch_len = content[i..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        out.push_str(&content[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// Vault-relative path from one note to another: common leading folders
/// drop off (compared case-insensitively), the remainder of the source
/// folder becomes `..` steps.
pub fn relative_path(from_file: &str, to_file: &str) -> String {
    let mut from: Vec<&str> = from_file.split('/').collect();
    from.pop(); // walk from the source note's folder
    let mut to: Vec<&str> = to_file.split('/').collect();
    while !from.is_empty() && !to.is_empty() && from[0].to_lowercase() == to[0].to_lowercase() {
        from.remove(0);
        to.remove(0);
    }
    let mut parts: Vec<String> = from.iter().map(|_| "..".to_string()).collect();
    parts.extend(to.iter().map(|s| s.to_string()));
    parts.join("/")
}

/// Double the cell-boundary pipes of generated link text so an alias
/// written into a table cell does not end the cell. A pipe an odd number of
/// backslashes already escapes is left as it is (never escaped twice).
pub fn escape_pipes(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 1);
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'|' {
            let mut slashes = 0usize;
            while slashes < out.len() && out.as_bytes()[out.len() - 1 - slashes] == b'\\' {
                slashes += 1;
            }
            if slashes.is_multiple_of(2) {
                out.push('\\');
            }
        }
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    out
}

// ---------------------------------------------------------------------------
// Fence-scoped rewriting (port of the reference `markdown.ts` helpers).
// ---------------------------------------------------------------------------

/// Marks lines that belong to a fenced code block, including both
/// delimiters. Fences may open inside list items; an info string that
/// itself contains the delimiter character does not open a fence.
pub fn markdown_fence_lines(text: &str) -> Vec<bool> {
    let lines: Vec<&str> = text.split('\n').collect();
    if !text.contains('`') && !text.contains('~') {
        return vec![false; lines.len()];
    }
    let mut protected = Vec::with_capacity(lines.len());
    let mut fence: Option<(char, usize)> = None;
    for line in &lines {
        if let Some((marker, len)) = fence {
            protected.push(true);
            if let Some((close_char, close_len)) = fence_close_run(line) {
                if close_char == marker && close_len >= len {
                    fence = None;
                }
            }
            continue;
        }
        let opened = fence_open_line(line);
        protected.push(opened.is_some());
        if let Some((marker, len, rest)) = opened {
            // A fence's info string must not repeat its delimiter.
            if !rest.contains(marker) {
                fence = Some((marker, len));
            }
        }
    }
    protected
}

/// Rewrites complete non-fenced lines through `rewrite`, leaving fenced
/// blocks byte-identical. Line-scoped transforms (tags, links, frontmatter
/// fixes) belong behind this so code samples survive imports.
pub fn outside_markdown_fences(text: &str, rewrite: &mut dyn FnMut(&str) -> String) -> String {
    let fenced = markdown_fence_lines(text);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut written = String::with_capacity(text.len());
    let mut start = 0usize;
    while start < lines.len() {
        let is_fenced = fenced[start];
        let mut end = start + 1;
        while end < lines.len() && fenced[end] == is_fenced {
            end += 1;
        }
        // Give the newline at a run boundary to the preceding run, so a
        // transform that deletes its final line can delete that line's
        // newline too.
        let mut segment = lines[start..end].join("\n");
        if end < lines.len() {
            segment.push('\n');
        }
        if is_fenced {
            written.push_str(&segment);
        } else {
            written.push_str(&rewrite(&segment));
        }
        start = end;
    }
    written
}

/// The next line with something on it, without copying the rest of the list.
pub fn next_non_blank_line<'a>(lines: &[&'a str], from: usize) -> Option<&'a str> {
    lines[from..].iter().copied().find(|l| !l.trim().is_empty())
}

/// Escapes plain text that markdown would reinterpret structurally when
/// interpolated inline: brackets, backticks, and angle brackets.
pub fn escape_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 4);
    for c in text.chars() {
        if matches!(c, '[' | ']' | '`' | '<') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Escapes a single line's leading markdown structure (headings, quotes,
/// tables, bullets, fences, horizontal rules) so a line of text written at
/// the top of a note stays text. A numbered line escapes its period, since
/// a backslash before a digit would be shown as is.
pub fn escape_line_start(line: &str) -> String {
    let rest = line.trim_start_matches([' ', '\t']);
    let leading = line.len() - rest.len();
    // A numbered line escapes its period, since a backslash before the
    // digit would be shown as is.
    let bytes = rest.as_bytes();
    let mut digits = 0usize;
    while digits < bytes.len() && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits > 0
        && digits < bytes.len()
        && (bytes[digits] == b'.' || bytes[digits] == b')')
        && bytes
            .get(digits + 1)
            .is_some_and(|b| *b == b' ' || *b == b'\t')
    {
        return format!(
            "{}{}\\{}{}",
            &line[..leading],
            &rest[..digits],
            &rest[digits..digits + 1],
            &rest[digits + 1..]
        );
    }
    let construct = escape_line_start_construct(rest);
    match construct {
        Some(len) => format!("{}\\{}{}", &line[..leading], &rest[..len], &rest[len..]),
        None => line.to_string(),
    }
}

/// Length of the leading construct the second escape rule matches, if any.
fn escape_line_start_construct(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let hash_run = bytes.iter().take_while(|b| **b == b'#').count();
    if (1..=6).contains(&hash_run)
        && bytes
            .get(hash_run)
            .is_none_or(|b| *b == b' ' || *b == b'\t')
    {
        return Some(hash_run);
    }
    if bytes.first() == Some(&b'>') {
        return Some(1);
    }
    if bytes.first() == Some(&b'|') {
        return Some(1);
    }
    if matches!(bytes.first(), Some(b'-') | Some(b'*') | Some(b'+'))
        && bytes.get(1).is_some_and(|b| *b == b' ' || *b == b'\t')
    {
        return Some(1);
    }
    let tick_run = bytes.iter().take_while(|b| **b == b'`').count();
    if tick_run >= 3 {
        return Some(tick_run);
    }
    let tilde_run = bytes.iter().take_while(|b| **b == b'~').count();
    if tilde_run >= 3 {
        return Some(tilde_run);
    }
    let dash_run = bytes.iter().take_while(|b| **b == b'-').count();
    if dash_run >= 3 && dash_run == rest.trim_end_matches('\r').len() {
        return Some(dash_run);
    }
    let equals_run = bytes.iter().take_while(|b| **b == b'=').count();
    if equals_run >= 3 && equals_run == rest.trim_end_matches('\r').len() {
        return Some(equals_run);
    }
    None
}

/// A code fence longer than any run of backticks in the code it encloses.
pub fn fence_for(body: &[&str]) -> String {
    let mut longest = 0usize;
    for line in body {
        let mut run = 0usize;
        for c in line.chars() {
            if c == '`' {
                run += 1;
                longest = longest.max(run);
            } else {
                run = 0;
            }
        }
    }
    "`".repeat(3.max(longest + 1))
}

// ---------------------------------------------------------------------------
// The formatting pass (port of the reference `formatMarkdown`).
// ---------------------------------------------------------------------------

/// Write a list the way the vault writes one: its indent unit, and the
/// vault's bullet. Only lines in front of a list item - and lines that
/// belong to one - are touched, so a note indented for some other reason is
/// left as it was. Code fences move with their opening item without their
/// contents being reindented, and frontmatter is skipped entirely.
pub fn format_markdown(content: &str, indent_unit: &str) -> String {
    let mut lines: Vec<String> = content.split('\n').map(str::to_string).collect();

    // Where a fence's contents sit and where they are going, so code
    // indented four spaces moves with its fence rather than being read as a
    // level of list.
    let mut fence_from: Option<String> = None;
    let mut fence_to: Option<String> = None;
    // The delimiter that opened it. A ``` line inside a ```` fence is code.
    let mut fence_delimiter = String::new();
    // A fence in a list cannot be closed by a line that has left that item.
    let mut fence_container = 0usize;
    // A stack restores the parent's text column when a nested item is left.
    let mut items: Vec<(usize, usize)> = Vec::new(); // (marker column, text column)
    let mut blank = false;
    let mut code_floor: usize = 0;
    let mut in_code = false;

    for i in front_matter_end(&lines)..lines.len() {
        let line = lines[i].clone();
        let indent = leading_indent(&line);
        let rest = &line[indent.len()..];
        let indent_column = columns(&indent);

        // Borrowed, not cloned: the fence indent can be as long as the line
        // that opened it, and copying it for every following line was
        // quadratic in the input.
        if let Some(from) = fence_from.as_deref() {
            // A blank line has left nothing: it neither ends the item nor
            // the fence.
            if rest.trim().is_empty() || indent_column >= fence_container {
                if let Some(to) = fence_to.as_deref() {
                    if let Some(tail) = line.strip_prefix(from) {
                        lines[i] = format!("{to}{tail}");
                    }
                }
                if closes(
                    rest,
                    &fence_delimiter,
                    indent_column.saturating_sub(fence_container),
                ) {
                    fence_from = None;
                    fence_to = None;
                }
                continue;
            }
            // Leaving the list item implicitly ends its fence. This line
            // belongs to the outer container, so process it again as
            // ordinary markdown below.
            fence_from = None;
            fence_to = None;
        }

        if rest.trim().is_empty() {
            // A blank line does not end the item.
            blank = true;
            continue;
        }

        // An indented code block inside the item, which runs until the
        // indent drops.
        if in_code && indent_column >= code_floor {
            blank = false;
            continue;
        }
        in_code = false;

        while items.last().is_some_and(|&(_, text)| indent_column < text) {
            items.pop();
        }
        let item = items.last().copied();

        if let Some((_, text)) = item {
            if blank && indent_column >= text + CODE_INDENT {
                code_floor = text + CODE_INDENT;
                in_code = true;
                blank = false;
                continue;
            }
        }
        blank = false;

        let marker = if is_thematic_break(rest) {
            String::new()
        } else {
            list_marker(rest).unwrap_or_default()
        };
        if !marker.is_empty() {
            while items.last().is_some_and(|&(m, _)| m >= indent_column) {
                items.pop();
            }
            let mut marker_indent = indent.clone();
            marker_indent.push_str(&marker);
            items.push((indent_column, columns(&marker_indent)));
        }
        let opened = fence_open(&rest[marker.len()..]);

        let reindented = if !marker.is_empty() || (!items.is_empty() && !indent.is_empty()) {
            reindent(&indent, indent_unit)
        } else {
            indent.clone()
        };

        lines[i] = if matches!(marker.chars().next(), Some('*') | Some('+')) {
            format!("{}{}{}", reindented, BULLET, &rest[1..])
        } else {
            format!("{}{}", reindented, rest)
        };

        if let Some((delimiter_char, delimiter_len)) = opened {
            // A fence can open on a list item's own line: "- ```js".
            fence_from = Some(format!("{}{}", indent, " ".repeat(marker.len())));
            fence_to = Some(format!("{}{}", reindented, " ".repeat(marker.len())));
            fence_delimiter = delimiter_char.to_string().repeat(delimiter_len);
            fence_container = items.last().map(|&(_, text)| text).unwrap_or(0);
        }
    }

    lines.join("\n")
}

/// How wide an indent is, with a tab taking the line to the next stop.
fn columns(indent: &str) -> usize {
    let mut at = 0usize;
    for c in indent.chars() {
        at = if c == '\t' {
            at + CONVERSION_STEP - at % CONVERSION_STEP
        } else {
            at + 1
        };
    }
    at
}

fn leading_indent(line: &str) -> String {
    line.chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

/// Whatever does not divide into steps is kept: it is the two spaces
/// aligning a wrapped line under its item's text, and moving it takes the
/// line out of the item.
fn reindent(indent: &str, indent_unit: &str) -> String {
    let bytes = indent.as_bytes();
    let mut steps = 0usize;
    let mut at = 0usize;
    while at < bytes.len() {
        if bytes[at] == b'\t' {
            steps += 1;
            at += 1;
        } else if at + CONVERSION_STEP <= bytes.len() && bytes[at..at + CONVERSION_STEP] == *b"    "
        {
            steps += 1;
            at += CONVERSION_STEP;
        } else {
            break;
        }
    }
    format!("{}{}", indent_unit.repeat(steps), &indent[at..])
}

/// `(delimiter char, delimiter length)` of a fence that could close: three
/// or more of one delimiter kind, then nothing but the line's end.
fn fence_close_run(line: &str) -> Option<(char, usize)> {
    let (_, run, rest) = fence_delimiter_at(line)?;
    let rest = rest.trim_end_matches([' ', '\t', '\r']);
    if rest.is_empty() {
        return Some(run);
    }
    // A trailing block anchor (` ``` ^anchor `) still closes; the anchor
    // needs whitespace in front of it.
    let body = rest.trim_start_matches([' ', '\t']);
    if body.len() < rest.len() {
        if let Some(anchor) = body.strip_prefix('^') {
            if !anchor.is_empty()
                && anchor
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Some(run);
            }
        }
    }
    None
}

/// `(indent-before, (delimiter char, length), rest)` of a fence delimiter,
/// optionally behind a list marker, at the start of a line.
fn fence_delimiter_at(line: &str) -> Option<(usize, (char, usize), &str)> {
    let indented = line.trim_start_matches([' ', '\t']);
    let indent = line.len() - indented.len();
    let after_list = strip_list_marker_prefix(indented);
    let marker_start = indent + (indented.len() - after_list.len());
    let run_char = after_list.chars().next()?;
    if run_char != '`' && run_char != '~' {
        return None;
    }
    let run_len = after_list.chars().take_while(|c| *c == run_char).count();
    if run_len < 3 {
        return None;
    }
    Some((marker_start, (run_char, run_len), &after_list[run_len..]))
}

/// An opening fence anywhere a list marker could sit. Returns the
/// delimiter, its length, and the info string after it.
fn fence_open_line(line: &str) -> Option<(char, usize, &str)> {
    let (_, run, rest) = fence_delimiter_at(line)?;
    Some((run.0, run.1, rest))
}

fn strip_list_marker_prefix(s: &str) -> &str {
    let bytes = s.as_bytes();
    if matches!(bytes.first(), Some(b'-') | Some(b'*') | Some(b'+'))
        && bytes.get(1).is_some_and(|b| *b == b' ' || *b == b'\t')
    {
        let after = &s[1..];
        let ws = after.len() - after.trim_start_matches([' ', '\t']).len();
        return &s[1 + ws..];
    }
    s
}

/// A fence open on the remainder of a list item's line, e.g. "```python".
fn fence_open(rest: &str) -> Option<(char, usize)> {
    let first = rest.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = rest.chars().take_while(|c| *c == first).count();
    if len < 3 {
        return None;
    }
    Some((first, len))
}

/// Whether a fence closes on its own delimiter. The close is measured from
/// the list container: up to three spaces beyond that point are allowed;
/// four makes the delimiter literal code.
fn closes(rest: &str, delimiter: &str, indent: usize) -> bool {
    if indent > 3 {
        return false;
    }
    let Some((close_char, close_len)) = fence_close_run(rest) else {
        return false;
    };
    let Some(delimiter_char) = delimiter.chars().next() else {
        return false;
    };
    close_char == delimiter_char && close_len >= delimiter.chars().count()
}

/// The list marker a line opens with, including its trailing whitespace
/// (`"- "`, `"1. "`, `"*"` at end of line). Emphasis and `* * *`-style
/// lines do not match.
fn list_marker(rest: &str) -> Option<String> {
    let bytes = rest.as_bytes();
    let mut idx = match bytes.first()? {
        b'-' | b'*' | b'+' => 1usize,
        b'0'..=b'9' => {
            let mut digits = 1usize;
            while digits < bytes.len() && bytes[digits].is_ascii_digit() {
                digits += 1;
            }
            if digits < bytes.len() && (bytes[digits] == b'.' || bytes[digits] == b')') {
                digits + 1
            } else {
                return None;
            }
        }
        _ => return None,
    };
    // The marker must be followed by whitespace, or end the line (a lone
    // trailing `\r` counts as the line's end, as in CRLF documents).
    if idx >= bytes.len() {
        return Some(rest.to_string());
    }
    if bytes[idx] == b'\r' && idx + 1 == bytes.len() {
        return Some(rest.to_string());
    }
    if bytes[idx] != b' ' && bytes[idx] != b'\t' {
        return None;
    }
    while idx < bytes.len() && (bytes[idx] == b' ' || bytes[idx] == b'\t') {
        idx += 1;
    }
    Some(rest[..idx].to_string())
}

/// `"***"` and `"* * *"` open with what looks like a bullet, and are not one.
fn is_thematic_break(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    let Some(first) = bytes.first().copied() else {
        return false;
    };
    if !matches!(first, b'-' | b'*' | b'_') {
        return false;
    }
    let mut i = 1usize;
    let mut count = 1usize;
    loop {
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == first {
            count += 1;
            i += 1;
        } else {
            break;
        }
    }
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'\r' {
        i += 1;
    }
    count >= 3 && i == bytes.len()
}

/// The line after the frontmatter, whose YAML cannot be indented with a
/// tab. A delimiter that is not recognized (including one followed by a
/// stray carriage return) leaves the document to be processed from the top.
fn front_matter_end(lines: &[String]) -> usize {
    let is_delimiter = |line: &str| line.strip_suffix('\r').unwrap_or(line) == "---";
    if !lines.first().is_some_and(|l| is_delimiter(l)) {
        return 0;
    }
    for (i, line) in lines.iter().enumerate().skip(1) {
        if is_delimiter(line) {
            return i + 1;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(content: &str, tabs: bool) -> String {
        let out = markdown_output_for(tabs);
        format_markdown(content, &out.indent_unit)
    }

    #[test]
    fn rewrites_four_space_list_indentation_as_tabs() {
        let converted = "- Block level\n    - testing\n    - test\n        - testing";
        assert_eq!(
            fmt(converted, true),
            "- Block level\n\t- testing\n\t- test\n\t\t- testing"
        );
    }

    #[test]
    fn rewrites_tab_list_indentation_as_spaces() {
        assert_eq!(
            fmt("- Block level\n\t- testing\n\t\t- testing", false),
            "- Block level\n    - testing\n        - testing"
        );
    }

    #[test]
    fn leaves_indentation_already_in_the_vaults_form_alone() {
        assert_eq!(fmt("- one\n    - two", false), "- one\n    - two");
    }

    #[test]
    fn handles_ordered_and_task_lists() {
        assert_eq!(fmt("1. one\n    2. two", true), "1. one\n\t2. two");
        assert_eq!(
            fmt("- [ ] one\n    - [x] two", true),
            "- [ ] one\n\t- [x] two"
        );
    }

    #[test]
    fn keeps_the_alignment_that_holds_a_wrapped_line_inside_its_item() {
        assert_eq!(
            fmt("- one\n    - two\n      wrapped", true),
            "- one\n\t- two\n\t  wrapped"
        );
    }

    #[test]
    fn moves_a_fenced_block_with_its_item_without_touching_the_code() {
        let converted = "- Code\n    - ```python\n      def f():\n          return 1\n      ```";
        assert_eq!(
            fmt(converted, true),
            "- Code\n\t- ```python\n\t  def f():\n\t      return 1\n\t  ```"
        );
    }

    #[test]
    fn leaves_a_list_inside_a_code_fence_as_written() {
        let markdown = "```markdown\n- one\n    - two\n```";
        assert_eq!(fmt(markdown, true), markdown);
    }

    #[test]
    fn leaves_indentation_that_is_not_a_list_alone() {
        let markdown =
            "A paragraph.\n\n    an indented code block\n\n```\n    indented inside a fence\n```";
        assert_eq!(fmt(markdown, true), markdown);
    }

    #[test]
    fn does_not_carry_a_list_across_the_paragraph_that_ends_it() {
        let markdown = "- one\n\nA paragraph.\n\n    an indented code block";
        assert_eq!(fmt(markdown, true), markdown);
    }

    #[test]
    fn leaves_frontmatter_alone() {
        let markdown = "---\naliases:\n  - one\n---\n\n- one";
        assert_eq!(fmt(markdown, true), markdown);
    }

    #[test]
    fn writes_every_bullet_as_a_dash() {
        assert_eq!(
            fmt("* one\n    + two\n        - three", false),
            "- one\n    - two\n        - three"
        );
    }

    #[test]
    fn leaves_ordered_lists_numbered_as_they_were() {
        assert_eq!(fmt("1. one\n2) two", false), "1. one\n2) two");
    }

    #[test]
    fn does_not_mistake_a_thematic_break_for_a_bullet() {
        let markdown = "* * *\n***\n- - -\n___";
        assert_eq!(fmt(markdown, false), markdown);
    }

    #[test]
    fn leaves_emphasis_at_the_start_of_a_line_alone() {
        assert_eq!(
            fmt("*italic* text\n**bold** text", false),
            "*italic* text\n**bold** text"
        );
    }

    #[test]
    fn leaves_crlf_frontmatter_alone() {
        // The \r survives splitting on \n, and an unrecognized delimiter
        // would leave the YAML below to be rewritten as a list.
        let markdown = "---\r\naliases:\r\n    - one\r\n---\r\n\r\n- one\r\n    - two";
        assert_eq!(
            fmt(markdown, true),
            "---\r\naliases:\r\n    - one\r\n---\r\n\r\n- one\r\n\t- two"
        );
    }

    #[test]
    fn closes_a_fence_only_on_its_own_delimiter() {
        let markdown = "- Code\n    - ````markdown\n      ```\n      * not a bullet\n      ```\n      ````\n    - after";
        assert_eq!(
            fmt(markdown, true),
            "- Code\n\t- ````markdown\n\t  ```\n\t  * not a bullet\n\t  ```\n\t  ````\n\t- after"
        );
    }

    #[test]
    fn a_tilde_line_does_not_close_a_backtick_fence() {
        let markdown = "```\n~~~\n* not a bullet\n```";
        assert_eq!(fmt(markdown, true), markdown);
    }

    #[test]
    fn formatting_what_was_already_formatted_changes_nothing() {
        let converted = "---\na: 1\n---\n\n* one\n    + two\n        - three";
        for tabs in [true, false] {
            let once = fmt(converted, tabs);
            assert_eq!(fmt(&once, tabs), once);
        }
    }

    #[test]
    fn leaves_a_crlf_thematic_break_as_it_is() {
        let markdown = "- one\r\n\r\n* * *\r\n\r\n***";
        assert_eq!(fmt(markdown, true), markdown);
    }

    #[test]
    fn a_fence_like_line_indented_four_past_its_fence_is_code_not_a_close() {
        let markdown = "```\n    ```\n* not a bullet\n```\n* a bullet";
        assert_eq!(
            fmt(markdown, true),
            "```\n    ```\n* not a bullet\n```\n- a bullet"
        );
    }

    #[test]
    fn leaves_an_indented_code_block_inside_a_list_item_literal() {
        let markdown = "- one\n\n      * literal\n      + literal";
        assert_eq!(fmt(markdown, true), markdown);
    }

    #[test]
    fn still_nests_a_sub_item_that_follows_a_blank_line() {
        assert_eq!(
            fmt("- one\n    - two\n\n        - three", true),
            "- one\n\t- two\n\n\t\t- three"
        );
    }

    #[test]
    fn an_outdented_fence_cannot_close_a_fence_that_was_inside_a_list() {
        let markdown = "- item\n  ```\n  code\n```\n* literal\n```";
        assert_eq!(fmt(markdown, true), markdown);
    }

    #[test]
    fn restores_the_parent_item_before_recognizing_its_indented_code() {
        let markdown = "- one\n    - two\n  parent continuation\n\n      * literal";
        assert_eq!(
            fmt(markdown, true),
            "- one\n\t- two\n  parent continuation\n\n      * literal"
        );
    }

    #[test]
    fn a_blank_line_does_not_end_a_fence_inside_a_list_item() {
        let markdown = "- item\n  ```js\n  const a = 1;\n\n  * not a bullet\n  ```\n* after";
        assert_eq!(
            fmt(markdown, true),
            "- item\n  ```js\n  const a = 1;\n\n  * not a bullet\n  ```\n- after"
        );
    }

    #[test]
    fn formatted_markdown_none_preserves_source() {
        assert_eq!(
            formatted_markdown("- one\n    - two", None),
            "- one\n    - two"
        );
        assert_eq!(
            formatted_markdown("- one\n    - two", Some(&markdown_output_for(true))),
            "- one\n\t- two"
        );
    }

    #[test]
    fn merges_frontmatter() {
        let note = "---\ntitle: A\n---\nbody";
        let mut extra = Map::new();
        extra.insert("created".into(), Json::String("2024-01-01".into()));
        let merged = merge_note_frontmatter(note, extra);
        // Key order is not asserted: serde_json's `preserve_order` feature is
        // on in the app build (genui-lang enables it, and Cargo unifies
        // features) but off when this crate is tested alone, so the order
        // differs between `cargo test -p jasper-import` and `--workspace`.
        assert!(merged.starts_with("---\n"), "{merged}");
        let (fm, body) = crate::util::parse_front_matter_block(&merged).unwrap();
        assert_eq!(fm.len(), 2, "{merged}");
        assert_eq!(fm["title"], "A");
        assert_eq!(fm["created"], "2024-01-01");
        assert_eq!(body, "body");
    }

    #[test]
    fn merge_keeps_existing_keys_and_fills_nulls() {
        let note = "---\ntitle: A\nnote: null\n---\nbody";
        let mut extra = Map::new();
        extra.insert("title".into(), Json::String("Kept".into()));
        extra.insert("note".into(), Json::String("filled".into()));
        let merged = merge_note_frontmatter(note, extra);
        let (fm, body) = crate::util::parse_front_matter_block(&merged).unwrap();
        assert_eq!(fm["title"], "A");
        assert_eq!(fm["note"], "filled");
        assert_eq!(body, "body");
    }

    #[test]
    fn merge_serializes_lists_and_nested_maps_through_yaml() {
        let note = "---\ntitle: A\n---\nbody";
        let mut extra = Map::new();
        extra.insert("tags".into(), serde_json::json!(["travel", "wishlist"]));
        extra.insert(
            "meta".into(),
            serde_json::json!({ "source": "csv", "row": 3 }),
        );
        let merged = merge_note_frontmatter(note, extra);
        let (fm, _) = crate::util::parse_front_matter_block(&merged).unwrap();
        assert_eq!(fm["tags"], serde_json::json!(["travel", "wishlist"]));
        assert_eq!(fm["meta"]["row"], 3);
        assert!(
            merged.contains("  - travel"),
            "block list, not inline: {merged}"
        );
    }

    #[test]
    fn merge_without_frontmatter_keeps_the_body() {
        let mut extra = Map::new();
        extra.insert("a".into(), Json::String("b".into()));
        assert_eq!(
            merge_note_frontmatter("plain body", extra.clone()),
            "---\na: b\n---\nplain body"
        );
        assert_eq!(
            merge_note_frontmatter("plain body", Map::new()),
            "plain body"
        );
    }

    #[test]
    fn standardizes_endings() {
        assert_eq!(standardize_markdown("a\r\nb\r"), "a\nb\n");
        assert_eq!(standardize_markdown("a\n\n\n"), "a\n");
    }

    #[test]
    fn standardize_puts_the_closing_delimiter_on_its_own_line() {
        assert_eq!(
            standardize_markdown("---\ntitle: A\n--- trailer\nbody"),
            "---\ntitle: A\n---\ntrailer\nbody\n"
        );
        assert_eq!(
            standardize_markdown("---\ntitle: A\n---   \nbody"),
            "---\ntitle: A\n---\nbody\n"
        );
        // Already well-formed frontmatter is untouched.
        assert_eq!(
            standardize_markdown("---\ntitle: A\n---\nbody\n"),
            "---\ntitle: A\n---\nbody\n"
        );
        // An unterminated opener is not frontmatter; leave it alone.
        assert_eq!(
            standardize_markdown("---\ntitle: A\nbody\n"),
            "---\ntitle: A\nbody\n"
        );
    }

    #[test]
    fn standardize_leaves_code_fences_untouched() {
        let content = "text\n\n```js\n  indented code\n    more\n```\n\n";
        assert_eq!(
            standardize_markdown(content),
            "text\n\n```js\n  indented code\n    more\n```\n"
        );
    }

    #[test]
    fn remaps_wikilinks_with_alias_and_anchor() {
        let out = remap_wikilinks(
            "see [[Old/Note|the note]] and [[Old/Note#Top]] but [[Missing]] stays",
            &|t: &str| {
                if t == "Old/Note" {
                    Some("Imported/Note".to_string())
                } else {
                    None
                }
            },
        );
        assert_eq!(
            out,
            "see [[Imported/Note|the note]] and [[Imported/Note#Top]] but [[Missing]] stays"
        );
    }

    #[test]
    fn remap_leaves_fenced_wikilinks_as_code() {
        let content = "see [[Old/Note]]\n\n```\n[[Old/Note]]\n```\n\n[[Old/Note]] again";
        let out = remap_wikilinks(content, &|t: &str| {
            (t == "Old/Note").then(|| "New/Note".to_string())
        });
        assert_eq!(
            out,
            "see [[New/Note]]\n\n```\n[[Old/Note]]\n```\n\n[[New/Note]] again"
        );
    }

    #[test]
    fn infers_title() {
        assert_eq!(
            title_from_content("\n# Heading\nbody"),
            Some("Heading".into())
        );
        assert_eq!(title_from_content("no heading"), None);
    }

    #[test]
    fn relative_paths_between_notes() {
        assert_eq!(
            relative_path("Import/Notes/Index.md", "Import/Notes/Journal/A day one.md"),
            "Journal/A day one.md"
        );
        assert_eq!(
            relative_path("Journal/Day.md", "Archive/Old/Note.md"),
            "../Archive/Old/Note.md"
        );
        assert_eq!(relative_path("Note.md", "Note.md"), "Note.md");
    }

    #[test]
    fn escapes_pipes_for_table_cells() {
        assert_eq!(escape_pipes("[[Target.md|a|b]]"), "[[Target.md\\|a\\|b]]");
        // An already-escaped pipe is not escaped twice.
        assert_eq!(escape_pipes("[[Target.md\\|a]]"), "[[Target.md\\|a]]");
    }

    #[test]
    fn marks_fence_lines() {
        let text = "prose\n```js\ncode\n```\nafter\n- item\n  ```\n  x\n  ```";
        let fenced = markdown_fence_lines(text);
        assert_eq!(
            fenced,
            vec![false, true, true, true, false, false, true, true, true]
        );
        // An info string repeating the delimiter does not open a fence.
        assert_eq!(markdown_fence_lines("``` ` ``\nprose"), vec![true, false]);
    }

    #[test]
    fn outside_fences_rewrites_prose_only() {
        let out = outside_markdown_fences("a\n```\nb\n```\nc", &mut |s| s.to_uppercase());
        assert_eq!(out, "A\n```\nb\n```\nC");
    }

    #[test]
    fn escapes_leading_constructs() {
        assert_eq!(escape_inline("a [b] `c` <d>"), "a \\[b\\] \\`c\\` \\<d>");
        assert_eq!(escape_line_start("1. hello"), "1\\. hello");
        assert_eq!(escape_line_start("# Heading"), "\\# Heading");
        assert_eq!(escape_line_start("- item"), "\\- item");
        assert_eq!(escape_line_start("> quote"), "\\> quote");
        assert_eq!(escape_line_start("```"), "\\```");
        assert_eq!(escape_line_start("plain"), "plain");
        assert_eq!(escape_line_start("  # indented"), "  \\# indented");
    }

    #[test]
    fn picks_a_fence_longer_than_any_backtick_run() {
        assert_eq!(fence_for(&["plain"]), "```");
        assert_eq!(fence_for(&["a ``` b"]), "````");
    }

    #[test]
    fn finds_the_next_non_blank_line() {
        let lines: Vec<&str> = "a\n\n  \nb".split('\n').collect();
        assert_eq!(next_non_blank_line(&lines, 1), Some("b"));
        assert_eq!(next_non_blank_line(&lines, 3), Some("b"));
    }
}

#[cfg(test)]
#[path = "markdown_output_hostile_tests.rs"]
mod hostile_tests;
