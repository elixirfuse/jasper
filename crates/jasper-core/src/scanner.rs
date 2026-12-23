//! Single markdown code-skip scanner shared by every wikilink/tag consumer.

use std::ops::Range;

#[path = "scanner_code.rs"]
mod code;

pub use code::code_ranges;
pub(crate) use code::find_closing_backticks;
use code::{fenced_blocks, CodeSpans};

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

/// [`find_close`] with the last answer kept, so a run of unclosed `[[` does
/// not search to the end of the text once per opener. Searches only move
/// forward, and the first `]]` at or after `from` is the same answer for any
/// later `from` up to it; "none after `from`" holds for every later `from`.
#[derive(Default)]
struct CloseFinder {
    last: Option<(usize, Option<usize>)>,
}

impl CloseFinder {
    fn find(&mut self, s: &str, from: usize) -> Option<usize> {
        match self.last {
            Some((f0, None)) if from >= f0 => return None,
            Some((f0, Some(end))) if from >= f0 && from + 2 <= end => return Some(end),
            _ => {}
        }
        let r = find_close(s, from);
        self.last = Some((from, r));
        r
    }
}

fn count_nl(s: &str) -> usize {
    s.bytes().filter(|&b| b == b'\n').count()
}

/// Split a wikilink body into target and alias at the first `|`. Inside a
/// table Obsidian writes that separator as `\|`, so one trailing `\` belongs to
/// the separator, not to the target. The target is a prefix of `inner`:
/// `&inner[target.len()..]` is the untouched rest, separator included.
pub fn split_alias(inner: &str) -> (&str, Option<&str>) {
    match inner.split_once('|') {
        Some((target, alias)) => (target.strip_suffix('\\').unwrap_or(target), Some(alias)),
        None => (inner, None),
    }
}

/// Marks that belong to the letter before them but are not alphabetic
/// themselves (virama, nukta, tone marks, points, decomposed accents). `std`
/// has no test for them. Ranges also cover the letters between two marks.
const MARKS: [(char, char); 47] = [
    ('\u{300}', '\u{36f}'),
    ('\u{483}', '\u{487}'),
    ('\u{591}', '\u{5bd}'),
    ('\u{5bf}', '\u{5bf}'),
    ('\u{5c1}', '\u{5c2}'),
    ('\u{5c4}', '\u{5c5}'),
    ('\u{5c7}', '\u{5c7}'),
    ('\u{610}', '\u{61a}'),
    ('\u{64b}', '\u{65f}'),
    ('\u{670}', '\u{670}'),
    ('\u{6d6}', '\u{6dc}'),
    ('\u{6df}', '\u{6e8}'),
    ('\u{6ea}', '\u{6ed}'),
    ('\u{711}', '\u{7f3}'),
    ('\u{7fd}', '\u{7fd}'),
    ('\u{816}', '\u{82d}'),
    ('\u{859}', '\u{85b}'),
    ('\u{897}', '\u{8e1}'),
    ('\u{8e3}', '\u{963}'),
    ('\u{981}', '\u{9e3}'),
    ('\u{9fe}', '\u{a75}'),
    ('\u{a81}', '\u{ae3}'),
    ('\u{afa}', '\u{b63}'),
    ('\u{b82}', '\u{bd7}'),
    ('\u{c00}', '\u{c63}'),
    ('\u{c81}', '\u{c83}'),
    ('\u{cbc}', '\u{d4d}'),
    ('\u{d57}', '\u{d63}'),
    ('\u{d81}', '\u{df3}'),
    ('\u{e31}', '\u{e3a}'),
    ('\u{e47}', '\u{e4e}'),
    ('\u{eb1}', '\u{ece}'),
    ('\u{f18}', '\u{f19}'),
    ('\u{f35}', '\u{f35}'),
    ('\u{f37}', '\u{f37}'),
    ('\u{f39}', '\u{f39}'),
    ('\u{f3e}', '\u{f84}'),
    ('\u{f86}', '\u{fbc}'),
    ('\u{fc6}', '\u{fc6}'),
    ('\u{102b}', '\u{103e}'),
    ('\u{1056}', '\u{109d}'),
    ('\u{17b4}', '\u{17d3}'),
    ('\u{17dd}', '\u{17dd}'),
    ('\u{1ab0}', '\u{1aeb}'),
    ('\u{1dc0}', '\u{1dff}'),
    ('\u{3099}', '\u{309a}'),
    ('\u{fe20}', '\u{fe2f}'),
];

fn is_mark(c: char) -> bool {
    MARKS
        .binary_search_by(|&(from, to)| match () {
            () if to < c => std::cmp::Ordering::Less,
            () if from > c => std::cmp::Ordering::Greater,
            () => std::cmp::Ordering::Equal,
        })
        .is_ok()
}

/// Can the `#` at byte `hash` open a tag? Not inside a word (`a#b`), not as
/// the start of a link destination (`[x](#heading)`), an HTML entity
/// (`&#x27;`) or a quoted attribute value (`href="#top"`).
///
/// Every consumer that shows or indexes tags asks here (this scanner, reading
/// view, live preview, `jasper-gpu`), so they all see the same tags.
pub fn can_open_tag(s: &str, hash: usize) -> bool {
    let before = &s[..hash];
    if before
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || is_mark(c))
    {
        return false;
    }
    !["](", "](<", "&", "=\"", "='"]
        .iter()
        .any(|p| before.ends_with(p))
}

/// Byte length of the tag name at the start of `after_hash` (the text after
/// `#`), or `None` if it is empty or all digits (`#123` is not a tag).
pub fn tag_name_len(after_hash: &str) -> Option<usize> {
    let mut consumed = 0usize;
    let mut has_non_digit = false;
    let mut chars = after_hash.chars().peekable();
    while let Some(c) = chars.next() {
        let joins = |c: char| c.is_alphanumeric() || is_mark(c);
        let ok = joins(c) && (consumed > 0 || c.is_alphanumeric())
            || matches!(c, '-' | '_' | '/')
            // Zero-width (non-)joiner: Persian and Indic words use it between
            // two letters, so it never starts or ends a name.
            || matches!(c, '\u{200c}' | '\u{200d}')
                && consumed > 0
                && chars.peek().is_some_and(|&next| joins(next));
        if !ok {
            break;
        }
        if c.is_alphabetic() || c == '-' || c == '_' {
            has_non_digit = true;
        }
        consumed += c.len_utf8();
    }
    (consumed > 0 && has_non_digit).then_some(consumed)
}

/// Walk `s` once, invoking `f` for each [`Span`].
pub fn scan<F: FnMut(Span)>(s: &str, mut f: F) {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut text_start = 0usize;
    let mut closer = CloseFinder::default();
    let mut fences = fenced_blocks(s, false).into_iter().peekable();
    let mut spans = CodeSpans::default();

    while i < len {
        // `<=`: a link that spans lines can end inside a fence.
        if let Some(fence) = fences.next_if(|r| r.start <= i) {
            if fence.end > i {
                line += count_nl(&s[i..fence.end]);
                i = fence.end;
            }
            continue;
        }
        let b = bytes[i];

        if b == b'`' {
            // A code span is skipped whole; an unmatched run is plain text.
            i = spans.close(s, i).unwrap_or_else(|end| end);
            continue;
        }

        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }

        if b == b'!' && i + 2 < len && bytes[i + 1] == b'[' && bytes[i + 2] == b'[' {
            if let Some(end) = closer.find(s, i + 3) {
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
            if let Some(end) = closer.find(s, i + 2) {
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
            if can_open_tag(s, i) {
                let rest = &s[i + 1..];
                if let Some(consumed) = tag_name_len(rest) {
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

#[cfg(test)]
#[path = "scanner_tests.rs"]
mod tests;
