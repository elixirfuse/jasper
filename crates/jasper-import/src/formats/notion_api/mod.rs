//! Notion workspaces over the Notion REST API (port of the reference
//! `notion-api.ts` importer).
//!
//! The importer discovers pages and databases through `POST /search`,
//! then imports each selection: pages become notes (blocks → markdown,
//! media → attachments fetched through the host's [`HttpTransport`]),
//! databases become a folder of row notes plus a `.base` view file, and
//! child pages nest as subfolder notes linked with wiki links.
//!
//! ## Auth
//!
//! The reference drives an OAuth deep link in the desktop app; the crate
//! is a portable core, so the host handles OAuth and passes the resulting
//! integration token via `format_options["notion-api"]["token"]`
//! (internal-token integrations from
//! <https://www.notion.so/profile/integrations> work the same way).
//!
//! ## Transport injection
//!
//! `FormatImporter::import` has no transport parameter (the registry
//! signature is fixed), so hosts wire their HTTP client either by calling
//! [`run_import`] directly or by installing a process-wide default with
//! [`set_default_transport`] before `import` runs. Every network call
//! goes through that transport, with bounded retry/backoff for Notion's
//! 429/408/5xx answers.

pub mod attachment;
pub mod blocks;
pub mod client;
pub mod database;
pub mod discovery;
pub mod formula;
pub mod model;
pub mod richtext;
pub mod synced;

#[cfg(test)]
mod tests;

use crate::context::ImportContext;
use crate::error::{ImportError, Result};
use crate::formats::base::{ImporterBase, NoteWrite};
use crate::formats::{FormatId, FormatImporter};
use crate::http::HttpTransport;
use crate::options::ImportOptions;
use crate::time::FileTimes;
use crate::util;
use crate::vault::VaultWriter;
use client::NotionClient;
use database::{DatabaseInfo, FormulaStrategy};
use model::bare_id;
use serde_json::Value as Json;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

/// The prefix of every imported note folder when the host did not pick one.
pub const DEFAULT_OUTPUT_FOLDER: &str = "Notion";

/// The frontmatter property carrying each note's Notion page id.
pub const NOTION_ID_PROPERTY: &str = "notion-id";

static DEFAULT_TRANSPORT: OnceLock<Arc<dyn HttpTransport>> = OnceLock::new();

/// Install the HTTP client hosts use for this importer. Only the first
/// call wins; the registry `import` entry point reads it from here.
pub fn set_default_transport(transport: Arc<dyn HttpTransport>) -> bool {
    DEFAULT_TRANSPORT.set(transport).is_ok()
}

/// The installed default transport (per-format override, or process-wide fallback).
pub fn default_transport() -> Option<Arc<dyn HttpTransport>> {
    DEFAULT_TRANSPORT
        .get()
        .cloned()
        .or_else(crate::http::default_transport)
}

/// Importer for Notion API (network picker; no file extensions).
pub struct NotionApiImporter;

impl FormatImporter for NotionApiImporter {
    fn id(&self) -> FormatId {
        FormatId::NotionApi
    }

    fn extensions(&self) -> &'static [&'static str] {
        &[]
    }

    fn default_output_folder(&self) -> &'static str {
        DEFAULT_OUTPUT_FOLDER
    }

    fn description(&self) -> &'static str {
        "Notion workspaces via the Notion API."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        _source: &crate::model::SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let Some(transport) = default_transport() else {
            return Err(ImportError::Unsupported(
                "no HTTP transport is wired for the Notion API importer; \
                 hosts call notion_api::set_default_transport or notion_api::run_import \
                 with their HttpTransport"
                    .into(),
            ));
        };
        run_import(ctx, &*transport, opts, vault)
    }
}

/// Run a Notion API import with an explicit transport (the entry hosts
/// that prefer not to use the process-wide default).
pub fn run_import(
    ctx: &ImportContext,
    transport: &dyn HttpTransport,
    opts: &ImportOptions,
    vault: &dyn VaultWriter,
) -> Result<()> {
    let options = NotionOptions::from_format_options(opts);
    if options.token.trim().is_empty() {
        return Err(ImportError::InvalidData(
            "a Notion integration token is required: set format_options[\"notion-api\"][\"token\"]"
                .to_string(),
        ));
    }

    let base =
        ImporterBase::new(FormatId::NotionApi, opts).with_source_ids(NOTION_ID_PROPERTY, true);
    let output_root = base.resolve_output_folder(vault, DEFAULT_OUTPUT_FOLDER)?;
    let client = NotionClient::new(transport, &options.token);
    let run = Run::new(options, output_root.clone());

    ctx.status("Connecting to the Notion API");
    let mut raw = Vec::new();
    client.search_all(ctx, &mut raw)?;
    let items = discovery::collect_items(&raw);

    // The host's selection: one root id, or every top-level item.
    let selection: Vec<&discovery::NotionItem> = match &run.options.root_id {
        Some(root) => items
            .iter()
            .filter(|item| bare_id(&item.id) == bare_id(root))
            .collect(),
        None => discovery::top_level_items(&items),
    };
    if selection.is_empty() {
        ctx.report_message(
            "No pages or databases were shared with this integration; \
             connect the integration to at least one page and re-run",
        );
        return Ok(());
    }

    for node in &selection {
        if !node.is_database {
            run.known_pages.borrow_mut().insert(node.id.clone());
        }
    }
    ctx.report_progress(0, run.known_pages.borrow().len() as u64);

    let total = selection.len();
    for (index, node) in selection.iter().enumerate() {
        if ctx.should_stop() {
            return Err(ImportError::Cancelled);
        }
        ctx.status(format!("Importing item {} of {total}", index + 1));
        let result = if node.is_database {
            database::import_database_core(
                &run,
                &client,
                ctx,
                vault,
                &base,
                &node.id,
                &output_root,
                true,
            )
            .map(|_| None)
        } else {
            let params = FetchParams {
                page_id: &node.id,
                parent_path: &output_root,
                database_tag: None,
                custom_file_name: None,
                page: None,
                blocks: None,
            };
            fetch_and_import_page(&run, &client, ctx, vault, &base, &params)
        };
        if let Err(error) = result {
            if error.is_cancelled() {
                return Err(error);
            }
            ctx.report_failed(format!("Item {id}", id = node.id), Some(error.to_string()));
            run.page_finished(ctx);
        }
    }

    // Post passes: placeholders into links now that everything is in.
    replace_relation_placeholders(&run, &client, ctx, vault, &base)?;
    replace_synced_child_placeholders(&run, &client, ctx, vault, &base)?;
    // Last: the passes above still import pages, which hold mentions and
    // are mentioned.
    replace_mention_placeholders(&run, ctx, vault)?;

    ctx.status("Import complete");
    Ok(())
}

/// Per-format settings, read from `format_options["notion-api"]` (the
/// camelCase `notionApi` key is accepted too).
#[derive(Debug, Clone)]
pub(crate) struct NotionOptions {
    pub token: String,
    /// Import a single root page/database instead of every top-level item.
    pub root_id: Option<String>,
    pub download_external: bool,
    pub single_line_breaks: bool,
    pub formula_strategy: FormulaStrategy,
    pub cover_property: String,
    pub database_property: String,
    /// Fetch Notion board views as kanban views in the `.base` file.
    pub kanban: bool,
    /// Import databases that relations point at but the selection skipped.
    pub import_linked_databases: bool,
    /// Subfolder for attachments under each note's folder (default: the
    /// note's own folder, matching the reference).
    pub attachments_subfolder: Option<String>,
}

impl NotionOptions {
    fn from_format_options(opts: &ImportOptions) -> Self {
        let mut map = opts.options_for("notion-api");
        if map.is_empty() {
            map = opts.options_for("notionApi");
        }
        let string = |key: &str| ImportOptions::string_option(&map, key).unwrap_or_default();
        let root = ImportOptions::string_option(&map, "root_page_id")
            .or_else(|| ImportOptions::string_option(&map, "root_id"));
        Self {
            token: string("token"),
            root_id: root,
            download_external: ImportOptions::bool_option(
                &map,
                "download_external_attachments",
                false,
            ),
            single_line_breaks: ImportOptions::bool_option(&map, "single_line_breaks", false),
            formula_strategy: FormulaStrategy::parse(&string("formula_strategy")),
            cover_property: {
                let name = string("cover_property");
                if name.trim().is_empty() {
                    "cover".to_string()
                } else {
                    name
                }
            },
            database_property: {
                let name = string("database_property");
                if name.trim().is_empty() {
                    "base".to_string()
                } else {
                    name
                }
            },
            kanban: ImportOptions::bool_option(&map, "kanban", false),
            import_linked_databases: ImportOptions::bool_option(
                &map,
                "import_linked_databases",
                false,
            ),
            attachments_subfolder: ImportOptions::string_option(&map, "attachments_subfolder")
                .or_else(|| opts.attachments_subfolder.clone()),
        }
    }
}

/// Parameters for importing one page.
pub(crate) struct FetchParams<'a> {
    pub page_id: &'a str,
    pub parent_path: &'a str,
    pub database_tag: Option<&'a str>,
    pub custom_file_name: Option<&'a str>,
    pub page: Option<&'a Json>,
    pub blocks: Option<Vec<Json>>,
}

/// Shared state for one import run (the reference importer's fields).
pub(crate) struct Run {
    pub options: NotionOptions,
    pub output_root: String,
    databases: RefCell<HashMap<String, DatabaseInfo>>,
    database_responses: RefCell<HashMap<String, Json>>,
    data_source_responses: RefCell<HashMap<String, Json>>,
    processed_pages: RefCell<HashSet<String>>,
    pub known_pages: RefCell<HashSet<String>>,
    finished_pages: Cell<u64>,
    id_to_path: RefCell<HashMap<String, String>>,
    pub relation_placeholders: RefCell<Vec<database::RelationPlaceholder>>,
    mentions_by_file: RefCell<HashMap<String, blocks::Mentions>>,
    synced_blocks: RefCell<HashMap<String, String>>,
    synced_child_pages: RefCell<HashMap<String, Vec<String>>>,
    synced_child_databases: RefCell<HashMap<String, Vec<String>>>,
    related_titles: RefCell<HashMap<String, Option<String>>>,
    related_user_cache: RefCell<HashMap<String, Option<Json>>>,
    blocks_cache: RefCell<HashMap<String, Vec<Json>>>,
    written_paths: RefCell<HashSet<String>>,
    /// Active page imports, including database rows.
    page_depth: Cell<usize>,
    /// Current `convert_blocks` nesting within the page being converted,
    /// capped at `blocks::MAX_BLOCK_DEPTH`. Saved and reset per page, so a
    /// deep page tree does not blank the bodies of its deeper pages.
    pub(crate) block_depth: Cell<usize>,
    /// Current `convert_blocks` nesting across the whole page tree (never
    /// reset), capped at `blocks::MAX_TOTAL_BLOCK_DEPTH` to bound the stack.
    pub(crate) total_block_depth: Cell<usize>,
    /// Blocks whose children were already converted this run. A real
    /// Notion tree expands each block once; the server is untrusted, and
    /// a block listed under itself, or twice by its parent, otherwise
    /// loops or fans out exponentially.
    pub(crate) expanded_blocks: RefCell<HashSet<String>>,
    /// Block types already reported as skipped, per note.
    unknown_blocks: RefCell<HashSet<(String, String)>>,
}

impl Run {
    fn new(options: NotionOptions, output_root: String) -> Self {
        Self {
            options,
            output_root,
            databases: RefCell::new(HashMap::new()),
            database_responses: RefCell::new(HashMap::new()),
            data_source_responses: RefCell::new(HashMap::new()),
            processed_pages: RefCell::new(HashSet::new()),
            known_pages: RefCell::new(HashSet::new()),
            finished_pages: Cell::new(0),
            id_to_path: RefCell::new(HashMap::new()),
            relation_placeholders: RefCell::new(Vec::new()),
            mentions_by_file: RefCell::new(HashMap::new()),
            synced_blocks: RefCell::new(HashMap::new()),
            synced_child_pages: RefCell::new(HashMap::new()),
            synced_child_databases: RefCell::new(HashMap::new()),
            related_titles: RefCell::new(HashMap::new()),
            related_user_cache: RefCell::new(HashMap::new()),
            blocks_cache: RefCell::new(HashMap::new()),
            written_paths: RefCell::new(HashSet::new()),
            page_depth: Cell::new(0),
            block_depth: Cell::new(0),
            total_block_depth: Cell::new(0),
            expanded_blocks: RefCell::new(HashSet::new()),
            unknown_blocks: RefCell::new(HashSet::new()),
        }
    }

    /// Memoized `GET /databases/{id}`.
    fn remember_database(&self, id: &str, fetch: impl FnOnce() -> Result<Json>) -> Result<Json> {
        let key = bare_id(id);
        let mut map = self.database_responses.borrow_mut();
        match map.get(&key) {
            Some(value) => Ok(value.clone()),
            None => {
                let value = fetch()?;
                map.insert(key, value.clone());
                Ok(value)
            }
        }
    }

    /// Memoized `GET /data_sources/{id}`.
    pub(crate) fn remember_data_source(
        &self,
        id: &str,
        fetch: impl FnOnce() -> Result<Json>,
    ) -> Result<Json> {
        let key = bare_id(id);
        let mut map = self.data_source_responses.borrow_mut();
        match map.get(&key) {
            Some(value) => Ok(value.clone()),
            None => {
                let value = fetch()?;
                map.insert(key, value.clone());
                Ok(value)
            }
        }
    }

    pub(crate) fn database_info(&self, id: &str) -> Option<DatabaseInfo> {
        self.databases.borrow().get(&bare_id(id)).cloned()
    }

    pub(crate) fn remember_database_info(&self, id: &str, info: DatabaseInfo) {
        self.databases.borrow_mut().insert(bare_id(id), info);
    }

    /// Children of a block, fetched once across the whole run.
    pub(crate) fn block_children(
        &self,
        client: &NotionClient,
        ctx: &ImportContext,
        block_id: &str,
    ) -> Result<Vec<Json>> {
        let key = bare_id(block_id);
        if let Some(cached) = self.blocks_cache.borrow().get(&key) {
            return Ok(cached.clone());
        }
        let mut children = Vec::new();
        client.block_children_all(ctx, block_id, &mut children)?;
        self.blocks_cache.borrow_mut().insert(key, children.clone());
        Ok(children)
    }

    pub(crate) fn synced_block_path(&self, id: &str) -> Option<String> {
        self.synced_blocks.borrow().get(&bare_id(id)).cloned()
    }

    pub(crate) fn remember_synced_block(&self, id: &str, path: &str) {
        self.synced_blocks
            .borrow_mut()
            .insert(bare_id(id), path.to_string());
    }

    pub(crate) fn note_synced_children(
        &self,
        file_path: &str,
        page_ids: Vec<String>,
        db_ids: Vec<String>,
    ) {
        if !page_ids.is_empty() {
            self.synced_child_pages
                .borrow_mut()
                .entry(file_path.to_string())
                .or_default()
                .extend(page_ids);
        }
        if !db_ids.is_empty() {
            self.synced_child_databases
                .borrow_mut()
                .entry(file_path.to_string())
                .or_default()
                .extend(db_ids);
        }
    }

    /// Grow the progress total as pages surface (databases, child pages).
    pub(crate) fn pages_discovered(&self, ctx: &ImportContext, page_ids: &[String]) {
        if page_ids.is_empty() {
            return;
        }
        {
            let mut known = self.known_pages.borrow_mut();
            for id in page_ids {
                known.insert(id.clone());
            }
        }
        ctx.report_progress(
            self.finished_pages.get(),
            self.known_pages.borrow().len() as u64,
        );
    }

    pub(crate) fn page_finished(&self, ctx: &ImportContext) {
        self.finished_pages.set(self.finished_pages.get() + 1);
        ctx.report_progress(
            self.finished_pages.get(),
            self.known_pages.borrow().len() as u64,
        );
    }

    pub(crate) fn remember_page_path(&self, page_id: &str, path_without_ext: &str) {
        self.id_to_path
            .borrow_mut()
            .insert(page_id.to_string(), path_without_ext.to_string());
        self.written_paths
            .borrow_mut()
            .insert(path_without_ext.to_string());
    }

    pub(crate) fn page_path(&self, page_id: &str) -> Option<String> {
        self.id_to_path.borrow().get(page_id).cloned()
    }

    /// Whether `file` had no block of this unsupported type before.
    pub(crate) fn first_unknown_block(&self, file: &str, block_type: &str) -> bool {
        self.unknown_blocks
            .borrow_mut()
            .insert((file.to_string(), block_type.to_string()))
    }

    pub(crate) fn record_mentions(&self, file_path: &str, mentions: &blocks::Mentions) {
        if mentions.is_empty() {
            return;
        }
        self.mentions_by_file
            .borrow_mut()
            .insert(file_path.to_string(), mentions.clone());
    }

    fn mentions_by_file(&self) -> Vec<(String, blocks::Mentions)> {
        self.mentions_by_file
            .borrow()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Fetch a related page's title once; `None` when unreachable.
    fn related_page_title(
        &self,
        client: &NotionClient,
        ctx: &ImportContext,
        page_id: &str,
    ) -> Option<String> {
        let cached = self.related_titles.borrow().get(page_id).cloned();
        if let Some(cached) = cached {
            return cached;
        }
        let title = client
            .get(ctx, &format!("/pages/{page_id}"))
            .ok()
            .map(|page| model::page_title(&page));
        self.related_titles
            .borrow_mut()
            .insert(page_id.to_string(), title.clone());
        title
    }
}

// Each active page retains its import state while converting child blocks
// and resolving databases. The block counter alone misses database rows
// imported after conversion returns and underestimates page stack usage.
const MAX_PAGE_DEPTH: usize = 64;

/// Fetch and import one page (and everything under it) recursively.
/// Returns the note's path without extension, when it is known.
pub(crate) fn fetch_and_import_page(
    run: &Run,
    client: &NotionClient,
    ctx: &ImportContext,
    vault: &dyn VaultWriter,
    base: &ImporterBase,
    params: &FetchParams,
) -> Result<Option<String>> {
    if ctx.should_stop() {
        return Err(ImportError::Cancelled);
    }
    if run.processed_pages.borrow().contains(params.page_id) {
        return Ok(run.page_path(params.page_id));
    }
    let depth = run.page_depth.get();
    if depth >= MAX_PAGE_DEPTH {
        ctx.report_failed(
            format!("Page {}", params.page_id),
            Some(format!(
                "pages nested more than {MAX_PAGE_DEPTH} levels deep; page skipped"
            )),
        );
        return Ok(None);
    }
    run.page_depth.set(depth + 1);
    // Block depth is per page (upstream has no cap at all): a child page
    // starts from zero and the parent's count is restored afterwards.
    let saved_block_depth = run.block_depth.replace(0);
    let result = import_page_inner(run, client, ctx, vault, base, params);
    run.block_depth.set(saved_block_depth);
    run.page_depth.set(depth);
    result
}

fn import_page_inner(
    run: &Run,
    client: &NotionClient,
    ctx: &ImportContext,
    vault: &dyn VaultWriter,
    base: &ImporterBase,
    params: &FetchParams,
) -> Result<Option<String>> {
    run.processed_pages
        .borrow_mut()
        .insert(params.page_id.to_string());
    run.known_pages
        .borrow_mut()
        .insert(params.page_id.to_string());

    let page_id = params.page_id.to_string();

    // Content blocks first (the title may fail after this; the id still
    // names the failure).
    let blocks = match &params.blocks {
        Some(blocks) => blocks.clone(),
        None => {
            let mut fetched = Vec::new();
            client.block_children_all(ctx, &page_id, &mut fetched)?;
            fetched
        }
    };
    let page = match params.page {
        Some(page) => page.clone(),
        None => {
            if !is_safe_notion_id(&page_id) {
                return Err(ImportError::invalid_data("invalid Notion page id"));
            }
            let mut page = client.get(ctx, &format!("/pages/{page_id}"))?;
            database::complete_relations(client, ctx, &mut page);
            page
        }
    };

    let raw_title = params
        .custom_file_name
        .map(str::to_string)
        .unwrap_or_else(|| model::page_title(&page));
    let sanitized_title = util::sanitize_file_name(&raw_title, params.parent_path);
    ctx.status(format!("Importing {sanitized_title}"));

    // Whether children exist decides the note's folder, so the whole
    // block tree is walked (cached) before anything is written.
    let (has_children, child_page_ids) = walk_for_children(run, client, ctx, &blocks);
    run.pages_discovered(ctx, &child_page_ids);

    let home_folder = if has_children {
        page_folder(base, vault, params.parent_path, &sanitized_title)?
    } else {
        params.parent_path.to_string()
    };

    // Convert blocks to markdown against the folder the note will live in.
    // The note path is derived the same way the writer derives it, so its
    // attachments and children land beside it (folder-note layout).
    let note_path = if home_folder.is_empty() {
        format!("{sanitized_title}.md")
    } else {
        format!("{home_folder}/{sanitized_title}.md")
    };
    // A page with children holds them in a same-named folder; a childless
    // page keeps attachments beside the note (reference parity).
    let page_folder_path = if has_children {
        child_folder_of(&note_path)
    } else {
        crate::vault::parent_of(&note_path).unwrap_or_default()
    };
    if has_children {
        base.ensure_folder(vault, &page_folder_path)?;
    }
    let attachment_folder = match &run.options.attachments_subfolder {
        Some(sub) => {
            let sanitized = util::sanitize_file_path(sub, &page_folder_path);
            let full = if page_folder_path.is_empty() {
                sanitized
            } else {
                format!("{page_folder_path}/{sanitized}")
            };
            base.ensure_folder(vault, &full)?
        }
        None => page_folder_path.clone(),
    };

    let counters = RefCell::new(HashMap::<usize, usize>::new());
    let mentions = RefCell::new(blocks::Mentions::new());
    let conv = blocks::ConvCtx {
        run,
        client,
        ctx,
        vault,
        base,
        folder: page_folder_path.clone(),
        file: note_path.clone(),
        page_title: sanitized_title.clone(),
        download_external: run.options.download_external,
        single_line_breaks: run.options.single_line_breaks,
        indent: 0,
        for_children_only: false,
        in_synced_block: false,
        mentions: &mentions,
    };

    let markdown = blocks::convert_blocks(&blocks, &conv, &mut counters.borrow_mut());
    let markdown = process_database_placeholders(&markdown, &blocks, &conv)?;

    // Frontmatter: identity, database link, then page properties.
    let mut frontmatter = serde_json::Map::new();
    frontmatter.insert(NOTION_ID_PROPERTY.into(), Json::from(page_id.clone()));
    if let Some(tag) = params.database_tag {
        frontmatter.insert(
            run.options.database_property.clone(),
            Json::from(format!("[[{tag}]]")),
        );
    }
    // A page cover is a page-level field, not a property.
    if let Some(cover) = page.get("cover").and_then(model::url_of) {
        frontmatter.insert("cover".into(), Json::from(cover));
    }
    extract_properties_frontmatter(
        run,
        client,
        ctx,
        vault,
        base,
        &page,
        &mut frontmatter,
        &attachment_folder,
        &sanitized_title,
    )?;
    handle_cover(
        run,
        client,
        ctx,
        vault,
        base,
        &page,
        &mut frontmatter,
        &attachment_folder,
        &sanitized_title,
    );

    let content = util::serialize_front_matter(&frontmatter) + &markdown;
    let times = FileTimes {
        created_ms: model::iso_ms_of(&page, "created_time"),
        modified_ms: model::iso_ms_of(&page, "last_edited_time"),
    };
    let outcome = base.write_note(
        ctx,
        vault,
        &home_folder,
        &sanitized_title,
        &content,
        NoteWrite {
            source_id: Some(page_id.clone()),
            times,
            template_variables: None,
        },
    );
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            run.page_finished(ctx);
            return Err(error);
        }
    };
    let final_path = outcome.path().to_string();
    let final_without_ext = final_path
        .strip_suffix(".md")
        .unwrap_or(&final_path)
        .to_string();
    if outcome.written() {
        ctx.report_note_success(&sanitized_title);
    }
    run.remember_page_path(&page_id, &final_without_ext);
    run.record_mentions(&final_path, &mentions.borrow());

    run.page_finished(ctx);
    Ok(Some(final_without_ext))
}

/// Folder holding a page's children: the folder named after the note when
/// it lives inside one, otherwise a folder of the note's name beside it.
fn child_folder_of(note_path: &str) -> String {
    let (parent, basename) = match note_path.rfind('/') {
        Some(idx) => (&note_path[..idx], &note_path[idx + 1..]),
        None => ("", note_path),
    };
    let basename = basename.strip_suffix(".md").unwrap_or(basename);
    let holding = parent.rsplit('/').next().unwrap_or(parent);
    if holding.eq_ignore_ascii_case(basename) && !parent.is_empty() {
        return parent.to_string();
    }
    if parent.is_empty() {
        basename.to_string()
    } else {
        format!("{parent}/{basename}")
    }
}

/// Reuse an existing folder named after the page; find a free one else.
fn page_folder(
    base: &ImporterBase,
    vault: &dyn VaultWriter,
    parent: &str,
    title: &str,
) -> Result<String> {
    let candidate = if parent.is_empty() {
        title.to_string()
    } else {
        format!("{parent}/{title}")
    };
    if vault.is_folder(&candidate) {
        return Ok(candidate);
    }
    let unique = base.unique_path(vault, parent, title);
    base.ensure_folder(vault, &unique)?;
    Ok(unique)
}

/// Does any block (recursively) hold a child page or a real database?
/// Children fetched along the way populate the shared cache. Returns the
/// child-page ids seen, for the progress total.
fn walk_for_children(
    run: &Run,
    client: &NotionClient,
    ctx: &ImportContext,
    blocks: &[Json],
) -> (bool, Vec<String>) {
    let mut child_pages: Vec<String> = Vec::new();
    let mut visited = HashSet::new();
    let has = walk_blocks(run, client, ctx, blocks, &mut child_pages, &mut visited, 0);
    (has, child_pages)
}

fn walk_blocks(
    run: &Run,
    client: &NotionClient,
    ctx: &ImportContext,
    blocks: &[Json],
    child_pages: &mut Vec<String>,
    visited: &mut HashSet<String>,
    depth: usize,
) -> bool {
    // Untrusted block graph: the depth cap bounds the stack, `visited`
    // stops a block listed under itself (or re-listed) from recursing.
    if depth >= blocks::MAX_BLOCK_DEPTH {
        return false;
    }
    for block in blocks {
        match model::block_type(block) {
            Some("child_page") => {
                child_pages.push(model::block_id(block));
                return true;
            }
            Some("child_database") => {
                // A linked database view is not a child to import.
                match database::retrieve_owned_data_source(
                    run,
                    client,
                    ctx,
                    &model::block_id(block),
                ) {
                    Ok(Some(_)) => return true,
                    Ok(None) => {}
                    Err(_) => {}
                }
            }
            _ => {}
        }
        if model::has_children(block) && visited.insert(bare_id(&model::block_id(block))) {
            let children = match run.block_children(client, ctx, &model::block_id(block)) {
                Ok(children) => children,
                Err(_) => continue,
            };
            if walk_blocks(run, client, ctx, &children, child_pages, visited, depth + 1) {
                return true;
            }
        }
    }
    false
}

/// Page properties (minus the title) into frontmatter. Formula results
/// are stored as values at the page level (the convertible expression
/// lives in the database's `.base` file instead).
#[allow(clippy::too_many_arguments)]
fn extract_properties_frontmatter(
    run: &Run,
    client: &NotionClient,
    ctx: &ImportContext,
    vault: &dyn VaultWriter,
    base: &ImporterBase,
    page: &Json,
    frontmatter: &mut serde_json::Map<String, Json>,
    attachment_folder: &str,
    page_title: &str,
) -> Result<()> {
    let properties = model::object_of(page, "properties");
    let Some(props) = properties.as_object() else {
        return Ok(());
    };
    for (key, prop) in props {
        let prop_type = model::string_of(prop, "type");
        if prop_type == "title" {
            continue;
        }
        let value = match prop_type.as_str() {
            "people" => Some(people_with_lookup(run, client, ctx, prop)),
            "files" => files_property_links(
                client,
                ctx,
                vault,
                base,
                prop,
                attachment_folder,
                page_title,
                &|index| {
                    let fresh = reread_page(client, ctx, page)?;
                    let prop = model::object_of(&fresh, "properties").get(key)?;
                    model::url_of(model::array_of(prop, "files").get(index)?)
                },
            ),
            _ => model::property_to_frontmatter(prop),
        };
        if let Some(value) = value {
            frontmatter.insert(key.clone(), value);
        }
    }
    Ok(())
}

/// People properties resolve to names, fetching users that only carry an
/// id.
fn people_with_lookup(run: &Run, client: &NotionClient, ctx: &ImportContext, prop: &Json) -> Json {
    let people = model::array_of(prop, "people");
    let mut names = Vec::new();
    for person in people {
        if let Some(name) = person
            .get("name")
            .and_then(Json::as_str)
            .filter(|n| !n.is_empty())
        {
            names.push(Json::from(name));
            continue;
        }
        let id = model::string_of(person, "id");
        if person.get("object").and_then(Json::as_str) == Some("user") && !id.is_empty() {
            match run.remember_user(ctx, client, &id) {
                Some(user) => names.push(model::person_display_name(&user)),
                None => names.push(Json::from(id)),
            }
        } else {
            names.push(Json::from(id));
        }
    }
    Json::Array(names)
}

/// `files` properties always download (like covers), linking the local
/// copies from frontmatter.
#[allow(clippy::too_many_arguments)]
fn files_property_links(
    client: &NotionClient,
    ctx: &ImportContext,
    vault: &dyn VaultWriter,
    base: &ImporterBase,
    prop: &Json,
    attachment_folder: &str,
    page_title: &str,
    fresh_url: &dyn Fn(usize) -> Option<String>,
) -> Option<Json> {
    let files = model::array_of(prop, "files");
    if files.is_empty() {
        return None;
    }
    let mut links = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let media = match file.get("type").and_then(Json::as_str) {
            Some("file") => model::MediaRef::from_file_entry(file, None),
            Some("external") => model::MediaRef::from_external_entry(file, None),
            _ => continue,
        };
        let Some(media) = media else { continue };
        let refresh_url = || fresh_url(index);
        let site = attachment::AttachmentSite {
            client,
            base,
            ctx,
            vault,
            note_folder: attachment_folder,
            page_title,
            refresh_url: &refresh_url,
        };
        let name = media.name.clone().unwrap_or_else(|| "file".to_string());
        // Forced download: file properties are data, not links.
        let link = attachment::download_and_format(&site, &media, "", false, &name, true, false);
        if !link.is_empty() {
            links.push(Json::from(link));
        }
    }
    if links.is_empty() {
        None
    } else {
        Some(Json::Array(links))
    }
}

/// The page as Notion has it now. The rows of a database are read at once
/// and a page's subpages import before its own files, so the signed links
/// that came with a page can expire before they are used.
fn reread_page(client: &NotionClient, ctx: &ImportContext, page: &Json) -> Option<Json> {
    let id = model::string_of(page, "id");
    if !is_safe_notion_id(&id) {
        return None;
    }
    client.get(ctx, &format!("/pages/{id}")).ok()
}

/// Download the page cover (always, whatever the external-attachment
/// setting) and link it from frontmatter.
#[allow(clippy::too_many_arguments)]
fn handle_cover(
    run: &Run,
    client: &NotionClient,
    ctx: &ImportContext,
    vault: &dyn VaultWriter,
    base: &ImporterBase,
    page: &Json,
    frontmatter: &mut serde_json::Map<String, Json>,
    attachment_folder: &str,
    page_title: &str,
) {
    let cover_key = "cover";
    let Some(cover_value) = frontmatter
        .get(cover_key)
        .and_then(Json::as_str)
        .map(str::to_string)
    else {
        return;
    };
    // Notion covers often use external URLs even for hosted images.
    let media = model::MediaRef {
        hosted: !cover_value.contains("secure.notion-static.com"),
        url: cover_value.clone(),
        name: Some(page_title.to_string()),
        name_is_title: true,
        created_ms: None,
        modified_ms: None,
    };
    let refresh_url = || {
        let fresh = reread_page(client, ctx, page)?;
        fresh.get("cover").and_then(model::url_of)
    };
    let site = attachment::AttachmentSite {
        client,
        base,
        ctx,
        vault,
        note_folder: attachment_folder,
        page_title,
        refresh_url: &refresh_url,
    };
    let link = attachment::download_and_format(&site, &media, "", false, page_title, true, false);
    if link.starts_with("[[") {
        frontmatter.insert(run.options.cover_property.clone(), Json::from(link));
        if run.options.cover_property != cover_key {
            frontmatter.remove(cover_key);
        }
    } else if run.options.cover_property != cover_key {
        // Download failed: keep the URL under the custom property name.
        frontmatter.insert(run.options.cover_property.clone(), Json::from(cover_value));
        frontmatter.remove(cover_key);
    }
}

/// Replace `[[DATABASE_PLACEHOLDER:id]]` markers with embeds of the
/// imported `.base` view files, importing each database once.
fn process_database_placeholders(
    markdown: &str,
    blocks: &[Json],
    cc: &blocks::ConvCtx,
) -> Result<String> {
    let ids = richtext::extract_placeholder_ids(markdown, "DATABASE_PLACEHOLDER");
    if ids.is_empty() {
        return Ok(markdown.to_string());
    }
    let mut processed = markdown.to_string();
    for id in ids {
        let placeholder = richtext::placeholder("DATABASE_PLACEHOLDER", &id);
        let Some(block) = find_block_by_id(blocks, &id, cc) else {
            if cc.ctx.should_stop() {
                return Err(ImportError::Cancelled);
            }
            cc.ctx.report_failed(
                format!("Database {id}"),
                Some(format!("its block could not be read again in {}", cc.file)),
            );
            processed = processed.replace(&placeholder, "<!-- Failed to import database -->");
            continue;
        };
        if model::block_type(&block) != Some("child_database") {
            continue;
        }
        let result = database::import_database_core(
            cc.run, cc.client, cc.ctx, cc.vault, cc.base, &id, &cc.folder, false,
        );
        let replacement = match result {
            Ok(result) => {
                let path = result.base_file_path;
                format!("![[{path}]]")
            }
            Err(error) => {
                if database::is_linked_database_error(&error) {
                    database::LINKED_DATABASE_COMMENT.to_string()
                } else if error.is_cancelled() {
                    return Err(error);
                } else {
                    let title =
                        model::string_of(model::object_of(&block, "child_database"), "title");
                    let title = if title.is_empty() {
                        "Untitled Database".to_string()
                    } else {
                        title
                    };
                    cc.ctx
                        .report_failed(format!("Database {title} ({id})"), Some(error.to_string()));
                    format!("<!-- Failed to import database: {error} -->")
                }
            }
        };
        processed = processed.replace(&placeholder, &replacement);
    }
    Ok(processed)
}

/// Depth-first search for a block by id, using the shared cache.
fn find_block_by_id(blocks: &[Json], block_id: &str, cc: &blocks::ConvCtx) -> Option<Json> {
    find_block_in(blocks, block_id, cc, &mut HashSet::new(), 0)
}

/// Bounded search: same depth cap and cycle guard as `walk_blocks`.
fn find_block_in(
    blocks: &[Json],
    block_id: &str,
    cc: &blocks::ConvCtx,
    visited: &mut HashSet<String>,
    depth: usize,
) -> Option<Json> {
    if depth >= blocks::MAX_BLOCK_DEPTH {
        return None;
    }
    for block in blocks {
        if model::block_id(block) == block_id {
            return Some(block.clone());
        }
        if model::has_children(block) && visited.insert(bare_id(&model::block_id(block))) {
            // An unreadable block (already reported) hides only its own
            // children, not the blocks after it.
            let Ok(children) = cc
                .run
                .block_children(cc.client, cc.ctx, &model::block_id(block))
            else {
                continue;
            };
            if let Some(found) = find_block_in(&children, block_id, cc, visited, depth + 1) {
                return Some(found);
            }
        }
    }
    None
}

/// Save a note whose placeholders were resolved, keeping the source's times:
/// a note stamped "now" looks edited in the vault to a later Update import,
/// which would then never update it again.
fn rewrite_note(vault: &dyn VaultWriter, path: &str, content: &str) -> Result<()> {
    let times = FileTimes {
        created_ms: vault.created_ms(path),
        modified_ms: vault.modified_ms(path),
    };
    vault.write_file(path, content.as_bytes(), times)
}

/// Rewrite the relation placeholders queued during database imports into
/// `[[path|name]]` links in the row notes' frontmatter.
fn replace_relation_placeholders(
    run: &Run,
    client: &NotionClient,
    ctx: &ImportContext,
    vault: &dyn VaultWriter,
    base: &ImporterBase,
) -> Result<()> {
    let placeholders: Vec<database::RelationPlaceholder> =
        run.relation_placeholders.borrow().clone();
    if placeholders.is_empty() {
        return Ok(());
    }
    ctx.status("Turning relations into links");
    if run.options.import_linked_databases {
        import_missing_relation_targets(run, client, ctx, vault, base)?;
    }
    for placeholder in placeholders {
        if ctx.should_stop() {
            return Err(ImportError::Cancelled);
        }
        let Some(page_path) = run.page_path(&placeholder.page_id) else {
            continue;
        };
        let file_path = format!("{page_path}.md");
        let Ok(content) = vault.read_file(&file_path) else {
            continue;
        };
        let content = String::from_utf8_lossy(&content).into_owned();
        let mut replacements = HashMap::new();
        for related_id in &placeholder.related_page_ids {
            if let Some(related_path) = run.page_path(related_id) {
                let display = related_path.rsplit('/').next().unwrap_or(&related_path);
                replacements.insert(related_id.clone(), format!("[[{related_path}|{display}]]"));
                continue;
            }
            if let Some(title) = run.related_page_title(client, ctx, related_id) {
                replacements.insert(related_id.clone(), title);
            }
        }
        let new_content =
            database::replace_relation_value(&content, &placeholder.property_key, &replacements);
        if new_content != content {
            rewrite_note(vault, &file_path, &new_content)?;
        }
    }
    Ok(())
}

/// Import databases that relations point at but the selection skipped
/// (opt-in via `import_linked_databases`).
fn import_missing_relation_targets(
    run: &Run,
    client: &NotionClient,
    ctx: &ImportContext,
    vault: &dyn VaultWriter,
    base: &ImporterBase,
) -> Result<()> {
    let placeholders: Vec<database::RelationPlaceholder> =
        run.relation_placeholders.borrow().clone();
    let mut missing: Vec<String> = Vec::new();
    for placeholder in &placeholders {
        if placeholder.target_database_id.is_empty()
            || run.database_info(&placeholder.target_database_id).is_some()
        {
            continue;
        }
        let any_unresolved = placeholder
            .related_page_ids
            .iter()
            .any(|id| run.page_path(id).is_none());
        if any_unresolved {
            missing.push(placeholder.target_database_id.clone());
        }
    }
    for database_id in missing {
        if ctx.should_stop() {
            return Err(ImportError::Cancelled);
        }
        if run.database_info(&database_id).is_some() {
            continue;
        }
        ctx.status(format!(
            "Importing database {database_id} that relations point at"
        ));
        let result = database::import_database_core(
            run,
            client,
            ctx,
            vault,
            base,
            &database_id,
            &run.output_root,
            false,
        );
        if let Err(error) = result {
            if error.is_cancelled() {
                return Err(error);
            }
            ctx.report_failed(format!("Database {database_id}"), Some(error.to_string()));
        }
    }
    Ok(())
}

/// Put `replacement` where `placeholder` stands. On a table row a `|` in it
/// (from a title) would start another cell.
fn fill_mention(content: &str, placeholder: &str, replacement: &str) -> String {
    if !replacement.contains('|') {
        return content.replace(placeholder, replacement);
    }
    let in_cell = blocks::escape_pipes(replacement);
    content
        .split_inclusive('\n')
        .map(|line| {
            let is_row = line.trim_start_matches([' ', '>']).starts_with('|');
            line.replace(placeholder, if is_row { &in_cell } else { replacement })
        })
        .collect()
}

/// Turn `[[NOTION_PAGE:id]]` / `[[NOTION_DB:id]]` mentions into links, or
/// into the title Notion sent when the target is not in the vault.
fn replace_mention_placeholders(
    run: &Run,
    ctx: &ImportContext,
    vault: &dyn VaultWriter,
) -> Result<()> {
    let files = run.mentions_by_file();
    if files.is_empty() {
        return Ok(());
    }
    ctx.status("Turning mentions into links");
    for (file_path, mentions) in files {
        if ctx.should_stop() {
            return Err(ImportError::Cancelled);
        }
        let Ok(content) = vault.read_file(&file_path) else {
            continue;
        };
        let mut content = String::from_utf8_lossy(&content).into_owned();
        let mut changed = false;
        for (id, fallback) in &mentions {
            let replacement = run
                .page_path(id)
                .or_else(|| run.database_info(id).map(|info| info.base_file_path))
                .map_or_else(|| fallback.clone(), |target| format!("[[{target}]]"));
            for kind in ["NOTION_PAGE", "NOTION_DB"] {
                let placeholder = richtext::placeholder(kind, id);
                if content.contains(&placeholder) {
                    content = fill_mention(&content, &placeholder, &replacement);
                    changed = true;
                }
            }
        }
        if changed {
            rewrite_note(vault, &file_path, &content)?;
        }
    }
    Ok(())
}

/// Resolve `[[SYNCED_CHILD_*:id]]` placeholders in synced-block notes,
/// importing missing targets into the output root.
fn replace_synced_child_placeholders(
    run: &Run,
    client: &NotionClient,
    ctx: &ImportContext,
    vault: &dyn VaultWriter,
    base: &ImporterBase,
) -> Result<()> {
    let page_entries: Vec<(String, Vec<String>)> = run
        .synced_child_pages
        .borrow()
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let db_entries: Vec<(String, Vec<String>)> = run
        .synced_child_databases
        .borrow()
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if page_entries.is_empty() && db_entries.is_empty() {
        return Ok(());
    }
    ctx.status("Resolving synced-block children");

    for (file_path, page_ids) in page_entries {
        if ctx.should_stop() {
            return Err(ImportError::Cancelled);
        }
        let full_path = format!("{file_path}.md");
        let Ok(content) = vault.read_file(&full_path) else {
            continue;
        };
        let mut content = String::from_utf8_lossy(&content).into_owned();
        let mut changed = false;
        for page_id in &page_ids {
            let placeholder = richtext::placeholder("SYNCED_CHILD_PAGE", page_id);
            if !content.contains(&placeholder) {
                continue;
            }
            if run.page_path(page_id).is_none() {
                let params = FetchParams {
                    page_id,
                    parent_path: &run.output_root,
                    database_tag: None,
                    custom_file_name: None,
                    page: None,
                    blocks: None,
                };
                if let Err(error) = fetch_and_import_page(run, client, ctx, vault, base, &params) {
                    if error.is_cancelled() {
                        return Err(error);
                    }
                    content = content.replace(&placeholder, "**Page** _(no access)_");
                    changed = true;
                    continue;
                }
            }
            if let Some(path) = run.page_path(page_id) {
                content = content.replace(&placeholder, &format!("[[{path}]]"));
                changed = true;
            }
        }
        if changed {
            rewrite_note(vault, &full_path, &content)?;
        }
    }

    for (file_path, db_ids) in db_entries {
        if ctx.should_stop() {
            return Err(ImportError::Cancelled);
        }
        let full_path = format!("{file_path}.md");
        let Ok(content) = vault.read_file(&full_path) else {
            continue;
        };
        let mut content = String::from_utf8_lossy(&content).into_owned();
        let mut changed = false;
        for db_id in &db_ids {
            let placeholder = richtext::placeholder("SYNCED_CHILD_DATABASE", db_id);
            if !content.contains(&placeholder) {
                continue;
            }
            if run.database_info(db_id).is_none() {
                let result = database::import_database_core(
                    run,
                    client,
                    ctx,
                    vault,
                    base,
                    db_id,
                    &run.output_root,
                    false,
                );
                if let Err(error) = result {
                    if error.is_cancelled() {
                        return Err(error);
                    }
                    let replacement = if database::is_linked_database_error(&error) {
                        database::LINKED_DATABASE_COMMENT.to_string()
                    } else {
                        "**Database** _(no access)_".to_string()
                    };
                    content = content.replace(&placeholder, &replacement);
                    changed = true;
                    continue;
                }
            }
            if let Some(info) = run.database_info(db_id) {
                content = content.replace(&placeholder, &format!("[[{}]]", info.base_file_path));
                changed = true;
            }
        }
        if changed {
            rewrite_note(vault, &full_path, &content)?;
        }
    }
    Ok(())
}

impl Run {
    /// Fetch (and memoize) a user record by id.
    fn remember_user(
        &self,
        ctx: &ImportContext,
        client: &NotionClient,
        user_id: &str,
    ) -> Option<Json> {
        let key = bare_id(user_id);
        let mut map = self.related_user_cache.borrow_mut();
        if let Some(cached) = map.get(&key) {
            return cached.clone();
        }
        if !is_safe_notion_id(user_id) {
            map.insert(key, None);
            return None;
        }
        let fetched = client.get(ctx, &format!("/users/{user_id}")).ok();
        map.insert(key, fetched.clone());
        fetched
    }
}

/// Only allow safe Notion API identifier segments (ASCII alphanumerics, `-`, `_`).
pub(crate) fn is_safe_notion_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
