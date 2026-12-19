//! Conversion of one Apple Journal exported entry page into markdown.
//!
//! An exported entry is one HTML file, mostly presentation: the conversion
//! keeps the reflection prompt and the body paragraphs (`.p2`/`.p3`), and
//! reads the asset grid for the tokens it writes as frontmatter (state of
//! mind, contacts, locations, activity, media). Photos, live photos and
//! videos are deliberately left out of the frontmatter - the importer does
//! not bring the files across, so a property naming them would point at
//! nothing.
//!
//! The entry date comes from the page header (`dddd, D MMMM YYYY` shape)
//! and is the one frontmatter key written even when the metadata toggle is
//! off, since it derives from the page rather than the asset grid.

use crate::html_to_md::html_to_markdown;
use crate::yaml::{self, Yaml};
use html5ever::parse_document;
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};

/// Overlay text classes whose content becomes frontmatter tokens, in the
/// order the reference queries them.
const OVERLAY_TEXT_CLASSES: [&str; 11] = [
    "gridItemOverlayHeader",
    "gridItemOverlayFooter",
    "gridItemOverlayText",
    "activityType",
    "activityMetrics",
    "activityMetricsDistance",
    "activityMetricsCalories",
    "activityMetricsDuration",
    "mediaTitle",
    "mediaArtist",
    "mediaCategory",
];

/// Asset types whose files are not imported, so no frontmatter property
/// names them.
const IGNORED_ASSET_TYPES: [&str; 3] = ["photo", "live-photo", "video"];

/// Camel-cased asset types that share one frontmatter key.
const ASSET_TYPE_ALIASES: [(&str, &str); 2] =
    [("generic-map", "location"), ("multi-pin-map", "location")];

/// English weekday and month names for the page-header date format
/// (`dddd, D MMMM YYYY`, the layout Apple's export writes).
const WEEKDAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];
const MONTHS: [(&str, u32); 12] = [
    ("january", 1),
    ("february", 2),
    ("march", 3),
    ("april", 4),
    ("may", 5),
    ("june", 6),
    ("july", 7),
    ("august", 8),
    ("september", 9),
    ("october", 10),
    ("november", 11),
    ("december", 12),
];

/// Convert one exported entry page to markdown.
///
/// With `front_matter_enabled`, the asset grid's overlay tokens are
/// collected into typed frontmatter lists; the header date is always
/// added when the page carries one.
pub(crate) fn convert_journal_entry(html_content: &str, front_matter_enabled: bool) -> String {
    let dom = parse_document(RcDom::default(), Default::default()).one(html_content);
    let root: Handle = dom.document.clone();

    let mut entries: Vec<(String, Yaml)> = Vec::new();
    if front_matter_enabled {
        if let Some(buckets) = collect_front_matter_tokens(&root) {
            for (key, values) in buckets {
                let list = Yaml::List(values.into_iter().map(Yaml::Str).collect());
                entries.push((key, list));
            }
        }
    }
    if let Some(date) = extract_entry_date(&root) {
        entries.push(("date".to_string(), Yaml::Str(date)));
    }

    let body = html_to_markdown(&build_entry_document(&root));
    if entries.is_empty() {
        return body;
    }
    // Same block shape as `util::serialize_front_matter`, but the keys keep
    // their collection order (grid types first, then the date) instead of
    // the sorted order a JSON map would give.
    format!(
        "---\n{}\n---\n{}",
        yaml::emit_document(&Yaml::Map(entries)),
        body
    )
}

/// Parse the page header's `Weekday, D Month YYYY` date into `YYYY-MM-DD`.
///
/// Mirrors moment's non-strict parse of `dddd, D MMMM YYYY`: the weekday is
/// optional, day and month are validated (a day past the month's length is
/// invalid), and the year is exactly four digits. Anything else is "no
/// date".
pub(crate) fn parse_journal_date(header: &str) -> Option<String> {
    let tokens: Vec<&str> = header
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|token| !token.is_empty())
        .collect();
    let mut index = 0usize;
    if tokens.first().is_some_and(|token| is_weekday(token)) {
        index = 1;
    }
    let day_token = *tokens.get(index)?;
    let day: u32 = day_token.parse().ok()?;
    if !(1..=31).contains(&day) {
        return None;
    }
    let month_name = tokens.get(index + 1)?.to_ascii_lowercase();
    let month = MONTHS
        .iter()
        .find(|(name, _)| *name == month_name)
        .map(|(_, number)| *number)?;
    let year_token = *tokens.get(index + 2)?;
    if year_token.len() != 4 {
        return None;
    }
    let year: i64 = year_token.parse().ok()?;
    if day > days_in_month(year, month) {
        return None;
    }
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

fn is_weekday(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    WEEKDAYS.contains(&lower.as_str())
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// The first `.pageHeader`'s text, parsed to an ISO date.
fn extract_entry_date(root: &Handle) -> Option<String> {
    let header = query_first(root, &|node| has_class(node, "pageHeader"))?;
    let text = text_content(&header);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    parse_journal_date(trimmed)
}

/// Build the entry document the reference converts: an `article` holding
/// the reflection prompt (if any) and every `.p2`/`.p3` body paragraph,
/// cloned in document order. Everything else - the asset grid, headers,
/// titles - stays out of the note body.
fn build_entry_document(root: &Handle) -> String {
    let mut out = String::from("<article>");
    if let Some(prompt) = query_first(root, &|node| has_class(node, "reflectionPrompt")) {
        let text = text_content(&prompt);
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            out.push_str("<p>");
            out.push_str(&escape_html_text(trimmed));
            out.push_str("</p>");
        }
    }
    let mut paragraphs = Vec::new();
    collect_outer_matches(
        root,
        &|node| has_class(node, "p2") || has_class(node, "p3"),
        &mut paragraphs,
        0,
    );
    for paragraph in paragraphs {
        serialize_into(&paragraph, &mut out);
    }
    out.push_str("</article>");
    out
}

fn collect_outer_matches(
    node: &Handle,
    pred: &dyn Fn(&Handle) -> bool,
    out: &mut Vec<Handle>,
    depth: usize,
) {
    if depth > MAX_DOM_DEPTH {
        return;
    }
    if matches!(node.data, NodeData::Element { .. }) && pred(node) {
        out.push(node.clone());
        return;
    }
    for child in children_of(node) {
        collect_outer_matches(&child, pred, out, depth + 1);
    }
}

/// Collect the asset grid's overlay tokens, bucketed per normalized asset
/// type in first-seen order. `None` when no bucket ends up with tokens.
fn collect_front_matter_tokens(root: &Handle) -> Option<Vec<(String, Vec<String>)>> {
    let mut buckets: Vec<(String, Vec<String>, std::collections::HashSet<String>)> = Vec::new();
    for item in collect_grid_items(root) {
        let Some(asset_type) = normalize_asset_type(&item) else {
            continue;
        };
        if IGNORED_ASSET_TYPES.contains(&asset_type.as_str()) {
            continue;
        }
        let tokens = parse_overlay_tokens(&item);
        if tokens.is_empty() {
            continue;
        }
        match buckets.iter_mut().find(|(key, _, _)| *key == asset_type) {
            Some((_, list, seen)) => {
                for token in tokens {
                    if seen.insert(token.clone()) {
                        list.push(token);
                    }
                }
            }
            None => {
                let seen: std::collections::HashSet<String> = tokens.iter().cloned().collect();
                buckets.push((asset_type, tokens, seen));
            }
        }
    }
    if buckets.is_empty() {
        None
    } else {
        Some(buckets.into_iter().map(|(k, v, _)| (k, v)).collect())
    }
}

/// Every `.gridItem` inside an `.assetGrid`, in document order.
fn collect_grid_items(root: &Handle) -> Vec<Handle> {
    let mut items = Vec::new();
    walk_grid_items(root, false, &mut items, 0);
    items
}

fn walk_grid_items(node: &Handle, in_grid: bool, items: &mut Vec<Handle>, depth: usize) {
    if depth > MAX_DOM_DEPTH {
        return;
    }
    let mut inside = in_grid;
    if let NodeData::Element { .. } = &node.data {
        if has_class(node, "assetGrid") {
            inside = true;
        } else if inside && has_class(node, "gridItem") {
            items.push(node.clone());
            return;
        }
    }
    for child in children_of(node) {
        walk_grid_items(&child, inside, items, depth + 1);
    }
}

/// The grid item's `assetType_*` class, camel-case split into kebab-case
/// (`multiPinMap` -> `multi-pin-map`), lowercased, then mapped through the
/// type aliases (`multi-pin-map`/`generic-map` -> `location`).
fn normalize_asset_type(item: &Handle) -> Option<String> {
    let token = class_token_starting_with(item, "assetType_")?;
    let raw = &token["assetType_".len()..];
    if raw.is_empty() {
        return None;
    }
    let normalized = camel_to_kebab(raw).replace('_', "-").to_ascii_lowercase();
    for (from, to) in ASSET_TYPE_ALIASES {
        if from == normalized {
            return Some(to.to_string());
        }
    }
    Some(normalized)
}

/// The reference's `rawType.replace(/(\w)([A-Z])/g, '$1-$2')`: a word
/// character followed by an uppercase letter gains a separator, but the
/// uppercase letter of a just-matched pair cannot lead the next one
/// (`aBC` splits to `a-BC`, not `a-B-C`).
fn camel_to_kebab(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len() + 8);
    let mut last_was_match = false;
    for i in 0..chars.len() {
        let boundary =
            i > 0 && !last_was_match && is_word_char(chars[i - 1]) && chars[i].is_ascii_uppercase();
        if boundary {
            out.push('-');
        }
        out.push(chars[i]);
        last_was_match = boundary;
    }
    out
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Overlay texts split on commas, trimmed, deduplicated in first-seen
/// order.
fn parse_overlay_tokens(item: &Handle) -> Vec<String> {
    let values = collect_overlay_text(item);
    let mut tokens: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for value in values {
        for piece in value.split(',') {
            push_unique(&mut tokens, &mut seen, piece.trim());
        }
    }
    tokens
}

/// Whole trimmed overlay texts in the order the reference collects them:
/// each text class queried in turn, then the labelled elements'
/// `aria-label`/`title`/`alt` attributes.
fn collect_overlay_text(item: &Handle) -> Vec<String> {
    let mut values: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for class in OVERLAY_TEXT_CLASSES {
        let mut matches = Vec::new();
        collect_outer_matches(item, &|node| has_class(node, class), &mut matches, 0);
        for element in matches {
            let text = text_content(&element);
            push_unique(&mut values, &mut seen, text.trim());
        }
    }
    for element in query_all(item, &has_any_overlay_attr) {
        for name in ["aria-label", "title", "alt"] {
            if let Some(value) = attr(&element, name) {
                push_unique(&mut values, &mut seen, value.trim());
            }
        }
    }
    values
}

fn has_any_overlay_attr(node: &Handle) -> bool {
    attr(node, "aria-label").is_some()
        || attr(node, "title").is_some()
        || attr(node, "alt").is_some()
}

/// Push a trimmed non-empty value when not already present (JS Set order).
fn push_unique(
    values: &mut Vec<String>,
    seen: &mut std::collections::HashSet<String>,
    value: &str,
) {
    if value.is_empty() {
        return;
    }
    if seen.insert(value.to_string()) {
        values.push(value.to_string());
    }
}

// ---------------------------------------------------------------------------
// DOM helpers over markup5ever_rcdom
// ---------------------------------------------------------------------------

fn children_of(node: &Handle) -> Vec<Handle> {
    node.children.borrow().clone()
}

fn attr(node: &Handle, name: &str) -> Option<String> {
    if let NodeData::Element { attrs, .. } = &node.data {
        for attribute in attrs.borrow().iter() {
            if attribute.name.local.to_string().eq_ignore_ascii_case(name) {
                return Some(attribute.value.to_string());
            }
        }
    }
    None
}

fn has_class(node: &Handle, want: &str) -> bool {
    if let NodeData::Element { attrs, .. } = &node.data {
        for attribute in attrs.borrow().iter() {
            if attribute
                .name
                .local
                .to_string()
                .eq_ignore_ascii_case("class")
            {
                return attribute.value.split_whitespace().any(|c| c == want);
            }
        }
    }
    false
}

/// First class token starting with `prefix` (classList order).
fn class_token_starting_with(node: &Handle, prefix: &str) -> Option<String> {
    if let NodeData::Element { attrs, .. } = &node.data {
        for attribute in attrs.borrow().iter() {
            if attribute
                .name
                .local
                .to_string()
                .eq_ignore_ascii_case("class")
            {
                for token in attribute.value.split_whitespace() {
                    if token.starts_with(prefix) {
                        return Some(token.to_string());
                    }
                }
            }
        }
    }
    None
}

/// Deepest DOM level the walkers below descend to. html5ever builds any
/// nesting iteratively, so recursing per level let ~100k nested elements
/// in an untrusted page overflow the stack (an abort). Real pages are a
/// few dozen levels deep; html_to_markdown stops far sooner anyway.
const MAX_DOM_DEPTH: usize = 256;

/// Concatenated text of all text-node descendants (textContent).
fn text_content(node: &Handle) -> String {
    let mut out = String::new();
    collect_text(node, &mut out, 0);
    out
}

fn collect_text(node: &Handle, out: &mut String, depth: usize) {
    if depth > MAX_DOM_DEPTH {
        return;
    }
    match &node.data {
        NodeData::Text { contents } => out.push_str(&contents.borrow()),
        NodeData::Element { .. } | NodeData::Document => {
            for child in children_of(node) {
                collect_text(&child, out, depth + 1);
            }
        }
        _ => {}
    }
}

/// First element in document order matching `pred`.
fn query_first<F: Fn(&Handle) -> bool>(root: &Handle, pred: &F) -> Option<Handle> {
    query_first_at(root, pred, 0)
}

fn query_first_at<F: Fn(&Handle) -> bool>(root: &Handle, pred: &F, depth: usize) -> Option<Handle> {
    if depth > MAX_DOM_DEPTH {
        return None;
    }
    if pred(root) {
        return Some(root.clone());
    }
    for child in children_of(root) {
        if let Some(found) = query_first_at(&child, pred, depth + 1) {
            return Some(found);
        }
    }
    None
}

/// All elements in document order matching `pred` (querySelectorAll).
fn query_all<F: Fn(&Handle) -> bool>(root: &Handle, pred: &F) -> Vec<Handle> {
    let mut out = Vec::new();
    collect_matches(root, pred, &mut out, 0);
    out
}

fn collect_matches<F: Fn(&Handle) -> bool>(
    node: &Handle,
    pred: &F,
    out: &mut Vec<Handle>,
    depth: usize,
) {
    if depth > MAX_DOM_DEPTH {
        return;
    }
    if pred(node) {
        out.push(node.clone());
    }
    for child in children_of(node) {
        collect_matches(&child, pred, out, depth + 1);
    }
}

// ---------------------------------------------------------------------------
// Element serialization for the built entry document
// ---------------------------------------------------------------------------

/// Serialize an element and its subtree back to HTML (importNode + append).
fn serialize_into(node: &Handle, out: &mut String) {
    serialize_at(node, out, 0);
}

fn serialize_at(node: &Handle, out: &mut String, depth: usize) {
    if depth > MAX_DOM_DEPTH {
        return;
    }
    match &node.data {
        NodeData::Element { name, attrs, .. } => {
            let tag = name.local.to_string();
            out.push('<');
            out.push_str(&tag);
            for attribute in attrs.borrow().iter() {
                out.push(' ');
                out.push_str(attribute.name.local.as_ref());
                out.push_str("=\"");
                out.push_str(&escape_html_attr(&attribute.value));
                out.push('"');
            }
            out.push('>');
            if !is_void_element(&tag) {
                for child in children_of(node) {
                    serialize_at(&child, out, depth + 1);
                }
                out.push_str("</");
                out.push_str(&tag);
                out.push('>');
            }
        }
        NodeData::Text { contents } => out.push_str(&escape_html_text(&contents.borrow())),
        _ => {}
    }
}

/// HTML void elements (no end tag).
fn is_void_element(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Escape text content so the built document re-parses to the same tree.
fn escape_html_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

/// Escape a double-quoted attribute value.
fn escape_html_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}
