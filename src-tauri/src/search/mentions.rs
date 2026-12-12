//! Unlinked mentions: lines that name a note without linking to it.

use std::path::Path;

use super::engine::{read_capped_text, SearchHit};
use crate::fsio::collect_md_files;
use crate::unicode_fold::fold;

/// Enough to scroll through; a common word as a note name would otherwise
/// return most of the vault.
const MAX_MENTIONS: usize = 200;

/// Lines in other notes that contain the file stem of `rel` as a whole word,
/// outside frontmatter, code and links.
pub fn unlinked_mentions(root: &Path, rel: &str) -> Vec<SearchHit> {
    let Some(stem) = Path::new(rel).file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let needle = fold(stem);
    let mut hits = Vec::new();
    for path in collect_md_files(root) {
        let Ok(source) = path.strip_prefix(root) else {
            continue;
        };
        let source = source.to_string_lossy().replace('\\', "/");
        if source == rel {
            continue;
        }
        let Some(content) = read_capped_text(&path, crate::fsio::MAX_TEXT_FILE_SIZE) else {
            continue;
        };
        for (line_no, line) in mention_lines(&content, &needle) {
            hits.push(SearchHit {
                rel_path: source.clone(),
                line_no,
                snippet: line.trim().to_owned(),
                matched_operator: "mention".to_owned(),
                score: 0,
                mtime: 0,
            });
            if hits.len() >= MAX_MENTIONS {
                return hits;
            }
        }
    }
    hits
}

fn mention_lines<'a>(content: &'a str, needle: &str) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    let mut fence: Option<&str> = None;
    let mut frontmatter = content.lines().next() == Some("---");
    for (idx, line) in content.lines().enumerate() {
        if frontmatter {
            frontmatter = idx == 0 || line != "---";
            continue;
        }
        let start = line.trim_start();
        if let Some(marker) = fence {
            if start.starts_with(marker) {
                fence = None;
            }
            continue;
        }
        fence = ["```", "~~~"].into_iter().find(|m| start.starts_with(m));
        if fence.is_none() && contains_word(&fold(&plain_text(line)), needle) {
            out.push((idx + 1, line));
        }
    }
    out
}

/// `line` with inline code, `[[wikilinks]]` and `[text](url)` blanked out.
fn plain_text(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        let skip = if c == '`' {
            rest[1..].find('`').map(|p| p + 2)
        } else if rest.starts_with("[[") {
            rest.find("]]").map(|p| p + 2)
        } else if c == '[' {
            rest.find("](")
                .and_then(|p| rest[p..].find(')').map(|q| p + q + 1))
        } else {
            None
        };
        match skip {
            Some(n) => {
                out.push(' ');
                rest = &rest[n..];
            }
            None => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

fn contains_word(text: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    text.match_indices(needle).any(|(i, _)| {
        !word(text[..i].chars().next_back()) && !word(text[i + needle.len()..].chars().next())
    })
}

#[cfg(test)]
mod tests {
    use super::mention_lines;

    #[test]
    fn finds_whole_words_outside_links_code_and_frontmatter() {
        let md = "---\ntitle: Ideas\n---\nmy ideas here\n[[Ideas]] and `ideas` [ideas](x.md)\nideasX\n```\nideas\n```\nIDEAS.";
        let lines: Vec<usize> = mention_lines(md, "ideas").iter().map(|l| l.0).collect();
        assert_eq!(lines, [4, 10]);
    }
}
