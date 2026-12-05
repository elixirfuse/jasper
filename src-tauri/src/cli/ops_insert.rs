//! Text surgery for the CLI `append` / `prepend` verbs (split from
//! `cli::ops`): insert at end/start of a note, after frontmatter, or within the
//! section under a heading. Pure.

use super::ops::decode_escapes;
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

/// Byte offset just past a leading frontmatter block (0 if none).
fn frontmatter_end(text: &str) -> usize {
    let mut lines = text.split_inclusive('\n');
    if lines.next().map(|l| l.trim_end()) != Some("---") {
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
            let mut off = 0;
            let mut found: Option<(usize, usize)> = None; // (level, offset after heading line)
            let mut end = text.len();
            let mut last_content_end = None;
            for line in text.split_inclusive('\n') {
                let start = off;
                off += line.len();
                match (found, heading_of(line)) {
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
