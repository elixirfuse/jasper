//! Core search matching and execution engine.

use serde::{Deserialize, Serialize};
use std::path::Path;

use super::query::ParsedQuery;
// `collect_md_files` (vault walk) and `extract_frontmatter` (markdown parsing)
// live in their proper lower layers now, so metadata no longer imports from
// search; search imports them for its own use.
use super::rank::score_file;
use crate::fsio::collect_md_files;
use crate::parse::{extract_frontmatter, frontmatter_tags};
use crate::unicode_fold::fold;

/// A single search result hit.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchHit {
    /// Vault-relative forward-slashed path.
    pub rel_path: String,
    /// 1-based line number of the match (0 = file-level match, e.g. tag/frontmatter).
    pub line_no: usize,
    /// A short snippet of the matching line (trimmed).
    pub snippet: String,
    /// Which operator(s) caused this hit (comma-separated label).
    pub matched_operator: String,
    /// Relevance of the hit's FILE (see `rank.rs`); every hit of one file
    /// carries the same value. Results arrive pre-sorted by it.
    #[serde(default)]
    pub score: u32,
    /// File mtime, ms since the Unix epoch (0 if unknown). Lets the UI offer
    /// "modified time" sorting without a second stat round trip.
    #[serde(default)]
    pub mtime: u64,
}

/// Search `root` vault using the given [`ParsedQuery`], returning ranked hits.
///
/// Each `.md` file is scanned; its hits are grouped and the groups ordered by
/// relevance (`rank::score_file`, highest first; ties keep filesystem walk
/// order). Lines within a file stay in document order.
pub fn search_vault(root: &Path, query: &ParsedQuery) -> Vec<SearchHit> {
    // Collect all markdown file paths under root (skip hidden).
    let md_paths: Vec<std::path::PathBuf> = collect_md_files(root);
    let folded_terms: Vec<String> = query.terms.iter().map(|t| fold(t)).collect();

    let mut groups: Vec<(u32, Vec<SearchHit>)> = md_paths
        .iter()
        .filter_map(|abs_path| {
            let rel_path = abs_path
                .strip_prefix(root)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/");
            let mut hits = scan_file(abs_path, &rel_path, query);
            if hits.is_empty() {
                return None;
            }
            let score = score_file(&rel_path, &hits, &folded_terms);
            for h in &mut hits {
                h.score = score;
            }
            Some((score, hits))
        })
        .collect();

    // Stable: equal scores keep walk order.
    groups.sort_by_key(|g| std::cmp::Reverse(g.0));
    groups.into_iter().flat_map(|(_, hits)| hits).collect()
}

/// File mtime in ms since the Unix epoch, 0 when unavailable.
fn mtime_ms(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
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

/// Read a vault-relative file's text only when it is a regular file within
/// `max_bytes`. Bounds memory usage and avoids FIFO deadlocks in search.
pub(super) fn read_capped_text(path: &Path, max_bytes: u64) -> Option<String> {
    match jasper_core::vault_io::read_regular_string_capped(path, max_bytes, "search") {
        Ok(s) => Some(s),
        Err(crate::VaultError::NotFound) => None,
        Err(e) => {
            eprintln!("[search] skipping {}: {e}", path.display());
            None
        }
    }
}

/// Scan one file against the query; return all hits.
fn scan_file(abs_path: &Path, rel_path: &str, query: &ParsedQuery) -> Vec<SearchHit> {
    // ── Path/file filter (short-circuit before reading) ──────────────
    if let Some(ref path_filter) = query.path {
        if !fold(rel_path).contains(&fold(path_filter)) {
            return vec![];
        }
    }
    if let Some(ref file_filter) = query.file {
        let basename = abs_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !fold(basename).contains(&fold(file_filter)) {
            return vec![];
        }
    }

    // ── Read file ────────────────────────────────────────────────────
    let Some(content) = read_capped_text(abs_path, crate::fsio::MAX_TEXT_FILE_SIZE) else {
        return vec![];
    };

    let mut hits: Vec<SearchHit> = Vec::new();

    // ── Frontmatter property matching ────────────────────────────────
    if !query.properties.is_empty() {
        let fm = extract_frontmatter(&content);
        for pred in &query.properties {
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
                hits.push(SearchHit {
                    rel_path: rel_path.to_owned(),
                    line_no: 0,
                    snippet: format!("[{}] match in frontmatter", pred.key),
                    matched_operator: "property".to_owned(),
                    score: 0,
                    mtime: 0,
                });
            } else {
                // Property predicate not met: this file is excluded entirely.
                return vec![];
            }
        }
    }

    // ── Tag matching ─────────────────────────────────────────────────
    if let Some(ref tag_filter) = query.tag {
        let wanted = fold(tag_filter);
        // `work` also finds the nested `work/x`, not `workshop`.
        let is_match = |tag: &String| {
            fold(tag)
                .strip_prefix(&wanted)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        let in_body = crate::parse::extract(&content).tags.iter().any(is_match);
        if !in_body && !frontmatter_tags(&content).iter().any(is_match) {
            return vec![];
        }
        // Find the line that has the tag for the snippet. A tag that is only
        // in the frontmatter is on no line and gives a file-level hit.
        if let Some((ln, line_text)) = content
            .lines()
            .enumerate()
            .filter(|_| in_body)
            .find(|(_, l)| crate::parse::extract(l).tags.iter().any(is_match))
        {
            hits.push(SearchHit {
                rel_path: rel_path.to_owned(),
                line_no: ln + 1,
                snippet: line_text.trim().to_owned(),
                matched_operator: "tag".to_owned(),
                score: 0,
                mtime: 0,
            });
        } else {
            hits.push(SearchHit {
                rel_path: rel_path.to_owned(),
                line_no: 0,
                snippet: format!("#{}", tag_filter),
                matched_operator: "tag".to_owned(),
                score: 0,
                mtime: 0,
            });
        }
    }

    // ── Content / line / section matching ────────────────────────────
    let has_text = !query.terms.is_empty() || !query.regexes.is_empty();
    if has_text || query.line.is_some() || query.section.is_some() {
        let lines: Vec<&str> = content.lines().collect();
        // Track current section heading.
        let mut current_section: Option<String> = None;
        let section_filter = query.section.as_ref().map(|s| fold(s));
        // #20: track fenced code so a `# comment` inside a code block isn't
        // mistaken for a section heading. (Term matching still runs inside code
        // blocks — searching code content is intentional, matching Obsidian.)
        let mut in_fence = false;

        for (idx, line_text) in lines.iter().enumerate() {
            let line_no = idx + 1; // 1-based

            let ls = line_text.trim_start();
            if ls.starts_with("```") || ls.starts_with("~~~") {
                in_fence = !in_fence;
            }

            // Update section tracker. #20: an ATX heading is 1-6 `#` followed by
            // a space (or line end); `#tag notes` is NOT a heading.
            if !in_fence && is_atx_heading(line_text) {
                let heading = line_text.trim_start_matches('#').trim().to_owned();
                current_section = Some(heading);
            }

            // ── line: filter ─────────────────────────────────────────
            if let Some(target_line) = query.line {
                if line_no != target_line {
                    continue;
                }
            }

            // ── section: filter ──────────────────────────────────────
            if let Some(ref sf) = section_filter {
                let in_section = current_section
                    .as_ref()
                    .map(|s| fold(s).contains(sf.as_str()))
                    .unwrap_or(false);
                if !in_section {
                    continue;
                }
            }

            // ── term content match ────────────────────────────────────
            if has_text {
                // Accent/case-folded on both sides: `cafe` finds `Café`,
                // `lodz` finds `Łódź`, `strasse` finds `Straße`.
                let line_lower = fold(line_text);
                let lower = line_text.to_lowercase();
                if query
                    .terms
                    .iter()
                    .all(|t| line_lower.contains(fold(t).as_str()))
                    // A blown step budget counts as no match.
                    && query
                        .regexes
                        .iter()
                        .all(|re| re.is_match(&lower).unwrap_or(false))
                {
                    hits.push(SearchHit {
                        rel_path: rel_path.to_owned(),
                        line_no,
                        snippet: line_text.trim().to_owned(),
                        matched_operator: "content".to_owned(),
                        score: 0,
                        mtime: 0,
                    });
                }
            } else if query.line.is_some() || query.section.is_some() {
                // line: or section: without terms: emit the line as a match.
                hits.push(SearchHit {
                    rel_path: rel_path.to_owned(),
                    line_no,
                    snippet: line_text.trim().to_owned(),
                    matched_operator: if query.line.is_some() {
                        "line"
                    } else {
                        "section"
                    }
                    .to_owned(),
                    score: 0,
                    mtime: 0,
                });
            }
        }
    }

    // If only path:/file: operators were used (no other operators or terms),
    // emit a file-level hit so the result appears.
    let has_content_operators = has_text
        || query.line.is_some()
        || query.section.is_some()
        || query.tag.is_some()
        || !query.properties.is_empty();
    if !has_content_operators && hits.is_empty() && (query.path.is_some() || query.file.is_some()) {
        hits.push(SearchHit {
            rel_path: rel_path.to_owned(),
            line_no: 0,
            snippet: String::new(),
            matched_operator: if query.file.is_some() { "file" } else { "path" }.to_owned(),
            score: 0,
            mtime: 0,
        });
    }

    // Bare terms that all occur in the file NAME count as a match even when no
    // single line holds them (Obsidian matches file names too). Skipped under
    // line:/section: since those scope the match to specific lines.
    if !query.terms.is_empty()
        && query.regexes.is_empty()
        && query.line.is_none()
        && query.section.is_none()
        && !hits.iter().any(|h| h.matched_operator == "content")
    {
        let base = abs_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let stem = fold(base.strip_suffix(".md").unwrap_or(base));
        if query.terms.iter().all(|t| stem.contains(fold(t).as_str())) {
            hits.push(SearchHit {
                rel_path: rel_path.to_owned(),
                line_no: 0,
                snippet: String::new(),
                matched_operator: "file".to_owned(),
                score: 0,
                mtime: 0,
            });
        }
    }

    // Operators combine: a tag or property hit does not stand in for the words,
    // regex, line or section the query also asks for.
    if (has_text || query.line.is_some() || query.section.is_some())
        && !hits.iter().any(|h| {
            matches!(
                h.matched_operator.as_str(),
                "content" | "line" | "section" | "file"
            )
        })
    {
        return vec![];
    }

    if !hits.is_empty() {
        let mtime = mtime_ms(abs_path);
        for h in &mut hits {
            h.mtime = mtime;
        }
    }
    hits
}

#[cfg(test)]
mod heading_tests {
    use super::{is_atx_heading, read_capped_text};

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
    fn read_capped_text_skips_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        let small = dir.path().join("small.md");
        let large = dir.path().join("large.md");
        std::fs::write(&small, "hello").unwrap();
        std::fs::write(&large, "0123456789abcdef").unwrap();

        assert_eq!(read_capped_text(&small, 10).as_deref(), Some("hello"));
        assert_eq!(read_capped_text(&large, 10), None);
    }
}
