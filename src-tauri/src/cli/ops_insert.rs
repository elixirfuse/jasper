//! Text surgery for the CLI `append` / `prepend` verbs (split from
//! `cli::ops`): insert at end/start of a note, after frontmatter, or within the
//! section under a heading. Pure.

use super::ops::decode_escapes;
use crate::metadata::{fence_opener, is_fence_closer};
use crate::VaultError;

/// Is `line` a markdown ATX heading? Returns `(level, title)`.
fn heading_of(line: &str) -> Option<(usize, &str)> {
    let t = line.trim_end_matches(['\n', '\r']);
    let level = t.bytes().take_while(|b| *b == b'#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &t[level..];
    (rest.is_empty() || rest.starts_with([' ', '\t'])).then(|| (level, rest.trim()))
}

/// The text behind a list marker (`- `, `1. `), if `text` starts with one.
fn after_list_marker(text: &str) -> Option<&str> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    match digits {
        0 => text.strip_prefix(['-', '*', '+']),
        1..=9 => text[digits..].strip_prefix(['.', ')']),
        _ => None,
    }?
    .strip_prefix(' ')
}

/// The code fence `line` opens: its character, its length and the column of the
/// list item it is in (0 outside a list). A fence right behind a list marker
/// counts too, or its closing line would be taken for an opening one.
fn open_fence(line: &str) -> Option<(u8, usize, usize)> {
    let mut rest = line;
    loop {
        let text = rest.trim_start_matches(' ');
        if rest.len() - text.len() > 3 {
            return None;
        }
        if let Some((ch, len)) = fence_opener(text) {
            let in_list = rest.len() < line.len();
            let col = if in_list { line.len() - text.len() } else { 0 };
            return Some((ch, len, col));
        }
        rest = after_list_marker(text)?;
    }
}

/// Byte offset just past a leading frontmatter block (0 if none).
fn frontmatter_end(text: &str) -> usize {
    let mut lines = text.split_inclusive('\n');
    let first = lines.next().map(crate::parse::strip_bom);
    if first.map(|l| l.trim_end()) != Some("---") {
        return 0;
    }
    let mut off = text.find('\n').map(|i| i + 1).unwrap_or(text.len());
    for l in lines {
        off += l.len();
        if l.trim_end() == "---" {
            return off;
        }
    }
    0
}

/// Insert `content` into `text` (append/prepend, optionally within the section
/// under `heading`). Pure; see [`super::ops::CLI_HELP`] for the `raw` semantics.
pub fn insert_text(
    text: &str,
    content: &str,
    heading: Option<&str>,
    raw: bool,
    prepend: bool,
) -> Result<String, VaultError> {
    let mut add = if raw {
        content.to_owned()
    } else {
        decode_escapes(content)
    };
    if !raw && !add.ends_with('\n') {
        add.push('\n');
    }
    // Byte offset to insert at.
    let pos = match heading {
        None if prepend => frontmatter_end(text),
        None => text.len(),
        Some(h) => {
            // A `# comment` in the properties or in a code block is no heading.
            let mut off = frontmatter_end(text);
            let mut fence: Option<(u8, usize, usize)> = None;
            let mut found: Option<(usize, usize)> = None; // (level, offset after heading line)
            let mut end = text.len();
            let mut last_content_end = None;
            for line in text[off..].split_inclusive('\n') {
                let start = off;
                off += line.len();
                let code = line.trim_start_matches(' ');
                let indent = line.len() - code.len();
                let heading = match fence {
                    Some((ch, len, col)) if indent <= col + 3 && is_fence_closer(code, ch, len) => {
                        fence = None;
                        None
                    }
                    // A list item, and the code in it, ends at a line further out.
                    Some((_, _, col)) if indent >= col || code.trim().is_empty() => None,
                    _ => {
                        fence = open_fence(line);
                        heading_of(line)
                    }
                };
                match (found, heading) {
                    (None, Some((lvl, title))) if title == h.trim() => found = Some((lvl, off)),
                    (Some((lvl, _)), Some((l2, _))) if l2 <= lvl => {
                        end = start;
                        break;
                    }
                    (Some(_), _) if !line.trim().is_empty() => last_content_end = Some(off),
                    _ => {}
                }
            }
            let (_, after_heading) =
                found.ok_or_else(|| VaultError::InvalidPath(format!("heading not found: {h}")))?;
            if prepend {
                after_heading
            } else {
                last_content_end.unwrap_or(after_heading).min(end)
            }
        }
    };
    let (before, after) = text.split_at(pos);
    let mut out = String::with_capacity(text.len() + add.len() + 1);
    out.push_str(before);
    if !raw && !before.is_empty() && !before.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&add);
    out.push_str(after);
    Ok(out)
}
