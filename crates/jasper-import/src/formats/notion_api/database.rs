//! Database (data source) import: query rows, write the `.base` view
//! file, and prepare relation placeholder rewriting (ports of the
//! reference `database-helpers.ts` and `views.ts`).
//!
//! Linked databases — views of another database — are detected and
//! skipped, because importing one would write the same rows a second time
//! under the view.

use serde_json::{Map, Value, Value as Json};
use std::collections::HashMap;

use crate::context::ImportContext;
use crate::error::{ImportError, Result};
use crate::formats::base::ImporterBase;
use crate::options::DuplicateHandling;
use crate::time::FileTimes;
use crate::util;
use crate::vault::{normalize_vault_path, VaultWriter};
use crate::yaml::{self, Yaml};

use super::client::NotionClient;
use super::formula;
use super::model;
use super::Run;

/// Comment left where a linked database view stood.
pub const LINKED_DATABASE_COMMENT: &str =
    "<!-- Linked database (not supported by the Notion API) -->";

/// The failure a linked database surfaces as.
pub(crate) fn linked_database_error() -> ImportError {
    ImportError::Other("linked database (not supported by the Notion API)".to_string())
}

/// Whether an import failure was the linked-database skip.
pub fn is_linked_database_error(error: &ImportError) -> bool {
    error.to_string().contains("linked database")
}

/// What an import needs to remember about a processed database.
#[derive(Debug, Clone)]
#[allow(dead_code)] // title/folder kept for repeat-import identity
pub(crate) struct DatabaseInfo {
    pub title: String,
    pub folder_path: String,
    pub base_file_path: String,
    pub data_source_id: String,
}

/// Result of importing one database.
#[allow(dead_code)] // full result shape kept for future callers
pub(crate) struct DatabaseImportResult {
    pub sanitized_title: String,
    pub base_file_path: String,
    pub pages: Vec<Json>,
    pub data_source_id: String,
    pub properties: Json,
}

/// The data source behind a database id, or `None` for a linked view.
/// Notion answers a linked view with no data sources; one that named
/// another database's source would copy that database's rows, so
/// ownership is checked too.
pub(crate) fn retrieve_owned_data_source(
    run: &Run,
    client: &NotionClient,
    ctx: &ImportContext,
    database_id: &str,
) -> Result<Option<(Json, Json)>> {
    let database = run.remember_database(database_id, || {
        if !super::is_safe_notion_id(database_id) {
            return Err(ImportError::invalid_data("invalid Notion database id"));
        }
        client.get(ctx, &format!("/databases/{database_id}"))
    })?;
    let sources = model::array_of(&database, "data_sources");
    if sources.is_empty() {
        return Ok(None);
    }
    let source_id = model::string_of(&sources[0], "id");
    let data_source = run.remember_data_source(&source_id, || {
        if !super::is_safe_notion_id(&source_id) {
            return Err(ImportError::invalid_data("invalid Notion data source id"));
        }
        client.get(ctx, &format!("/data_sources/{source_id}"))
    })?;
    let owner = model::object_of(&data_source, "parent")
        .get("database_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    if let Some(owner) = owner {
        if model::bare_id(&owner) != model::bare_id(database_id) {
            return Ok(None);
        }
    }
    Ok(Some((database, data_source)))
}

/// Import one database (or data source) and all of its rows.
#[allow(clippy::too_many_arguments)] // mirrors the reference's parameter list
pub(crate) fn import_database_core(
    run: &Run,
    client: &NotionClient,
    ctx: &ImportContext,
    vault: &dyn VaultWriter,
    base: &ImporterBase,
    database_id: &str,
    parent_folder: &str,
    is_data_source_id: bool,
) -> Result<DatabaseImportResult> {
    if let Some(known) = run.database_info(database_id) {
        return Ok(known_result(&known));
    }

    let data_source;
    let mut sanitized_title;
    let data_source_id;

    if is_data_source_id {
        data_source_id = database_id.to_string();
        ctx.status(format!("Processing data source {data_source_id}"));
        data_source = run.remember_data_source(database_id, || {
            if !super::is_safe_notion_id(database_id) {
                return Err(ImportError::invalid_data("invalid Notion database id"));
            }
            client.get(ctx, &format!("/data_sources/{database_id}"))
        })?;
        sanitized_title =
            util::sanitize_file_name(&model::data_source_title(&data_source), parent_folder);
    } else {
        let Some((database, source)) = retrieve_owned_data_source(run, client, ctx, database_id)?
        else {
            return Err(linked_database_error());
        };
        sanitized_title =
            util::sanitize_file_name(&model::database_title(&database), parent_folder);
        ctx.status(format!("Processing database {sanitized_title}"));
        data_source = source;
        data_source_id = model::string_of(
            model::array_of(&database, "data_sources")
                .first()
                .unwrap_or(&Json::Null),
            "id",
        );
    }
    if sanitized_title.is_empty() {
        sanitized_title = "Untitled Database".to_string();
    }

    // The same rows can be asked for by database id and by data-source id.
    if let Some(known) = run.database_info(&data_source_id) {
        run.remember_database_info(database_id, known.clone());
        return Ok(known_result(&known));
    }

    let properties = data_source
        .get("properties")
        .cloned()
        .unwrap_or(Json::Object(Map::new()));

    // Query the rows before any folder is created, so a failed query
    // cannot leave an empty database folder behind.
    let mut pages: Vec<Json> = Vec::new();
    client.query_data_source_all(ctx, &data_source_id, &mut pages)?;
    ctx.status(format!(
        "Found {} in {sanitized_title}",
        util::plural(pages.len(), "page")
    ));

    // The database folder holds the `.base` file and the row notes.
    let base_folder = normalize_vault_path(&if parent_folder.is_empty() {
        sanitized_title.clone()
    } else {
        format!("{parent_folder}/{sanitized_title}")
    })?;
    let database_folder = if vault.exists(&base_folder) {
        base_folder
    } else {
        let unique = base.unique_path(vault, parent_folder, &sanitized_title);
        base.ensure_folder(vault, &unique)?;
        unique
    };

    // The `.base` file lands first so row notes can link to it.
    let views = if run.options.kanban {
        let owner_id = if is_data_source_id {
            model::object_of(&data_source, "parent")
                .get("database_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        } else {
            Some(database_id.to_string())
        };
        match owner_id {
            Some(owner) => retrieve_database_views(client, ctx, &owner, &data_source_id),
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };

    // Settled before the rows, which link to the view by name. A copy goes
    // beside the earlier import's view, because the user may have edited it;
    // the other modes only step past another database of this run.
    let mut view_name = sanitized_title.clone();
    let mut copies = 0u32;
    let base_file_path = loop {
        let path = normalize_vault_path(&format!("{database_folder}/{view_name}.base"))?;
        let taken = match base.duplicates() {
            DuplicateHandling::CreateCopy => base.is_taken(vault, &path),
            DuplicateHandling::Skip | DuplicateHandling::Update => base.has_claimed(&path),
        };
        if !taken {
            break path;
        }
        copies += 1;
        view_name = format!("{sanitized_title} {copies}");
    };
    base.claim(&base_file_path);
    let base_content = generate_base_file_content(
        &view_name,
        &properties,
        run.options.formula_strategy,
        &run.options.database_property,
        &views,
        &run.options.cover_property,
    );
    if base.duplicates() == DuplicateHandling::Skip && vault.exists(&base_file_path) {
        ctx.report_skipped(&base_file_path, Some("already exists".to_string()));
    } else {
        vault.write_file(
            &base_file_path,
            base_content.as_bytes(),
            FileTimes::default(),
        )?;
    }

    // Register before walking rows: a row can hold this database again.
    let info = DatabaseInfo {
        title: sanitized_title.clone(),
        folder_path: database_folder.clone(),
        base_file_path: base_file_path.clone(),
        data_source_id: data_source_id.clone(),
    };
    for id in [
        Some(database_id.to_string()),
        Some(data_source_id.clone()),
        owner_of(&data_source),
    ]
    .into_iter()
    .flatten()
    {
        run.remember_database_info(&id, info.clone());
    }

    let base_file_tag = format!("{view_name}.base");
    for page in &mut pages {
        if ctx.should_stop() {
            return Err(ImportError::Cancelled);
        }
        complete_relations(client, ctx, page);
        let page_id = model::string_of(page, "id");
        let params = super::FetchParams {
            page_id: &page_id,
            parent_path: &database_folder,
            database_tag: Some(&base_file_tag),
            custom_file_name: None,
            page: Some(&*page),
            blocks: None,
        };
        if let Err(error) = super::fetch_and_import_page(run, client, ctx, vault, base, &params) {
            if error.is_cancelled() {
                return Err(error);
            }
            // One unreadable row must not cost the rows after it.
            ctx.report_failed(model::page_title(page), Some(error.to_string()));
            run.page_finished(ctx);
        }
    }

    // Relations collected after the rows, so link targets that landed in
    // this batch are already known.
    let mut placeholders = run.relation_placeholders.borrow_mut();
    process_relation_properties(&pages, &properties, &mut placeholders);
    drop(placeholders);

    Ok(DatabaseImportResult {
        sanitized_title,
        base_file_path,
        pages,
        data_source_id,
        properties,
    })
}

/// Fill in the relations of a page that Notion cut short. What came with
/// the page stays when the rest cannot be read.
pub(crate) fn complete_relations(client: &NotionClient, ctx: &ImportContext, page: &mut Json) {
    let page_id = model::string_of(page, "id");
    if !super::is_safe_notion_id(&page_id) {
        return;
    }
    let title = model::page_title(page);
    let Some(props) = page.get_mut("properties").and_then(Value::as_object_mut) else {
        return;
    };
    for (key, prop) in props {
        let cut_short = model::string_of(prop, "type") == "relation"
            && prop.get("has_more").and_then(Value::as_bool) == Some(true);
        if !cut_short {
            continue;
        }
        match client.relation_ids(ctx, &page_id, &model::string_of(prop, "id")) {
            Ok(ids) => {
                prop["relation"] = ids
                    .iter()
                    .map(|id| serde_json::json!({ "id": id }))
                    .collect();
            }
            Err(error) if error.is_cancelled() => return,
            Err(error) => ctx.report_failed(
                format!("Relation {key} of {title}"),
                Some(format!("only its first entries were imported: {error}")),
            ),
        }
    }
}

fn known_result(info: &DatabaseInfo) -> DatabaseImportResult {
    DatabaseImportResult {
        sanitized_title: info.title.clone(),
        base_file_path: info.base_file_path.clone(),
        pages: Vec::new(),
        data_source_id: info.data_source_id.clone(),
        properties: Json::Object(Map::new()),
    }
}

fn owner_of(data_source: &Json) -> Option<String> {
    model::object_of(data_source, "parent")
        .get("database_id")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The database's own views of one of its data sources, or none if Notion
/// won't list them. Listing by data source instead would also return
/// linked views of it on other pages.
pub(crate) fn retrieve_database_views(
    client: &NotionClient,
    ctx: &ImportContext,
    database_id: &str,
    data_source_id: &str,
) -> Vec<Json> {
    const MAX_VIEW_PAGES: usize = 100;
    let fetch = || -> Result<Vec<Json>> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..MAX_VIEW_PAGES {
            if ctx.should_stop() {
                return Ok(out);
            }
            let mut path = format!("/views?database_id={database_id}&page_size=100");
            if let Some(c) = cursor.as_deref() {
                path.push_str(&format!("&start_cursor={c}"));
            }
            let response = client.get(ctx, &path)?;
            let page = super::client::ListPage::from_response(&response)?;
            for item in &page.results {
                let view_id = model::string_of(item, "id");
                if !super::is_safe_notion_id(&view_id) {
                    continue;
                }
                let view = client.get(ctx, &format!("/views/{view_id}"))?;
                let view_source = model::string_of(&view, "data_source_id");
                let named = view.get("name").and_then(Value::as_str).is_some();
                if named
                    && (view_source.is_empty()
                        || model::bare_id(&view_source) == model::bare_id(data_source_id))
                {
                    out.push(view);
                }
            }
            if !page.has_more {
                return Ok(out);
            }
            match page.next_cursor {
                Some(next) if !next.is_empty() && seen.insert(next.clone()) => {
                    cursor = Some(next);
                }
                _ => return Ok(out),
            }
        }
        Ok(out)
    };
    fetch().unwrap_or_default()
}

/// Serialize the `.base` view file: a filter that selects the rows by
/// their backlink property, converted formulas, display names, and the
/// default table view (plus kanban views when enabled).
pub(crate) fn generate_base_file_content(
    database_name: &str,
    properties: &Json,
    formula_strategy: FormulaStrategy,
    database_property: &str,
    views: &[Json],
    cover_property: &str,
) -> String {
    let mapping = map_database_properties(properties, formula_strategy);

    let mut order_columns = vec![Json::from("file.name")];
    for (key, _) in &mapping.regular {
        order_columns.push(Json::from(key.as_str()));
    }
    for (key, _, _) in &mapping.formulas {
        order_columns.push(Json::from(key.as_str()));
    }

    let mut config = Map::new();

    // Only pages whose frontmatter links this `.base` file belong in it.
    let filter = Json::from(format!(
        "note[\"{database_property}\"] == link(\"{database_name}.base\")"
    ));
    let mut filters = Map::new();
    filters.insert("and".into(), Json::Array(vec![filter]));
    config.insert("filters".into(), Json::Object(filters));

    if !mapping.formulas.is_empty() {
        let mut formulas = Map::new();
        for (key, _, expression) in &mapping.formulas {
            let name = key.strip_prefix("formula.").unwrap_or(key);
            formulas.insert(name.to_string(), Json::from(expression.as_str()));
        }
        config.insert("formulas".into(), Json::Object(formulas));
    }

    if !mapping.regular.is_empty() || mapping.title_property.is_some() {
        let mut props = Map::new();
        if let Some(title_name) = &mapping.title_property {
            let mut display = Map::new();
            display.insert("displayName".into(), Json::from(title_name.as_str()));
            props.insert("file.name".into(), Json::Object(display));
        }
        for (key, display_name) in &mapping.regular {
            let mut display = Map::new();
            display.insert("displayName".into(), Json::from(display_name.as_str()));
            props.insert(key.clone(), Json::Object(display));
        }
        config.insert("properties".into(), Json::Object(props));
    }

    let mut view_list = vec![Json::Object({
        let mut view = Map::new();
        view.insert("type".into(), Json::from("table"));
        view.insert("name".into(), Json::from("Table View"));
        view.insert("order".into(), Json::Array(order_columns));
        view
    })];
    view_list.extend(kanban_views(
        views,
        properties,
        &mapping.key_by_id,
        cover_property,
    ));
    config.insert("views".into(), Json::Array(view_list));

    let document = Yaml::from_json(Json::Object(config));
    format!("# {database_name}\n\n{}", yaml::emit_document(&document))
}

/// How formula properties land in the imported database view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormulaStrategy {
    /// Always store the computed value per note.
    Static,
    /// Convert what converts; keep the rest as plain properties.
    Hybrid,
}

impl FormulaStrategy {
    pub fn parse(value: &str) -> FormulaStrategy {
        match value {
            "static" => FormulaStrategy::Static,
            _ => FormulaStrategy::Hybrid,
        }
    }
}

/// The mapped columns of a database: plain properties and formulas.
pub(crate) struct BaseMapping {
    /// `(key, display name, converted expression)`.
    pub formulas: Vec<(String, String, String)>,
    /// `(key, display name)`.
    pub regular: Vec<(String, String)>,
    pub title_property: Option<String>,
    /// Each property's column in the base, by Notion property id.
    pub key_by_id: HashMap<String, String>,
}

/// Map the data source schema to base columns.
pub(crate) fn map_database_properties(properties: &Json, strategy: FormulaStrategy) -> BaseMapping {
    let mut mapping = BaseMapping {
        formulas: Vec::new(),
        regular: Vec::new(),
        title_property: None,
        key_by_id: HashMap::new(),
    };
    let Some(props) = properties.as_object() else {
        return mapping;
    };
    for (key, prop) in props {
        let prop_type = model::string_of(prop, "type");
        let name = {
            let n = model::string_of(prop, "name");
            if n.is_empty() {
                key.clone()
            } else {
                n
            }
        };
        match prop_type.as_str() {
            "title" => {
                mapping.title_property = Some(name.clone());
                mapping
                    .key_by_id
                    .insert(model::string_of(prop, "id"), "file.name".into());
            }
            "formula" => {
                let expression = model::object_of(prop, "formula")
                    .get("expression")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let convertible = match strategy {
                    FormulaStrategy::Static => false,
                    FormulaStrategy::Hybrid => {
                        let resolved =
                            formula::resolve_property_placeholders(expression, properties);
                        formula::can_convert(&resolved)
                    }
                };
                if convertible {
                    if let Some(converted) = formula::convert(expression, Some(properties)) {
                        let key = format!("formula.{key}");
                        mapping
                            .key_by_id
                            .insert(model::string_of(prop, "id"), key.clone());
                        mapping.formulas.push((key, name, converted));
                        continue;
                    }
                }
                mapping
                    .key_by_id
                    .insert(model::string_of(prop, "id"), key.clone());
                mapping.regular.push((key.clone(), name));
            }
            "rollup" => {
                let rollup = model::object_of(prop, "rollup");
                if let Some(expression) = formula::rollup_to_formula(rollup) {
                    let key = format!("formula.{key}");
                    mapping
                        .key_by_id
                        .insert(model::string_of(prop, "id"), key.clone());
                    mapping.formulas.push((key, name, expression));
                }
                // A rollup that cannot convert is skipped: it was never a
                // stored value to fall back to.
            }
            "button" => {}
            _ => {
                mapping
                    .key_by_id
                    .insert(model::string_of(prop, "id"), key.clone());
                mapping.regular.push((key.clone(), name));
            }
        }
    }
    mapping
}

/// `note.X` / `formula.X` / `file.X` column references for kanban config.
fn property_reference(key: &str) -> String {
    if key.starts_with("formula.") || key.starts_with("file.") {
        key.to_string()
    } else {
        format!("note.{key}")
    }
}

/// A kanban view for each Notion board whose grouping has a column.
/// Board filters, sorts, and sub-groups are not carried over.
pub(crate) fn kanban_views(
    views: &[Json],
    properties: &Json,
    key_by_id: &HashMap<String, String>,
    cover_property: &str,
) -> Vec<Json> {
    let mut out = Vec::new();
    for view in views {
        if model::string_of(view, "type") != "board" {
            continue;
        }
        let config = model::object_of(view, "configuration");
        if model::string_of(config, "type") != "board" {
            continue;
        }
        let group_by = model::object_of(config, "group_by");
        let group_key = match key_by_id.get(&model::string_of(group_by, "property_id")) {
            Some(key) => key.clone(),
            // A kanban without its group is a single pile.
            None => continue,
        };

        // A formula board keeps its sort with the formula's result type.
        let sort = if model::string_of(group_by, "type") == "formula" {
            model::object_of(group_by, "group_by")
                .get("sort")
                .cloned()
                .unwrap_or(Json::Null)
        } else {
            model::object_of(group_by, "sort").clone()
        };
        let direction = if model::string_of(&sort, "type") == "descending" {
            "DESC"
        } else {
            "ASC"
        };

        let mut kanban = Map::new();
        kanban.insert("type".into(), Json::from("kanban"));
        kanban.insert("name".into(), Json::from(model::string_of(view, "name")));
        kanban.insert(
            "groupBy".into(),
            Json::Object({
                let mut g = Map::new();
                g.insert(
                    "property".into(),
                    Json::from(property_reference(&group_key)),
                );
                g.insert("direction".into(), Json::from(direction));
                g
            }),
        );

        if model::string_of(&sort, "type") == "manual" {
            if let Some(order) = option_order(group_by, properties) {
                kanban.insert("groupOrder".into(), Json::Array(order));
            }
        }

        // Card properties, title first: the title names the card.
        let mut card_order = vec![Json::from("file.name")];
        for prop in model::array_of(config, "properties") {
            if !prop
                .get("visible")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
            let Some(key) = key_by_id.get(&model::string_of(prop, "property_id")) else {
                continue;
            };
            if key == "file.name" {
                continue;
            }
            card_order.push(Json::from(property_reference(key)));
        }
        kanban.insert("order".into(), Json::Array(card_order));

        // The card image: the page cover or a property column.
        let cover = model::object_of(config, "cover");
        let image = match model::string_of(cover, "type").as_str() {
            "page_cover" => Some(property_reference(cover_property)),
            "property" => {
                let property_id = model::string_of(cover, "property_id");
                key_by_id
                    .get(&property_id)
                    .map(|key| property_reference(key))
            }
            _ => None,
        };
        if let Some(image) = image {
            kanban.insert("image".into(), Json::from(image));
            if model::string_of(config, "cover_aspect") == "contain" {
                kanban.insert("imageFit".into(), Json::from("contain"));
            }
        }

        out.push(Json::Object(kanban));
    }
    out
}

/// The columns of a select/status board, in the property's option order,
/// with the empty group first. Every option is listed: a group order also
/// hides the cards of any group it omits.
fn option_order(group_by: &Json, properties: &Json) -> Option<Vec<Json>> {
    let group_type = model::string_of(group_by, "type");
    if group_type != "select" && group_type != "status" {
        return None;
    }
    let property_id = model::string_of(group_by, "property_id");
    let props = properties.as_object()?;
    let property = props
        .values()
        .find(|p| model::string_of(p, "id") == property_id)?;
    let options_key = if group_type == "select" {
        "select"
    } else {
        "status"
    };
    let options = model::array_of(model::object_of(property, options_key), "options");
    if options.is_empty() {
        return None;
    }
    let mut order = vec![Json::Null];
    order.extend(
        options
            .iter()
            .map(|o| Json::from(model::string_of(o, "name"))),
    );
    Some(order)
}

/// Queue relation rewrites for every row's relation property.
pub(crate) fn process_relation_properties(
    pages: &[Json],
    properties: &Json,
    out: &mut Vec<RelationPlaceholder>,
) {
    let Some(props) = properties.as_object() else {
        return;
    };
    let relation_props: Vec<(&String, &Json)> = props
        .iter()
        .filter(|(_, prop)| model::string_of(prop, "type") == "relation")
        .collect();
    if relation_props.is_empty() {
        return;
    }
    for page in pages {
        let page_props = model::object_of(page, "properties");
        for (prop_key, prop_config) in &relation_props {
            let page_prop = model::object_of(page_props, prop_key);
            if model::string_of(page_prop, "type") != "relation" {
                continue;
            }
            let related: Vec<String> = model::array_of(page_prop, "relation")
                .iter()
                .map(|r| model::string_of(r, "id"))
                .filter(|id| !id.is_empty())
                .collect();
            if related.is_empty() {
                continue;
            }
            let target = model::object_of(prop_config, "relation");
            let target_database_id = model::string_of(target, "database_id");
            out.push(RelationPlaceholder {
                page_id: model::string_of(page, "id"),
                property_key: (*prop_key).clone(),
                related_page_ids: related,
                target_database_id,
            });
        }
    }
}

/// A relation value waiting for its links.
#[derive(Debug, Clone)]
pub(crate) struct RelationPlaceholder {
    pub page_id: String,
    pub property_key: String,
    pub related_page_ids: Vec<String>,
    pub target_database_id: String,
}

/// Quote one replacement value for use on a frontmatter line.
pub(crate) fn yaml_scalar(value: &str) -> String {
    let written = yaml::emit_document(&Yaml::List(vec![Yaml::from_json(Json::from(value))]))
        .trim()
        .to_string();
    if written.contains('\n') {
        return serde_json::to_string(value).unwrap_or_else(|_| value.to_string());
    }
    written
        .strip_prefix("- ")
        .map(str::to_string)
        .unwrap_or(written)
}

/// Rewrite one frontmatter property's ids into their links, leaving the
/// rest of the note alone (the same UUID may appear elsewhere).
pub(crate) fn replace_relation_value(
    content: &str,
    property_key: &str,
    replacements: &HashMap<String, String>,
) -> String {
    let Some(rest) = content
        .strip_prefix("---\n")
        .or_else(|| content.strip_prefix("---\r\n"))
    else {
        return content.to_string();
    };
    let Some(end) = rest.find("\n---") else {
        return content.to_string();
    };
    let frontmatter = rest[..end].strip_suffix('\r').unwrap_or(&rest[..end]);

    // The key as the note spells it: quoted when YAML needs it to be.
    let key_start = format!("{}:", yaml::emit_key(property_key));
    let mut in_property = false;
    let mut changed = false;
    let rewritten: Vec<String> = frontmatter
        .split('\n')
        .map(|line| {
            if line.contains(':') && !line.starts_with(' ') && !line.starts_with('-') {
                in_property = line
                    .strip_prefix(&key_start)
                    .is_some_and(|rest| rest.trim_end().is_empty() || rest.starts_with(' '));
            }
            if !in_property || line.contains("[[") {
                return line.to_string();
            }
            let mut rewritten_line = line.to_string();
            for (id, text) in replacements {
                if !rewritten_line.contains(id.as_str()) {
                    continue;
                }
                rewritten_line = rewritten_line.replace(id.as_str(), &yaml_scalar(text));
                changed = true;
            }
            rewritten_line
        })
        .collect();

    if !changed {
        return content.to_string();
    }
    format!("---\n{}\n---{}", rewritten.join("\n"), &rest[end + 4..])
}
