//! The per-note conversion pipeline: every pass one page runs through,
//! in the reference's order, plus the cross-file alias index (port of
//! `pipeline.ts`).

use super::assets::{convert_asset_links, AssetRef};
use super::block_ids::{attach_block_ids, DefinedId};
use super::blocks::{
    convert_highlights, convert_media_embeds, convert_numbered_lists, convert_org_blocks,
    convert_simple_queries, fix_code_blocks_in_lists, fix_heading_child_lists,
    ConvertOrgBlocksOptions, ConvertSimpleQueriesOptions,
};
use super::journals::convert_journal_date_links;
use super::links::convert_alias_links;
use super::normalize::normalize_whitespace;
use super::properties::{
    convert_heading_property, extract_page_properties, remove_leftover_block_properties,
    ExtractOptions, PageProperties,
};
use super::tasks::convert_tasks;
use std::collections::{HashMap, HashSet};

/// The conversion options a graph import reads once.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LogseqOptions {
    pub use_daily_notes: bool,
    pub flatten_outlines: bool,
    pub queries: bool,
    pub flashcards: bool,
    pub time_tracking: bool,
}

impl Default for LogseqOptions {
    fn default() -> Self {
        Self {
            use_daily_notes: true,
            flatten_outlines: false,
            queries: true,
            flashcards: true,
            time_tracking: false,
        }
    }
}

/// Where an asset should land; `None` preserves the source link.
pub(crate) type AssetTargetFn<'a> = &'a dyn Fn(&AssetRef) -> Option<String>;

/// The conversion runtime a caller can hook (asset targets are resolved
/// across the whole import later).
pub(crate) struct ConversionRuntime<'a> {
    pub comma_separated_properties: &'a HashSet<String>,
    pub asset_target: Option<AssetTargetFn<'a>>,
}

/// What converting one page produced locally (everything that does not
/// need the whole graph's page index).
pub(crate) struct LocalResult {
    pub page: PageProperties,
    /// Cross-file references and tags are resolved later.
    pub body: String,
    pub ids: Vec<DefinedId>,
    pub assets: Vec<AssetRef>,
}

pub(crate) fn convert_local(
    content: &str,
    options: &LogseqOptions,
    runtime: &ConversionRuntime<'_>,
) -> LocalResult {
    // The parser assumes LF, and the note is rewritten anyway.
    let content = content.replace("\r\n", "\n");
    let drop_tags: HashSet<String> = if options.flashcards {
        HashSet::new()
    } else {
        ["card".to_string()].into_iter().collect()
    };
    let extracted = extract_page_properties(
        &content,
        ExtractOptions {
            drop_tags: &drop_tags,
            comma_separated_properties: runtime.comma_separated_properties,
        },
    );

    let mut body = extracted.body.clone();
    body = convert_heading_property(&body);
    body = convert_tasks(&body, options.time_tracking);
    body = convert_numbered_lists(&body);
    body = convert_org_blocks(
        &body,
        &ConvertOrgBlocksOptions {
            drop_queries: !options.queries,
        },
    );
    body = convert_simple_queries(
        &body,
        &ConvertSimpleQueriesOptions {
            drop: !options.queries,
        },
    );
    body = convert_highlights(&body);
    body = convert_media_embeds(&body);
    body = fix_heading_child_lists(&body);
    body = fix_code_blocks_in_lists(&body);

    let asset_result = convert_asset_links(&body, runtime.asset_target);
    body = asset_result.content;

    body = convert_alias_links(&body);
    // Tag conversion needs the complete page index.
    body = convert_journal_date_links(&body);

    let (body, ids) = attach_block_ids(&body);

    let body = remove_leftover_block_properties(&body);
    let body = normalize_whitespace(&body);

    LocalResult {
        page: extracted,
        body,
        ids,
        assets: asset_result.assets,
    }
}

/// Index the alias keys a page's raw properties name (`indexPageAliases`).
pub(crate) fn index_page_aliases(
    raw: &[(String, String)],
    canonical: &str,
    alias_map: &mut HashMap<String, String>,
    ambiguous: &mut HashSet<String>,
    known_pages: &HashSet<String>,
) {
    let mut alias_values: Vec<&str> = Vec::new();
    for key in ["alias", "aliases", "title"] {
        if let Some((_, value)) = raw.iter().find(|(k, _)| k == key) {
            alias_values.push(value);
        }
    }
    for value in alias_values {
        for item in super::properties::split_list(value) {
            let name = strip_double_brackets(item.trim());
            if name.is_empty() {
                continue;
            }
            let key = name.to_lowercase();
            // A real page owns its name.
            if known_pages.contains(&key) {
                continue;
            }
            match alias_map.get(&key) {
                Some(existing) if existing != canonical => {
                    ambiguous.insert(key);
                }
                _ => {
                    alias_map.insert(key, canonical.to_string());
                }
            }
        }
    }
}

fn strip_double_brackets(value: &str) -> String {
    if let Some(inner) = value.strip_prefix("[[") {
        if let Some(inner) = inner.strip_suffix("]]") {
            return inner.to_string();
        }
    }
    value.to_string()
}

pub(crate) fn is_body_empty(yaml: &str, body: &str) -> bool {
    yaml.is_empty() && body.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> ConversionRuntime<'static> {
        static EMPTY: std::sync::LazyLock<HashSet<String>> = std::sync::LazyLock::new(HashSet::new);
        ConversionRuntime {
            comma_separated_properties: &EMPTY,
            asset_target: None,
        }
    }

    #[test]
    fn converts_a_small_page() {
        let options = LogseqOptions::default();
        let result = convert_local(
            "title:: P\n\n- TODO Do it\n  id:: 11111111-0000-4000-8000-000000000000\n- see [[P]]",
            &options,
            &runtime(),
        );
        assert!(result.page.yaml.contains("aliases:"));
        assert!(result.body.contains("- [ ] Do it ^111111"));
        assert_eq!(result.ids.len(), 1);
    }

    #[test]
    fn indexes_aliases_from_raw_properties() {
        let raw = vec![
            ("alias".to_string(), "[[MP]], other-name".to_string()),
            ("title".to_string(), "The Page".to_string()),
        ];
        let mut alias_map = HashMap::new();
        let mut ambiguous = HashSet::new();
        let known: HashSet<String> = ["the page".to_string()].into_iter().collect();
        index_page_aliases(
            &raw,
            "Imported/Page",
            &mut alias_map,
            &mut ambiguous,
            &known,
        );
        assert_eq!(
            alias_map.get("mp").map(String::as_str),
            Some("Imported/Page")
        );
        assert_eq!(
            alias_map.get("other-name").map(String::as_str),
            Some("Imported/Page")
        );
        // A known page name is never aliased.
        assert!(!alias_map.contains_key("the page"));
    }

    #[test]
    fn ambiguous_aliases_drop() {
        let raw = vec![("alias".to_string(), "Shared".to_string())];
        let mut alias_map = HashMap::new();
        let mut ambiguous = HashSet::new();
        let known = HashSet::new();
        alias_map.insert("shared".to_string(), "First".to_string());
        index_page_aliases(&raw, "Second", &mut alias_map, &mut ambiguous, &known);
        assert!(ambiguous.contains("shared"));
    }

    #[test]
    fn body_empty_only_when_both_parts_are() {
        assert!(is_body_empty("", "  \n"));
        assert!(!is_body_empty("---\na: 1\n---", ""));
    }
}
