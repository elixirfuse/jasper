//! Single-pass linear inline parser for Obsidian-dialect Markdown.

use std::ops::Range;

use crate::scanner::{is_tag_boundary, tag_name_len};

use super::{LpInline, Utf16Mapper, MAX_INLINE_STEPS};

const HL_COLORS: [(&str, &str); 6] = [
    ("\u{1F534}", "red"),
    ("\u{1F7E0}", "orange"),
    ("\u{1F7E1}", "yellow"),
    ("\u{1F7E2}", "green"),
    ("\u{1F535}", "blue"),
    ("\u{1F7E3}", "purple"),
];

fn is_dangerous_scheme(url: &str) -> bool {
    let clean: String = url
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect();
    let lower = clean.to_ascii_lowercase();
    lower.starts_with("javascript:")
        || lower.starts_with("vbscript:")
        || lower.starts_with("data:")
        || lower.starts_with("file:")
}

fn is_external_url(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
}

fn parse_dim_suffix(raw: &str) -> (&str, Option<u32>, Option<u32>) {
    if let Some((label, size)) = raw.rsplit_once('|') {
        let s = size.trim();
        if let Some((w, h)) = parse_wh(s) {
            return (label, Some(w), h);
        }
    }
    if let Some((w, h)) = parse_wh(raw.trim()) {
        return ("", Some(w), h);
    }
    (raw, None, None)
}

fn parse_wh(s: &str) -> Option<(u32, Option<u32>)> {
    if s.is_empty() {
        return None;
    }
    if let Some((ws, hs)) = s.split_once('x') {
        let w = ws.parse::<u32>().ok()?;
        let h = hs.parse::<u32>().ok()?;
        Some((w, Some(h)))
    } else if s.bytes().all(|b| b.is_ascii_digit()) {
        let w = s.parse::<u32>().ok()?;
        Some((w, None))
    } else {
        None
    }
}

fn find_closing_backticks(s: &str, from: usize, len: usize) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let mut i = from;
    while i < b.len() && b[i] != b'\n' {
        if b[i] == b'`' {
            let run = b[i..].iter().take_while(|&&c| c == b'`').count();
            if run == len {
                return Some((i, i + run));
            }
            i += run;
            continue;
        }
        i += 1;
    }
    None
}

fn find_closing_inline_math(s: &str, from: usize) -> Option<usize> {
    let b = s.as_bytes();
    if from >= b.len() || b[from] == b' ' || b[from] == b'\t' || b[from] == b'\n' {
        return None;
    }
    let mut i = from;
    while i < b.len() && b[i] != b'\n' {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 2;
            continue;
        }
        if b[i] == b'$' {
            if i > from
                && b[i - 1] != b' '
                && b[i - 1] != b'\t'
                && (i + 1 >= b.len() || b[i + 1] != b'$')
            {
                return Some(i);
            }
            return None;
        }
        i += 1;
    }
    None
}

fn find_closing_paren(s: &str, open_paren: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = open_paren + 1;
    let mut depth = 1usize;
    while i < b.len() && b[i] != b'\n' {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 2;
            continue;
        }
        if b[i] == b'(' {
            depth += 1;
        } else if b[i] == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn find_closing_delim_on_para(
    s: &str,
    from: usize,
    delim: &[u8],
    exact_len: Option<usize>,
) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = from;
    let mut prev_nl = false;
    while i + delim.len() <= b.len() {
        if b[i] == b'\n' {
            if prev_nl {
                return None;
            }
            prev_nl = true;
            i += 1;
            continue;
        }
        prev_nl = false;
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 2;
            continue;
        }
        if b[i] == b'`' {
            let run = b[i..].iter().take_while(|&&c| c == b'`').count();
            if let Some((_, close_end)) = find_closing_backticks(s, i + run, run) {
                i = close_end;
                continue;
            }
            i += run;
            continue;
        }
        if b[i..].starts_with(delim) {
            if let Some(ex) = exact_len {
                let dch = delim[0];
                let run = b[i..].iter().take_while(|&&c| c == dch).count();
                if run != ex {
                    i += run;
                    continue;
                }
            }
            let prev = i.checked_sub(1).map(|p| b[p]);
            if prev.is_some_and(|p| p != b' ' && p != b'\t' && p != b'\n') {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn parse_segment(
    src: &str,
    seg_start: usize,
    seg_end: usize,
    mapper: &Utf16Mapper,
    out: &mut Vec<LpInline>,
    steps: &mut usize,
) {
    let bytes = src.as_bytes();
    let mut i = seg_start;
    let mut consumed_closes: std::collections::HashMap<usize, usize> =
        std::collections::HashMap::new();

    while i < seg_end {
        *steps += 1;
        if *steps > MAX_INLINE_STEPS {
            break;
        }
        if let Some(&skip) = consumed_closes.get(&i) {
            i += skip;
            continue;
        }

        let b = bytes[i];

        // 1. Backslash escape
        if b == b'\\' && i + 1 < seg_end && bytes[i + 1].is_ascii_punctuation() {
            out.push(LpInline::Escape {
                from: mapper.map(i),
                to: mapper.map(i + 2),
            });
            i += 2;
            continue;
        }

        // 2. Inline code
        if b == b'`' {
            let run = bytes[i..seg_end].iter().take_while(|&&c| c == b'`').count();
            if let Some((_, close_end)) = find_closing_backticks(&src[..seg_end], i + run, run) {
                out.push(LpInline::InlineCode {
                    from: mapper.map(i),
                    to: mapper.map(close_end),
                    open_len: run,
                    close_len: run,
                });
                i = close_end;
                continue;
            }
            i += run;
            continue;
        }

        // 3. Inline math `$...$` (not `$$`)
        if b == b'$'
            && (i + 1 >= seg_end || bytes[i + 1] != b'$')
            && (i == 0 || bytes[i - 1] != b'$')
        {
            if let Some(close_idx) = find_closing_inline_math(&src[..seg_end], i + 1) {
                out.push(LpInline::InlineMath {
                    from: mapper.map(i),
                    to: mapper.map(close_idx + 1),
                    tex_from: mapper.map(i + 1),
                    tex_to: mapper.map(close_idx),
                });
                i = close_idx + 1;
                continue;
            }
        }

        // 4. Comments `%%...%%`
        if b == b'%' && i + 1 < seg_end && bytes[i + 1] == b'%' {
            if let Some(rel_close) = src[i + 2..seg_end].find("%%") {
                let close_end = i + 2 + rel_close + 2;
                out.push(LpInline::Comment {
                    from: mapper.map(i),
                    to: mapper.map(close_end),
                });
                i = close_end;
                continue;
            }
        }

        // 5. Wikilinks & embeds `![[...]]` / `[[...]]`
        let is_wiki_embed =
            b == b'!' && i + 2 < seg_end && bytes[i + 1] == b'[' && bytes[i + 2] == b'[';
        let is_wiki = b == b'[' && i + 1 < seg_end && bytes[i + 1] == b'[';
        if is_wiki_embed || is_wiki {
            let prefix_len = if is_wiki_embed { 3 } else { 2 };
            if let Some(rel_close) = src[i + prefix_len..seg_end].find("]]") {
                let inner_start = i + prefix_len;
                let inner_end = inner_start + rel_close;
                let inner = &src[inner_start..inner_end];
                if !inner.contains('\n') && !inner.contains('[') {
                    let close_end = inner_end + 2;
                    let (raw_target, raw_alias) = match inner.split_once('|') {
                        Some((t, a)) => (t.trim(), Some(a)),
                        None => (inner.trim(), None),
                    };
                    let (target_clean, invert) =
                        if let Some(stripped) = raw_target.strip_suffix("#invert") {
                            (stripped, true)
                        } else {
                            (raw_target, false)
                        };
                    let (display, d_from_b, d_to_b, width, height) = if let Some(alias) = raw_alias
                    {
                        let pipe_off = inner.find('|').unwrap();
                        let alias_start_b = inner_start + pipe_off + 1;
                        let (lbl, w, h) = parse_dim_suffix(alias);
                        if lbl.is_empty() && w.is_some() {
                            (
                                target_clean.to_string(),
                                inner_start,
                                inner_start + pipe_off,
                                w,
                                h,
                            )
                        } else {
                            (alias.to_string(), alias_start_b, inner_end, w, h)
                        }
                    } else {
                        let heading_only = target_clean.starts_with('#');
                        let disp = if heading_only {
                            target_clean.trim_start_matches('#').to_string()
                        } else {
                            target_clean.to_string()
                        };
                        (disp, inner_start, inner_end, None, None)
                    };
                    let heading_only = target_clean.starts_with('#');
                    out.push(LpInline::Wikilink {
                        from: mapper.map(i),
                        to: mapper.map(close_end),
                        target: target_clean.to_string(),
                        display,
                        display_from: mapper.map(d_from_b),
                        display_to: mapper.map(d_to_b),
                        is_embed: is_wiki_embed,
                        heading_only,
                        width,
                        height,
                        invert,
                    });
                    i = close_end;
                    continue;
                }
            }
        }

        // 6. Footnote ref `[^label]` (not followed by `:`)
        if b == b'[' && i + 1 < seg_end && bytes[i + 1] == b'^' {
            if let Some(rel_close) = src[i + 2..seg_end].find(']') {
                let close_idx = i + 2 + rel_close;
                let label = &src[i + 2..close_idx];
                let next_is_colon = close_idx + 1 < seg_end && bytes[close_idx + 1] == b':';
                if !next_is_colon
                    && !label.is_empty()
                    && !label.contains('\n')
                    && !label.contains(char::is_whitespace)
                {
                    out.push(LpInline::FootnoteRef {
                        from: mapper.map(i),
                        to: mapper.map(close_idx + 1),
                        label: label.to_string(),
                    });
                    i = close_idx + 1;
                    continue;
                }
            }
        }

        // 7. Markdown link / image `![alt](url)` or `[label](url)`
        let is_md_img = b == b'!' && i + 1 < seg_end && bytes[i + 1] == b'[';
        let is_md_link = b == b'[';
        if is_md_img || is_md_link {
            let label_start = i + if is_md_img { 2 } else { 1 };
            if let Some(rel_bracket) = src[label_start..seg_end].find(']') {
                let bracket_close = label_start + rel_bracket;
                let label_raw = &src[label_start..bracket_close];
                if !label_raw.contains('\n')
                    && bracket_close + 1 < seg_end
                    && bytes[bracket_close + 1] == b'('
                {
                    if let Some(paren_close) =
                        find_closing_paren(&src[..seg_end], bracket_close + 1)
                    {
                        let url_raw = src[bracket_close + 2..paren_close].trim();
                        let url_clean = url_raw
                            .strip_prefix('<')
                            .and_then(|u| u.strip_suffix('>'))
                            .unwrap_or(url_raw);
                        if !url_clean.is_empty() && !is_dangerous_scheme(url_clean) {
                            let (alt_clean, width, height) = if is_md_img {
                                let (a, w, h) = parse_dim_suffix(label_raw);
                                (a.to_string(), w, h)
                            } else {
                                (label_raw.to_string(), None, None)
                            };
                            out.push(LpInline::MdLink {
                                from: mapper.map(i),
                                to: mapper.map(paren_close + 1),
                                label_from: mapper.map(label_start),
                                label_to: mapper.map(bracket_close),
                                url: url_clean.to_string(),
                                is_external: is_external_url(url_clean),
                                is_image: is_md_img,
                                alt: alt_clean,
                                width,
                                height,
                            });
                            i = paren_close + 1;
                            continue;
                        }
                    }
                }
            }
        }

        // 8. Highlight `==...==` (including 6-color Obsidian emoji prefix)
        if b == b'=' && i + 1 < seg_end && bytes[i + 1] == b'=' {
            let run = bytes[i..seg_end].iter().take_while(|&&c| c == b'=').count();
            if run == 2 {
                let after = i + 2;
                let next_ok = after < seg_end
                    && bytes[after] != b' '
                    && bytes[after] != b'\t'
                    && bytes[after] != b'\n';
                if next_ok {
                    if let Some(close_idx) =
                        find_closing_delim_on_para(&src[..seg_end], after, b"==", Some(2))
                    {
                        let inner = &src[after..close_idx];
                        let mut color = None;
                        let mut color_end_b = after;
                        for (emoji, name) in HL_COLORS {
                            if let Some(rest) = inner.strip_prefix(emoji) {
                                color = Some(name.to_string());
                                color_end_b = after + emoji.len();
                                if rest.starts_with(' ') {
                                    color_end_b += 1;
                                }
                                break;
                            }
                        }
                        out.push(LpInline::Highlight {
                            from: mapper.map(i),
                            to: mapper.map(close_idx + 2),
                            open_len: 2,
                            close_len: 2,
                            color,
                            color_end: mapper.map(color_end_b),
                        });
                        consumed_closes.insert(close_idx, 2);
                        i += 2;
                        continue;
                    }
                }
            }
        }

        // 9. Strikethrough `~~...~~`
        if b == b'~' && i + 1 < seg_end && bytes[i + 1] == b'~' {
            let run = bytes[i..seg_end].iter().take_while(|&&c| c == b'~').count();
            if run == 2 {
                let after = i + 2;
                if after < seg_end && bytes[after] != b' ' && bytes[after] != b'\n' {
                    if let Some(close_idx) =
                        find_closing_delim_on_para(&src[..seg_end], after, b"~~", Some(2))
                    {
                        out.push(LpInline::Strikethrough {
                            from: mapper.map(i),
                            to: mapper.map(close_idx + 2),
                            open_len: 2,
                            close_len: 2,
                        });
                        consumed_closes.insert(close_idx, 2);
                        i += 2;
                        continue;
                    }
                }
            }
        }

        // 10. Strong/Emphasis `*` and `_`
        if b == b'*' || b == b'_' {
            let run = bytes[i..seg_end].iter().take_while(|&&c| c == b).count();
            let prev = i.checked_sub(1).map(|p| bytes[p]);
            let next = (i + run < seg_end).then(|| bytes[i + run]);
            let can_open = next.is_some_and(|n| n != b' ' && n != b'\t' && n != b'\n')
                && (b == b'*' || prev.is_none_or(|p| !p.is_ascii_alphanumeric()));
            if can_open && run <= 3 {
                let d_slice = &[b, b, b][..run];
                if let Some(close_idx) =
                    find_closing_delim_on_para(&src[..seg_end], i + run, d_slice, Some(run))
                {
                    let from = mapper.map(i);
                    let to = mapper.map(close_idx + run);
                    match run {
                        3 => out.push(LpInline::StrongEmphasis {
                            from,
                            to,
                            open_len: 3,
                            close_len: 3,
                        }),
                        2 => out.push(LpInline::Strong {
                            from,
                            to,
                            open_len: 2,
                            close_len: 2,
                        }),
                        1 => out.push(LpInline::Emphasis {
                            from,
                            to,
                            open_len: 1,
                            close_len: 1,
                        }),
                        _ => {}
                    }
                    consumed_closes.insert(close_idx, run);
                    i += run;
                    continue;
                }
            }
            i += run;
            continue;
        }

        // 11. Hashtag `#tag`
        if b == b'#' {
            let prev = i.checked_sub(1).map(|p| bytes[p]);
            if is_tag_boundary(prev) {
                if let Some(len) = tag_name_len(&src[i + 1..seg_end]) {
                    out.push(LpInline::Tag {
                        from: mapper.map(i),
                        to: mapper.map(i + 1 + len),
                        name: src[i + 1..i + 1 + len].to_string(),
                    });
                    i += 1 + len;
                    continue;
                }
            }
        }

        // 12. Bare URL `http://` or `https://`
        if b == b'h'
            && (src[i..seg_end].starts_with("https://") || src[i..seg_end].starts_with("http://"))
        {
            let prev_ok =
                i == seg_start || matches!(bytes[i - 1], b' ' | b'\t' | b'\n' | b'(' | b'[' | b'<');
            if prev_ok {
                let mut end = i + 7;
                while end < seg_end {
                    let c = bytes[end];
                    if c.is_ascii_whitespace() || matches!(c, b'<' | b'>' | b'"' | b'\'' | b'`') {
                        break;
                    }
                    end += 1;
                }
                while end > i + 8
                    && matches!(
                        bytes[end - 1],
                        b'.' | b',' | b';' | b':' | b'!' | b'?' | b')'
                    )
                {
                    end -= 1;
                }
                out.push(LpInline::BareUrl {
                    from: mapper.map(i),
                    to: mapper.map(end),
                    url: src[i..end].to_string(),
                });
                i = end;
                continue;
            }
        }

        // Advance one UTF-8 character
        i += src[i..].chars().next().map_or(1, char::len_utf8);
    }
}

pub(super) fn parse_inlines(
    src: &str,
    mapper: &Utf16Mapper,
    excluded: &[Range<usize>],
) -> Vec<LpInline> {
    let mut out = Vec::new();
    let mut steps = 0usize;
    let mut cursor = 0usize;
    for ex in excluded {
        if cursor < ex.start {
            parse_segment(src, cursor, ex.start, mapper, &mut out, &mut steps);
        }
        cursor = cursor.max(ex.end);
    }
    if cursor < src.len() {
        parse_segment(src, cursor, src.len(), mapper, &mut out, &mut steps);
    }
    out
}
