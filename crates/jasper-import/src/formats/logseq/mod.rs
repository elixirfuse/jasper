//! Logseq graph folders (journals/ + pages/ + assets/): pages become
//! notes under the output folder, journals join the daily-notes shape,
//! block ids become anchors, and links retarget across the imported
//! graph. Port of the reference `logseq.ts` importer plus its
//! `logseq/` converter modules.

mod assets;
mod block_ids;
mod blocks;
mod codescope;
mod config;
mod de_outline;
mod journals;
mod links;
mod normalize;
mod paths;
mod pipeline;
mod properties;
mod tasks;

#[cfg(test)]
#[path = "importer_tests.rs"]
mod tests;

#[cfg(test)]
mod hostile_tests;

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::base::{AttachmentVerdict, ImporterBase, NoteWrite};
use crate::formats::{FormatId, FormatImporter};
use crate::markdown_output::{format_markdown, markdown_output_for};
use crate::model::{SourceEntry, SourceFile, SourceRoot};
use crate::options::{DuplicateHandling, ImportOptions};
use crate::scan::ForwardFind;
use crate::time::FileTimes;
use crate::util;
use crate::vault::VaultWriter;
use block_ids::BlockRefTarget;
use config::{default_logseq_config, parse_logseq_config, GraphConfig};
use links::{LinkIndex, PlannedPageLink};
use paths::{namespace_to_path, FilenameFormat};
use pipeline::{
    convert_local, index_page_aliases, is_body_empty, ConversionRuntime, LocalResult, LogseqOptions,
};
use properties::properties_yaml;
use std::collections::{HashMap, HashSet};

/// One markdown file of the graph with its graph-relative path.
struct GraphFile {
    file: SourceFile,
    path: String,
}

/// The whole graph as the import reads it.
struct GraphSource {
    name: String,
    files: Vec<GraphFile>,
    by_path: HashMap<String, usize>,
    has_whiteboards: bool,
    config: GraphConfig,
}

/// One note the import plans to write.
struct SourceNote {
    path: String,
    logical_name: String,
    owns_folder: bool,
    source_names: Vec<String>,
    filename_format: FilenameFormat,
    parent: String,
    title: String,
    source_id: String,
    local: LocalResult,
    planned: String,
    times: FileTimes,
    asset_targets: HashMap<String, Option<String>>,
}

/// Importer for Logseq graph folders.
pub struct LogseqImporter;

/// Frontmatter key recording where each imported note came from.
const ID_PROPERTY: &str = "logseq-source";
/// The daily-notes defaults (the reference reads the destination's
/// daily-notes plugin settings; this engine always uses its defaults,
/// which keep ISO dates in a `Journals` folder).
const DAILY_NOTES_FOLDER: &str = "Journals";

fn without_markdown_extension(path: &str) -> String {
    if let Some(stripped) = path.strip_suffix(".md") {
        return stripped.to_string();
    }
    if path.len() >= 3 && path.ends_with(".md") || path.to_lowercase().ends_with(".md") {
        return path[..path.len() - 3].to_string();
    }
    path.to_string()
}

fn graph_basename(path: &str) -> String {
    match path.rfind('/') {
        Some(idx) => path[idx + 1..].to_string(),
        None => path.to_string(),
    }
}

fn join_path(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|part| !part.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("/")
}

/// `normalizeTreePath`: resolve `.`/`..`, drop empty segments.
fn normalize_tree_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            parts.pop();
        } else {
            parts.push(part);
        }
    }
    parts.join("/")
}

fn parent_tree_path(path: &str) -> String {
    match path.rfind('/') {
        Some(idx) => path[..idx].to_string(),
        None => String::new(),
    }
}

/// Case-insensitive `directory/` prefix check without slicing `path` by a
/// byte length computed on a Unicode-lowercased copy.
fn relative_to_graph_directory(path: &str, directory: &str) -> Option<String> {
    let dir_parts: Vec<String> = directory
        .trim_end_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect();
    if dir_parts.is_empty() {
        return None;
    }
    let path_parts: Vec<&str> = path.split('/').collect();
    if path_parts.len() <= dir_parts.len() {
        return None;
    }
    let matched = path_parts[..dir_parts.len()]
        .iter()
        .zip(&dir_parts)
        .all(|(p, d)| p.to_lowercase() == *d);
    matched.then(|| path_parts[dir_parts.len()..].join("/"))
}

fn decoded_path(path: &str) -> String {
    paths::decode_logseq_name(path)
}

fn strip_parent_runs(path: &str) -> String {
    let mut result = path;
    while let Some(stripped) = result.strip_prefix("../") {
        result = stripped;
    }
    result.to_string()
}

/// Merge the `logseq-source` provenance key into the frontmatter: the
/// first key of an existing block, or a fresh block.
fn apply_source_id(content: &str, source_id: &str) -> String {
    if is_frontmatter_block(content) {
        let mut out = String::with_capacity(content.len() + source_id.len() + 24);
        out.push_str("---\n");
        out.push_str(ID_PROPERTY);
        out.push_str(": ");
        out.push_str(&quote_yaml_scalar(source_id));
        out.push('\n');
        out.push_str(&content[4..]);
        return out;
    }
    format!(
        "---\n{ID_PROPERTY}: {}\n---\n",
        quote_yaml_scalar(source_id)
    ) + content
}

/// Whether the content opens with a closed `---` YAML block (a bare
/// `---` line that never closes is a horizontal rule, not frontmatter).
fn is_frontmatter_block(content: &str) -> bool {
    let Some(rest) = content.strip_prefix("---\n") else {
        return false;
    };
    rest.split('\n')
        .any(|line| line.trim_end_matches('\r') == "---")
}

fn quote_yaml_scalar(value: &str) -> String {
    let needs_quoting = value.contains(": ")
        || value.ends_with(':')
        || value.starts_with('"')
        || value.starts_with('\'')
        || value.starts_with('#')
        || value.contains('\n')
        || value.contains('\r');
    if needs_quoting {
        let mut out = String::with_capacity(value.len() + 2);
        out.push('"');
        for c in value.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                _ => out.push(c),
            }
        }
        out.push('"');
        out
    } else {
        value.to_string()
    }
}

/// Template variables exposing the source id.
fn template_vars(source_id: &str) -> serde_json::Map<String, serde_json::Value> {
    let mut vars = serde_json::Map::new();
    vars.insert(
        "sourceId".to_string(),
        serde_json::Value::String(source_id.to_string()),
    );
    let mut source = serde_json::Map::new();
    source.insert(
        "id".to_string(),
        serde_json::Value::String(source_id.to_string()),
    );
    vars.insert("source".to_string(), serde_json::Value::Object(source));
    vars
}

/// Strip `{{cloze X}}` to X and bare `#card` markers.
fn strip_flashcard_markup(segment: &str) -> String {
    // ASCII-only lowering keeps byte offsets shared with the original:
    // Unicode lowering changes lengths (`İ` grows a byte) and panicked.
    let lower = segment.to_ascii_lowercase();
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(segment.len());
    let mut closer = ForwardFind::new("}}");
    let mut i = 0usize;
    while i < bytes.len() {
        if lower[i..].starts_with("{{cloze") {
            let after = i + "{{cloze".len();
            let ws = lower[after..].len() - lower[after..].trim_start_matches([' ', '\t']).len();
            if ws > 0 {
                if let Some(close) = closer.find(&lower, after).map(|p| p - after) {
                    // The keyword's `\s+` is part of the match, so the
                    // kept text starts after it.
                    out.push_str(&segment[after + ws..after + close]);
                    i = after + close + 2;
                    continue;
                }
            }
        }
        // `(^|\s)#card\b` — drop the marker, keep its leading space.
        if lower[i..].starts_with("#card") {
            let boundary_before =
                i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'\n' | b'(' | b'[');
            let boundary_after = match bytes.get(i + 5) {
                None => true,
                Some(c) => !(c.is_ascii_alphanumeric() || *c == b'_'),
            };
            if boundary_before && boundary_after {
                i += 5;
                continue;
            }
        }
        let ch_len = segment[i..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        out.push_str(&segment[i..i + ch_len]);
        i += ch_len;
    }
    out
}

impl LogseqImporter {
    /// Walk the single picked graph folder into flat graph files.
    fn walk(&self, source: &SourceRoot, ctx: &ImportContext) -> Option<GraphSource> {
        let folders = source.folders();
        let root = match folders.len() {
            1 => folders[0],
            _ => {
                ctx.report_message("Pick one Logseq graph folder to import.");
                return None;
            }
        };

        let mut files: Vec<GraphFile> = Vec::new();
        let mut has_whiteboards_folder = false;
        for entry in &root.children {
            if let SourceEntry::Folder(folder) = entry {
                if folder.name.to_lowercase() == "whiteboards" {
                    has_whiteboards_folder = true;
                    continue;
                }
            }
            Self::walk_items(entry, "", &mut files);
        }

        let mut by_path = HashMap::new();
        for (index, entry) in files.iter().enumerate() {
            by_path.insert(entry.path.to_lowercase(), index);
        }
        let config = match files
            .iter()
            .find(|entry| entry.path.to_lowercase() == "logseq/config.edn")
        {
            Some(config_file) => match config_file.file.read_text() {
                Ok(text) => parse_logseq_config(&text),
                Err(err) => {
                    ctx.report_failed_err("logseq/config.edn", err);
                    default_logseq_config()
                }
            },
            None => default_logseq_config(),
        };
        let whiteboards_prefix = format!("{}/", config.whiteboards_directory.to_lowercase());
        let has_whiteboards = has_whiteboards_folder
            || files
                .iter()
                .any(|entry| entry.path.to_lowercase().starts_with(&whiteboards_prefix));
        Some(GraphSource {
            name: root.name.clone(),
            files,
            by_path,
            has_whiteboards,
            config,
        })
    }

    fn walk_items(entry: &SourceEntry, parent: &str, files: &mut Vec<GraphFile>) {
        match entry {
            SourceEntry::File(file) => {
                let path = if parent.is_empty() {
                    file.name.clone()
                } else {
                    format!("{parent}/{}", file.name)
                };
                files.push(GraphFile {
                    file: file.clone(),
                    path: normalize_tree_path(&path),
                });
            }
            SourceEntry::Folder(folder) => {
                let path = if parent.is_empty() {
                    folder.name.clone()
                } else {
                    format!("{parent}/{}", folder.name)
                };
                for child in &folder.children {
                    Self::walk_items(child, &path, files);
                }
            }
        }
    }

    /// The markdown files under the graph's pages and journals roots.
    fn note_entries<'a>(&self, graph: &'a GraphSource) -> Vec<&'a GraphFile> {
        graph
            .files
            .iter()
            .filter(|entry| {
                entry.file.extension == "md"
                    && (relative_to_graph_directory(&entry.path, &graph.config.pages_directory)
                        .is_some()
                        || relative_to_graph_directory(
                            &entry.path,
                            &graph.config.journals_directory,
                        )
                        .is_some())
            })
            .collect()
    }

    /// The names of pages that have pages beneath them, in lower case.
    fn namespaces(&self, entries: &[&GraphFile], graph: &GraphSource) -> HashSet<String> {
        let mut namespaces = HashSet::new();
        for entry in entries {
            if relative_to_graph_directory(&entry.path, &graph.config.journals_directory).is_some()
            {
                continue;
            }
            let name = namespace_to_path(&entry.file.basename, graph.config.filename_format)
                .to_lowercase();
            let mut parent = parent_tree_path(&name);
            while !parent.is_empty() {
                namespaces.insert(parent.clone());
                parent = parent_tree_path(&parent);
            }
        }
        namespaces
    }

    /// Where the note lands and what names it answers to.
    fn desired_note(
        &self,
        entry: &GraphFile,
        graph: &GraphSource,
        output_root: &str,
        namespaces: &HashSet<String>,
        options: &LogseqOptions,
    ) -> DesiredNote {
        let journal_path =
            relative_to_graph_directory(&entry.path, &graph.config.journals_directory);
        let logical_name: String;
        let mut source_names: Vec<String>;
        let mut owns_folder = false;
        let parent: String;

        if let Some(journal_path) = journal_path {
            let source_stem = without_markdown_extension(&journal_path);
            let iso = journals::journal_filename_to_iso(
                &source_stem,
                graph.config.journal_file_name_format.as_deref(),
            );
            logical_name = iso.clone().unwrap_or_else(|| source_stem.clone());
            source_names = vec![logical_name.clone()];
            if let Some(iso) = &iso {
                source_names.push(iso.clone());
                if let Some(title_format) = &graph.config.journal_page_title_format {
                    if let Some(formatted) =
                        journals::format_iso_with_logseq_format(iso, title_format)
                    {
                        source_names.push(formatted);
                    }
                }
            }
            let journal_root = if options.use_daily_notes {
                DAILY_NOTES_FOLDER.to_string()
            } else {
                join_path(&[output_root, DAILY_NOTES_FOLDER])
            };
            let logical_parent =
                util::sanitize_file_path(&parent_tree_path(&logical_name), &journal_root);
            parent = join_path(&[&journal_root, &logical_parent]);
        } else {
            logical_name = namespace_to_path(&entry.file.basename, graph.config.filename_format);
            source_names = vec![logical_name.clone()];
            let page_root = output_root;
            // A page with pages beneath it goes inside their folder,
            // where the file explorer keeps it beside them.
            owns_folder = namespaces.contains(&logical_name.to_lowercase());
            let folder = if owns_folder {
                logical_name.clone()
            } else {
                parent_tree_path(&logical_name)
            };
            let logical_parent = util::sanitize_file_path(&folder, page_root);
            parent = join_path(&[page_root, &logical_parent]);
        }

        // `[...new Set(sourceNames)]` — first occurrence wins.
        let mut seen: HashSet<String> = HashSet::new();
        source_names.retain(|name| seen.insert(name.clone()));

        DesiredNote {
            path: entry.path.clone(),
            title: graph_basename(&logical_name.clone()),
            logical_name,
            owns_folder,
            source_names,
            filename_format: graph.config.filename_format,
            parent,
            source_id: format!("{}/{}", graph.name, entry.path),
        }
    }

    /// The graph file an asset reference points at.
    fn resolve_graph_asset<'a>(
        &self,
        graph: &'a GraphSource,
        note_path: &str,
        source_path: &str,
    ) -> Option<&'a GraphFile> {
        let clean = decoded_path(
            source_path
                .trim()
                .trim_start_matches('<')
                .trim_end_matches('>'),
        );
        let relative = normalize_tree_path(&join_path(&[&parent_tree_path(note_path), &clean]));
        graph
            .by_path
            .get(&relative.to_lowercase())
            .or_else(|| {
                graph
                    .by_path
                    .get(&normalize_tree_path(&strip_parent_runs(&clean)).to_lowercase())
            })
            .map(|index| &graph.files[*index])
    }

    /// The path a planned write would land at, honoring this run's
    /// claims (the write pass later lands on exactly these paths). In
    /// `create-copy` mode any taken name suffixes; skip/update keep or
    /// update the note at its desired path, so only a same-run claim
    /// needs a sibling.
    fn plan_free_path(
        base: &ImporterBase,
        vault: &dyn VaultWriter,
        claimed: &HashSet<String>,
        parent: &str,
        name: &str,
        create_copy: bool,
    ) -> String {
        let at = |candidate: &str| -> String {
            if parent.is_empty() {
                candidate.to_string()
            } else {
                format!("{parent}/{candidate}")
            }
        };
        let taken = |candidate: &str| -> bool {
            claimed.contains(candidate) || base.is_taken(vault, candidate)
        };
        let desired = at(name);
        if create_copy {
            if !taken(&desired) {
                return desired;
            }
        } else if !claimed.contains(&desired) {
            return desired;
        }
        let (stem, ext) = match name.rfind('.') {
            Some(idx) if idx > 0 => (&name[..idx], &name[idx..]),
            _ => (name, ""),
        };
        for n in 1..100_000u32 {
            let candidate = at(&format!("{stem} {n}{ext}"));
            if !taken(&candidate) {
                return candidate;
            }
        }
        desired
    }

    /// Resolve one note's final markdown; `None` skips it as empty.
    fn resolve_note(
        &self,
        note: &SourceNote,
        block_index: &HashMap<String, BlockRefTarget>,
        alias_map: &HashMap<String, String>,
        link_plans: &HashMap<String, PlannedPageLink>,
        options: &LogseqOptions,
        ctx: &ImportContext,
    ) -> Option<String> {
        let mut body = Self::apply_flashcard_option(&note.local.body, options);
        body = block_ids::resolve_block_refs(&body, block_index);
        body = links::rewrite_alias_references(&body, &LinkIndex { alias_map });
        let drop_tags: HashSet<String> = if options.flashcards {
            HashSet::new()
        } else {
            ["card".to_string()].into_iter().collect()
        };
        body = links::convert_tags(&body, &drop_tags);
        body = links::rewrite_planned_page_links(&body, link_plans, note.filename_format);
        body = if options.flatten_outlines {
            de_outline::de_outline(&body)
        } else {
            body
        };
        let filename_format = note.filename_format;
        let yaml = properties_yaml(&note.local.page.properties, &mut |value| {
            // The body's date links were converted in `convert_local`.
            let value = journals::convert_journal_date_links(value);
            links::rewrite_planned_page_links(&value, link_plans, filename_format)
        });
        if is_body_empty(&yaml, &body) {
            ctx.report_skipped(&note.path, Some("the page is empty".to_string()));
            return None;
        }
        let content = if yaml.is_empty() {
            format!("{body}\n")
        } else {
            format!("{yaml}\n\n{body}\n")
        };
        Some(apply_source_id(&content, &note.source_id))
    }

    fn apply_flashcard_option(body: &str, options: &LogseqOptions) -> String {
        if options.flashcards {
            return body.to_string();
        }
        codescope::outside_markdown_code(body, &mut |segment| strip_flashcard_markup(segment))
    }

    fn link_plans(notes: &[SourceNote]) -> HashMap<String, PlannedPageLink> {
        let mut plans: HashMap<String, PlannedPageLink> = HashMap::new();
        let mut basenames: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, note) in notes.iter().enumerate() {
            let target = without_markdown_extension(&note.planned);
            let source_base = graph_basename(&note.logical_name);
            let target_base = graph_basename(&target);
            for source_name in &note.source_names {
                let display = graph_basename(source_name);
                // The path of a page inside its own folder repeats its
                // name.
                let display =
                    if !note.owns_folder && display.to_lowercase() == target_base.to_lowercase() {
                        None
                    } else {
                        Some(display)
                    };
                plans.insert(
                    source_name.to_lowercase(),
                    PlannedPageLink {
                        target: target.clone(),
                        display,
                    },
                );
            }
            basenames
                .entry(source_base.to_lowercase())
                .or_default()
                .push(index);
        }
        for (basename, matching) in basenames {
            let selected = matching.iter().find_map(|index| {
                let note = &notes[*index];
                (note.logical_name.to_lowercase() == basename).then_some(note)
            });
            let Some(selected) = selected else {
                continue;
            };
            if let Some(plan) = plans.get(&selected.logical_name.to_lowercase()) {
                plans.insert(basename, plan.clone());
            }
        }
        plans
    }

    fn known_pages(notes: &[SourceNote]) -> HashSet<String> {
        let mut known = HashSet::new();
        for note in notes {
            for source_name in &note.source_names {
                known.insert(source_name.to_lowercase());
                known.insert(graph_basename(source_name).to_lowercase());
            }
        }
        known
    }
}

struct DesiredNote {
    path: String,
    logical_name: String,
    owns_folder: bool,
    source_names: Vec<String>,
    filename_format: FilenameFormat,
    parent: String,
    title: String,
    source_id: String,
}

/// An attachment the import will copy once and link from many notes.
struct PlannedAsset {
    file: SourceFile,
    folder: String,
    name: String,
    path: String,
    write: AssetWrite,
}

/// What the write pass does at a planned attachment path.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AssetWrite {
    /// The path is free.
    Create,
    /// It holds an earlier import of this asset, older than the source.
    Update,
    /// It holds what the links should show.
    Keep,
}

impl FormatImporter for LogseqImporter {
    fn id(&self) -> FormatId {
        FormatId::Logseq
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["md"]
    }

    fn default_output_folder(&self) -> &'static str {
        "Logseq"
    }

    fn description(&self) -> &'static str {
        "Logseq graph folders (pages, journals, and assets)."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let Some(graph) = self.walk(source, ctx) else {
            return Ok(());
        };
        if graph.has_whiteboards {
            ctx.report_skipped(
                "whiteboards",
                Some("whiteboards are not part of a markdown vault".to_string()),
            );
        }

        let entries = self.note_entries(&graph);
        if entries.is_empty() {
            ctx.report_message("No markdown notes found in the graph's pages or journals.");
            return Ok(());
        }

        let base = ImporterBase::new(FormatId::Logseq, opts).with_source_ids(ID_PROPERTY, true);
        let output_root = base.resolve_output_folder(vault, self.default_output_folder())?;

        let option_map = opts.options_for("logseq");
        let options = LogseqOptions {
            use_daily_notes: ImportOptions::bool_option(&option_map, "useDailyNotes", true),
            flatten_outlines: ImportOptions::bool_option(&option_map, "flattenOutlines", false),
            queries: ImportOptions::bool_option(&option_map, "queries", true),
            flashcards: ImportOptions::bool_option(&option_map, "flashcards", true),
            time_tracking: ImportOptions::bool_option(&option_map, "timeTracking", false),
        };

        let namespaces = self.namespaces(&entries, &graph);
        // Claims for this run's planned writes. The write pass lands on
        // exactly these paths, so links generated against them agree.
        let mut note_claims: HashSet<String> = HashSet::new();
        let mut notes: Vec<SourceNote> = Vec::new();
        for entry in entries {
            if ctx.should_stop() {
                return Ok(());
            }
            ctx.status(format!("Processing {}", entry.path));
            let desired = self.desired_note(entry, &graph, &output_root, &namespaces, &options);
            let content = match entry.file.read_text() {
                Ok(content) => content,
                Err(err) => {
                    ctx.report_failed_err(&entry.path, err);
                    continue;
                }
            };
            // Attachment paths depend on every note's provisional claim.
            let runtime = ConversionRuntime {
                comma_separated_properties: &graph.config.comma_separated_properties,
                asset_target: Some(&|_: &assets::AssetRef| None),
            };
            let local = convert_local(&content, &options, &runtime);
            let times = entry.file.times();
            // An earlier import of this page (by id, then path) is updated
            // where it is, so links are planned against that file; a new
            // note gets a free path, as `write_note` will choose.
            let file_name = base.note_file_name(&desired.title, &desired.parent);
            let desired_path = if desired.parent.is_empty() {
                file_name.clone()
            } else {
                format!("{}/{file_name}", desired.parent)
            };
            let earlier = match opts.duplicates {
                DuplicateHandling::CreateCopy => None,
                _ => base
                    .previously_imported(vault, &desired_path, Some(&desired.source_id))
                    .filter(|path| !note_claims.contains(path)),
            };
            let planned = earlier.unwrap_or_else(|| {
                Self::plan_free_path(
                    &base,
                    vault,
                    &note_claims,
                    &desired.parent,
                    &file_name,
                    true,
                )
            });
            note_claims.insert(planned.clone());
            notes.push(SourceNote {
                path: desired.path,
                logical_name: desired.logical_name,
                owns_folder: desired.owns_folder,
                source_names: desired.source_names,
                filename_format: desired.filename_format,
                parent: desired.parent,
                title: desired.title,
                source_id: desired.source_id,
                local,
                planned,
                times,
                asset_targets: HashMap::new(),
            });
        }

        let note_claim_snapshot = note_claims.clone();
        let planned_assets = self.plan_assets(
            &graph,
            &mut notes,
            &base,
            vault,
            ctx,
            opts,
            &note_claim_snapshot,
        );
        note_claims.clear();

        if ctx.is_cancelled() {
            return Ok(());
        }

        // Rewrite asset links with their final targets.
        for note in &mut notes {
            let targets = note.asset_targets.clone();
            let linked = assets::convert_asset_links(
                &note.local.body,
                Some(&|asset: &assets::AssetRef| {
                    targets.get(&asset.source_path).cloned().flatten()
                }),
            );
            note.local.body = linked.content;
        }

        let link_plans = Self::link_plans(&notes);
        let known_pages = Self::known_pages(&notes);
        let mut block_index: HashMap<String, BlockRefTarget> = HashMap::new();
        let mut alias_map: HashMap<String, String> = HashMap::new();
        let mut ambiguous_aliases: HashSet<String> = HashSet::new();

        for note in &notes {
            let target = without_markdown_extension(&note.planned);
            let mut aliases = note.local.page.raw.clone();
            let title_is_logical = aliases
                .iter()
                .any(|(k, v)| k == "title" && v.to_lowercase() == note.logical_name.to_lowercase());
            if title_is_logical {
                aliases.retain(|(k, _)| k != "title");
            }
            index_page_aliases(
                &aliases,
                &target,
                &mut alias_map,
                &mut ambiguous_aliases,
                &known_pages,
            );
            for id in &note.local.ids {
                block_index.insert(
                    id.uuid.clone(),
                    BlockRefTarget {
                        page: target.clone(),
                        short_id: id.short_id.clone(),
                        text: id.text.clone(),
                    },
                );
            }
        }
        for alias in &ambiguous_aliases {
            alias_map.remove(alias);
        }

        let total = notes.len() as u64 + planned_assets.len() as u64;
        let mut done = 0u64;
        ctx.report_progress(done, total);
        for note in &notes {
            if ctx.should_stop() {
                return Ok(());
            }
            if let Some(final_content) =
                self.resolve_note(note, &block_index, &alias_map, &link_plans, &options, ctx)
            {
                // Apply the destination vault's markdown formatting
                // (four-space list indent), skipping frontmatter.
                let formatted =
                    format_markdown(&final_content, &markdown_output_for(false).indent_unit);
                match base.write_note(
                    ctx,
                    vault,
                    &note.parent,
                    &note.title,
                    &formatted,
                    NoteWrite {
                        source_id: Some(note.source_id.clone()),
                        times: note.times,
                        template_variables: Some(template_vars(&note.source_id)),
                    },
                ) {
                    Ok(outcome) => {
                        if outcome.written() {
                            ctx.report_note_success(outcome.path());
                        }
                    }
                    Err(err) => ctx.report_failed_err(&note.path, err),
                }
            }
            done += 1;
            ctx.report_progress(done, total);
        }

        for asset in &planned_assets {
            if ctx.should_stop() {
                return Ok(());
            }
            if asset.write != AssetWrite::Keep {
                match asset.file.read_bytes() {
                    Ok(bytes) => {
                        let times = asset.file.times();
                        // Exactly the path the notes link to. A file that
                        // appeared there since is not replaced.
                        let written =
                            if asset.write == AssetWrite::Create && vault.exists(&asset.path) {
                                base.write_attachment(
                                    ctx,
                                    vault,
                                    &asset.folder,
                                    &asset.name,
                                    &bytes,
                                    times,
                                )
                                .map(|_| ())
                            } else {
                                vault
                                    .write_file(&asset.path, &bytes, times)
                                    .map(|_| ctx.report_attachment_success(&asset.path))
                            };
                        if let Err(err) = written {
                            ctx.report_failed_err(&asset.file.name, err);
                        }
                    }
                    Err(err) => ctx.report_failed_err(&asset.file.name, err),
                }
            }
            done += 1;
            ctx.report_progress(done, total);
        }

        Ok(())
    }
}

impl LogseqImporter {
    /// Read each referenced asset once, place it by content, and
    /// record the path every note's link should point at.
    #[allow(clippy::too_many_arguments)]
    fn plan_assets(
        &self,
        graph: &GraphSource,
        notes: &mut [SourceNote],
        base: &ImporterBase,
        vault: &dyn VaultWriter,
        ctx: &ImportContext,
        opts: &ImportOptions,
        note_claims: &HashSet<String>,
    ) -> Vec<PlannedAsset> {
        let mut planned: Vec<PlannedAsset> = Vec::new();
        let mut by_source: HashMap<String, String> = HashMap::new(); // source key -> target path
        let mut planned_hashes: HashMap<String, (usize, [u8; 32])> = HashMap::new(); // target path -> (len, sha256)
        let mut failed_sources: HashSet<String> = HashSet::new();
        // Host input: sanitize like Samsung so `..`, illegal characters
        // and stray separators cannot shape the vault path.
        let attachments_folder = match opts.attachments_subfolder.as_deref() {
            Some(sub) if !sub.trim().is_empty() => util::sanitize_file_path(sub, ""),
            _ => String::new(),
        };

        for note in notes.iter_mut() {
            let references: Vec<assets::AssetRef> = note.local.assets.clone();
            for reference in references {
                if ctx.should_stop() {
                    return planned;
                }
                let note_path = note.path.clone();
                let Some(source) =
                    self.resolve_graph_asset(graph, &note_path, &reference.source_path)
                else {
                    note.asset_targets
                        .insert(reference.source_path.clone(), None);
                    ctx.report_skipped(
                        &reference.source_path,
                        Some(format!(
                            "asset not found in the graph (referenced from {})",
                            note.path
                        )),
                    );
                    continue;
                };

                let source_key = source.path.to_lowercase();
                if failed_sources.contains(&source_key) {
                    note.asset_targets
                        .insert(reference.source_path.clone(), None);
                    continue;
                }

                if let Some(path) = by_source.get(&source_key) {
                    note.asset_targets
                        .insert(reference.source_path.clone(), Some(path.clone()));
                    continue;
                }

                let data = match source.file.read_bytes() {
                    Ok(data) => data,
                    Err(err) => {
                        failed_sources.insert(source_key);
                        note.asset_targets
                            .insert(reference.source_path.clone(), None);
                        ctx.report_failed_err(&source.path, err);
                        continue;
                    }
                };
                let name = decoded_path(&reference.filename);
                let data_hash = (data.len(), crate::formats::onenote::sha2::digest(&data));
                let placed = Self::place_attachment(
                    base,
                    vault,
                    &attachments_folder,
                    &name,
                    &data,
                    data_hash,
                    source.file.times(),
                    opts.duplicates,
                    note_claims,
                    &planned_hashes,
                );
                by_source.insert(source_key, placed.path.clone());
                base.claim(&placed.path);
                planned_hashes.insert(placed.path.clone(), data_hash);
                planned.push(PlannedAsset {
                    file: source.file.clone(),
                    folder: attachments_folder.clone(),
                    name,
                    path: placed.path.clone(),
                    write: placed.write,
                });
                note.asset_targets
                    .insert(reference.source_path.clone(), Some(placed.path));
            }
        }

        planned
    }

    /// Where an attachment lands, walking `name`, `name 1`, `name 2`...:
    /// the first path that is free, already holds it, or holds its earlier
    /// import. The write pass follows this decision instead of making its
    /// own, or the links and the files disagree.
    #[allow(clippy::too_many_arguments)]
    fn place_attachment(
        base: &ImporterBase,
        vault: &dyn VaultWriter,
        folder: &str,
        name: &str,
        data: &[u8],
        data_hash: (usize, [u8; 32]),
        times: FileTimes,
        duplicates: DuplicateHandling,
        note_claims: &HashSet<String>,
        planned_hashes: &HashMap<String, (usize, [u8; 32])>,
    ) -> PlacedAttachment {
        let clean = util::sanitize_attachment_name(name, folder);
        let at = |candidate: &str| -> String {
            if folder.is_empty() {
                candidate.to_string()
            } else {
                format!("{folder}/{candidate}")
            }
        };
        let (stem, ext) = match clean.rfind('.') {
            Some(idx) if idx > 0 => (&clean[..idx], &clean[idx..]),
            _ => (clean.as_str(), ""),
        };
        for n in 0..100_000u32 {
            let path = if n == 0 {
                at(&clean)
            } else {
                at(&format!("{stem} {n}{ext}"))
            };
            // Same bytes under the same name are one file.
            if planned_hashes.get(&path) == Some(&data_hash) {
                return PlacedAttachment {
                    path,
                    write: AssetWrite::Keep,
                };
            }
            if note_claims.contains(&path) || base.has_claimed(&path) {
                continue;
            }
            let write = if vault.exists(&path) {
                match base.attachment_verdict(vault, &path, data, times) {
                    AttachmentVerdict::Another => continue,
                    AttachmentVerdict::Stale if duplicates == DuplicateHandling::Update => {
                        AssetWrite::Update
                    }
                    AttachmentVerdict::Same | AttachmentVerdict::Stale => AssetWrite::Keep,
                }
            } else {
                AssetWrite::Create
            };
            return PlacedAttachment { path, write };
        }
        PlacedAttachment {
            path: at(&clean),
            write: AssetWrite::Create,
        }
    }
}

struct PlacedAttachment {
    path: String,
    write: AssetWrite,
}
