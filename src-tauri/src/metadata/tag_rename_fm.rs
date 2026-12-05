//! Frontmatter half of the tag rename: rewrites the top-level `tags:` / `tag:`
//! key in its three YAML shapes (block list, inline `[a, b]` list, and the
//! comma/space-separated string form), entries with or without a leading `#`
//! and with or without quotes. A list that a rename changed is deduplicated
//! case-insensitively so merging `#a` into an existing `#b` yields one entry.
//! Untouched lists are emitted byte-for-byte.

use std::collections::HashSet;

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
        if v.is_empty() {
            // Block list: following `- item` lines (blank/comment lines kept).
            out.push_str(line);
            i += 1;
            let start = i;
            let mut items: Vec<(usize, &str)> = Vec::new();
            while i < lines.len() {
                let (c, _) = split_eol(lines[i]);
                let t = c.trim_start();
                if t == "-" || t.starts_with("- ") || t.starts_with("-\t") {
                    items.push((i, t[1..].trim()));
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
                        out.push_str(&format!("{}- {}{}", &c[..dash], new, e));
                    }
                }
            }
            continue;
        }
        let rebuilt = if v.starts_with('[') && v.ends_with(']') {
            let raws: Vec<&str> = v[1..v.len() - 1]
                .split(',')
                .filter(|s| !s.trim().is_empty())
                .collect();
            map_list(&raws, m).map(|(items, n)| (format!("[{}]", items.join(", ")), n))
        } else {
            // String form: `tags: a, b` or `tags: a b` (optionally quoted).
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
            map_list(&raws, m).map(|(items, n)| (format!("{q}{}{q}", items.join(sep)), n))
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
