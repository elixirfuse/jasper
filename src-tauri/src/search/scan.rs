//! Match one note against a query.
//!
//! The words and regexes of a query may stand on different lines of the note,
//! and a word may also be in its file name. `section:` narrows the search to the
//! lines under a heading and `line:` to one line; the name does not count then.

use std::path::Path;

use super::engine::{read_capped_text, SearchHit};
use super::query::ParsedQuery;
use super::rank::{name_score, LineScore, OPERATOR_HIT};
use crate::parse::scanner::fenced_blocks;
use crate::parse::{extract_frontmatter, frontmatter_tags};
use crate::unicode_fold::fold;

/// Lines shown of one note.
pub(super) const MAX_LINES: usize = 20;
/// Characters shown of one line, and how many of them come before the match.
const SNIPPET_CHARS: usize = 240;
const SNIPPET_LEAD: usize = 60;

/// A query with everything that is compared folded once, not per line.
pub(super) struct Matcher<'q> {
    query: &'q ParsedQuery,
    terms: Vec<String>,
    path: Option<String>,
    file: Option<String>,
    section: Option<String>,
    tag: Option<String>,
}

/// What one note contributes to the results.
pub(super) struct NoteHits {
    pub score: u32,
    pub hits: Vec<SearchHit>,
    /// Hits in the note, those left out of `hits` included.
    pub total: usize,
}

fn hit(rel: &str, line_no: usize, snippet: String, operator: &str) -> SearchHit {
    SearchHit {
        rel_path: rel.to_owned(),
        line_no,
        snippet,
        matched_operator: operator.to_owned(),
        score: 0,
        mtime: 0,
    }
}

impl<'q> Matcher<'q> {
    pub fn new(query: &'q ParsedQuery) -> Self {
        let folded = |s: &Option<String>| s.as_deref().map(fold);
        Self {
            query,
            terms: query.terms.iter().map(|t| fold(t)).collect(),
            path: folded(&query.path),
            file: folded(&query.file),
            section: folded(&query.section),
            tag: folded(&query.tag),
        }
    }

    /// The hits of the note `rel`, `None` when it does not match.
    pub fn scan(&self, abs: &Path, rel: &str) -> Option<NoteHits> {
        // The path is known before the file is read.
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let misses = |part: &Option<String>, text: &str| {
            part.as_ref().is_some_and(|p| !fold(text).contains(p))
        };
        if misses(&self.path, rel) || misses(&self.file, name) {
            return None;
        }
        let content = read_capped_text(abs, crate::fsio::MAX_TEXT_FILE_SIZE)?;
        self.scan_text(&content, rel, name)
    }

    fn scan_text(&self, content: &str, rel: &str, name: &str) -> Option<NoteHits> {
        let query = self.query;
        let mut hits = self.filter_hits(content, rel)?;
        let mut score = name_score(rel, &self.terms);
        let mut total = hits.len();

        if !self.terms.is_empty() || !query.regexes.is_empty() {
            let text = self.text_hits(content, rel, name)?;
            score += text.score;
            total += text.total;
            hits.extend(text.hits);
        } else if query.line.is_some() || query.section.is_some() {
            let operator = if query.line.is_some() {
                "line"
            } else {
                "section"
            };
            let before = total;
            for (idx, line) in self.lines_in_scope(content) {
                total += 1;
                if total - before <= MAX_LINES {
                    hits.push(hit(rel, idx + 1, snippet(line, None), operator));
                }
            }
            if total == before {
                return None;
            }
        } else if hits.is_empty() && (query.path.is_some() || query.file.is_some()) {
            // Only path: or file:, so the note itself is the result.
            let operator = if query.file.is_some() { "file" } else { "path" };
            hits.push(hit(rel, 0, String::new(), operator));
            total = 1;
        }
        if hits.iter().any(|h| h.matched_operator != "content") {
            score += OPERATOR_HIT;
        }
        (!hits.is_empty()).then_some(NoteHits { score, hits, total })
    }

    /// Hits for `[property]` and `tag:`. `None` when the note fails one of them:
    /// operators combine, so it is out whatever else it holds.
    fn filter_hits(&self, content: &str, rel: &str) -> Option<Vec<SearchHit>> {
        let mut hits: Vec<SearchHit> = Vec::new();
        // ── Frontmatter property matching ────────────────────────────────
        if !self.query.properties.is_empty() {
            let fm = extract_frontmatter(content);
            for pred in &self.query.properties {
                // The query's key is lowercased. A note may hold both `Status` and
                // `status`; either one may match.
                let matched = fm.iter().flatten().any(|(key, val)| {
                    key.to_lowercase() == pred.key
                        && match &pred.value {
                            None => true, // key exists
                            Some(expected) => fold(val) == fold(expected),
                        }
                });
                if matched {
                    hits.push(hit(
                        rel,
                        0,
                        format!("[{}] match in frontmatter", pred.key),
                        "property",
                    ));
                } else {
                    // Property predicate not met: this file is excluded entirely.
                    return None;
                }
            }
        }

        // ── Tag matching ─────────────────────────────────────────────────
        if let (Some(tag_filter), Some(wanted)) = (&self.query.tag, &self.tag) {
            // `work` also finds the nested `work/x`, not `workshop`.
            let is_match = |tag: &String| {
                fold(tag)
                    .strip_prefix(wanted.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            };
            let in_body = crate::parse::extract(content).tags.iter().any(is_match);
            if !in_body && !frontmatter_tags(content).iter().any(is_match) {
                return None;
            }
            // Find the line that has the tag for the snippet. A tag that is only
            // in the frontmatter is on no line and gives a file-level hit.
            if let Some((ln, line_text)) = content
                .lines()
                .enumerate()
                .filter(|_| in_body)
                .find(|(_, l)| crate::parse::extract(l).tags.iter().any(is_match))
            {
                hits.push(hit(rel, ln + 1, snippet(line_text, None), "tag"));
            } else {
                hits.push(hit(rel, 0, format!("#{}", tag_filter), "tag"));
            }
        }

        Some(hits)
    }

    /// The lines `line:` and `section:` leave, with their index.
    fn lines_in_scope<'c>(&self, content: &'c str) -> impl Iterator<Item = (usize, &'c str)> {
        // A `# comment` in a code block is no heading. The text of code blocks
        // is searched on purpose, as in Obsidian.
        let code = match self.section {
            Some(_) => fenced_blocks(content, false),
            None => Vec::new(),
        };
        let mut code = code.into_iter().peekable();
        let mut in_section = self.section.is_none();
        let section = self.section.clone();
        let only = self.query.line;
        let mut at = 0;
        content
            .split_inclusive('\n')
            .enumerate()
            .filter_map(move |(idx, raw)| {
                let start = at;
                at += raw.len();
                let line = raw.strip_suffix('\n').unwrap_or(raw);
                let line = line.strip_suffix('\r').unwrap_or(line);
                if let Some(section) = &section {
                    while code.next_if(|block| block.end <= start).is_some() {}
                    let in_code = code.peek().is_some_and(|block| block.start <= start);
                    if !in_code && is_atx_heading(line) {
                        in_section = fold(line.trim_start_matches('#').trim()).contains(section);
                    }
                }
                (in_section && only.is_none_or(|n| n == idx + 1)).then_some((idx, line))
            })
    }

    /// Hits for the words and regexes, `None` unless the note has all of them.
    fn text_hits(&self, content: &str, rel: &str, name: &str) -> Option<NoteHits> {
        let query = self.query;
        let scoped = query.line.is_some() || query.section.is_some();
        let stem = fold(name.strip_suffix(".md").unwrap_or(name));
        let in_name = |term: &String| !scoped && stem.contains(term.as_str());
        // Folding keeps the line breaks, so the lines of both texts pair up.
        let folded = fold(content);
        if !self
            .terms
            .iter()
            .all(|t| in_name(t) || folded.contains(t.as_str()))
        {
            return None;
        }

        let parts = self.terms.len() + query.regexes.len();
        let mut score = LineScore::default();
        let mut full: Vec<SearchHit> = Vec::new();
        let mut total = 0;
        // Lines with some of the parts, for a note where no line has them all.
        let mut partial: Vec<(usize, &str, &str, Vec<usize>)> = Vec::new();
        let mut folded_lines = folded.lines().enumerate();
        for (idx, line) in self.lines_in_scope(content) {
            let Some((_, folded_line)) = folded_lines.find(|(i, _)| *i == idx) else {
                break;
            };
            let found = self.parts_in(line, folded_line);
            if found.len() == parts {
                total += 1;
                score.add(line, folded_line, &self.terms);
                if full.len() < MAX_LINES {
                    let text = snippet(line, self.first_term(folded_line));
                    full.push(hit(rel, idx + 1, text, "content"));
                }
                partial.clear();
            } else if total == 0 && !found.is_empty() {
                partial.push((idx, line, folded_line, found));
            }
        }
        if total > 0 {
            return Some(NoteHits {
                score: score.points(),
                hits: full,
                total,
            });
        }

        let mut missing: Vec<bool> = self.terms.iter().map(|t| !in_name(t)).collect();
        missing.resize(parts, true);
        if !missing.contains(&true) {
            return Some(NoteHits {
                score: 0,
                hits: vec![hit(rel, 0, String::new(), "file")],
                total: 1,
            });
        }
        // The fewest lines that show every part, those with the most parts first.
        partial.sort_by_key(|l| std::cmp::Reverse(l.3.len()));
        partial.retain(|(_, _, _, found)| {
            let new = found.iter().any(|&part| missing[part]);
            found.iter().for_each(|&part| missing[part] = false);
            new
        });
        if missing.contains(&true) {
            return None;
        }
        partial.sort_by_key(|l| l.0);
        let hits: Vec<SearchHit> = partial
            .iter()
            .take(MAX_LINES)
            .map(|(idx, line, folded, _)| {
                let text = snippet(line, self.first_term(folded));
                hit(rel, idx + 1, text, "content")
            })
            .collect();
        Some(NoteHits {
            score: 0,
            hits,
            total: partial.len(),
        })
    }

    /// Which words, and after them which regexes, are on this line.
    fn parts_in(&self, line: &str, folded: &str) -> Vec<usize> {
        let terms = self.terms.iter().enumerate();
        let mut found: Vec<usize> = terms
            .filter(|(_, t)| folded.contains(t.as_str()))
            .map(|(i, _)| i)
            .collect();
        if !self.query.regexes.is_empty() {
            let lower = line.to_lowercase();
            for (i, re) in self.query.regexes.iter().enumerate() {
                // A blown step budget counts as no match.
                if re.is_match(&lower).unwrap_or(false) {
                    found.push(self.terms.len() + i);
                }
            }
        }
        found
    }

    fn first_term(&self, folded: &str) -> Option<usize> {
        self.terms.iter().filter_map(|t| folded.find(t)).min()
    }
}

/// `line` as shown in the results: all of it, or the part around `at`, an offset
/// into the folded line, when it is long. A pasted page can be one line.
fn snippet(line: &str, at: Option<usize>) -> String {
    let line = line.trim_end();
    if line.len() <= SNIPPET_CHARS {
        return line.trim_start().to_owned();
    }
    // Folding changes lengths, so find the place by folding piece by piece.
    let (mut start, mut folded) = (0, 0);
    while let Some(rest) = line.get(start..).filter(|r| !r.is_empty()) {
        let end = rest.char_indices().nth(32).map_or(rest.len(), |(i, _)| i);
        folded += fold(&rest[..end]).len();
        if folded > at.unwrap_or(0) {
            break;
        }
        start += end;
    }
    let lead = line[..start].char_indices().rev().nth(SNIPPET_LEAD - 1);
    let from = lead.map_or(0, |(i, _)| i);
    let rest = &line[from..];
    let to = rest.char_indices().nth(SNIPPET_CHARS);
    let shown = rest[..to.map_or(rest.len(), |(i, _)| i)].trim();
    let before = if from > 0 { "\u{2026}" } else { "" };
    let after = if to.is_some() { "\u{2026}" } else { "" };
    format!("{before}{shown}{after}")
}

/// Is `line` an ATX heading? 1-6 leading `#` followed by a space/tab or the
/// line end. `#tag notes` (no space, 1 hash but immediately a letter) is not a
/// heading; `####### x` (7 hashes) is not either.
fn is_atx_heading(line: &str) -> bool {
    let hashes = line.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return false;
    }
    // `#` is one byte, so the char count equals the byte offset.
    matches!(line[hashes..].chars().next(), None | Some(' ') | Some('\t'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atx_heading_requires_hash_space() {
        assert!(is_atx_heading("# Title"));
        assert!(is_atx_heading("### Deep"));
        assert!(is_atx_heading("#")); // empty ATX heading
        assert!(!is_atx_heading("#tag notes"));
        assert!(!is_atx_heading("#tag"));
        assert!(!is_atx_heading("####### too many"));
        assert!(!is_atx_heading("no hash"));
    }

    #[test]
    fn a_long_line_is_cut_around_the_match() {
        assert_eq!(snippet("  short line ", Some(2)), "short line");
        // Folding shortens the accents and lengthens the ligatures before it.
        let line = format!(
            "{}needle{}",
            "\u{1ec7} \u{df} ".repeat(2000),
            " tail".repeat(500)
        );
        let at = fold(&line).find("needle");
        let cut = snippet(&line, at);
        assert!(cut.contains("needle"), "{cut}");
        assert!(cut.starts_with('\u{2026}') && cut.ends_with('\u{2026}'));
        assert!(cut.chars().count() <= SNIPPET_CHARS + 2);
        // The match at either end, and no match at all.
        assert!(snippet(&format!("needle{line}"), Some(0)).starts_with("needle"));
        let end = format!("{line} last");
        let at = fold(&end).find("last");
        assert!(snippet(&end, at).ends_with("last"));
        assert!(snippet(&line, None).starts_with('\u{1ec7}'));
    }
}
