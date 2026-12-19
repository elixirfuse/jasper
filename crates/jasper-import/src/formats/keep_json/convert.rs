//! Google Keep note conversion (port of `keep/models.ts`, `keep/convert.ts`,
//! and `keep/util.ts`).
//!
//! A parsed Takeout note JSON becomes one markdown file: frontmatter carries
//! aliases (extra title lines) and tags (Keep state and labels), the body is
//! the note text (rich HTML converted when it carries formatting), checklist
//! items become wikilink-style task boxes, attachments become embed links,
//! and web-link annotations become an Annotations section. Keep stores
//! timestamps in microseconds; the vault expects milliseconds.

use serde_json::{Map, Value};

use super::models::{KeepAnnotation, KeepJson};
use crate::markdown_output::outside_markdown_fences;
use crate::util::serialize_front_matter;

use super::html_keep::{
    has_keep_formatting, normalize_keep_formatting, parse_body, replace_headings_with_paragraphs,
    serialize_children, unwrap_spans, unwrap_underlines_with_markers,
};

pub(crate) const UNDERLINE_START: &str = "\u{E000}KEEP-UNDERLINE-START\u{E001}";
pub(crate) const UNDERLINE_END: &str = "\u{E000}KEEP-UNDERLINE-END\u{E001}";

// ---------------------------------------------------------------------------
// Tag helpers (keep/util.ts)
// ---------------------------------------------------------------------------

/// Clean a value into a tag: illegal punctuation goes, spaces become
/// hyphens, and a leading digit gains an underscore prefix.
pub(crate) fn sanitize_keep_tag(name: &str) -> String {
    let mut tag = crate::util::sanitize_tag(name, "");
    if tag.contains(' ') {
        tag = tag.replace(' ', "-");
    }
    if tag.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        tag.insert(0, '_');
    }
    tag
}

/// Lowercase with the first letter capitalised.
fn to_sentence_case(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
    match first {
        Some(head) => format!("{head}{}", chars.as_str().to_lowercase()),
        None => String::new(),
    }
}

fn prefix_is_excluded(c: char) -> bool {
    c.is_alphabetic()
        || c.is_numeric()
        || matches!(c, '_' | '/' | '#' | ':' | '?' | '&' | '=' | '%' | '-')
}

fn tail_char_blocks_tag(c: char) -> bool {
    c.is_alphabetic() || c.is_numeric() || matches!(c, '_' | '/' | '-')
}

/// Rewrite a single label's inline `#` mentions. Punctuation and Markdown
/// delimiters may precede a tag; URL/word characters may not, so URL
/// fragments and `issue#123` stay alone. An optional backslash before the
/// hash is consumed. Matches are non-overlapping, left to right.
fn replace_label_mentions(text: &str, label: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let literal: Vec<char> = label.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    'scan: while i < chars.len() {
        // The `(^|[^\p{L}\p{N}_/#:?&=%-])` prefix group: empty at the very
        // start, else one excluded-class escape.
        let mut j = i;
        let mut prefix: Option<char> = None;
        if i == 0 {
            if !prefix_is_excluded(chars[0]) {
                prefix = Some(chars[0]);
                j = 1;
            }
        } else if !prefix_is_excluded(chars[i]) {
            prefix = Some(chars[i]);
            j = i + 1;
        } else {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        // `\\?` — an optional escaped hash.
        if j < chars.len() && chars[j] == '\\' {
            j += 1;
        }
        if j >= chars.len() || chars[j] != '#' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        j += 1;
        // The literal label text.
        if j + literal.len() > chars.len() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        if chars[j..j + literal.len()] != literal[..] {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        j += literal.len();
        // `(?![\p{L}\p{N}_/-])` negative lookahead.
        if j < chars.len() && tail_char_blocks_tag(chars[j]) {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        // Match: emit prefix + sanitized tag, consuming the match only.
        if let Some(p) = prefix {
            out.push(p);
        }
        out.push('#');
        out.push_str(&sanitize_keep_tag(label));
        i = j;
        continue 'scan;
    }
    out
}

/// Normalize inline hashtags that correspond to labels exported with the
/// note (longest labels first; a replacement is not rescanned by the same
/// label, but later passes do see earlier output, as in the reference).
#[cfg(test)]
pub(crate) fn sanitize_tags(text: &str, labels: &[String]) -> String {
    sanitize_tags_prepared(text, &prepare_labels(labels))
}

struct TrieNode {
    children: Vec<(char, usize)>,
    rank: Option<usize>,
}

/// Labels deduplicated (first occurrence wins) and ordered longest first,
/// plus a character trie so [`next_mentioned`] matches `#label` prefixes in
/// one pass without scanning every distinct label length at every `#`.
struct PreparedLabels {
    ordered: Vec<String>,
    trie: Vec<TrieNode>,
}

/// Computed once per note: redoing it per checklist item, with a `Vec`
/// membership dedupe, was quadratic in the label count for every item.
fn prepare_labels(labels: &[String]) -> PreparedLabels {
    let mut seen = std::collections::HashSet::new();
    let mut ordered: Vec<String> = labels
        .iter()
        .filter(|label| !label.is_empty() && seen.insert(label.as_str()))
        .cloned()
        .collect();
    ordered.sort_by_key(|label| std::cmp::Reverse(label.chars().count()));
    let mut trie = vec![TrieNode {
        children: Vec::new(),
        rank: None,
    }];
    for (rank, label) in ordered.iter().enumerate() {
        let mut node = 0usize;
        for ch in label.chars() {
            let next = match trie[node].children.iter().find(|(c, _)| *c == ch) {
                Some(&(_, idx)) => idx,
                None => {
                    let idx = trie.len();
                    trie.push(TrieNode {
                        children: Vec::new(),
                        rank: None,
                    });
                    trie[node].children.push((ch, idx));
                    idx
                }
            };
            node = next;
        }
        trie[node].rank = Some(rank);
    }
    PreparedLabels { ordered, trie }
}

/// Lowest rank at or after `from` of a label written as `#label` somewhere
/// in `text`. Walks the label trie from each `#` so cost is bounded by the
/// matching prefix depth rather than `#` count times distinct label lengths.
fn next_mentioned(text: &str, labels: &PreparedLabels, from: usize) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        if ch != '#' {
            continue;
        }
        let mut node = 0usize;
        for next_ch in text[idx + 1..].chars() {
            let Some(&(_, next_node)) = labels.trie[node]
                .children
                .iter()
                .find(|(c, _)| *c == next_ch)
            else {
                break;
            };
            node = next_node;
            if let Some(rank) = labels.trie[node].rank {
                if rank >= from && best.is_none_or(|b| rank < b) {
                    best = Some(rank);
                }
            }
        }
    }
    best
}

/// [`sanitize_tags`] over labels already run through [`prepare_labels`].
fn sanitize_tags_prepared(text: &str, labels: &PreparedLabels) -> String {
    // Every rewrite needs `#label` in the text; checking that first skips
    // the label lookups for the (usual) text with no hashtag at all.
    if !text.contains('#') {
        return text.to_string();
    }
    // Same order and passes as testing every label in turn: a rewrite can
    // create a mention of a later label, so the search restarts on the new
    // text, from the next rank. Testing every label per text was
    // quadratic in items x labels.
    let mut out = text.to_string();
    let mut from = 0;
    while let Some(rank) = next_mentioned(&out, labels, from) {
        out = replace_label_mentions(&out, &labels.ordered[rank]);
        from = rank + 1;
    }
    out
}

// ---------------------------------------------------------------------------
// Rich text
// ---------------------------------------------------------------------------

/// Convert the inline CSS used by Keep's HTML export into semantic markup,
/// run the HTML-to-Markdown converter, and restore underline markers.
/// `plain_text` wins whenever the HTML adds nothing over it.
pub(crate) fn format_keep_html(
    html: &str,
    plain_text: Option<&str>,
    demote_headings: bool,
) -> String {
    // `parsed` owns the document, which must outlive every read of the
    // body handle (dropping an ancestor detaches its children lists).
    let parsed = parse_body(html);
    let body = &*parsed;
    let has_plain = plain_text.map(|t| !t.trim().is_empty()).unwrap_or(false);
    if has_plain && !has_keep_formatting(body) {
        return plain_text.unwrap_or("").to_string();
    }
    if demote_headings {
        replace_headings_with_paragraphs(body);
    }
    normalize_keep_formatting(body);
    unwrap_spans(body);
    unwrap_underlines_with_markers(body, UNDERLINE_START, UNDERLINE_END);
    let serialized = serialize_children(body);
    let markdown = crate::html_to_md::html_to_markdown(&serialized)
        .trim()
        .replace(UNDERLINE_START, "<u>")
        .replace(UNDERLINE_END, "</u>");
    // The converter escapes a line-starting `#` as `\#`; the reference keeps
    // literal hash-prefixed text (inside checklist items it is plain text).
    let markdown = markdown
        .lines()
        .map(|line| match line.strip_prefix("\\#") {
            Some(rest) => format!("#{rest}"),
            None => line.to_string(),
        })
        .collect::<Vec<String>>()
        .join("\n");
    if markdown.is_empty() {
        plain_text.unwrap_or("").to_string()
    } else {
        markdown
    }
}

/// The note body: rich HTML when present (with the plain text as a
/// fallback), else the plain text.
pub(crate) fn format_keep_text(note: &KeepJson) -> String {
    match note.text_content_html.as_deref() {
        Some(html) => format_keep_html(html, note.text_content.as_deref(), false),
        None => note.text_content.clone().unwrap_or_default(),
    }
}

/// Checklist items have no interior structure: newline runs collapse into
/// `<br>` so the item stays a single line.
fn flatten_keep_list_item(markdown: &str) -> String {
    let chars: Vec<char> = markdown.chars().collect();
    let mut out = String::with_capacity(markdown.len());
    let mut i = 0usize;
    while i < chars.len() {
        // `\r?\n` followed by any number of `(?:[ \t]*\r?\n)`.
        let is_newline =
            chars[i] == '\n' || (chars[i] == '\r' && i + 1 < chars.len() && chars[i + 1] == '\n');
        if !is_newline {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        i += if chars[i] == '\r' { 2 } else { 1 };
        loop {
            let mut j = i;
            while j < chars.len() && (chars[j] == ' ' || chars[j] == '\t') {
                j += 1;
            }
            if j < chars.len()
                && (chars[j] == '\n'
                    || (chars[j] == '\r' && j + 1 < chars.len() && chars[j + 1] == '\n'))
            {
                i = if chars[j] == '\r' { j + 2 } else { j + 1 };
            } else {
                break;
            }
        }
        out.push_str("<br>");
    }
    out
}

/// Checklist-item rich text: headings are demoted first (they have no
/// structural meaning inside an item), then newlines collapse.
pub(crate) fn format_keep_list_html(html: &str, plain_text: Option<&str>) -> String {
    flatten_keep_list_item(&format_keep_html(html, plain_text, true))
}

// ---------------------------------------------------------------------------
// Frontmatter + annotations
// ---------------------------------------------------------------------------

fn collect_tags(note: &KeepJson) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();

    if let Some(color) = note.color.as_deref() {
        if color != "DEFAULT" {
            tags.push(format!(
                "Keep/Color/{}",
                to_sentence_case(&color.to_lowercase())
            ));
        }
    }
    if note.is_pinned.unwrap_or(false) {
        tags.push("Keep/Pinned".to_string());
    }
    if note.tasks.as_ref().is_some_and(|tasks| !tasks.is_empty()) {
        tags.push("Keep/Task".to_string());
    }
    if note.attachments.is_some() {
        tags.push("Keep/Attachment".to_string());
    }
    if note.is_archived.unwrap_or(false) {
        tags.push("Keep/Archived".to_string());
    }
    if note.is_trashed.unwrap_or(false) {
        tags.push("Keep/Deleted".to_string());
    }
    for label in note.labels.iter().flatten() {
        tags.push(format!("Keep/Label/{}", label.name));
    }

    tags
}

/// Simple list values offered to the shared note-template editor. Keys the
/// reference leaves undefined are omitted (JSON semantics).
pub(crate) fn keep_template_variables(note: &KeepJson) -> Map<String, Value> {
    let mut vars = Map::new();
    if let Some(archived) = note.is_archived {
        vars.insert("isArchived".into(), Value::Bool(archived));
    }
    if let Some(pinned) = note.is_pinned {
        vars.insert("isPinned".into(), Value::Bool(pinned));
    }
    if let Some(trashed) = note.is_trashed {
        vars.insert("isTrashed".into(), Value::Bool(trashed));
    }
    if let Some(title) = note.title.as_deref() {
        vars.insert("title".into(), Value::String(title.to_string()));
    }
    if let Some(color) = note.color.as_deref() {
        vars.insert("color".into(), Value::String(color.to_string()));
    }
    let labels: Vec<Value> = note
        .labels
        .iter()
        .flatten()
        .map(|label| label.name.clone())
        .filter(|name| !name.is_empty())
        .map(Value::String)
        .collect();
    vars.insert("labels".into(), Value::Array(labels));
    if let Some(sharees) = note.sharees.clone() {
        vars.insert("sharees".into(), sharees);
    }
    if let Some(annotations) = note.annotations_raw.clone() {
        vars.insert("annotations".into(), annotations);
    }
    vars
}

fn normalize_annotation_text(value: Option<&str>) -> String {
    let text = value.unwrap_or("");
    let mut collapsed = String::with_capacity(text.len());
    let mut in_whitespace = false;
    for c in text.chars() {
        if c.is_whitespace() {
            in_whitespace = true;
        } else {
            if in_whitespace && !collapsed.is_empty() {
                collapsed.push(' ');
            }
            in_whitespace = false;
            collapsed.push(c);
        }
    }
    collapsed
}

fn escape_markdown_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn annotation_url(url: &str) -> String {
    let escaped = url.replace('<', "%3C").replace('>', "%3E");
    format!("<{escaped}>")
}

fn annotation_primary_text(annotation: &KeepAnnotation) -> String {
    let title = normalize_annotation_text(annotation.title.as_deref());
    let url = normalize_annotation_text(annotation.url.as_deref());
    let description = normalize_annotation_text(annotation.description.as_deref());

    if !title.is_empty() && !url.is_empty() {
        return format!(
            "[{}]({})",
            escape_markdown_text(&title),
            annotation_url(&url)
        );
    }
    if !url.is_empty() {
        return annotation_url(&url);
    }
    if !title.is_empty() {
        return escape_markdown_text(&title);
    }
    escape_markdown_text(&description)
}

/// An `## Annotations` section for the note's saved links.
pub(crate) fn format_annotations(annotations: Option<&Vec<KeepAnnotation>>) -> String {
    let mut items: Vec<String> = Vec::new();

    for annotation in annotations.into_iter().flatten() {
        let primary = annotation_primary_text(annotation);
        if primary.is_empty() {
            continue;
        }

        items.push(format!("- {primary}"));

        let title = normalize_annotation_text(annotation.title.as_deref());
        let description = normalize_annotation_text(annotation.description.as_deref());
        if !description.is_empty()
            && description != title
            && escape_markdown_text(&description) != primary
        {
            items.push(format!("  {}", escape_markdown_text(&description)));
        }
    }

    if items.is_empty() {
        String::new()
    } else {
        format!("## Annotations\n\n{}", items.join("\n"))
    }
}

// ---------------------------------------------------------------------------
// Strict line breaks
// ---------------------------------------------------------------------------

/// `segment.replace(/(?<! {2})\r?\n/g, '  \n')`: every newline becomes a
/// hard break unless two spaces already precede it.
fn strict_line_breaks_segment(segment: &str) -> String {
    let chars: Vec<char> = segment.chars().collect();
    let mut out = String::with_capacity(segment.len() + 8);
    let mut i = 0usize;
    while i < chars.len() {
        let is_break =
            chars[i] == '\n' || (chars[i] == '\r' && i + 1 < chars.len() && chars[i + 1] == '\n');
        if !is_break {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let width = if chars[i] == '\r' { 2 } else { 1 };
        let already_hard = i >= 2 && chars[i - 1] == ' ' && chars[i - 2] == ' ';
        if already_hard {
            for c in &chars[i..i + width] {
                out.push(*c);
            }
        } else {
            out.push_str("  \n");
        }
        i += width;
    }
    out
}

/// Apply hard-break spacing outside fenced code.
fn apply_strict_line_breaks(text: &str) -> String {
    outside_markdown_fences(text, &mut |segment| strict_line_breaks_segment(segment))
}

// ---------------------------------------------------------------------------
// The conversion
// ---------------------------------------------------------------------------

/// One converted Takeout note.
pub(crate) struct ConvertedKeepNote {
    pub content: String,
    /// Keep stores microseconds; the vault expects milliseconds.
    pub ctime: i64,
    pub mtime: i64,
}

/// Convert a Takeout note into markdown. `resolve_attachment` maps a
/// source attachment path to its vault destination (identity by default).
pub(crate) fn convert_keep_note(
    note: &KeepJson,
    filename: &str,
    strict_line_breaks: bool,
    resolve_attachment: &dyn Fn(&str) -> String,
) -> ConvertedKeepNote {
    let mut front_matter = Map::new();

    // `if (keepJson.title)` — an empty title is falsy and yields nothing.
    if let Some(title) = note.title.as_deref().filter(|title| !title.is_empty()) {
        let aliases: Vec<Value> = title
            .split('\n')
            .filter(|alias| *alias != filename)
            .map(|alias| Value::String(alias.to_string()))
            .collect();
        if !aliases.is_empty() {
            front_matter.insert("aliases".into(), Value::Array(aliases));
        }
    }

    let tags = collect_tags(note);
    if !tags.is_empty() {
        let rendered: Vec<Value> = tags
            .iter()
            .map(|tag| Value::String(sanitize_keep_tag(tag)))
            .collect();
        front_matter.insert("tags".into(), Value::Array(rendered));
    }
    let label_names: Vec<String> = note
        .labels
        .iter()
        .flatten()
        .map(|label| label.name.clone())
        .filter(|name| !name.is_empty())
        .collect();
    let label_names = prepare_labels(&label_names);

    let mut parts: Vec<String> = vec![serialize_front_matter(&front_matter)];

    let note_text = format_keep_text(note);
    if !note_text.is_empty() {
        let mut text = sanitize_tags_prepared(&note_text, &label_names);
        if strict_line_breaks {
            text = apply_strict_line_breaks(&text);
        }
        parts.push("\n".to_string());
        parts.push(text);
    }

    if let Some(list_content) = note.list_content.as_ref() {
        let mut items: Vec<String> = Vec::new();
        for item in list_content {
            let text = match item.text_html.as_deref() {
                Some(html) => format_keep_list_html(html, item.text.as_deref()),
                None => flatten_keep_list_item(item.text.as_deref().unwrap_or("")),
            };
            if text.is_empty() {
                continue;
            }
            let marker = if item.is_checked { "X" } else { " " };
            items.push(sanitize_tags_prepared(
                &format!("- [{marker}] {text}"),
                &label_names,
            ));
        }
        parts.push("\n\n".to_string());
        parts.push(items.join("\n"));
    }

    if note.attachments.is_some() {
        parts.push("\n\n".to_string());
        for attachment in note.attachments.iter().flatten() {
            parts.push(format!(
                "![[{}]]",
                resolve_attachment(&attachment.file_path)
            ));
        }
    }

    let annotations = format_annotations(note.annotations.as_ref());
    if !annotations.is_empty() {
        parts.push("\n\n".to_string());
        parts.push(annotations);
    }

    ConvertedKeepNote {
        content: parts.concat(),
        ctime: (note.created_timestamp_usec / 1000.0).floor() as i64,
        mtime: ((if note.user_edited_timestamp_usec > 0.0 {
            note.user_edited_timestamp_usec
        } else {
            note.created_timestamp_usec
        }) / 1000.0)
            .floor() as i64,
    }
}

#[cfg(test)]
#[path = "convert_tests.rs"]
mod tests;
