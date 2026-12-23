//! Frontmatter half of the tag rename: rewrites the top-level `tags:` / `tag:`
//! key in its three YAML shapes (block list, inline `[a, b]` list, and the
//! comma/space-separated string form), entries with or without a leading `#`
//! and with or without quotes. A list that a rename changed is deduplicated
//! case-insensitively so merging `#a` into an existing `#b` yields one entry.
//! Untouched lists are emitted byte-for-byte, and so are YAML comments. A
//! flow list that spans lines is edited in place, item by item.

use std::collections::HashSet;
use std::ops::Range;

use super::tag_rename::TagMapper;

/// Split a raw YAML scalar item into (quote, `#` prefix, core tag).
fn split_item(raw: &str) -> (&str, &str, &str) {
    let t = raw.trim();
    let (q, inner) = match t.chars().next() {
        Some(c @ ('"' | '\'')) if t.len() >= 2 && t.ends_with(c) => (&t[..1], &t[1..t.len() - 1]),
        _ => ("", t),
    };
    let inner = inner.trim();
    match inner.strip_prefix('#') {
        Some(core) => (q, "#", core),
        None => (q, "", inner),
    }
}

/// Map one raw item. Returns (new raw item, dedupe key, changed).
fn map_item(raw: &str, m: &TagMapper) -> (String, String, bool) {
    let (q, hash, core) = split_item(raw);
    match m.map(core) {
        Some(new) => (format!("{q}{hash}{new}{q}"), new.to_lowercase(), true),
        None => (raw.trim().to_owned(), core.to_lowercase(), false),
    }
}

/// Map a list of raw items; `None` when nothing changed. Changed lists are
/// deduplicated (first occurrence wins). Returns (items, occurrences).
fn map_list(raws: &[&str], m: &TagMapper) -> Option<(Vec<String>, usize)> {
    let mapped: Vec<_> = raws.iter().map(|r| map_item(r, m)).collect();
    let n = mapped.iter().filter(|x| x.2).count();
    if n == 0 {
        return None;
    }
    let mut seen = HashSet::new();
    let items = mapped
        .into_iter()
        .filter(|(_, key, _)| key.is_empty() || seen.insert(key.clone()))
        .map(|(s, _, _)| s)
        .collect();
    Some((items, n))
}

/// `key: value` for a TOP-LEVEL (unindented) `tags`/`tag` line.
fn tag_key_line(content: &str) -> Option<(usize, &str)> {
    if content.starts_with(char::is_whitespace) {
        return None;
    }
    let colon = content.find(':')?;
    let key = content[..colon]
        .trim()
        .trim_matches(|c| c == '"' || c == '\'');
    (key.eq_ignore_ascii_case("tags") || key.eq_ignore_ascii_case("tag"))
        .then_some((colon, &content[colon + 1..]))
}

fn split_eol(line: &str) -> (&str, &str) {
    let content = line.trim_end_matches(['\n', '\r']);
    (content, &line[content.len()..])
}

/// End of the quoted scalar that opens at `at` (just past its closing quote).
fn quoted_end(b: &[u8], at: usize) -> Option<usize> {
    let q = b[at];
    let mut i = at + 1;
    while i < b.len() {
        match b[i] {
            b'\\' if q == b'"' => i += 1,
            // `''` is an escaped quote inside a single-quoted scalar.
            c if c == q && q == b'\'' && b.get(i + 1) == Some(&q) => i += 1,
            c if c == q => return Some(i + 1),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Does a YAML comment start at the `#` at `at`? It needs a blank before it.
fn is_comment(b: &[u8], at: usize) -> bool {
    b[at] == b'#' && (at == 0 || b[at - 1].is_ascii_whitespace())
}

/// Split a one-line value into (scalar, blanks and `# comment` after it). A
/// `#` at the very start is left to the caller.
fn split_comment(v: &str) -> (&str, &str) {
    let b = v.as_bytes();
    let from = match b.first() {
        Some(b'"' | b'\'') => quoted_end(b, 0).unwrap_or(b.len()),
        _ => 1,
    };
    match (from..b.len()).find(|&i| is_comment(b, i)) {
        Some(at) => v.split_at(v[..at].trim_end().len()),
        None => (v, ""),
    }
}

/// Offset just past the `]` that closes the flow list at the start of `s`, and
/// the range of every item in it. With `comments`, ` #` starts a comment that
/// runs to the end of the line; a one-line list has no room for one, and there
/// `[a, #b]` is read as a tag. `None` for a list that is not closed, or one
/// with nested brackets.
fn flow_items(s: &str, comments: bool) -> Option<(usize, Vec<Range<usize>>)> {
    let b = s.as_bytes();
    if b.first() != Some(&b'[') {
        return None;
    }
    let mut items = Vec::new();
    // First and last byte of the item being read.
    let mut item: Option<(usize, usize)> = None;
    let mut i = 1;
    while i < b.len() {
        match b[i] {
            b',' | b']' => {
                items.extend(item.take().map(|(from, to)| from..to));
                i += 1;
                if b[i - 1] == b']' {
                    return Some((i, items));
                }
            }
            b'[' | b'{' => return None,
            b'#' if comments && is_comment(b, i) => {
                i += b[i..].iter().take_while(|&&c| c != b'\n').count();
            }
            c if c.is_ascii_whitespace() => i += 1,
            c => {
                let end = match c {
                    b'"' | b'\'' if item.is_none() => quoted_end(b, i)?,
                    _ => i + 1,
                };
                item = Some((item.map_or(i, |(from, _)| from), end));
                i = end;
            }
        }
    }
    None
}

/// Is `rest`, the text after a value on its line, blank or a comment?
fn ends_value(rest: &str) -> bool {
    let t = rest.trim_start();
    t.is_empty() || (t.starts_with('#') && t.len() < rest.len())
}

/// Rename the items of a flow list that spans lines, at the start of `s`. Only
/// the names change; line breaks, commas and comments stay as they are.
/// Returns the text up to the end of the list's last line, the number of
/// renamed items and that text's old length.
fn rewrite_flow_lines(s: &str, m: &TagMapper) -> Option<(String, usize, usize)> {
    let (close, items) = flow_items(s, true)?;
    let end = s[close..].find('\n').map_or(s.len(), |n| close + n + 1);
    if !ends_value(&s[close..end]) {
        return None;
    }
    let (mut out, mut last, mut n) = (String::new(), 0, 0);
    for r in items {
        let (new, _, changed) = map_item(&s[r.clone()], m);
        if changed {
            out.push_str(&s[last..r.start]);
            out.push_str(&new);
            last = r.end;
            n += 1;
        }
    }
    out.push_str(&s[last..end]);
    Some((out, n, end))
}

/// Rewrite the frontmatter block `fm` (delimiters included). Returns the new
/// block and the number of tag entries rewritten.
pub(crate) fn rewrite_frontmatter_tags(fm: &str, m: &TagMapper) -> (String, usize) {
    let lines: Vec<&str> = fm.split_inclusive('\n').collect();
    let mut out = String::with_capacity(fm.len() + 16);
    let mut total = 0usize;
    // Line 0 is the opening `---`; never treat it as a key.
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        let (content, eol) = split_eol(line);
        let Some((colon, val)) = (i > 0).then(|| tag_key_line(content)).flatten() else {
            out.push_str(line);
            i += 1;
            continue;
        };
        let v = val.trim();
        let lead = &val[..val.len() - val.trim_start().len()];
        // `tags: # note` has no value either: the rest is a comment. `tags: #a`
        // is one too for YAML, but the app shows it as the tag it was meant to
        // be, so it is one here unless a list follows.
        let list_follows = || {
            let mut below = lines[i + 1..].iter().map(|l| l.trim());
            let next = below.find(|t| !t.is_empty() && !t.starts_with('#'));
            next.is_some_and(|t| t == "-" || t.starts_with("- ") || t.starts_with("-\t"))
        };
        let comment = v
            .strip_prefix('#')
            .is_some_and(|c| c.is_empty() || c.starts_with([' ', '\t']) || list_follows());
        if v.is_empty() || comment {
            // Block list: following `- item` lines (blank/comment lines kept).
            out.push_str(line);
            i += 1;
            let start = i;
            let mut items: Vec<(usize, &str)> = Vec::new();
            while i < lines.len() {
                let (c, _) = split_eol(lines[i]);
                let t = c.trim_start();
                if t == "-" || t.starts_with("- ") || t.starts_with("-\t") {
                    items.push((i, split_comment(t[1..].trim()).0));
                } else if !(t.is_empty() || t.starts_with('#')) {
                    break;
                }
                i += 1;
            }
            let raws: Vec<&str> = items.iter().map(|x| x.1).collect();
            match map_list(&raws, m) {
                None => lines[start..i].iter().for_each(|l| out.push_str(l)),
                Some((_, n)) => {
                    total += n;
                    // Re-walk keeping each item line's indentation; drop dupes.
                    let mut seen = HashSet::new();
                    for (k, l) in lines.iter().enumerate().take(i).skip(start) {
                        let Some(&(_, raw)) = items.iter().find(|x| x.0 == k) else {
                            out.push_str(l);
                            continue;
                        };
                        let (new, key, _) = map_item(raw, m);
                        if !key.is_empty() && !seen.insert(key) {
                            continue;
                        }
                        let (c, e) = split_eol(l);
                        let dash = c.find('-').unwrap_or(0);
                        let comment = split_comment(c[dash + 1..].trim()).1;
                        out.push_str(&format!("{}- {new}{comment}{e}", &c[..dash]));
                    }
                }
            }
            continue;
        }
        let one_line = flow_items(v, false).filter(|(end, _)| ends_value(&v[*end..]));
        let rebuilt = if let Some((end, items)) = one_line {
            let raws: Vec<&str> = items.into_iter().map(|r| &v[r]).collect();
            map_list(&raws, m).map(|(items, n)| (format!("[{}]{}", items.join(", "), &v[end..]), n))
        } else if v.starts_with('[') {
            // The list goes on below, or is not one this can read. Then it is
            // left alone: read as the string form it lost its commas.
            let at = lines[..i].iter().map(|l| l.len()).sum::<usize>() + colon + 1 + lead.len();
            if let Some((new, n, end)) = rewrite_flow_lines(&fm[at..], m) {
                total += n;
                out.push_str(&content[..=colon]);
                out.push_str(lead);
                out.push_str(&new);
                i += fm[at..at + end].split_inclusive('\n').count();
                continue;
            }
            None
        } else {
            // String form: `tags: a, b` or `tags: a b` (optionally quoted).
            let (v, comment) = match v.starts_with('#') {
                true => (v, ""),
                false => split_comment(v),
            };
            let (q, inner) = match v.chars().next() {
                Some(c @ ('"' | '\'')) if v.len() >= 2 && v.ends_with(c) => {
                    (&v[..1], &v[1..v.len() - 1])
                }
                _ => ("", v),
            };
            let raws: Vec<&str> = inner
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|s| !s.is_empty())
                .collect();
            let sep = if inner.contains(',') { ", " } else { " " };
            map_list(&raws, m).map(|(items, n)| (format!("{q}{}{q}{comment}", items.join(sep)), n))
        };
        match rebuilt {
            Some((value, n)) => {
                total += n;
                out.push_str(&format!("{}{}{}{}", &content[..=colon], lead, value, eol));
            }
            None => out.push_str(line),
        }
        i += 1;
    }
    (out, total)
}
