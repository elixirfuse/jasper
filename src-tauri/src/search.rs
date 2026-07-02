//! Full-text vault search with structured operators.
//!
//! Query syntax (all combinable in one query string):
//!   `path:Folder`     — file's vault-relative path contains "Folder"
//!   `file:name`       — file basename contains "name"
//!   `tag:#foo`        — file contains the tag "foo" (# optional)
//!   `line:42`         — match only line 42
//!   `section:Heading` — match only lines under that heading
//!   `[key]`           — frontmatter YAML key exists (any truthy value)
//!   `[key:value]`     — frontmatter key equals value (string comparison)
//!   bare terms        — matched as case-insensitive substrings in content

use serde::{Deserialize, Serialize};
use std::path::Path;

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

/// Parsed representation of a search query.
#[derive(Debug, Default, PartialEq)]
pub struct ParsedQuery {
    /// Plain content terms (case-insensitive substring match).
    pub terms: Vec<String>,
    /// path: operator — vault-relative path must contain this substring.
    pub path: Option<String>,
    /// file: operator — file basename must contain this substring.
    pub file: Option<String>,
    /// tag: operator — file must contain this tag (without #).
    pub tag: Option<String>,
    /// line: operator — match only this 1-based line number.
    pub line: Option<usize>,
    /// section: operator — restrict matches to lines under this heading.
    pub section: Option<String>,
    /// [key] or [key:value] frontmatter property predicates.
    pub properties: Vec<PropertyPredicate>,
}

/// A [key] or [key:value] frontmatter predicate.
#[derive(Debug, PartialEq)]
pub struct PropertyPredicate {
    pub key: String,
    /// None means "key must exist"; Some(v) means "key must equal v".
    pub value: Option<String>,
}

/// Parse a raw query string into a [`ParsedQuery`].
///
/// Tokens are whitespace-split. Quoted strings (double-quotes) are preserved
/// as a single term/value. Operator tokens have the form `op:value` or `[key]`/`[key:value]`.
pub fn parse_query(raw: &str) -> ParsedQuery {
    let mut q = ParsedQuery::default();
    // Tokenize: respect double-quoted spans.
    let tokens = tokenize(raw);
    for tok in tokens {
        if tok.starts_with('[') && tok.ends_with(']') {
            // [key] or [key:value]
            let inner = &tok[1..tok.len() - 1];
            if let Some(colon) = inner.find(':') {
                q.properties.push(PropertyPredicate {
                    key: inner[..colon].trim().to_lowercase(),
                    value: Some(inner[colon + 1..].trim().to_owned()),
                });
            } else {
                q.properties.push(PropertyPredicate {
                    key: inner.trim().to_lowercase(),
                    value: None,
                });
            }
        } else if let Some(rest) = tok.strip_prefix("path:") {
            q.path = Some(rest.to_owned());
        } else if let Some(rest) = tok.strip_prefix("file:") {
            q.file = Some(rest.to_owned());
        } else if let Some(rest) = tok.strip_prefix("tag:") {
            // strip leading # if provided
            let tag = rest.strip_prefix('#').unwrap_or(rest);
            q.tag = Some(tag.to_owned());
        } else if let Some(rest) = tok.strip_prefix("line:") {
            if let Ok(n) = rest.parse::<usize>() {
                q.line = Some(n);
            }
        } else if let Some(rest) = tok.strip_prefix("section:") {
            q.section = Some(rest.to_owned());
        } else if !tok.is_empty() {
            q.terms.push(tok.to_lowercase());
        }
    }
    q
}

/// Split `s` into whitespace-separated tokens, respecting double-quoted spans.
fn tokenize(s: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in s.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                // Don't include the quote char itself.
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(current.clone());
                    current.clear();
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Search `root` vault using the given [`ParsedQuery`], returning ranked hits.
///
/// Each `.md` file is scored; non-`.md` files are included only for
/// path/file filter matches (no content scan).
//
// Sequential scan — vault search is I/O-bound over local files and fast enough
// for typical vaults. Re-add rayon (`.par_iter()`) only if a real large vault
// measures slow.
//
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

        for (idx, line_text) in lines.iter().enumerate() {
            let line_no = idx + 1; // 1-based

            // Update section tracker.
            if line_text.starts_with('#') {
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
    let after = body.strip_prefix("---")?;
    let end = after.find("\n---")?;
    let block = &after[..end];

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
