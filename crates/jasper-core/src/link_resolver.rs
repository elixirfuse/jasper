//! Wikilink / embed target resolution shared by `src-tauri` and `jasper-gpu`.
//!
//! Moved verbatim from `src-tauri/src/metadata/resolver.rs` so click, render,
//! backlinks, and the native GPU shell all resolve a link to the same file.

use std::collections::HashMap;

use crate::scanner::split_alias;

/// Resolve a raw `[[wikilink]]` / `![[embed]]` target to a vault-relative path.
///
/// Strips `#heading`, `^block`, and `|alias` suffixes, then matches (case-
/// insensitively) against `file_paths` in Obsidian's precedence order:
///   1. exact rel-path (`[[Notes/Welcome]]`),
///   2. basename WITH extension (`![[Pasted-1.png]]` → `attachments/Pasted-1.png`),
///   3. stem without extension (`[[Welcome]]` → `Notes/Welcome.md`): a note
///      before a canvas before any other file, whatever their depth, because a
///      link without an extension means the note (`[[Invoice]]` must not open
///      `Invoice.pdf`, and backlinks only ever count the note).
///
/// Tier 2 is what lets a pasted image embed resolve to an attachment: callers
/// that pass the whole vault file set (render/click) get media + canvas
/// resolution; callers that pass only `.md` paths (the link graph) get notes.
///
/// Further duplicates within a tier are broken deterministically by fewest path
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
    if let Some(hit) = pick_note_first(file_paths, |rel| {
        norm(basename(without_ext(rel))) == target_lower
    }) {
        return Some(hit);
    }
    // 4. Partial path (`[[Deep/Spec]]` -> `Projects/Deep/Spec.md`): a trailing
    // run of whole path components, with the extension or else without it.
    if !target_lower.contains('/') {
        return None;
    }
    let suffix = format!("/{target_lower}");
    pick_closest_to_root(file_paths, |rel| norm(rel).ends_with(&suffix))
        .or_else(|| pick_note_first(file_paths, |rel| norm(without_ext(rel)).ends_with(&suffix)))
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
            by_stem
                .entry(norm(basename(without_ext(rel))))
                .or_default()
                .push(i);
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
        self.resolve_normed(&norm(strip_link_suffix(raw_target)))
    }

    /// The file at exactly this normalized path.
    pub(crate) fn exact(&self, normed: &str) -> Option<&str> {
        self.exact.get(normed).map(|&i| self.paths[i])
    }

    /// [`resolve`](Self::resolve) for a name that is normalized and carries no
    /// suffix, so a `#` in it belongs to the file name.
    pub(crate) fn resolve_normed(&self, target_lower: &str) -> Option<String> {
        if let Some(hit) = self.exact(target_lower) {
            return Some(hit.to_owned());
        }
        if target_lower.contains('/') {
            if let Some(hit) = self.exact(&format!("{target_lower}.md")) {
                return Some(hit.to_owned());
            }
        }
        let bucket = |ids: Option<&Vec<usize>>| -> Vec<&str> {
            ids.map_or_else(Vec::new, |ids| ids.iter().map(|&i| self.paths[i]).collect())
        };
        let hit = pick_closest_to_root(&bucket(self.by_basename.get(target_lower)), |_| true)
            .or_else(|| pick_note_first(&bucket(self.by_stem.get(target_lower)), |_| true));
        if hit.is_some() || !target_lower.contains('/') {
            return hit;
        }
        // Tier 4 stays a scan, but over pre-normalized paths, and only for an
        // unresolved path-form link.
        let suffix = format!("/{target_lower}");
        let ending = |full: bool| -> Vec<&str> {
            let of = |n: &'_ String| -> bool {
                (if full { n } else { without_ext(n) }).ends_with(&suffix)
            };
            let hits = self.normed.iter().enumerate().filter(|(_, n)| of(n));
            hits.map(|(i, _)| self.paths[i]).collect()
        };
        pick_closest_to_root(&ending(true), |_| true)
            .or_else(|| pick_note_first(&ending(false), |_| true))
    }
}

/// Case-fold + NFC-compose so an NFD filename (macOS HFS+/synced vaults)
/// matches an NFC-typed link, and vice versa (Obsidian 1.13.7).
pub fn norm(s: &str) -> String {
    crate::unicode_fold::to_nfc(&s.to_lowercase())
}

/// Final path component of a forward-slashed vault-relative path.
pub fn basename(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// `rel` without the extension of its last component.
pub fn without_ext(rel: &str) -> &str {
    let name = rel.len() - basename(rel).len();
    match rel[name..].rfind('.') {
        Some(dot) if dot > 0 => &rel[..name + dot],
        _ => rel,
    }
}

/// Note, then canvas, then everything else.
fn kind_rank(rel: &str) -> u8 {
    let lower = rel.to_ascii_lowercase();
    match () {
        () if lower.ends_with(".md") => 0,
        () if lower.ends_with(".canvas") => 1,
        () => 2,
    }
}

fn depth(rel: &str) -> usize {
    rel.bytes().filter(|&b| b == b'/').count()
}

/// Among candidates matching `pred`, pick the one closest to the vault root
/// (fewest `/`-separated components), then by kind, then lexicographically.
fn pick_closest_to_root<S: AsRef<str>, F: Fn(&str) -> bool>(
    file_paths: &[S],
    pred: F,
) -> Option<String> {
    pick(file_paths, pred, |rel| (depth(rel), kind_rank(rel)))
}

/// [`pick_closest_to_root`] for a target without an extension: the kind
/// decides before the depth.
fn pick_note_first<S: AsRef<str>, F: Fn(&str) -> bool>(
    file_paths: &[S],
    pred: F,
) -> Option<String> {
    pick(file_paths, pred, |rel| {
        (usize::from(kind_rank(rel)), depth(rel))
    })
}

fn pick<S: AsRef<str>, K: Ord>(
    file_paths: &[S],
    pred: impl Fn(&str) -> bool,
    key: impl Fn(&str) -> K,
) -> Option<String> {
    file_paths
        .iter()
        .map(AsRef::as_ref)
        .filter(|rel| pred(rel))
        .min_by(|a, b| key(a).cmp(&key(b)).then_with(|| a.cmp(b)))
        .map(str::to_owned)
}

/// Strip `#heading`, `^block`, and `|alias` suffixes from a wikilink target.
pub fn strip_link_suffix(raw: &str) -> &str {
    let raw = raw.trim();
    // Alias: [[Target|Alias]], or [[Target\|Alias]] in a table.
    let raw = split_alias(raw).0.trim();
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
            "Invoice.pdf",
            "Notes/2024/Invoice.md",
            "q/Trip/Plan.png",
            "q/r/Trip/Plan.canvas",
            "q/r/s/Trip/Plan.md",
            "u/v1.2/readme",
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
            "Home\\|alias",
            "Invoice",
            "Invoice.pdf",
            "Trip/Plan",
            "Trip/Plan.png",
            "u/v1",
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

    #[test]
    fn a_link_without_an_extension_means_the_note() {
        let files = [
            "Invoice.pdf",
            "Board.png",
            "Notes/2024/Invoice.md",
            "Deep/Board.canvas",
            "x/Trip/Plan.pdf",
            "x/y/z/Trip/Plan.md",
        ];
        for (target, want) in [
            ("Invoice", "Notes/2024/Invoice.md"),
            ("Invoice.pdf", "Invoice.pdf"),
            ("Board", "Deep/Board.canvas"),
            ("Trip/Plan", "x/y/z/Trip/Plan.md"),
            ("Trip/Plan.pdf", "x/Trip/Plan.pdf"),
        ] {
            assert_eq!(resolve_target(target, &files).as_deref(), Some(want));
            assert_eq!(
                LinkIndex::new(&files).resolve(target).as_deref(),
                Some(want)
            );
        }
    }

    #[test]
    fn an_escaped_pipe_is_not_part_of_the_target() {
        // The only way to write an aliased link in a table.
        assert_eq!(strip_link_suffix("Note\\|alias"), "Note");
        assert_eq!(strip_link_suffix("Note#Top\\|alias"), "Note");
        assert_eq!(
            resolve_target("Note\\|a", &["x/Note.md"]).as_deref(),
            Some("x/Note.md")
        );
    }
}
