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
//! the link's own syntax is kept and only its path is repaired. Links in
//! inline code are text and stay as written.

use crate::formats::html::links::percent_decode;
use crate::vault::VaultWriter;
use std::collections::{HashMap, HashSet};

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
    /// Lowercased paths of the vault files seen so far, imported or not,
    /// for shortest-linktext uniqueness.
    vault_files: HashSet<String>,
    /// Count of distinct `vault_files` sharing each lowercased stem.
    stem_counts: HashMap<String, usize>,
    /// The same for whole file names, extension included.
    name_counts: HashMap<String, usize>,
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
        self.count_stem(output);
    }

    /// Count a vault file for [`link_text_for`](Self::link_text_for).
    fn count_stem(&mut self, vault_path: &str) {
        // The app resolves links without regard to case.
        let path = vault_path.to_lowercase();
        let stem = stem_of(&path).to_string();
        let name = crate::vault::base_name(&path).to_string();
        if self.vault_files.insert(path) {
            *self.stem_counts.entry(stem).or_insert(0) += 1;
            *self.name_counts.entry(name).or_insert(0) += 1;
        }
    }

    /// Count the files the vault holds besides this import's, so a name an
    /// older note already has is not taken for unique. Dot-folders are not
    /// link targets and are left out.
    pub fn count_vault_files(&mut self, vault: &dyn VaultWriter, stop: &dyn Fn() -> bool) {
        // Same bounds as the source-id index: a pathological vault must not
        // stall or overflow an import.
        const MAX_FILES: usize = 200_000;
        const MAX_DEPTH: usize = 128;
        let mut stack = vec![(String::new(), 0usize)];
        let mut seen = 0usize;
        while let Some((folder, depth)) = stack.pop() {
            for name in vault.list_dir(&folder) {
                if name.starts_with('.') {
                    continue;
                }
                if seen >= MAX_FILES || stop() {
                    return;
                }
                seen += 1;
                let path = if folder.is_empty() {
                    name
                } else {
                    format!("{folder}/{name}")
                };
                if !vault.is_folder(&path) {
                    self.count_stem(&path);
                } else if depth < MAX_DEPTH {
                    stack.push((path, depth + 1));
                }
            }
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

    /// The link text the vault writes for a file: its name (a note's
    /// without `.md`) when that names no other vault file, otherwise its
    /// full vault path. Never a relative path: the app resolves a wikilink
    /// from the vault root, so `../README` finds nothing.
    pub fn link_text_for(&self, target_output: &str) -> String {
        let count = |counts: &HashMap<String, usize>, name: &str| {
            counts.get(&name.to_lowercase()).copied().unwrap_or(0)
        };
        let base = crate::vault::base_name(target_output);
        let Some(path) = target_output.strip_suffix(".md") else {
            let shared = count(&self.name_counts, base) > 1;
            return if shared { target_output } else { base }.to_string();
        };
        // `[[pic.png]]` opens the picture before a note `pic.png.md`.
        let stem = stem_of(base);
        let shared = count(&self.stem_counts, stem) > 1 || count(&self.name_counts, stem) > 0;
        let text = if !shared {
            stem
        } else if self.vault_files.contains(&path.to_lowercase()) {
            // The picture is right beside the note, at this very path.
            target_output
        } else {
            path
        };
        text.to_string()
    }
}

/// A vault path's file name without its final extension.
fn stem_of(path: &str) -> &str {
    let base = crate::vault::base_name(path);
    match base.rfind('.') {
        Some(dot) if dot > 0 => &base[..dot],
        _ => base,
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

/// Resolve a link in source coordinates: relative to the linking note's
/// source folder, or from the source root for `/absolute` links, with each
/// note extension tried (the reference's `resolveImportedLink`). A note
/// beside the linking one wins over one of the same name at the root. A
/// Markdown target is tried as written, then percent-decoded: `My%20Note.md`
/// usually names `My Note.md`, but can be a file's real name.
fn resolve_link(
    index: &ImportedPathIndex,
    source_rel: &str,
    link: &LinkRef,
    output_path: &str,
) -> Option<Resolved> {
    let decoded = percent_decode(&link.path);
    let mut spellings = vec![link.path.as_str()];
    if !link.wiki && decoded != link.path {
        spellings.push(&decoded);
    }
    let source_folder = parent_tree_path(source_rel);
    for parent in [source_folder.as_str(), ""] {
        for link_path in &spellings {
            let parent = if link_path.starts_with('/') {
                ""
            } else {
                parent
            };
            let candidate = resolve_tree_path(parent, link_path);
            let target = index.get(&candidate).or_else(|| {
                NOTE_EXTS
                    .iter()
                    .find_map(|extension| index.get(&format!("{candidate}.{extension}")))
            });
            let Some(target) = target else {
                continue;
            };
            return Some(if path_changed(link_path, output_path, target) {
                Resolved::Moved(target.clone())
            } else {
                Resolved::InPlace(target.clone())
            });
        }
    }
    None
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

/// The inline code spans of a segment: the offset each opens at, to the
/// offset one past it. A run of backticks opens a span only when a run of
/// the same length follows in its paragraph. Runs are matched from the back,
/// with the nearest later run of each length at hand, so many unclosed ones
/// stay linear.
fn code_spans(segment: &str) -> HashMap<usize, usize> {
    let bytes = segment.as_bytes();
    // `(start, length)`, with an empty run at each paragraph break.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut offset = 0usize;
    for line in segment.split_inclusive('\n') {
        if line.trim().is_empty() {
            runs.push((offset, 0));
        }
        let end = offset + line.len();
        let mut i = offset;
        while i < end {
            let start = i;
            while i < end && bytes[i] == b'`' {
                i += 1;
            }
            if i > start {
                runs.push((start, i - start));
            } else {
                i += 1;
            }
        }
        offset = end;
    }

    let mut spans = HashMap::new();
    let mut later: HashMap<usize, usize> = HashMap::new();
    for &(start, len) in runs.iter().rev() {
        if len == 0 {
            later.clear();
            continue;
        }
        // An escaped backtick is text and does not count towards an opener.
        let slashes = bytes[..start]
            .iter()
            .rev()
            .take_while(|b| **b == b'\\')
            .count();
        let escaped = slashes % 2;
        if let Some(close) = later.get(&(len - escaped)) {
            spans.insert(start + escaped, close + len - escaped);
        }
        later.insert(len, start);
    }
    spans
}

/// Which lines of a segment belong to a pipe table: every line that starts
/// with a pipe, and the rows around a delimiter row (`a | b` / `--|--`).
fn table_lines(segment: &str) -> Vec<bool> {
    let mut table: Vec<bool> = Vec::new();
    let mut in_table = false;
    for line in segment.split('\n') {
        // Tables also sit in quotes and callouts.
        let line = line.trim_start_matches([' ', '\t', '>']).trim_end();
        let is_delimiter_row = line.contains('|')
            && line.contains('-')
            && line
                .chars()
                .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'));
        if line.is_empty() {
            in_table = false;
        } else if is_delimiter_row {
            in_table = true;
            if let Some(header) = table.last_mut() {
                *header = true;
            }
        }
        table.push(in_table || line.starts_with('|'));
    }
    table
}

/// Collect the wikilinks and markdown links of one (unfenced) segment,
/// leaving out those shown as inline code.
pub fn collect_links(segment: &str) -> Vec<LinkRef> {
    let mut links = Vec::new();
    let bytes = segment.as_bytes();
    let mut wiki_closer = crate::scan::ForwardFind::new("]]");
    let mut last_no_md_link_before = 0usize;
    let code = code_spans(segment);
    let mut i = 0usize;

    while i < bytes.len() {
        if let Some(end) = code.get(&i) {
            i = *end;
            continue;
        }
        if bytes[i] == b'[' && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            // Wikilink (or embed).
            let embed = i > 0 && bytes[i - 1] == b'!';
            let content_start = i + 2;
            if let Some(close_abs) = wiki_closer.find(segment, content_start) {
                let inner = &segment[content_start..close_abs];
                let end = close_abs + 2;
                if !inner.is_empty() {
                    let (path_part, alias) = match inner.find('|') {
                        // Obsidian writes `\|` in a table cell.
                        Some(idx) => (
                            inner[..idx]
                                .strip_suffix('\\')
                                .unwrap_or(&inner[..idx])
                                .trim()
                                .to_string(),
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
/// repaired (relative markdown-link path, shortest wikilink text). On a
/// table row (`in_table`) a link that needs an alias is written as a
/// Markdown link, since the wikilink's pipe would end the cell.
pub fn replacement_for(
    link: &LinkRef,
    target_output: &str,
    from_output: &str,
    standardize: bool,
    in_table: bool,
    index: &ImportedPathIndex,
) -> String {
    // Readers percent-decode a Markdown destination, and take a wikilink's
    // as it is.
    let markdown_link = |path: &str| {
        let path = path.replace('%', "%25");
        let path = if link.wiki {
            path + &link.subpath.replace('%', "%25")
        } else {
            path + &link.subpath
        };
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
    };
    if standardize || link.wiki {
        // Wikilink form: shortest link text, alias kept where one was
        // written. A wikilink without an alias shows its own path as the
        // display text; do not turn that into an alias.
        let text = index.link_text_for(target_output);
        let alias = link
            .alias
            .as_deref()
            .filter(|alias| !alias.is_empty() && *alias != text);
        if in_table && alias.is_some() {
            // From the vault root, like the wikilink it stands in for.
            return markdown_link(target_output);
        }
        let mut out = String::new();
        if link.embed {
            out.push('!');
        }
        out.push_str("[[");
        out.push_str(&text);
        let decoded = percent_decode(&link.subpath);
        if link.wiki || decoded.contains(['|', '[', ']', '\n']) {
            out.push_str(&link.subpath);
        } else {
            out.push_str(&decoded);
        }
        if let Some(alias) = alias {
            out.push('|');
            out.push_str(alias);
        }
        out.push_str("]]");
        out
    } else {
        // Keep the markdown link, repair its target path.
        markdown_link(&crate::markdown_output::relative_path(
            from_output,
            target_output,
        ))
    }
}

/// Rewrite every resolvable link in one note's content. Runs outside
/// fenced and inline code (which is code, not links). Links resolve in source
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

        let table = table_lines(segment);
        // The line `counted` is on; the links come in document order.
        let (mut line, mut counted) = (0usize, 0usize);
        let mut out = String::with_capacity(segment.len());
        let mut copied = 0usize;
        for link in &links {
            line += segment.as_bytes()[counted..link.start]
                .iter()
                .filter(|b| **b == b'\n')
                .count();
            counted = link.start;
            let Some(resolved) = resolve_link(index, source_rel, link, output_path) else {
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
            let in_table = table.get(line).copied().unwrap_or(false);
            out.push_str(&segment[copied..link.start]);
            out.push_str(&replacement_for(
                link,
                &target,
                output_path,
                standardize,
                in_table,
                index,
            ));
            copied = link.end;
        }
        out.push_str(&segment[copied..]);
        out
    })
}
