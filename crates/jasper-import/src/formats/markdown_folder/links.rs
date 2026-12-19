//! Link repair for markdown folder imports (port of the reference's
//! `ImportedPathIndex` plus the resolver half of `markdown-output.ts`).
//!
//! Notes are written first, so links between them can be repaired once
//! every destination is known. The index remembers, per source-tree path,
//! where that item landed in the vault; a rewritten link resolves in
//! source coordinates (relative to the linking note's source folder, or
//! from the source root for `/absolute` links, with each note extension
//! tried) and is only rewritten when its target moved. When formatting
//! standardization is on, every resolvable note link is normalized to the
//! vault's form: a shortest wikilink (`[[Day|A day]]`); when it is off,
//! the link's own syntax is kept and only its path is repaired.

use std::collections::HashMap;

/// The note extensions link resolution tries (markdown notes and the text
/// files that become them).
pub const NOTE_EXTS: [&str; 3] = ["md", "markdown", "txt"];

/// Normalize a tree path the way the source tree spells paths: forward
/// slashes, `.` dropped, `..` popping. Never errors — the reference's
/// `normalizeTreePath`.
pub fn normalize_tree_path(path: &str) -> String {
    let slashed = path.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in slashed.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// The parent portion of a normalized tree path (`""` at the root).
pub fn parent_tree_path(path: &str) -> String {
    match path.rfind('/') {
        Some(idx) => path[..idx].to_string(),
        None => String::new(),
    }
}

/// Resolve `link` against `parent` (leading `/` addressed from the root).
pub fn resolve_tree_path(parent: &str, link: &str) -> String {
    let wanted = link.replace('\\', "/");
    let wanted = wanted.trim_start_matches('/');
    if parent.is_empty() {
        normalize_tree_path(wanted)
    } else {
        normalize_tree_path(&format!("{parent}/{wanted}"))
    }
}

/// Map from source-tree paths to the vault paths items landed at.
#[derive(Default)]
pub struct ImportedPathIndex {
    /// Normalized source path (exact case) -> vault path.
    by_source: HashMap<String, String>,
    /// Folded source paths -> the exact-case variants that fold to them,
    /// so a link spelled with a different case still resolves (unambiguously).
    folded: HashMap<String, Vec<String>>,
    /// Vault paths of imported notes, for shortest-linktext uniqueness.
    note_outputs: std::collections::HashSet<String>,
    /// Count of distinct `note_outputs` sharing each filename stem.
    stem_counts: HashMap<String, usize>,
}

impl ImportedPathIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Remember that a source-tree item landed at a vault path.
    pub fn remember(&mut self, source: &str, output: &str) {
        let key = normalize_tree_path(source);
        let folded_key = key.to_lowercase();
        let variants = self.folded.entry(folded_key).or_default();
        if !variants.contains(&key) {
            variants.push(key.clone());
        }
        self.by_source.insert(key.clone(), output.to_string());
        if output.to_ascii_lowercase().ends_with(".md")
            && self.note_outputs.insert(output.to_string())
        {
            let base = crate::vault::base_name(output);
            let stem = base.strip_suffix(".md").unwrap_or(base).to_string();
            *self.stem_counts.entry(stem).or_insert(0) += 1;
        }
    }

    /// The vault path a source path landed at, if it did.
    pub fn get(&self, source: &str) -> Option<&String> {
        let key = normalize_tree_path(source);
        if let Some(output) = self.by_source.get(&key) {
            return Some(output);
        }
        // A link spelled with a different case resolves when exactly one
        // source path folds to the same key.
        let variants = self.folded.get(&key.to_lowercase())?;
        if variants.len() == 1 {
            return self.by_source.get(&variants[0]);
        }
        None
    }

    /// The link text the vault writes for a note: its basename without
    /// extension when unique across imported notes, otherwise a path
    /// relative to the linking note's folder.
    pub fn link_text_for(&self, target_output: &str, from_output: &str) -> String {
        let base = crate::vault::base_name(target_output);
        let stem = base.strip_suffix(".md").unwrap_or(base);
        let sharing = self.stem_counts.get(stem).copied().unwrap_or(0);
        if sharing <= 1 {
            return stem.to_string();
        }
        crate::markdown_output::relative_path(from_output, target_output)
            .trim_end_matches(".md")
            .to_string()
    }
}

/// Whether an imported item's vault path differs from the source path a
/// link would have spelled (case-insensitive, with and without `.md`).
/// Absolute links are compared from the tree root.
pub fn path_changed(link: &str, output_path: &str, imported_output: &str) -> bool {
    let from_folder = if link.starts_with('/') {
        String::new()
    } else {
        parent_tree_path(output_path)
    };
    let expected = resolve_tree_path(&from_folder, link).to_lowercase();
    let actual = imported_output.to_lowercase();
    actual != expected && actual.strip_suffix(".md") != Some(expected.as_str())
}

/// The result of resolving one link's path against the imported index.
enum Resolved {
    /// The target moved: the link needs repairing whatever the mode.
    Moved(String),
    /// The target is where the link says it is (an imported note — used
    /// by the standardization pass, which normalizes note links).
    InPlace(String),
}

/// Resolve a link path in source coordinates: relative to the linking
/// note's source folder, or from the source root for `/absolute` links,
/// with each note extension tried (the reference's `resolveImportedLink`).
fn resolve_link(
    index: &ImportedPathIndex,
    source_rel: &str,
    link_path: &str,
    output_path: &str,
) -> Option<Resolved> {
    let source_folder = parent_tree_path(source_rel);
    let relative = resolve_tree_path(&source_folder, link_path);
    let root = resolve_tree_path("", link_path);
    let candidates: Vec<String> = if link_path.starts_with('/') {
        vec![root]
    } else {
        vec![relative, root]
    };

    let mut in_place: Option<String> = None;
    for candidate in candidates {
        let mut keys: Vec<String> = vec![candidate.clone()];
        for extension in NOTE_EXTS {
            keys.push(format!("{candidate}.{extension}"));
        }
        for key in keys {
            let Some(target) = index.get(&key) else {
                continue;
            };
            if path_changed(link_path, output_path, target) {
                return Some(Resolved::Moved(target.clone()));
            }
            if in_place.is_none() {
                in_place = Some(target.clone());
            }
        }
    }
    in_place.map(Resolved::InPlace)
}

/// A link reference found in markdown, before rewriting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkRef {
    /// Byte offset of the whole link in its segment.
    pub start: usize,
    /// Byte offset one past the whole link.
    pub end: usize,
    /// `true` for embeds (`!` prefix).
    pub embed: bool,
    /// The raw whole-link text.
    pub original: String,
    /// The link path with anchor/alias removed.
    pub path: String,
    /// The `#anchor` portion, when present.
    pub subpath: String,
    /// The alias/display text for wikilinks (`path|alias`), `None` when
    /// the wikilink has no alias.
    pub alias: Option<String>,
    /// Wikilink (`[[...]]`) vs markdown (`[...](...)`) syntax.
    pub wiki: bool,
    /// Markdown-link targets written `<...>`.
    pub angled: bool,
}

/// Split a link target into path + `#anchor` (the reference's
/// `parseLinktext`).
fn split_subpath(target: &str) -> (String, String) {
    match target.find('#') {
        Some(idx) => (target[..idx].trim().to_string(), target[idx..].to_string()),
        None => (target.trim().to_string(), String::new()),
    }
}

/// Collect the wikilinks and markdown links of one (unfenced) segment.
pub fn collect_links(segment: &str) -> Vec<LinkRef> {
    let mut links = Vec::new();
    let bytes = segment.as_bytes();
    let mut wiki_closer = crate::scan::ForwardFind::new("]]");
    let mut last_no_md_link_before = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'[' && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            // Wikilink (or embed).
            let embed = i > 0 && bytes[i - 1] == b'!';
            let content_start = i + 2;
            if let Some(close_abs) = wiki_closer.find(segment, content_start) {
                let inner = &segment[content_start..close_abs];
                let end = close_abs + 2;
                if !inner.is_empty() {
                    let (path_part, alias) = match inner.find('|') {
                        Some(idx) => (
                            inner[..idx].trim().to_string(),
                            Some(inner[idx + 1..].to_string()),
                        ),
                        None => (inner.trim().to_string(), None),
                    };
                    let (path, subpath) = split_subpath(&path_part);
                    if !path.is_empty() {
                        links.push(LinkRef {
                            start: if embed { i - 1 } else { i },
                            end,
                            embed,
                            original: segment[if embed { i - 1 } else { i }..end].to_string(),
                            path,
                            subpath,
                            alias,
                            wiki: true,
                            angled: false,
                        });
                    }
                }
                i = end;
                continue;
            }
            i += 2;
            continue;
        }

        // Markdown link or embed: `[display](target)`.
        if bytes[i] == b'[' && i >= last_no_md_link_before {
            let embed = i > 0 && bytes[i - 1] == b'!';
            let mut close = i + 1;
            while close < bytes.len() && bytes[close] != b']' && bytes[close] != b'\n' {
                close += 1;
            }
            if close < bytes.len()
                && bytes[close] == b']'
                && close + 1 < bytes.len()
                && bytes[close + 1] == b'('
            {
                let target_start = close + 2;
                let mut target_end = target_start;
                while target_end < bytes.len()
                    && bytes[target_end] != b')'
                    && bytes[target_end] != b'\n'
                {
                    target_end += 1;
                }
                if target_end < bytes.len() && bytes[target_end] == b')' {
                    let raw_target = &segment[target_start..target_end];
                    let (angled, unwrapped) = unwrap_angled(raw_target);
                    let (path, subpath) = split_subpath(&unwrapped);
                    if !path.is_empty() {
                        let start = if embed { i - 1 } else { i };
                        links.push(LinkRef {
                            start,
                            end: target_end + 1,
                            embed,
                            original: segment[start..target_end + 1].to_string(),
                            path,
                            subpath,
                            alias: Some(segment[i + 1..close].to_string()),
                            wiki: false,
                            angled,
                        });
                    }
                    i = target_end + 1;
                    continue;
                }
            }
            last_no_md_link_before = (close + 1).min(bytes.len());
            i += 1;
            continue;
        }

        i += 1;
    }

    links
}

/// `<target>` wrappers carry spaces; unwrap and remember the shape. A
/// stray percent is not an escape and not a reason to lose the link.
fn unwrap_angled(raw: &str) -> (bool, String) {
    if raw.starts_with('<') && raw.ends_with('>') && raw.len() >= 2 {
        (true, raw[1..raw.len() - 1].to_string())
    } else {
        (false, raw.to_string())
    }
}

/// The replacement for one link. `standardize` writes the vault's own
/// wikilink form; otherwise the link's syntax is kept and only the path is
/// repaired (relative markdown-link path, shortest wikilink text).
pub fn replacement_for(
    link: &LinkRef,
    target_output: &str,
    from_output: &str,
    standardize: bool,
    index: &ImportedPathIndex,
) -> String {
    if standardize || link.wiki {
        // Wikilink form: shortest link text, alias kept where one was
        // written. A wikilink without an alias shows its own path as the
        // display text; do not turn that into an alias.
        let text = index.link_text_for(target_output, from_output);
        let mut out = String::new();
        if link.embed {
            out.push('!');
        }
        out.push_str("[[");
        out.push_str(&text);
        out.push_str(&link.subpath);
        let has_alias = link.alias.as_deref().is_some_and(|a| !a.is_empty());
        let same_display = has_alias && link.alias.as_deref() == Some(text.as_str());
        if has_alias && !same_display {
            out.push('|');
            out.push_str(link.alias.as_deref().unwrap_or(""));
        }
        out.push_str("]]");
        out
    } else {
        // Keep the markdown link, repair its target path.
        let relative = crate::markdown_output::relative_path(from_output, target_output);
        let path = format!("{relative}{}", link.subpath);
        let angled = link.angled
            || path
                .chars()
                .any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>'));
        let written = if angled { format!("<{path}>") } else { path };
        format!(
            "{}[{}]({})",
            if link.embed { "!" } else { "" },
            link.alias.as_deref().unwrap_or(""),
            written
        )
    }
}

/// Rewrite every resolvable link in one note's content. Runs outside
/// fenced code (which is code, not links). Links resolve in source
/// coordinates against the imported index; standardization normalizes
/// every resolvable note link (unchanged attachments stay as written),
/// while source-form imports repair only links whose target moved.
pub fn rewrite_links(
    content: &str,
    source_rel: &str,
    output_path: &str,
    standardize: bool,
    index: &ImportedPathIndex,
) -> String {
    crate::markdown_output::outside_markdown_fences(content, &mut |segment| {
        let links = collect_links(segment);
        if links.is_empty() {
            return segment.to_string();
        }

        let mut out = segment.to_string();
        // Replace from the back so earlier offsets stay valid.
        for link in links.iter().rev() {
            let Some(resolved) = resolve_link(index, source_rel, &link.path, output_path) else {
                continue;
            };
            let (target, moved) = match resolved {
                Resolved::Moved(target) => (target, true),
                Resolved::InPlace(target) => (target, false),
            };
            let target_is_note = target.to_ascii_lowercase().ends_with(".md");
            let should_rewrite = if standardize {
                moved || target_is_note
            } else {
                moved
            };
            if !should_rewrite {
                continue;
            }
            let replacement = replacement_for(link, &target, output_path, standardize, index);
            out.replace_range(link.start..link.end, &replacement);
        }
        out
    })
}
