//! The Roam page converter (port of `roam/convert.ts`): one page's JSON
//! becomes frontmatter plus markdown.
//!
//! The pipeline per page: its top-level attribute rows (`key:: value`)
//! lift into frontmatter properties (unless the import keeps attributes in
//! the outline, or the attribute is itself referenced and must stay to
//! carry an anchor); every block string scrubs Roam markup into markdown
//! (checkboxes, emphasis, embeds, block references, queries, wikilinks,
//! daily-note names, media components); and the rendered tree is written
//! either as an outline or flattened into prose.

use super::codescope::{code_segments, outside_markdown_code, with_fences_on_their_own_lines};
use super::dates::{convert_date_string, sanitize_file_name_keep_path};
use super::json::{block_children, block_heading, block_string, block_uid, page_children};
use super::outline::{as_outline, de_outline, OutlineNode};
use super::queries::convert_roam_queries_beside;
use super::refs::{
    convert_emphasis, is_media_file_url, looks_like_block_id, remove_roam_specific_markup,
    remove_style_references, replace_tweets, replace_youtube_players, scan_aliased_refs,
    scan_aliased_wikilinks, scan_bare_tags, scan_block_refs, scan_embed_of_uid,
    scan_embed_of_wikilink, scan_media_components, scan_wikilinks, strip_component_brackets,
};
use crate::yaml::Yaml;

/// The reason recorded for a page that produced no usable name.
pub(crate) const EMPTY_TITLE_REASON: &str = "The page has no title";

/// Knobs one Roam import runs with. Defaults mirror the reference
/// importer's shipped settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoamOptions {
    /// The daily-note format page titles like `February 15th, 2024`
    /// convert to (the reference reads the daily-notes plugin's format,
    /// defaulting to `YYYY-MM-DD`).
    pub dnp_format: String,
    /// Flatten outlines into prose instead of keeping the bullet tree.
    pub de_outline: bool,
    /// Show referenced blocks in place, as embeds.
    pub embed_block_references: bool,
    /// Remove references to blocks the graph does not hold.
    pub drop_unresolved_references: bool,
    /// Leave `key:: value` rows in the outline instead of lifting them
    /// into properties.
    pub keep_attributes_in_outline: bool,
    /// Take Roam queries out instead of converting them.
    pub drop_queries: bool,
    /// Read a bare `#tag` as the page reference Roam means.
    pub tags_as_links: bool,
}

impl RoamOptions {
    /// The shipped defaults (`roamDefaults`).
    pub fn defaults() -> Self {
        Self {
            dnp_format: "YYYY-MM-DD".to_string(),
            de_outline: true,
            embed_block_references: true,
            drop_unresolved_references: false,
            keep_attributes_in_outline: false,
            drop_queries: false,
            tags_as_links: false,
        }
    }
}

fn is_safe_http_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

fn escape_html_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// The components a Roam player stands in for, resolved to an element
/// pointing at the URL (`mediaComponentRe` handling).
fn media_element(name: &str, url: &str) -> String {
    if !is_safe_http_url(url) {
        return escape_html_attr(url);
    }
    let safe_url = escape_html_attr(url);
    if name.eq_ignore_ascii_case("audio") {
        return format!("<audio controls src=\"{safe_url}\"></audio>");
    }
    if is_media_file_url(url) {
        format!("<video controls src=\"{safe_url}\"></video>")
    } else {
        format!("<iframe src=\"{safe_url}\"></iframe>")
    }
}

/// A graph-level hook the page converter consults while scrubbing.
type PageHook<'a> = Box<dyn Fn(&str) -> Option<String> + 'a>;
/// Whether a block id is referenced anywhere in the graph.
type ReferencedHook<'a> = Box<dyn Fn(&str) -> bool + 'a>;

/// One page's converter. A fresh one converts each page; the graph-level
/// hooks (block resolution, page names, the referenced-id set) are shared.
pub(crate) struct RoamPageConverter<'a> {
    pub opts: &'a RoamOptions,
    pub resolve_block_reference: Option<PageHook<'a>>,
    pub is_referenced: ReferencedHook<'a>,
    pub resolve_page_name: Option<PageHook<'a>>,
    /// Attribute names this page lifted, in source order (read back by the
    /// graph layer to build the table-view columns).
    pub attribute_names: Vec<String>,
    seen_attributes: std::collections::HashSet<String>,
}

impl<'a> RoamPageConverter<'a> {
    pub(crate) fn new(
        opts: &'a RoamOptions,
        resolve_block_reference: Option<PageHook<'a>>,
        is_referenced: ReferencedHook<'a>,
        resolve_page_name: Option<PageHook<'a>>,
    ) -> Self {
        Self {
            opts,
            resolve_block_reference,
            is_referenced,
            resolve_page_name,
            attribute_names: Vec::new(),
            seen_attributes: std::collections::HashSet::new(),
        }
    }

    /// Scrub one block string of Roam markup (`roamMarkupScrubber`).
    /// Attachments are not downloaded by this engine — a media component
    /// keeps its URL, written as the element that can show it.
    pub(crate) fn roam_markup_scrubber(
        &self,
        graph_folder: &str,
        attachments_folder: &str,
        block_text: &str,
    ) -> String {
        // Attachments are not downloaded here, so the folder a download
        // would have landed in is unused; the parameter stays for fidelity
        // with the reference signature.
        let _ = attachments_folder;
        // Normalize fences before protecting code from semantic rewrites.
        let segments = code_segments(&with_fences_on_their_own_lines(block_text));
        let mut block_text = String::new();
        for (index, segment) in segments.iter().enumerate() {
            if segment.code {
                block_text.push_str(&segment.text);
                continue;
            }
            // Prose runs up to inline code, or to a fence on the next line.
            let beside = (
                !block_text.is_empty() && !block_text.ends_with('\n'),
                index + 1 < segments.len(),
            );
            block_text.push_str(&self.scrub_outside_code(graph_folder, &segment.text, beside));
        }

        // Whatever the player handling did not take — a component nobody
        // reads, or one pointing somewhere this engine cannot fetch —
        // becomes the HTML element it stood for.
        if !block_text.contains("{{") {
            return block_text;
        }
        outside_markdown_code(&block_text, &mut |segment| {
            scan_media_components(segment, |_, name, url| Some(media_element(name, url)))
        })
    }

    fn scrub_outside_code(
        &self,
        graph_folder: &str,
        block_text: &str,
        beside: (bool, bool),
    ) -> String {
        // A component names itself in brackets, which is not a page
        // reference: left as one it was rewritten like any other link.
        let mut text = strip_component_brackets(block_text);
        text = remove_roam_specific_markup(&text);

        // A horizontal-rule hiccup is the one Roam hiccup worth keeping.
        if text.starts_with(":hiccup ") && has_rule_tag(&text) {
            return "---".to_string();
        }

        text = text.replace("[[>]]", ">");

        // Roam's bracketed tags are page references; a tag prefix means
        // nothing the vault keeps.
        text = replace_bracketed_tags(&text);

        // A dotted page name styles the block in Roam; nothing to read.
        text = remove_style_references(&text);

        if self.opts.tags_as_links {
            text = scan_bare_tags(&text, |whole, tag| {
                if tag.chars().all(|c| c.is_ascii_digit()) {
                    Some(whole.to_string())
                } else {
                    let before = &whole[..whole.len() - 1 - tag.len()];
                    Some(format!("{before}[[{tag}]]"))
                }
            });
        }

        // Use the graph's collision-safe name when available. A `[[name]]`
        // straight after `{{` names a component, not a page, so it is
        // passed over.
        let dnp_format = &self.opts.dnp_format;
        let is_page = |title: &str| {
            self.resolve_page_name
                .as_ref()
                .is_some_and(|f| f(title).is_some())
        };
        text = scan_wikilinks(&text, is_page, |whole, guard, name| {
            let _ = whole;
            if guard {
                None
            } else {
                let resolved = self.resolve_page_name.as_ref().and_then(|f| f(name));
                let resolved = resolved.unwrap_or_else(|| {
                    convert_date_string(&sanitize_file_name_keep_path(name), dnp_format)
                });
                Some(format!("[[{resolved}]]"))
            }
        });

        // A page named with a slash makes a folder here, so its link is
        // written out in full.
        text = scan_wikilinks(
            &text,
            |_| false,
            |whole, guard, name| {
                let _ = whole;
                if guard || !name.contains('/') {
                    return None;
                }
                Some(format!("[[{graph_folder}/{name}|{name}]]"))
            },
        );

        // A markdown link around a wikilink becomes the alias spelling.
        text = scan_aliased_wikilinks(&text, |_, alias, target| {
            Some(format!("[[{target}|{alias}]]"))
        });

        // Queries must use the final page names.
        text = convert_roam_queries_beside(&text, self.opts.drop_queries, beside);

        text = replace_todo_done(&text);
        text = replace_youtube_players(&text);
        text = replace_tweets(&text);
        text = convert_emphasis(&text);

        self.resolve_embeds_and_references(&text)
    }

    fn resolve_embeds_and_references(&self, block_text: &str) -> String {
        let resolve = self.resolve_block_reference.as_ref();

        // An embed of a page: `![[page]]`, nothing looked up.
        let mut text = scan_embed_of_wikilink(block_text, |_, link| Some(format!("!{link}")));

        let Some(resolve) = resolve else {
            return text;
        };

        // An embed of a block: `![[target]]`, or unresolved as configured.
        text = scan_embed_of_uid(&text, |whole, uid| match resolve(uid) {
            Some(target) => Some(format!("![[{target}]]")),
            None => Some(self.unresolved(whole)),
        });

        // An aliased reference keeps the alias the user wrote.
        text = scan_aliased_refs(&text, |whole, alias, uid| match resolve(uid) {
            Some(target) => Some(format!("[[{target}|{alias}]]")),
            None => {
                if !looks_like_block_id(uid) {
                    return Some(whole.to_string());
                }
                if self.opts.drop_unresolved_references {
                    Some(alias.to_string())
                } else {
                    Some(whole.to_string())
                }
            }
        });

        // A plain block reference becomes a link (or embed) to the block.
        // Ordinary double-parenthesized text is preserved.
        text = scan_block_refs(&text, |whole, uid| match resolve(uid) {
            Some(target) => {
                if self.opts.embed_block_references {
                    Some(format!("![[{target}]]"))
                } else {
                    Some(format!("[[{target}]]"))
                }
            }
            None => {
                if looks_like_block_id(uid) {
                    Some(self.unresolved(whole))
                } else {
                    Some(whole.to_string())
                }
            }
        });
        text
    }

    fn unresolved(&self, matched: &str) -> String {
        if self.opts.drop_unresolved_references {
            String::new()
        } else {
            matched.to_string()
        }
    }

    /// Render one block into outline nodes (`render`).
    fn render(
        &self,
        graph_folder: &str,
        attachments_folder: &str,
        block: &serde_json::Value,
    ) -> Vec<OutlineNode> {
        if let Some(marker) = block_string(block) {
            if is_table_marker(marker) {
                let table = self.convert_table(graph_folder, attachments_folder, block);
                if table.is_empty() {
                    return Vec::new();
                }
                let mut node = OutlineNode::text(Some(String::new()));
                node.verbatim = Some(table);
                return vec![node];
            }
        }

        // A source-empty block omits its own line but retains its children
        // (an empty string is no string, as far as rendering goes).
        let scrubbed = block_string(block)
            .filter(|s| !s.is_empty())
            .map(|s| self.roam_markup_scrubber(graph_folder, attachments_folder, s));

        let children = self.render_children(
            graph_folder,
            attachments_folder,
            block_children(block),
            None,
        );

        let text = scrubbed.map(|scrubbed| match block_heading(block) {
            Some(heading) if heading > 0 => {
                format!(
                    "{} {}",
                    "#".repeat((heading.clamp(1, 6)) as usize),
                    without_whole_bold(&scrubbed)
                )
            }
            _ => scrubbed,
        });

        // A block whose whole text was Roam markup we remove leaves no
        // bullet behind; what was under it takes its place.
        if let Some(text) = &text {
            if text.trim().is_empty() {
                return children;
            }
        }

        let anchor = block_uid(block).filter(|uid| (self.is_referenced)(uid));
        let mut node = OutlineNode::text(text);
        node.anchor = anchor.map(str::to_string);
        node.children = children;
        vec![node]
    }

    fn render_children(
        &self,
        graph_folder: &str,
        attachments_folder: &str,
        children: &[serde_json::Value],
        skip: Option<&std::collections::HashSet<usize>>,
    ) -> Vec<OutlineNode> {
        let mut rendered = Vec::new();
        for (index, child) in children.iter().enumerate() {
            if skip.is_some_and(|set| set.contains(&index)) {
                continue;
            }
            rendered.extend(self.render(graph_folder, attachments_folder, child));
        }
        rendered
    }

    /// Which top-level children are attribute rows the properties step
    /// consumed; the body render skips those blocks.
    fn attribute_skip_set(
        &self,
        page: &serde_json::Value,
    ) -> Option<std::collections::HashSet<usize>> {
        if self.opts.keep_attributes_in_outline {
            return None;
        }
        let mut set = std::collections::HashSet::new();
        for (index, block) in page_children(page).iter().enumerate() {
            if !block_children(block).is_empty() {
                continue;
            }
            let is_attr = block_string(block).and_then(attribute_value).is_some();
            let referenced = block_uid(block)
                .map(|uid| (self.is_referenced)(uid))
                .unwrap_or(false);
            if is_attr && !referenced {
                set.insert(index);
            }
        }
        if set.is_empty() {
            None
        } else {
            Some(set)
        }
    }

    /// The top-level `key:: value` rows that become properties
    /// (`attributesOf`). Referenced attributes stay in the body to carry
    /// an anchor, and a row with children stays where it stands.
    fn attributes_of(
        &mut self,
        graph_folder: &str,
        attachments_folder: &str,
        page: &serde_json::Value,
    ) -> Vec<(String, String)> {
        let mut attributes = Vec::new();
        if self.opts.keep_attributes_in_outline {
            return attributes;
        }
        for block in page_children(page) {
            if !block_children(block).is_empty() {
                continue;
            }
            let Some(string) = block_string(block) else {
                continue;
            };
            let Some(value) = attribute_value(string) else {
                continue;
            };
            if block_uid(block)
                .map(|uid| (self.is_referenced)(uid))
                .unwrap_or(false)
            {
                continue;
            }
            let scrubbed = self.roam_markup_scrubber(graph_folder, attachments_folder, value);
            let name = attribute_name_of(string).to_string();
            attributes.push((name, scrubbed));
        }
        attributes
    }

    /// Convert one page to markdown (`jsonToMarkdown`). `leading_props`
    /// head the frontmatter (the importer's page id and timestamps).
    pub(crate) fn json_to_markdown(
        &mut self,
        graph_folder: &str,
        attachments_folder: &str,
        json: &serde_json::Value,
        leading_props: &[(String, Yaml)],
    ) -> String {
        let attributes = self.attributes_of(graph_folder, attachments_folder, json);
        let skip = self.attribute_skip_set(json);
        let blocks = self.render_children(
            graph_folder,
            attachments_folder,
            page_children(json),
            skip.as_ref(),
        );

        let markdown = if self.opts.de_outline {
            de_outline(&blocks)
        } else {
            as_outline(&blocks, "").join("\n")
        };

        let mut entries: Vec<(String, Yaml)> = leading_props.to_vec();
        for (name, value) in merge_attributes(attributes, leading_props) {
            if self.seen_attributes.insert(name.clone()) {
                self.attribute_names.push(name.clone());
            }
            entries.push((name, value));
        }

        serialize_front_matter(&entries) + &markdown
    }

    /// Convert each root-to-leaf table path into a markdown row
    /// (`convertTable`). A cell with several children spans several rows:
    /// the first keeps the cells gathered above it, the rest start blank.
    fn convert_table(
        &self,
        graph_folder: &str,
        attachments_folder: &str,
        marker: &serde_json::Value,
    ) -> String {
        let mut rows: Vec<Vec<String>> = Vec::new();

        fn walk(
            converter: &RoamPageConverter<'_>,
            graph_folder: &str,
            attachments_folder: &str,
            block: &serde_json::Value,
            before: &[String],
            rows: &mut Vec<Vec<String>>,
        ) {
            let scrubbed = block_string(block)
                .map(|s| converter.roam_markup_scrubber(graph_folder, attachments_folder, s))
                .unwrap_or_default();
            let mut cells: Vec<String> = before.to_vec();
            cells.push(scrubbed.replace('|', "\\|").replace('\n', "<br>"));

            let children = block_children(block);
            if children.is_empty() {
                rows.push(cells);
                return;
            }
            let shared = cells;
            let mut carried = shared.clone();
            for child in children {
                walk(
                    converter,
                    graph_folder,
                    attachments_folder,
                    child,
                    &carried,
                    rows,
                );
                carried = shared.iter().map(|_| String::new()).collect();
            }
        }

        for row in page_children(marker) {
            walk(self, graph_folder, attachments_folder, row, &[], &mut rows);
        }

        if rows.is_empty() {
            return String::new();
        }

        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        for row in &mut rows {
            while row.len() < width {
                row.push(String::new());
            }
        }
        // The first row is the header; a separator row follows it.
        let separator: Vec<String> = rows[0].iter().map(|_| "---".to_string()).collect();
        rows.insert(1, separator);

        let body = rows
            .iter()
            .map(|row| format!("| {} |", row.join(" | ")))
            .collect::<Vec<_>>()
            .join("\n");
        format!("\n{body}\n")
    }
}

/// One property per attribute name, in first-seen order: a YAML mapping
/// with a repeated key is unreadable as a whole. Rows that repeat a name
/// become a list, and a name `leading` already uses gets a number.
fn merge_attributes(
    attributes: Vec<(String, String)>,
    leading: &[(String, Yaml)],
) -> Vec<(String, Yaml)> {
    let mut merged: Vec<(String, Vec<Yaml>)> = Vec::new();
    let mut positions: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (name, value) in attributes {
        let at = *positions.entry(name.clone()).or_insert(merged.len());
        if at == merged.len() {
            merged.push((name, Vec::new()));
        }
        merged[at].1.push(Yaml::Str(value));
    }
    merged
        .into_iter()
        .map(|(mut name, mut values)| {
            if leading.iter().any(|(key, _)| *key == name) {
                let free = (1u32..)
                    .map(|n| format!("{name} {n}"))
                    .find(|candidate| !positions.contains_key(candidate));
                name = free.unwrap_or(name);
            }
            let value = if values.len() == 1 {
                values.remove(0)
            } else {
                Yaml::List(values)
            };
            (name, value)
        })
        .collect()
}

/// Whether a hiccup string holds a `:hr` tag (`:href` and `:hr-x` are other
/// words).
fn has_rule_tag(hiccup: &str) -> bool {
    hiccup.match_indices(":hr").any(|(at, tag)| {
        !hiccup[at + tag.len()..]
            .starts_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '-'))
    })
}

/// `{{[[TODO]]}}`/`{{TODO}}` become unchecked boxes; DONE a checked one.
fn replace_todo_done(text: &str) -> String {
    text.replace("{{TODO}}", "[ ]")
        .replace("{{[[TODO]]}}", "[ ]")
        .replace("{{DONE}}", "[x]")
        .replace("{{[[DONE]]}}", "[x]")
}

/// `#[[name]]` — a bracketed tag is the page reference it always named.
fn replace_bracketed_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    // Shared searches: per-tag searches of the rest of the block were
    // quadratic over many unclosed `#[[`.
    let mut closer = crate::scan::ForwardFind::new("]]");
    let mut newline = crate::scan::ForwardFind::new("\n");
    let mut at = 0usize;
    while at + 1 < bytes.len() {
        if bytes[at] == b'#' && text[at + 1..].starts_with("[[") {
            if let Some(close) = closer.find(text, at + 3) {
                if newline.find(text, at + 3).is_none_or(|nl| nl > close) {
                    out.push_str(&text[at + 1..close + 2]);
                    at = close + 2;
                    continue;
                }
            }
        }
        let step = text[at..].chars().next().map_or(1, |c| c.len_utf8());
        out.push_str(&text[at..at + step]);
        at += step;
    }
    out.push_str(&text[at.min(text.len())..]);
    out
}

/// Whether a block string is Roam's balanced table marker
/// (`{{[[table]]}}` or `{{table}}`, case-insensitive).
pub(crate) fn is_table_marker(block_string: &str) -> bool {
    let trimmed = block_string.trim();
    let lower = trimmed.to_ascii_lowercase();
    lower == "{{table}}" || lower == "{{[[table]]}}"
}

/// Serialize frontmatter with the crate's ordered YAML map, so the page id
/// sits first and attribute keys keep their source order.
fn serialize_front_matter(entries: &[(String, Yaml)]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    format!(
        "---\n{}\n---\n",
        crate::yaml::emit_document(&Yaml::Map(entries.to_vec()))
    )
}

/// Bold wrapped round the whole of a heading is dropped; bold over part of
/// one is kept (`withoutWholeBold`).
fn without_whole_bold(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.len() >= 4 && trimmed.starts_with("**") && trimmed.ends_with("**") {
        let inner = &trimmed[2..trimmed.len() - 2];
        if !inner.is_empty() && !inner.contains("**") {
            return inner.to_string();
        }
    }
    text.to_string()
}

/// The value of an attribute row: `name:: value` with both halves usable
/// (`attributeValue`). The name cannot hold brackets, braces, colons,
/// backticks (that `::` is inside inline code), or a newline and runs
/// to the first `::`, capped at eighty characters; the
/// value is the rest of the line, trimmed.
pub(crate) fn attribute_value(block_string: &str) -> Option<&str> {
    if block_string.contains('\n') {
        return None;
    }
    let colon = block_string.find("::")?;
    let name = &block_string[..colon];
    if name.chars().count() > 80 {
        return None;
    }
    if name
        .chars()
        .any(|c| matches!(c, '\n' | '[' | ']' | '{' | '}' | ':' | '`'))
    {
        return None;
    }
    let value = &block_string[colon + 2..];
    if name.trim().is_empty() || value.trim().is_empty() {
        return None;
    }
    Some(value.trim())
}

/// The attribute row's key: everything before the first `::`, trimmed
/// (`attributeNameOf`).
fn attribute_name_of(block_string: &str) -> &str {
    let colon = block_string.find("::").unwrap_or(0);
    block_string[..colon].trim()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn opts() -> RoamOptions {
        RoamOptions::defaults()
    }

    /// The shipped settings, leaked so a converter may borrow them for its
    /// whole (test-lifetime) life.
    fn static_opts() -> &'static RoamOptions {
        Box::leak(Box::new(RoamOptions::defaults()))
    }

    fn nothing_ref() -> impl Fn(&str) -> bool {
        |_: &str| false
    }

    /// A converter in outline mode (the reference tests' default shape).
    fn scrubber() -> RoamPageConverter<'static> {
        RoamPageConverter::new(static_opts(), None, Box::new(nothing_ref()), None)
    }

    // -- scrubber behavior ---------------------------------------------------

    #[test]
    fn todo_and_done_become_checkboxes() {
        assert_eq!(
            scrubber().roam_markup_scrubber("", "", "{{[[TODO]]}} a task"),
            "[ ] a task"
        );
        assert_eq!(
            scrubber().roam_markup_scrubber("", "", "{{[[DONE]]}} a task"),
            "[x] a task"
        );
        assert_eq!(
            scrubber().roam_markup_scrubber("", "", "{{TODO}} plain"),
            "[ ] plain"
        );
    }

    #[test]
    fn emphasis_converts() {
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("", "", "__italic__"),
            "*italic*"
        );
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("", "", "^^highlight^^"),
            "==highlight=="
        );
    }

    #[test]
    fn code_spans_keep_roam_syntax() {
        let source = "`{{[[TODO]]}} [[Page]] ^^mark^^ ((abc123)) #.rm-hide`";
        let converter = scrubber();
        assert_eq!(converter.roam_markup_scrubber("Graph", "", source), source);
    }

    #[test]
    fn fenced_code_keeps_roam_syntax_while_prose_converts() {
        let source = [
            "{{[[TODO]]}} before",
            "```md",
            "{{[[DONE]]}} [[Page]] ^^mark^^ ((abc123)) #.rm-hide",
            "```",
            "{{[[DONE]]}} after",
        ]
        .join("\n");
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("Graph", "", &source),
            [
                "[ ] before",
                "```md",
                "{{[[DONE]]}} [[Page]] ^^mark^^ ((abc123)) #.rm-hide",
                "```",
                "[x] after",
            ]
            .join("\n")
        );
    }

    #[test]
    fn quotes_become_blockquotes() {
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("", "", "[[>]] quoted"),
            "> quoted"
        );
    }

    #[test]
    fn page_aliases_keep_the_shown_text() {
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("", "", "[shown]([[Real Page]])"),
            "[[Real Page|shown]]"
        );
    }

    #[test]
    fn bracketed_tags_become_the_links_they_named() {
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("", "", "#[[mental health]]"),
            "[[mental health]]"
        );
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("", "", "about #[[Audio Player]] today"),
            "about [[Audio Player]] today"
        );
    }

    #[test]
    fn bare_tags_stay_tags_by_default() {
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("", "", "filed under #marketing"),
            "filed under #marketing"
        );
    }

    #[test]
    fn tags_as_links_reads_bare_tags_as_references() {
        let tag_opts = RoamOptions {
            tags_as_links: true,
            ..RoamOptions::defaults()
        };
        let is_ref = |_: &str| false;
        let converter = RoamPageConverter::new(&tag_opts, None, Box::new(is_ref), None);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "filed under #marketing"),
            "filed under [[marketing]]"
        );
        assert_eq!(
            converter.roam_markup_scrubber("", "", "#one #two"),
            "[[one]] [[two]]"
        );
        assert_eq!(
            converter.roam_markup_scrubber("", "", "in #2021"),
            "in #2021"
        );
        assert_eq!(
            converter.roam_markup_scrubber("", "", "#[[mental health]]"),
            "[[mental health]]"
        );
    }

    #[test]
    fn style_references_go() {
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("", "", "Content #.rm-hide"),
            "Content"
        );
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("", "", "before [[.bp3-card]] after"),
            "before after"
        );
    }

    #[test]
    fn namespaced_links_are_written_in_full_one_at_a_time() {
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("g", "g", "[[a]] and [[b/c]]"),
            "[[a]] and [[g/b/c|b/c]]"
        );
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("g", "g", "[[roam/render]] and [[roam/templates]]"),
            "[[g/roam/render|roam/render]] and [[g/roam/templates|roam/templates]]"
        );
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("g", "g", "{{[[DONE]]}} see [[roam/render]]"),
            "[x] see [[g/roam/render|roam/render]]"
        );
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("g", "g", "{{[[TODO]]}} see [[roam/render]]"),
            "[ ] see [[g/roam/render|roam/render]]"
        );
    }

    #[test]
    fn daily_note_titles_in_links_convert_to_the_user_format() {
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("g", "g", "It links to [[January 2nd, 2021]]"),
            "It links to [[2021-01-02]]"
        );
    }

    #[test]
    fn media_players_become_elements() {
        let cases = [
            (
                "{{[[video]]: https://www.loom.com/share/abc}}",
                "<iframe src=\"https://www.loom.com/share/abc\"></iframe>",
            ),
            (
                "{{iframe: https://example.com/page}}",
                "<iframe src=\"https://example.com/page\"></iframe>",
            ),
            (
                "{{[[video]]: https://example.com/clip.mp4}}",
                "<video controls src=\"https://example.com/clip.mp4\"></video>",
            ),
            (
                "{{[[audio]]: https://example.com/talk.mp3}}",
                "<audio controls src=\"https://example.com/talk.mp3\"></audio>",
            ),
        ];
        for (source, expected) in cases {
            let converter = scrubber();
            assert_eq!(converter.roam_markup_scrubber("", "", source), expected);
        }
    }

    #[test]
    fn youtube_videos_become_plain_embeds() {
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber(
                "",
                "",
                "{{[[video]]: https://www.youtube.com/watch?v=abc}}"
            ),
            "![](https://www.youtube.com/watch?v=abc)"
        );
    }

    #[test]
    fn unread_components_stay_as_roam_wrote_them() {
        for text in [
            "{{[[video-timestamp]]: 00:07:07}}",
            "{{excalidraw}}",
            "{{[[mermaid]]}}",
        ] {
            let converter = scrubber();
            assert_eq!(converter.roam_markup_scrubber("", "", text), text);
        }
    }

    #[test]
    fn embedded_pages_become_embeds_without_lookup() {
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("", "", "{{[[embed]]: [[testing]]}}"),
            "![[testing]]"
        );
    }

    #[test]
    fn hiccup_rules_become_thematic_breaks() {
        let converter = scrubber();
        assert_eq!(
            converter.roam_markup_scrubber("", "", ":hiccup [:hr]"),
            "---"
        );
        assert_eq!(
            converter.roam_markup_scrubber("", "", ":hiccup [:hr.wide {:id 1}]"),
            "---"
        );
        for text in [
            ":hiccup [:a {:href \"https://example.com\"} \"My link\"]",
            ":hiccup [:hr-like \"text\"]",
        ] {
            assert_eq!(converter.roam_markup_scrubber("", "", text), text);
        }
    }

    #[test]
    fn a_query_after_text_or_code_starts_its_own_line_in_the_item() {
        let page = page_of(json!([
            { "string": "Parent", "children": [
                { "string": "Open `now`: {{query: {and: [[A]]}}} soon" },
                { "string": "`now` {{query: {and: [[A]]}}}`x`" },
            ]},
        ]));
        assert_eq!(
            convert_page(&page),
            [
                "- Parent",
                "    - Open `now`:",
                "      ```query",
                "      block:([[A]])",
                "      ```",
                "      soon",
                "    - `now`",
                "      ```query",
                "      block:([[A]])",
                "      ```",
                "      `x`",
            ]
            .join("\n")
        );
    }

    // -- block references ----------------------------------------------------

    fn referring(blocks: &[&str]) -> RoamPageConverter<'static> {
        // The reference tests build converters with no embed option set, so
        // a plain reference is a link (an embed of a block stays an embed
        // regardless).
        let opts: &'static RoamOptions = Box::leak(Box::new(RoamOptions {
            embed_block_references: false,
            ..RoamOptions::defaults()
        }));
        referring_with(opts, blocks)
    }

    fn referring_with<'a>(opts: &'a RoamOptions, blocks: &[&str]) -> RoamPageConverter<'a> {
        let owned: Vec<String> = blocks.iter().map(|b| b.to_string()).collect();
        let resolve = move |uid: &str| {
            owned
                .iter()
                .find(|b| b.as_str() == uid)
                .map(|b| format!("Notes#^{b}"))
        };
        let known: Vec<String> = blocks.iter().map(|b| b.to_string()).collect();
        let referenced = move |uid: &str| known.iter().any(|b| b == uid);
        RoamPageConverter::new(opts, Some(Box::new(resolve)), Box::new(referenced), None)
    }

    #[test]
    fn block_references_become_links_to_the_block() {
        let converter = referring(&["abc123"]);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "see ((abc123))"),
            "see [[Notes#^abc123]]"
        );
        let converter = referring(&["abc123"]);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "((abc123)) and again ((abc123))"),
            "[[Notes#^abc123]] and again [[Notes#^abc123]]"
        );
        let converter = referring(&["abc123"]);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "[the block](((abc123)))"),
            "[[Notes#^abc123|the block]]"
        );
        let converter = referring(&["abc123"]);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "{{[[TODO]]}} do it [->](((abc123)))"),
            "[ ] do it [[Notes#^abc123|->]]"
        );
    }

    #[test]
    fn embeds_of_blocks_become_embeds() {
        for source in [
            "{{embed: ((abc123))}}",
            "{{[[embed]]: ((abc123))}}",
            "{{embed-path: ((abc123))}}",
        ] {
            let converter = referring(&["abc123"]);
            assert_eq!(
                converter.roam_markup_scrubber("", "", source),
                "![[Notes#^abc123]]"
            );
        }
    }

    #[test]
    fn parentheticals_that_are_nobody_block_id_stay() {
        let converter = referring(&["abc123"]);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "a long ((and interesting)) quote"),
            "a long ((and interesting)) quote"
        );
        let converter = referring(&["abc123"]);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "((notinhere))"),
            "((notinhere))"
        );
        let converter = referring(&["abc123"]);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "{{embed: ((notinhere))}}"),
            "{{embed: ((notinhere))}}"
        );
    }

    #[test]
    fn embed_option_flips_embeds_to_links() {
        let link_opts = RoamOptions {
            embed_block_references: false,
            ..RoamOptions::defaults()
        };
        let converter = referring_with(&link_opts, &["abc123"]);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "see ((abc123))"),
            "see [[Notes#^abc123]]"
        );
    }

    #[test]
    fn drop_unresolved_takes_out_what_cannot_resolve() {
        let dropping = RoamOptions {
            drop_unresolved_references: true,
            embed_block_references: false,
            ..RoamOptions::defaults()
        };
        let converter = referring_with(&dropping, &["abc123"]);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "see ((dmQooXFj9)) here"),
            "see  here"
        );
        let converter = referring_with(&dropping, &["abc123"]);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "{{embed: ((dmQooXFj9))}}"),
            ""
        );
        let converter = referring_with(&dropping, &["abc123"]);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "see ((abc123))"),
            "see [[Notes#^abc123]]"
        );
        // An aside in parentheses is never a block id, whatever the option.
        for aside in [
            "a long ((and interesting)) quote",
            "It is only a visual change ((you can still find the block in the DOM)) so do not use it",
            "Small improvement to all pages search ((Longer debounce time and normalize the search value))",
            "a Johari Window[2](((https://en.wikipedia.org/wiki/Johari_window))) or a categorization",
            "The format for aliases is `[alias](((blockid)))`",
        ] {
            let converter = referring_with(&dropping, &["abc123"]);
            assert_eq!(converter.roam_markup_scrubber("", "", aside), aside);
        }
        // The words an aliased reference was written on survive the drop.
        let converter = referring_with(&dropping, &["abc123"]);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "[🚧](((dmQooXFj9)))[🚧](((dmQooXFj9)))"),
            "🚧🚧"
        );
    }

    #[test]
    fn drop_queries_takes_the_query_out() {
        let dropping = RoamOptions {
            drop_queries: true,
            ..RoamOptions::defaults()
        };
        let is_ref = |_: &str| false;
        let converter = RoamPageConverter::new(&dropping, None, Box::new(is_ref), None);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "before {{query: {and: [[A]]}}} after"),
            "before  after"
        );
        let is_ref = |_: &str| false;
        let converter = RoamPageConverter::new(&dropping, None, Box::new(is_ref), None);
        assert_eq!(
            converter.roam_markup_scrubber("", "", "{{query: {between: [[a]] [[b]]}}}"),
            ""
        );
    }

    // -- page conversion --------------------------------------------------------

    fn page_of(children: serde_json::Value) -> serde_json::Value {
        json!({ "title": "Page", "uid": "page", "children": children })
    }

    fn outline_opts() -> RoamOptions {
        RoamOptions {
            de_outline: false,
            ..RoamOptions::defaults()
        }
    }

    fn convert_page(page: &serde_json::Value) -> String {
        let opts = outline_opts();
        let is_ref = |_: &str| false;
        let mut converter = RoamPageConverter::new(&opts, None, Box::new(is_ref), None);
        converter.json_to_markdown("graph", "graph/Attachments", page, &[])
    }

    #[test]
    fn outline_starts_at_the_margin_and_indents_four_spaces_a_level() {
        let page = page_of(json!([
            { "string": "Block level", "children": [
                { "string": "testing" },
                { "string": "test", "children": [{ "string": "testing" }] },
            ]},
        ]));
        assert_eq!(
            convert_page(&page),
            [
                "- Block level",
                "    - testing",
                "    - test",
                "        - testing"
            ]
            .join("\n")
        );
    }

    #[test]
    fn fence_lines_indent_to_the_item_text() {
        let page = page_of(json!([
            { "string": "Code", "children": [{ "string": "```js\none();\ntwo();```" }] },
        ]));
        assert_eq!(
            convert_page(&page),
            [
                "- Code",
                "    - ```js",
                "      one();",
                "      two();",
                "      ```"
            ]
            .join("\n")
        );
    }

    #[test]
    fn a_blank_line_inside_a_fence_indents_with_the_code() {
        let page = page_of(json!([
            { "string": "Code", "children": [{ "string": "```js\none();\n\ntwo();```" }] },
        ]));
        assert_eq!(
            convert_page(&page),
            [
                "- Code",
                "    - ```js",
                "      one();",
                "      ",
                "      two();",
                "      ```",
            ]
            .join("\n")
        );
    }

    #[test]
    fn a_blank_line_outside_a_fence_stays_bare() {
        let page = page_of(json!([
            { "string": "Code", "children": [{ "string": "one line\n\nanother line" }] },
        ]));
        assert_eq!(
            convert_page(&page),
            ["- Code", "    - one line", "", "      another line"].join("\n")
        );
    }

    #[test]
    fn text_after_a_fenced_block_is_not_swallowed() {
        let page = page_of(json!([
            { "string": "```js\none();```" },
            { "string": "a paragraph after the code" },
        ]));
        assert_eq!(
            convert_page(&page),
            "- ```js\n  one();\n  ```\n- a paragraph after the code"
        );
    }

    #[test]
    fn a_block_something_points_at_grows_an_anchor() {
        let opts = outline_opts();
        let is_ref = |uid: &str| uid == "abc123";
        let mut converter = RoamPageConverter::new(&opts, None, Box::new(is_ref), None);
        let page = json!({
            "title": "Notes", "uid": "notes",
            "children": [{ "string": "the block", "uid": "abc123" }],
        });
        assert_eq!(
            converter.json_to_markdown("graph", "graph/A", &page, &[]),
            "- the block ^abc123"
        );
        let not_ref = |_: &str| false;
        let mut unreferenced = RoamPageConverter::new(&opts, None, Box::new(not_ref), None);
        assert_eq!(
            unreferenced.json_to_markdown("graph", "graph/A", &page, &[]),
            "- the block"
        );
    }

    #[test]
    fn a_block_of_several_lines_takes_its_anchor_on_a_line_of_its_own() {
        let opts = outline_opts();
        let is_ref = |uid: &str| uid == "fenced";
        let mut converter = RoamPageConverter::new(&opts, None, Box::new(is_ref), None);
        let page = json!({
            "title": "Notes", "uid": "notes",
            "children": [{ "string": "```js\none();```", "uid": "fenced" }],
        });
        assert_eq!(
            converter.json_to_markdown("graph", "graph/A", &page, &[]),
            ["- ```js", "  one();", "  ```", "  ^fenced"].join("\n")
        );
    }

    #[test]
    fn headings_write_their_level_and_drop_whole_block_bold() {
        let opts = outline_opts();
        let is_ref = |_: &str| false;
        let mut converter = RoamPageConverter::new(&opts, None, Box::new(is_ref), None);
        for (string, heading, expected) in [
            ("**Quick Start**", 2, "- ## Quick Start"),
            ("**Types of queries**", 1, "- # Types of queries"),
            ("The **important** part", 2, "- ## The **important** part"),
            ("**one** and **two**", 2, "- ## **one** and **two**"),
        ] {
            let page = json!({
                "title": "P", "uid": "p",
                "children": [{ "string": string, "heading": heading }],
            });
            assert_eq!(converter.json_to_markdown("g", "g/A", &page, &[]), expected);
        }
        // A non-heading block keeps its bold either way.
        let scrub = scrubber();
        assert_eq!(
            scrub.roam_markup_scrubber("", "", "**Quick Start**"),
            "**Quick Start**"
        );
    }

    #[test]
    fn a_block_roam_left_empty_still_keeps_its_place() {
        let page = page_of(json!([{ "string": "" }, { "string": "after" }]));
        assert_eq!(convert_page(&page), "\n- after");
    }

    #[test]
    fn a_block_that_was_all_markup_leaves_no_bullet() {
        let page = page_of(json!([{ "string": "[[.--]]" }, { "string": "real content" }]));
        assert_eq!(convert_page(&page), "- real content");
        // And what was under it takes its place.
        let page = page_of(json!([
            { "string": "[[.--]]", "children": [{ "string": "the content" }] },
        ]));
        assert_eq!(convert_page(&page), "- the content");
    }

    // -- tables ----------------------------------------------------------------

    fn row(cells: Vec<&str>) -> serde_json::Value {
        let first = cells[0];
        if cells.len() > 1 {
            json!({ "string": first, "children": [row(cells[1..].to_vec())] })
        } else {
            json!({ "string": first })
        }
    }

    fn convert_table(rows: Vec<serde_json::Value>, marker: &str) -> String {
        let children = if rows.is_empty() { vec![] } else { rows };
        let page = json!({
            "title": "Tables", "uid": "tables",
            "children": [{ "string": marker, "children": children }],
        });
        convert_page(&page)
    }

    #[test]
    fn tables_convert_to_pipe_tables() {
        assert_eq!(
            convert_table(
                vec![row(vec!["Name", "Colour"]), row(vec!["Apple", "Red"])],
                "{{[[table]]}}"
            ),
            "\n| Name | Colour |\n| --- | --- |\n| Apple | Red |\n"
        );
        assert_eq!(
            convert_table(vec![row(vec!["One"])], "{{table}}"),
            "\n| One |\n| --- |\n"
        );
    }

    #[test]
    fn an_unbalanced_table_marker_is_an_ordinary_block() {
        assert_eq!(
            convert_table(vec![row(vec!["One"])], "{{[[table}}"),
            "- {{[[table}}\n    - One"
        );
    }

    #[test]
    fn a_cell_with_children_is_several_rows_sharing_it() {
        let shared = json!({
            "string": "Fruit",
            "children": [{ "string": "Apple" }, { "string": "Pear" }],
        });
        assert_eq!(
            convert_table(vec![row(vec!["Kind", "Name"]), shared], "{{[[table]]}}"),
            [
                "",
                "| Kind | Name |",
                "| --- | --- |",
                "| Fruit | Apple |",
                "|  | Pear |",
                ""
            ]
            .join("\n")
        );
    }

    #[test]
    fn a_short_row_is_padded() {
        assert_eq!(
            convert_table(
                vec![row(vec!["Name", "Colour"]), row(vec!["Apple"])],
                "{{[[table]]}}"
            ),
            "\n| Name | Colour |\n| --- | --- |\n| Apple |  |\n"
        );
    }

    #[test]
    fn a_pipe_inside_a_cell_is_escaped() {
        assert_eq!(
            convert_table(vec![row(vec!["a | b"])], "{{[[table]]}}"),
            "\n| a \\| b |\n| --- |\n"
        );
    }

    #[test]
    fn a_multiline_cell_stays_on_one_row() {
        assert_eq!(
            convert_table(vec![row(vec!["one\ntwo"])], "{{[[table]]}}"),
            "\n| one<br>two |\n| --- |\n"
        );
    }

    #[test]
    fn a_marker_with_no_rows_leaves_nothing() {
        assert_eq!(convert_table(vec![], "{{[[table]]}}"), "");
    }

    #[test]
    fn markup_inside_cells_converts() {
        assert_eq!(
            convert_table(vec![row(vec!["{{[[TODO]]}} ^^done^^"])], "{{[[table]]}}"),
            "\n| [ ] ==done== |\n| --- |\n"
        );
    }

    #[test]
    fn a_table_stands_at_the_margin_when_flattened() {
        let opts = opts();
        let is_ref = |_: &str| false;
        let mut converter = RoamPageConverter::new(&opts, None, Box::new(is_ref), None);
        let page = json!({
            "title": "Page", "uid": "page",
            "children": [
                { "string": "Before" },
                { "string": "{{[[table]]}}", "children": [
                    { "string": "One", "children": [{ "string": "Two" }] },
                ]},
                { "string": "After" },
            ],
        });
        assert_eq!(
            converter.json_to_markdown("graph", "graph/A", &page, &[]),
            "Before\n\n| One | Two |\n| --- | --- |\n\nAfter"
        );
    }

    // -- attributes --------------------------------------------------------------

    #[test]
    fn attributes_become_properties_by_default() {
        let page = json!({
            "title": "Sapiens", "uid": "sapiens",
            "children": [{ "string": "Author:: Ada Lovelace" }, { "string": "a block" }],
        });
        let opts = outline_opts();
        let is_ref = |_: &str| false;
        let mut converter = RoamPageConverter::new(&opts, None, Box::new(is_ref), None);
        assert_eq!(
            converter.json_to_markdown("graph", "graph/A", &page, &[]),
            "---\nAuthor: Ada Lovelace\n---\n- a block"
        );
        assert_eq!(converter.attribute_names, vec!["Author"]);
    }

    #[test]
    fn keep_attributes_leaves_them_in_the_outline() {
        let page = json!({
            "title": "Sapiens", "uid": "sapiens",
            "children": [{ "string": "Author:: Ada Lovelace" }, { "string": "a block" }],
        });
        let keeping = RoamOptions {
            keep_attributes_in_outline: true,
            de_outline: false,
            ..RoamOptions::defaults()
        };
        let is_ref = |_: &str| false;
        let mut converter = RoamPageConverter::new(&keeping, None, Box::new(is_ref), None);
        assert_eq!(
            converter.json_to_markdown("graph", "graph/A", &page, &[]),
            "- Author:: Ada Lovelace\n- a block"
        );
        assert!(converter.attribute_names.is_empty());
    }

    #[test]
    fn attribute_values_are_scrubbed_and_empty_values_stay_in_the_outline() {
        let page = json!({
            "title": "P", "uid": "p",
            "children": [
                { "string": "Author:: [[Yuval Noah Harari]]" },
                { "string": "Rating:: 8/10" },
                { "string": "Themes::" },
            ],
        });
        let opts = outline_opts();
        let is_ref = |_: &str| false;
        let mut converter = RoamPageConverter::new(&opts, None, Box::new(is_ref), None);
        let out = converter.json_to_markdown("graph", "graph/A", &page, &[]);
        assert!(out.contains("Author: \"[[Yuval Noah Harari]]\""), "{out}");
        assert!(out.contains("Rating: 8/10"), "{out}");
        // An empty value is not an attribute; the row stays in the outline.
        assert!(out.contains("- Themes::"), "{out}");
        assert_eq!(converter.attribute_names, vec!["Author", "Rating"]);
    }

    #[test]
    fn a_referenced_attribute_stays_in_the_outline_for_its_anchor() {
        let page = json!({
            "title": "Sapiens", "uid": "p1",
            "children": [
                { "string": "Author:: Ada", "uid": "attr" },
                { "string": "Status:: read", "uid": "plain" },
            ],
        });
        let opts = outline_opts();
        let referenced = |uid: &str| uid == "attr";
        let mut converter = RoamPageConverter::new(&opts, None, Box::new(referenced), None);
        assert_eq!(
            converter.json_to_markdown("graph", "graph/A", &page, &[]),
            "---\nStatus: read\n---\n- Author:: Ada ^attr"
        );
    }

    // -- de-outline flattening -----------------------------------------------------

    fn flattened(children: serde_json::Value) -> String {
        let page = json!({ "title": "Page", "uid": "page", "children": children });
        let opts = opts();
        let is_ref = |_: &str| false;
        let mut converter = RoamPageConverter::new(&opts, None, Box::new(is_ref), None);
        converter.json_to_markdown("graph", "graph/Attachments", &page, &[])
    }

    #[test]
    fn lone_blocks_become_paragraphs() {
        assert_eq!(
            flattened(json!([{ "string": "One thought" }, { "string": "Another" }])),
            "One thought\n\nAnother"
        );
    }

    #[test]
    fn list_siblings_stay_a_list_under_their_parent_as_prose() {
        assert_eq!(
            flattened(json!([{ "string": "The shopping", "children": [
                { "string": "apples" }, { "string": "pears" },
            ]}])),
            "The shopping\n\n- apples\n- pears"
        );
    }

    #[test]
    fn a_lone_child_joins_the_paragraph() {
        assert_eq!(
            flattened(json!([{ "string": "A claim", "children": [
                { "string": "and what follows from it" },
            ]}])),
            "A claim\n\nand what follows from it"
        );
    }

    #[test]
    fn a_heading_takes_what_is_under_it_as_its_body() {
        assert_eq!(
            flattened(json!([{ "string": "Notes", "heading": 2, "children": [
                { "string": "the body" },
            ]}])),
            "## Notes\n\nthe body"
        );
    }

    #[test]
    fn a_heading_is_never_a_list_item() {
        assert_eq!(
            flattened(json!([
                { "string": "Introduction", "heading": 1 },
                { "string": "Conclusion", "heading": 1 },
            ])),
            "# Introduction\n\n# Conclusion"
        );
    }

    #[test]
    fn tasks_stay_a_list_and_consecutive_tasks_are_one_list() {
        assert_eq!(
            flattened(json!([
                { "string": "{{[[TODO]]}} first" },
                { "string": "{{[[DONE]]}} second" },
                { "string": "a paragraph" },
            ])),
            "- [ ] first\n- [x] second\n\na paragraph"
        );
    }

    #[test]
    fn a_list_nested_under_a_list_keeps_its_nesting() {
        assert_eq!(
            flattened(json!([{ "string": "Kinds", "children": [
                { "string": "fruit", "children": [
                    { "string": "apple" }, { "string": "pear" },
                ]},
                { "string": "vegetable" },
            ]}])),
            "Kinds\n\n- fruit\n    - apple\n    - pear\n- vegetable"
        );
    }

    #[test]
    fn a_multiline_block_keeps_its_lines_and_its_anchor_stays_off_the_fence() {
        let opts = opts();
        let is_ref = |uid: &str| uid == "fenced";
        let mut converter = RoamPageConverter::new(&opts, None, Box::new(is_ref), None);
        let page = json!({
            "title": "Page", "uid": "page",
            "children": [{ "string": "```js\none();```", "uid": "fenced" }],
        });
        assert_eq!(
            converter.json_to_markdown("graph", "graph/A", &page, &[]),
            "```js\none();\n```\n^fenced"
        );
    }

    // -- attribute row detection ----------------------------------------------------

    #[test]
    fn attribute_rows_are_detected_and_rejected_correctly() {
        assert_eq!(attribute_value("Author:: Ada"), Some("Ada"));
        assert_eq!(attribute_value("a::b::c"), Some("b::c"));
        assert_eq!(attribute_value("Themes::"), None);
        assert_eq!(attribute_value(""), None);
        assert_eq!(attribute_value("just text"), None);
        assert_eq!(attribute_value(": no name"), None);
        assert_eq!(attribute_value("[brackets]:: v"), None);
        // A single colon is not a separator.
        assert_eq!(attribute_value("time: 5pm"), None);
        // The name caps at eighty characters.
        let long = format!("{}:: v", "a".repeat(81));
        assert_eq!(attribute_value(&long), None);
        let ok = format!("{}:: v", "a".repeat(80));
        assert_eq!(attribute_value(&ok), Some("v"));
        // A newline anywhere means no.
        assert_eq!(attribute_value("a:: b\nc"), None);
        // `::` inside inline code separates nothing; code in the value does
        // not matter.
        assert_eq!(attribute_value("Use `Foo::bar` always"), None);
        assert_eq!(attribute_value("`std::fs` is useful"), None);
        assert_eq!(attribute_value("Type:: `std::fs`"), Some("`std::fs`"));
    }

    #[test]
    fn keyword_keyed_pages_render_the_same() {
        let page = json!({
            ":title": "Keyword page",
            ":uid": "kw",
            ":children": [{ ":string": "a block", ":uid": "kwblk" }],
        });
        let opts = outline_opts();
        let is_ref = |_: &str| false;
        let mut converter = RoamPageConverter::new(&opts, None, Box::new(is_ref), None);
        assert_eq!(
            converter.json_to_markdown("g", "g/A", &page, &[]),
            "- a block"
        );
        assert!(crate::formats::roam_json::json::is_page(&page));
    }

    #[test]
    fn a_component_name_is_not_a_page_reference() {
        // A page having taken the name must not renumber the component.
        let opts = outline_opts();
        let named = |title: &str| {
            if title == "query" {
                Some("query 1".to_string())
            } else {
                None
            }
        };
        let is_ref = |_: &str| false;
        let converter =
            RoamPageConverter::new(&opts, None, Box::new(is_ref), Some(Box::new(named)));
        assert_eq!(
            converter.roam_markup_scrubber("g", "g", "{{[[query]]: {and: [[A]]}}}"),
            "```query\nblock:([[A]])\n```"
        );
    }

    #[test]
    fn a_component_nobody_reads_keeps_its_brackets_and_its_name() {
        let opts = outline_opts();
        let renamed = |title: &str| Some(format!("{title} 1"));
        let is_ref = |_: &str| false;
        let converter =
            RoamPageConverter::new(&opts, None, Box::new(is_ref), Some(Box::new(renamed)));
        assert_eq!(
            converter.roam_markup_scrubber("g", "g", "{{[[kanban]]}}"),
            "{{[[kanban]]}}"
        );
        let is_ref = |_: &str| false;
        let converter =
            RoamPageConverter::new(&opts, None, Box::new(is_ref), Some(Box::new(renamed)));
        assert_eq!(
            converter.roam_markup_scrubber("g", "g", "{{[[kroki]]: a}}"),
            "{{[[kroki]]: a}}"
        );
        let is_ref = |_: &str| false;
        let converter =
            RoamPageConverter::new(&opts, None, Box::new(is_ref), Some(Box::new(renamed)));
        assert_eq!(
            converter.roam_markup_scrubber("g", "g", "{{[[some/widget]]}}"),
            "{{[[some/widget]]}}"
        );
        // An argument beside the name is still a page reference.
        let is_ref = |_: &str| false;
        let converter =
            RoamPageConverter::new(&opts, None, Box::new(is_ref), Some(Box::new(renamed)));
        assert_eq!(
            converter.roam_markup_scrubber("g", "g", "{{[[embed]]: [[A Page]]}}"),
            "![[A Page 1]]"
        );
    }

    #[test]
    fn repeated_and_reserved_attributes_do_not_repeat_a_key() {
        let page = json!({
            "title": "P", "uid": "p",
            "children": [
                { "string": "Author:: Ann" },
                { "string": "created:: long ago" },
                { "string": "Status:: read" },
                { "string": "Author:: Bob" },
                { "string": "created 1:: taken" },
            ],
        });
        let opts = outline_opts();
        let is_ref = |_: &str| false;
        let mut converter = RoamPageConverter::new(&opts, None, Box::new(is_ref), None);
        let leading = [("created".to_string(), Yaml::Str("2020-09-13".to_string()))];
        assert_eq!(
            converter.json_to_markdown("graph", "graph/A", &page, &leading),
            [
                "---",
                "created: 2020-09-13",
                "Author:",
                "  - Ann",
                "  - Bob",
                "created 2: long ago",
                "Status: read",
                "created 1: taken",
                "---",
                "",
            ]
            .join("\n")
        );
        assert_eq!(
            converter.attribute_names,
            vec!["Author", "created 2", "Status", "created 1"]
        );
    }

    #[test]
    fn a_table_under_a_task_is_not_lost() {
        let table = json!({ "string": "{{[[table]]}}", "children": [
            { "string": "One", "children": [{ "string": "Two" }] },
        ]});
        assert_eq!(
            flattened(json!([
                { "string": "{{[[TODO]]}} fill in", "children": [table] },
                { "string": "{{[[TODO]]}} next" },
            ])),
            "- [ ] fill in\n\n  | One | Two |\n  | --- | --- |\n\n- [ ] next"
        );
    }

    #[test]
    fn a_link_to_a_title_with_brackets_names_the_whole_page() {
        let named = |title: &str| {
            (title == "[[Claim]] - the sky is blue")
                .then(|| "Claim - the sky is blue 1".to_string())
        };
        let is_ref = |_: &str| false;
        let opts = opts();
        let converter =
            RoamPageConverter::new(&opts, None, Box::new(is_ref), Some(Box::new(named)));
        for (source, expected) in [
            (
                "see [[[[Claim]] - the sky is blue]] end",
                "see [[Claim - the sky is blue 1]] end",
            ),
            (
                "#[[[[Claim]] - the sky is blue]]",
                "[[Claim - the sky is blue 1]]",
            ),
            (
                "[x]([[[[Claim]] - the sky is blue]])",
                "[[Claim - the sky is blue 1|x]]",
            ),
            (
                "{{[[embed]]: [[[[Claim]] - the sky is blue]]}}",
                "![[Claim - the sky is blue 1]]",
            ),
            // Not a page: the inner link is all there is.
            ("[[[[Claim]] - nobody]]", "[[Claim]] - nobody]]"),
        ] {
            assert_eq!(converter.roam_markup_scrubber("g", "g", source), expected);
        }
    }
}
