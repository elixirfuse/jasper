//! Single markdown code-skip scanner shared by every wikilink/tag consumer.

use std::ops::Range;

/// A `[[target]]` or `![[target]]` occurrence found outside code.
pub struct LinkSpan<'a> {
    /// `true` for `![[embed]]`, `false` for a bare `[[wikilink]]`.
    pub is_embed: bool,
    /// Raw text between the opening brackets and the closing `]]`.
    pub inner: &'a str,
    /// 1-based line of the opening bracket.
    pub line: usize,
    /// Byte range of the whole `[[…]]` / `![[…]]` in the source.
    pub range: Range<usize>,
}

/// One token yielded by [`scan`].
pub enum Span<'a> {
    Text(&'a str),
    Link(LinkSpan<'a>),
    Tag { name: &'a str, range: Range<usize> },
}

fn find_close(s: &str, from: usize) -> Option<usize> {
    s[from..].find("]]").map(|p| from + p + 2)
}

fn count_nl(s: &str) -> usize {
    s.bytes().filter(|&b| b == b'\n').count()
}

/// Does a line after the opener line at `open` start with a run of >= 3
/// `fence_char`? Used to reject unclosed fences.
pub fn has_closing_fence(bytes: &[u8], open: usize, fence_char: u8) -> bool {
    let mut i = open;
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    while i < bytes.len() {
        i += 1;
        if i + 2 < bytes.len()
            && bytes[i] == fence_char
            && bytes[i + 1] == fence_char
            && bytes[i + 2] == fence_char
        {
            return true;
        }
        while i < bytes.len() && bytes[i] != b'\n' {
            i += 1;
        }
    }
    false
}

/// Walk `s` once, invoking `f` for each [`Span`].
pub fn scan<F: FnMut(Span)>(s: &str, mut f: F) {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut text_start = 0usize;
    let mut in_inline_code = false;
    let mut in_fenced = false;
    let mut fence_char = 0u8;

    while i < len {
        let b = bytes[i];

        if in_fenced {
            let mut j = i;
            while j < len && bytes[j] != b'\n' {
                j += 1;
            }
            let is_close = j - i >= 3
                && bytes[i] == fence_char
                && bytes[i + 1] == fence_char
                && bytes[i + 2] == fence_char;
            if j < len {
                j += 1;
                line += 1;
            }
            if is_close {
                in_fenced = false;
            }
            i = j;
            continue;
        }

        let at_line_start = i == 0 || bytes[i - 1] == b'\n';
        if at_line_start
            && !in_inline_code
            && i + 2 < len
            && ((b == b'`' && bytes[i + 1] == b'`' && bytes[i + 2] == b'`')
                || (b == b'~' && bytes[i + 1] == b'~' && bytes[i + 2] == b'~'))
            && has_closing_fence(bytes, i, b)
        {
            fence_char = b;
            in_fenced = true;
            let mut j = i + 3;
            while j < len && bytes[j] != b'\n' {
                j += 1;
            }
            if j < len {
                j += 1;
                line += 1;
            }
            i = j;
            continue;
        }

        if b == b'`' {
            in_inline_code = !in_inline_code;
            i += 1;
            continue;
        }
        if in_inline_code {
            if b == b'\n' {
                in_inline_code = false;
                line += 1;
            }
            i += 1;
            continue;
        }

        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }

        if b == b'!' && i + 2 < len && bytes[i + 1] == b'[' && bytes[i + 2] == b'[' {
            if let Some(end) = find_close(s, i + 3) {
                if text_start < i {
                    f(Span::Text(&s[text_start..i]));
                }
                let inner = &s[i + 3..end - 2];
                let opener_line = line;
                line += count_nl(&s[i..end]);
                f(Span::Link(LinkSpan {
                    is_embed: true,
                    inner,
                    line: opener_line,
                    range: i..end,
                }));
                i = end;
                text_start = i;
                continue;
            }
            i += 1;
            continue;
        }

        if b == b'[' && i + 1 < len && bytes[i + 1] == b'[' {
            if let Some(end) = find_close(s, i + 2) {
                if text_start < i {
                    f(Span::Text(&s[text_start..i]));
                }
                let inner = &s[i + 2..end - 2];
                let opener_line = line;
                line += count_nl(&s[i..end]);
                f(Span::Link(LinkSpan {
                    is_embed: false,
                    inner,
                    line: opener_line,
                    range: i..end,
                }));
                i = end;
                text_start = i;
                continue;
            }
            i += 1;
            continue;
        }

        if b == b'#' {
            let boundary_ok = i == 0 || {
                let p = bytes[i - 1];
                !(p.is_ascii_alphanumeric() || p >= 0x80)
            };
            if boundary_ok {
                let rest = &s[i + 1..];
                let mut consumed = 0usize;
                let mut has_non_digit = false;
                for c in rest.chars() {
                    if c.is_alphanumeric() || c == '-' || c == '_' || c == '/' {
                        if c.is_alphabetic() || c == '-' || c == '_' {
                            has_non_digit = true;
                        }
                        consumed += c.len_utf8();
                    } else {
                        break;
                    }
                }
                if consumed > 0 && has_non_digit {
                    f(Span::Tag {
                        name: &rest[..consumed],
                        range: i..i + 1 + consumed,
                    });
                }
            }
            i += 1;
            continue;
        }

        i += 1;
    }

    if text_start < len {
        f(Span::Text(&s[text_start..]));
    }
}
