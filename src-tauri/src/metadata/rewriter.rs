use std::path::Path;

use super::resolver::strip_link_suffix;
use crate::fsio::atomic_write;
use crate::fsio::collect_canvas_files;
use crate::fsio::collect_md_files;
use crate::fsio::MAX_TEXT_FILE_SIZE;
use crate::parse::scanner::{scan, split_alias, Span};
use jasper_core::link_resolver::{basename, norm, without_ext, LinkIndex};
use jasper_core::vault_io::collect_all_files;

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
/// - **File rename** (`Folder/Note.md` → `Folder/Renamed.md`, attachments and
///   canvases too): every link that opened the file keeps opening it, in the
///   form it was written in: `[[Note]]` → `[[Renamed]]`, `[[Note.md]]` →
///   `[[Renamed.md]]`, `[[Folder/Note]]` → `[[Folder/Renamed]]` (with aliases /
///   `#heading` / `^block` / `![[embed]]` preserved).
/// - **Folder rename** (`Folder` → `Archive`): `[[Folder/Note]]` →
///   `[[Archive/Note]]`, without touching a stem-form `[[Folder]]` that happens
///   to name a *note*, or a link that still opens the moved file.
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
    // Maps a link's bare target to its replacement (or `None` to leave it).
    type Matcher<'a> = Box<dyn Fn(&str) -> Option<String> + 'a>;
    let empty = RewriteReport {
        links_touched: 0,
        touched_files: Vec::new(),
        failed_files: Vec::new(),
    };
    let is_note = has_md_ext(old_rel);
    if old_rel.is_empty() || (is_note && stem_of(old_rel).is_empty()) {
        return Ok(empty);
    }
    let md_files = collect_md_files(root);
    // The rename is already on disk, which tells an attachment from a folder.
    let is_file = is_note || root.join(new_rel).is_file();

    // What links meant before the rename and what they mean now. Text alone
    // is not enough: `[[Note]]` may name another note called Note, and the new
    // name may already be taken by one that is closer to the vault root.
    // Notes and canvases are enough to tell for a note, as they win over other
    // files; an attachment, or a folder that may hold some, needs every file.
    let mut now: Vec<String> = if is_note {
        md_files
            .iter()
            .chain(&collect_canvas_files(root))
            .filter_map(|abs| abs.strip_prefix(root).ok())
            .map(|rel| rel.to_string_lossy().replace('\\', "/"))
            .collect()
    } else {
        // A caller that has not moved the folder yet gets the same answer.
        let old_prefix = format!("{old_rel}/");
        collect_all_files(root)
            .into_iter()
            .map(|rel| match rel.strip_prefix(&old_prefix) {
                Some(rest) => format!("{new_rel}/{rest}"),
                None => rel,
            })
            .collect()
    };
    let new_prefix = format!("{new_rel}/");
    let mut before: Vec<String> = now
        .iter()
        .filter(|rel| *rel != new_rel)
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
    let before = LinkIndex::new(&before);
    let now = LinkIndex::new(&now);
    let old_rel_l = old_rel.to_lowercase();

    let matcher: Matcher = if is_file {
        let old_name = norm(basename(old_rel));
        let old_stem = norm(stem_of(old_rel));
        let same_stem = stem_of(old_rel) == stem_of(new_rel);
        Box::new(move |bare| {
            // Every form that can name the file ends in its name or its stem.
            // Looked up first: the resolver scans all paths for a link that
            // resolves to nothing.
            let name = norm(basename(bare));
            if name != old_name && name != old_stem {
                return None;
            }
            if before.resolve(bare)?.to_lowercase() != old_rel_l {
                return None;
            }
            // A move keeps the name, so the link may be right as written.
            if same_stem && now.resolve(bare).as_deref() == Some(new_rel) {
                return None;
            }
            Some(link_to(&now, new_rel, name == old_name, bare.contains('/')))
        })
    } else {
        // Folder rename: links to any file under the `old_rel/` prefix.
        Box::new(move |bare| {
            let Some(hit) = before.resolve(bare) else {
                // An unresolved link into the folder follows it too.
                return strip_prefix_ci(bare, old_rel, &old_rel_l)
                    .map(|rest| format!("{new_rel}{rest}"));
            };
            let moved = format!("{new_rel}{}", strip_prefix_ci(&hit, old_rel, &old_rel_l)?);
            if now.resolve(bare).as_deref() == Some(&moved) {
                return None;
            }
            let with_ext = norm(basename(bare)) == norm(basename(&hit));
            Some(link_to(&now, &moved, with_ext, true))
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

/// How a link to `rel` is written: with or without its extension, by name or by
/// path. A form that would open another file (or none) gives way to a longer one.
fn link_to(now: &LinkIndex, rel: &str, with_ext: bool, by_path: bool) -> String {
    let short = if with_ext { rel } else { without_ext(rel) };
    [(!by_path).then(|| basename(short)), Some(short)]
        .into_iter()
        .flatten()
        .find(|form| now.resolve(form).as_deref() == Some(rel))
        .unwrap_or(rel)
        .to_owned()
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
                let target = split_alias(link.inner).0;
                let rest = &link.inner[target.len()..];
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
            // Keep `rest` (the alias with its `|`, or `\|` in a table) verbatim.
            let target = split_alias(link.inner).0;
            let rest = &link.inner[target.len()..];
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
