//! Roam Research JSON exports (`.json` files holding an array of pages).
//!
//! One export file is one graph: pages become one note each under
//! `<output>/<graph name>/`, namespaced page titles become subfolders,
//! daily-note titles (`February 15th, 2024`) are renamed to the user's
//! daily-note format, block references and embeds resolve across pages,
//! attribute rows lift into frontmatter properties, and a table view over
//! those properties lands beside the graph folder. This is the port of the
//! reference `roam-json.ts` importer plus its `roam/` converter modules.

mod codescope;
mod convert;
mod dates;
mod json;
mod outline;
mod queries;
mod refs;

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::base::{ImporterBase, NoteWrite};
use crate::formats::{FormatId, FormatImporter};
use crate::model::{SourceFile, SourceRoot};
use crate::options::{DuplicateHandling, ImportOptions};
use crate::time::FileTimes;
use crate::util;
use crate::vault::VaultWriter;
use crate::yaml::Yaml;
use convert::is_table_marker;
use convert::{RoamOptions, RoamPageConverter, EMPTY_TITLE_REASON};
use json::{
    block_children, block_string, block_uid, is_page, page_children, page_create_time,
    page_edit_time, page_title, page_uid,
};
use refs::extract_block_reference_uids;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Where a defined block lives, so a reference can point at it.
#[derive(Debug, Clone)]
struct BlockLocation {
    page: String,
    anchor: String,
}

/// The ids a graph defines and the ids something mentions (`BlockIndex`).
#[derive(Default)]
struct BlockIndex {
    located: HashMap<String, BlockLocation>,
    mentioned: HashSet<String>,
}

impl BlockIndex {
    fn define(&mut self, id: &str, page: &str) {
        self.located.insert(
            id.to_string(),
            BlockLocation {
                page: page.to_string(),
                anchor: id.to_string(),
            },
        );
    }

    fn mention(&mut self, id: &str) {
        self.mentioned.insert(id.to_string());
    }

    fn is_referenced(&self, id: &str) -> bool {
        self.mentioned.contains(id) && self.located.contains_key(id)
    }

    fn resolve(&self, id: &str) -> Option<&BlockLocation> {
        self.located.get(id)
    }
}

/// One converted page ready to write.
pub(crate) struct ConvertedPage {
    /// Vault-relative note path, `.md` included.
    path: String,
    markdown: String,
    uid: Option<String>,
    created_ms: Option<i64>,
    modified_ms: Option<i64>,
}

/// What converting one graph produced.
pub(crate) struct ConvertedGraph {
    pages: Vec<ConvertedPage>,
    #[allow(dead_code)]
    attribute_names: Vec<String>,
    /// (page uid, reason) for pages that could not convert.
    failures: Vec<(String, String)>,
}

/// The graph-level converter (port of `roam/graph.ts`): names every page
/// once up front so files and links agree, indexes block ids across pages,
/// then renders each page.
pub(crate) struct RoamGraphConverter<'a> {
    opts: &'a RoamOptions,
    graph_folder: String,
    blocks: BlockIndex,
    note_names: HashMap<String, String>,
}

impl<'a> RoamGraphConverter<'a> {
    pub(crate) fn new(opts: &'a RoamOptions, graph_folder: impl Into<String>) -> Self {
        Self {
            opts,
            graph_folder: graph_folder.into(),
            blocks: BlockIndex::default(),
            note_names: HashMap::new(),
        }
    }

    /// Convert every page, in export order (`convert`). Pages that cannot
    /// name a file are reported as failures; the rest convert in order.
    pub(crate) fn convert(mut self, all_pages: &[Value]) -> ConvertedGraph {
        // Resolve names and cross-page references before rendering any page.
        self.name(all_pages);
        self.index(all_pages);

        let mut pages: Vec<ConvertedPage> = Vec::new();
        let mut positions: HashMap<String, usize> = HashMap::new();
        let mut attribute_names: Vec<String> = Vec::new();
        let mut seen_attributes: HashSet<String> = HashSet::new();
        let mut failures = Vec::new();

        for page_data in all_pages {
            if !is_page(page_data) {
                continue;
            }
            let page_name = self
                .note_names
                .get(page_title(page_data).unwrap_or_default());
            let Some(page_name) = page_name.filter(|name| !name.is_empty()) else {
                failures.push((
                    page_uid(page_data).unwrap_or_default().to_string(),
                    EMPTY_TITLE_REASON.to_string(),
                ));
                continue;
            };
            let filename = format!("{}/{page_name}.md", self.graph_folder);

            let mut converter = self.new_page_converter();
            let leading = self.leading_properties(page_data);
            let markdown =
                converter.json_to_markdown(&self.graph_folder, &filename, page_data, &leading);
            for name in converter.attribute_names {
                if seen_attributes.insert(name.clone()) {
                    attribute_names.push(name);
                }
            }

            let page = ConvertedPage {
                path: filename.clone(),
                markdown,
                uid: page_uid(page_data)
                    .filter(|uid| !uid.is_empty())
                    .map(str::to_string),
                created_ms: page_create_time(page_data),
                modified_ms: page_edit_time(page_data),
            };
            // Two source pages of one title share a note; the later one's
            // body is the one that stands (the reference's Map.set does).
            match positions.get(&filename) {
                Some(&at) => pages[at] = page,
                None => {
                    positions.insert(filename, pages.len());
                    pages.push(page);
                }
            }
        }

        ConvertedGraph {
            pages,
            attribute_names,
            failures,
        }
    }

    /// The frontmatter heading every page gets: the Roam uid under
    /// `roam-uid` (the reference importer's `idProperty`), then the
    /// timestamps.
    fn leading_properties(&self, page: &Value) -> Vec<(String, Yaml)> {
        let mut entries = Vec::new();
        if let Some(uid) = page_uid(page).filter(|uid| !uid.is_empty()) {
            entries.push(("roam-uid".to_string(), Yaml::Str(uid.to_string())));
        }
        if let Some(ms) = page_create_time(page) {
            entries.push((
                "created".to_string(),
                Yaml::Str(crate::time::iso8601_from_unix_ms(ms)),
            ));
        }
        if let Some(ms) = page_edit_time(page) {
            entries.push((
                "modified".to_string(),
                Yaml::Str(crate::time::iso8601_from_unix_ms(ms)),
            ));
        }
        entries
    }

    fn new_page_converter(&self) -> RoamPageConverter<'_> {
        // The closures hold borrowed pieces of `self` (not the local
        // reference binding), so the converter can outlive this call
        // while tied to the graph converter's borrow.
        let opts = self.opts;
        let blocks = &self.blocks;
        let note_names = &self.note_names;
        let graph_folder = &self.graph_folder;
        let resolve = move |uid: &str| {
            let location = blocks.resolve(uid)?;
            let target = if location.page.contains('/') {
                format!("{}/{page}", graph_folder, page = location.page)
            } else {
                location.page.clone()
            };
            Some(format!("{target}#^{}", location.anchor))
        };
        let referenced = move |uid: &str| blocks.is_referenced(uid);
        let page_name = move |title: &str| note_names.get(title).cloned();
        RoamPageConverter::new(
            opts,
            Some(Box::new(resolve)),
            Box::new(referenced),
            Some(Box::new(page_name)),
        )
    }

    /// Assigns unique note names once, so files and links use the same
    /// result (`name`).
    fn name(&mut self, pages: &[Value]) {
        let mut taken: HashSet<String> = HashSet::new();

        for page in pages {
            let Some(title) = page_title(page) else {
                continue;
            };
            if self.note_names.contains_key(title) {
                continue;
            }
            let mut wanted = self.note_name_for(title);
            if wanted.is_empty() {
                if title.trim().is_empty() {
                    continue;
                }
                // `Con` or `???`: a title no file can have still names a page.
                wanted = "Untitled".to_string();
            }
            let free = util::available_file_name(&wanted, |candidate| {
                taken.contains(&candidate.to_lowercase())
            });
            taken.insert(free.to_lowercase());
            self.note_names.insert(title.to_string(), free);
        }
    }

    /// Indexes every block id the graph defines and every id its strings
    /// mention (`index`). Table cells cannot carry anchors after
    /// conversion, so ids inside a table define nothing.
    fn index(&mut self, pages: &[Value]) {
        fn walk(index: &mut BlockIndex, page_name: &str, block: &Value, inside_table: bool) {
            let marker = block_string(block).map(is_table_marker).unwrap_or(false);
            if let Some(uid) = block_uid(block) {
                if !inside_table && !marker {
                    index.define(uid, page_name);
                }
            }
            if let Some(string) = block_string(block) {
                for uid in extract_block_reference_uids(string) {
                    index.mention(&uid);
                }
            }
            for child in block_children(block) {
                walk(index, page_name, child, inside_table || marker);
            }
        }

        for page in pages {
            let Some(title) = page_title(page) else {
                continue;
            };
            let Some(page_name) = self.note_names.get(title) else {
                continue;
            };
            let page_name = page_name.clone();
            for block in page_children(page) {
                walk(&mut self.blocks, &page_name, block, false);
            }
        }
    }

    /// A page title becomes a note name: sanitized with slashes kept
    /// (namespaced titles become folders), daily-note titles renamed to
    /// the user's format, then sanitized per path segment (`noteNameFor`).
    fn note_name_for(&self, title: &str) -> String {
        let named = dates::convert_date_string(
            &dates::sanitize_file_name_keep_path(title),
            &self.opts.dnp_format,
        )
        .trim()
        .to_string();
        util::sanitize_file_path(&named, &self.graph_folder)
    }
}

/// The importer for Roam Research.
pub struct RoamJsonImporter;

/// The key under `format_options` this format reads.
const OPTIONS_KEY: &str = "roam-json";

impl RoamJsonImporter {
    fn roam_options(opts: &ImportOptions) -> RoamOptions {
        let map = opts.options_for(OPTIONS_KEY);
        let mut roam = RoamOptions::defaults();
        if let Some(format) = ImportOptions::string_option(&map, "dnpFormat") {
            roam.dnp_format = format;
        }
        roam.de_outline = ImportOptions::bool_option(&map, "deOutline", roam.de_outline);
        roam.embed_block_references =
            ImportOptions::bool_option(&map, "embedBlockReferences", roam.embed_block_references);
        roam.drop_unresolved_references = ImportOptions::bool_option(
            &map,
            "dropUnresolvedReferences",
            roam.drop_unresolved_references,
        );
        roam.keep_attributes_in_outline = ImportOptions::bool_option(
            &map,
            "keepAttributesInOutline",
            roam.keep_attributes_in_outline,
        );
        roam.drop_queries = ImportOptions::bool_option(&map, "dropQueries", roam.drop_queries);
        roam.tags_as_links = ImportOptions::bool_option(&map, "tagsAsLinks", roam.tags_as_links);
        roam
    }

    /// Parse one export file into pages; `Err` names why it is not a page
    /// array (reported per file, never fatal).
    fn parse_pages(data: &str) -> std::result::Result<Vec<Value>, String> {
        const NOT_ROAM: &str = "not a Roam JSON export (expected an array of pages)";
        let parsed: Value = serde_json::from_str(data).map_err(|e| {
            // serde_json stops at 128 nested values (about 63 outline
            // levels) to keep the parse off the stack limit. Say so rather
            // than calling a deep but valid export "not a Roam export".
            if e.to_string().contains("recursion limit") {
                "Roam export nests blocks deeper than this importer supports (about 63 levels)"
                    .to_string()
            } else {
                NOT_ROAM.to_string()
            }
        })?;
        match parsed {
            Value::Array(pages) => Ok(pages),
            _ => Err(NOT_ROAM.to_string()),
        }
    }

    fn import_graph(
        &self,
        ctx: &ImportContext,
        base: &ImporterBase,
        opts: &RoamOptions,
        vault: &dyn VaultWriter,
        output_root: &str,
        file: &SourceFile,
    ) -> Result<()> {
        let graph_name = util::sanitize_file_name(&file.basename, output_root);
        let graph_folder = if output_root.is_empty() {
            graph_name.clone()
        } else {
            format!("{output_root}/{graph_name}")
        };
        vault.create_folder(&graph_folder)?;

        let data = file.read_text()?;
        let pages = match Self::parse_pages(&data) {
            Ok(pages) => pages,
            Err(reason) => {
                ctx.report_failed(&file.fullpath, Some(reason));
                return Ok(());
            }
        };

        let converted = RoamGraphConverter::new(opts, graph_folder.as_str()).convert(&pages);
        for (uid, reason) in &converted.failures {
            ctx.report_failed(uid, Some(reason.clone()));
        }

        let total = converted.pages.len() as u64;
        ctx.report_progress(0, total);
        for (index, page) in converted.pages.iter().enumerate() {
            if ctx.should_stop() {
                return Ok(());
            }
            let (parent, name) = split_note_path(&page.path);
            base.ensure_folder(vault, &parent)?;
            let times = FileTimes::from_millis(page.created_ms, page.modified_ms);
            let outcome = base.write_note(
                ctx,
                vault,
                &parent,
                &name,
                &page.markdown,
                NoteWrite {
                    source_id: page.uid.clone(),
                    times,
                    template_variables: None,
                },
            );
            match outcome {
                Ok(outcome) => {
                    if outcome.written() {
                        ctx.report_note_success(&page.path);
                    }
                }
                Err(err) => ctx.report_failed_err(&page.path, err),
            }
            ctx.report_progress(index as u64 + 1, total);
        }

        self.write_graph_base(
            ctx,
            base,
            vault,
            &graph_folder,
            &graph_name,
            &converted.attribute_names,
        );
        Ok(())
    }

    /// A table view over the graph's lifted attribute names, beside the
    /// graph folder (`writeGraphBase`). A graph using no attributes gets
    /// none.
    fn write_graph_base(
        &self,
        ctx: &ImportContext,
        base: &ImporterBase,
        vault: &dyn VaultWriter,
        graph_folder: &str,
        graph_name: &str,
        attribute_names: &[String],
    ) {
        if attribute_names.is_empty() {
            return;
        }
        let parent = crate::vault::parent_of(graph_folder).unwrap_or_default();
        let mut order = vec![Yaml::Str("file.name".to_string())];
        order.extend(attribute_names.iter().map(|name| Yaml::Str(name.clone())));
        let view = Yaml::Map(vec![
            ("type".to_string(), Yaml::Str("table".to_string())),
            ("name".to_string(), Yaml::Str("Table".to_string())),
            ("order".to_string(), Yaml::List(order)),
        ]);
        let view_doc = Yaml::Map(vec![
            (
                "filters".to_string(),
                Yaml::Str(format!("file.folder == \"{graph_folder}\"")),
            ),
            ("views".to_string(), Yaml::List(vec![view])),
        ]);
        let mut path = if parent.is_empty() {
            format!("{graph_name}.base")
        } else {
            format!("{parent}/{graph_name}.base")
        };
        // The user may have edited an earlier import's view, so Create a
        // copy writes beside it and Skip leaves it alone.
        if base.duplicates() == DuplicateHandling::CreateCopy {
            path = base.unique_path(vault, &parent, &format!("{graph_name}.base"));
        }
        if base.duplicates() == DuplicateHandling::Skip && vault.exists(&path) {
            ctx.report_skipped(&path, Some("already exists".to_string()));
            return;
        }
        if let Err(err) = vault.write_file(
            &path,
            crate::yaml::emit_document(&view_doc).as_bytes(),
            FileTimes::default(),
        ) {
            ctx.report_failed_err(&path, err);
        }
    }
}

/// `(parent folder, file name)` of a converted note path.
fn split_note_path(path: &str) -> (String, String) {
    match path.rfind('/') {
        Some(at) => (path[..at].to_string(), path[at + 1..].to_string()),
        None => (String::new(), path.to_string()),
    }
}

impl FormatImporter for RoamJsonImporter {
    fn id(&self) -> FormatId {
        FormatId::RoamJson
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["json"]
    }

    fn default_output_folder(&self) -> &'static str {
        "Roam"
    }

    fn description(&self) -> &'static str {
        "Roam Research JSON exports."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let base = ImporterBase::new(FormatId::RoamJson, opts).with_source_ids("roam-uid", true);
        let roam = Self::roam_options(opts);
        let output_root = base.resolve_output_folder(vault, self.default_output_folder())?;

        let files: Vec<&SourceFile> = source
            .files()
            .into_iter()
            .filter(|f| f.extension == "json")
            .collect();
        if files.is_empty() {
            ctx.report_message("No .json files were picked for the Roam import");
            return Ok(());
        }

        for file in files {
            if ctx.should_stop() {
                return Ok(());
            }
            if let Err(err) = self.import_graph(ctx, &base, &roam, vault, &output_root, file) {
                ctx.report_failed_err(&file.fullpath, err);
            }
        }
        Ok(())
    }
}

/// Collect every file under a directory, as `(relative path, contents)`.
#[cfg(test)]
fn walk_recordings(dir: &std::path::Path, prefix: &str, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).expect("recordings present") {
        let entry = entry.expect("readable");
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if path.is_dir() {
            walk_recordings(&path, &format!("{prefix}{name}/"), out);
        } else {
            let contents = std::fs::read_to_string(&path).expect("readable recording");
            out.push((format!("{prefix}{name}"), contents));
        }
    }
}

#[cfg(test)]
mod hostile_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SourceEntry;
    use crate::options::DuplicateHandling;
    use crate::vault::MemoryVaultWriter;
    use serde_json::json;

    const FIXTURE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/roam");

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{FIXTURE_DIR}/{name}"))
            .unwrap_or_else(|err| panic!("roam fixture at {FIXTURE_DIR}/{name}: {err}"))
    }

    fn pages_of(name: &str) -> Vec<Value> {
        serde_json::from_str(&fixture(name)).expect("fixture parses as a page array")
    }

    fn convert_with(
        name: &str,
        graph: &str,
        adjust: impl FnOnce(&mut RoamOptions),
    ) -> ConvertedGraph {
        let mut opts = RoamOptions::defaults();
        adjust(&mut opts);
        let pages = pages_of(name);
        RoamGraphConverter::new(&opts, graph).convert(&pages)
    }

    fn page_map(graph: &ConvertedGraph) -> HashMap<String, String> {
        graph
            .pages
            .iter()
            .map(|page| (page.path.clone(), page.markdown.clone()))
            .collect()
    }

    /// The importer adds the page id and timestamps to the frontmatter;
    /// the recordings predate that, so they are stripped before a diff.
    fn strip_importer_front_matter(content: &str) -> String {
        let Some(rest) = content.strip_prefix("---\n") else {
            return content.to_string();
        };
        let Some(end) = rest.find("\n---") else {
            return content.to_string();
        };
        let block = &rest[..end];
        let body = &rest[end + 1..];
        let kept: Vec<&str> = block
            .lines()
            .filter(|line| {
                !(line.starts_with("roam-uid:")
                    || line.starts_with("created:")
                    || line.starts_with("modified:"))
            })
            .collect();
        if kept.is_empty() {
            // Nothing of the page's own frontmatter remains; the body is
            // the note.
            return body.strip_prefix("---\n").unwrap_or(body).to_string();
        }
        format!("---\n{}\n{}\n", kept.join("\n"), body)
    }

    /// Every note a graph converts to must match its recording.
    fn assert_matches_recordings(graph_name: &str) {
        let graph = convert_with(&format!("{graph_name}.json"), graph_name, |_| {});
        let written = page_map(&graph);
        let mut recorded = Vec::new();
        let expected_dir = format!("{FIXTURE_DIR}/expected/{graph_name}");
        walk_recordings(std::path::Path::new(&expected_dir), "", &mut recorded);
        assert!(!recorded.is_empty(), "{graph_name} has recordings");
        for (relative, contents) in &recorded {
            let key = format!("{graph_name}/{relative}");
            let Some(mine) = written.get(&key) else {
                panic!(
                    "no note written at {key}; wrote {:?}",
                    written.keys().collect::<Vec<_>>()
                );
            };
            // My note also carries the importer's frontmatter; both sides
            // lose it, so the diff is page content only.
            let expected = strip_importer_front_matter(contents);
            assert_eq!(
                strip_importer_front_matter(mine).trim_end(),
                expected.trim_end(),
                "note {key} differs from the recording"
            );
        }
        assert_eq!(
            written.len(),
            recorded.len(),
            "{graph_name}: every page lands exactly once"
        );
    }

    #[test]
    fn converts_the_shapes_graph_to_the_recorded_notes() {
        assert_matches_recordings("shapes");
    }

    #[test]
    fn converts_the_help_graph_excerpt_to_the_recorded_notes() {
        assert_matches_recordings("help-graph-excerpt");
    }

    #[test]
    fn converts_the_small_test_graph_to_the_recorded_notes() {
        assert_matches_recordings("small-test-graph");
    }

    #[test]
    fn daily_note_pages_rename_and_links_follow() {
        let graph = convert_with("shapes.json", "shapes", |_| {});
        let written = page_map(&graph);
        // "January 1st, 2021" became the daily-notes format.
        assert!(written.contains_key("shapes/2021-01-01.md"));
        assert!(!written.keys().any(|k| k.contains("January")));
        // A link to a daily note converts the same way.
        assert!(written["shapes/2021-01-01.md"].contains("[[2021-01-02]]"));
        assert!(written["shapes/Queries.md"].contains("[[2021-01-01]]"));
        // A namespaced title became a folder, and its links name the note.
        assert!(written.contains_key("shapes/roam/css.md"));
    }

    #[test]
    fn collisions_keep_two_notes_and_links_name_the_written_one() {
        let pages = vec![
            json!({ "title": "A[B]", "uid": "p1", "children": [{ "string": "the first", "uid": "b1" }] }),
            json!({ "title": "AB", "uid": "p2", "children": [{ "string": "the second", "uid": "b2" }] }),
            json!({ "title": "Pointing", "uid": "p3", "children": [{ "string": "see [[AB]]", "uid": "b3" }] }),
        ];
        let opts = RoamOptions {
            de_outline: false,
            ..RoamOptions::defaults()
        };
        let graph = RoamGraphConverter::new(&opts, "g").convert(&pages);
        let written = page_map(&graph);
        assert!(written.contains_key("g/AB.md"));
        assert!(written.contains_key("g/AB 1.md"));
        assert_eq!(
            strip_importer_front_matter(&written["g/AB.md"]),
            "- the first"
        );
        assert_eq!(
            strip_importer_front_matter(&written["g/AB 1.md"]),
            "- the second"
        );
        // The link names the note that was written.
        assert_eq!(
            strip_importer_front_matter(&written["g/Pointing.md"]),
            "- see [[AB 1]]"
        );
    }

    #[test]
    fn a_long_title_link_names_the_cut_file_name() {
        let long = "Like optical illusions intellectual illusions can trick us into thinking something that is not actually there or true and even when we know they are there we still have to actively override our default perception to get at the truth behind it";
        let pages = vec![
            json!({ "title": long, "uid": "p1", "children": [{ "string": "body", "uid": "b1" }] }),
            json!({ "title": "Pointing", "uid": "p2", "children": [
                { "string": format!("see [[{long}]]"), "uid": "b2" },
            ]}),
        ];
        let opts = RoamOptions::defaults();
        let graph = RoamGraphConverter::new(&opts, "g").convert(&pages);
        let written = page_map(&graph);
        let pointing = &written["g/Pointing.md"];
        let named = pointing
            .split("[[")
            .nth(1)
            .and_then(|rest| rest.split("]]").next())
            .expect("a wikilink written");
        assert!(
            written.contains_key(&format!("g/{named}.md")),
            "the link names {named:?}, which is not among {:?}",
            written.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn references_into_tables_have_nowhere_to_reach() {
        let table = |uid: &str| {
            json!({ "string": "{{[[table]]}}", "uid": uid, "children": [
                { "string": "Cell", "uid": format!("{uid}-cell") },
            ]})
        };
        let pages = vec![
            json!({ "title": "Source", "uid": "p1", "children": [
                table("top"),
                { "string": "Under a block", "uid": "head", "children": [table("deep")] },
            ]}),
            json!({ "title": "Pointing", "uid": "p2", "children": [
                { "string": "a ((top)) b ((top-cell)) c ((deep)) d ((deep-cell))", "uid": "b1" },
            ]}),
        ];
        let opts = RoamOptions {
            de_outline: false,
            ..RoamOptions::defaults()
        };
        let graph = RoamGraphConverter::new(&opts, "g").convert(&pages);
        let written = page_map(&graph);
        assert_eq!(
            strip_importer_front_matter(&written["g/Pointing.md"]),
            "- a ((top)) b ((top-cell)) c ((deep)) d ((deep-cell))"
        );
    }

    #[test]
    fn keeping_the_outline_preserves_the_bullet_tree() {
        let graph = convert_with("shapes.json", "shapes", |opts| {
            opts.de_outline = false;
        });
        let written = page_map(&graph);
        assert_eq!(
            strip_importer_front_matter(&written["shapes/Tables.md"]).trim_end(),
            [
                "- A table whose cells each have one child",
                "",
                "| Name | Colour |",
                "| --- | --- |",
                "| Apple | Red |",
                "| Pear | Green |",
                "",
                "- A table where one cell covers several rows, and one row stops short",
                "",
                "| Kind | Name | Note |",
                "| --- | --- | --- |",
                "| Fruit | Apple | keeps well |",
                "|  | Pear | does not |",
                "| Vegetable |  |  |",
                "",
                "- A table with markup, a pipe and a marker with no rows",
                "",
                "| [ ] ==done== | a \\| b |",
                "| --- | --- |",
                "",
                "    - {{[[table}}",
                "        - not a table",
            ]
            .join("\n")
        );
        assert_eq!(
            strip_importer_front_matter(&written["shapes/Headings.md"]).trim_end(),
            [
                "- ## Community videos",
                "    - One by [[Jo Kim]]",
                "    - Another by [[Pat Morgan]]",
                "- ## Background",
                "    - A paragraph on its own, which is not a list of one.",
                "- # A heading whose body is itself a heading",
                "    - ### Underneath",
                "        - and its body",
            ]
            .join("\n")
        );
    }

    #[test]
    fn embed_block_references_flips_references_to_links() {
        let graph = convert_with("shapes.json", "shapes", |opts| {
            opts.embed_block_references = false;
        });
        let written = page_map(&graph);
        assert!(written["shapes/References.md"].contains("[[Sapiens#^blk-cognitive]]"));
        assert!(
            !written["shapes/References.md"].contains("![["),
            "{}",
            written["shapes/References.md"]
        );
    }

    #[test]
    fn drop_unresolved_references_removes_missing_blocks() {
        let graph = convert_with("shapes.json", "shapes", |opts| {
            opts.drop_unresolved_references = true;
        });
        let written = page_map(&graph);
        assert!(!written["shapes/References.md"].contains("((nosuchblk))"));
        assert!(written["shapes/References.md"].contains("not in this graph: \n"));
        assert!(!written["shapes/Embeds.md"].contains("nosuchblk"));
        assert!(!written["shapes/Embeds.md"].contains("{{embed"));
    }

    #[test]
    fn drop_queries_takes_queries_out() {
        let graph = convert_with("shapes.json", "shapes", |opts| {
            opts.drop_queries = true;
        });
        let written = page_map(&graph);
        let queries = strip_importer_front_matter(&written["shapes/Queries.md"]);
        assert!(!queries.contains("```query"), "{}", queries);
        // The between query is dropped outright, example markup stays.
        assert!(!queries.contains("{between:"));
        assert!(
            queries.contains("`{{query: {and: [[A]] [[B]]}}}`"),
            "{}",
            queries
        );
    }

    #[test]
    fn the_page_uid_and_times_land_in_the_frontmatter() {
        let pages = vec![json!({
            "title": "Sapiens", "uid": "page-sapiens",
            "create-time": 1600000000000i64, "edit-time": 1600000100000i64,
            "children": [{ "string": "Author:: Ada", "uid": "a1" }, { "string": "a block" }],
        })];
        let opts = RoamOptions::defaults();
        let graph = RoamGraphConverter::new(&opts, "g").convert(&pages);
        assert_eq!(
            graph.pages[0].markdown,
            "---\nroam-uid: page-sapiens\ncreated: 2020-09-13T12:26:40Z\nmodified: 2020-09-13T12:28:20Z\nAuthor: Ada\n---\na block"
        );
        assert_eq!(graph.pages[0].created_ms, Some(1600000000000));
        assert_eq!(graph.pages[0].modified_ms, Some(1600000100000));
    }

    #[test]
    fn empty_titled_pages_fail_per_page() {
        let pages = vec![
            json!({ "title": "", "uid": "noTitle", "children": [{ "string": "x" }] }),
            json!({ "title": "Fine", "uid": "ok", "children": [{ "string": "x" }] }),
        ];
        let opts = RoamOptions::defaults();
        let graph = RoamGraphConverter::new(&opts, "g").convert(&pages);
        assert_eq!(graph.pages.len(), 1);
        assert_eq!(
            graph.failures,
            vec![("noTitle".to_string(), EMPTY_TITLE_REASON.to_string())]
        );
    }

    #[test]
    fn titles_no_file_can_have_still_import() {
        let pages = vec![
            json!({ "title": "Con", "uid": "p1", "children": [{ "string": "about con" }] }),
            json!({ "title": "???", "uid": "p2", "children": [{ "string": "why" }] }),
            json!({ "title": "  ", "uid": "p3", "children": [{ "string": "x" }] }),
            json!({ "title": "Ref", "uid": "p4", "children": [
                { "string": "[[Con]] and [[???]]" },
            ]}),
        ];
        let opts = RoamOptions::defaults();
        let graph = RoamGraphConverter::new(&opts, "g").convert(&pages);
        let written = page_map(&graph);
        let body = |path: &str| strip_importer_front_matter(&written[path]);
        assert_eq!(body("g/Untitled.md"), "about con");
        assert_eq!(body("g/Untitled 1.md"), "why");
        assert_eq!(body("g/Ref.md"), "[[Untitled]] and [[Untitled 1]]");
        // A page without a title still has none.
        assert_eq!(
            graph.failures,
            vec![("p3".to_string(), EMPTY_TITLE_REASON.to_string())]
        );
    }

    #[test]
    fn references_to_ids_with_an_edge_hyphen_reach_their_anchor() {
        let pages = vec![
            json!({ "title": "A", "uid": "p1", "children": [
                { "string": "one", "uid": "-Xy12345a" },
                { "string": "two", "uid": "abcdefgh-" },
            ]}),
            json!({ "title": "B", "uid": "p2", "children": [
                { "string": "((-Xy12345a)) {{embed: ((abcdefgh-))}} [x](((abcdefgh-)))" },
            ]}),
        ];
        let opts = RoamOptions::defaults();
        let graph = RoamGraphConverter::new(&opts, "g").convert(&pages);
        let written = page_map(&graph);
        assert_eq!(
            strip_importer_front_matter(&written["g/A.md"]),
            "one ^-Xy12345a\n\ntwo ^abcdefgh-"
        );
        assert_eq!(
            strip_importer_front_matter(&written["g/B.md"]),
            "![[A#^-Xy12345a]] ![[A#^abcdefgh-]] [[A#^abcdefgh-|x]]"
        );
    }

    // -- the full import ------------------------------------------------------------

    fn graph_source(name: &str, pages: &[Value]) -> SourceRoot {
        let bytes = serde_json::to_string(&pages).expect("serializable");
        SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            format!("{name}.json"),
            bytes.into_bytes(),
        ))])
    }

    #[test]
    fn import_writes_notes_under_the_default_folder() {
        let source = graph_source(
            "MyGraph",
            &[
                json!({ "title": "Source", "uid": "source-page", "children": [
                    { "string": "the block being referred to", "uid": "sourceblk" },
                ]}),
                json!({ "title": "Referring", "uid": "referring-page", "children": [
                    { "string": "see ((sourceblk)) for the details", "uid": "referblk" },
                ]}),
            ],
        );
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        RoamJsonImporter
            .import(&ctx, &source, &ImportOptions::default(), &vault)
            .expect("import succeeds");

        let referring =
            String::from_utf8(vault.read_file("Roam/MyGraph/Referring.md").unwrap()).unwrap();
        assert!(
            !referring.contains("//"),
            "the link must not begin with a slash: {referring}"
        );
        assert!(
            referring.contains("see ![[Source#^sourceblk]] for the details"),
            "{referring}"
        );
        assert!(referring.contains("roam-uid: referring-page"));
        assert_eq!(ctx.stats().notes, 2);
    }

    #[test]
    fn import_honors_a_configured_output_folder() {
        let source = graph_source(
            "MyGraph",
            &[json!({ "title": "Referring", "uid": "r", "children": [{ "string": "body" }] })],
        );
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        let opts = ImportOptions {
            output_folder: "Roam".to_string(),
            ..Default::default()
        };
        RoamJsonImporter
            .import(&ctx, &source, &opts, &vault)
            .expect("import succeeds");
        assert!(vault.exists("Roam/MyGraph/Referring.md"));
    }

    #[test]
    fn attributes_become_properties_and_the_graph_gets_a_table_view() {
        let source = graph_source(
            "MyGraph",
            &[
                json!({ "title": "Sapiens", "uid": "sapiens", "children": [
                    { "string": "Author:: [[Yuval Noah Harari]]", "uid": "a1" },
                    { "string": "Status:: read", "uid": "a2" },
                    { "string": "Notes", "uid": "a3", "children": [
                        { "string": "Priority:: high", "uid": "a4" },
                    ]},
                ]}),
                json!({ "title": "Dune", "uid": "dune", "children": [
                    { "string": "Author:: [[Frank Herbert]]", "uid": "b1" },
                ]}),
            ],
        );
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        let opts = ImportOptions {
            output_folder: "Roam".to_string(),
            ..Default::default()
        };
        RoamJsonImporter
            .import(&ctx, &source, &opts, &vault)
            .expect("import succeeds");

        let sapiens =
            String::from_utf8(vault.read_file("Roam/MyGraph/Sapiens.md").unwrap()).unwrap();
        assert_eq!(
            sapiens,
            [
                "---",
                "roam-uid: sapiens",
                "Author: \"[[Yuval Noah Harari]]\"",
                "Status: read",
                "---",
                "Notes",
                "",
                "Priority:: high",
            ]
            .join("\n")
        );

        let base = String::from_utf8(vault.read_file("Roam/MyGraph.base").unwrap()).unwrap();
        assert_eq!(
            base,
            [
                "filters: file.folder == \"Roam/MyGraph\"",
                "views:",
                "  - type: table",
                "    name: Table",
                "    order:",
                "      - file.name",
                "      - Author",
                "      - Status",
            ]
            .join("\n")
        );
    }

    #[test]
    fn a_copy_mode_reimport_keeps_an_edited_table_view() {
        let source = graph_source(
            "MyGraph",
            &[json!({ "title": "Dune", "uid": "dune", "children": [
                { "string": "Status:: read", "uid": "b1" },
            ]})],
        );
        let vault = MemoryVaultWriter::new();
        let opts = ImportOptions {
            output_folder: "Roam".to_string(),
            ..Default::default()
        };
        let import = || {
            RoamJsonImporter
                .import(&ImportContext::new(), &source, &opts, &vault)
                .expect("import succeeds")
        };
        import();
        vault
            .write_file("Roam/MyGraph.base", b"my view", FileTimes::default())
            .unwrap();
        import();
        assert_eq!(vault.read_file("Roam/MyGraph.base").unwrap(), b"my view");
        assert!(vault.exists("Roam/MyGraph 1.base"));
    }

    #[test]
    fn a_graph_using_no_attributes_gets_no_table_view() {
        let source = graph_source(
            "MyGraph",
            &[json!({ "title": "Plain", "uid": "p", "children": [{ "string": "body" }] })],
        );
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        RoamJsonImporter
            .import(&ctx, &source, &ImportOptions::default(), &vault)
            .expect("import succeeds");
        assert!(!vault
            .snapshot()
            .iter()
            .any(|(path, _)| path.ends_with(".base")));
    }

    #[test]
    fn reimporting_the_same_graph_writes_sibling_copies() {
        let pages = vec![json!({
            "title": "Note", "uid": "n",
            "children": [{ "string": "first" }],
        })];
        let source = graph_source("G", &pages);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        RoamJsonImporter
            .import(&ctx, &source, &ImportOptions::default(), &vault)
            .expect("first import succeeds");
        assert!(vault.exists("Roam/G/Note.md"));

        let ctx2 = ImportContext::new();
        let opts = ImportOptions {
            duplicates: DuplicateHandling::CreateCopy,
            ..Default::default()
        };
        RoamJsonImporter
            .import(&ctx2, &source, &opts, &vault)
            .expect("second import succeeds");
        assert!(vault.exists("Roam/G/Note 1.md"));
    }

    #[test]
    fn a_file_that_is_not_a_page_array_fails_per_file() {
        let source = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "broken.json",
            b"{\"not\": \"a page array\"}".to_vec(),
        ))]);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        RoamJsonImporter
            .import(&ctx, &source, &ImportOptions::default(), &vault)
            .expect("the run itself succeeds");
        assert_eq!(ctx.stats().failed, 1);
        assert_eq!(ctx.stats().notes, 0);
    }

    #[test]
    fn the_real_fixture_graphs_import_headless() {
        for name in [
            "shapes.json",
            "small-test-graph.json",
            "help-graph-excerpt.json",
        ] {
            let source = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
                name,
                fixture(name).into_bytes(),
            ))]);
            let vault = MemoryVaultWriter::new();
            let ctx = ImportContext::new();
            RoamJsonImporter
                .import(&ctx, &source, &ImportOptions::default(), &vault)
                .unwrap_or_else(|err| panic!("{name}: {err}"));
            let written = vault.snapshot();
            assert!(
                written.iter().any(|(path, _)| path.ends_with(".md")),
                "{name} produced no notes"
            );
            assert_eq!(ctx.stats().failed, 0, "{name} reported failures");
        }
    }

    #[test]
    fn option_toggles_flow_through_the_importer() {
        let pages = vec![json!({
            "title": "Queries", "uid": "q",
            "children": [
                { "string": "{{query: {and: [[A]] [[B]]}}}" },
                { "string": "a #tag" },
                { "string": "Author:: Ada" },
            ],
        })];
        let source = graph_source("G", &pages);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        let mut format_options = serde_json::Map::new();
        format_options.insert(
            "roam-json".to_string(),
            json!({
                "dropQueries": true,
                "tagsAsLinks": true,
                "keepAttributesInOutline": true,
            }),
        );
        let opts = ImportOptions {
            format_options,
            ..Default::default()
        };
        RoamJsonImporter
            .import(&ctx, &source, &opts, &vault)
            .expect("import succeeds");
        let note = String::from_utf8(vault.read_file("Roam/G/Queries.md").unwrap()).unwrap();
        // The query is gone, the tag became a link, the attribute stayed.
        assert!(!note.contains("```query"), "{note}");
        assert!(!note.contains("{{query"));
        assert!(note.contains("[[tag]]"), "{note}");
        assert!(note.contains("Author:: Ada"), "{note}");
    }

    #[test]
    fn the_dnp_format_is_configurable() {
        let dated = vec![json!({
            "title": "February 15th, 2024", "uid": "d",
            "children": [{ "string": "a daily note" }],
        })];
        let source = graph_source("G", &dated);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        let mut format_options = serde_json::Map::new();
        format_options.insert("roam-json".to_string(), json!({ "dnpFormat": "MM-DD" }));
        let opts = ImportOptions {
            format_options,
            ..Default::default()
        };
        RoamJsonImporter
            .import(&ctx, &source, &opts, &vault)
            .expect("import succeeds");
        assert!(vault.exists("Roam/G/02-15.md"));
    }

    #[test]
    fn cancelling_before_the_run_starts_writes_nothing() {
        let pages: Vec<Value> = (0..50)
            .map(|i| {
                json!({ "title": format!("Page {i}"), "uid": format!("uid{i}"), "children": [
                    { "string": "body" },
                ]})
            })
            .collect();
        let source = graph_source("G", &pages);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        ctx.cancel();
        RoamJsonImporter
            .import(&ctx, &source, &ImportOptions::default(), &vault)
            .expect("cancelled run returns Ok");
        assert_eq!(vault.file_count(), 0, "a cancelled run writes nothing");
    }

    #[test]
    fn note_paths_split_into_parent_and_name() {
        assert_eq!(
            split_note_path("Roam/G/roam/css.md"),
            ("Roam/G/roam".to_string(), "css.md".to_string())
        );
        assert_eq!(
            split_note_path("Top.md"),
            (String::new(), "Top.md".to_string())
        );
    }
}
