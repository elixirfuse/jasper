//! Wikilink / embed target resolution shared by `src-tauri` and `jasper-gpu`.
//!
//! Moved verbatim from `src-tauri/src/metadata/resolver.rs` so click, render,
//! backlinks, and the native GPU shell all resolve a link to the same file.

use std::collections::HashMap;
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

/// [`resolve_target`] over a fixed path set, with every path normalized once.
///
/// `resolve_target` normalizes every path for every link, so resolving all
/// links of a vault was O(links x files): a 4,000-note vault took 75 s to
/// index and a 10,000-note one never finished in the app. Build this once per
/// pass instead. `resolve` gives the same answer as `resolve_target` with the
/// same slice (same tier order, first match in slice order for tier 1, same
/// closest-to-root tie-break); `link_index_matches_resolve_target` pins that.
pub struct LinkIndex<'a> {
    paths: Vec<&'a str>,
    normed: Vec<String>,
    exact: HashMap<String, usize>,
    by_basename: HashMap<String, Vec<usize>>,
    by_stem: HashMap<String, Vec<usize>>,
}

impl<'a> LinkIndex<'a> {
    pub fn new<S: AsRef<str>>(file_paths: &'a [S]) -> Self {
        let paths: Vec<&'a str> = file_paths.iter().map(AsRef::as_ref).collect();
        let mut normed = Vec::with_capacity(paths.len());
        let mut exact = HashMap::with_capacity(paths.len());
        let mut by_basename: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_stem: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, rel) in paths.iter().enumerate() {
            let n = norm(rel);
            exact.entry(n.clone()).or_insert(i);
            normed.push(n);
            by_basename.entry(norm(basename(rel))).or_default().push(i);
            if let Some(stem) = Path::new(rel).file_stem().and_then(|s| s.to_str()) {
                by_stem.entry(norm(stem)).or_default().push(i);
            }
        }
        Self {
            paths,
            normed,
            exact,
            by_basename,
            by_stem,
        }
    }

    pub fn resolve(&self, raw_target: &str) -> Option<String> {
        let target_lower = norm(strip_link_suffix(raw_target));
        if let Some(&i) = self.exact.get(&target_lower) {
            return Some(self.paths[i].to_owned());
        }
        if target_lower.contains('/') {
            if let Some(&i) = self.exact.get(&format!("{target_lower}.md")) {
                return Some(self.paths[i].to_owned());
            }
        }
        for bucket in [&self.by_basename, &self.by_stem] {
            if let Some(ids) = bucket.get(&target_lower) {
                let hits: Vec<&str> = ids.iter().map(|&i| self.paths[i]).collect();
                if let Some(hit) = pick_closest_to_root(&hits, |_| true) {
                    return Some(hit);
                }
            }
        }
        if !target_lower.contains('/') {
            return None;
        }
        // Tier 4 stays a scan, but over pre-normalized paths, and only for an
        // unresolved path-form link.
        let suffix = format!("/{target_lower}");
        let hits: Vec<&str> = self
            .normed
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                let no_ext = n.rsplit_once('.').map_or(n.as_str(), |(stem, _)| stem);
                n.ends_with(&suffix) || no_ext.ends_with(&suffix)
            })
            .map(|(i, _)| self.paths[i])
            .collect();
        pick_closest_to_root(&hits, |_| true)
    }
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
    fn link_index_matches_resolve_target() {
        // Case twins, NFD vs NFC, same stem in several folders, a canvas and a
        // note sharing a stem, media, and path forms: every tier and tie-break.
        let files = [
            "Home.md",
            "home.md",
            "Projects/Home.md",
            "Projects/Deep/Spec.md",
            "Archive/Deep/Spec.md",
            "Board.canvas",
            "Board.md",
            "a/b.png",
            "attachments/Pasted-1.png",
            "Cafe\u{301}.md",
            "x/Notes.md",
            "y/z/Notes.md",
            "v1.2/release.notes.md",
        ];
        let targets = [
            "Home",
            "home",
            "HOME.md",
            "Projects/Home",
            "projects/home.md",
            "Deep/Spec",
            "eep/Spec",
            "Spec",
            "Board",
            "Board.canvas",
            "b.png",
            "a/b.png",
            "Pasted-1.png",
            "Caf\u{e9}",
            "Cafe\u{301}",
            "Notes",
            "z/Notes",
            "release.notes",
            "v1.2/release.notes",
            "Nope",
            "Nope/Home",
            "Home#Heading",
            "Home|alias",
            "Home^block",
            "",
        ];
        let index = LinkIndex::new(&files);
        for t in targets {
            assert_eq!(index.resolve(t), resolve_target(t, &files), "target {t:?}");
        }
    }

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
