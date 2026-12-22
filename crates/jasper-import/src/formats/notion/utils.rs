//! Notion identifier and filename helpers, plus the markdown post-passes
//! that run on the converted body (port of `notion-utils.ts`,
//! `markdown-links.ts`, and the two small fixups living in
//! `convert-to-md.ts`).

/// Remove a Notion id from a filename or link tail: dashes go, then an
/// optional ` ` or `-` before a 32-hex run ending at `.` or end.
pub fn strip_notion_id(id: &str) -> String {
    let no_dashes = id.replace('-', "");
    strip_suffix_id(&no_dashes)
}

/// `[ -]?[a-z0-9]{32}(\.|$)` replaced by its `.`/end capture.
fn strip_suffix_id(text: &str) -> String {
    let bytes = text.as_bytes();
    let ends_with_id = |start: usize| -> bool {
        start >= 32
            && is_id_run(&bytes[start - 32..start])
            // The byte at the run boundary must be a char boundary for the
            // optional separator check below.
            && text.is_char_boundary(start - 32)
    };
    let sep_start = |start: usize| -> usize {
        if start >= 33 && text.is_char_boundary(start - 33) {
            let c = text[start - 33..].chars().next().unwrap_or('\0');
            if c == ' ' || c == '-' {
                return start - 33;
            }
        }
        start - 32
    };
    // Candidate ends: a `.` or the end of the string.
    for (idx, ch) in text.char_indices() {
        if ch != '.' {
            continue;
        }
        if ends_with_id(idx) {
            let start = sep_start(idx);
            return format!("{}{}", &text[..start], &text[idx..]);
        }
    }
    if ends_with_id(bytes.len()) {
        let start = sep_start(bytes.len());
        return text[..start].to_string();
    }
    text.to_string()
}

fn is_id_run(bytes: &[u8]) -> bool {
    bytes.len() == 32
        && bytes
            .iter()
            .all(|b: &u8| b.is_ascii_digit() || b.is_ascii_lowercase())
}

/// A Notion UUID: 32 lowercase hex characters at the end of a filename or
/// URL path (or before `?` / `.`). `None` when the name carries none.
pub fn get_notion_id(id: &str) -> Option<String> {
    let no_dashes: String = id.chars().filter(|c| *c != '-').collect();
    let bytes = no_dashes.as_bytes();
    // Scan for a 32-char run followed by `?`, `.`, or end of string.
    for start in 0..bytes.len() {
        if start + 32 > bytes.len() {
            break;
        }
        if !is_id_run(&bytes[start..start + 32]) {
            continue;
        }
        let after_ok = start + 32 == bytes.len() || matches!(bytes[start + 32], b'?' | b'.');
        if after_ok {
            return Some(no_dashes[start..start + 32].to_string());
        }
    }
    None
}

/// The Notion ids found in each folder segment of a path.
pub fn parse_parent_ids(filename: &str) -> Vec<String> {
    let parent = match filename.rfind('/') {
        Some(idx) => &filename[..idx],
        None => return Vec::new(),
    };
    parent.split('/').filter_map(get_notion_id).collect()
}

/// Format wall-clock parts the way the reference does: date-only when the
/// time is midnight, else `YYYY-MM-DDTHH:mm`.
pub fn parse_date(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> String {
    if hour == 0 && minute == 0 {
        format!("{year:04}-{month:02}-{day:02}")
    } else {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}")
    }
}

/// Drop the leading `../` runs of a relative link target.
pub fn strip_parent_directories(relative_uri: &str) -> String {
    let mut out = relative_uri;
    while let Some(stripped) = out.strip_prefix("../") {
        out = stripped;
    }
    out.to_string()
}

/// `decodeURI`: percent-escapes decode except the reserved characters
/// whose escapes would change the URI's meaning. Invalid escapes stay.
pub fn decode_uri(value: &str) -> String {
    decode_percent(value, false)
}

/// `decodeURIComponent`: every valid percent-escape decodes.
pub fn decode_uri_component(value: &str) -> String {
    decode_percent(value, true)
}

fn decode_percent(value: &str, component: bool) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if let Some(hex) = bytes.get(i + 1..i + 3) {
                if let Some(byte) = hex_pair(hex) {
                    // decodeURI keeps reserved characters escaped.
                    let reserved = matches!(
                        byte,
                        b';' | b'/' | b'?' | b':' | b'@' | b'&' | b'=' | b'+' | b'$' | b',' | b'#'
                    );
                    if component || !reserved {
                        out.push(byte);
                        i += 3;
                        continue;
                    }
                }
            }
        }
        // Copy one UTF-8 sequence verbatim.
        let len = utf8_seq_len(bytes[i]);
        let end = (i + len).min(bytes.len());
        out.extend_from_slice(&bytes[i..end]);
        i = end;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_pair(hex: &[u8]) -> Option<u8> {
    let hi = (hex[0] as char).to_digit(16)?;
    let lo = (hex[1] as char).to_digit(16)?;
    Some((hi * 16 + lo) as u8)
}

fn utf8_seq_len(first_byte: u8) -> usize {
    match first_byte {
        0x00..=0x7f => 1,
        _ => {
            let mut n = 0usize;
            let mut mask = 0x80u8;
            while first_byte & mask != 0 && n < 4 {
                n += 1;
                mask >>= 1;
            }
            n.max(1)
        }
    }
}

/// Escape tag-like `#word` tokens that a jasper vault would parse as tags
/// (Notion has no tags, so they are literal text). Wikilinks, markdown
/// links, inline code, and already-escaped hashes are left alone.
pub fn escape_hashtags(body: &str) -> String {
    let mut out_lines: Vec<String> = Vec::new();
    for line in body.split('\n') {
        let mut new_line = line.to_string();
        let mut hashtags: Vec<String> = Vec::new();
        find_hashtags(line, &mut hashtags);
        for hashtag in hashtags {
            if hashtag_in_link_or_code(&new_line, &hashtag) {
                continue;
            }
            // The reference replaces the first occurrence only.
            if let Some(pos) = new_line.find(&hashtag) {
                new_line.insert(pos, '\\');
            }
        }
        out_lines.push(new_line);
    }
    out_lines.join("\n")
}

/// Every `#\d*?[-_/a-z\p{non-ASCII}]` match in a line, shortest digit run
/// first (the lazy-quantifier order of the reference regex).
fn find_hashtags(line: &str, out: &mut Vec<String>) {
    let chars: Vec<char> = line.chars().collect();
    for (i, ch) in chars.iter().enumerate() {
        if *ch != '#' {
            continue;
        }
        // Lazy digit run: 0 digits first, growing until the next char fits.
        let mut idx = i + 1;
        while let Some(next_ch) = chars.get(idx) {
            if next_ch.is_ascii_digit() {
                idx += 1;
                continue;
            }
            if is_tag_char(*next_ch) {
                let start: usize = chars[..i].iter().map(|c| c.len_utf8()).sum();
                let end: usize = chars[..idx + 1].iter().map(|c| c.len_utf8()).sum();
                out.push(line[start..end].to_string());
            }
            break;
        }
    }
}

fn is_tag_char(c: char) -> bool {
    c.is_ascii_alphabetic() || matches!(c, '-' | '_' | '/') || !c.is_ascii()
}

/// Whether `hashtag` sits inside a wikilink, a markdown link, inline code,
/// or is already backslash-escaped, in `line`.
fn hashtag_in_link_or_code(line: &str, hashtag: &str) -> bool {
    if line.contains(&format!("\\{hashtag}")) {
        return true;
    }
    // Wikilinks: [[ ... ]]
    let mut rest = line;
    while let Some(start) = rest.find("[[") {
        let after = &rest[start + 2..];
        match after.find("]]") {
            Some(end) => {
                if after[..end].contains(hashtag) {
                    return true;
                }
                rest = &after[end + 2..];
            }
            None => break,
        }
    }
    // Markdown links: [text](target) in either order around the hashtag.
    let mut rest = line;
    while let Some(open) = find_md_link_start(rest) {
        let after_bracket = &rest[open + 1..];
        let Some(close) = after_bracket.find(']') else {
            break;
        };
        let text = &after_bracket[..close];
        let after_paren = &after_bracket[close + 1..];
        if let Some(target) = md_link_target(after_paren) {
            if text.contains(hashtag) || target.contains(hashtag) {
                return true;
            }
            rest = &after_paren[target.len() + 2..];
            continue;
        }
        rest = after_bracket;
    }
    // Inline code spans.
    let mut rest = line;
    while let Some(tick) = rest.find('`') {
        let after = &rest[tick + 1..];
        match after.find('`') {
            Some(end) => {
                if after[..end].contains(hashtag) {
                    return true;
                }
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    false
}

/// Index of a `[` that opens a markdown link (not an image `![`).
fn find_md_link_start(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'[' && (i == 0 || bytes[i - 1] != b'!') {
            return Some(i);
        }
    }
    None
}

/// The `(target)` of a markdown link at the start of `text`.
fn md_link_target(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('(')?;
    let end = rest.find(')')?;
    Some(&rest[..end])
}

/// Wikilinks whose link text was written with a `\\|` separator become
/// `\\|` in the markdown; table cells need a single `\|`. Correct the
/// doubled form inside wikilinks (port of `fixDoubleBackslash`).
pub fn fix_double_backslash(markdown_body: &str) -> String {
    let mut out = String::with_capacity(markdown_body.len());
    let mut rest = markdown_body;
    while let Some(start) = rest.find("[[") {
        let after = &rest[start + 2..];
        let Some(end_rel) = after.find("]]") else {
            break;
        };
        let inner = &after[..end_rel];
        let end_abs = start + 2 + end_rel + 2;
        if inner.contains("\\\\|") {
            let fixed = inner.replace("\\\\|", "\\|");
            out.push_str(&rest[..start]);
            out.push_str("[[");
            out.push_str(&fixed);
            out.push_str("]]");
        } else {
            out.push_str(&rest[..end_abs]);
        }
        rest = &rest[end_abs..];
    }
    out.push_str(rest);
    out
}

/// Un-escape the markdown punctuation the HTML converter escaped, when the
/// text and the target of a link are the same URL.
fn unescape_markdown(value: &str) -> String {
    let trimmed = value.trim();
    let mut out = String::with_capacity(trimmed.len());
    let mut chars = trimmed.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&next) = chars.peek() {
                if matches!(
                    next,
                    '\\' | '`'
                        | '*'
                        | '_'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '('
                        | ')'
                        | '#'
                        | '+'
                        | '.'
                        | '!'
                        | '-'
                ) {
                    out.push(next);
                    chars.next();
                    continue;
                }
            }
        }
        out.push(c);
    }
    out
}

/// A markdown link whose visible text is its own `http(s)` target becomes a
/// bare URL; code spans and fences, images, and mismatched links stay
/// (port of `preserveBareUrlLinks`).
pub fn preserve_bare_url_links(markdown_body: &str) -> String {
    let chars: Vec<char> = markdown_body.chars().collect();
    let mut out = String::with_capacity(markdown_body.len());
    let mut i = 0usize;
    while i < chars.len() {
        // Fenced code block: copy verbatim.
        if chars[i] == '`' && chars[i..].starts_with(&['`', '`', '`']) {
            let fence_len = chars[i..].iter().take_while(|&&c| c == '`').count();
            // `i` counts chars, so search `chars`: slicing `markdown_body` with
            // it cuts at the wrong place (or panics) after any non-ASCII text.
            let body = i + fence_len;
            if let Some(close) = chars[body..]
                .windows(fence_len)
                .position(|w| w.iter().all(|&c| c == '`'))
            {
                let end = body + close + fence_len;
                out.extend(&chars[i..end]);
                i = end;
                continue;
            }
        }
        // Inline code span: copy verbatim.
        if chars[i] == '`' {
            if let Some(close) = chars[i + 1..].iter().position(|&c| c == '`') {
                let span: String = chars[i..=i + 1 + close].iter().collect();
                out.push_str(&span);
                i += close + 2;
                continue;
            }
        }
        // Markdown link, not an image.
        if chars[i] == '[' && (i == 0 || chars[i - 1] != '!') {
            if let Some(len) = bare_link_len(&chars, i) {
                let link: String = chars[i..i + len].iter().collect();
                let (text, target) = split_bare_link(&link).unwrap();
                if unescape_markdown(&text) == unescape_markdown(&target) {
                    out.push_str(&unescape_markdown(&target));
                } else {
                    out.push_str(&link);
                }
                i += len;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Length of a `[text](http(s)://target)` run starting at `start`, where
/// the target has no spaces or `)`.
fn bare_link_len(chars: &[char], start: usize) -> Option<usize> {
    let mut close = None;
    for (off, c) in chars[start + 1..].iter().enumerate() {
        if *c == '\n' {
            return None;
        }
        if *c == ']' {
            close = Some(start + 1 + off);
            break;
        }
    }
    let close = close?;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let target_start = close + 2;
    let mut j = target_start;
    while j < chars.len() && !matches!(chars[j], ')' | ' ') {
        j += 1;
    }
    if chars.get(j) != Some(&')') || j == target_start {
        return None;
    }
    let target: String = chars[target_start..j].iter().collect();
    if !(target.starts_with("https://") || target.starts_with("http://")) {
        return None;
    }
    Some(j + 1 - start)
}

fn split_bare_link(link: &str) -> Option<(String, String)> {
    let inner = link.strip_prefix('[')?.strip_suffix(')')?;
    let close = inner.find(']')?;
    let text = &inner[..close];
    let target = inner[close + 1..].strip_prefix('(')?;
    Some((text.to_string(), target.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn extracts_and_strips_ids() {
        assert_eq!(
            get_notion_id(&format!("Page {ID}.html")).as_deref(),
            Some(ID)
        );
        assert_eq!(get_notion_id(&format!("{ID}?x")).as_deref(), Some(ID));
        assert_eq!(get_notion_id(ID).as_deref(), Some(ID));
        assert_eq!(get_notion_id(&format!("Page {ID}.md")).as_deref(), Some(ID));
        // Uppercase hex is not an id (the reference regex is case-sensitive).
        assert_eq!(get_notion_id(&format!("Page {}", ID.to_uppercase())), None);
        assert_eq!(get_notion_id("Page 1234.html"), None);
    }

    #[test]
    fn strips_ids_from_names() {
        assert_eq!(strip_notion_id(&format!("My Page-{ID}.md")), "My Page.md");
        assert_eq!(
            strip_notion_id(&format!("My Page {ID}.html")),
            "My Page.html"
        );
        assert_eq!(strip_notion_id(&format!("{ID}.html")), ".html");
        assert_eq!(strip_notion_id("Plain name.md"), "Plain name.md");
        // Dashes inside the id go first.
        assert_eq!(
            strip_notion_id(&format!("My Page-{}.html", ID)),
            "My Page.html"
        );
    }

    #[test]
    fn parses_parent_ids() {
        let id2 = "1".repeat(32);
        let path = format!("Root {ID}/Nested {id2}/Page 2{ID}.html");
        assert_eq!(parse_parent_ids(&path), vec![ID.to_string(), id2]);
        assert!(parse_parent_ids("No/ids/here.html").is_empty());
        assert!(parse_parent_ids(&format!("Page {ID}.html")).is_empty());
    }

    #[test]
    fn decodes_uris_like_the_reference() {
        assert_eq!(decode_uri("My%20Page.html"), "My Page.html");
        // Reserved characters keep their escapes under decodeURI.
        assert_eq!(decode_uri("a%23b"), "a%23b");
        // decodeURIComponent decodes them.
        assert_eq!(decode_uri_component("a%23b%20c"), "a#b c");
        // Invalid escapes stay literal.
        assert_eq!(decode_uri("100%"), "100%");
        assert_eq!(decode_uri("%zz"), "%zz");
    }

    #[test]
    fn escapes_tags_but_not_links_or_code() {
        assert_eq!(escape_hashtags("call #support now"), "call \\#support now");
        // A number-only run is not a tag.
        assert_eq!(escape_hashtags("issue #123"), "issue #123");
        // Inside a wikilink: untouched.
        assert_eq!(escape_hashtags("[[page#section]]"), "[[page#section]]");
        // Inside inline code: untouched.
        assert_eq!(escape_hashtags("`#tag`"), "`#tag`");
        // Already escaped: untouched (the escape check matches first).
        assert_eq!(escape_hashtags("\\#tag"), "\\#tag");
        // Non-ASCII tag text right after the hash is escaped; a space
        // between breaks the tag shape, like the reference regex.
        assert_eq!(escape_hashtags("#日本語"), "\\#日本語");
        assert_eq!(escape_hashtags("# 日本"), "# 日本");
    }

    #[test]
    fn bare_url_links_unwrap() {
        assert_eq!(
            preserve_bare_url_links("[https://example.com](https://example.com)"),
            "https://example.com"
        );
        let mismatched = "[Example](https://example.com)";
        assert_eq!(preserve_bare_url_links(mismatched), mismatched);
        // Images are not unwrapped.
        let image = "![https://example.com](https://example.com)";
        assert_eq!(preserve_bare_url_links(image), image);
        // Code spans are not unwrapped.
        let inline = "Write `[https://example.com](https://example.com)` to link it.";
        assert_eq!(preserve_bare_url_links(inline), inline);
        // Escaped text still matches its target.
        assert_eq!(
            preserve_bare_url_links("[https://example.com/a\\_b](https://example.com/a_b)"),
            "https://example.com/a_b"
        );
        // A fence after non-ASCII text is copied whole (char, not byte, offsets).
        let link = "[https://example.com](https://example.com)";
        for lead in ["\u{1F680} plan", "\u{65E5}\u{672C}\u{8A9E}", "caf\u{E9}"] {
            let fence = format!("```\n{link} \u{1F600}\n```");
            assert_eq!(
                preserve_bare_url_links(&format!("{lead}\n{fence}\n{link} fin")),
                format!("{lead}\n{fence}\nhttps://example.com fin")
            );
        }
        // Schemeless targets stay wrapped.
        let www = "[www.example.com](www.example.com)";
        assert_eq!(preserve_bare_url_links(www), www);
    }

    #[test]
    fn double_backslash_in_wikilinks_is_corrected() {
        assert_eq!(
            fix_double_backslash("[[A\\\\|B]] and [[C|D]]"),
            "[[A\\|B]] and [[C|D]]"
        );
        assert_eq!(
            fix_double_backslash("plain \\\\| outside"),
            "plain \\\\| outside"
        );
    }
}
