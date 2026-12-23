//! Two helpers for the text passes that run on a converted page body:
//! code is hidden from them, and the placeholder tokens the page
//! conversion left behind are swapped for their markdown.

use std::collections::HashMap;

/// Placeholder marks. Alphanumeric, so no conversion or escape pass
/// changes them; the number after the mark is closed by a `Q`.
const MARKDOWN_MARK: &str = "QQNFNMARK";
const CODE_MARK: &str = "QQNFCODE";

/// Record a piece of markdown the HTML converter must not touch and return
/// the token that stands for it until [`expand_tokens`].
pub fn new_token(tokens: &mut Vec<String>, replacement: String) -> String {
    tokens.push(replacement);
    format!("{MARKDOWN_MARK}{}Q", tokens.len() - 1)
}

/// Replace every token with its markdown. A replacement of several lines
/// repeats the quote markers and list indent of the line it lands on:
/// without them its second line fell out of the callout or list item.
pub fn expand_tokens(text: &str, tokens: &[String]) -> String {
    expand(text, MARKDOWN_MARK, tokens)
}

/// Run `pass` over `markdown` with fenced blocks and inline code spans
/// hidden from it, so code comes out exactly as it went in.
pub fn outside_code(markdown: &str, pass: impl FnOnce(&str) -> String) -> String {
    let mut code = Vec::new();
    let masked = mask_code(markdown, &mut code);
    expand(&pass(&masked), CODE_MARK, &code)
}

fn expand(text: &str, mark: &str, pieces: &[String]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(mark) {
        out.push_str(&rest[..at]);
        let after = &rest[at + mark.len()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let piece = after[..digits]
            .parse::<usize>()
            .ok()
            .filter(|_| after[digits..].starts_with('Q'))
            .and_then(|index| pieces.get(index));
        let Some(piece) = piece else {
            // The page's own text happens to contain the mark.
            out.push_str(mark);
            rest = after;
            continue;
        };
        push_continued(&mut out, piece);
        rest = &after[digits + 1..];
    }
    out.push_str(rest);
    out
}

fn push_continued(out: &mut String, piece: &str) {
    if !piece.contains('\n') {
        out.push_str(piece);
        return;
    }
    let line_start = out.rfind('\n').map_or(0, |at| at + 1);
    let prefix = continuation_prefix(&out[line_start..]);
    for (i, line) in piece.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(if line.is_empty() {
                prefix.trim_end()
            } else {
                &prefix
            });
        }
        out.push_str(line);
    }
}

/// What a line's continuation lines start with: its quote markers stay,
/// its list markers become spaces.
fn continuation_prefix(line: &str) -> String {
    let mut prefix = String::new();
    let mut rest = line;
    loop {
        if let Some(after) = rest.strip_prefix([' ', '>']) {
            prefix.push_str(&rest[..1]);
            rest = after;
            continue;
        }
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let marker = if digits > 0 && rest[digits..].starts_with(". ") {
            digits + 2
        } else if rest.starts_with("- ") {
            2
        } else {
            return prefix;
        };
        prefix.push_str(&" ".repeat(marker));
        rest = &rest[marker..];
    }
}

fn mask(piece: &str, code: &mut Vec<String>) -> String {
    code.push(piece.to_string());
    format!("{CODE_MARK}{}Q", code.len() - 1)
}

fn mask_code(markdown: &str, code: &mut Vec<String>) -> String {
    /// The fence being read: its character, length and the prefix the
    /// lines inside it carry.
    struct Fence {
        delimiter: char,
        length: usize,
        prefix: String,
    }
    let mut fence: Option<Fence> = None;
    let mut out = String::with_capacity(markdown.len());
    for (i, line) in markdown.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if let Some(open) = &fence {
            // A line without the prefix has left the quote or list item,
            // and the code block with it. Blank lines carry none.
            let inside = line
                .strip_prefix(open.prefix.as_str())
                .or_else(|| (line == open.prefix.trim_end() || line.is_empty()).then_some(""));
            if let Some(inside) = inside {
                let closes = fence_run(inside).is_some_and(|(delimiter, length)| {
                    delimiter == open.delimiter
                        && length >= open.length
                        && inside.trim_start()[length..].trim().is_empty()
                });
                out.push_str(&mask(line, code));
                if closes {
                    fence = None;
                }
                continue;
            }
            fence = None;
        }
        let prefix = continuation_prefix(line);
        if let Some((delimiter, length)) = fence_run(&line[prefix.len()..]) {
            fence = Some(Fence {
                delimiter,
                length,
                prefix,
            });
            out.push_str(&mask(line, code));
            continue;
        }
        mask_code_spans(line, code, &mut out);
    }
    out
}

/// The character and length of the fence a line opens or closes.
fn fence_run(line: &str) -> Option<(char, usize)> {
    let line = line.trim_start();
    let delimiter = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let length = line.chars().take_while(|c| *c == delimiter).count();
    // "```a``` b" on one line is inline code, not a fence.
    let info = &line[length..];
    (length >= 3 && !(delimiter == '`' && info.contains('`'))).then_some((delimiter, length))
}

fn mask_code_spans(line: &str, code: &mut Vec<String>, out: &mut String) {
    // Every backtick run as (start, length, escaped).
    let bytes = line.as_bytes();
    let mut runs: Vec<(usize, usize, bool)> = Vec::new();
    let mut i = 0;
    let mut escaped = false;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let length = bytes[i..].iter().take_while(|b| **b == b'`').count();
            runs.push((i, length, escaped));
            i += length;
            escaped = false;
            continue;
        }
        escaped = bytes[i] == b'\\' && !escaped;
        i += 1;
    }
    // A run closes at the next run of its own length; looked up from the
    // right so many unclosed runs stay linear.
    let mut closer: Vec<Option<usize>> = vec![None; runs.len()];
    let mut next: HashMap<usize, usize> = HashMap::new();
    for (at, (_, length, _)) in runs.iter().enumerate().rev() {
        closer[at] = next.insert(*length, at);
    }
    let mut copied = 0;
    let mut at = 0;
    while at < runs.len() {
        let (start, _, escaped) = runs[at];
        match closer[at] {
            Some(close) if !escaped => {
                let end = runs[close].0 + runs[close].1;
                out.push_str(&line[copied..start]);
                out.push_str(&mask(&line[start..end], code));
                copied = end;
                at = close + 1;
            }
            _ => at += 1,
        }
    }
    out.push_str(&line[copied..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shout(text: &str) -> String {
        outside_code(text, |masked| masked.replace('x', "Y"))
    }

    #[test]
    fn code_is_hidden_and_prose_is_not() {
        assert_eq!(shout("x `x` x"), "Y `x` Y");
        assert_eq!(shout("x `` x`x `` x"), "Y `` x`x `` Y");
        // An escaped backtick opens nothing.
        assert_eq!(shout("\\`x\\` x"), "\\`Y\\` Y");
        assert_eq!(shout("```\nx\n```\nx"), "```\nx\n```\nY");
        // A longer fence holds a shorter one.
        assert_eq!(shout("````\n```\nx\n````\nx"), "````\n```\nx\n````\nY");
        // Fences in list items and quotes, blank line included.
        assert_eq!(
            shout("- ```js\n  x\n\n  x\n  ```\n- x"),
            "- ```js\n  x\n\n  x\n  ```\n- Y"
        );
        assert_eq!(
            shout("> ```\n> x\n>\n> x\n> ```\n> x"),
            "> ```\n> x\n>\n> x\n> ```\n> Y"
        );
        // Leaving the quote ends an unclosed fence.
        assert_eq!(shout("> ```\n> x\nx"), "> ```\n> x\nY");
    }

    #[test]
    fn several_lines_keep_the_prefix_of_their_line() {
        let mut tokens = Vec::new();
        let token = new_token(&mut tokens, "a\n\nb".to_string());
        for (line, expected) in [
            ("T", "a\n\nb"),
            ("> T", "> a\n>\n> b"),
            ("> - x T", "> - x a\n>\n>   b"),
            ("  12. T", "  12. a\n\n      b"),
        ] {
            assert_eq!(expand_tokens(&line.replace('T', &token), &tokens), expected);
        }
        // A mark that names no token is the page's own text.
        assert_eq!(expand_tokens("QQNFNMARK9Q", &tokens), "QQNFNMARK9Q");
    }

    #[test]
    fn unclosed_backtick_runs_stay_linear() {
        let line: String = (1..1500).map(|n| "`".repeat(n) + " ").collect();
        let started = std::time::Instant::now();
        assert_eq!(shout(&line), line);
        assert!(started.elapsed().as_secs() < 5);
    }
}
