//! Inline-tag extraction for markdown folder imports (port of the
//! reference `markdown/convert.ts`).
//!
//! `tagsAsProperties` moves `#inline` tags into the frontmatter `tags`
//! list: code (fenced, indented, and inline spans) is masked with spaces
//! so offsets survive unchanged, tags are scanned in the masked text,
//! stripped from the real lines (one adjacent separator collapses), and
//! merged — case-insensitively, keeping order — into the existing
//! frontmatter. The original key order of the frontmatter block is
//! preserved, and notes without tags come back untouched.

/// Characters the vault rejects inside tags (same class as the reference's
/// `ILLEGAL_TAG_CHARS`).
fn is_illegal_tag_char(c: char) -> bool {
    matches!(c,
        '\u{2000}'..='\u{206F}' | '\u{2E00}'..='\u{2E7F}'
        | '\'' | '!' | '"' | '#' | '$' | '%' | '&' | '(' | ')' | '*'
        | '+' | ',' | '.' | ':' | ';' | '<' | '=' | '>' | '?' | '@'
        | '^' | '`' | '{' | '|' | '}' | '~' | '[' | ']' | '\\'
    )
}

/// A tag body character: anything but whitespace and punctuation the vault
/// rejects. `/` and `-` are body characters but not edge characters.
fn is_tag_body_char(c: char) -> bool {
    !c.is_whitespace() && !is_illegal_tag_char(c)
}

fn is_tag_edge_char(c: char) -> bool {
    is_tag_body_char(c) && c != '/' && c != '-'
}

/// The vault rejects all-numeric tags.
fn is_tag(tag: &str) -> bool {
    !tag.chars().all(|c| c.is_ascii_digit())
}

/// Space or tab: the separators a stripped tag may collapse.
fn is_space_char(c: char) -> bool {
    c == ' ' || c == '\t'
}

fn is_blank(line: &[char]) -> bool {
    line.iter().all(|c| c.is_whitespace())
}

/// The result of one conversion: markdown (frontmatter included) and the
/// tags found inline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedMarkdown {
    pub markdown: String,
    pub tags: Vec<String>,
}

/// Move inline tags into frontmatter without rewriting unchanged notes.
pub fn convert_markdown_note(content: &str, tags_as_properties: bool) -> ConvertedMarkdown {
    if !tags_as_properties {
        return ConvertedMarkdown {
            markdown: content.to_string(),
            tags: Vec::new(),
        };
    }

    let parsed = crate::util::parse_front_matter_block(content);
    let existing_tags = parsed
        .as_ref()
        .and_then(|(map, _)| map.get("tags"))
        .map(tag_list)
        .unwrap_or_default();
    // The raw block text, so unrelated keys keep their original order.
    let raw_block = raw_front_matter_block(content);
    if raw_block.is_some() && parsed.is_none() {
        // Frontmatter outside the YAML subset: its own tags cannot be read
        // to merge with, and the block would come out a second time as body.
        return ConvertedMarkdown {
            markdown: content.to_string(),
            tags: Vec::new(),
        };
    }
    let body = match &parsed {
        Some((_, body)) => body.clone(),
        None => content.to_string(),
    };

    // Split into lines and their exact line breaks, preserving both.
    let (lines, breaks) = split_lines_and_breaks(&body);
    let chars: Vec<Vec<char>> = lines
        .iter()
        .map(|line| line.chars().collect::<Vec<_>>())
        .collect();
    let masked = mask_code(&chars);

    let mut found: Vec<String> = Vec::new();
    let mut kept: Vec<Vec<char>> = Vec::with_capacity(lines.len());
    let mut emptied: Vec<bool> = Vec::with_capacity(lines.len());

    for (index, line) in chars.iter().enumerate() {
        let (stripped, tags) = strip_tags(line, &masked[index]);
        found.extend(tags.iter().cloned());
        emptied.push(!tags.is_empty() && stripped.is_empty() && !lines[index].is_empty());
        kept.push(stripped);
    }

    if found.is_empty() {
        return ConvertedMarkdown {
            markdown: content.to_string(),
            tags: Vec::new(),
        };
    }

    let merged = merge_tags(&existing_tags, &found);
    let eol = detect_eol(&body);

    let mut markdown = rebuild_front_matter(raw_block.as_deref(), &merged).replace('\n', &eol);
    let remaining = drop_emptied(&chars, &emptied);
    for (position, index) in remaining.iter().enumerate() {
        markdown.push_str(&kept[*index].iter().collect::<String>());
        if position + 1 < remaining.len() {
            markdown.push_str(breaks[*index].unwrap_or(eol.as_str()));
        }
    }
    ConvertedMarkdown {
        markdown,
        tags: merged,
    }
}

/// The indexes of the lines that survive, with tag-only lines dropped
/// without creating duplicate blank lines (a tag-only line between two
/// blanks takes one of them with it).
fn drop_emptied(lines: &[Vec<char>], emptied: &[bool]) -> Vec<usize> {
    let mut kept: Vec<usize> = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        if !emptied.get(index).copied().unwrap_or(false) {
            kept.push(index);
            index += 1;
            continue;
        }

        let before = kept
            .last()
            .and_then(|i| lines.get(*i))
            .map(|line| is_blank(line))
            .unwrap_or(true);
        let after = lines.get(index + 1).map(|line| is_blank(line));
        if before && after == Some(true) {
            // Consume the following blank line too.
            index += 1;
        }
        index += 1;
    }
    kept
}

/// Split text into lines and the exact separator after each (`None` after
/// the final line).
fn split_lines_and_breaks(text: &str) -> (Vec<&str>, Vec<Option<&str>>) {
    let mut lines = Vec::new();
    let mut breaks: Vec<Option<&str>> = Vec::new();
    let mut rest = text;
    loop {
        let Some(idx) = rest.find('\n') else {
            lines.push(rest);
            breaks.push(None);
            return (lines, breaks);
        };
        if rest[..idx].ends_with('\r') {
            lines.push(&rest[..idx - 1]);
            breaks.push(Some(&rest[idx - 1..idx + 1]));
            rest = &rest[idx + 1..];
        } else {
            lines.push(&rest[..idx]);
            breaks.push(Some(&rest[idx..idx + 1]));
            rest = &rest[idx + 1..];
        }
    }
}

/// The document's line-ending style: `\r\n` when any break uses it.
fn detect_eol(body: &str) -> String {
    if body.contains("\r\n") {
        "\r\n".to_string()
    } else {
        "\n".to_string()
    }
}

/// The raw inner text of a leading frontmatter block, mirroring the
/// crate's block-boundary rules, so unrelated keys can be re-emitted
/// verbatim in their original order.
fn raw_front_matter_block(content: &str) -> Option<String> {
    let rest = content
        .strip_prefix("---\r\n")
        .or_else(|| content.strip_prefix("---\n"))?;
    let end = rest.find("\n---")?;
    let block = rest[..end].strip_suffix('\r').unwrap_or(&rest[..end]);
    Some(block.to_string())
}

/// Rebuild a note head from its raw frontmatter block with `tags` set:
/// the key's value is replaced in place when the block already has one,
/// otherwise the key is appended, so unrelated keys keep their order.
fn rebuild_front_matter(raw_block: Option<&str>, tags: &[String]) -> String {
    let tag_lines = tag_value_lines(tags);
    let Some(block) = raw_block else {
        let mut out = String::from("---\ntags:\n");
        out.push_str(&tag_lines);
        out.push_str("---\n");
        return out;
    };

    // `lines` drops a `\r` too: the caller puts the note's line breaks back.
    let block_lines: Vec<&str> = block.lines().collect();
    let is_key_start = |line: &&str| {
        !line.is_empty()
            && !line.starts_with(' ')
            && !line.starts_with('\t')
            && !line.starts_with('#')
    };

    let mut out = String::from("---\n");
    let mut tags_replaced = false;
    let mut index = 0usize;
    while index < block_lines.len() {
        let line = block_lines[index];
        if !tags_replaced && is_key_start(&line) && key_of(line).as_deref() == Some("tags") {
            // The key stays where it was; only its value is rebuilt.
            out.push_str("tags:\n");
            out.push_str(&tag_lines);
            tags_replaced = true;
            // Skip the key's own value lines (everything up to the next
            // top-level key or block end).
            index += 1;
            while index < block_lines.len() && !is_key_start(&block_lines[index]) {
                index += 1;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
        index += 1;
    }
    if !tags_replaced {
        out.push_str("tags:\n");
        out.push_str(&tag_lines);
    }
    out.push_str("---\n");
    out
}

/// The key of a top-level `key: value` line.
fn key_of(line: &str) -> Option<String> {
    let colon = line.find(':')?;
    let key = line[..colon].trim();
    if key.is_empty() {
        None
    } else {
        Some(key.to_string())
    }
}

/// Block-style list lines (`  - item`) for a tags value, quoting only what
/// YAML would otherwise misread.
fn tag_value_lines(tags: &[String]) -> String {
    let mut out = String::new();
    for tag in tags {
        out.push_str("  - ");
        out.push_str(&yaml_plain_or_quoted(tag));
        out.push('\n');
    }
    out
}

/// Emit a scalar plainly when safe, quoted when not.
fn yaml_plain_or_quoted(value: &str) -> String {
    let looks_numeric = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'));
    let needs_quotes = looks_numeric
        || value.is_empty()
        || value.starts_with([
            '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%',
            '@', '`',
        ])
        || value.contains(": ")
        || value.ends_with(':')
        || value.contains(" #")
        || value != value.trim();
    if needs_quotes {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        value.to_string()
    }
}

/// Mask code with spaces to preserve offsets: fenced blocks, indented code
/// blocks, and inline code spans (including multiline ones).
fn mask_code(lines: &[Vec<char>]) -> Vec<Vec<char>> {
    let mut block_code = vec![false; lines.len()];

    let mut fence: Option<(char, usize)> = None;
    let mut in_indented_code = false;

    for (index, line) in lines.iter().enumerate() {
        let blank = is_blank(line);
        let fence_match = fence_line(line);

        if let Some((fence_char, fence_len)) = fence {
            block_code[index] = true;
            // Closing fences must match the opener and stand alone.
            if let Some((close_char, close_len, info)) = fence_match {
                if close_char == fence_char
                    && close_len >= fence_len
                    && info.iter().all(|c| c.is_whitespace())
                {
                    fence = None;
                }
            }
            continue;
        }

        if let Some((open_char, open_len, _)) = fence_match {
            fence = Some((open_char, open_len));
            block_code[index] = true;
            in_indented_code = false;
            continue;
        }

        // Indented code must follow a block boundary.
        if indented_code_line(line)
            && (in_indented_code || index == 0 || previous_blank(lines, index))
        {
            in_indented_code = true;
            block_code[index] = true;
            continue;
        }

        // Blank lines remain part of an indented code block.
        if blank && in_indented_code {
            block_code[index] = true;
            continue;
        }

        if !blank {
            in_indented_code = false;
        }
        block_code[index] = false;
    }

    let mut masked: Vec<Vec<char>> = Vec::with_capacity(lines.len());
    let mut index = 0usize;
    while index < lines.len() {
        if block_code[index] {
            masked.push(vec![' '; lines[index].len()]);
            index += 1;
            continue;
        }
        if is_blank(&lines[index]) {
            masked.push(lines[index].clone());
            index += 1;
            continue;
        }

        let mut end = index + 1;
        while end < lines.len() && !block_code[end] && !is_blank(&lines[end]) {
            end += 1;
        }
        let mut joined: Vec<char> = Vec::new();
        for (at, line) in lines[index..end].iter().enumerate() {
            if at > 0 {
                joined.push('\n');
            }
            joined.extend_from_slice(line);
        }
        let span_masked = mask_inline_code(&joined);
        let mut piece: Vec<char> = Vec::new();
        for c in span_masked {
            if c == '\n' {
                masked.push(std::mem::take(&mut piece));
            } else {
                piece.push(c);
            }
        }
        masked.push(piece);
        index = end;
    }

    masked
}

fn previous_blank(lines: &[Vec<char>], index: usize) -> bool {
    index > 0 && is_blank(&lines[index - 1])
}

/// Whether a line opens or could close a fence: up to three spaces of
/// indent, then a run of three or more backticks (whose info string holds
/// no further backtick — so ```` ```a``` ```` is a code span, not a fence)
/// or three or more tildes. Returns `(delimiter char, run length, info)`.
fn fence_line(line: &[char]) -> Option<(char, usize, Vec<char>)> {
    let mut indent = 0usize;
    while indent < line.len() && line[indent] == ' ' {
        indent += 1;
    }
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let first = *rest.first()?;
    if first != '`' && first != '~' {
        return None;
    }
    let run = rest.iter().take_while(|c| **c == first).count();
    if run < 3 {
        return None;
    }
    let info: Vec<char> = rest[run..].to_vec();
    // A backtick fence's info string cannot contain a backtick.
    if first == '`' && info.contains(&'`') {
        return None;
    }
    Some((first, run, info))
}

/// Whether a line opens an indented code block: four spaces or one tab.
fn indented_code_line(line: &[char]) -> bool {
    if line.first() == Some(&'\t') {
        return true;
    }
    line.len() >= 4 && line.iter().take(4).all(|c| *c == ' ')
}

/// Mask inline code spans, including multiline ones, with spaces.
fn mask_inline_code(content: &[char]) -> Vec<char> {
    let mut masked = content.to_vec();
    let mut i = 0usize;

    while i < content.len() {
        if content[i] != '`' {
            i += 1;
            continue;
        }

        let open = i;
        while i < content.len() && content[i] == '`' {
            i += 1;
        }
        let ticks = i - open;

        let mut close = i;
        while close < content.len() {
            if content[close] != '`' {
                close += 1;
                continue;
            }
            let mut run = close;
            while run < content.len() && content[run] == '`' {
                run += 1;
            }
            if run - close == ticks {
                break;
            }
            close = run;
        }

        if close >= content.len() {
            // Unmatched backticks open nothing, so the run itself is text.
            continue;
        }

        let end = close + ticks;
        for slot in masked.iter_mut().take(end).skip(open) {
            if *slot != '\n' {
                *slot = ' ';
            }
        }
        i = end;
    }

    masked
}

/// The tags an existing frontmatter `tags` value carries, however it was
/// written (string or list).
fn tag_list(value: &serde_json::Value) -> Vec<String> {
    match value {
        serde_json::Value::String(text) => text
            .split([',', ' ', '\t', '\n', '\r'])
            .filter(|tag| !tag.is_empty())
            .map(str::to_string)
            .collect(),
        serde_json::Value::Array(items) => items
            .iter()
            .filter(|item| item.is_string() || item.is_number())
            .map(|item| match item {
                serde_json::Value::String(text) => text.trim().to_string(),
                serde_json::Value::Number(number) => number.to_string(),
                _ => String::new(),
            })
            .filter(|tag| !tag.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// Merge existing and found tags: order preserved, duplicates (by folded
/// key) dropped, one leading `#` stripped.
fn merge_tags(existing: &[String], found: &[String]) -> Vec<String> {
    let mut merged: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    for tag in existing.iter().chain(found.iter()) {
        let key = tag.strip_prefix('#').unwrap_or(tag);
        if key.is_empty() || !seen.insert(key.to_lowercase()) {
            continue;
        }
        merged.push(key.to_string());
    }

    merged
}

/// Find and strip the inline tags of one line. Matches are located in the
/// masked line (code masked to spaces) and applied to the real one, so
/// offsets line up.
fn strip_tags(line: &[char], masked: &[char]) -> (Vec<char>, Vec<String>) {
    let mut tags: Vec<String> = Vec::new();
    let mut stripped: Vec<char> = Vec::with_capacity(line.len());
    let mut at = 0usize;
    let mut i = 0usize;

    while i < masked.len() {
        // A tag starts at `#` preceded by nothing or whitespace.
        if masked[i] != '#' || !(i == 0 || masked[i - 1].is_whitespace()) {
            i += 1;
            continue;
        }

        // The maximal body run after the hash.
        let mut run_end = i + 1;
        while run_end < masked.len() && is_tag_body_char(masked[run_end]) {
            run_end += 1;
        }
        let run_len = run_end - (i + 1);
        let first_ok = run_len > 0 && is_tag_edge_char(masked[i + 1]);
        let matched = if run_len >= 2 && first_ok && is_tag_edge_char(masked[run_end - 1]) {
            Some((i + 1, run_end))
        } else if run_len == 1 && first_ok {
            Some((i + 1, i + 2))
        } else {
            None
        };

        let Some((tag_start, tag_end)) = matched else {
            i += 1;
            continue;
        };

        let candidate: String = masked[tag_start..tag_end].iter().collect();
        if !is_tag(&candidate) {
            i += 1;
            continue;
        }
        tags.push(candidate);

        // Remove one adjacent separator without consuming indentation.
        let mut start = i;
        let mut end = run_end;
        if start > at
            && is_space_char(line[start - 1])
            && line[at..start].iter().any(|c| !c.is_whitespace())
        {
            start -= 1;
        } else if end < line.len() && is_space_char(line[end]) {
            end += 1;
        }

        stripped.extend_from_slice(&line[at..start]);
        at = end;
        i = run_end;
    }

    if tags.is_empty() {
        return (line.to_vec(), tags);
    }

    stripped.extend_from_slice(&line[at..]);
    let trailing = stripped.iter().collect::<String>();
    let trimmed = trailing.trim_end();
    if trimmed.chars().all(|c| c.is_whitespace()) {
        (Vec::new(), tags)
    } else {
        (trimmed.chars().collect(), tags)
    }
}

/// Whether a note carries any absolute source link (`[[/...]]` or
/// `[...](/...)`), which moving under an output root would break.
pub fn has_absolute_link(content: &str) -> bool {
    let bytes = content.as_bytes();
    for index in 0..bytes.len() {
        if bytes[index] != b'[' || index + 1 >= bytes.len() {
            continue;
        }
        if bytes[index + 1] == b'[' {
            // `![[` or `[[`, optional whitespace, then `/`.
            let mut at = index + 2;
            while at < bytes.len() && (bytes[at] as char).is_whitespace() {
                at += 1;
            }
            if at < bytes.len() && bytes[at] == b'/' {
                return true;
            }
            continue;
        }
        // `[text](...` — find the close bracket, then an open paren.
        let mut at = index + 1;
        while at < bytes.len() && bytes[at] != b']' && bytes[at] != b'\n' {
            at += 1;
        }
        if at < bytes.len() && bytes[at] == b']' && at + 1 < bytes.len() && bytes[at + 1] == b'(' {
            let mut target = at + 2;
            while target < bytes.len() && (bytes[target] as char).is_whitespace() {
                target += 1;
            }
            if target < bytes.len() && bytes[target] == b'<' {
                target += 1;
                while target < bytes.len() && (bytes[target] as char).is_whitespace() {
                    target += 1;
                }
            }
            if target < bytes.len() && bytes[target] == b'/' {
                return true;
            }
        }
    }
    false
}
