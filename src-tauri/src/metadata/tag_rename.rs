//! Vault-wide tag rename / move / nest (Obsidian 1.16 parity).
//!
//! `#from` and nested `#from/...` become `#to` / `#to/...` in note bodies (via
//! the shared [`scanner`](crate::parse::scanner)'s `Span::Tag`, so code spans,
//! fences and `[[links]]` are never touched) and in frontmatter `tags:`/`tag:`
//! (see [`super::tag_rename_fm`]). Matching is case-insensitive and whole-
//! segment: `#from` never rewrites `#fromage`.

use std::ops::Range;
use std::path::Path;

use serde::Serialize;

use super::tag_rename_fm::rewrite_frontmatter_tags;
use crate::fsio::{atomic_write, collect_md_files, MAX_TEXT_FILE_SIZE};
use crate::parse::scanner::{scan, Span};
use crate::parse::skip_frontmatter;
use crate::VaultError;

/// Default ceiling on files one rename may touch. A bigger change is reported
/// as `truncated` rather than silently rewriting an unbounded set.
pub const MAX_TAG_RENAME_FILES: usize = 5000;

/// Knobs for [`rename_tag_in_vault`].
#[derive(Debug, Clone)]
pub struct TagRenameOptions {
    /// Compute the report without writing anything.
    pub dry_run: bool,
    /// Vault-relative paths to leave untouched (e.g. open tabs with unsaved
    /// edits); matching files are reported in `skipped`.
    pub skip: Vec<String>,
    /// Hard cap on files changed; see [`MAX_TAG_RENAME_FILES`].
    pub max_files: usize,
}

impl Default for TagRenameOptions {
    fn default() -> Self {
        Self {
            dry_run: false,
            skip: Vec::new(),
            max_files: MAX_TAG_RENAME_FILES,
        }
    }
}

/// One file the pass could not rewrite.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TagRenameFileError {
    pub path: String,
    pub error: String,
}

/// Structured (possibly partial) result. Writes are per-file and not
/// transactional, so a mid-pass IO failure lands in `errors` while the files
/// already rewritten stay listed in `files`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TagRenameReport {
    pub from: String,
    pub to: String,
    pub dry_run: bool,
    /// Files rewritten (or that would be, on a dry run).
    pub files: Vec<String>,
    /// Tag occurrences rewritten across `files`.
    pub occurrences: usize,
    /// Files that matched but were skipped per [`TagRenameOptions::skip`].
    pub skipped: Vec<String>,
    pub errors: Vec<TagRenameFileError>,
    /// `true` when `max_files` stopped the pass early.
    pub truncated: bool,
}

/// Validate a tag name (leading `#` optional) and return it without the `#`.
/// Mirrors the scanner's tag grammar: letters/digits/`-`/`_`/`/`, at least
/// one non-digit, and (for nesting) no empty `/` segment.
pub fn validate_tag_name(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    let t = t.strip_prefix('#').unwrap_or(t);
    if t.is_empty() {
        return Err("tag is empty".into());
    }
    if let Some(c) = t
        .chars()
        .find(|c| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '/')))
    {
        return Err(format!("tag contains an invalid character: {c:?}"));
    }
    if !t.chars().any(|c| c.is_alphabetic() || c == '-' || c == '_') {
        return Err("tag cannot be purely numeric".into());
    }
    if t.split('/').any(str::is_empty) {
        return Err("tag has an empty nested segment".into());
    }
    Ok(t.to_owned())
}

/// Maps an existing tag name to its renamed form (or `None` to leave it).
pub(crate) struct TagMapper {
    from_lower: Vec<String>,
    to: String,
}

impl TagMapper {
    pub(crate) fn new(from: &str, to: &str) -> Self {
        Self {
            from_lower: from.split('/').map(str::to_lowercase).collect(),
            to: to.to_owned(),
        }
    }

    /// Whole-segment, case-insensitive prefix match: `from` → `to`,
    /// `from/x/y` → `to/x/y`. Segment comparison (not byte prefix) keeps
    /// `fromage` unmatched and is safe for non-ASCII case folding.
    pub(crate) fn map(&self, name: &str) -> Option<String> {
        let segs: Vec<&str> = name.split('/').collect();
        if segs.len() < self.from_lower.len() {
            return None;
        }
        let matches = segs
            .iter()
            .zip(&self.from_lower)
            .all(|(a, b)| a.to_lowercase() == *b);
        if !matches {
            return None;
        }
        let rest = &segs[self.from_lower.len()..];
        let new = if rest.is_empty() {
            self.to.clone()
        } else {
            format!("{}/{}", self.to, rest.join("/"))
        };
        (new != name).then_some(new)
    }
}

/// Is the `#` at `hash` inside a URL-ish token (`http://x/#frag`)? The
/// scanner's word-boundary check already rejects `x.com#frag`; a `/` before
/// the `#` still passes it, so a rename additionally refuses to touch any
/// token containing `://` (never rewrite a link target).
fn in_url(s: &str, hash: usize) -> bool {
    let start = s[..hash]
        .char_indices()
        .rfind(|(_, c)| c.is_whitespace() || matches!(c, '(' | '<'))
        .map_or(0, |(p, c)| p + c.len_utf8());
    s[start..hash].contains("://")
}

/// Rewrite body `#tags` (frontmatter must already be excluded by the caller).
pub(crate) fn rewrite_body_tags(body: &str, m: &TagMapper) -> (String, usize) {
    let mut reps: Vec<(Range<usize>, String)> = Vec::new();
    scan(body, |span| {
        if let Span::Tag { name, range } = span {
            if in_url(body, range.start) {
                return;
            }
            if let Some(new) = m.map(name) {
                // Replace the name only; the `#` stays.
                reps.push((range.start + 1..range.end, new));
            }
        }
    });
    if reps.is_empty() {
        return (body.to_owned(), 0);
    }
    let mut out = String::with_capacity(body.len() + 16);
    let mut last = 0;
    for (r, new) in &reps {
        out.push_str(&body[last..r.start]);
        out.push_str(new);
        last = r.end;
    }
    out.push_str(&body[last..]);
    (out, reps.len())
}

/// Rewrite every matching tag in a whole note (frontmatter + body).
pub(crate) fn rewrite_tags_in_text(content: &str, m: &TagMapper) -> (String, usize) {
    let body = skip_frontmatter(content);
    let fm_len = content.len() - body.len();
    let (fm_new, fm_n) = if fm_len > 0 {
        rewrite_frontmatter_tags(&content[..fm_len], m)
    } else {
        (String::new(), 0)
    };
    let (body_new, body_n) = rewrite_body_tags(body, m);
    if fm_n + body_n == 0 {
        return (content.to_owned(), 0);
    }
    (fm_new + &body_new, fm_n + body_n)
}

/// Rename tag `from` → `to` across every `.md` file under `root`.
///
/// Files over [`MAX_TEXT_FILE_SIZE`] are skipped, matching the metadata
/// index (which never sees their tags either). Invalid tag names are a hard
/// `InvalidPath` error before anything is read.
pub fn rename_tag_in_vault(
    root: &Path,
    from: &str,
    to: &str,
    opts: &TagRenameOptions,
) -> Result<TagRenameReport, VaultError> {
    let from =
        validate_tag_name(from).map_err(|e| VaultError::InvalidPath(format!("from: {e}")))?;
    let to = validate_tag_name(to).map_err(|e| VaultError::InvalidPath(format!("to: {e}")))?;
    let mapper = TagMapper::new(&from, &to);
    let mut report = TagRenameReport {
        from: from.clone(),
        to: to.clone(),
        dry_run: opts.dry_run,
        files: Vec::new(),
        occurrences: 0,
        skipped: Vec::new(),
        errors: Vec::new(),
        truncated: false,
    };
    if from == to {
        return Ok(report);
    }
    for abs in collect_md_files(root) {
        let rel = match abs.strip_prefix(root) {
            Ok(r) => r.to_string_lossy().replace('\\', "/"),
            Err(_) => continue,
        };
        match std::fs::metadata(&abs) {
            Ok(md) if md.len() > MAX_TEXT_FILE_SIZE => continue,
            Ok(_) => {}
            Err(e) => {
                report.errors.push(file_err(&rel, e));
                continue;
            }
        }
        let content = match std::fs::read_to_string(&abs) {
            Ok(c) => c,
            Err(e) => {
                report.errors.push(file_err(&rel, e));
                continue;
            }
        };
        let (rewritten, count) = rewrite_tags_in_text(&content, &mapper);
        if count == 0 {
            continue;
        }
        if opts.skip.iter().any(|s| s == &rel) {
            report.skipped.push(rel);
            continue;
        }
        if report.files.len() >= opts.max_files {
            report.truncated = true;
            break;
        }
        if !opts.dry_run {
            if let Err(e) = atomic_write(&abs, &rewritten) {
                report.errors.push(file_err(&rel, e));
                continue;
            }
        }
        report.occurrences += count;
        report.files.push(rel);
    }
    Ok(report)
}

fn file_err(rel: &str, e: impl std::fmt::Display) -> TagRenameFileError {
    TagRenameFileError {
        path: rel.to_owned(),
        error: e.to_string(),
    }
}
