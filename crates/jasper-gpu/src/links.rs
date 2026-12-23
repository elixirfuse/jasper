//! Headless link-resolution policy for the native shell (no GPUI types), so
//! click behavior is unit-testable without a window.
//!
//! Wikilinks go through `jasper_core::link_resolver::resolve_target`, the same
//! resolver the Tauri backend uses, so both frontends open the same file.

use jasper_core::link_resolver::{resolve_target, strip_link_suffix};
use jasper_core::scanner::split_alias;
use jasper_core::unicode_fold::to_nfc;

use crate::markdown::{BlockKind, DocumentIr, InlineSpan};

/// Where a clicked internal link should go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// A Markdown note to open, optionally scrolled to `heading`.
    Note {
        rel: String,
        heading: Option<String>,
    },
    /// A heading inside the currently open note (`[[#Heading]]`, `[x](#Heading)`).
    CurrentHeading(String),
    /// A non-Markdown vault file (image, PDF, canvas) the shell cannot render.
    Attachment(String),
    /// Nothing in the vault matches.
    NotFound(String),
}

/// Resolves a `[[wikilink]]` / `![[embed]]` target against vault-relative paths.
pub fn resolve_wikilink<S: AsRef<str>>(raw: &str, files: &[S]) -> LinkTarget {
    let heading = heading_fragment(raw);
    let bare = strip_link_suffix(raw);
    if bare.is_empty() {
        return match heading {
            Some(h) => LinkTarget::CurrentHeading(h),
            None => LinkTarget::NotFound(raw.trim().to_string()),
        };
    }
    match resolve_target(bare, files) {
        Some(rel) => classify(rel, heading),
        None => LinkTarget::NotFound(bare.to_string()),
    }
}

/// Resolves a relative Markdown link (`[x](Sub/My%20Note.md#h)`) from the note
/// at `current_rel`: percent-decoded, joined to the note's folder, then falling
/// back to vault-wide resolution like Obsidian does for shortest-path links.
pub fn resolve_relative_link<S: AsRef<str>>(
    url: &str,
    current_rel: &str,
    files: &[S],
) -> LinkTarget {
    // Split before decoding: an encoded `#` is part of the file name.
    let url = url.trim();
    let (path_part, fragment) = url.split_once('#').unwrap_or((url, ""));
    let fragment = Some(percent_decode(fragment).trim().to_string()).filter(|f| !f.is_empty());
    let path_part = percent_decode(path_part);
    let path_part = path_part.trim();
    if path_part.is_empty() {
        return match fragment {
            Some(h) => LinkTarget::CurrentHeading(h),
            None => LinkTarget::NotFound(percent_decode(url)),
        };
    }

    let folder = current_rel.rsplit_once('/').map_or("", |(dir, _)| dir);
    if let Some(joined) = join_normalized(folder, path_part) {
        for candidate in [joined.clone(), format!("{joined}.md")] {
            if let Some(hit) = find_exact(&candidate, files) {
                return classify(hit, fragment);
            }
        }
    }
    // The shared resolver takes a wikilink, so it cuts a name at these.
    let hit = if path_part.contains(['#', '^', '|']) {
        find_by_path_end(path_part, files)
    } else {
        resolve_target(path_part, files)
    };
    match hit {
        Some(rel) => classify(rel, fragment),
        None => LinkTarget::NotFound(path_part.to_string()),
    }
}

/// Index of the first heading block whose text matches `heading`
/// (case-insensitive, NFC-normalized, surrounding whitespace ignored).
pub fn find_heading_block(ir: &DocumentIr, heading: &str) -> Option<usize> {
    let want = norm(heading);
    ir.blocks.iter().position(|block| match &block.kind {
        BlockKind::Heading { spans, .. } => norm(&spans_plain_text(spans)) == want,
        _ => false,
    })
}

/// Decodes `%XX` escapes. Invalid escapes are kept literally, and a result that
/// is not valid UTF-8 falls back to the input unchanged.
pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

fn classify(rel: String, heading: Option<String>) -> LinkTarget {
    if rel.to_ascii_lowercase().ends_with(".md") {
        LinkTarget::Note { rel, heading }
    } else {
        LinkTarget::Attachment(rel)
    }
}

fn heading_fragment(raw: &str) -> Option<String> {
    let (_, frag) = split_alias(raw).0.split_once('#')?;
    let frag = frag.trim();
    (!frag.is_empty()).then(|| frag.to_string())
}

/// Joins `rel` onto `folder`, resolving `.`/`..`. `None` if it escapes the root.
fn join_normalized(folder: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn find_exact<S: AsRef<str>>(candidate: &str, files: &[S]) -> Option<String> {
    let want = norm(candidate);
    files
        .iter()
        .map(AsRef::as_ref)
        .find(|f| norm(f) == want)
        .map(str::to_string)
}

/// The file closest to the vault root whose path ends in `path` (whole
/// components, with or without `.md`).
fn find_by_path_end<S: AsRef<str>>(path: &str, files: &[S]) -> Option<String> {
    [path.to_string(), format!("{path}.md")]
        .iter()
        .find_map(|name| {
            let want = norm(name);
            let suffix = format!("/{want}");
            files
                .iter()
                .map(AsRef::as_ref)
                .filter(|f| {
                    let f = norm(f);
                    f == want || f.ends_with(&suffix)
                })
                .min_by_key(|f| (f.matches('/').count(), *f))
        })
        .map(str::to_string)
}

/// Same normalization as the shared resolver: lowercase + NFC.
fn norm(s: &str) -> String {
    to_nfc(&s.trim().to_lowercase())
}

fn spans_plain_text(spans: &[InlineSpan]) -> String {
    let mut out = String::new();
    for span in spans {
        match span {
            InlineSpan::Text(t)
            | InlineSpan::Code(t)
            | InlineSpan::Strong(t)
            | InlineSpan::Emphasis(t)
            | InlineSpan::Strikethrough(t)
            | InlineSpan::Tag(t) => out.push_str(t),
            InlineSpan::Highlight { text, .. } => out.push_str(text),
            InlineSpan::Wikilink { target, alias } | InlineSpan::Embed { target, alias } => {
                out.push_str(alias.as_deref().unwrap_or(target))
            }
            InlineSpan::Link { label, .. } => out.push_str(label),
            InlineSpan::Image { alt, .. } => out.push_str(alt),
        }
    }
    out
}

#[cfg(test)]
mod tests;
