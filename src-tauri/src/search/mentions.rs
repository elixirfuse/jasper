//! Unlinked mentions: lines that name a note without linking to it.

use std::path::Path;

use super::engine::{read_capped_text, SearchHit};
use super::exclude::is_excluded;
use crate::fsio::collect_md_files;
use crate::parse::scanner::fenced_blocks;
use crate::unicode_fold::fold;

/// Enough to scroll through; a common word as a note name would otherwise
/// return most of the vault.
const MAX_MENTIONS: usize = 200;

/// Lines in other notes that contain the file stem of `rel` as a whole word,
/// outside frontmatter, code and links. Notes an `excluded` pattern names are
/// left out here: removed from the result they would still use up the limit.
pub fn unlinked_mentions(root: &Path, rel: &str, excluded: &[String]) -> Vec<SearchHit> {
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
        if source == rel || is_excluded(&source, excluded) {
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
    // Folded in one go: most notes do not hold the name at all.
    if needle.is_empty() || !fold(content).contains(needle) {
        return Vec::new();
    }
    let body = crate::parse::skip_frontmatter(content);
    let above = content[..content.len() - body.len()].matches('\n').count();
    let mut code = fenced_blocks(body, false).into_iter().peekable();
    let mut out = Vec::new();
    let mut at = 0;
    for (idx, line) in body.split_inclusive('\n').enumerate() {
        let start = at;
        at += line.len();
        while code.next_if(|block| block.end <= start).is_some() {}
        if code.peek().is_some_and(|block| block.start <= start) {
            continue;
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if contains_word(&fold(&plain_text(line)), needle) {
            out.push((above + idx + 1, line));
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
    use super::{mention_lines, unlinked_mentions, MAX_MENTIONS};

    #[test]
    fn excluded_notes_do_not_use_up_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("Archive")).unwrap();
        for i in 0..=MAX_MENTIONS {
            std::fs::write(dir.path().join(format!("Archive/{i}.md")), "ideas").unwrap();
        }
        std::fs::write(dir.path().join("Plan.md"), "ideas").unwrap();
        let hits = unlinked_mentions(dir.path(), "Ideas.md", &["Archive".into()]);
        let paths: Vec<&str> = hits.iter().map(|h| h.rel_path.as_str()).collect();
        assert_eq!(paths, ["Plan.md"]);
    }

    #[test]
    fn a_fence_inside_a_longer_or_indented_one_is_still_code() {
        let md = "````\n```\nideas\n```\nideas\n````\n- x\n  ```\n  ideas\n  ```\nideas\n";
        let lines: Vec<usize> = mention_lines(md, "ideas").iter().map(|l| l.0).collect();
        assert_eq!(lines, [11]);
    }

    #[test]
    fn finds_whole_words_outside_links_code_and_frontmatter() {
        let md = "---\ntitle: Ideas\n---\nmy ideas here\n[[Ideas]] and `ideas` [ideas](x.md)\nideasX\n```\nideas\n```\nIDEAS.";
        let lines: Vec<usize> = mention_lines(md, "ideas").iter().map(|l| l.0).collect();
        assert_eq!(lines, [4, 10]);
    }
}
