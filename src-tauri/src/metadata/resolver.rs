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
    let target_lower = stripped.to_lowercase();

    // 1. Exact rel-path match.
    if let Some(exact) = file_paths.iter().find_map(|p| {
        let s = p.as_ref();
        if s.to_lowercase() == target_lower {
            Some(s)
        } else {
            None
        }
    }) {
        return Some(exact.to_owned());
    }
    // 2. Basename (extension included) — resolves media/attachment embeds.
    if let Some(hit) = pick_closest_to_root(file_paths, |rel| {
        basename(rel).to_lowercase() == target_lower
    }) {
        return Some(hit);
    }
    // 3. Stem (extension stripped) — resolves note/canvas wikilinks.
    pick_closest_to_root(file_paths, |rel| {
        Path::new(rel)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase() == target_lower)
            .unwrap_or(false)
    })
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
            depth(a).cmp(&depth(b)).then_with(|| a.cmp(b))
        })
        .map(|s| s.to_owned())
}

/// Strip `#heading`, `^block`, and `|alias` suffixes from a wikilink target.
pub(crate) fn strip_link_suffix(raw: &str) -> &str {
    let raw = raw.trim();
    // Alias: [[Target|Alias]].
    let raw = raw.split('|').next().unwrap_or(raw).trim();
    // Heading/block: [[Target#heading]] or [[Target^block]].
    let raw = raw.split_once('#').map(|(t, _)| t).unwrap_or(raw).trim();
    let raw = raw.split_once('^').map(|(t, _)| t).unwrap_or(raw).trim();
    raw
}
