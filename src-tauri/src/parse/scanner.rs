//! Single markdown code-skip scanner shared by every wikilink/tag consumer.
//!
//! Four hand-rolled copies of this state machine used to exist (`extract`,
//! `parser::parse_one`, `rewriter::rewrite_text`, `render::preprocess_links`)
//! and they drifted: three toggled fenced-code state on a triple-backtick found
//! ANYWHERE in a line, so an inline ` ```code``` ` wedged them into "fenced"
//! mode and silently stopped finding links for the rest of the document. This
//! is the one implementation; `render.rs` documents the correct rules and this
//! mirrors them.
//!
//! ## Span contract
//! `scan` walks the source once and calls back with three span kinds:
//! - [`Span::Text`] — a verbatim region. A consumer that rebuilds the document
//!   (rewriter, renderer) emits these unchanged; the concatenation of every
//!   `Text` plus the source of every `Link` reproduces the input byte-for-byte.
//!   Code (inline and fenced) and its contents always arrive as `Text`.
//! - [`Span::Link`] — a `[[target]]` / `![[embed]]` occurrence OUTSIDE code.
//!   Consumers transform it (extract the target, rewrite the stem, emit HTML).
//! - [`Span::Tag`] — a `#tag` OUTSIDE code. This is a NON-consuming annotation:
//!   the `#tag` bytes are ALSO delivered inside the surrounding `Text`, so a
//!   rebuilding consumer that ignores `Tag` still preserves the text. Only the
//!   metadata extractor reads it.

use std::ops::Range;

/// A `[[target]]` or `![[target]]` occurrence found outside code.
pub struct LinkSpan<'a> {
    /// `true` for `![[embed]]`, `false` for a bare `[[wikilink]]`.
    pub is_embed: bool,
    /// Raw text between the opening brackets and the closing `]]` (alias,
    /// heading and block suffixes NOT stripped — the consumer splits as needed).
    pub inner: &'a str,
    /// 1-based line of the opening bracket.
    pub line: usize,
    /// Byte range of the whole `[[…]]` / `![[…]]` in the source.
    pub range: Range<usize>,
}

/// One token yielded by [`scan`]. See the module docs for the contract.
pub enum Span<'a> {
    Text(&'a str),
    Link(LinkSpan<'a>),
    Tag { name: &'a str, range: Range<usize> },
}

/// Find the byte index just past the next `]]` at or after `from`.
fn find_close(s: &str, from: usize) -> Option<usize> {
    s[from..].find("]]").map(|p| from + p + 2)
}

/// Number of `\n` bytes in `s` (for line accounting across a jumped region).
fn count_nl(s: &str) -> usize {
    s.bytes().filter(|&b| b == b'\n').count()
}

/// Walk `s` once, invoking `f` for each [`Span`]. See module docs.
pub fn scan<F: FnMut(Span)>(s: &str, mut f: F) {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = 1usize;
    // Start of the pending verbatim run; flushed as `Text` when a `Link` is
    // emitted. `Tag` does NOT move it (tags overlap text).
    let mut text_start = 0usize;
    let mut in_inline_code = false;
    let mut in_fenced = false;
    let mut fence_char = 0u8;

    while i < len {
        let b = bytes[i];

        // Inside a fenced block: copy the line through (as pending text) and
        // watch for the matching close fence at a line start.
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
                j += 1; // include the newline
                line += 1;
            }
            if is_close {
                in_fenced = false;
            }
            i = j;
            continue;
        }

        // Fenced opener (``` / ~~~) — only at a LINE START. A triple-backtick
        // mid-line is inline code (handled below), never a block fence; the
        // line-start guard is the bug fix the three old scanners lacked.
        let at_line_start = i == 0 || bytes[i - 1] == b'\n';
        if at_line_start
            && !in_inline_code
            && i + 2 < len
            && ((b == b'`' && bytes[i + 1] == b'`' && bytes[i + 2] == b'`')
                || (b == b'~' && bytes[i + 1] == b'~' && bytes[i + 2] == b'~'))
        {
            fence_char = b;
            in_fenced = true;
            // Skip the rest of the opener line (info string) into pending text.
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

        // Inline code span toggle.
        if b == b'`' {
            in_inline_code = !in_inline_code;
            i += 1;
            continue;
        }
        if in_inline_code {
            // A stray unclosed backtick can't span lines: reset at the newline.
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

        // `![[embed]]` — checked before the bare `[[` arm so the `!` is part of
        // the link span.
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
            // No closing `]]`: leave the `!` in the text run and re-examine the
            // `[[` (which will also fail to close and pass through verbatim).
            i += 1;
            continue;
        }

        // `[[wikilink]]`.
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

        // `#tag` — a non-consuming annotation (the bytes stay in the text run).
        // #18: require a word boundary before the `#` (so `abc#def` and a URL
        // fragment `x.com#frag` are not tags), and at least one non-digit in the
        // name (so `#123` is not a tag), matching Obsidian.
        // #57: `/` is allowed for nested tags (`#todo/high`, `#status/active`),
        // matching Obsidian's tag parser (EH-0019). A tag component before or
        // after `/` must still contain at least one non-digit in the aggregate.
        if b == b'#' {
            let boundary_ok = i == 0 || {
                let p = bytes[i - 1];
                // Preceded by an ASCII word char, or a multi-byte char's bytes
                // (≥ 0x80, i.e. a non-ASCII letter) → mid-word, not a tag.
                !(p.is_ascii_alphanumeric() || p >= 0x80)
            };
            if boundary_ok {
                let rest = &s[i + 1..];
                let mut consumed = 0usize;
                let mut has_non_digit = false;
                for c in rest.chars() {
                    if c.is_alphanumeric() || c == '-' || c == '_' || c == '/' {
                        // A tag must contain at least one letter, hyphen, or
                        // underscore — digits and slashes alone don't count.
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

        // Ordinary byte: advance. Multi-byte UTF-8 continuation bytes (≥ 0x80)
        // never match any ASCII delimiter above, so `i` only stops on ASCII
        // char boundaries and every `&s[a..b]` slice lands on a valid boundary.
        i += 1;
    }

    if text_start < len {
        f(Span::Text(&s[text_start..]));
    }
}
