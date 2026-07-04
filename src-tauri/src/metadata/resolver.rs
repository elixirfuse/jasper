use std::path::Path;

/// Resolve a raw `[[wikilink]]` target to a vault-relative path.
///
/// Strips `#heading`, `^block`, and `|alias` suffixes, then does a
/// case-insensitive stem match against the file list (first match wins). This
/// is the single source of truth shared by `render_markdown` and the cache's
/// link maps so the two always agree.
pub fn resolve_target(raw_target: &str, file_paths: &[String]) -> Option<String> {
    let stripped = strip_link_suffix(raw_target);
    let target_lower = stripped.to_lowercase();

    // Exact rel-path match first (e.g. [[Notes/Welcome]]).
    if let Some(exact) = file_paths.iter().find(|p| p.to_lowercase() == target_lower) {
        return Some(exact.clone());
    }
    // Stem match: "Welcome" resolves to "Notes/Welcome.md".
    file_paths
        .iter()
        .find(|rel_path| {
            let stem = Path::new(rel_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            stem.to_lowercase() == target_lower
        })
        .cloned()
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
