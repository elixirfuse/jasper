use std::path::Path;

use super::resolver::strip_link_suffix;
use crate::fsio::atomic_write;
use crate::search::collect_md_files;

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
}

/// Errors from the rewrite pass (currently only IO, surfaced via [`VaultError`]).
#[derive(Debug)]
pub enum RewriteError {
    Io(String),
}

/// Rewrite `[[old]]`-style wikilinks across the vault after a rename.
///
/// For every `.md` file that references the renamed file's stem, replace
/// `[[Old…]]` (and `[[Old|alias]]`, `[[Old#heading]]`) with the new stem, then
/// atomic-write. Returns the count of links touched. Skips code spans/fences,
/// matching [`extract`](crate::parse::extract).
pub fn rewrite_links(
    root: &Path,
    old_rel: &str,
    new_rel: &str,
) -> Result<RewriteReport, RewriteError> {
    let old_stem = Path::new(old_rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let new_stem = Path::new(new_rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if old_stem.is_empty() {
        return Ok(RewriteReport {
            links_touched: 0,
            touched_files: Vec::new(),
        });
    }

    let mut links_touched = 0usize;
    let mut touched_files = Vec::new();
    for abs in collect_md_files(root) {
        let content = match std::fs::read_to_string(&abs) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let (rewritten, count) = rewrite_text(&content, old_stem, new_stem);
        if count == 0 {
            continue;
        }
        links_touched += count;
        if let Err(e) = atomic_write(&abs, &rewritten) {
            return Err(RewriteError::Io(e.to_string()));
        }
        if let Ok(rel) = abs.strip_prefix(root) {
            touched_files.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(RewriteReport {
        links_touched,
        touched_files,
    })
}

/// Rewrite `[[old…]]` → `[[new…]]` in `text`, preserving aliases/headings/blocks.
/// Skips fenced and inline code. Returns the new text and the count touched.
pub(crate) fn rewrite_text(text: &str, old_stem: &str, new_stem: &str) -> (String, usize) {
    let old_lower = old_stem.to_lowercase();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut count = 0;
    let mut in_inline_code = false;
    let mut in_fenced = false;

    while i < bytes.len() {
        // Fenced code blocks. Marker bytes are always ASCII, so byte
        // comparison is safe; `i` only ever lands on a char boundary (every
        // branch below advances by a whole char's `len_utf8()`), so `bytes[i]`
        // is never a continuation byte of a multi-byte character.
        if !in_inline_code
            && i + 2 < bytes.len()
            && ((bytes[i] == b'`' && bytes[i + 1] == b'`' && bytes[i + 2] == b'`')
                || (bytes[i] == b'~' && bytes[i + 1] == b'~' && bytes[i + 2] == b'~'))
        {
            in_fenced = !in_fenced;
            out.push_str(&text[i..i + 3]);
            i += 3;
            continue;
        }
        if in_fenced {
            let ch = text[i..].chars().next().expect("i is within bounds");
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if bytes[i] == b'`' {
            in_inline_code = !in_inline_code;
            out.push('`');
            i += 1;
            continue;
        }
        if in_inline_code {
            let ch = text[i..].chars().next().expect("i is within bounds");
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        // [[wikilink]] detection.
        if i + 1 < bytes.len() && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let start = i + 2;
            if let Some(rel) = text[start..].find("]]") {
                let inner = &text[start..start + rel];
                let (target, rest) = if let Some(pipe) = inner.find('|') {
                    (&inner[..pipe], &inner[pipe..])
                } else {
                    (inner, "")
                };
                // Split the bare stem from #heading/^block suffix. `strip_link_suffix`
                // handles both delimiters correctly (a naive chained split_once
                // loses the intermediate result).
                let bare = strip_link_suffix(target);
                if bare.eq_ignore_ascii_case(&old_lower) {
                    // Rebuild [[<new_stem><suffix><rest>]], preserving heading/block/alias.
                    let suffix = &target[bare.len()..];
                    out.push_str("[[");
                    out.push_str(new_stem);
                    out.push_str(suffix);
                    out.push_str(rest);
                    out.push_str("]]");
                    count += 1;
                } else {
                    out.push_str("[[");
                    out.push_str(inner);
                    out.push_str("]]");
                }
                i = start + rel + 2;
                continue;
            }
        }
        let ch = text[i..].chars().next().expect("i is within bounds");
        out.push(ch);
        i += ch.len_utf8();
    }

    (out, count)
}
