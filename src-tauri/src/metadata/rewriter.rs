use std::path::Path;

use super::link_text::{rewrite_targets, LinkTarget};
use crate::fsio::{atomic_replace, collect_canvas_files, collect_md_files, MAX_TEXT_FILE_SIZE};
use crate::VaultError;
use jasper_core::link_path::is_relative;
use jasper_core::link_resolver::{basename, norm, LinkIndex};
use jasper_core::vault_io::collect_all_files;

/// Result of a [`rewrite_links`] pass.
#[derive(Debug, Clone, PartialEq)]
pub struct RewriteReport {
    /// Number of links rewritten across the vault.
    pub links_touched: usize,
    /// Vault-relative paths of every file whose content was actually
    /// rewritten (used to suppress watcher echoes and reindex the metadata
    /// cache). Collected here, during the same pass that rewrites the
    /// content, rather than re-scanned afterwards — a post-hoc rescan for
    /// the old stem would always come back empty since the content has
    /// already been rewritten to the new stem by the time it runs.
    pub touched_files: Vec<String>,
    /// Vault-relative paths that had links to rewrite but could not be
    /// written. The other files were still updated.
    pub failed_files: Vec<String>,
}

impl RewriteReport {
    fn add(&mut self, rel: String, done: Update) {
        match done {
            Update::Unchanged => {}
            Update::Done(count) => {
                self.links_touched += count;
                self.touched_files.push(rel);
            }
            // Keep going: stopping here would leave more links stale and lose
            // the record of what was already rewritten.
            Update::Failed => self.failed_files.push(rel),
        }
    }

    /// User-facing summary of a partial failure, or `None` if all writes landed.
    pub fn failure_message(&self) -> Option<String> {
        (!self.failed_files.is_empty())
            .then(|| format!("link rewrite failed for: {}", self.failed_files.join(", ")))
    }
}

/// Errors from the rewrite pass (currently only IO, surfaced via [`VaultError`]).
#[derive(Debug)]
pub enum RewriteError {
    Io(String),
}

/// Update links across the vault after a rename or a move, which must already be
/// on disk. Every link keeps opening the file it opened before, in the form it
/// was written in (#6b), whether `[[Note]]`, `[[Note.md]]`, `[[Folder/Note]]`,
/// `[[../Folder/Note]]` or `[text](../Folder/Note.md)`, with aliases, `#heading`,
/// `^block` and embeds preserved. That includes the links a moved note holds
/// itself. A link that still opens its file is left alone.
///
/// Whether a link means the renamed file is asked of the resolver every other
/// part of the app uses, never read off the link's text.
/// Skips code spans/fences via the shared scanner.
///
/// Notes over [`MAX_TEXT_FILE_SIZE`] are skipped whole and their links left
/// as written: the file is never read, let alone rewritten. This matches the
/// metadata index and `rename_tag_in_vault`, which never see an oversized
/// note's links or tags either.
pub fn rewrite_links(
    root: &Path,
    old_rel: &str,
    new_rel: &str,
) -> Result<RewriteReport, RewriteError> {
    rewrite(root, old_rel, new_rel, true)
}

/// [`rewrite_links`] after the note `source` was merged into `target`, a note of
/// its own all along: links to `source` lead to `target`, and nothing has moved.
pub(crate) fn retarget_links(
    root: &Path,
    source: &str,
    target: &str,
) -> Result<RewriteReport, RewriteError> {
    rewrite(root, source, target, false)
}

fn rewrite(
    root: &Path,
    old_rel: &str,
    new_rel: &str,
    moved: bool,
) -> Result<RewriteReport, RewriteError> {
    let mut report = RewriteReport {
        links_touched: 0,
        touched_files: Vec::new(),
        failed_files: Vec::new(),
    };
    let is_note = has_md_ext(old_rel);
    if old_rel.is_empty() || (is_note && stem_of(old_rel).is_empty()) {
        return Ok(report);
    }
    let md_files = collect_md_files(root);
    // The rename is already on disk, which tells an attachment from a folder.
    let is_file = is_note || root.join(new_rel).is_file();

    // What links meant before the rename and what they mean now. Text alone
    // is not enough: `[[Note]]` may name another note called Note, and the new
    // name may already be taken by one that is closer to the vault root.
    // Every file counts: a moved note may link to an attachment. A caller that
    // has not moved the folder yet gets the same answer.
    let old_prefix = format!("{old_rel}/");
    let new_prefix = format!("{new_rel}/");
    let mut now: Vec<String> = collect_all_files(root)
        .into_iter()
        .map(|rel| match rel.strip_prefix(&old_prefix) {
            Some(rest) => format!("{new_rel}/{rest}"),
            None => rel,
        })
        .collect();
    let mut before: Vec<String> = now
        .iter()
        .filter(|rel| !moved || *rel != new_rel)
        .map(|rel| match rel.strip_prefix(&new_prefix) {
            Some(rest) => format!("{old_rel}/{rest}"),
            None => rel.clone(),
        })
        .collect();
    if is_file {
        before.push(old_rel.to_owned());
        if !now.iter().any(|rel| rel == new_rel) {
            now.push(new_rel.to_owned());
        }
    }
    let rename = Rename {
        old_rel,
        old_rel_l: old_rel.to_lowercase(),
        new_rel,
        is_file,
        moved,
        before: LinkIndex::new(&before),
        now: LinkIndex::new(&now),
        old_name: norm(basename(old_rel)),
        old_stem: norm(stem_of(old_rel)),
        same_stem: stem_of(old_rel) == stem_of(new_rel),
    };

    for abs in md_files {
        let Some(rel) = rel_to(root, &abs) else {
            continue;
        };
        let (from, to) = rename.places_of(&rel);
        let done = update_file(&abs, |text| {
            let (new, count) = rewrite_targets(text, |link| rename.update(link, &from, &to));
            (count > 0).then_some((new, count))
        });
        report.add(rel, done);
    }
    for abs in collect_canvas_files(root) {
        let Some(rel) = rel_to(root, &abs) else {
            continue;
        };
        let (from, to) = rename.places_of(&rel);
        let done = update_file(&abs, |text| rename.update_canvas(text, &from, &to));
        report.add(rel, done);
    }
    Ok(report)
}

/// One rename, and what links meant on both sides of it.
struct Rename<'a> {
    old_rel: &'a str,
    old_rel_l: String,
    new_rel: &'a str,
    /// A file, not a folder.
    is_file: bool,
    /// `new_rel` is `old_rel` in a new place, not another note (a merge).
    moved: bool,
    before: LinkIndex<'a>,
    now: LinkIndex<'a>,
    old_name: String,
    old_stem: String,
    same_stem: bool,
}

impl Rename<'_> {
    /// Where the note now found at `rel` was before, and where it is now.
    fn places_of(&self, rel: &str) -> (String, String) {
        let inside = |dir: &str| rel.strip_prefix(dir).filter(|rest| rest.starts_with('/'));
        if self.moved && self.is_file && rel == self.new_rel {
            return (self.old_rel.to_owned(), rel.to_owned());
        }
        if !self.is_file {
            if let Some(rest) = inside(self.new_rel) {
                return (format!("{}{rest}", self.old_rel), rel.to_owned());
            }
            if let Some(rest) = inside(self.old_rel) {
                return (rel.to_owned(), format!("{}{rest}", self.new_rel));
            }
        }
        (rel.to_owned(), rel.to_owned())
    }

    /// Where the vault path `rel` is now, `None` when the rename left it alone.
    fn follow(&self, rel: &str) -> Option<String> {
        if rel.to_lowercase() == self.old_rel_l {
            return Some(self.new_rel.to_owned());
        }
        strip_prefix_ci(rel, self.old_rel, &self.old_rel_l)
            .map(|rest| format!("{}{rest}", self.new_rel))
    }

    /// The new path for a link of a note that was at `from` and is at `to`.
    fn update(&self, link: &LinkTarget, from: &str, to: &str) -> Option<String> {
        if self.is_file && from == to {
            // Every form that can name the file ends in its name or its stem.
            // Looked up first: the resolver scans all paths for a link that
            // resolves to nothing.
            let name = norm(basename(link.path));
            if name != self.old_name && name != self.old_stem {
                return None;
            }
        }
        let Some(hit) = link.resolve(&self.before, from) else {
            // An unresolved link into a renamed folder follows it too.
            let broken_path = !self.is_file && !is_relative(link.path);
            return broken_path.then(|| self.follow(link.path)).flatten();
        };
        let followed = self.follow(&hit);
        // A link may be right as written, but not under a name that is gone.
        let renamed = self.is_file && followed.is_some() && !self.same_stem;
        let want = followed.unwrap_or_else(|| hit.clone());
        if !renamed && link.resolve(&self.now, to).as_ref() == Some(&want) {
            return None;
        }
        let new = link.lead_to(&self.now, (&hit, from), (&want, to));
        (new != link.path).then_some(new)
    }

    /// `text` of a `.canvas` with its file paths and text cards updated.
    fn update_canvas(&self, text: &str, from: &str, to: &str) -> Option<(String, usize)> {
        let mut doc = serde_json::from_str::<serde_json::Value>(text).ok()?;
        let mut count = 0;
        for node in doc.get_mut("nodes")?.as_array_mut()? {
            let key = match node.get("type").and_then(|v| v.as_str()) {
                Some("file") => "file",
                Some("group") => "background",
                Some("text") => "text",
                _ => continue,
            };
            let Some(old) = node.get(key).and_then(|v| v.as_str()) else {
                continue;
            };
            let (new, n) = if key == "text" {
                rewrite_targets(old, |link| self.update(link, from, to))
            } else {
                self.follow(old).map_or((String::new(), 0), |new| (new, 1))
            };
            if n > 0 {
                node[key] = serde_json::Value::String(new);
                count += n;
            }
        }
        if count == 0 {
            return None;
        }
        Some((serde_json::to_string_pretty(&doc).ok()?, count))
    }
}

/// What became of one file in a rewrite pass.
#[derive(Debug, PartialEq)]
pub(super) enum Update {
    Unchanged,
    Done(usize),
    Failed,
}

/// Rewrite the file `abs` with `change`, which returns the new text and its
/// number of changed links. When another program saves the file in between, its
/// text is read again and changed once more, never written over.
pub(super) fn update_file(
    abs: &Path,
    mut change: impl FnMut(&str) -> Option<(String, usize)>,
) -> Update {
    for _ in 0..2 {
        // Stat before read: an uncapped read over every note in the vault is an
        // OOM vector (`.md` files in a synced folder can be huge).
        if std::fs::metadata(abs).map_or(true, |md| md.len() > MAX_TEXT_FILE_SIZE) {
            return Update::Unchanged;
        }
        let Ok(text) = std::fs::read_to_string(abs) else {
            return Update::Unchanged;
        };
        let Some((new, count)) = change(&text) else {
            return Update::Unchanged;
        };
        match atomic_replace(abs, &new, &text) {
            Ok(()) => return Update::Done(count),
            Err(VaultError::Changed) => {}
            Err(_) => break,
        }
    }
    Update::Failed
}

fn rel_to(root: &Path, abs: &Path) -> Option<String> {
    let rel = abs.strip_prefix(root).ok()?;
    Some(rel.to_string_lossy().replace('\\', "/"))
}

/// Vault-wide link rewriter, skipping any `skip_rels` vault-relative paths.
/// `decide(link, rel)` gets a link and the note it stands in, and returns
/// `Some(new_path)` to rewrite it.
pub(crate) fn rewrite_links_matcher(
    root: &Path,
    skip_rels: &[&str],
    decide: impl Fn(&LinkTarget, &str) -> Option<String>,
) -> RewriteReport {
    let mut report = RewriteReport {
        links_touched: 0,
        touched_files: Vec::new(),
        failed_files: Vec::new(),
    };
    for abs in collect_md_files(root) {
        let Some(rel) = rel_to(root, &abs) else {
            continue;
        };
        if skip_rels.contains(&rel.as_str()) {
            continue;
        }
        let done = update_file(&abs, |text| {
            let (new, count) = rewrite_targets(text, |link| decide(link, &rel));
            (count > 0).then_some((new, count))
        });
        report.add(rel, done);
    }
    report
}

/// Whether `rel` names a markdown file (case-insensitive `.md` extension).
fn has_md_ext(rel: &str) -> bool {
    Path::new(rel)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("md"))
        .unwrap_or(false)
}

fn stem_of(rel: &str) -> &str {
    Path::new(rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
}

/// The part of `path` from the `/` after folder `dir` on, ignoring case.
/// Compares the original bytes' own prefix: lowercasing can change a string's
/// length, so an offset found in the lowercase text can split a character.
fn strip_prefix_ci<'a>(path: &'a str, dir: &str, dir_l: &str) -> Option<&'a str> {
    let head = path.get(..dir.len())?;
    let rest = &path[dir.len()..];
    (!dir.is_empty() && rest.starts_with('/') && head.to_lowercase() == dir_l).then_some(rest)
}

/// Rewrite every `[[old_stem…]]` in `text`, for the unit tests of the scanner,
/// suffix and case behaviour. Renames go through [`rewrite_links`].
#[cfg(test)]
pub(crate) fn rewrite_text(text: &str, old_stem: &str, new_stem: &str) -> (String, usize) {
    // Unicode lowercase on BOTH sides so a non-ASCII stem matches a non-ASCII
    // link, as in the resolver.
    let old_lower = old_stem.to_lowercase();
    rewrite_targets(text, |link| {
        (link.path.to_lowercase() == old_lower).then(|| new_stem.to_string())
    })
}
