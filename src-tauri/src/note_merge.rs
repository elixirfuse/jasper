//! Note Composer "merge": append several notes into one target note.
//!
//! - Body: each source's body goes under a `## <source name>` heading, in the
//!   order given, after the target's own body.
//! - Frontmatter: a source key the target lacks is copied verbatim; a key both
//!   define keeps the TARGET's value, except when both values are lists, which
//!   are unioned (target order first, new source items appended).
//! - After the merged target is written, each source is deleted through
//!   `fsio::delete_at` (honoring the vault's delete mode) and links pointing at
//!   it are retargeted to the target via `metadata::retarget_links`; links inside
//!   a source are first rewritten to work from the target's folder.
//!
//! Non-transactional by nature (CLAUDE.md "structured partial-success"): the
//! target write is the only hard failure; per-source delete/rewrite failures
//! are reported in [`MergeReport`] so the UI can tell the truth.

use std::collections::HashSet;
use std::path::Path;

use serde::Serialize;

use jasper_core::link_resolver::LinkIndex;
use jasper_core::vault_io::collect_all_files;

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
    let text = crate::parse::strip_bom(text);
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

/// The entry an indented line goes on: the last key, across blank and comment
/// lines, which sit inside a block text or list as well as between keys.
fn open_value(entries: &[FmEntry]) -> Option<usize> {
    let at = entries.iter().rposition(|e| e.key.is_some())?;
    entries[at + 1..]
        .iter()
        .flat_map(|e| &e.lines)
        .all(|l| l.trim().is_empty() || l.starts_with('#'))
        .then_some(at)
}

fn parse_entries(lines: &[String]) -> Vec<FmEntry> {
    let mut out: Vec<FmEntry> = Vec::new();
    for l in lines {
        if let Some(k) = top_key(l) {
            out.push(FmEntry {
                key: Some(k),
                lines: vec![l.clone()],
            });
        } else if let Some(at) = open_value(&out).filter(|_| is_continuation(l)) {
            let between = out.split_off(at + 1);
            let value = &mut out[at].lines;
            value.extend(between.into_iter().flat_map(|e| e.lines));
            value.push(l.clone());
        } else {
            out.push(FmEntry {
                key: None,
                lines: vec![l.clone()],
            });
        }
    }
    out
}

/// [`split_frontmatter`] of a note that is merged INTO another. A block with
/// lines that are neither keys, comments nor blank is text between two `---`
/// rules: it stays in the body, the merge would drop it. With no key at all a
/// `#` line is a heading, not a comment.
fn split_source(text: &str) -> (Vec<FmEntry>, String) {
    if let (Some(fm), body) = split_frontmatter(text) {
        let entries = parse_entries(&fm);
        let has_keys = entries.iter().any(|e| e.key.is_some());
        let is_text = |l: &String| !(l.trim().is_empty() || has_keys && l.starts_with('#'));
        if !entries
            .iter()
            .any(|e| e.key.is_none() && e.lines.iter().any(is_text))
        {
            return (entries, body);
        }
    }
    (Vec::new(), text.to_owned())
}

/// The items between the brackets of a flow list. A comma inside quotes or a
/// nested `[]` / `{}` separates nothing. `None` when `inner` is not the whole
/// inside of one list: a quote or bracket left open, or a comment.
fn split_flow(inner: &str) -> Option<Vec<String>> {
    let mut items = vec![String::new()];
    let mut open: Vec<char> = Vec::new();
    // A quote opens a string only where a value begins (`don't` has none).
    let mut at_start = true;
    let mut prev = ' ';
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ',' && open.is_empty() {
            items.push(String::new());
            (at_start, prev) = (true, c);
            continue;
        }
        let item = items.last_mut()?;
        item.push(c);
        match c {
            '"' | '\'' if at_start => loop {
                let q = chars.next()?;
                item.push(q);
                if q == '\\' && c == '"' {
                    item.push(chars.next()?);
                } else if q == c {
                    // `''` is an escaped quote.
                    match chars.next_if(|n| c == '\'' && *n == c) {
                        Some(n) => item.push(n),
                        None => break,
                    }
                }
            },
            '[' => open.push(']'),
            '{' => open.push('}'),
            ']' | '}' if open.pop() != Some(c) => return None,
            '#' if prev.is_whitespace() => return None,
            _ => {}
        }
        at_start = match c {
            '[' | '{' | ',' => true,
            ':' => chars.peek().is_some_and(|n| n.is_whitespace()),
            _ => at_start && c.is_whitespace(),
        };
        prev = c;
    }
    open.is_empty().then(|| {
        items
            .iter()
            .map(|i| i.trim().to_owned())
            .filter(|i| !i.is_empty())
            .collect()
    })
}

/// Whether an item of a block list means the same between `[` and `]`.
fn fits_flow(item: &str) -> bool {
    !item.starts_with("- ") && split_flow(item).is_some_and(|i| i == [item])
}

/// The list items of an entry, if its value is a list (flow `[a, b]` or a
/// block `- a` sequence). `None` for scalars/maps.
fn list_items(e: &FmEntry) -> Option<(bool, Vec<String>)> {
    let first = e.lines.first()?;
    let (_, v) = first.split_once(':')?;
    let v = v.trim();
    if v.starts_with('[') && v.ends_with(']') {
        return Some((true, split_flow(&v[1..v.len() - 1])?));
    }
    if !v.is_empty() || e.lines.len() < 2 {
        return None;
    }
    let mut items = Vec::new();
    let mut indent = None;
    for l in &e.lines[1..] {
        let t = l.trim_start();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        // Deeper lines belong to a list inside the list.
        let depth = l.len() - t.len();
        if *indent.get_or_insert(depth) != depth {
            return None;
        }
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
                        // An empty `-` adds nothing, and `[a, , b]` is no YAML.
                        if !i.is_empty() && !seen.contains(&i) && !t_items.contains(&i) {
                            t_items.push(i);
                        }
                    }
                    if t_items.len() != before {
                        let flow = flow && t_items.iter().all(|i| fits_flow(i));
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

/// Without blank lines around it. The first line keeps its indentation, which
/// may make it code.
fn trim_blank_lines(text: &str) -> &str {
    let text = text.trim_end();
    let blank = &text[..text.len() - text.trim_start().len()];
    &text[blank.rfind('\n').map_or(0, |i| i + 1)..]
}

/// Pure text merge: `target` text plus `(source_rel, source_text)` pairs.
pub fn merge_text(target: &str, sources: &[(String, String)]) -> String {
    let (t_fm, t_body) = split_frontmatter(target);
    let mut entries = t_fm.as_deref().map(parse_entries).unwrap_or_default();
    let mut body = t_body.trim_end().to_owned();
    for (rel, text) in sources {
        let (s_entries, s_body) = split_source(text);
        merge_entries(&mut entries, &s_entries);
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str(&format!(
            "## {}\n\n{}",
            heading_for(rel),
            trim_blank_lines(&s_body)
        ));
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

/// Join two note bodies with Obsidian-style blank-line normalization (`\n\n`
/// unless one side is empty or already ends/starts with a blank line).
pub(crate) fn join_bodies_auto(first: &str, second: &str) -> String {
    if first.is_empty() {
        return second.to_owned();
    }
    if second.is_empty() {
        return first.to_owned();
    }
    let tail = first
        .strip_suffix("\r\n")
        .or_else(|| first.strip_suffix('\n'));
    if first.ends_with("\n\n") || second.starts_with("\n\n") || first.ends_with("\r\n\r\n") {
        format!("{first}{second}")
    } else if tail.is_some() || second.starts_with('\n') || second.starts_with("\r\n") {
        format!("{first}\n{second}")
    } else {
        format!("{first}\n\n{second}")
    }
}

/// Pure single-file merge matching Obsidian's `insertIntoFile` + frontmatter union:
/// - Frontmatter from `incoming` merges into `target` (target keys win, lists union).
/// - Bodies are concatenated without auto-inserted `## <source>` headings.
/// - When `prepend` is true, `incoming`'s body is placed before `target`'s body.
pub fn merge_single_text(target: &str, incoming: &str, prepend: bool) -> String {
    let (s_entries, s_body) = split_source(incoming);
    merge_parts(target, &s_entries, &s_body, prepend)
}

/// [`merge_single_text`] for text cut from the middle of a note: a `---` it
/// starts with is a rule, never the start of frontmatter.
pub(crate) fn merge_body_text(target: &str, body: &str, prepend: bool) -> String {
    merge_parts(target, &[], body, prepend)
}

fn merge_parts(target: &str, s_entries: &[FmEntry], s_body: &str, prepend: bool) -> String {
    let (t_fm, t_body) = split_frontmatter(target);
    let mut entries = t_fm.as_deref().map(parse_entries).unwrap_or_default();
    merge_entries(&mut entries, s_entries);
    let (first, second) = if prepend {
        (s_body.trim_matches('\n'), t_body.trim_matches('\n'))
    } else {
        (t_body.trim_matches('\n'), s_body.trim_matches('\n'))
    };
    let mut body = join_bodies_auto(first, second);
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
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

/// The target's text before a merge; a target still to be created has none.
pub(crate) fn target_text(root: &Path, target: &str, create: bool) -> Result<String, VaultError> {
    if create {
        return Ok(String::new());
    }
    fsio::read_file_at(root, target)
}

/// Write the merged target, or refuse with nothing written: over the read cap
/// the app could not open the note again, and the sources would be gone.
pub(crate) fn write_target(
    root: &Path,
    target: &str,
    merged: &str,
    create: bool,
) -> Result<(), VaultError> {
    if merged.len() as u64 > fsio::MAX_TEXT_FILE_SIZE {
        return Err(VaultError::InvalidPath(format!(
            "merged note too large: {} bytes (max {})",
            merged.len(),
            fsio::MAX_TEXT_FILE_SIZE
        )));
    }
    if create {
        return fsio::create_note_at(root, target, merged, None).map(|_| ());
    }
    fsio::write_file_at(root, target, merged, None)
}

/// Optional Note Composer template application.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_composer_template_file(
    root: &Path,
    template_rel: Option<&str>,
    content: &str,
    from_rel: &str,
    target_rel: &str,
    date_format: &str,
    time_format: &str,
    local_ymd_hms: Option<(i64, u32, u32, u32, u32, u32)>,
) -> Result<String, VaultError> {
    let Some(raw_tpl) = template_rel.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(content.to_owned());
    };
    let normalized = raw_tpl.trim_start_matches('/');
    let path = if normalized.to_ascii_lowercase().ends_with(".md") {
        normalized.to_owned()
    } else {
        format!("{normalized}.md")
    };
    let tpl_text = fsio::read_file_at(root, &path)?;
    Ok(
        crate::commands::templates::engine::substitute_composer_template(
            &tpl_text,
            content,
            &heading_for(from_rel),
            &heading_for(target_rel),
            date_format,
            time_format,
            local_ymd_hms,
        ),
    )
}

/// Single-file Note Composer merge: reads `source`, optionally applies
/// `template_rel`, merges raw body + frontmatter into `target` (`append` or
/// `prepend`), deletes `source`, and rewrites vault backlinks.
#[allow(clippy::too_many_arguments)]
pub fn merge_single_note_at(
    root: &Path,
    source: &str,
    target: &str,
    create_target: bool,
    delete_mode: &str,
    prepend: bool,
    template_rel: Option<&str>,
    date_format: &str,
    time_format: &str,
    local_ymd_hms: Option<(i64, u32, u32, u32, u32, u32)>,
) -> Result<MergeReport, VaultError> {
    let is_md = |p: &str| p.to_ascii_lowercase().ends_with(".md");
    if !is_md(source) || !is_md(target) || fsio::is_same_file(root, source, target) {
        return Err(VaultError::InvalidPath(
            "source and target must be distinct .md notes".into(),
        ));
    }
    if !matches!(delete_mode, "trash" | "system" | "permanent") {
        return Err(VaultError::InvalidPath(format!(
            "unknown delete mode: {delete_mode}"
        )));
    }
    let source_text = fsio::read_file_at(root, source)?;
    let files = collect_all_files(root);
    let index = LinkIndex::new(&files);
    let source_text = metadata::rebase_links(&source_text, &index, source, target);
    let incoming = apply_composer_template_file(
        root,
        template_rel,
        &source_text,
        source,
        target,
        date_format,
        time_format,
        local_ymd_hms,
    )?;
    let base = target_text(root, target, create_target)?;
    let merged = merge_single_text(&base, &incoming, prepend);
    write_target(root, target, &merged, create_target)?;

    let mut src_res = MergeSourceResult {
        source: source.to_owned(),
        merged: true,
        ..Default::default()
    };
    let mut touched = Vec::new();
    match fsio::delete_at(root, source, delete_mode) {
        Ok(()) => {
            src_res.deleted = true;
            match metadata::retarget_links(root, source, target) {
                Ok(rep) => {
                    src_res.error = rep.failure_message();
                    src_res.links_rewritten = rep.links_touched;
                    touched.extend(rep.touched_files);
                }
                Err(e) => src_res.error = Some(format!("link rewrite failed: {e:?}")),
            }
        }
        Err(e) => src_res.error = Some(format!("delete failed: {e:?}")),
    }
    touched.sort();
    touched.dedup();
    Ok(MergeReport {
        target: target.to_owned(),
        created: create_target,
        sources: vec![src_res],
        touched,
    })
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
    let mut texts: Vec<(String, String)> = Vec::new();
    for s in sources {
        let mut r = MergeSourceResult {
            source: s.clone(),
            ..Default::default()
        };
        let repeated = texts.iter().any(|(t, _)| fsio::is_same_file(root, t, s));
        if !is_md(s) || repeated || fsio::is_same_file(root, s, target) {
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
    let files = collect_all_files(root);
    let index = LinkIndex::new(&files);
    for (source, text) in &mut texts {
        *text = metadata::rebase_links(text, &index, source, target);
    }
    let base = target_text(root, target, create_target)?;
    let merged = merge_text(&base, &texts);
    write_target(root, target, &merged, create_target)?;

    // Target holds every merged source now; deleting/retargeting is best-effort.
    for r in report.sources.iter_mut().filter(|r| r.merged) {
        if let Err(e) = fsio::delete_at(root, &r.source, delete_mode) {
            r.error = Some(format!("delete failed: {e:?}"));
            continue;
        }
        r.deleted = true;
        match metadata::retarget_links(root, &r.source, target) {
            Ok(rep) => {
                r.error = rep.failure_message();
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn merged_text_keeps_its_links_in_the_new_folder() {
        for several in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            for (rel, text) in [
                ("a/Src.md", "[d](Detail.md) [[../b/Other]] ![p](../b/p.png)"),
                ("a/Detail.md", ""),
                ("b/Detail.md", ""),
                ("b/Other.md", "[s](../a/Src.md#H)"),
                ("b/p.png", ""),
                ("b/Target.md", "[d](Detail.md)\n"),
            ] {
                fs::create_dir_all(root.join(rel).parent().unwrap()).unwrap();
                fs::write(root.join(rel), text).unwrap();
            }
            if several {
                let sources = ["a/Src.md".to_string()];
                merge_notes_at(&root, &sources, "b/Target.md", false, "permanent").unwrap();
            } else {
                merge_single_note_at(
                    &root,
                    "a/Src.md",
                    "b/Target.md",
                    false,
                    "permanent",
                    false,
                    None,
                    "",
                    "",
                    None,
                )
                .unwrap();
            }
            let text = fs::read_to_string(root.join("b/Target.md")).unwrap();
            assert!(text.starts_with("[d](Detail.md)\n"), "{text}");
            let moved = "[d](../a/Detail.md) [[../b/Other]] ![p](../b/p.png)";
            assert!(text.contains(moved), "{text}");
            let other = fs::read_to_string(root.join("b/Other.md")).unwrap();
            assert_eq!(other, "[s](Target.md#H)");
        }
    }

    #[test]
    fn merge_single_text_unions_frontmatter_and_supports_prepend() {
        let tgt = "---\ntags: [a]\n---\nTarget body\n";
        let src = "---\ntags: [a, b]\nauthor: Ada\n---\nSource body\n";
        let appended = merge_single_text(tgt, src, false);
        assert!(appended.contains("tags: [a, b]"));
        assert!(appended.contains("author: Ada"));
        assert!(appended.contains("Target body\n\nSource body\n"));
        assert!(!appended.contains("## "));

        let prepended = merge_single_text(tgt, src, true);
        assert!(prepended.contains("Source body\n\nTarget body\n"));
    }

    #[test]
    fn merge_keeps_block_text_with_blank_lines() {
        let block = "summary: |\n  one\n\n  two\n";
        let src = format!("---\n{block}tags:\n  - a\n\n  - b\n---\nS\n");
        let out = merge_single_text("---\ntags: [x]\n\ntitle: T\n---\nT\n", &src, false);
        assert!(out.contains(block), "{out}");
        assert!(out.contains("tags: [x, a, b]"), "{out}");
        assert!(out.contains("title: T"), "{out}");
    }

    /// Merging a note into itself wrote it, then deleted it as the source.
    #[test]
    fn merge_refuses_the_same_file_under_another_spelling() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        fs::write(root.join("Note.md"), "only copy").unwrap();
        fs::write(root.join("Other.md"), "other").unwrap();
        for twin in ["./Note.md", "note.md"] {
            let one = merge_single_note_at(
                &root,
                "Note.md",
                twin,
                false,
                "permanent",
                false,
                None,
                "",
                "",
                None,
            );
            assert!(one.is_err(), "{twin}");
            let many = merge_notes_at(
                &root,
                &["Note.md".into(), "Other.md".into()],
                twin,
                false,
                "permanent",
            );
            assert!(root.join("Note.md").is_file(), "{twin}: {many:?}");
            fs::write(root.join("Note.md"), "only copy").unwrap();
            fs::write(root.join("Other.md"), "other").unwrap();
        }
        let twice = ["Other.md".to_string(), "./Other.md".to_string()];
        merge_notes_at(&root, &twice, "Note.md", false, "permanent").unwrap();
        let text = fs::read_to_string(root.join("Note.md")).unwrap();
        assert_eq!(text.matches("## Other").count(), 1, "{text}");
    }

    #[test]
    fn merge_single_note_at_applies_template_and_rewrites_links() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        fs::write(root.join("Src.md"), "Src content").unwrap();
        fs::write(root.join("Dst.md"), "Dst content").unwrap();
        fs::write(root.join("Ref.md"), "See [[Src]]").unwrap();
        fs::write(
            root.join("Tpl.md"),
            "Merged from {{fromTitle}} to {{newTitle}}:\n\n{{content}}",
        )
        .unwrap();

        let rep = merge_single_note_at(
            &root,
            "Src.md",
            "Dst.md",
            false,
            "permanent",
            false,
            Some("Tpl"),
            "YYYY-MM-DD",
            "HH:mm",
            Some((2026, 12, 10, 8, 0, 0)),
        )
        .unwrap();

        assert!(!root.join("Src.md").exists());
        assert!(rep.sources[0].deleted);
        assert_eq!(rep.sources[0].links_rewritten, 1);
        let dst = fs::read_to_string(root.join("Dst.md")).unwrap();
        assert!(dst.contains("Dst content\n\nMerged from Src to Dst:\n\nSrc content"));
        assert_eq!(
            fs::read_to_string(root.join("Ref.md")).unwrap(),
            "See [[Dst]]"
        );
    }
}
