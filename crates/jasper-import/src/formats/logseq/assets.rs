//! Asset links: `(path)`-style markdown links into `assets/` become
//! wikilink embeds of the copied attachments (port of `assets.ts`).

use super::codescope::outside_markdown_code;
use crate::scan::ForwardFind;
use std::collections::HashSet;

/// An asset reference found in a note body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AssetRef {
    pub source_path: String,
    pub filename: String,
}

/// Where an asset should land; `None` preserves the source link.
pub(crate) type AssetTarget<'a> = &'a dyn Fn(&AssetRef) -> Option<String>;

/// One asset-style link match: an optional `!`, a label holding one
/// balanced bracket pair, a path holding one balanced paren pair, and
/// an optional `{:...}` suffix.
struct AssetMatch {
    start: usize,
    end: usize,
    bang: bool,
    label: String,
    path: String,
    dims_suffix: Option<String>,
}

/// The regex shape is
/// `(!?)\[([^[\]]*(?:\[[^\]]*\][^[\]]*)*)\]\(([^()]*(?:\([^()]*\)[^()]*)*)\)(\{:[^}]*\})?`.
/// Closer searches shared by every `find_asset_link` call over one
/// segment, so many unclosed `[` or `(` stay linear.
struct AssetScan {
    bracket: ForwardFind<'static>,
    paren: ForwardFind<'static>,
    label_stop: ForwardFind<'static>,
    path_stop: ForwardFind<'static>,
    /// Label-loop positions already known to end in no match. The loop is
    /// deterministic from any position, so a later attempt that walks
    /// into one fails too: without this, every `[` inside a long chain of
    /// `[..]` groups rewalked the chain to its end.
    dead: HashSet<usize>,
}

impl AssetScan {
    fn new() -> Self {
        Self {
            bracket: ForwardFind::new("]"),
            paren: ForwardFind::new(")"),
            label_stop: ForwardFind::any_byte(b"[]"),
            path_stop: ForwardFind::any_byte(b"()"),
            dead: HashSet::new(),
        }
    }
}

fn find_asset_link(text: &str, from: usize, scan: &mut AssetScan) -> Option<AssetMatch> {
    let bytes = text.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        // `(!?)\[` — the bang must sit immediately before the bracket.
        let (bang, bracket) = if bytes[i] == b'!' && bytes.get(i + 1) == Some(&b'[') {
            (true, i + 1)
        } else if bytes[i] == b'[' {
            (false, i)
        } else {
            i += 1;
            continue;
        };
        if let Some(mut m) = parse_asset_link(text, bracket, bang, scan) {
            m.start = i;
            return Some(m);
        }
        i += 1;
    }
    None
}

/// From the label's first byte: `(label end, path end)`, where the label
/// ends at its `]` and the path ends at its `)`. Every label-loop position
/// walked is pushed to `visited`.
fn match_after_label(
    text: &str,
    mut i: usize,
    scan: &mut AssetScan,
    visited: &mut Vec<usize>,
) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    // Label: runs without brackets, mixed with one-level `[...]` groups.
    loop {
        if scan.dead.contains(&i) {
            return None;
        }
        visited.push(i);
        i = scan.label_stop.find(text, i)?;
        if bytes[i] == b'[' {
            i = scan.bracket.find(text, i + 1)? + 1;
        } else {
            break;
        }
    }
    let label_end = i;
    // `\(`
    if bytes.get(label_end + 1) != Some(&b'(') {
        return None;
    }
    let mut j = label_end + 2;
    // Path: runs without parens, mixed with one-level `(...)` groups.
    loop {
        j = scan.path_stop.find(text, j)?;
        if bytes[j] == b')' {
            return Some((label_end, j));
        }
        j = scan.paren.find(text, j + 1)? + 1;
    }
}

fn parse_asset_link(
    text: &str,
    bracket: usize,
    bang: bool,
    scan: &mut AssetScan,
) -> Option<AssetMatch> {
    let mut visited = Vec::new();
    let found = match_after_label(text, bracket + 1, scan, &mut visited);
    if found.is_none() {
        scan.dead.extend(visited);
    }
    let (label_end, j) = found?;
    // Copied only on a match: copying per attempt was quadratic over many
    // `[` sharing one far `]`.
    let label = text[bracket + 1..label_end].to_string();
    let path = text[label_end + 2..j].to_string();
    let mut after = j + 1;
    // Optional `{:...}` dimension suffix.
    let mut dims_suffix = None;
    if text[after..].starts_with("{:") {
        if let Some(close) = text[after..].find('}') {
            dims_suffix = Some(text[after..=after + close].to_string());
            after += close + 1;
        }
    }
    Some(AssetMatch {
        start: 0,
        end: after,
        bang,
        label,
        path,
        dims_suffix,
    })
}

fn is_url(path: &str) -> bool {
    let trimmed = path.trim().to_lowercase();
    ["http:", "https:", "data:", "blob:"]
        .iter()
        .any(|scheme| trimmed.starts_with(scheme))
}

fn basename(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

fn dimension_display(suffix: &Option<String>) -> Option<String> {
    let suffix = suffix.as_ref()?;
    let width = find_dims_value(suffix, "width");
    let height = find_dims_value(suffix, "height");
    match (width, height) {
        (Some(w), Some(h)) => Some(format!("{w}x{h}")),
        (Some(w), None) => Some(w),
        (None, Some(h)) => Some(h),
        (None, None) => None,
    }
}

fn find_dims_value(suffix: &str, key: &str) -> Option<String> {
    // `:key\s+(\d+)`
    let needle = format!(":{key}");
    let mut search = 0usize;
    while let Some(found) = suffix[search..].find(&needle) {
        let at = search + found;
        let rest = &suffix[at + needle.len()..];
        let ws = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        if ws == 0 {
            search = at + needle.len();
            continue;
        }
        let rest = &rest[ws..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return Some(digits);
        }
        search = at + needle.len();
    }
    None
}

pub(crate) struct AssetConversion {
    pub content: String,
    pub assets: Vec<AssetRef>,
}

pub(crate) fn convert_asset_links(
    content: &str,
    target: Option<AssetTarget<'_>>,
) -> AssetConversion {
    let mut assets: Vec<AssetRef> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let rewritten = outside_markdown_code(content, &mut |segment| {
        let mut out = String::with_capacity(segment.len());
        let mut cursor = 0usize;
        let mut scan = AssetScan::new();
        while let Some(m) = find_asset_link(segment, cursor, &mut scan) {
            let start = m.start;
            let end = m.end;
            let whole = &segment[start..end];
            out.push_str(&segment[cursor..start]);

            if is_url(&m.path) || !m.path.contains("assets/") {
                out.push_str(whole);
                cursor = end;
                continue;
            }

            let asset = AssetRef {
                source_path: m.path.clone(),
                filename: basename(&m.path),
            };
            if !seen.contains(&m.path) {
                seen.insert(m.path.clone());
                assets.push(asset.clone());
            }
            let resolved = match target {
                Some(t) => t(&asset),
                None => Some(asset.filename.clone()),
            };
            match resolved {
                None => out.push_str(whole),
                Some(resolved) => {
                    if is_url(&resolved) {
                        out.push_str(if m.bang { "!" } else { "" });
                        out.push('[');
                        out.push_str(&m.label);
                        out.push_str("](");
                        out.push_str(&resolved);
                        out.push(')');
                        if let Some(dims) = &m.dims_suffix {
                            out.push_str(dims);
                        }
                    } else {
                        let embed = if m.bang { "!" } else { "" };
                        match dimension_display(&m.dims_suffix) {
                            Some(dims) => out.push_str(&format!("{embed}[[{resolved}|{dims}]]")),
                            None => out.push_str(&format!("{embed}[[{resolved}]]")),
                        }
                    }
                }
            }
            cursor = end;
        }
        out.push_str(&segment[cursor..]);
        out
    });

    AssetConversion {
        content: rewritten,
        assets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(content: &str) -> (String, Vec<AssetRef>) {
        let result = convert_asset_links(content, None);
        (result.content, result.assets)
    }

    #[test]
    fn rewrites_basic_asset_images() {
        let (content, assets) = convert("![alt](../assets/image.png)");
        assert_eq!(content, "![[image.png]]");
        assert_eq!(
            assets,
            vec![AssetRef {
                source_path: "../assets/image.png".to_string(),
                filename: "image.png".to_string(),
            }]
        );
    }

    #[test]
    fn matches_assets_without_leading_dotdot() {
        let (content, _) = convert("![](assets/image.png)");
        assert_eq!(content, "![[image.png]]");
    }

    #[test]
    fn keeps_urls_and_non_asset_paths() {
        let (content, assets) = convert("![x](https://example.com/a.png) ![y](other/b.png)");
        assert_eq!(content, "![x](https://example.com/a.png) ![y](other/b.png)");
        assert!(assets.is_empty());
    }

    #[test]
    fn dimensions_survive() {
        let (content, _) = convert("![diagram](../assets/diagram.png){:height 400, :width 600}");
        assert_eq!(content, "![[diagram.png|600x400]]");
        let (content, _) = convert("![](../assets/d.png){:width 50}");
        assert_eq!(content, "![[d.png|50]]");
    }

    #[test]
    fn custom_target_used() {
        let result = convert_asset_links(
            "![x](../assets/a.png)",
            Some(&|asset: &AssetRef| Some(format!("Media/{}", asset.filename))),
        );
        assert_eq!(result.content, "![[Media/a.png]]");
    }

    #[test]
    fn null_target_keeps_source_link() {
        let result = convert_asset_links("![x](../assets/a.png)", Some(&|_| None));
        assert_eq!(result.content, "![x](../assets/a.png)");
        assert_eq!(result.assets.len(), 1);
    }

    #[test]
    fn asset_paths_with_parens() {
        let (content, assets) = convert("![x](../assets/file (1).png)");
        assert_eq!(content, "![[file (1).png]]");
        assert_eq!(assets[0].filename, "file (1).png");
    }

    #[test]
    fn code_spans_protected() {
        let (content, assets) = convert("`![x](../assets/a.png)`");
        assert_eq!(content, "`![x](../assets/a.png)`");
        assert!(assets.is_empty());
    }

    #[test]
    fn web_links_with_an_assets_path_are_not_graph_files() {
        for link in [
            "![logo](http://example.com/assets/logo.png)",
            "![logo](HTTP://example.com/assets/logo.png)",
            "![logo](https://example.com/assets/logo.png)",
        ] {
            let result = convert_asset_links(link, Some(&|_: &AssetRef| Some("x.png".into())));
            assert_eq!(result.content, link);
            assert!(result.assets.is_empty(), "{link}");
        }
    }
}
