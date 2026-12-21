use std::path::Path;

use super::resolver::strip_link_suffix;
use crate::fsio::atomic_write;
use crate::fsio::collect_canvas_files;
use crate::fsio::collect_md_files;
use crate::fsio::MAX_TEXT_FILE_SIZE;
use crate::parse::scanner::{scan, Span};
use jasper_core::link_resolver::LinkIndex;

/// Result of a [`rewrite_links`] pass.
#[derive(Debug, Clone, PartialEq)]
pub struct RewriteReport {
    /// Number of `[[wikilinks]]` rewritten across the vault.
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

/// Rewrite `[[…]]`-style wikilinks across the vault after a rename, matching
/// Obsidian's behaviour (#6b):
///
/// - **File rename** (`Folder/Note.md` → `Folder/Renamed.md`): rewrite both the
///   stem-form link `[[Note]]` → `[[Renamed]]` AND the path-form link
///   `[[Folder/Note]]` → `[[Folder/Renamed]]` (with aliases / `#heading` /
///   `^block` / `![[embed]]` preserved).
/// - **Folder rename** (`Folder` → `Archive`): rewrite the folder prefix of
///   path-form links, `[[Folder/Note]]` → `[[Archive/Note]]`, without touching a
///   stem-form `[[Folder]]` that happens to name a *note*.
///
/// Skips code spans/fences via the shared scanner. Matching is
/// case-insensitive, matching [`resolve_target`](super::resolver::resolve_target).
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
    // A markdown file carries the `.md` extension; a folder does not. That tells
    // a file rename (stem + path-form) apart from a folder rename (prefix-form).
    // Maps a link's bare target to its replacement (or `None` to leave it).
    type Matcher<'a> = Box<dyn Fn(&str) -> Option<String> + 'a>;
    let empty = RewriteReport {
        links_touched: 0,
        touched_files: Vec::new(),
        failed_files: Vec::new(),
    };
    let old_stem = stem_of(old_rel);
    if old_rel.is_empty() || (has_md_ext(old_rel) && old_stem.is_empty()) {
        return Ok(empty);
    }
    let md_files = collect_md_files(root);

    // What links meant before the rename and what they mean now. Text alone
    // is not enough: `[[Note]]` may name another note called Note, and the new
    // name may already be taken by one that is closer to the vault root.
    let mut now: Vec<String> = md_files
        .iter()
        .chain(&collect_canvas_files(root))
        .filter_map(|abs| abs.strip_prefix(root).ok())
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .collect();
    let new_prefix = format!("{new_rel}/");
    let mut before: Vec<String> = now
        .iter()
        .filter(|rel| *rel != new_rel)
        .map(|rel| match rel.strip_prefix(&new_prefix) {
            Some(rest) => format!("{old_rel}/{rest}"),
            None => rel.clone(),
        })
        .collect();
    if has_md_ext(old_rel) {
        before.push(old_rel.to_owned());
        if !now.iter().any(|rel| rel == new_rel) {
            now.push(new_rel.to_owned());
        }
    }
    let before = LinkIndex::new(&before);
    let now = LinkIndex::new(&now);
    let old_rel_l = old_rel.to_lowercase();

    let matcher: Matcher = if has_md_ext(old_rel) {
        let new_stem = stem_of(new_rel);
        let old_stem_l = old_stem.to_lowercase();
        // Path-form links carry no extension: `[[Folder/Note]]` resolves to
        // `Folder/Note.md`, so compare against the rel path minus `.md`.
        let old_path_l = strip_md_ext(old_rel).to_lowercase();
        let new_path = strip_md_ext(new_rel);
        Box::new(move |bare| {
            let bl = bare.to_lowercase();
            let by_stem = bl == old_stem_l;
            if !by_stem && bl != old_path_l {
                return None;
            }
            if before.resolve(bare)?.to_lowercase() != old_rel_l {
                return None;
            }
            if !by_stem {
                return Some(new_path.to_owned());
            }
            if now.resolve(new_stem).as_deref() != Some(new_rel) {
                return Some(new_path.to_owned());
            }
            // A move keeps the name, so the link is still right as written.
            (new_stem != old_stem).then(|| new_stem.to_owned())
        })
    } else {
        // Folder rename: rewrite path-form links under the `old_rel/` prefix.
        let prefix_l = format!("{old_rel_l}/");
        Box::new(move |bare| {
            let rest = strip_prefix_ci(bare, old_rel, &old_rel_l)?;
            // An unresolved link into the folder follows it too.
            match before.resolve(bare) {
                Some(hit) if !hit.to_lowercase().starts_with(&prefix_l) => None,
                _ => Some(format!("{new_rel}{rest}")),
            }
        })
    };
    let matcher = |bare: &str| matcher(bare).filter(|new| new != bare);

    let mut links_touched = 0usize;
    let mut touched_files = Vec::new();
    let mut failed_files = Vec::new();
    for abs in md_files {
        // Stat before read — an uncapped `read_to_string` over every note in
        // the vault is an OOM vector (`.md` files in a synced folder can be
        // huge). An unreadable file is skipped by the read below anyway.
        match std::fs::metadata(&abs) {
            Ok(md) if md.len() > MAX_TEXT_FILE_SIZE => continue,
            Ok(_) => {}
            Err(_) => continue,
        }
        let content = match std::fs::read_to_string(&abs) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let (rewritten, count) = rewrite_text_with(&content, matcher);
        if count == 0 {
            continue;
        }
        let Ok(rel) = abs.strip_prefix(root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        // Keep going: stopping here would leave more links stale and lose the
        // record of what was already rewritten.
        if atomic_write(&abs, &rewritten).is_err() {
            failed_files.push(rel);
            continue;
        }
        links_touched += count;
        touched_files.push(rel);
    }
    rewrite_canvas_files(
        root,
        old_rel,
        new_rel,
        &matcher,
        &mut links_touched,
        &mut touched_files,
        &mut failed_files,
    );
    Ok(RewriteReport {
        links_touched,
        touched_files,
        failed_files,
    })
}

fn rewrite_canvas_files(
    root: &Path,
    old_rel: &str,
    new_rel: &str,
    matcher: &dyn Fn(&str) -> Option<String>,
    links_touched: &mut usize,
    touched_files: &mut Vec<String>,
    failed_files: &mut Vec<String>,
) {
    let old_rel_l = old_rel.to_lowercase();
    let rewrite_path = |p: &str| -> Option<String> {
        if p.to_lowercase() == old_rel_l {
            return Some(new_rel.to_string());
        }
        strip_prefix_ci(p, old_rel, &old_rel_l).map(|rest| format!("{new_rel}{rest}"))
    };

    for abs in collect_canvas_files(root) {
        match std::fs::metadata(&abs) {
            Ok(md) if md.len() > MAX_TEXT_FILE_SIZE => continue,
            Ok(_) => {}
            Err(_) => continue,
        }
        let Ok(content) = std::fs::read_to_string(&abs) else {
            continue;
        };
        let Ok(mut doc) = serde_json::from_str::<serde_json::Value>(&content) else {
            continue;
        };
        let Some(nodes) = doc.get_mut("nodes").and_then(|v| v.as_array_mut()) else {
            continue;
        };
        let mut file_count = 0usize;
        for node in nodes {
            let Some(kind) = node.get("type").and_then(|v| v.as_str()).map(str::to_owned) else {
                continue;
            };
            match kind.as_str() {
                "file" => {
                    if let Some(next) = node
                        .get("file")
                        .and_then(|v| v.as_str())
                        .and_then(&rewrite_path)
                    {
                        node["file"] = serde_json::Value::String(next);
                        file_count += 1;
                    }
                }
                "group" => {
                    if let Some(next) = node
                        .get("background")
                        .and_then(|v| v.as_str())
                        .and_then(&rewrite_path)
                    {
                        node["background"] = serde_json::Value::String(next);
                        file_count += 1;
                    }
                }
                "text" => {
                    if let Some(txt) = node.get("text").and_then(|v| v.as_str()) {
                        let (rewritten, n) = rewrite_text_with(txt, matcher);
                        if n > 0 {
                            node["text"] = serde_json::Value::String(rewritten);
                            file_count += n;
                        }
                    }
                }
                _ => {}
            }
        }
        if file_count == 0 {
            continue;
        }
        let Ok(out) = serde_json::to_string_pretty(&doc) else {
            continue;
        };
        let Ok(rel) = abs.strip_prefix(root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if atomic_write(&abs, &out).is_err() {
            failed_files.push(rel);
            continue;
        }
        *links_touched += file_count;
        touched_files.push(rel);
    }
}

/// Vault-wide subpath-aware wikilink rewriter, skipping any `skip_rels`
/// vault-relative paths. `decide(bare, suffix)` receives the bare target and
/// its `#heading`/`^block` suffix and returns `Some(new_bare)` to rewrite.
pub(crate) fn rewrite_links_matcher(
    root: &Path,
    skip_rels: &[&str],
    decide: impl Fn(&str, &str) -> Option<String>,
) -> RewriteReport {
    let mut links_touched = 0usize;
    let mut touched_files = Vec::new();
    let mut failed_files = Vec::new();
    for abs in collect_md_files(root) {
        let rel = match abs.strip_prefix(root) {
            Ok(r) => r.to_string_lossy().replace('\\', "/"),
            Err(_) => continue,
        };
        if skip_rels.contains(&rel.as_str()) {
            continue;
        }
        if std::fs::metadata(&abs).map_or(true, |md| md.len() > MAX_TEXT_FILE_SIZE) {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&abs) else {
            continue;
        };
        let mut out = String::with_capacity(content.len());
        let mut count = 0usize;
        scan(&content, |span| match span {
            Span::Text(t) => out.push_str(t),
            Span::Tag { .. } => {}
            Span::Link(link) => {
                let (target, rest) = match link.inner.find('|') {
                    Some(pipe) => (&link.inner[..pipe], &link.inner[pipe..]),
                    None => (link.inner, ""),
                };
                let bare = strip_link_suffix(target);
                let sub = suffix_after_bare(target, bare);
                if let Some(new_bare) = decide(bare, sub) {
                    let opener = if link.is_embed { "![[" } else { "[[" };
                    out.push_str(opener);
                    out.push_str(&new_bare);
                    out.push_str(sub);
                    out.push_str(rest);
                    out.push_str("]]");
                    count += 1;
                } else {
                    out.push_str(&content[link.range]);
                }
            }
        });
        if count == 0 {
            continue;
        }
        if atomic_write(&abs, &out).is_ok() {
            links_touched += count;
            touched_files.push(rel);
        } else {
            failed_files.push(rel);
        }
    }
    RewriteReport {
        links_touched,
        touched_files,
        failed_files,
    }
}

/// Whether `rel` names a markdown file (case-insensitive `.md` extension).
fn has_md_ext(rel: &str) -> bool {
    Path::new(rel)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("md"))
        .unwrap_or(false)
}

/// `rel` with a trailing case-insensitive `.md` removed (the path-form a
/// wikilink uses: `Folder/Note.md` → `Folder/Note`).
fn strip_md_ext(rel: &str) -> &str {
    // `get`: three bytes from the end need not be a character boundary.
    let cut = rel.len().saturating_sub(3);
    match rel.get(cut..) {
        Some(ext) if ext.eq_ignore_ascii_case(".md") => &rel[..cut],
        _ => rel,
    }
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

/// Rewrite `[[old…]]` / `![[old…]]` → new stem in `text`, preserving
/// aliases/headings/blocks/embeds. Code (inline + fenced) is skipped via the
/// shared [`scanner`](crate::parse::scanner). Returns the new text and the
/// count touched.
/// Stem-only rewrite helper. Production renames go through [`rewrite_links`]
/// (which builds a richer file/folder matcher); this thin wrapper is retained
/// for the focused unit tests of the scanner/suffix/case behaviour.
#[cfg(test)]
pub(crate) fn rewrite_text(text: &str, old_stem: &str, new_stem: &str) -> (String, usize) {
    // Unicode lowercase on BOTH sides so a non-ASCII stem matches a non-ASCII
    // link (the old `eq_ignore_ascii_case` folded only 0-127, disagreeing with
    // the resolver which uses `to_lowercase`).
    let old_lower = old_stem.to_lowercase();
    rewrite_text_with(text, |bare| {
        if bare.to_lowercase() == old_lower {
            Some(new_stem.to_string())
        } else {
            None
        }
    })
}

/// Generic link rewriter: for each `[[…]]`/`![[…]]` link, `replace(bare)` (the
/// bare target with alias/#heading/^block stripped) returns `Some(new_bare)` to
/// rewrite, preserving the suffix/alias/embed marker, or `None` to leave it. The
/// code-skip is the shared [`scanner`](crate::parse::scanner). Backs both the
/// stem-form and path-form rewrites a rename needs (#6b).
pub(crate) fn rewrite_text_with(
    text: &str,
    replace: impl Fn(&str) -> Option<String>,
) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut count = 0;

    scan(text, |span| match span {
        Span::Text(t) => out.push_str(t),
        // Tags overlap Text and are already emitted through it — ignore.
        Span::Tag { .. } => {}
        Span::Link(link) => {
            // Split alias (`|…`); keep `rest` (with its leading `|`) verbatim.
            let (target, rest) = match link.inner.find('|') {
                Some(pipe) => (&link.inner[..pipe], &link.inner[pipe..]),
                None => (link.inner, ""),
            };
            let bare = strip_link_suffix(target);
            if let Some(new_bare) = replace(bare) {
                let opener = if link.is_embed { "![[" } else { "[[" };
                out.push_str(opener);
                out.push_str(&new_bare);
                out.push_str(suffix_after_bare(target, bare));
                out.push_str(rest);
                out.push_str("]]");
                count += 1;
            } else {
                // Unchanged link: emit its exact source (brackets included).
                out.push_str(&text[link.range]);
            }
        }
    });

    (out, count)
}

/// The `#heading` / `^block` suffix that follows the bare stem inside a link
/// target. `bare` is a subslice of `target` (returned by `strip_link_suffix`,
/// which trims), so its byte offset within `target` is exact — recovering the
/// suffix as the tail after it. The old code used `&target[bare.len()..]`,
/// which was wrong whenever `bare` did not start at offset 0 (e.g. leading
/// whitespace: `[[ Old#sec]]` sliced mid-token into garbage).
fn suffix_after_bare<'a>(target: &'a str, bare: &'a str) -> &'a str {
    let offset = bare.as_ptr() as usize - target.as_ptr() as usize;
    &target[offset + bare.len()..]
}
