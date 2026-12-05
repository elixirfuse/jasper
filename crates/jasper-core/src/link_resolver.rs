//! Wikilink / embed target resolution shared by `src-tauri` and `jasper-gpu`.
//!
//! Moved verbatim from `src-tauri/src/metadata/resolver.rs` so click, render,
//! backlinks, and the native GPU shell all resolve a link to the same file.

use std::path::Path;

/// Resolve a raw `[[wikilink]]` / `![[embed]]` target to a vault-relative path.
///
/// Strips `#heading`, `^block`, and `|alias` suffixes, then matches (case-
/// insensitively) against `file_paths` in Obsidian's precedence order:
///   1. exact rel-path (`[[Notes/Welcome]]`),
///   2. basename WITH extension (`![[Pasted-1.png]]` → `attachments/Pasted-1.png`),
///   3. stem without extension (`[[Welcome]]` → `Notes/Welcome.md`).
///
/// Tier 2 is what lets a pasted image embed resolve to an attachment: callers
/// that pass the whole vault file set (render/click) get media + canvas
/// resolution; callers that pass only `.md` paths (the link graph) get notes.
///
/// Duplicate matches within a tier are broken deterministically by fewest path
/// components (closest to root), then lexicographically — matching Obsidian and
/// avoiding the HashMap-iteration order-dependence a first-match had.
pub fn resolve_target<S: AsRef<str>>(raw_target: &str, file_paths: &[S]) -> Option<String> {
    let stripped = strip_link_suffix(raw_target);
    let target_lower = norm(stripped);

    // 1. Exact rel-path match.
    if let Some(exact) = file_paths.iter().find_map(|p| {
        let s = p.as_ref();
        if norm(s) == target_lower {
            Some(s)
        } else {
            None
        }
    }) {
        return Some(exact.to_owned());
    }
    // 1b. Path-form note link with the extension omitted (`[[Notes/Welcome]]`
    // -> `Notes/Welcome.md`), the form Obsidian writes for duplicate names.
    if target_lower.contains('/') {
        let with_md = format!("{target_lower}.md");
        if let Some(hit) = file_paths
            .iter()
            .map(AsRef::as_ref)
            .find(|p| norm(p) == with_md)
        {
            return Some(hit.to_owned());
        }
    }
    // 2. Basename (extension included) — resolves media/attachment embeds.
    if let Some(hit) = pick_closest_to_root(file_paths, |rel| norm(basename(rel)) == target_lower) {
        return Some(hit);
    }
    // 3. Stem (extension stripped) — resolves note/canvas wikilinks.
    if let Some(hit) = pick_closest_to_root(file_paths, |rel| {
        Path::new(rel)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| norm(s) == target_lower)
            .unwrap_or(false)
    }) {
        return Some(hit);
    }
    // 4. Partial path (`[[Deep/Spec]]` -> `Projects/Deep/Spec.md`): a trailing
    // run of whole path components, with or without the extension.
    if !target_lower.contains('/') {
        return None;
    }
    let suffix = format!("/{target_lower}");
    pick_closest_to_root(file_paths, |rel| {
        let n = norm(rel);
        let no_ext = n.rsplit_once('.').map_or(n.as_str(), |(stem, _)| stem);
        n.ends_with(&suffix) || no_ext.ends_with(&suffix)
    })
}

/// Case-fold + NFC-compose so an NFD filename (macOS HFS+/synced vaults)
/// matches an NFC-typed link, and vice versa (Obsidian 1.13.7).
fn norm(s: &str) -> String {
    crate::unicode_fold::to_nfc(&s.to_lowercase())
}

/// Final path component of a forward-slashed vault-relative path.
fn basename(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// Among candidates matching `pred`, pick the one closest to the vault root
/// (fewest `/`-separated components), breaking ties lexicographically.
fn pick_closest_to_root<S: AsRef<str>, F: Fn(&str) -> bool>(
    file_paths: &[S],
    pred: F,
) -> Option<String> {
    file_paths
        .iter()
        .filter_map(|p| {
            let s = p.as_ref();
            pred(s).then_some(s)
        })
        .min_by(|a, b| {
            let depth = |s: &str| s.bytes().filter(|&b| b == b'/').count();
            // Notes beat canvases of the same stem (`[[Foo]]` -> Foo.md).
            let not_md = |s: &str| !s.to_ascii_lowercase().ends_with(".md");
            depth(a)
                .cmp(&depth(b))
                .then_with(|| not_md(a).cmp(&not_md(b)))
                .then_with(|| a.cmp(b))
        })
        .map(|s| s.to_owned())
}

/// Strip `#heading`, `^block`, and `|alias` suffixes from a wikilink target.
pub fn strip_link_suffix(raw: &str) -> &str {
    let raw = raw.trim();
    // Alias: [[Target|Alias]].
    let raw = raw.split('|').next().unwrap_or(raw).trim();
    // Heading/block: [[Target#heading]] or [[Target^block]].
    let raw = raw.split_once('#').map(|(t, _)| t).unwrap_or(raw).trim();
    let raw = raw.split_once('^').map(|(t, _)| t).unwrap_or(raw).trim();
    raw
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_form_links_resolve_with_or_without_extension() {
        let files = [
            "Home.md",
            "Projects/Home.md",
            "Projects/Deep/Spec.md",
            "a/b.png",
        ];
        assert_eq!(
            resolve_target("Projects/Home", &files).as_deref(),
            Some("Projects/Home.md")
        );
        assert_eq!(
            resolve_target("projects/home.md", &files).as_deref(),
            Some("Projects/Home.md")
        );
        assert_eq!(resolve_target("Home", &files).as_deref(), Some("Home.md"));
        assert_eq!(
            resolve_target("Deep/Spec", &files).as_deref(),
            Some("Projects/Deep/Spec.md")
        );
        assert_eq!(
            resolve_target("eep/Spec", &files),
            None,
            "partial component must not match"
        );
        assert_eq!(
            resolve_target("a/b.png", &files).as_deref(),
            Some("a/b.png")
        );
        assert_eq!(resolve_target("Nope/Home", &files), None);
    }
}
