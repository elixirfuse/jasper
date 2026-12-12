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

/// Can a `#` preceded by byte `prev` (`None` = start of text) open a tag?
/// Shared with `jasper-gpu`'s inline parser so both frontends tag identically.
pub fn is_tag_boundary(prev: Option<u8>) -> bool {
    prev.is_none_or(|p| !(p.is_ascii_alphanumeric() || p >= 0x80))
}

/// Byte length of the tag name at the start of `after_hash` (the text after
/// `#`), or `None` if it is empty or all digits (`#123` is not a tag).
pub fn tag_name_len(after_hash: &str) -> Option<usize> {
    let mut consumed = 0usize;
    let mut has_non_digit = false;
    for c in after_hash.chars() {
        if c.is_alphanumeric() || c == '-' || c == '_' || c == '/' {
            if c.is_alphabetic() || c == '-' || c == '_' {
                has_non_digit = true;
            }
            consumed += c.len_utf8();
        } else {
            break;
        }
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
    let mut in_inline_code = false;
    let mut in_fenced = false;
    let mut fence_char = 0u8;
    let mut closer = CloseFinder::default();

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
            if is_tag_boundary(i.checked_sub(1).map(|p| bytes[p])) {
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
mod tests {
    use super::*;

    fn collect(s: &str) -> (Vec<String>, Vec<String>) {
        let (mut links, mut tags) = (Vec::new(), Vec::new());
        scan(s, |span| match span {
            Span::Link(l) => links.push(l.inner.to_string()),
            Span::Tag { name, .. } => tags.push(name.to_string()),
            Span::Text(_) => {}
        });
        (links, tags)
    }

    #[test]
    fn fences_skip_links_and_unclosed_fence_is_plain_text() {
        assert_eq!(
            collect("```\n[[a]] #x\n```\n[[b]] #t"),
            (vec!["b".to_string()], vec!["t".to_string()])
        );
        assert_eq!(collect("```\n[[a]] never closed").0, vec!["a".to_string()]);
        assert_eq!(
            collect("~~~\n[[a]]\n```\n[[b]]\n~~~\n[[c]]").0,
            vec!["c".to_string()]
        );
    }

    /// Guards the O(N) property: `has_closing_fence` only fails when no later
    /// fence line exists (at most once per fence char), and a success is
    /// followed by skipping to that closer, so per-opener scans never compound.
    #[test]
    fn fence_heavy_documents_scan_in_linear_time() {
        let docs = [
            "```a\n".repeat(40_000),
            "```\n~~~\n".repeat(40_000),
            "a`\n```\n".repeat(40_000),
            format!("{}~~~\n", "```\nx\n".repeat(40_000)),
        ];
        for doc in &docs {
            let started = std::time::Instant::now();
            let _ = collect(doc);
            let elapsed = started.elapsed();
            assert!(elapsed.as_millis() < 500, "took {elapsed:?}");
        }
    }

    #[test]
    fn finds_links_after_unclosed_openers() {
        assert_eq!(collect("[[a]] [[ [[b]] ![[c]]").0, vec!["a", " [[b", "c"]);
        assert_eq!(collect("[[ ]] [[x").0, vec![" "]);
        assert!(collect("[[[[[[").0.is_empty());
    }

    /// Each unclosed `[[` used to search to the end of the text again.
    /// Compare a small and a 4x input: linear time stays near 4x, quadratic
    /// time is near 16x. Best of five runs to keep timer noise out.
    #[test]
    fn unclosed_openers_scan_in_linear_time() {
        fn best(n: usize) -> std::time::Duration {
            let text = "[[".repeat(n);
            (0..5)
                .map(|_| {
                    let t = std::time::Instant::now();
                    assert!(collect(&text).0.is_empty());
                    t.elapsed()
                })
                .min()
                .unwrap()
        }
        let small = best(16_000).as_nanos().max(1);
        let large = best(64_000).as_nanos();
        assert!(large / small < 10, "small {small} ns, large {large} ns");
    }
}
