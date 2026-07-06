//! Core search matching and execution engine.

use serde::{Deserialize, Serialize};
use std::path::Path;

use super::query::ParsedQuery;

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
}

/// Search `root` vault using the given [`ParsedQuery`], returning ranked hits.
///
/// Each `.md` file is scored; non-`.md` files are included only for
/// path/file filter matches (no content scan).
///
/// Ranking: hits from structured operators (tag, section, property) rank above
/// bare-term hits. Within a tier, order is stable (filesystem walk order).
pub fn search_vault(root: &Path, query: &ParsedQuery) -> Vec<SearchHit> {
    // Collect all markdown file paths under root (skip hidden).
    let md_paths: Vec<std::path::PathBuf> = collect_md_files(root);

    // Sequential scan — each file returns 0..N hits.
    let mut hits: Vec<SearchHit> = md_paths
        .iter()
        .flat_map(|abs_path| {
            let rel_path = match abs_path.strip_prefix(root) {
                Ok(r) => r.to_string_lossy().replace('\\', "/"),
                Err(_) => return vec![],
            };
            scan_file(abs_path, &rel_path, query)
        })
        .collect();

    // Stable sort: structured-operator hits first, then content hits.
    hits.sort_by_key(|h| {
        let is_content = h.matched_operator == "content";
        usize::from(is_content)
    });

    hits
}

/// Walk root, collect .md file paths, skip hidden segments.
pub(crate) fn collect_md_files(root: &Path) -> Vec<std::path::PathBuf> {
    use walkdir::WalkDir;
    WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || e.file_name()
                    .to_str()
                    .map(|s| !s.starts_with('.'))
                    .unwrap_or(false)
        })
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_type().is_file()
                && e.path()
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(|x| x.eq_ignore_ascii_case("md"))
                    .unwrap_or(false)
        })
        .map(|e| e.path().to_path_buf())
        .collect()
}

/// Every non-hidden file under `root` as a vault-relative forward-slashed path
/// (all extensions, not just `.md`). Wikilink/embed resolution passes this to
/// `resolve_target` so `![[image.png]]` and `[[MyCanvas]]` resolve against
/// attachments and canvases — Obsidian resolves links against the whole vault,
/// not only notes. Kept separate from `collect_md_files` (the link-graph and
/// search surface stay `.md`-only).
pub(crate) fn collect_all_files(root: &Path) -> Vec<String> {
    use walkdir::WalkDir;
    WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || e.file_name()
                    .to_str()
                    .map(|s| !s.starts_with('.'))
                    .unwrap_or(false)
        })
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            e.path()
                .strip_prefix(root)
                .ok()
                .map(|r| r.to_string_lossy().replace('\\', "/"))
        })
        .collect()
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

/// Scan one file against the query; return all hits.
fn scan_file(abs_path: &Path, rel_path: &str, query: &ParsedQuery) -> Vec<SearchHit> {
    // ── Path/file filter (short-circuit before reading) ──────────────
    if let Some(ref path_filter) = query.path {
        if !rel_path
            .to_lowercase()
            .contains(&path_filter.to_lowercase())
        {
            return vec![];
        }
    }
    if let Some(ref file_filter) = query.file {
        let basename = abs_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !basename
            .to_lowercase()
            .contains(&file_filter.to_lowercase())
        {
            return vec![];
        }
    }

    // ── Read file ────────────────────────────────────────────────────
    let content = match std::fs::read_to_string(abs_path) {
        Ok(c) => c,
        Err(_) => return vec![],
    };

    let mut hits: Vec<SearchHit> = Vec::new();

    // ── Frontmatter property matching ────────────────────────────────
    if !query.properties.is_empty() {
        let fm = extract_frontmatter(&content);
        for pred in &query.properties {
            let matched = match fm.as_ref() {
                Some(fm_map) => match fm_map.get(&pred.key) {
                    Some(val) => match &pred.value {
                        None => true, // key exists
                        Some(expected) => val.to_lowercase() == expected.to_lowercase(),
                    },
                    None => false,
                },
                None => false,
            };
            if matched {
                hits.push(SearchHit {
                    rel_path: rel_path.to_owned(),
                    line_no: 0,
                    snippet: format!("[{}] match in frontmatter", pred.key),
                    matched_operator: "property".to_owned(),
                });
            } else {
                // Property predicate not met: this file is excluded entirely.
                return vec![];
            }
        }
    }

    // ── Tag matching ─────────────────────────────────────────────────
    if let Some(ref tag_filter) = query.tag {
        let meta = crate::parse::extract(&content);
        let tag_lower = tag_filter.to_lowercase();
        if !meta.tags.iter().any(|t| t.to_lowercase() == tag_lower) {
            return vec![];
        }
        // Find the line that has the tag for the snippet.
        let tag_with_hash = format!("#{}", tag_filter);
        if let Some((ln, line_text)) = content
            .lines()
            .enumerate()
            .find(|(_, l)| l.to_lowercase().contains(&tag_with_hash.to_lowercase()))
        {
            hits.push(SearchHit {
                rel_path: rel_path.to_owned(),
                line_no: ln + 1,
                snippet: line_text.trim().to_owned(),
                matched_operator: "tag".to_owned(),
            });
        } else {
            hits.push(SearchHit {
                rel_path: rel_path.to_owned(),
                line_no: 0,
                snippet: format!("#{}", tag_filter),
                matched_operator: "tag".to_owned(),
            });
        }
    }

    // ── Content / line / section matching ────────────────────────────
    if !query.terms.is_empty() || query.line.is_some() || query.section.is_some() {
        let lines: Vec<&str> = content.lines().collect();
        // Track current section heading.
        let mut current_section: Option<String> = None;
        let section_filter = query.section.as_ref().map(|s| s.to_lowercase());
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
                    .map(|s| s.to_lowercase().contains(sf.as_str()))
                    .unwrap_or(false);
                if !in_section {
                    continue;
                }
            }

            // ── term content match ────────────────────────────────────
            if !query.terms.is_empty() {
                let line_lower = line_text.to_lowercase();
                if query.terms.iter().all(|t| line_lower.contains(t.as_str())) {
                    hits.push(SearchHit {
                        rel_path: rel_path.to_owned(),
                        line_no,
                        snippet: line_text.trim().to_owned(),
                        matched_operator: "content".to_owned(),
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
                });
            }
        }
    }

    // If only path:/file: operators were used (no other operators or terms),
    // emit a file-level hit so the result appears.
    let has_content_operators = !query.terms.is_empty()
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
        });
    }

    hits
}

/// Extract leading `---`-fenced frontmatter and parse the simple top-level
/// `key: value` subset — enough for the `[key]` / `[key:value]` search
/// operators and the metadata cache. Nested maps and list values are ignored.
/// Hand-rolled to avoid the unmaintained `serde_yaml` crate; the property
/// operators only ever do string key-exists / key-equals checks, so the full
/// YAML model is overkill.
pub(crate) fn extract_frontmatter(
    content: &str,
) -> Option<std::collections::HashMap<String, String>> {
    let body = content.trim_start();
    let mut lines = body.lines();
    if lines.next()? != "---" {
        return None;
    }
    let mut block = String::new();
    let mut closed = false;
    for line in lines {
        if line == "---" {
            closed = true;
            break;
        }
        block.push_str(line);
        block.push('\n');
    }
    if !closed {
        return None;
    }

    let mut map = std::collections::HashMap::new();
    for line in block.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('-') {
            continue; // blank, comment, or list item
        }
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        // Strip one layer of surrounding quotes if present.
        let val = val.trim().trim_matches('"').trim_matches('\'').trim();
        map.insert(key.to_owned(), val.to_owned());
    }
    Some(map)
}

#[cfg(test)]
mod heading_tests {
    use super::is_atx_heading;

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
}
