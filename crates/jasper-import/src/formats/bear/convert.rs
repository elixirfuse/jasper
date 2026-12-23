//! Bear markdown conversion (port of the reference `bear/convert.ts` plus
//! the markdown-link plumbing its `application-data.ts` neighbor needs).
//!
//! Bear notes are already markdown; what is converted is what surrounds it:
//! a heading repeating the file name, Bear's tag forms (`#tag`,
//! `#nested/tag`, `#multi word#`), single-tilde underlines, image-size
//! comments, tables missing their blank line, and links into the note's
//! `assets/` folder. Inline and fenced code is masked first so none of the
//! rewrites can touch examples.

use crate::error::Result;
use crate::util;

// One composition pass for both sides of every comparison key.
pub(crate) use crate::util::compose_nfc;

// ---------------------------------------------------------------------------
// JS-flavored character classes
// ---------------------------------------------------------------------------

/// The JavaScript `\s` class (differs from Rust `char::is_whitespace` on
/// e.g. `\u{feff}`; exactness matters because tag boundaries and trims in
/// the reference are defined by it).
pub(crate) fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// Punctuation the vault rejects in tags (the reference's
/// `ILLEGAL_TAG_CHARS`).
fn is_illegal_tag_char(c: char) -> bool {
    matches!(
        c,
        '\u{2000}'..='\u{206f}'
            | '\u{2e00}'..='\u{2e7f}'
            | '\'' | '!' | '"' | '#' | '$' | '%' | '&' | '(' | ')' | '*'
            | '+' | ',' | '.' | ':' | ';' | '<' | '=' | '>' | '?' | '@'
            | '^' | '`' | '{' | '|' | '}' | '~' | '[' | ']' | '\\'
    )
}

/// `TAG_BODY`: separators are allowed only inside tags.
fn is_tag_body(c: char) -> bool {
    !is_illegal_tag_char(c) && !is_js_space(c) && c != '\0'
}

/// `TAG_EDGE`: a tag may not start or end on `/` or `-`.
fn is_tag_edge(c: char) -> bool {
    is_tag_body(c) && c != '/' && c != '-'
}

// ---------------------------------------------------------------------------
// URI helpers with `encodeURI`/`decodeURI` semantics
// ---------------------------------------------------------------------------

/// `encodeURI`: percent-encode every UTF-8 byte outside the unreserved +
/// reserved set.
pub(crate) fn encode_uri(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(
                b,
                b';' | b','
                    | b'/'
                    | b'?'
                    | b':'
                    | b'@'
                    | b'&'
                    | b'='
                    | b'+'
                    | b'$'
                    | b'-'
                    | b'_'
                    | b'.'
                    | b'!'
                    | b'~'
                    | b'*'
                    | b'\''
                    | b'('
                    | b')'
                    | b'#'
            )
        {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The Bear attachment-target encoder: `encodeURI` plus literal parens
/// (which the converter otherwise reads as destination delimiters).
#[cfg(any(feature = "sqlite", test))]
pub(crate) fn encode_bear_target(s: &str) -> String {
    encode_uri(s).replace('(', "%28").replace(')', "%29")
}

/// [`encode_uri`] for a vault path written as a link target: `#` and `?`
/// would otherwise start a fragment or query and cut the file name short.
fn encode_vault_target(s: &str) -> String {
    encode_uri(s).replace('#', "%23").replace('?', "%3F")
}

/// Decode every `%XX` escape, `None` when an escape or the resulting UTF-8
/// is malformed. `decodeURI` keeps reserved octets (`%23`, `%26`) escaped,
/// so attachments with such characters never matched their file.
fn percent_decode(s: &str) -> Option<String> {
    let mut out: Vec<u8> = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let high = (bytes.next()? as char).to_digit(16)?;
        let low = (bytes.next()? as char).to_digit(16)?;
        out.push((high * 16 + low) as u8);
    }
    String::from_utf8(out).ok()
}

/// `decodeURI`: decode non-reserved `%XX` escapes as UTF-8, keep reserved
/// octets escaped, `None` on any malformed escape or byte sequence (the
/// thrown-URIError path). Kept to document the reference; link targets go
/// through [`percent_decode`].
#[cfg(test)]
pub(crate) fn decode_uri(s: &str) -> Option<String> {
    enum Piece {
        Text(char),
        Bytes(Vec<u8>),
    }
    const RESERVED: &[u8] = b";/?:@&=+$,#";

    let mut pieces: Vec<Piece> = Vec::new();
    let mut pending: Vec<u8> = Vec::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            if !pending.is_empty() {
                pieces.push(Piece::Bytes(std::mem::take(&mut pending)));
            }
            pieces.push(Piece::Text(c));
            continue;
        }
        let high_char = chars.next()?;
        let high = high_char.to_digit(16)?;
        let low_char = chars.next()?;
        let low = low_char.to_digit(16)?;
        let byte = (high * 16 + low) as u8;
        if RESERVED.contains(&byte) {
            if !pending.is_empty() {
                pieces.push(Piece::Bytes(std::mem::take(&mut pending)));
            }
            pieces.push(Piece::Text('%'));
            pieces.push(Piece::Text(high_char));
            pieces.push(Piece::Text(low_char));
        } else {
            pending.push(byte);
        }
    }
    if !pending.is_empty() {
        pieces.push(Piece::Bytes(pending));
    }

    let mut out = String::with_capacity(s.len());
    for piece in pieces {
        match piece {
            Piece::Text(c) => out.push(c),
            Piece::Bytes(bytes) => out.push_str(std::str::from_utf8(&bytes).ok()?),
        }
    }
    Some(out)
}

/// The reference `decodedTarget`: strip `<...>` wrapping, percent-decode,
/// compose to NFC.
pub(crate) fn decoded_target(target: &str) -> String {
    let unwrapped = target
        .strip_prefix('<')
        .and_then(|t| t.strip_suffix('>'))
        .unwrap_or(target);
    let decoded = percent_decode(unwrapped).unwrap_or_else(|| unwrapped.to_string());
    compose_nfc(&decoded)
}

/// The reference `normalizePath`, mapped onto the vault's normalizer (a
/// hostile `..` segment falls back to a plain slash fix, never an error).
pub(crate) fn normalize_path(path: &str) -> String {
    crate::vault::normalize_vault_path(path).unwrap_or_else(|_| path.replace('\\', "/"))
}

// ---------------------------------------------------------------------------
// Code masking
// ---------------------------------------------------------------------------

/// A backtick fence's info string cannot contain a backtick, so ```` ```a``` ````
/// is a code span, not a fence.
fn fence_open(line: &[char]) -> Option<(char, usize)> {
    let mut p = 0usize;
    while p < line.len() && p < 3 && line[p] == ' ' {
        p += 1;
    }
    match line.get(p) {
        Some('`') => {
            let mut n = 0;
            while line.get(p + n) == Some(&'`') {
                n += 1;
            }
            if n < 3 || line[p + n..].contains(&'`') {
                return None;
            }
            Some(('`', n))
        }
        Some('~') => {
            let mut n = 0;
            while line.get(p + n) == Some(&'~') {
                n += 1;
            }
            if n < 3 {
                return None;
            }
            Some(('~', n))
        }
        _ => None,
    }
}

/// Only a delimiter on a line of its own closes a fence.
fn fence_close(line: &[char]) -> Option<(char, usize)> {
    let mut p = 0usize;
    while p < line.len() && p < 3 && line[p] == ' ' {
        p += 1;
    }
    let c = *line.get(p)?;
    if c != '`' && c != '~' {
        return None;
    }
    let mut n = 0;
    while line.get(p + n) == Some(&c) {
        n += 1;
    }
    if n < 3 {
        return None;
    }
    let mut q = p + n;
    while matches!(line.get(q), Some(' ') | Some('\t')) {
        q += 1;
    }
    if line.get(q) == Some(&'\r') {
        q += 1;
    }
    if q != line.len() {
        return None;
    }
    Some((c, n))
}

/// Earliest closing run of exactly `n` backticks at/after `from`, without a
/// blank line in between (a code span can run over fenced lines that were
/// masked first, but not over a paragraph break).
fn find_code_close(chars: &[char], from: usize, n: usize) -> Option<usize> {
    let mut k = from;
    while k < chars.len() {
        let c = chars[k];
        if c == '\n' {
            let mut m = k + 1;
            while matches!(chars.get(m), Some(' ') | Some('\t')) {
                m += 1;
            }
            if chars.get(m) == Some(&'\n') {
                return None;
            }
            k += 1;
            continue;
        }
        if c == '`' {
            let mut r = 0;
            while chars.get(k + r) == Some(&'`') {
                r += 1;
            }
            // Closing runs must be exactly as long as the opening run; a
            // sub-run inside a longer run can never satisfy the delimiters.
            if r == n && chars.get(k + r) != Some(&'`') {
                return Some(k + r);
            }
            k += r.max(1);
            continue;
        }
        k += 1;
    }
    None
}

fn replace_code_spans(text: &str, code: &mut Vec<String>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '`' && (i == 0 || chars[i - 1] != '`') {
            let mut j = i;
            while j < chars.len() && chars[j] == '`' {
                j += 1;
            }
            if let Some(close_end) = find_code_close(&chars, j, j - i) {
                code.push(chars[i..close_end].iter().collect());
                out.push_str(&format!("\u{0}{}\u{0}", code.len() - 1));
                i = close_end;
                continue;
            }
            // No closing run: no opening inside the run can match either.
            out.extend(&chars[i..j]);
            i = j;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Hide fenced blocks and inline code behind `\0<index>\0` placeholders so
/// later conversions cannot modify examples.
pub(crate) fn mask_code(content: &str) -> (String, Vec<String>) {
    // Placeholders are delimited by NUL, so a NUL already in the note let it
    // forge `\0<n>\0` references: injecting code chunks where none were, or
    // chaining chunks that unmask_code expanded exponentially. CommonMark
    // replaces NUL with U+FFFD anyway.
    let content = content.replace('\0', "\u{FFFD}");
    let content = content.as_str();
    let mut code: Vec<String> = Vec::new();
    let mut fenced: Option<(char, usize)> = None;
    let mut lines_out: Vec<String> = Vec::new();
    for line in content.split('\n') {
        let chars: Vec<char> = line.chars().collect();
        let is_code = match fenced {
            Some(_) => {
                if let Some((c, n)) = fence_close(&chars) {
                    if let Some((open_c, open_n)) = fenced {
                        if c == open_c && n >= open_n {
                            fenced = None;
                        }
                    }
                }
                true
            }
            None => match fence_open(&chars) {
                Some((c, n)) => {
                    fenced = Some((c, n));
                    true
                }
                None => false,
            },
        };
        if is_code {
            code.push(line.to_string());
            lines_out.push(format!("\u{0}{}\u{0}", code.len() - 1));
        } else {
            lines_out.push(line.to_string());
        }
    }
    let masked = replace_code_spans(&lines_out.join("\n"), &mut code);
    (masked, code)
}

/// Restore masked code, recursing into restored chunks (a code span can
/// hold fenced lines that were masked first).
pub(crate) fn unmask_code(content: &str, code: &[String]) -> String {
    fn unmask_depth(content: &str, code: &[String], depth: usize) -> String {
        if depth > 64 {
            return content.to_string();
        }
        let chars: Vec<char> = content.chars().collect();
        let mut out = String::with_capacity(content.len());
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '\0' {
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    j += 1;
                }
                if j < chars.len() && chars[j] == '\0' && j > i + 1 {
                    let index: usize = chars[i + 1..j]
                        .iter()
                        .collect::<String>()
                        .parse()
                        .unwrap_or(usize::MAX);
                    if let Some(chunk) = code.get(index) {
                        out.push_str(&unmask_depth(chunk, code, depth + 1));
                        i = j + 1;
                        continue;
                    }
                }
            }
            out.push(chars[i]);
            i += 1;
        }
        out
    }
    unmask_depth(content, code, 0)
}

/// Apply a markdown rewrite without changing fenced or inline code
/// examples.
#[cfg(any(feature = "sqlite", test))]
pub(crate) fn transform_outside_code(
    content: &str,
    transform: &mut dyn FnMut(&str) -> String,
) -> String {
    let (masked, code) = mask_code(content);
    let transformed = transform(&masked);
    unmask_code(&transformed, &code)
}

// ---------------------------------------------------------------------------
// Markdown links and asset links
// ---------------------------------------------------------------------------

/// One balanced paren level covers Bear attachment filenames while keeping
/// the rewrite scoped to actual markdown links and images.
fn match_markdown_link(
    chars: &[char],
    open_idx: usize,
) -> std::result::Result<(usize, (usize, usize)), usize> {
    let mut label = open_idx + 1;
    while label < chars.len() && chars[label] != ']' && chars[label] != '\n' {
        label += 1;
    }
    if chars.get(label) != Some(&']') || chars.get(label + 1) != Some(&'(') {
        return Err((label + 1).min(chars.len()));
    }
    let target_start = label + 2;
    let mut t = target_start;
    let mut boundaries: Vec<usize> = Vec::new();
    loop {
        boundaries.push(t);
        match chars.get(t).copied() {
            Some('\\') => {
                // `\.` escapes the next character (newlines end the escape).
                if chars.get(t + 1).is_some_and(|&c| c != '\n') {
                    t += 2;
                } else {
                    t += 1;
                }
            }
            Some('(') => {
                let mut k = t + 1;
                while k < chars.len() && !matches!(chars[k], '(' | ')' | '\n') {
                    k += 1;
                }
                if chars.get(k) == Some(&')') {
                    t = k + 1;
                } else {
                    break;
                }
            }
            Some(')') | Some('\n') | None => break,
            Some(_) => t += 1,
        }
    }
    // Greedy longest target that ends exactly on the closing paren.
    for &boundary in boundaries.iter().rev() {
        if chars.get(boundary) == Some(&')') {
            return Ok((boundary + 1, (target_start, boundary)));
        }
    }
    Err((label + 1).min(chars.len()))
}

/// `[[...]]` at `open_idx`: the end past the closing brackets. Stops at a
/// line end or the next `[`, so a run of unclosed openers stays linear.
fn match_wiki_link(chars: &[char], open_idx: usize) -> Option<usize> {
    if chars.get(open_idx) != Some(&'[') || chars.get(open_idx + 1) != Some(&'[') {
        return None;
    }
    let mut k = open_idx + 2;
    while k < chars.len() && !matches!(chars[k], '[' | ']' | '\n') {
        k += 1;
    }
    let closed = k > open_idx + 2 && chars.get(k) == Some(&']') && chars.get(k + 1) == Some(&']');
    closed.then_some(k + 2)
}

/// One link in (code-masked) text, as char ranges.
struct LinkSpan {
    /// The whole construct, brackets included.
    whole: (usize, usize),
    /// The part that names a file or URL, not shown as prose.
    target: (usize, usize),
}

/// Every `[label](target)` and `[[wiki link]]`, in order.
fn link_spans(chars: &[char]) -> Vec<LinkSpan> {
    let mut spans = Vec::new();
    // Every `[` before this shares a label end that is no link's.
    let mut dead_until = 0;
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '[' {
            i += 1;
            continue;
        }
        if let Some(end) = match_wiki_link(chars, i) {
            spans.push(LinkSpan {
                whole: (i, end),
                target: (i + 2, end - 2),
            });
            i = end;
            continue;
        }
        if i >= dead_until {
            match match_markdown_link(chars, i) {
                Ok((end, target)) => {
                    spans.push(LinkSpan {
                        whole: (i, end),
                        target,
                    });
                    i = end;
                    continue;
                }
                Err(next) => dead_until = next,
            }
        }
        // Step one char: the failed label can hold a `[[wiki link]]`.
        i += 1;
    }
    spans
}

/// Rewrite the inside of every `[[wiki link]]` outside code. The callback
/// gets the inner text and whether the link sits on a table row (where a
/// bare `|` would split the cell); `None` keeps the link as written.
#[cfg(all(feature = "sqlite", feature = "zip"))]
pub(crate) fn transform_wiki_links(
    content: &str,
    transform: &mut dyn FnMut(&str, bool) -> Option<String>,
) -> String {
    transform_outside_code(content, &mut |masked| {
        let mut lines = Vec::new();
        for line in masked.split('\n') {
            let in_table = line.trim_start().starts_with('|');
            let chars: Vec<char> = line.chars().collect();
            let mut out = String::with_capacity(line.len());
            let mut i = 0;
            while i < chars.len() {
                if let Some(end) = match_wiki_link(&chars, i) {
                    let inner: String = chars[i + 2..end - 2].iter().collect();
                    let inner = transform(&inner, in_table).unwrap_or(inner);
                    out.push_str(&format!("[[{inner}]]"));
                    i = end;
                    continue;
                }
                out.push(chars[i]);
                i += 1;
            }
            lines.push(out);
        }
        lines.join("\n")
    })
}

/// Rewrite markdown link targets outside code (the reference
/// `transformMarkdownLinks`).
#[cfg(any(feature = "sqlite", test))]
pub(crate) fn transform_markdown_links(
    content: &str,
    transform_target: &mut dyn FnMut(&str) -> String,
) -> String {
    transform_outside_code(content, &mut |masked| {
        let chars: Vec<char> = masked.chars().collect();
        let mut out = String::with_capacity(masked.len());
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '[' {
                match match_markdown_link(&chars, i) {
                    Ok((end, (t0, t1))) => {
                        let target: String = chars[t0..t1].iter().collect();
                        out.extend(&chars[i..t0]);
                        out.push_str(&transform_target(&target));
                        out.push(')');
                        i = end;
                        continue;
                    }
                    Err(next_i) => {
                        out.extend(&chars[i..next_i]);
                        i = next_i;
                        continue;
                    }
                }
            }
            out.push(chars[i]);
            i += 1;
        }
        out
    })
}

/// Every decoded markdown link target in `content` (used to adopt unowned
/// Application Data attachments the note text still references).
#[cfg(any(feature = "sqlite", test))]
pub(crate) fn markdown_link_targets(content: &str) -> Vec<String> {
    let mut targets = Vec::new();
    transform_markdown_links(content, &mut |target| {
        let decoded = decoded_target(target);
        if !targets.contains(&decoded) {
            targets.push(decoded);
        }
        target.to_string()
    });
    targets
}

/// `![](assets/...)` link spans as `(target_start, target_end)` in `chars`.
fn find_asset_link_spans(chars: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            let mut label = i + 1;
            while label < chars.len() && chars[label] != ']' {
                label += 1;
            }
            if chars.get(label) == Some(&']') && chars.get(label + 1) == Some(&'(') {
                let target_start = label + 2;
                if chars[target_start..].starts_with(&['a', 's', 's', 'e', 't', 's', '/']) {
                    let mut t = target_start + "assets/".len();
                    while t < chars.len() && chars[t] != ')' {
                        t += 1;
                    }
                    if t > target_start + "assets/".len() && chars.get(t) == Some(&')') {
                        out.push((target_start, t));
                        i = t + 1;
                        continue;
                    }
                }
            }
            i = (label + 1).min(chars.len());
            continue;
        }
        i += 1;
    }
    out
}

/// Rewrite `![](assets/...)` link targets in a single pass.
fn rewrite_asset_links(
    content: &str,
    mut rewrite: impl FnMut(&str) -> Result<String>,
) -> Result<String> {
    if !content.contains("assets/") {
        return Ok(content.to_string());
    }
    let chars: Vec<char> = content.chars().collect();
    let spans = find_asset_link_spans(&chars);
    if spans.is_empty() {
        return Ok(content.to_string());
    }
    let mut out = String::with_capacity(content.len());
    let mut cursor = 0;
    for (t0, t1) in spans {
        out.extend(&chars[cursor..t0]);
        let link_path: String = chars[t0..t1].iter().collect();
        out.push_str(&rewrite(&link_path)?);
        cursor = t1;
    }
    out.extend(&chars[cursor..]);
    Ok(out)
}

// ---------------------------------------------------------------------------
// Note-header removal, tables, image sizes, underlines
// ---------------------------------------------------------------------------

/// Drop a leading `# heading` that only repeats the file name (or is empty).
pub(crate) fn remove_markdown_header(md_filename: &str, md_content: &str) -> String {
    if !md_content.starts_with("# ") {
        return md_content.to_string();
    }
    let newline = md_content.find('\n');
    let heading = match newline {
        Some(idx) if idx > 0 => md_content[2..idx].to_string(),
        _ => md_content[2..].to_string(),
    };
    let heading = heading.trim();
    // File names are composed, note text may not be.
    if compose_nfc(heading) != compose_nfc(md_filename.trim()) && !heading.is_empty() {
        return md_content.to_string();
    }
    match newline {
        Some(idx) if idx > 0 => md_content[idx + 1..].to_string(),
        _ => String::new(),
    }
}

fn is_table_delimiter(line: &str) -> bool {
    line.chars()
        .all(|c| is_js_space(c) || c == '|' || c == ':' || c == '-')
        && line.contains('-')
        && line.contains('|')
}

/// Bear omits the blank line the vault needs before a table.
pub(crate) fn separate_tables(content: &str) -> String {
    let lines: Vec<&str> = content.split('\n').collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    for i in 0..lines.len() {
        let line = lines[i];
        if i > 0
            && line.contains('|')
            && is_table_delimiter(lines.get(i + 1).copied().unwrap_or(""))
            && !lines[i - 1].trim().is_empty()
        {
            out.push("");
        }
        out.push(line);
    }
    out.join("\n")
}

fn number_from_json(value: Option<&serde_json::Value>) -> Option<f64> {
    match value {
        Some(serde_json::Value::Number(n)) => n.as_f64(),
        Some(serde_json::Value::String(s)) => s.parse::<f64>().ok(),
        _ => None,
    }
}

/// `![](target)<!-- {"width":388} -->` becomes `![WxH](target)`.
pub(crate) fn apply_image_sizes(content: &str) -> String {
    let chars: Vec<char> = content.chars().collect();
    let mut out = String::with_capacity(content.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '!' && chars.get(i + 1) == Some(&'[') {
            if let Some((end, replacement)) = match_image_size(&chars, i) {
                out.push_str(&replacement);
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn match_image_size(chars: &[char], start: usize) -> Option<(usize, String)> {
    let mut p = start + 2;
    while p < chars.len() && chars[p] != ']' {
        p += 1;
    }
    let alt: String = chars[start + 2..p.min(chars.len())].iter().collect();
    if chars.get(p) != Some(&']') || chars.get(p + 1) != Some(&'(') {
        return None;
    }
    let target_start = p + 2;
    let mut t = target_start;
    while t < chars.len() && !matches!(chars[t], '(' | ')') && !is_js_space(chars[t]) {
        t += 1;
    }
    let target: String = chars[target_start..t].iter().collect();
    if chars.get(t) != Some(&')') || !chars[t + 1..].starts_with(&['<', '!', '-', '-']) {
        return None;
    }
    let mut q = t + 5;
    while matches!(chars.get(q), Some(&c) if is_js_space(c)) {
        q += 1;
    }
    if chars.get(q) != Some(&'{') {
        return None;
    }
    let mut e = q + 1;
    while e < chars.len() && chars[e] != '}' {
        e += 1;
    }
    if chars.get(e) != Some(&'}') {
        return None;
    }
    let mut r = e + 1;
    while matches!(chars.get(r), Some(&c) if is_js_space(c)) {
        r += 1;
    }
    if !chars[r..].starts_with(&['-', '-', '>']) {
        return None;
    }
    // The JSON comment includes its braces.
    let json_text: String = chars[q..e + 1].iter().collect();
    let parsed: serde_json::Value = match serde_json::from_str(&json_text) {
        Ok(v) => v,
        Err(_) => {
            let original: String = chars[start..r + 3].iter().collect();
            return Some((r + 3, original));
        }
    };
    let width = number_from_json(parsed.get("width"));
    let height = number_from_json(parsed.get("height"));
    let Some(width) = width.filter(|w| w.is_finite() && *w > 0.0) else {
        let original: String = chars[start..r + 3].iter().collect();
        return Some((r + 3, original));
    };
    let size = match height {
        Some(h) if h.is_finite() && h > 0.0 => format!("{width}x{h}"),
        _ => format!("{width}"),
    };
    let label = if alt.is_empty() {
        size
    } else {
        format!("{alt}|{size}")
    };
    Some((r + 3, format!("![{label}]({target})")))
}

/// Marks the chars of bare URLs and link targets, where a tilde is part of
/// the address (`https://x.edu/~bob/`).
fn address_mask(chars: &[char]) -> Vec<bool> {
    let mut mask = vec![false; chars.len()];
    for span in link_spans(chars) {
        mask[span.target.0..span.target.1].fill(true);
    }
    let mut i = 1;
    while i < chars.len() {
        if !(chars[i - 1].is_ascii_alphabetic() && chars[i..].starts_with(&[':', '/', '/'])) {
            i += 1;
            continue;
        }
        let mut end = i + 3;
        while end < chars.len()
            && !is_js_space(chars[end])
            && !matches!(chars[end], '<' | '>' | '"' | '[' | ']' | '\0')
        {
            end += 1;
        }
        let next = end;
        // `~see https://x.edu/a~`: the last tilde closes the underline.
        while end > i
            && matches!(
                chars[end - 1],
                '~' | '.' | ',' | ';' | ':' | '!' | '?' | ')'
            )
        {
            end -= 1;
        }
        mask[i..end].fill(true);
        i = next;
    }
    mask
}

/// Bear uses single tildes for underlines; the vault needs HTML.
pub(crate) fn write_underlines(content: &str) -> String {
    if !content.contains('~') {
        return content.to_string();
    }
    let bad_edge = |c: char| c == '~' || c == '\\' || is_js_space(c);
    // ASCII only: scripts written without spaces underline mid-sentence.
    // Not `_`: `_~both~_` is italic and underlined.
    let is_word = |c: char| c.is_ascii_alphanumeric();
    let chars: Vec<char> = content.chars().collect();
    let in_address = address_mask(&chars);
    let mut out = String::with_capacity(content.len());
    let mut i = 0;
    while i < chars.len() {
        let opens = |prev: char| !matches!(prev, '~' | '\\' | '/') && !is_word(prev);
        if chars[i] == '~' && !in_address[i] && (i == 0 || opens(chars[i - 1])) {
            let mut k = i + 2;
            let mut close = None;
            while k < chars.len() {
                let c = chars[k];
                if c == '~' && !in_address[k] {
                    close = Some(k);
                    break;
                }
                if c == '\n' {
                    break;
                }
                k += 1;
            }
            if let Some(k) = close {
                let inner = &chars[i + 1..k];
                let first = inner[0];
                let last = inner[inner.len() - 1];
                let closes = !chars.get(k + 1).is_some_and(|&c| c == '~' || is_word(c));
                if !bad_edge(first) && !bad_edge(last) && closes {
                    out.push_str("<u>");
                    out.extend(inner.iter());
                    out.push_str("</u>");
                    i = k + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------
// Tags
// ---------------------------------------------------------------------------

/// The `TAG` regex prefix: `#` is a tag marker when preceded by line start
/// or whitespace; one whitespace-not-newline character before it is
/// consumed as part of the match (`Some`) when that keeps the lookbehind
/// satisfied.
fn tag_marker_at(chars: &[char], hash_idx: usize) -> Option<Option<char>> {
    if hash_idx == 0 {
        return Some(None);
    }
    let prev = chars[hash_idx - 1];
    if prev != '\n' && is_js_space(prev) {
        return Some(Some(prev));
    }
    if is_js_space(prev) {
        Some(None)
    } else {
        None
    }
}

fn is_hex_colour(body: &str) -> bool {
    let hex = body.chars().all(|c| c.is_ascii_hexdigit());
    let sized = matches!(body.chars().count(), 3 | 4 | 6 | 8);
    // Require a digit so a word such as #facade remains a tag.
    sized && hex && body.chars().any(|c| c.is_ascii_digit())
}

/// `TAG_TAIL`: the trailing punctuation a tag ends before.
fn split_tag(run: &[char]) -> (String, String) {
    let mut tail_start = run.len();
    while tail_start > 0 {
        let c = run[tail_start - 1];
        if !is_tag_edge(c) && !is_js_space(c) {
            tail_start -= 1;
        } else {
            break;
        }
    }
    let tail: String = run[tail_start..].iter().collect();
    let body: String = run[..tail_start].iter().collect();
    if body.is_empty() || body.chars().all(|c| c.is_ascii_digit()) || is_hex_colour(&body) {
        return (String::new(), run.iter().collect());
    }
    let tag = util::sanitize_tag(&body, "_");
    let mut collapsed = String::with_capacity(tag.len());
    let mut last_underscore = false;
    for c in tag.chars() {
        if c == '_' {
            if !last_underscore {
                collapsed.push('_');
            }
            last_underscore = true;
        } else {
            collapsed.push(c);
            last_underscore = false;
        }
    }
    (collapsed, tail)
}

/// Walk every `TAG` match; `f` returns the replacement, or `None` to keep
/// the match verbatim.
/// The per-match rewrite handed to [`map_tags`]: `(before, run)` ->
/// replacement, or `None` to keep the match verbatim.
type TagRewrite = dyn FnMut(Option<char>, &[char]) -> Option<String>;

/// Marks the chars of links: a `#` in a label or target is link text, and
/// rewriting it changed or dropped the link.
fn link_mask(chars: &[char]) -> Vec<bool> {
    let mut mask = vec![false; chars.len()];
    for span in link_spans(chars) {
        mask[span.whole.0..span.whole.1].fill(true);
    }
    mask
}

fn map_tags(content: &str, f: &mut TagRewrite) -> String {
    if !content.contains('#') {
        return content.to_string();
    }
    let chars: Vec<char> = content.chars().collect();
    let in_link = link_mask(&chars);
    let mut out = String::with_capacity(content.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '#' && !in_link[i] {
            if let Some(before) = tag_marker_at(&chars, i) {
                let start = i + 1;
                let mut end = start;
                // Brackets and quotes belong to the markup around the tag.
                while end < chars.len()
                    && !matches!(
                        chars[end],
                        '#' | '\0' | '[' | ']' | '(' | ')' | '<' | '>' | '"'
                    )
                    && !is_js_space(chars[end])
                {
                    end += 1;
                }
                if end > start {
                    if let Some(replacement) = f(before, &chars[start..end]) {
                        // The match includes the pre-hash whitespace; the
                        // replacement re-emits it (or not), so drop the
                        // copy already written.
                        if before.is_some() {
                            out.pop();
                        }
                        out.push_str(&replacement);
                        i = end;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// `MULTI_WORD_TAG`: `#two words#` — a closing hash turns interior spaces
/// into underscores.
fn replace_multi_word_tags(content: &str) -> String {
    let chars: Vec<char> = content.chars().collect();
    let in_link = link_mask(&chars);
    let mut out = String::with_capacity(content.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '#' && !in_link[i] && tag_marker_at(&chars, i).is_some() {
            if let Some(((r0, r1), end)) = match_multi_word_tag(&chars, i) {
                let mut tag = String::with_capacity(r1 - r0);
                let mut last_was_space = false;
                for &c in &chars[r0..r1] {
                    if is_js_space(c) {
                        if !last_was_space {
                            tag.push('_');
                        }
                        last_was_space = true;
                    } else {
                        tag.push(c);
                        last_was_space = false;
                    }
                }
                out.push('#');
                out.push_str(&tag);
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn match_multi_word_tag(chars: &[char], hash_idx: usize) -> Option<((usize, usize), usize)> {
    let a = hash_idx + 1;
    let mut b = a;
    // A tag ends with its line; a later `C#` must not close it.
    while b < chars.len()
        && !matches!(chars[b], '\n' | '\r')
        && (is_tag_body(chars[b]) || is_js_space(chars[b]))
    {
        b += 1;
    }
    // Long branch: edge (body | space)* edge, greedy from the longest.
    let mut p = b as isize - 1;
    while p > a as isize {
        let pi = p as usize;
        if is_tag_edge(chars[pi])
            && chars.get(pi + 1) == Some(&'#')
            && !chars.get(pi + 2).copied().map(is_tag_body).unwrap_or(false)
        {
            return Some(((a, pi + 1), pi + 2));
        }
        p -= 1;
    }
    // Single-character branch.
    if a < chars.len()
        && is_tag_edge(chars[a])
        && chars.get(a + 1) == Some(&'#')
        && !chars.get(a + 2).copied().map(is_tag_body).unwrap_or(false)
    {
        return Some(((a, a + 1), a + 2));
    }
    None
}

/// Rewrite tags into vault-legal text (multi-word spaces become
/// underscores, illegal punctuation is replaced).
pub(crate) fn normalize_tags(content: &str) -> String {
    let after_multi = replace_multi_word_tags(content);
    map_tags(&after_multi, &mut |before, run| {
        let (tag, tail) = split_tag(run);
        if tag.is_empty() {
            return None;
        }
        let mut out = String::new();
        if let Some(b) = before {
            out.push(b);
        }
        out.push('#');
        out.push_str(&tag);
        out.push_str(&tail);
        Some(out)
    })
}

/// Tags in the content, deduplicated in first-appearance order.
pub(crate) fn extract_tags_from_content(content: &str, flatten_tags: bool) -> Vec<String> {
    let chars: Vec<char> = content.chars().collect();
    let in_link = link_mask(&chars);
    let mut tags: Vec<String> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '#' || in_link[i] {
            i += 1;
            continue;
        }
        let Some(before) = tag_marker_at(&chars, i) else {
            i += 1;
            continue;
        };
        let _ = before;
        let start = i + 1;
        let mut end = start;
        while end < chars.len() && is_tag_body(chars[end]) {
            end += 1;
        }
        if end == start {
            i += 1;
            continue;
        }
        // Long branch: the whole body run, first and last on an edge.
        let matched: Option<String> =
            if end >= start + 2 && is_tag_edge(chars[start]) && is_tag_edge(chars[end - 1]) {
                Some(chars[start..end].iter().collect())
            } else {
                // Short branch: a maximal edge run followed by a non-body char.
                let mut e = start;
                while e < end && is_tag_edge(chars[e]) {
                    e += 1;
                }
                if e > start && !chars.get(e).copied().map(is_tag_body).unwrap_or(false) {
                    Some(chars[start..e].iter().collect())
                } else {
                    None
                }
            };
        if let Some(raw) = matched {
            if !raw.is_empty() && !is_hex_colour(&raw) {
                if flatten_tags && raw.contains('/') {
                    for part in raw.split('/') {
                        if !tags.iter().any(|t| t == part) {
                            tags.push(part.to_string());
                        }
                    }
                } else if !tags.iter().any(|t| t == &raw) {
                    tags.push(raw);
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    tags
}

/// Move tags out of the body (the `property` placement): lines that held
/// only tags vanish, and trailing blank lines fold away.
pub(crate) fn remove_tags(content: &str) -> String {
    let mut kept: Vec<String> = Vec::new();
    for line in content.split('\n') {
        let stripped = map_tags(line, &mut |_before, run| {
            let (tag, tail) = split_tag(run);
            if tag.is_empty() {
                None
            } else {
                Some(tail)
            }
        });
        if stripped == line {
            kept.push(line.to_string());
        } else if !stripped.trim().is_empty() {
            kept.push(stripped.trim_end_matches([' ', '\t']).to_string());
        }
    }
    let joined = kept.join("\n");
    joined.trim_end_matches(is_js_space).to_string()
}

// ---------------------------------------------------------------------------
// Note conversion
// ---------------------------------------------------------------------------

/// Where Bear's inline tags go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BearTagPlacement {
    /// Keep `#tag` inline in the body.
    Inline,
    /// Strip them from the body into a `tags` frontmatter property.
    Property,
}

/// The result of converting one Bear note.
pub struct ConvertedBearNote {
    pub content: String,
    pub tags: Vec<String>,
}

/// Inputs for [`convert_bear_note`].
pub struct BearConversionOptions<'a> {
    /// The note's file-name stem, used to drop a redundant first heading.
    pub basename: &'a str,
    /// The note's source folder; asset links resolve against it.
    pub parent: &'a str,
    /// Split `parent/child` tags into their parts.
    pub flatten_tags: bool,
    /// Keep tags inline or move them to frontmatter.
    pub tag_placement: BearTagPlacement,
    /// Map an `assets/` link (already joined under `parent` and decoded) to
    /// its vault path. The returned path is percent-encoded here.
    pub resolve_asset: &'a mut dyn FnMut(&str) -> Result<String>,
}

/// Convert one Bear note body into vault markdown (port of
/// `convertBearNote`).
pub fn convert_bear_note(
    md_content: &str,
    options: BearConversionOptions,
) -> Result<ConvertedBearNote> {
    let BearConversionOptions {
        basename,
        parent,
        flatten_tags,
        tag_placement,
        resolve_asset,
    } = options;

    let (mut content, code) = mask_code(&remove_markdown_header(basename, md_content));
    content = separate_tables(&content);
    content = apply_image_sizes(&content);
    content = write_underlines(&content);

    content = rewrite_asset_links(&content, |link_path| {
        let decoded = decoded_target(link_path);
        let asset_path = normalize_path(&format!("{parent}/{decoded}"));
        Ok(encode_vault_target(&resolve_asset(&asset_path)?))
    })?;

    content = normalize_tags(&content);

    let tags = extract_tags_from_content(&content, flatten_tags);
    if tag_placement == BearTagPlacement::Property {
        content = remove_tags(&content);
    }

    Ok(ConvertedBearNote {
        content: unmask_code(&content, &code),
        tags,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert_note(
        source: &str,
        basename: &str,
        parent: &str,
        placement: BearTagPlacement,
        flatten: bool,
        resolve: &mut dyn FnMut(&str) -> String,
    ) -> ConvertedBearNote {
        convert_bear_note(
            source,
            BearConversionOptions {
                basename,
                parent,
                flatten_tags: flatten,
                tag_placement: placement,
                resolve_asset: &mut |asset| Ok(resolve(asset)),
            },
        )
        .unwrap()
    }

    fn convert(source: &str) -> ConvertedBearNote {
        convert_note(
            source,
            "note",
            "note.textbundle",
            BearTagPlacement::Inline,
            false,
            &mut |_| unreachable!("no assets here"),
        )
    }

    fn convert_flattened(source: &str) -> ConvertedBearNote {
        convert_note(
            source,
            "note",
            "note.textbundle",
            BearTagPlacement::Inline,
            true,
            &mut |_| unreachable!("no assets here"),
        )
    }

    fn convert_moved(source: &str) -> ConvertedBearNote {
        convert_note(
            source,
            "note",
            "note.textbundle",
            BearTagPlacement::Property,
            false,
            &mut |_| "Bear/x.png".to_string(),
        )
    }

    #[test]
    fn resolves_assets_under_the_note_parent() {
        let mut resolved = String::new();
        {
            let mut resolve = |asset: &str| {
                resolved = asset.to_string();
                "image.png".to_string()
            };
            let converted = convert_note(
                "![](assets/image.png)",
                "note",
                "note.textbundle",
                BearTagPlacement::Inline,
                false,
                &mut resolve,
            );
            assert_eq!(converted.content, "![](image.png)");
        }
        assert_eq!(resolved, "note.textbundle/assets/image.png");
    }

    #[test]
    fn splits_a_nested_tag_when_asked_to() {
        let nested = convert("#parent/child");
        assert_eq!(nested.tags, vec!["parent/child"]);
        assert_eq!(
            convert_flattened("#parent/child").tags,
            vec!["parent", "child"]
        );
    }

    #[test]
    fn drops_a_heading_that_only_repeats_the_file_name() {
        let options = |src: &str, basename: &str| {
            convert_note(
                src,
                basename,
                "Title.textbundle",
                BearTagPlacement::Inline,
                false,
                &mut |_| unreachable!("no assets here"),
            )
            .content
        };
        assert_eq!(options("# Title\nbody", "Title"), "body");
        assert_eq!(
            options("# Something else\nbody", "Title"),
            "# Something else\nbody"
        );
    }

    #[test]
    fn a_tag_ends_before_the_punctuation_that_follows_it() {
        let converted = convert("A tag like #bear, or #bear/welcome. And #bad!tag inside.");
        assert_eq!(
            converted.content,
            "A tag like #bear, or #bear/welcome. And #bad_tag inside."
        );
        assert_eq!(converted.tags, vec!["bear", "bear/welcome", "bad_tag"]);
    }

    #[test]
    fn a_hash_inside_a_link_leaves_the_link_alone() {
        let source = "See [Issue #123](https://github.com/a/b/issues/123) and \
                      [ticket #abc](https://example.com/x), [[Plan #Goals]] end";
        assert_eq!(convert(source).content, source);
        let moved = convert_moved(source);
        assert_eq!(moved.content, source);
        assert!(moved.tags.is_empty(), "{:?}", moved.tags);

        // Markup right after a real tag is not part of it.
        let source = "#work[1](https://example.com/x) #home(see https://example.com)";
        assert_eq!(convert(source).content, source);
    }

    #[test]
    fn a_multi_word_tag_does_not_run_past_its_line() {
        for source in [
            "#work\n\nI write C# daily",
            "#work\nI write C# daily",
            "#work\r\nI write C# daily",
        ] {
            let converted = convert(source);
            assert_eq!(converted.content, source);
            assert_eq!(converted.tags, vec!["work"]);
        }
    }

    #[test]
    fn a_hash_bear_escaped_is_text_not_a_tag() {
        let source = "the tags **\\#errands**, and **\\#welcome notes\\#** are examples";
        let converted = convert(source);
        assert_eq!(converted.content, source);
        assert!(converted.tags.is_empty());
    }

    #[test]
    fn keeps_tags_inline_or_moves_them_to_the_property() {
        let source = "Inline tags: #tag\n\nBody #two words# here.\n\n#bear/welcome";
        let inline = convert(source);
        assert_eq!(
            inline.content,
            "Inline tags: #tag\n\nBody #two_words here.\n\n#bear/welcome"
        );
        assert_eq!(inline.tags, vec!["tag", "two_words", "bear/welcome"]);

        let moved = convert_moved(source);
        assert_eq!(moved.content, "Inline tags:\n\nBody here.");
        assert_eq!(moved.tags, vec!["tag", "two_words", "bear/welcome"]);
    }

    #[test]
    fn a_hash_in_code_is_code_not_a_tag() {
        let source = [
            "A colour `#00ff00` and a `#bad!tag` in a span.",
            "",
            "```css",
            "a { color: #00ff00 }",
            "#bad!tag",
            "```",
            "",
            "#real",
        ]
        .join("\n");
        let converted = convert(&source);
        assert_eq!(converted.content, source);
        assert_eq!(converted.tags, vec!["real"]);

        let moved = convert_moved(&source);
        assert_eq!(moved.content, source.replace("\n\n#real", ""));
        assert_eq!(moved.tags, vec!["real"]);
    }

    #[test]
    fn a_code_span_that_runs_over_a_line_ending_is_still_code() {
        let source = "`code\n#fake` and #real";
        let converted = convert(source);
        assert_eq!(converted.content, source);
        assert_eq!(converted.tags, vec!["real"]);

        let moved = convert_moved(source);
        assert_eq!(moved.content, "`code\n#fake` and");
        assert_eq!(moved.tags, vec!["real"]);
    }

    #[test]
    fn a_code_span_closes_on_a_run_as_long_as_the_one_that_opened_it() {
        let source = "``foo `#fake`` and #real``";
        let converted = convert(source);
        assert_eq!(converted.content, source);
        assert_eq!(converted.tags, vec!["real"]);
    }

    #[test]
    fn only_a_delimiter_on_a_line_of_its_own_closes_a_fence() {
        let source = "```md\n```js\n#fake\n```\n\n#real";
        let converted = convert(source);
        assert_eq!(converted.content, source);
        assert_eq!(converted.tags, vec!["real"]);

        let moved = convert_moved(source);
        assert_eq!(moved.content, "```md\n```js\n#fake\n```");
        assert_eq!(moved.tags, vec!["real"]);
    }

    #[test]
    fn a_backtick_run_with_a_backtick_after_it_is_a_code_span_not_a_fence() {
        let source = "```a``` #real\n#later";
        let converted = convert(source);
        assert_eq!(converted.content, source);
        assert_eq!(converted.tags, vec!["real", "later"]);
    }

    #[test]
    fn a_code_span_that_runs_over_a_fenced_block_comes_back_whole() {
        for source in [
            "`a\n~~~\n#fake\n~~~\nend` #real",
            "```a `\n~~~\n#fake\n~~~\nend``` #real",
        ] {
            let converted = convert(source);
            assert_eq!(converted.content, source);
            assert_eq!(converted.tags, vec!["real"]);
        }
    }

    #[test]
    fn four_spaces_in_is_code_of_another_kind_not_a_fence() {
        let source = "    ```\n#real";
        let moved = convert_moved(source);
        assert_eq!(moved.content, "    ```");
        assert_eq!(moved.tags, vec!["real"]);
    }

    #[test]
    fn a_table_example_inside_a_code_span_is_left_as_it_was_written() {
        let source = "Write `Intro\n| a | b |\n|---|---|\n#fake` and then #real";
        let converted = convert(source);
        assert_eq!(converted.content, source);
        assert_eq!(converted.tags, vec!["real"]);
    }

    #[test]
    fn a_tag_is_found_after_any_space_not_only_an_ascii_one() {
        let source = "Tagged\u{a0}#tag here";
        let inline = convert(source);
        assert_eq!(inline.tags, vec!["tag"]);

        let moved = convert_moved(source);
        assert_eq!(moved.content, "Tagged here");
        assert_eq!(moved.tags, vec!["tag"]);
    }

    #[test]
    fn a_hex_colour_is_not_a_tag() {
        let converted = convert("Use #00ff00 and #c0ffee, not #facade");
        assert_eq!(converted.content, "Use #00ff00 and #c0ffee, not #facade");
        assert_eq!(converted.tags, vec!["facade"]);
    }

    #[test]
    fn writes_bears_underline_as_html() {
        let converted = convert("~underline~, ~~strikethrough~~, **B*I*~U~ button**");
        assert_eq!(
            converted.content,
            "<u>underline</u>, ~~strikethrough~~, **B*I*<u>U</u> button**"
        );

        let paths = convert("Look in ~/notes and ~/drafts, or `~x~`");
        assert_eq!(paths.content, "Look in ~/notes and ~/drafts, or `~x~`");

        for source in [
            "https://x.edu/~bob/ and https://y.edu/~al",
            "https://x.edu/~user/x~y and https://x.edu/a~",
            "[a](https://x.edu/~bob/~c~) and x.edu/~bob/ or x.edu/~al",
            "[[a ~b~ c]]",
            "~5-~6",
            "a~b and c~d",
        ] {
            assert_eq!(convert(source).content, source);
        }
        assert_eq!(
            convert("~see https://x.edu/~bob/a~, \u{4e0b}~\u{5212}~\u{7ebf}").content,
            "<u>see https://x.edu/~bob/a</u>, \u{4e0b}<u>\u{5212}</u>\u{7ebf}"
        );

        assert_eq!(convert("_~both~_").content, "_<u>both</u>_");

        let escaped = convert("A \\~literal\\~ tilde");
        assert_eq!(escaped.content, "A \\~literal\\~ tilde");
    }

    #[test]
    fn separates_a_table_from_the_paragraph_above_it() {
        let table = "| a | b |\n|---|---|\n| 1 | 2 |";
        let convert_as = |src: &str| {
            convert_note(
                src,
                "Tables",
                "Tables.textbundle",
                BearTagPlacement::Inline,
                false,
                &mut |_| unreachable!("no assets here"),
            )
            .content
        };
        assert_eq!(
            convert_as(&format!("Intro\n{table}")),
            format!("Intro\n\n{table}")
        );
        assert_eq!(
            convert_as(&format!("Intro\n\n{table}")),
            format!("Intro\n\n{table}")
        );
        assert_eq!(
            convert_as(&format!("```\nIntro\n{table}\n```")),
            format!("```\nIntro\n{table}\n```")
        );
    }

    #[test]
    fn writes_bears_width_comment_as_a_size() {
        let convert_with_resolver = |src: &str| {
            convert_note(
                src,
                "note",
                "note.textbundle",
                BearTagPlacement::Inline,
                false,
                &mut |_| "Bear/cat.png".to_string(),
            )
            .content
        };
        assert_eq!(
            convert_with_resolver("![](assets/cat.png)<!-- {\"width\":388} -->"),
            "![388](Bear/cat.png)"
        );
        assert_eq!(
            convert_with_resolver("![A cat](assets/cat.png)<!-- {\"width\":388} -->"),
            "![A cat|388](Bear/cat.png)"
        );
        assert_eq!(
            convert_with_resolver("![](assets/cat.png)"),
            "![](Bear/cat.png)"
        );
        let documented = "```\n![](https://example.com/cat.png)<!-- {\"width\":388} -->\n```";
        assert_eq!(convert_with_resolver(documented), documented);
    }

    #[test]
    fn uri_helpers_match_reference_semantics() {
        assert_eq!(encode_uri("photo 1.png"), "photo%201.png");
        assert_eq!(
            encode_bear_target("diagram (final).png"),
            "diagram%20%28final%29.png"
        );
        assert_eq!(
            encode_bear_target("assets/FILE-1/photo 1.png"),
            "assets/FILE-1/photo%201.png"
        );
        assert_eq!(decode_uri("photo%201.png").as_deref(), Some("photo 1.png"));
        // Reserved octets stay escaped.
        assert_eq!(decode_uri("a%2Fb").as_deref(), Some("a%2Fb"));
        assert_eq!(decode_uri("a%2fb").as_deref(), Some("a%2fb"));
        // Malformed escapes fail (the catch falls back to the raw target).
        assert_eq!(decode_uri("%zz"), None);
        assert_eq!(decode_uri("%2"), None);
        assert_eq!(decoded_target("%E4%B8%AD.png"), "\u{4e2d}.png");
        assert_eq!(decoded_target("<assets/a.png>"), "assets/a.png");
        // A link target names a file, so nothing stays escaped in it.
        assert_eq!(decoded_target("C%23%20a%26b%2Cc.pdf"), "C# a&b,c.pdf");
        assert_eq!(decoded_target("100%.png"), "100%.png");
        assert_eq!(encode_vault_target("C# 5%?.pdf"), "C%23%205%25%3F.pdf");
    }

    #[test]
    fn markdown_link_transform_skips_code() {
        let out = transform_markdown_links(
            "[a](b.png) `inline [x](y.png)` ```\n[z](w.png)\n``` [b](<c d.png>)",
            &mut |target| format!("NEW:{target}"),
        );
        // The trailing ``` does not open a fence (delimiters open at line
        // start), so the middle link is rewritten; the last line opens one
        // instead and its link is left alone.
        assert_eq!(
            out,
            "[a](NEW:b.png) `inline [x](y.png)` ```\n[z](NEW:w.png)\n``` [b](<c d.png>)"
        );
        assert_eq!(
            markdown_link_targets("[a](FILE-1/photo%201.png) `x` [b](plain.png)"),
            vec!["FILE-1/photo 1.png", "plain.png"]
        );
    }

    #[test]
    fn header_removal_edge_cases() {
        assert_eq!(remove_markdown_header("A", "# A"), "");
        assert_eq!(remove_markdown_header("A", "# \nbody"), "body");
        assert_eq!(remove_markdown_header("A", "plain"), "plain");
        assert_eq!(remove_markdown_header("A", "# B\nbody"), "# B\nbody");
    }

    #[test]
    fn code_masking_round_trips() {
        let (masked, code) = mask_code("x\n```css\n#fake\n```\n`a` y");
        assert!(masked.contains('\u{0}'));
        assert_eq!(unmask_code(&masked, &code), "x\n```css\n#fake\n```\n`a` y");
    }
}
