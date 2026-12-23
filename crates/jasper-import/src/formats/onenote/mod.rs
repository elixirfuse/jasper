//! OneNote notebooks over the Microsoft Graph API (port of the reference
//! `onenote.ts` importer).
//!
//! The importer lists notebooks → section groups → sections → pages, then
//! imports every selected section: each page's HTML+InkML body converts to
//! a markdown note (to-do checkboxes, OneNote tags, attachments fetched
//! through the host's [`HttpTransport`], ink as SVG, code fences, MathML
//! equations), nested under `Notebook/Section group/Section/` with
//! sub-page levels becoming folders.
//!
//! ## Auth
//!
//! The reference drives an OAuth deep link and refreshes the access token
//! mid-import; this crate is a portable core with no OAuth stack, so the
//! **host performs the whole OAuth flow** (device code or deep link) and
//! passes the resulting access token via
//! `format_options["onenote"]["token"]`. Token refresh stays host-side:
//! when Graph rejects the token the importer fails with a message telling
//! the host to mint a fresh one and re-run (import is idempotent via the
//! duplicate-handling options). Graph endpoints are
//! `https://graph.microsoft.com/v1.0/me/onenote/...`.
//!
//! ## Transport injection
//!
//! `FormatImporter::import` has no transport parameter (the registry
//! signature is fixed), so hosts wire their HTTP client either by calling
//! [`run_import`] directly or by installing a process-wide default with
//! [`set_default_transport`] before `import` runs.
//!
//! ## Reference behaviors kept
//!
//! - section pages paginate with `$top=100`/`$skip` (Graph disables
//!   `@odata.nextLink` when `$top` is set), dedup by page id, and stop on
//!   a short batch or a repeated one;
//! - notebook/section-group listings follow `@odata.nextLink`;
//! - page conversion failures are non-fatal and do not count toward the
//!   consecutive-failure stop; six environment failures in a row skip the
//!   remaining pages instead of grinding through a broken session;
//! - throttling (429, or OneNote code `20166`) waits `Retry-After`
//!   seconds (default 60) and retries, bounded (see
//!   [`client::MAX_THROTTLE_WAITS`]);
//! - progress totals grow as page lists are read, then tick per page;
//! - attachments land beside their note; images get stable names derived
//!   from the resource identity so re-runs can find their previous copy.
//!
//! ## Host-side concerns not ported
//!
//! The tree picker, template previews, read-ahead caches, the 90-minute
//! stall abort, and cross-run attachment identity persistence (the
//! reference stores `resource → path` in plugin data) are app concerns
//! with no core counterpart.

mod client;
mod convert;
mod ink;
pub(crate) mod sha2;

#[cfg(test)]
mod tests;

use crate::context::ImportContext;
use crate::error::{ImportError, Result};
use crate::formats::base::{ImporterBase, NoteWrite};
use crate::formats::notion::dom::{self, Handle};
use crate::formats::{FormatId, FormatImporter};
use crate::http::HttpTransport;
use crate::mime;
use crate::options::ImportOptions;
use crate::time::FileTimes;
use crate::util;
use crate::vault::VaultWriter;
use client::{GraphClient, GRAPH_ROOT, PAGES_PER_REQUEST};
use serde_json::Value as Json;
use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

/// The prefix of every imported note folder when the host did not pick
/// one (matching the reference's default output folder).
pub const DEFAULT_OUTPUT_FOLDER: &str = "OneNote";

/// The frontmatter property carrying each note's OneNote page id (the
/// reference's `idProperty`).
pub const ONENOTE_ID_PROPERTY: &str = "onenote-id";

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

/// Importer for OneNote (network picker; no file extensions).
pub struct OneNoteImporter;

impl FormatImporter for OneNoteImporter {
    fn id(&self) -> FormatId {
        FormatId::OneNote
    }

    fn extensions(&self) -> &'static [&'static str] {
        &[]
    }

    fn default_output_folder(&self) -> &'static str {
        DEFAULT_OUTPUT_FOLDER
    }

    fn description(&self) -> &'static str {
        "OneNote notebooks via Microsoft Graph."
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
                "no HTTP transport is wired for the OneNote importer; \
                 hosts call onenote::set_default_transport or onenote::run_import \
                 with their HttpTransport"
                    .into(),
            ));
        };
        run_import(ctx, &*transport, opts, vault)
    }
}

/// Run a OneNote import with an explicit transport (the entry hosts that
/// prefer not to use the process-wide default).
pub fn run_import(
    ctx: &ImportContext,
    transport: &dyn HttpTransport,
    opts: &ImportOptions,
    vault: &dyn VaultWriter,
) -> Result<()> {
    run_import_with_time(ctx, transport, opts, vault, None)
}

/// Same as [`run_import`] with an injected sleeper (tests pace throttle
/// waits without real pauses).
pub(crate) fn run_import_with_time(
    ctx: &ImportContext,
    transport: &dyn HttpTransport,
    opts: &ImportOptions,
    vault: &dyn VaultWriter,
    sleep: Option<client::SleepFn>,
) -> Result<()> {
    let options = OneNoteOptions::from_format_options(opts);
    if options.token.trim().is_empty() {
        return Err(ImportError::InvalidData(
            "a OneNote access token is required: set format_options[\"onenote\"][\"token\"] \
             (the host performs the OAuth flow and refreshes the token)"
                .to_string(),
        ));
    }

    let base =
        ImporterBase::new(FormatId::OneNote, opts).with_source_ids(ONENOTE_ID_PROPERTY, true);
    let output_root = base.resolve_output_folder(vault, DEFAULT_OUTPUT_FOLDER)?;
    let client = match sleep {
        Some(sleep) => GraphClient::with_time(transport, &options.token, sleep),
        None => GraphClient::new(transport, &options.token),
    };
    let run = Run {
        client: &client,
        base: &base,
        ctx,
        vault,
        options: &options,
    };

    ctx.status("Reading notebooks from OneNote");
    let notebooks = read_notebooks(&client, ctx)?;

    let sections = collect_sections(&notebooks, &options, &output_root);
    if sections.is_empty() {
        ctx.report_message(
            "No OneNote sections were found to import; \
             check the account's notebooks or the section/notebook id filters",
        );
        return Ok(());
    }

    // Read every selected page list up front so the progress total stays
    // fixed once importing starts.
    let mut queue: Vec<SectionPages> = Vec::new();
    for (index, section) in sections.iter().enumerate() {
        if ctx.should_stop() {
            return Err(ImportError::Cancelled);
        }
        ctx.status(status_finding_notes(&section.name, index, sections.len()));
        let pages = match fetch_section_pages(&client, ctx, &section.id) {
            Ok(pages) => pages,
            Err(error) => {
                ctx.report_failed(&section.name, Some(error.to_string()));
                continue;
            }
        };
        if pages.is_empty() {
            continue;
        }
        let total_so_far: usize = queue.iter().map(|read| read.pages.len()).sum();
        queue.push(SectionPages {
            path: section.path.clone(),
            pages,
        });
        ctx.report_progress(
            0,
            (total_so_far + queue.last().map_or(0, |r| r.pages.len())) as u64,
        );
    }
    if ctx.should_stop() {
        return Err(ImportError::Cancelled);
    }

    let total: usize = queue.iter().map(|read| read.pages.len()).sum();
    ctx.status(format!("Importing {total} notes from OneNote",));
    ctx.report_progress(0, total as u64);

    // (section index, page index) pairs, flattened in import order.
    let mut order: Vec<(usize, usize)> = Vec::with_capacity(total);
    for (section_index, read) in queue.iter().enumerate() {
        for page_index in 0..read.pages.len() {
            order.push((section_index, page_index));
        }
    }

    let mut current: u64 = 0;
    let mut consecutive_failures: u32 = 0;
    for &(section_index, page_index) in &order {
        if ctx.should_stop() {
            return Err(ImportError::Cancelled);
        }
        let section = &queue[section_index];
        let page = &section.pages[page_index];
        let title = untitled_or(&page.title);
        ctx.status(format!("Importing {title}"));

        let outcome = match client.fetch_text(ctx, &page_content_url(&page.id)) {
            Ok(content) => run.process_file(page, section, page_index, &title, &content),
            Err(error) => Err(ProcessFailure::environment(error)),
        };
        match outcome {
            Ok(()) => consecutive_failures = 0,
            Err(failure) => {
                ctx.report_failed(&title, Some(failure.message.clone()));
                // A page-specific failure says nothing about the rest of
                // the import; environment failures repeating in a row do.
                if !failure.page_content {
                    consecutive_failures += 1;
                    if consecutive_failures > 5 {
                        ctx.status("too many consecutive failures; skipping the remaining pages");
                        for (rest_section, rest_page) in
                            order_iter_after(&order, section_index, page_index)
                        {
                            let rest = &queue[rest_section].pages[rest_page];
                            ctx.report_skipped(
                                untitled_or(&rest.title),
                                Some("too many consecutive failures".to_string()),
                            );
                        }
                        ctx.report_progress(total as u64, total as u64);
                        return Ok(());
                    }
                }
            }
        }
        current += 1;
        ctx.report_progress(current, total as u64);
    }

    ctx.status("Import complete");
    Ok(())
}

fn order_iter_after<'a>(
    order: &'a [(usize, usize)],
    section_index: usize,
    page_index: usize,
) -> impl Iterator<Item = (usize, usize)> + 'a {
    let past = order
        .iter()
        .position(|&(s, p)| s == section_index && p == page_index)
        .map(|at| at + 1)
        .unwrap_or(order.len());
    order[past..].iter().copied()
}

// ---------------------------------------------------------------------------
// Options
// ---------------------------------------------------------------------------

/// Per-format settings, read from `format_options["onenote"]` (the
/// camelCase `onenoteApi` key is accepted too).
#[derive(Debug, Clone, Default)]
pub struct OneNoteOptions {
    /// The access token the host obtained through OAuth.
    pub token: String,
    /// Download file attachments outside the embeddable format list.
    pub import_incompatible_attachments: bool,
    /// Restrict the import to these notebook ids (empty = all).
    pub notebook_ids: Vec<String>,
    /// Restrict the import to these section ids (empty = all).
    pub section_ids: Vec<String>,
}

impl OneNoteOptions {
    fn from_format_options(opts: &ImportOptions) -> Self {
        let mut map = opts.options_for("onenote");
        if map.is_empty() {
            map = opts.options_for("onenoteApi");
        }
        let list = |key: &str| -> Vec<String> {
            map.get(key)
                .and_then(Json::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Json::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        Self {
            token: ImportOptions::string_option(&map, "token").unwrap_or_default(),
            import_incompatible_attachments: ImportOptions::bool_option(
                &map,
                "import_incompatible_attachments",
                false,
            ),
            notebook_ids: list("notebook_ids"),
            section_ids: list("section_ids"),
        }
    }
}

// ---------------------------------------------------------------------------
// Source model
// ---------------------------------------------------------------------------

pub(crate) struct Notebook {
    pub id: String,
    pub name: String,
    pub groups: Vec<SectionGroup>,
    pub sections: Vec<Section>,
}

pub(crate) struct SectionGroup {
    pub name: String,
    /// URL of this group's own section-group collection (Graph hands it
    /// back per group; nested levels are read from here).
    pub groups_url: String,
    pub groups: Vec<SectionGroup>,
    pub sections: Vec<Section>,
}

pub(crate) struct Section {
    pub id: String,
    pub name: String,
}

pub(crate) struct Page {
    pub id: String,
    pub title: String,
    pub created_ms: Option<i64>,
    pub modified_ms: Option<i64>,
    /// Sub-page depth (0 = top level).
    pub level: u32,
}

/// One section queued for import, with its destination folder.
struct SectionPages {
    /// Vault-relative folder every page of this section nests under.
    path: String,
    pages: Vec<Page>,
}

/// A selected section and where its notes will land.
struct SectionRef {
    id: String,
    name: String,
    path: String,
}

fn jstr(value: &Json, key: &str) -> String {
    value
        .get(key)
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_string()
}

fn jtime(value: &Json, key: &str) -> Option<i64> {
    let raw = value.get(key).and_then(Json::as_str)?;
    crate::time::unix_ms_from_iso8601(raw)
}

fn parse_notebook(value: &Json) -> Notebook {
    Notebook {
        id: jstr(value, "id"),
        name: display_name_or(value, "Untitled Notebook"),
        groups: value
            .get("sectionGroups")
            .and_then(Json::as_array)
            .map(|items| items.iter().map(parse_section_group).collect())
            .unwrap_or_default(),
        sections: parse_sections(value),
    }
}

fn parse_section_group(value: &Json) -> SectionGroup {
    SectionGroup {
        name: display_name_or(value, "Untitled"),
        groups_url: jstr(value, "sectionGroupsUrl"),
        groups: value
            .get("sectionGroups")
            .and_then(Json::as_array)
            .map(|items| items.iter().map(parse_section_group).collect())
            .unwrap_or_default(),
        sections: parse_sections(value),
    }
}

fn parse_sections(value: &Json) -> Vec<Section> {
    value
        .get("sections")
        .and_then(Json::as_array)
        .map(|items| {
            items
                .iter()
                .map(|section| Section {
                    id: jstr(section, "id"),
                    name: display_name_or(section, "Untitled Section"),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn display_name_or(value: &Json, fallback: &str) -> String {
    let name = jstr(value, "displayName");
    if name.trim().is_empty() {
        fallback.to_string()
    } else {
        name
    }
}

fn parse_page(value: &Json) -> Page {
    Page {
        id: jstr(value, "id"),
        title: jstr(value, "title"),
        created_ms: jtime(value, "createdDateTime"),
        modified_ms: jtime(value, "lastModifiedDateTime"),
        level: value.get("level").and_then(Json::as_u64).unwrap_or(0) as u32,
    }
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

fn read_notebooks(client: &GraphClient<'_>, ctx: &ImportContext) -> Result<Vec<Notebook>> {
    let query = client::query_string(&[
        (
            "$expand",
            "sections($select=id,displayName),sectionGroups($expand=sections,sectionGroups)",
        ),
        ("$select", "id,displayName,lastModifiedDateTime"),
        ("$orderby", "lastModifiedDateTime DESC"),
    ]);
    let url = format!("{GRAPH_ROOT}/me/onenote/notebooks?{query}");
    let mut raw = Vec::new();
    client.fetch_wrapped(Some(ctx), &url, &mut raw)?;
    let mut notebooks: Vec<Notebook> = raw.iter().map(parse_notebook).collect();

    // The top-level expand reaches one group deep; deeper levels come
    // from each group's own sectionGroups collection, fully expanded as
    // they are read.
    let mut total_groups = 0usize;
    for notebook in &mut notebooks {
        for group in &mut notebook.groups {
            fetch_nested_section_groups(client, ctx, group, 1, &mut total_groups)?;
        }
    }
    Ok(notebooks)
}

/// Deepest section-group nesting read. Each level is a request and a stack
/// frame here and in `walk_sections`, and the URLs come from the server,
/// which could nest fresh groups forever. OneNote nests a few levels.
const MAX_SECTION_GROUP_DEPTH: usize = 32;
const MAX_SECTION_GROUPS: usize = 5_000;
const MAX_SECTION_PAGE_BATCHES: usize = 10_000;

fn fetch_nested_section_groups(
    client: &GraphClient<'_>,
    ctx: &ImportContext,
    group: &mut SectionGroup,
    depth: usize,
    total_groups: &mut usize,
) -> Result<()> {
    // The parent expand reaches only one level deep; every group's own
    // section-group collection is re-read (expanded with both its child
    // groups and its sections) the way the reference does.
    if group.groups_url.is_empty() {
        return Ok(());
    }
    if depth >= MAX_SECTION_GROUP_DEPTH {
        group.groups.clear();
        ctx.report_failed(
            format!("Section group {}", group.name),
            Some(format!(
                "section groups nested more than {MAX_SECTION_GROUP_DEPTH} levels deep; deeper groups skipped"
            )),
        );
        return Ok(());
    }
    *total_groups += 1;
    if *total_groups > MAX_SECTION_GROUPS {
        group.groups.clear();
        ctx.report_failed(
            format!("Section group {}", group.name),
            Some(format!(
                "section group count exceeded {MAX_SECTION_GROUPS}; remaining groups skipped"
            )),
        );
        return Ok(());
    }
    let url = format!(
        "{}?{}",
        group.groups_url,
        client::query_string(&[("$expand", "sectionGroups($expand=sections),sections")])
    );
    let mut raw = Vec::new();
    client.fetch_wrapped(Some(ctx), &url, &mut raw)?;
    group.groups = raw.iter().map(parse_section_group).collect();
    for child in &mut group.groups {
        fetch_nested_section_groups(client, ctx, child, depth + 1, total_groups)?;
    }
    Ok(())
}

/// Every page of a section, in the section's own order. Setting `$top`
/// disables `@odata.nextLink`, so the walk paginates with `$skip` and
/// stops on a short batch or on a server that ignores `$skip`.
fn fetch_section_pages(
    client: &GraphClient<'_>,
    ctx: &ImportContext,
    section_id: &str,
) -> Result<Vec<Page>> {
    let mut pages: Vec<Page> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut skip = 0usize;
    for _ in 0..MAX_SECTION_PAGE_BATCHES {
        let query = client::query_string(&[
            (
                "$select",
                "id,title,createdDateTime,lastModifiedDateTime,level,order,contentUrl",
            ),
            ("$orderby", "order"),
            ("pagelevel", "true"),
            ("$top", &PAGES_PER_REQUEST.to_string()),
            ("$skip", &skip.to_string()),
        ]);
        let url = format!("{GRAPH_ROOT}/me/onenote/sections/{section_id}/pages?{query}");
        let mut batch = Vec::new();
        client.fetch_wrapped(Some(ctx), &url, &mut batch)?;

        let mut fresh = 0usize;
        for value in &batch {
            let id = jstr(value, "id");
            // A page without an id cannot be fetched later; it is dropped
            // here rather than poisoning the dedup walk.
            if id.is_empty() || !seen.insert(id) {
                continue;
            }
            pages.push(parse_page(value));
            fresh += 1;
        }

        if batch.len() < PAGES_PER_REQUEST {
            return Ok(pages);
        }
        // A full batch could always be followed by another; a repeated
        // full batch means the paging went unanswered.
        if fresh == 0 {
            return Ok(pages);
        }
        skip += PAGES_PER_REQUEST;
    }
    Ok(pages)
}

/// The selected sections, in notebook order (groups before sections at
/// every level), each with its destination folder path.
fn collect_sections(
    notebooks: &[Notebook],
    options: &OneNoteOptions,
    output_root: &str,
) -> Vec<SectionRef> {
    let notebook_filter: Option<&HashSet<String>> = if options.notebook_ids.is_empty() {
        None
    } else {
        Some(&options.notebook_ids.iter().cloned().collect())
    };
    let section_filter: Option<&HashSet<String>> = if options.section_ids.is_empty() {
        None
    } else {
        Some(&options.section_ids.iter().cloned().collect())
    };

    let mut out = Vec::new();
    for notebook in notebooks {
        if let Some(filter) = notebook_filter {
            if !filter.contains(&notebook.id) {
                continue;
            }
        }
        let notebook_path = join_sanitized(output_root, &notebook.name);
        walk_sections(
            &notebook_path,
            &notebook.groups,
            &notebook.sections,
            section_filter,
            &mut out,
        );
    }
    out
}

fn walk_sections(
    prefix: &str,
    groups: &[SectionGroup],
    sections: &[Section],
    filter: Option<&HashSet<String>>,
    out: &mut Vec<SectionRef>,
) {
    for group in groups {
        let path = join_sanitized(prefix, &group.name);
        walk_sections(&path, &group.groups, &group.sections, filter, out);
    }
    for section in sections {
        if let Some(filter) = filter {
            if !filter.contains(&section.id) {
                continue;
            }
        }
        let path = join_sanitized(prefix, &section.name);
        out.push(SectionRef {
            id: section.id.clone(),
            name: section.name.clone(),
            path,
        });
    }
}

fn join_sanitized(prefix: &str, name: &str) -> String {
    let sanitized = util::sanitize_file_name(name, prefix);
    if prefix.is_empty() {
        sanitized
    } else {
        format!("{prefix}/{sanitized}")
    }
}

fn status_finding_notes(title: &str, index: usize, sections: usize) -> String {
    if sections > 1 {
        format!(
            "Finding notes in {title} (section {} of {sections})",
            index + 1
        )
    } else {
        format!("Finding notes in {title}")
    }
}

/// `GET .../pages/{id}/content?includeInkML=true` — the HTML and ink of
/// one page.
fn page_content_url(page_id: &str) -> String {
    format!("{GRAPH_ROOT}/me/onenote/pages/{page_id}/content?includeInkML=true")
}

fn untitled_or(title: &str) -> String {
    if title.trim().is_empty() {
        format!("Untitled-{}", timestamp_suffix())
    } else {
        title.to_string()
    }
}

/// `YYYYMMDDHHmmss` for the untitled fallback name.
fn timestamp_suffix() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let seconds_of_day = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (
        seconds_of_day / 3_600,
        (seconds_of_day % 3_600) / 60,
        seconds_of_day % 60,
    );
    format!("{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}")
}

/// Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

// ---------------------------------------------------------------------------
// Page import
// ---------------------------------------------------------------------------

/// How one page's failure classifies for the consecutive-failure stop.
struct ProcessFailure {
    message: String,
    /// The page's own content was at fault (conversion), not the
    /// environment — it does not count toward the stop.
    page_content: bool,
}

impl ProcessFailure {
    fn environment(error: impl std::fmt::Display) -> Self {
        Self {
            message: error.to_string(),
            page_content: false,
        }
    }

    fn content(error: impl std::fmt::Display) -> Self {
        Self {
            message: error.to_string(),
            page_content: true,
        }
    }
}

struct Run<'a> {
    client: &'a GraphClient<'a>,
    base: &'a ImporterBase,
    ctx: &'a ImportContext,
    vault: &'a dyn VaultWriter,
    options: &'a OneNoteOptions,
}

impl Run<'_> {
    /// Convert and write one page.
    fn process_file(
        &self,
        page: &Page,
        section: &SectionPages,
        page_index: usize,
        title: &str,
        content: &str,
    ) -> std::result::Result<(), ProcessFailure> {
        // OneNote returns page data and ink data in one body; split them.
        let split = convert::convert_format(content).map_err(ProcessFailure::content)?;

        let folder_path = page_folder_path(&section.path, &section.pages, page_index);
        self.base
            .ensure_folder(self.vault, &folder_path)
            .map_err(ProcessFailure::environment)?;
        let note_stem = self
            .base
            .note_file_name(title, &folder_path)
            .trim_end_matches(".md")
            .to_string();
        let times = FileTimes::from_millis(
            page.created_ms.or(page.modified_ms),
            page.modified_ms.or(page.created_ms),
        );

        // Ink drawings become an SVG beside the note, embedded at the end.
        let mut ink_embed = String::new();
        if let Some(svg) = ink::inkml_to_svg(&split.inkml) {
            let svg_name = format!("{} - Ink.svg", util::sanitize_file_name(title, ""));
            match self.base.write_attachment(
                self.ctx,
                self.vault,
                &folder_path,
                &svg_name,
                svg.as_bytes(),
                times,
            ) {
                Ok(Some(path)) => ink_embed = format!("\n\n![[{path}]]\n"),
                Ok(None) => {}
                Err(error) => {
                    self.ctx
                        .report_failed(format!("Ink for {title}"), Some(error.to_string()));
                }
            }
        }

        // Tags first, then attachments, then markdown.
        let tagged_html = convert::convert_page_tags(&split.html);
        let root = convert::parse_page(&tagged_html);
        self.place_attachments(&root, &folder_path, &note_stem, times);
        let mut markdown = convert::page_to_markdown(&root);
        markdown.push_str(&ink_embed);

        let mut properties = serde_json::Map::new();
        properties.insert(
            ONENOTE_ID_PROPERTY.to_string(),
            Json::String(page.id.clone()),
        );
        let full_content = util::serialize_front_matter(&properties) + &markdown;

        let mut variables = serde_json::Map::new();
        variables.insert("sourceId".into(), Json::String(page.id.clone()));
        let outcome = self
            .base
            .write_note(
                self.ctx,
                self.vault,
                &folder_path,
                title,
                &full_content,
                NoteWrite {
                    source_id: Some(page.id.clone()),
                    times,
                    template_variables: Some(variables),
                },
            )
            .map_err(ProcessFailure::environment)?;
        if outcome.written() {
            self.ctx.report_note_success(title);
        }
        Ok(())
    }

    /// Download the page's attachments and splice their embeds into the
    /// page DOM (the reference `getAllAttachments`).
    fn place_attachments(&self, root: &Handle, folder: &str, note_stem: &str, times: FileTimes) {
        self.place_file_attachments(root, folder, times);
        self.place_images(root, folder, note_stem, times);
        self.place_videos(root);
    }

    /// `<object data-attachment=... data=...>` file attachments: the
    /// fallback content stays in place, and a downloaded attachment
    /// becomes an embed paragraph before it.
    fn place_file_attachments(&self, root: &Handle, folder: &str, times: FileTimes) {
        let objects = dom::collect_located(root, &|node| {
            dom::element_name(node).as_deref() == Some("object")
        });
        for located in objects {
            if !located.is_attached() {
                continue;
            }
            // The fallback content stays, in order, after the embed.
            let children = dom::take_children(&located.node);
            insert_after(&located.parent, &located.node, children);

            let Some(original_name) = dom::get_attr(&located.node, "data-attachment") else {
                self.ctx.report_failed(
                    "OneNote attachment",
                    Some("attachment has no name".to_string()),
                );
                continue;
            };

            let extension = util::extension_from_name(&original_name)
                .map(|ext| ext.to_ascii_lowercase())
                .unwrap_or_default();
            if !ATTACHMENT_EXTS.contains(&extension.as_str())
                && !self.options.import_incompatible_attachments
            {
                // A file the user chose not to import is passed over, not
                // reported failed.
                continue;
            }

            let Some(content_location) = dom::get_attr(&located.node, "data") else {
                self.ctx.report_failed(
                    &original_name,
                    Some("attachment has no download URL".to_string()),
                );
                continue;
            };

            match self.fetch_and_write(&original_name, &content_location, folder, times) {
                Ok((_path, file_name)) => {
                    // File attachments embed by their name; images carry
                    // their full path as a link target.
                    let embed = dom::element("p");
                    dom::append_child(&embed, dom::text_node(&format!("![[{file_name}]]")));
                    located.replace_with(vec![embed]);
                }
                Err(error) => {
                    self.ctx.report_failed(&original_name, Some(error));
                }
            }
        }
    }

    /// `<img data-fullres-src=...>` images: fetched into stable names and
    /// re-pointed at their vault paths.
    fn place_images(&self, root: &Handle, folder: &str, note_stem: &str, times: FileTimes) {
        let images = dom::collect_located(root, &|node| {
            dom::element_name(node).as_deref() == Some("img")
        });
        for located in images {
            if !located.is_attached() {
                continue;
            }
            // OneNote stores its OCR output in alt text; display text
            // after a pipe would break table cells, so it never carries
            // over.
            dom::remove_attr(&located.node, "alt");

            let Some(content_location) = dom::get_attr(&located.node, "data-fullres-src") else {
                self.ctx.report_failed(
                    "OneNote image",
                    Some("image has no download URL".to_string()),
                );
                continue;
            };
            let declared_type =
                dom::get_attr(&located.node, "data-fullres-src-type").unwrap_or_default();
            let mut extension = mime::extension_for_mime(&declared_type);
            if extension.is_empty() {
                extension = "png";
            }
            let source_name = format!("{note_stem} image.{extension}");
            let output_name = convert::resource_filename(&source_name, &content_location);

            match self.fetch_and_write(&output_name, &content_location, folder, times) {
                Ok((path, _)) => dom::set_attr(&located.node, "src", &convert::encode_uri(&path)),
                Err(error) => {
                    self.ctx.report_failed(&output_name, Some(error));
                }
            }
        }
    }

    /// Online videos are iframes; only YouTube embeds translate.
    fn place_videos(&self, root: &Handle) {
        let videos = dom::collect_located(root, &|node| {
            dom::element_name(node).as_deref() == Some("iframe")
        });
        for located in videos {
            if !located.is_attached() {
                continue;
            }
            let src = dom::get_attr(&located.node, "src").unwrap_or_default();
            if src.contains("youtube.com") || src.contains("youtu.be") {
                let embed = dom::text_node(&format!("![Embedded YouTube video]({src})"));
                located.replace_with(vec![embed]);
            } else {
                // Any other website converts to a basic link.
                let link = dom::element("a");
                dom::set_attr(&link, "href", &src);
                located.replace_with(vec![link]);
            }
        }
    }

    /// Download one resource and write it beside the note. Returns
    /// `(vault path, file name)` — the path is where the bytes landed
    /// (or already were), the name is what a wiki embed links by.
    fn fetch_and_write(
        &self,
        name: &str,
        content_location: &str,
        folder: &str,
        times: FileTimes,
    ) -> std::result::Result<(String, String), String> {
        let bytes = self
            .client
            .download_attachment(self.ctx, content_location, name)
            .map_err(|error| error.to_string())?;
        let clean = util::sanitize_attachment_name(name, folder);
        let desired = join_sanitized(folder, &clean);
        match self
            .base
            .write_attachment(self.ctx, self.vault, folder, name, &bytes, times)
        {
            // The writer may pick a free sibling (`name 1.pdf`) when the
            // name is taken by different bytes: embed the name it actually
            // wrote, or the note links to the other file.
            Ok(Some(path)) => {
                let written = path.rsplit('/').next().unwrap_or(&clean).to_string();
                Ok((path, written))
            }
            // Skipped duplicate handling: the existing file is the copy.
            Ok(None) => Ok((desired, clean)),
            Err(error) => Err(error.to_string()),
        }
    }
}

fn insert_after(parent: &Handle, node: &Handle, mut new_children: Vec<Handle>) {
    let mut siblings = parent.children.borrow_mut();
    let idx = siblings
        .iter()
        .position(|c| std::rc::Rc::ptr_eq(c, node))
        .unwrap_or(0);
    let tail = siblings.split_off(idx + 1);
    siblings.append(&mut new_children);
    siblings.extend(tail);
}

/// The destination folder of one page: the section folder, plus a folder
/// per ancestor when the page sits below other pages. A top-level page
/// with children of its own owns a folder named after it; every deeper
/// page nests under all the pages above it.
fn page_folder_path(section_path: &str, pages: &[Page], index: usize) -> String {
    let page = &pages[index];
    if page.level == 0 {
        let has_children = pages.get(index + 1).is_some_and(|next| next.level != 0);
        if has_children {
            join_sanitized(section_path, &page.title)
        } else {
            section_path.to_string()
        }
    } else {
        let mut ancestors: Vec<String> = Vec::new();
        let mut wanted = i64::from(page.level) - 1;
        let mut i = index;
        while i > 0 && wanted >= 0 {
            i -= 1;
            let above = &pages[i];
            // Deeper than what is being looked for: another page's
            // subtree, which this page is not in.
            if i64::from(above.level) > wanted {
                continue;
            }
            ancestors.insert(0, util::sanitize_file_name(&above.title, section_path));
            // Carry on from the level this page is actually at, so a
            // subpage whose own parent is missing still lands inside the
            // page it follows rather than an earlier one.
            wanted = i64::from(above.level) - 1;
        }
        if ancestors.is_empty() {
            section_path.to_string()
        } else {
            format!("{section_path}/{}", ancestors.join("/"))
        }
    }
}

/// The embeddable/downloadable attachment formats (the reference's
/// `ATTACHMENT_EXTS`).
const ATTACHMENT_EXTS: [&str; 23] = [
    "png", "webp", "jpg", "jpeg", "gif", "bmp", "svg", "avif", //
    "mp3", "wav", "m4a", "3gp", "flac", "ogg", "oga", "opus", //
    "mp4", "webm", "ogv", "mov", "mkv", "mpg", //
    "pdf",
];

#[cfg(test)]
#[path = "hostile_tests.rs"]
mod hostile_tests;
