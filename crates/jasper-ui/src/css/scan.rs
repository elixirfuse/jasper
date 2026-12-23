//! The one pass that finds remote references in untrusted CSS.
//!
//! It splits the text the way a browser does (CSS Syntax 3, section 4) and
//! copies everything it does not replace byte for byte. Decoding escapes or
//! dropping comments in the output breaks valid stylesheets: `content:"\a"`,
//! `.\32xl`, `content:"/*"`. Names and targets are decoded only to judge them.
//!
//! `src/js/core/css_guard.js` is the same pass in JS: change both.

use std::borrow::Cow;

const IMAGE_SET: &str = "image-set";

enum Token {
    /// A quoted string and its decoded text.
    Str(String),
    /// `url(...)`. `target` is `None` when it cannot be read reliably.
    /// `closed` is false when more than the string stands before the `)`.
    Url {
        target: Option<String>,
        closed: bool,
    },
    /// `name(`, decoded.
    Function(String),
    /// `@name`, decoded.
    At(String),
    /// A bracket or `;`.
    Punct(u8),
    Other,
}

/// Replace every `@import` rule, every unsafe `url()` target and every unsafe
/// string inside an `image-set()`.
pub(super) fn neutralize(css: &str, import_marker: &str, safe: &dyn Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(css.len());
    let (mut last, mut i) = (0, 0);
    let mut open = Vec::new();
    while i < css.len() {
        let (token, mut end) = next_token(css, i);
        let replacement: Option<Cow<str>> = match &token {
            Token::At(name) if name.eq_ignore_ascii_case("import") => {
                end = import_end(css, end);
                Some(import_marker.into())
            }
            Token::Url { target, closed } => {
                if !*closed {
                    push_open(&mut open, b')', false);
                }
                let keep = target.as_deref().is_some_and(safe);
                (!keep).then(|| if *closed { "url('')" } else { "url(''" }.into())
            }
            Token::Str(text) if in_image_set(&open) && !safe(text) => {
                let quote = &css[i..i + 1];
                Some(format!("{quote}{quote}").into())
            }
            Token::Function(name) => {
                // `ends_with` covers `-webkit-image-set`.
                let set = name.to_ascii_lowercase().ends_with(IMAGE_SET);
                push_open(&mut open, b')', set);
                None
            }
            Token::Punct(c) => {
                track(&mut open, *c);
                None
            }
            _ => None,
        };
        if let Some(text) = replacement {
            out.push_str(&css[last..i]);
            out.push_str(&text);
            last = end;
        }
        i = end;
    }
    out.push_str(&css[last..]);
    out
}

/// Open brackets: the closer each one waits for, and whether it stands inside
/// an `image-set()`.
type Open = Vec<(u8, bool)>;

fn in_image_set(open: &Open) -> bool {
    open.last().is_some_and(|o| o.1)
}

fn push_open(open: &mut Open, closer: u8, image_set: bool) {
    let inside = image_set || in_image_set(open);
    open.push((closer, inside));
}

/// A closer that does not match the innermost bracket is plain text in CSS.
fn track(open: &mut Open, c: u8) {
    match c {
        b'(' => push_open(open, b')', false),
        b'[' => push_open(open, b']', false),
        b'{' => push_open(open, b'}', false),
        _ if open.last().is_some_and(|o| o.0 == c) => {
            open.pop();
        }
        _ => {}
    }
}

/// Where the at-rule whose name ends at `i` stops: past its `;` or its block,
/// or before the `}` of the block around it. A `;` inside a string or a
/// `url()` does not count (Google Fonts addresses contain them).
fn import_end(css: &str, mut i: usize) -> usize {
    let mut open = Vec::new();
    while i < css.len() {
        let (token, end) = next_token(css, i);
        match token {
            Token::Punct(b';') if open.is_empty() => return end,
            Token::Punct(b'}') if open.is_empty() => return i,
            Token::Punct(c) => {
                track(&mut open, c);
                if c == b'}' && open.is_empty() {
                    return end;
                }
            }
            Token::Function(_) | Token::Url { closed: false, .. } => {
                push_open(&mut open, b')', false);
            }
            _ => {}
        }
        i = end;
    }
    i
}

fn next_token(css: &str, i: usize) -> (Token, usize) {
    let b = css.as_bytes();
    let rest = &css[i..];
    if let Some(comment) = rest.strip_prefix("/*") {
        let end = comment.find("*/").map_or(css.len(), |k| i + 2 + k + 2);
        return (Token::Other, end);
    }
    // One token in CSS. Read as a name, its dashes would swallow a `url(`.
    if rest.starts_with("<!--") {
        return (Token::Other, i + 4);
    }
    match b[i] {
        b'"' | b'\'' => {
            let s = read_string(css, i);
            (Token::Str(s.text), s.end)
        }
        // `#url(` and `@url(` are a hash or at-keyword and a plain bracket.
        b'#' => (Token::Other, read_name(css, i + 1).1),
        b'@' => {
            let (name, end) = read_name(css, i + 1);
            (Token::At(name), end)
        }
        c @ (b'(' | b')' | b'[' | b']' | b'{' | b'}' | b';') => (Token::Punct(c), i + 1),
        _ => {
            let (name, end) = read_name(css, i);
            if end == i {
                (Token::Other, i + 1)
            } else if b.get(end) != Some(&b'(') {
                (Token::Other, end)
            } else if name.eq_ignore_ascii_case("url") {
                read_url(css, end + 1)
            } else {
                (Token::Function(name), end + 1)
            }
        }
    }
}

/// `i` is just past `url(`.
fn read_url(css: &str, i: usize) -> (Token, usize) {
    let b = css.as_bytes();
    let start = skip_space(b, i);
    if matches!(b.get(start), Some(b'"' | b'\'')) {
        let s = read_string(css, start);
        if s.broken {
            // Browsers load nothing here; drop it whole, up to the next `)`.
            let end = css[s.end..].find(')').map_or(css.len(), |k| s.end + k + 1);
            let token = Token::Url {
                target: None,
                closed: true,
            };
            return (token, end);
        }
        let end = skip_space(b, s.end);
        let closed = b.get(end) == Some(&b')');
        let token = Token::Url {
            target: Some(s.text),
            closed,
        };
        return (token, if closed { end + 1 } else { s.end });
    }
    // Unquoted: everything up to the first `)` that is not escaped. Quotes and
    // brackets mean nothing here, so they must not hide the end.
    let mut text = String::new();
    let mut k = start;
    while k < b.len() && b[k] != b')' {
        k = push_char(css, k, &mut text);
    }
    let token = Token::Url {
        // Unterminated: err safe.
        target: (k < b.len()).then(|| without_comments(&text)),
        closed: true,
    };
    (token, (k + 1).min(b.len()))
}

struct Quoted {
    text: String,
    end: usize,
    /// Ended by a line break, which CSS does not allow in a string.
    broken: bool,
}

fn read_string(css: &str, i: usize) -> Quoted {
    let b = css.as_bytes();
    let mut text = String::new();
    let mut k = i + 1;
    while k < b.len() {
        if b[k] == b[i] || is_newline(b[k]) {
            let broken = b[k] != b[i];
            let end = k + usize::from(!broken);
            return Quoted { text, end, broken };
        }
        k = push_char(css, k, &mut text);
    }
    Quoted {
        text,
        end: k,
        broken: false,
    }
}

/// Decoded name starting at `i`, and where it ends (`i` when there is none).
fn read_name(css: &str, i: usize) -> (String, usize) {
    let b = css.as_bytes();
    let mut name = String::new();
    let mut k = i;
    while k < b.len() {
        let c = b[k];
        // NUL is read as U+FFFD, which a name may contain.
        let plain = c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | 0) || c >= 0x80;
        let escape = c == b'\\' && b.get(k + 1).is_some_and(|&n| !is_newline(n));
        if !plain && !escape {
            break;
        }
        k = push_char(css, k, &mut name);
    }
    (name, k)
}

/// Append the character at `i`, decoded if it is an escape, and return the
/// index after it. A backslash before a line break stands for nothing.
fn push_char(css: &str, i: usize, out: &mut String) -> usize {
    let b = css.as_bytes();
    let mut chars = css[i..].chars();
    let Some(first) = chars.next() else {
        return i;
    };
    if first != '\\' {
        out.push(first);
        return i + first.len_utf8();
    }
    let Some(next) = chars.next() else {
        return i + 1;
    };
    if is_newline(b[i + 1]) {
        return skip_newline(b, i + 1);
    }
    if !next.is_ascii_hexdigit() {
        out.push(next);
        return i + 1 + next.len_utf8();
    }
    let digits = b[i + 1..]
        .iter()
        .take(6)
        .take_while(|c| c.is_ascii_hexdigit())
        .count();
    let end = i + 1 + digits;
    let code = u32::from_str_radix(&css[i + 1..end], 16).unwrap_or(0);
    let decoded = char::from_u32(code).filter(|&c| c != '\0');
    out.push(decoded.unwrap_or(char::REPLACEMENT_CHARACTER));
    // One space or line break after the digits belongs to the escape.
    match b.get(end) {
        Some(b' ' | b'\t') => end + 1,
        Some(&c) if is_newline(c) => skip_newline(b, end),
        _ => end,
    }
}

fn is_newline(c: u8) -> bool {
    matches!(c, b'\n' | b'\r' | 0x0c)
}

fn skip_newline(b: &[u8], i: usize) -> usize {
    i + if b[i..].starts_with(b"\r\n") { 2 } else { 1 }
}

fn skip_space(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && (matches!(b[i], b' ' | b'\t') || is_newline(b[i])) {
        i += 1;
    }
    i
}

/// `url(/*x*/https://…)` is a relative path to a browser, but judge it as if
/// the comment were not there: nothing valid is written that way.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("/*") {
        let Some(len) = rest[at + 2..].find("*/") else {
            break;
        };
        out.push_str(&rest[..at]);
        rest = &rest[at + 2 + len + 2..];
    }
    out.push_str(rest);
    out
}
