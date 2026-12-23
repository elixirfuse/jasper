//! Markdown frontmatter, wikilink rewriting, HTML rendering, ENML, and MD5 helpers.

use crate::options::{FrontmatterMode, WikilinkMode};
use crate::reader::VaultFileEntry;
use jasper_core::scanner::{scan, split_alias, Span};
use std::collections::{BTreeMap, BTreeSet};

/// Parsed note metadata extracted from YAML frontmatter and inline tags.
#[derive(Debug, Clone, Default)]
pub struct ParsedNote<'a> {
    pub frontmatter_raw: &'a str,
    pub body: &'a str,
    pub properties: BTreeMap<String, serde_json::Value>,
    pub tags: Vec<String>,
}

/// Split optional leading YAML frontmatter (`---` ... `---`) from the body.
pub fn split_frontmatter(raw: &str) -> (&str, &str) {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let after_open = if let Some(r) = text.strip_prefix("---\r\n") {
        r
    } else if let Some(r) = text.strip_prefix("---\n") {
        r
    } else {
        return ("", raw);
    };

    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed == "---" || trimmed == "..." {
            let fm_end = (text.len() - after_open.len()) + offset + line.len();
            return (&text[..fm_end], &text[fm_end..]);
        }
        offset += line.len();
    }
    ("", raw)
}

/// Parse simple `key: value` and `- item` list properties from a YAML frontmatter block.
/// Bounded to 256 KiB and 512 properties to stay resilient on hostile vaults.
pub fn parse_frontmatter_properties(fm_raw: &str) -> BTreeMap<String, serde_json::Value> {
    let mut props = BTreeMap::new();
    if fm_raw.is_empty() || fm_raw.len() > 256 * 1024 {
        return props;
    }
    let mut lines = fm_raw.lines().peekable();
    let _ = lines.next(); // opening ---
    let mut current_list_key: Option<String> = None;

    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            break;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(item) = trimmed.strip_prefix("- ") {
            if let Some(key) = &current_list_key {
                let entry = props
                    .entry(key.clone())
                    .or_insert_with(|| serde_json::Value::Array(Vec::new()));
                if let serde_json::Value::Array(arr) = entry {
                    arr.push(parse_scalar(item.trim()));
                }
            }
            continue;
        }
        current_list_key = None;
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = unquote(k.trim()).to_string();
            if key.is_empty() || props.len() >= 512 {
                continue;
            }
            let val_str = v.trim();
            if val_str.is_empty() {
                // Might be followed by YAML list items (`- ...`).
                if lines
                    .peek()
                    .is_some_and(|next| next.trim_start().starts_with("- "))
                {
                    props.insert(key.clone(), serde_json::Value::Array(Vec::new()));
                    current_list_key = Some(key);
                } else {
                    props.insert(key, serde_json::Value::String(String::new()));
                }
            } else if val_str.starts_with('[') && val_str.ends_with(']') {
                let inner = &val_str[1..val_str.len() - 1];
                let arr = inner
                    .split(',')
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(parse_scalar)
                    .collect();
                props.insert(key, serde_json::Value::Array(arr));
            } else {
                props.insert(key, parse_scalar(val_str));
            }
        }
    }
    props
}

fn unquote(s: &str) -> &str {
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn parse_scalar(s: &str) -> serde_json::Value {
    let u = unquote(s);
    if u == s {
        if s == "true" {
            return serde_json::Value::Bool(true);
        }
        if s == "false" {
            return serde_json::Value::Bool(false);
        }
        if let Ok(n) = s.parse::<i64>() {
            return serde_json::Value::Number(n.into());
        }
    }
    serde_json::Value::String(u.to_string())
}

/// Extract frontmatter properties + deduplicated tags (frontmatter + inline).
pub fn parse_note(raw: &str) -> ParsedNote<'_> {
    let (fm_raw, body) = split_frontmatter(raw);
    let properties = parse_frontmatter_properties(fm_raw);
    let mut tag_set = BTreeSet::new();

    if let Some(val) = properties.get("tags").or_else(|| properties.get("tag")) {
        match val {
            serde_json::Value::Array(items) => {
                for item in items {
                    if let Some(s) = item.as_str() {
                        let t = s.trim().trim_start_matches('#');
                        if !t.is_empty() {
                            tag_set.insert(t.to_string());
                        }
                    }
                }
            }
            serde_json::Value::String(s) => {
                for part in s.split(|c: char| c == ',' || c.is_whitespace()) {
                    let t = part.trim().trim_start_matches('#');
                    if !t.is_empty() {
                        tag_set.insert(t.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    scan(body, |span| {
        if let Span::Tag { name, .. } = span {
            tag_set.insert(name.to_string());
        }
    });

    ParsedNote {
        frontmatter_raw: fm_raw,
        body,
        properties,
        tags: tag_set.into_iter().collect(),
    }
}

/// Lookup index of vault files for resolving wikilinks and embeds.
pub struct VaultIndex {
    files: Vec<String>,
    lower_map: BTreeMap<String, String>,
}

impl VaultIndex {
    pub fn from_entries(entries: &[VaultFileEntry]) -> Self {
        let mut files = Vec::with_capacity(entries.len());
        let mut lower_map = BTreeMap::new();
        for e in entries {
            files.push(e.rel_path.clone());
            lower_map.insert(e.rel_path.to_ascii_lowercase(), e.rel_path.clone());
        }
        Self { files, lower_map }
    }

    /// Resolve a wikilink or embed target (without `#heading` or `|alias`).
    pub fn resolve(&self, target: &str, from_note: &str) -> Option<String> {
        let clean = target.trim().trim_start_matches('/');
        if clean.is_empty() {
            return None;
        }
        let lower = clean.to_ascii_lowercase();
        let mut candidates = vec![lower.clone()];
        if !lower.ends_with(".md") {
            candidates.push(format!("{lower}.md"));
        }
        if let Some(dir) = from_note.rsplit_once('/').map(|(d, _)| d) {
            let dir_l = dir.to_ascii_lowercase();
            candidates.insert(0, format!("{dir_l}/{lower}.md"));
            candidates.insert(0, format!("{dir_l}/{lower}"));
        }
        for c in &candidates {
            if let Some(hit) = self.lower_map.get(c) {
                return Some(hit.clone());
            }
        }
        // Fallback: match by basename or stem (shortest path wins).
        let mut best: Option<&String> = None;
        for f in &self.files {
            let fl = f.to_ascii_lowercase();
            let base = fl.rsplit('/').next().unwrap_or(&fl);
            let stem = base.strip_suffix(".md").unwrap_or(base);
            if (base == lower || stem == lower) && best.is_none_or(|b| f.len() < b.len()) {
                best = Some(f);
            }
        }
        best.cloned()
    }
}

/// Result of converting a vault note for export.
pub struct RewrittenMarkdown {
    pub markdown: String,
    /// Referenced non-markdown attachment vault paths, paired with the target
    /// filename/path used in the output.
    pub attachments: Vec<String>,
    pub outgoing_links: Vec<String>,
}

/// Compute a POSIX relative path from directory `from_dir` to `to_path`.
pub fn relative_posix_path(from_dir: &str, to_path: &str) -> String {
    let from_parts: Vec<&str> = from_dir.split('/').filter(|s| !s.is_empty()).collect();
    let to_parts: Vec<&str> = to_path.split('/').filter(|s| !s.is_empty()).collect();
    let mut common = 0usize;
    while common < from_parts.len()
        && common < to_parts.len()
        && from_parts[common] == to_parts[common]
    {
        common += 1;
    }
    let mut out = vec![".."; from_parts.len().saturating_sub(common)];
    for &part in &to_parts[common..] {
        out.push(part);
    }
    if out.is_empty() {
        to_path.to_string()
    } else {
        out.join("/")
    }
}

pub fn percent_encode_href(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// Convert `raw` note text according to `wikilink_mode`, `frontmatter_mode`,
/// and a closure mapping resolved vault paths to exported relative paths.
#[allow(clippy::too_many_arguments)]
pub fn rewrite_note_markdown(
    raw: &str,
    source_note_rel: &str,
    note_out_rel: &str,
    index: &VaultIndex,
    wikilink_mode: WikilinkMode,
    frontmatter_mode: FrontmatterMode,
    title_as_h1: Option<&str>,
    map_target_out: &mut dyn FnMut(&str, bool) -> String,
) -> RewrittenMarkdown {
    let (fm_raw, body) = split_frontmatter(raw);
    let mut attachments = BTreeSet::new();
    let mut outgoing_links = BTreeSet::new();

    let note_dir = note_out_rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");

    let mut rewritten_body = String::with_capacity(body.len() + 64);
    if let Some(title) = title_as_h1 {
        let trimmed = body.trim_start();
        if !trimmed.starts_with("# ") {
            rewritten_body.push_str("# ");
            rewritten_body.push_str(title);
            rewritten_body.push_str("\n\n");
        }
    }

    let mut last = 0usize;
    scan(body, |span| {
        let Span::Link(link) = span else {
            return;
        };
        rewritten_body.push_str(&body[last..link.range.start]);
        last = link.range.end;

        let (target_and_heading, alias) = split_alias(link.inner);
        let (target_and_heading, alias) = (target_and_heading.trim(), alias.map(str::trim));
        let (target, heading) = if index.resolve(target_and_heading, source_note_rel).is_some() {
            (target_and_heading, None)
        } else {
            match target_and_heading.split_once('#') {
                Some((t, h)) => (t.trim(), Some(h.trim())),
                None => (target_and_heading, None),
            }
        };

        let resolved = index.resolve(target, source_note_rel);
        let is_attachment = resolved
            .as_ref()
            .is_some_and(|r| !r.to_ascii_lowercase().ends_with(".md"));
        if let Some(ref res_path) = resolved {
            if is_attachment {
                attachments.insert(res_path.clone());
            } else {
                outgoing_links.insert(res_path.clone());
            }
        }

        if wikilink_mode == WikilinkMode::KeepWikilinks {
            rewritten_body.push_str(&body[link.range.clone()]);
            return;
        }

        let display = alias.filter(|a| !a.is_empty()).unwrap_or_else(|| {
            let tail = target.rsplit('/').next().unwrap_or(target);
            if tail.is_empty() {
                heading.unwrap_or("")
            } else {
                tail
            }
        });

        if link.is_embed && is_attachment {
            if let Some(res_path) = resolved {
                let target_out = map_target_out(&res_path, true);
                let rel = relative_posix_path(note_dir, &target_out);
                let alt = alias.unwrap_or("");
                rewritten_body.push_str(&format!("![{alt}]({})", percent_encode_href(&rel)));
                return;
            }
        }

        if wikilink_mode == WikilinkMode::PlainText {
            rewritten_body.push_str(display);
            return;
        }

        let (dest_path, dest_fragment) = if let Some(res_path) = resolved {
            let target_out = map_target_out(&res_path, is_attachment);
            let rel = relative_posix_path(note_dir, &target_out);
            (
                rel,
                heading
                    .filter(|h| !h.is_empty())
                    .map(|h| h.to_ascii_lowercase().replace(' ', "-")),
            )
        } else if !target.is_empty() {
            let fallback = if target.ends_with(".md") {
                target.to_string()
            } else {
                format!("{target}.md")
            };
            (
                fallback,
                heading
                    .filter(|h| !h.is_empty())
                    .map(|h| h.to_ascii_lowercase().replace(' ', "-")),
            )
        } else if let Some(h) = heading.filter(|h| !h.is_empty()) {
            (
                String::new(),
                Some(h.to_ascii_lowercase().replace(' ', "-")),
            )
        } else {
            (String::new(), None)
        };

        let mut encoded_href = percent_encode_href(&dest_path);
        if let Some(slug) = dest_fragment {
            encoded_href.push('#');
            encoded_href.push_str(&percent_encode_href(&slug));
        }

        let prefix = if link.is_embed { "!" } else { "" };
        rewritten_body.push_str(&format!("{prefix}[{display}]({encoded_href})"));
    });
    rewritten_body.push_str(&body[last..]);

    let markdown = match frontmatter_mode {
        FrontmatterMode::Keep if !fm_raw.is_empty() => format!("{fm_raw}{rewritten_body}"),
        _ => rewritten_body,
    };

    RewrittenMarkdown {
        markdown,
        attachments: attachments.into_iter().collect(),
        outgoing_links: outgoing_links.into_iter().collect(),
    }
}

/// Escape text for safe inclusion inside HTML or XML text/attributes.
pub fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Neutralize dangerous URL schemes (`javascript:`, `vbscript:`, `data:`, etc.)
/// while keeping safe protocols (`http`, `https`, `mailto`, `tel`) and relative/fragment URLs.
fn sanitize_html_url(url: &str, is_image: bool) -> Option<&'static str> {
    let trimmed: String = url
        .chars()
        .filter(|c| !c.is_ascii_control())
        .collect::<String>();
    let trimmed = trimmed.trim();
    let delim = trimmed.find([':', '/', '?', '#']);
    let has_scheme = matches!(delim.map(|i| trimmed.as_bytes()[i]), Some(b':'));
    if !has_scheme {
        return None;
    }
    let scheme = &trimmed[..delim.unwrap()];
    if scheme.eq_ignore_ascii_case("http")
        || scheme.eq_ignore_ascii_case("https")
        || scheme.eq_ignore_ascii_case("mailto")
        || scheme.eq_ignore_ascii_case("tel")
    {
        return None;
    }
    Some(if is_image { "" } else { "#" })
}

/// Render Markdown body to HTML fragment, escaping raw HTML blocks/inline HTML
/// and neutralizing dangerous URL schemes so untrusted vault content cannot
/// inject scripts into exported `.html` files.
pub fn render_markdown_to_html_fragment(markdown_body: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser, Tag};
    let opts = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;
    let parser = Parser::new_ext(markdown_body, opts).map(|event| match event {
        Event::Html(html) | Event::InlineHtml(html) => Event::Text(html),
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => {
            let safe_url = match sanitize_html_url(dest_url.as_ref(), false) {
                Some(replacement) => replacement.into(),
                None => dest_url,
            };
            Event::Start(Tag::Link {
                link_type,
                dest_url: safe_url,
                title,
                id,
            })
        }
        Event::Start(Tag::Image {
            link_type,
            dest_url,
            title,
            id,
        }) => {
            let safe_url = match sanitize_html_url(dest_url.as_ref(), true) {
                Some(replacement) => replacement.into(),
                None => dest_url,
            };
            Event::Start(Tag::Image {
                link_type,
                dest_url: safe_url,
                title,
                id,
            })
        }
        other => other,
    });
    let mut html_out = String::with_capacity(markdown_body.len() + 64);
    pulldown_cmark::html::push_html(&mut html_out, parser);
    html_out
}

/// Wrap an HTML fragment in a self-contained HTML5 document with clean styling.
pub fn wrap_html_document(title: &str, body_html: &str, nav_back: Option<&str>) -> String {
    let nav = nav_back
        .map(|href| {
            format!(
                "<nav class=\"jasper-nav\"><a href=\"{}\">&larr; Index</a></nav>",
                escape_xml(href)
            )
        })
        .unwrap_or_default();
    format!(
        "<!DOCTYPE html>\n\
         <html lang=\"en\">\n\
         <head>\n\
         <meta charset=\"UTF-8\" />\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\" />\n\
         <title>{}</title>\n\
         <style>\n\
         :root{{color-scheme:light dark;--bg:#ffffff;--fg:#1f2328;--muted:#656d76;--border:#d0d7de;--code:#f6f8fa;--accent:#0969da;}}\n\
         @media(prefers-color-scheme:dark){{:root{{--bg:#0d1117;--fg:#e6edf3;--muted:#8b949e;--border:#30363d;--code:#161b22;--accent:#58a6ff;}}}}\n\
         *{{box-sizing:border-box;}}body{{margin:0;padding:2.5rem 1.25rem;background:var(--bg);color:var(--fg);font:16px/1.65 -apple-system,BlinkMacSystemFont,\"Segoe UI\",Roboto,sans-serif;}}\n\
         main{{max-width:48rem;margin:0 auto;}}h1,h2,h3,h4{{line-height:1.25;margin-top:1.7em;}}h1{{margin-top:0;}}\n\
         a{{color:var(--accent);}}img{{max-width:100%;height:auto;border-radius:6px;}}\n\
         pre,code{{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;background:var(--code);}}\n\
         code{{padding:0.15em 0.35em;border-radius:4px;font-size:0.9em;}}pre{{padding:1rem;border-radius:8px;overflow-x:auto;border:1px solid var(--border);}}pre code{{padding:0;background:transparent;}}\n\
         blockquote{{margin:1em 0;padding:0.25em 1em;border-left:4px solid var(--border);color:var(--muted);}}\n\
         table{{border-collapse:collapse;width:100%;margin:1em 0;}}th,td{{border:1px solid var(--border);padding:0.5rem 0.75rem;text-align:left;}}\n\
         .jasper-nav{{margin-bottom:1.5rem;font-size:0.9rem;}}\n\
         @media print{{body{{background:#fff;color:#000;padding:0;}}a{{color:#000;}}.jasper-nav{{display:none;}}}}\n\
         </style>\n\
         </head>\n\
         <body><main>{nav}<article>{body_html}</article></main></body>\n\
         </html>\n",
        escape_xml(title)
    )
}

/// RFC 1321 MD5 lowercase hex digest (used by Evernote ENEX `<en-media hash>`).
pub fn md5_hex(bytes: &[u8]) -> String {
    let mut state: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    let padded_len = ((bytes.len() + 8) / 64 + 1) * 64;
    let mut padded = vec![0u8; padded_len];
    padded[..bytes.len()].copy_from_slice(bytes);
    padded[bytes.len()] = 0x80;
    padded[padded_len - 8..padded_len - 4].copy_from_slice(&(bit_len as u32).to_le_bytes());
    padded[padded_len - 4..].copy_from_slice(&((bit_len >> 32) as u32).to_le_bytes());

    const SHIFTS: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const SINES: [u32; 64] = [
        0xd76a_a478,
        0xe8c7_b756,
        0x2420_70db,
        0xc1bd_ceee,
        0xf57c_0faf,
        0x4787_c62a,
        0xa830_4613,
        0xfd46_9501,
        0x6980_98d8,
        0x8b44_f7af,
        0xffff_5bb1,
        0x895c_d7be,
        0x6b90_1122,
        0xfd98_7193,
        0xa679_438e,
        0x49b4_0821,
        0xf61e_2562,
        0xc040_b340,
        0x265e_5a51,
        0xe9b6_c7aa,
        0xd62f_105d,
        0x0244_1453,
        0xd8a1_e681,
        0xe7d3_fbc8,
        0x21e1_cde6,
        0xc337_07d6,
        0xf4d5_0d87,
        0x455a_14ed,
        0xa9e3_e905,
        0xfcef_a3f8,
        0x676f_02d9,
        0x8d2a_4c8a,
        0xfffa_3942,
        0x8771_f681,
        0x6d9d_6122,
        0xfde5_380c,
        0xa4be_ea44,
        0x4bde_cfa9,
        0xf6bb_4b60,
        0xbebf_bc70,
        0x289b_7ec6,
        0xeaa1_27fa,
        0xd4ef_3085,
        0x0488_1d05,
        0xd9d4_d039,
        0xe6db_99e5,
        0x1fa2_7cf8,
        0xc4ac_5665,
        0xf429_2244,
        0x432a_ff97,
        0xab94_23a7,
        0xfc93_a039,
        0x655b_59c3,
        0x8f0c_cc92,
        0xffef_f47d,
        0x8584_5dd1,
        0x6fa8_7e4f,
        0xfe2c_e6e0,
        0xa301_4314,
        0x4e08_11a1,
        0xf753_7e82,
        0xbd3a_f235,
        0x2ad7_d2bb,
        0xeb86_d391,
    ];

    for chunk in padded.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            *w = u32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(SINES[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(SHIFTS[i]));
            a = temp;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }

    format!(
        "{:08x}{:08x}{:08x}{:08x}",
        state[0].swap_bytes(),
        state[1].swap_bytes(),
        state[2].swap_bytes(),
        state[3].swap_bytes()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::VaultFileEntry;

    #[test]
    fn html_renderer_neutralizes_dangerous_url_schemes() {
        let md = "[xss](javascript:alert(1)) \
                  [vb](VbScRiPt:msgbox(1)) \
                  [data](data:text/html,<script>alert(1)</script>) \
                  ![img](javascript:alert(2)) \
                  [ok](https://example.com) \
                  [mail](mailto:hi@example.com) \
                  [anchor](#sec) \
                  ![local](__jasper_inline/pic.png)";
        let html = render_markdown_to_html_fragment(md);
        assert!(!html.to_ascii_lowercase().contains("javascript:"));
        assert!(!html.to_ascii_lowercase().contains("vbscript:"));
        assert!(!html.to_ascii_lowercase().contains("data:text/html"));
        assert!(html.contains("href=\"https://example.com\""));
        assert!(html.contains("href=\"mailto:hi@example.com\""));
        assert!(html.contains("href=\"#sec\""));
        assert!(html.contains("src=\"__jasper_inline/pic.png\""));
    }

    #[test]
    fn an_aliased_link_in_a_table_is_resolved() {
        let entry = |rel: &str| VaultFileEntry {
            rel_path: rel.into(),
            is_markdown: true,
            size: 10,
            modified_ms: None,
            created_ms: None,
        };
        let out = rewrite_note_markdown(
            "| a |\n| - |\n| [[Beta\\|Al]] |\n",
            "A.md",
            "A.md",
            &VaultIndex::from_entries(&[entry("A.md"), entry("Beta.md")]),
            WikilinkMode::StandardMarkdown,
            FrontmatterMode::Keep,
            None,
            &mut |rel, _| rel.to_string(),
        );
        assert!(
            out.markdown.contains("| [Al](Beta.md) |"),
            "{}",
            out.markdown
        );
    }

    #[test]
    fn heading_wikilinks_keep_literal_hash_fragment() {
        let entries = vec![
            VaultFileEntry {
                rel_path: "A.md".into(),
                is_markdown: true,
                size: 10,
                modified_ms: None,
                created_ms: None,
            },
            VaultFileEntry {
                rel_path: "My Note.md".into(),
                is_markdown: true,
                size: 10,
                modified_ms: None,
                created_ms: None,
            },
        ];
        let idx = VaultIndex::from_entries(&entries);
        let rewritten = rewrite_note_markdown(
            "See [[My Note#Sub Heading]] and [[#Local Sec]].",
            "A.md",
            "A.md",
            &idx,
            WikilinkMode::StandardMarkdown,
            FrontmatterMode::Keep,
            None,
            &mut |rel, _| rel.to_string(),
        );
        assert!(rewritten
            .markdown
            .contains("[My Note](My%20Note.md#sub-heading)"));
        assert!(rewritten.markdown.contains("[Local Sec](#local-sec)"));
    }
}
