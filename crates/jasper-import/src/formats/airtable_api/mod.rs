//! Airtable API import: one note per record, a `.base` table file per
//! table, attachments downloaded once and referenced from both the note
//! body and the frontmatter.
//!
//! The host injects the HTTP client via [`crate::http::HttpTransport`].
//! Options live under `format_options["airtable"]`:
//!
//! - `token` (required): Airtable personal access token.
//! - `base_id`: import one base instead of every base the token sees.
//! - `download_attachments` (default true).
//! - `record_id` (default false): write the record id into frontmatter.
//! - `views` (default false): probe per-view membership and write a
//!   `Views` frontmatter property.
//! - `table_formulas` (default true): convert convertible Airtable
//!   formulas into the `.base` file instead of static values.

mod attachments;
mod client;
mod fields;
mod formula;
mod model;
mod record_note;
mod table_formulas;

use crate::context::ImportContext;
use crate::error::{ImportError, Result};
use crate::formats::{FormatId, FormatImporter};
use crate::model::SourceRoot;
use crate::options::{DuplicateHandling, ImportOptions};
use crate::vault::{normalize_vault_path, VaultWriter};
use serde_json::Value as Json;

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
use attachments::DownloadContext;
use client::{AirtableClient, RecordsQuery};
use model::{FieldSchema, Record, TableInfo};
use record_note::{build_record_note, RecordNoteContext};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

static DEFAULT_TRANSPORT: std::sync::Mutex<Option<std::sync::Arc<dyn crate::http::HttpTransport>>> =
    std::sync::Mutex::new(None);

/// Install the HTTP client hosts use for this importer. Installing again
/// replaces the previous transport (tests re-install per run).
pub fn set_default_transport(transport: std::sync::Arc<dyn crate::http::HttpTransport>) {
    *DEFAULT_TRANSPORT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(transport);
}

/// The installed default transport (per-format override, or process-wide fallback).
pub fn default_transport() -> Option<std::sync::Arc<dyn crate::http::HttpTransport>> {
    DEFAULT_TRANSPORT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .or_else(crate::http::default_transport)
}

/// Importer for Airtable (network picker; no file extensions).
pub struct AirtableApiImporter;

impl FormatImporter for AirtableApiImporter {
    fn id(&self) -> FormatId {
        FormatId::AirtableApi
    }

    fn extensions(&self) -> &'static [&'static str] {
        &[]
    }

    fn default_output_folder(&self) -> &'static str {
        "Airtable"
    }

    fn description(&self) -> &'static str {
        "Airtable bases via the Airtable API."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        _source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let Some(transport) = default_transport() else {
            return Err(ImportError::Unsupported(
                "no HTTP transport installed: call \
                 jasper_import::formats::airtable_api::set_default_transport \
                 (or route through the FFI layer) before importing from Airtable"
                    .to_string(),
            ));
        };
        let run = Run::from_options(opts)?;
        // Notes record their Airtable id, so a renamed record updates the note
        // an earlier import wrote, wherever the user moved it.
        let base = crate::formats::base::ImporterBase::new(FormatId::AirtableApi, opts)
            .with_source_ids(record_note::RECORD_ID_PROPERTY, true);
        let output_root = base.resolve_output_folder(vault, self.default_output_folder())?;
        let client = AirtableClient::new(transport.as_ref(), &run.token);

        ctx.status("Connecting to the Airtable API");
        let bases = client.fetch_bases(ctx)?;
        let bases: Vec<&Json> = match &run.base_id {
            Some(id) => bases.iter().filter(|b| str_field(b, "id") == *id).collect(),
            None => bases.iter().collect(),
        };
        if bases.is_empty() {
            ctx.report_message(
                "No bases were reachable with this token; check the token \
                 and the baseId option",
            );
            return Ok(());
        }

        for value in bases {
            if ctx.should_stop() {
                return Err(ImportError::Cancelled);
            }
            let base_id = str_field(value, "id");
            let base_name = str_field(value, "name");
            ctx.status(format!("Importing base {base_name}"));
            // One unreachable or broken base must not cost the others
            // (upstream reports it and continues with the next base).
            let result = client.fetch_table_schema(ctx, &base_id).and_then(|tables| {
                import_base(
                    &run,
                    &client,
                    ctx,
                    vault,
                    &base,
                    &output_root,
                    &base_id,
                    &base_name,
                    &tables,
                )
            });
            if let Err(error) = result {
                if error.is_cancelled() {
                    return Err(error);
                }
                ctx.report_failed_err(format!("Base: {base_name}"), error);
            }
        }
        Ok(())
    }
}

/// Per-run settings.
struct Run {
    token: String,
    base_id: Option<String>,
    download_attachments: bool,
    record_id: bool,
    views: bool,
    table_formulas: bool,
}

impl Run {
    fn from_options(opts: &ImportOptions) -> Result<Self> {
        let map = opts.options_for("airtable");
        let token = ImportOptions::string_option(&map, "token")
            .or_else(|| ImportOptions::string_option(&map, "personalAccessToken"))
            .unwrap_or_default();
        if token.trim().is_empty() {
            return Err(ImportError::InvalidData(
                "an Airtable personal access token is required: set \
                 format_options[\"airtable\"][\"token\"]"
                    .to_string(),
            ));
        }
        Ok(Self {
            token,
            base_id: ImportOptions::string_option(&map, "base_id")
                .or_else(|| ImportOptions::string_option(&map, "baseId")),
            download_attachments: ImportOptions::bool_option(&map, "download_attachments", true),
            record_id: ImportOptions::bool_option(&map, "record_id", false),
            views: ImportOptions::bool_option(&map, "views", false),
            table_formulas: ImportOptions::bool_option(&map, "table_formulas", true),
        })
    }
}

fn str_field(value: &Json, key: &str) -> String {
    value
        .get(key)
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Import one base: every table, one note per record.
#[allow(clippy::too_many_arguments)]
fn import_base(
    run: &Run,
    client: &AirtableClient,
    ctx: &ImportContext,
    vault: &dyn VaultWriter,
    base: &crate::formats::base::ImporterBase,
    output_root: &str,
    base_id: &str,
    base_name: &str,
    tables: &[Json],
) -> Result<()> {
    let table_infos: Vec<TableInfo> = tables.iter().filter_map(TableInfo::from_json).collect();

    // Tables live under root/base/table (upstream layout): two bases each
    // with a `Tasks` table otherwise share a folder and overwrite notes and
    // `Tasks.base`. A nameless base falls back to root/table, as upstream.
    let base_root = if base_name.is_empty() {
        output_root.to_string()
    } else {
        normalize_vault_path(&format!(
            "{output_root}/{}",
            crate::util::sanitize_file_name(base_name, output_root)
        ))?
    };
    let output_root = base_root.as_str();

    // Properties the importer writes itself; fields must not share them.
    let mut reserved = vec![LINK_PROPERTY, record_note::RECORD_ID_PROPERTY];
    if run.views {
        reserved.push(VIEW_PROPERTY);
    }
    // Field id -> property name across the base (lookups can cross tables).
    let mut property_name_by_id = BTreeMap::new();
    // Fields a lookup cannot read from the linked note: the primary field is
    // the file name, and a computed one may live in that table's `.base`.
    let mut not_in_notes: BTreeSet<String> = BTreeSet::new();
    for table in &table_infos {
        let (names, _) =
            record_note::default_property_config(table.fields.iter().cloned(), &reserved);
        for field in &table.fields {
            if let Some(name) = names.get(&field.name) {
                property_name_by_id.insert(field.id.clone(), name.clone());
            }
            let computed = matches!(
                field.kind.as_str(),
                "formula" | "count" | "multipleLookupValues" | "rollup"
            );
            if computed || field.id == table.primary_field_id {
                not_in_notes.insert(field.id.clone());
            }
        }
    }

    // Tables whose records could not be read, by id.
    let mut unread: BTreeSet<String> = BTreeSet::new();

    // Fetch every table's records up front so linked records resolve to
    // planned paths across tables regardless of schema order.
    let mut records_by_table: HashMap<String, Vec<Record>> = HashMap::new();
    for table in &table_infos {
        if table.fields.is_empty() {
            continue;
        }
        let records = client.select_records(
            ctx,
            base_id,
            &table.id,
            &RecordsQuery {
                view: None,
                fields: table.fields.iter().map(|f| f.name.clone()).collect(),
                max_records: None,
            },
        );
        // One unreadable table must not cost the others; links to its
        // records become the "Unknown record" text.
        let records = match records {
            Ok(records) => records,
            Err(error) if error.is_cancelled() => return Err(error),
            Err(error) => {
                ctx.report_failed_err(format!("Table: {base_name} / {}", table.name), error);
                not_in_notes.extend(table.fields.iter().map(|field| field.id.clone()));
                unread.insert(table.id.clone());
                continue;
            }
        };
        let records: Vec<Record> = records.iter().filter_map(Record::from_json).collect();
        records_by_table.insert(table.id.clone(), records);
    }

    // Plan pass across ALL tables: record id -> destination path, so
    // linked records resolve regardless of import order.
    let mut planned: HashMap<String, String> = HashMap::new();
    let mut claimed: HashSet<String> = HashSet::new();
    let mut next_suffix: HashMap<String, u32> = HashMap::new();
    // Record ids whose planned path is that record's earlier import.
    let mut earlier: HashSet<String> = HashSet::new();
    for table in &table_infos {
        let records = records_by_table.get(&table.id).cloned().unwrap_or_default();
        let table_folder = normalize_vault_path(&format!(
            "{output_root}/{}",
            crate::util::sanitize_file_name(&table.name, output_root)
        ))?;
        let primary_field_name = table
            .fields
            .iter()
            .find(|f| f.id == table.primary_field_id)
            .map(|f| f.name.clone())
            .unwrap_or_default();
        for record in &records {
            // Empty rows become no note (upstream `isEmptyRecord`); the
            // write pass reports them as skipped.
            if record_note::is_empty_record(record) {
                continue;
            }
            let title = record_note::record_title(record, &primary_field_name);
            let file_name = format!(
                "{}.md",
                crate::util::sanitize_file_name(&title, &table_folder)
            );
            let candidate = normalize_vault_path(&format!("{table_folder}/{file_name}"))?;
            // `claimed` holds lowercased paths: titles that differ only by
            // case are one file on a case-insensitive filesystem.
            let previous = match base.duplicates() {
                DuplicateHandling::CreateCopy => None,
                _ => base
                    .previously_imported(vault, &candidate, Some(&record.id))
                    .filter(|path| !claimed.contains(&path.to_lowercase())),
            };
            if let Some(path) = previous {
                claimed.insert(path.to_lowercase());
                earlier.insert(record.id.clone());
                planned.insert(record.id.clone(), path);
                continue;
            }
            let mut final_path = candidate.clone();
            if claimed.contains(&final_path.to_lowercase()) || vault.exists(&final_path) {
                let (stem, ext) = match file_name.rfind('.') {
                    Some(idx) if idx > 0 => (&file_name[..idx], &file_name[idx..]),
                    _ => (file_name.as_str(), ""),
                };
                let key = candidate.to_lowercase();
                let start = *next_suffix.get(&key).unwrap_or(&1);
                for n in start..100_000u32 {
                    let probe = normalize_vault_path(&format!("{table_folder}/{stem} {n}{ext}"))?;
                    if !claimed.contains(&probe.to_lowercase()) && !vault.exists(&probe) {
                        next_suffix.insert(key, n + 1);
                        final_path = probe;
                        break;
                    }
                }
            }
            claimed.insert(final_path.to_lowercase());
            planned.insert(record.id.clone(), final_path);
        }
    }

    for table in &table_infos {
        if ctx.should_stop() {
            return Err(ImportError::Cancelled);
        }
        // No entry: no fields, or its records could not be read (reported).
        let Some(records) = records_by_table.get(&table.id).cloned() else {
            continue;
        };
        ctx.status(format!("Importing table {}", table.name));

        let table_folder = normalize_vault_path(&format!(
            "{output_root}/{}",
            crate::util::sanitize_file_name(&table.name, output_root)
        ))?;
        base.ensure_folder(vault, &table_folder)?;

        // Chosen before any record is written, because every record links to
        // this path and the view's filter selects on that link.
        let base_file_name = format!(
            "{}.base",
            crate::util::sanitize_file_name(&table.name, &table_folder)
        );
        let mut base_path = normalize_vault_path(&format!("{table_folder}/{base_file_name}"))?;
        if run.table_formulas && base.duplicates() == DuplicateHandling::CreateCopy {
            base_path = base.unique_path(vault, &table_folder, &base_file_name);
            base.claim(&base_path);
        }

        // The primary field names the record.
        let primary_field_name = table
            .fields
            .iter()
            .find(|f| f.id == table.primary_field_id)
            .map(|f| f.name.clone())
            .unwrap_or_else(|| table.primary_field_name().unwrap_or_default().to_string());

        // Formulas that convert become `.base` columns; their static
        // values stay out of the notes.
        let formulas = if run.table_formulas {
            table_formulas::compute_table_formulas(table_formulas::TableFormulaOptions {
                fields: &table.fields,
                primary_field_id: &table.primary_field_id,
                property_name_by_id: &property_name_by_id,
                not_in_notes: &not_in_notes,
            })
        } else {
            BTreeMap::new()
        };
        let formula_field_names = table_formulas::formula_field_names(&formulas);

        // `Update` must not replace what an earlier import wrote with the
        // gaps of this one: a link to an unread table would turn into
        // "Unknown record", a failed view would drop out of the note.
        let update = base.duplicates() == DuplicateHandling::Update;
        let broken_links: Vec<&str> = table
            .fields
            .iter()
            .filter(|field| {
                let linked = field.option_str("linkedTableId");
                linked.is_some_and(|id| unread.contains(id))
            })
            .map(|field| field.name.as_str())
            .collect();
        let mut views_complete = true;

        // Optional view membership: a probe per view (id-only query).
        let view_names: Vec<(String, HashSet<String>)> = if run.views && !records.is_empty() {
            let mut out = Vec::new();
            for view in &table.views {
                if ctx.should_stop() {
                    return Err(ImportError::Cancelled);
                }
                let ids = client.select_records(
                    ctx,
                    base_id,
                    &table.id,
                    &RecordsQuery {
                        view: Some(view.id.clone()),
                        fields: vec![],
                        max_records: None,
                    },
                );
                let ids = match ids {
                    Ok(ids) => ids,
                    Err(error) if error.is_cancelled() => return Err(error),
                    Err(error) => {
                        let name = format!("View: {} / {}", table.name, view.name);
                        ctx.report_failed_err(name, error);
                        views_complete = false;
                        continue;
                    }
                };
                let ids: HashSet<String> = ids
                    .iter()
                    .filter_map(|r| str_field(r, "id").into())
                    .filter(|id| !id.is_empty())
                    .collect();
                out.push((view.name.clone(), ids));
            }
            out
        } else {
            Vec::new()
        };

        let (property_names, property_values) =
            record_note::default_property_config(table.fields.iter().cloned(), &reserved);
        let front_matter_fields = record_note::front_matter_fields_for_table(
            &table.fields,
            &primary_field_name,
            &property_names,
            &property_values,
            if run.views { VIEW_PROPERTY } else { "" },
        );

        let record_ids: BTreeSet<&String> = records.iter().map(|r| &r.id).collect();

        ctx.report_progress(0, records.len() as u64);
        let mut failed = 0usize;
        for (index, record) in records.iter().enumerate() {
            if ctx.should_stop() {
                return Err(ImportError::Cancelled);
            }
            if record_note::is_empty_record(record) {
                ctx.report_skipped("Untitled Record", Some("Empty record".to_string()));
                ctx.report_progress(index as u64 + 1, records.len() as u64);
                continue;
            }
            let Some(target_path) = planned.get(&record.id).cloned() else {
                continue;
            };
            let incomplete =
                !views_complete || broken_links.iter().any(|f| record.fields.contains_key(*f));
            if update && incomplete && earlier.contains(&record.id) {
                ctx.report_skipped(
                    crate::vault::base_name(&target_path),
                    Some("not updated: some of its data could not be read".to_string()),
                );
                ctx.report_progress(index as u64 + 1, records.len() as u64);
                continue;
            }
            let result = import_record(
                run,
                client,
                ctx,
                vault,
                base,
                table,
                &primary_field_name,
                &table_folder,
                &base_path,
                &target_path,
                &front_matter_fields,
                &formula_field_names,
                &view_names,
                &record_ids,
                &planned,
                earlier.contains(&record.id),
                record,
            );
            if let Err(error) = result {
                if error.is_cancelled() {
                    return Err(error);
                }
                failed += 1;
                ctx.report_failed_err(format!("{} / {}", table.name, record.id), error);
            }
            ctx.report_progress(index as u64 + 1, records.len() as u64);
        }
        if failed > 0 {
            ctx.report_message(format!(
                "{failed} record(s) of {} failed to import",
                table.name
            ));
        }

        // Every table gets a `.base` file (filter + columns); convertible
        // formulas become `.base` formula columns.
        if !run.table_formulas {
            continue;
        }
        // Skip mode leaves an earlier import's view alone: the user may have
        // edited it.
        if base.duplicates() == DuplicateHandling::Skip && vault.exists(&base_path) {
            ctx.report_skipped(&base_path, Some("already exists".to_string()));
        } else if update && !broken_links.is_empty() && vault.exists(&base_path) {
            // Its lookups go with the notes that were left as they are.
            ctx.report_skipped(
                &base_path,
                Some("not updated: a linked table could not be read".to_string()),
            );
        } else {
            write_base_file(
                vault,
                &base_path,
                &table.name,
                &table.fields,
                &primary_field_name,
                &formulas,
                &property_names,
            )?;
        }
    }
    Ok(())
}

/// Import one record's note at its planned path.
#[allow(clippy::too_many_arguments)]
fn import_record(
    run: &Run,
    client: &AirtableClient,
    ctx: &ImportContext,
    vault: &dyn VaultWriter,
    base: &crate::formats::base::ImporterBase,
    table: &TableInfo,
    primary_field_name: &str,
    table_folder: &str,
    base_path: &str,
    target_path: &str,
    front_matter_fields: &[record_note::FrontMatterField],
    formula_field_names: &BTreeSet<String>,
    view_names: &[(String, HashSet<String>)],
    _record_ids: &BTreeSet<&String>,
    planned: &HashMap<String, String>,
    earlier: bool,
    record: &Record,
) -> Result<()> {
    let attachment_folder = table_folder.to_string();
    let mut download_ctx = DownloadContext {
        ctx,
        base,
        vault,
        client,
        download_attachments: run.download_attachments,
        folder: &attachment_folder,
    };

    // View references for this record, sanitized for frontmatter.
    let view_references: Vec<String> = view_names
        .iter()
        .filter(|(_, ids)| ids.contains(&record.id))
        .map(|(name, _)| record_note::sanitize_property_name(name))
        .collect();

    // Linked-record resolution over this run's plan.
    let planned_ref: &HashMap<String, String> = planned;
    let resolve_record_link = |id: &str| -> Option<String> {
        planned_ref
            .get(id)
            .map(|path| path.strip_suffix(".md").unwrap_or(path).to_string())
    };
    let external_record_title = |_id: &str| -> Option<String> { None };

    let mut resolve_attachments = |attachments: &[model::Attachment]| {
        attachments::download_attachment_list(attachments, &mut download_ctx)
    };

    let built = build_record_note(
        record,
        RecordNoteContext {
            fields: &table.fields,
            primary_field_name,
            view_references,
            view_property_name: VIEW_PROPERTY,
            formula_field_names,
            front_matter_fields,
            record_id: run.record_id,
            resolve_record_link: &resolve_record_link,
            external_record_title: &external_record_title,
            resolve_attachments: &mut resolve_attachments,
        },
        None,
    );

    // Link the record to its table's `.base` file (the file's filter
    // selects records by this property).
    let base_link = format!("[[{base_path}]]");
    let content = crate::markdown_output::merge_note_frontmatter(
        &built.content,
        [(LINK_PROPERTY.to_string(), Json::from(base_link))]
            .into_iter()
            .collect(),
    );

    let times = record_note::record_timestamps(record);
    let title = crate::vault::base_name(target_path);
    let outcome = base.write_planned_note(
        ctx,
        vault,
        title,
        target_path,
        earlier,
        &content,
        crate::formats::base::NoteWrite {
            times,
            template_variables: None,
            source_id: Some(record.id.clone()),
        },
    )?;
    if outcome.written() {
        ctx.report_note_success(title);
    }
    Ok(())
}

/// Write the table's `.base` file: filter, columns, formulas.
fn write_base_file(
    vault: &dyn VaultWriter,
    path: &str,
    table_name: &str,
    fields: &[FieldSchema],
    primary_field_name: &str,
    formulas: &BTreeMap<String, String>,
    property_names: &BTreeMap<String, String>,
) -> Result<()> {
    let mut config = serde_json::Map::new();
    let mut filters = serde_json::Map::new();
    // Name the file by its full vault path, the same target each record's
    // `base` property links to. A bare `Tasks.base` resolves by basename,
    // so two bases each holding a `Tasks` table could not be told apart,
    // and the raw (unsanitized) table name missed the file entirely.
    let target = path.replace('\\', "\\\\").replace('"', "\\\"");
    filters.insert(
        "and".into(),
        Json::Array(vec![Json::from(format!(
            "note[\"{LINK_PROPERTY}\"] == link(\"{target}\")"
        ))]),
    );
    config.insert("filters".into(), Json::Object(filters));

    let mut order_columns = vec![Json::from("file.name")];
    for field in fields {
        // `file.name` shows the primary field, a `formula.` column (below)
        // the converted ones.
        if field.name == primary_field_name || formulas.contains_key(&field.name) {
            continue;
        }
        if let Some(name) = property_names.get(&field.name) {
            order_columns.push(Json::from(name.clone()));
        }
    }
    if !formulas.is_empty() {
        let mut mapped = serde_json::Map::new();
        for (name, expression) in formulas {
            mapped.insert(name.clone(), Json::from(expression.as_str()));
        }
        config.insert("formulas".into(), Json::Object(mapped));
        for name in formulas.keys() {
            order_columns.push(Json::from(format!("formula.{name}")));
        }
    }
    config.insert(
        "views".into(),
        Json::Array(vec![Json::Object({
            let mut view = serde_json::Map::new();
            view.insert("type".into(), Json::from("table"));
            view.insert("name".into(), Json::from("Table"));
            view.insert("order".into(), Json::Array(order_columns));
            view
        })]),
    );

    let document = crate::yaml::Yaml::from_json(Json::Object(config));
    let safe_comment: String = table_name
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    vault.write_file(
        path,
        format!(
            "# {safe_comment}\n\n{}",
            crate::yaml::emit_document(&document)
        )
        .as_bytes(),
        crate::time::FileTimes::default(),
    )?;
    Ok(())
}

/// The frontmatter property each record carries linking it to its table's
/// `.base` file.
const LINK_PROPERTY: &str = "base";

/// The frontmatter property listing the views a record is in (`views`).
const VIEW_PROPERTY: &str = "Views";
