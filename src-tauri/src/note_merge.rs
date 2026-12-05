//! Note Composer "merge": append several notes into one target note.
//!
//! - Body: each source's body goes under a `## <source name>` heading, in the
//!   order given, after the target's own body.
//! - Frontmatter: a source key the target lacks is copied verbatim; a key both
//!   define keeps the TARGET's value, except when both values are lists, which
//!   are unioned (target order first, new source items appended).
//! - After the merged target is written, each source is deleted through
//!   `fsio::delete_at` (honoring the vault's delete mode) and links pointing at
//!   it are retargeted to the target via `metadata::rewrite_links`.
//!
//! Non-transactional by nature (CLAUDE.md "structured partial-success"): the
//! target write is the only hard failure; per-source delete/rewrite failures
//! are reported in [`MergeReport`] so the UI can tell the truth.

use std::collections::HashSet;
use std::path::Path;

use serde::Serialize;

use crate::{fsio, metadata, VaultError};

/// Per-source outcome.
#[derive(Debug, Default, Clone, Serialize, PartialEq)]
pub struct MergeSourceResult {
    pub source: String,
    pub merged: bool,
    pub deleted: bool,
    pub links_rewritten: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Whole-merge outcome.
#[derive(Debug, Default, Clone, Serialize, PartialEq)]
pub struct MergeReport {
    pub target: String,
    pub created: bool,
    pub sources: Vec<MergeSourceResult>,
    /// Files whose links were rewritten (for echo suppression + reindex).
    #[serde(skip)]
    pub touched: Vec<String>,
}

// ── Frontmatter model (line-preserving) ──────────────────

/// One top-level frontmatter entry: its key (None for leading comments/blank
/// lines) and the raw lines (first line + continuation lines).
#[derive(Debug, Clone)]
struct FmEntry {
    key: Option<String>,
    lines: Vec<String>,
}

/// Split `text` into (frontmatter lines, body). Mirrors the fence rule used by
/// `bases::frontmatter_set`: leading whitespace skipped, a line that is
/// exactly `---` opens and closes. An unclosed fence is treated as body.
fn split_frontmatter(text: &str) -> (Option<Vec<String>>, String) {
    let trimmed = text.trim_start();
    let lines: Vec<&str> = trimmed.lines().collect();
    if lines.first().map(|l| l.trim_end()) != Some("---") {
        return (None, text.to_owned());
    }
    let Some(close) = lines.iter().skip(1).position(|l| l.trim_end() == "---") else {
        return (None, text.to_owned());
    };
    let fm = lines[1..=close].iter().map(|s| (*s).to_owned()).collect();
    let body = lines[close + 2..].join("\n");
    (Some(fm), body)
}

fn is_continuation(line: &str) -> bool {
    !line.is_empty() && (line.starts_with([' ', '\t']) || line == "-" || line.starts_with("- "))
}

fn top_key(line: &str) -> Option<String> {
    if line.starts_with([' ', '\t', '-', '#']) {
        return None;
    }
    let (k, _) = line.split_once(':')?;
    let k = k.trim().trim_matches(['"', '\'']);
    (!k.is_empty()).then(|| k.to_owned())
}

fn parse_entries(lines: &[String]) -> Vec<FmEntry> {
    let mut out: Vec<FmEntry> = Vec::new();
    for l in lines {
        if let Some(k) = top_key(l) {
            out.push(FmEntry {
                key: Some(k),
                lines: vec![l.clone()],
            });
        } else if is_continuation(l) && out.last().is_some_and(|e| e.key.is_some()) {
            out.last_mut().unwrap().lines.push(l.clone());
        } else {
            out.push(FmEntry {
                key: None,
                lines: vec![l.clone()],
            });
        }
    }
    out
}

/// The list items of an entry, if its value is a list (flow `[a, b]` or a
/// block `- a` sequence). `None` for scalars/maps.
fn list_items(e: &FmEntry) -> Option<(bool, Vec<String>)> {
    let first = e.lines.first()?;
    let (_, v) = first.split_once(':')?;
    let v = v.trim();
    if v.starts_with('[') && v.ends_with(']') {
        let inner = &v[1..v.len() - 1];
        let items = inner
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        return Some((true, items));
    }
    if !v.is_empty() || e.lines.len() < 2 {
        return None;
    }
    let mut items = Vec::new();
    for l in &e.lines[1..] {
        let t = l.trim_start();
        let item = t.strip_prefix("- ").or_else(|| (t == "-").then_some(""))?;
        items.push(item.trim().to_owned());
    }
    Some((false, items))
}

fn render_list(key_line: &str, flow: bool, items: &[String]) -> Vec<String> {
    let key = key_line.split_once(':').map(|(k, _)| k).unwrap_or(key_line);
    if flow {
        vec![format!("{key}: [{}]", items.join(", "))]
    } else {
        let mut v = vec![format!("{key}:")];
        v.extend(items.iter().map(|i| format!("  - {i}")));
        v
    }
}

/// Merge source frontmatter entries into the target's (target wins, lists union).
fn merge_entries(target: &mut Vec<FmEntry>, source: &[FmEntry]) {
    for se in source {
        let Some(k) = &se.key else { continue };
        match target.iter_mut().find(|te| te.key.as_ref() == Some(k)) {
            None => target.push(se.clone()),
            Some(te) => {
                if let (Some((flow, mut t_items)), Some((_, s_items))) =
                    (list_items(te), list_items(se))
                {
                    let seen: HashSet<String> = t_items.iter().cloned().collect();
                    let before = t_items.len();
                    for i in s_items {
                        if !seen.contains(&i) && !t_items.contains(&i) {
                            t_items.push(i);
                        }
                    }
                    if t_items.len() != before {
                        te.lines = render_list(&te.lines[0], flow, &t_items);
                    }
                }
            }
        }
    }
}

/// Display heading for a source: its file stem.
fn heading_for(rel: &str) -> String {
    Path::new(rel)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| rel.to_owned())
}

/// Pure text merge: `target` text plus `(source_rel, source_text)` pairs.
pub fn merge_text(target: &str, sources: &[(String, String)]) -> String {
    let (t_fm, t_body) = split_frontmatter(target);
    let mut entries = t_fm.as_deref().map(parse_entries).unwrap_or_default();
    let mut body = t_body.trim_end().to_owned();
    for (rel, text) in sources {
        let (s_fm, s_body) = split_frontmatter(text);
        if let Some(fm) = s_fm {
            merge_entries(&mut entries, &parse_entries(&fm));
        }
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str(&format!("## {}\n\n{}", heading_for(rel), s_body.trim()));
    }
    body.push('\n');
    if entries.is_empty() {
        return body;
    }
    let mut out = String::from("---\n");
    for e in &entries {
        for l in &e.lines {
            out.push_str(l);
            out.push('\n');
        }
    }
    out.push_str("---\n");
    out.push_str(&body);
    out
}

/// Merge `sources` into `target` inside `root`. With `create_target`, the target
/// must not exist yet and is created. Run this inside the mutation worker.
pub fn merge_notes_at(
    root: &Path,
    sources: &[String],
    target: &str,
    create_target: bool,
    delete_mode: &str,
) -> Result<MergeReport, VaultError> {
    let is_md = |p: &str| p.to_ascii_lowercase().ends_with(".md");
    if !is_md(target) {
        return Err(VaultError::InvalidPath(
            "merge target must be a .md note".into(),
        ));
    }
    if !matches!(delete_mode, "trash" | "system" | "permanent") {
        return Err(VaultError::InvalidPath(format!(
            "unknown delete mode: {delete_mode}"
        )));
    }
    let mut report = MergeReport {
        target: target.to_owned(),
        created: create_target,
        ..Default::default()
    };
    let mut seen = HashSet::new();
    let mut texts: Vec<(String, String)> = Vec::new();
    for s in sources {
        let mut r = MergeSourceResult {
            source: s.clone(),
            ..Default::default()
        };
        if !is_md(s) || s == target || !seen.insert(s.clone()) {
            r.error = Some("skipped: not a distinct .md note".into());
            report.sources.push(r);
            continue;
        }
        match fsio::read_file_at(root, s) {
            Ok(t) => {
                texts.push((s.clone(), t));
                r.merged = true;
            }
            Err(e) => r.error = Some(format!("read failed: {e:?}")),
        }
        report.sources.push(r);
    }
    if texts.is_empty() {
        return Err(VaultError::InvalidPath("no readable notes to merge".into()));
    }
    let base = if create_target {
        fsio::create_note_at(root, target, "", None)?;
        String::new()
    } else {
        fsio::read_file_at(root, target)?
    };
    let merged = merge_text(&base, &texts);
    fsio::write_file_at(root, target, &merged, None)?;

    // Target holds every merged source now; deleting/retargeting is best-effort.
    for r in report.sources.iter_mut().filter(|r| r.merged) {
        if let Err(e) = fsio::delete_at(root, &r.source, delete_mode) {
            r.error = Some(format!("delete failed: {e:?}"));
            continue;
        }
        r.deleted = true;
        match metadata::rewrite_links(root, &r.source, target) {
            Ok(rep) => {
                r.links_rewritten = rep.links_touched;
                report.touched.extend(rep.touched_files);
            }
            Err(e) => r.error = Some(format!("link rewrite failed: {e:?}")),
        }
    }
    report.touched.sort();
    report.touched.dedup();
    Ok(report)
}
