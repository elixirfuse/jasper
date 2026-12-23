//! Markdown frontmatter, link rewriting, HTML document, and MD5 helpers.

use crate::html_render::is_image_path;
use crate::md_links::inline_links;
use crate::options::{FrontmatterMode, WikilinkMode};
use crate::reader::VaultFileEntry;
use jasper_core::link_resolver::LinkIndex;
use jasper_core::scanner::{scan, split_alias, Span};
use jasper_core::unicode_fold::to_nfc;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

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

/// The frontmatter `title` as text, also when it reads as a number or boolean.
pub fn frontmatter_title(properties: &BTreeMap<String, serde_json::Value>) -> Option<String> {
    let title = match properties.get("title")? {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        _ => return None,
    };
    (!title.trim().is_empty()).then_some(title)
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

/// Lookup index of vault files. Wikilinks resolve through the app's own
/// [`LinkIndex`], so an exported link leads to the note the app opens.
pub struct VaultIndex<'a> {
    links: LinkIndex<'a>,
    by_path: HashMap<String, &'a str>,
    /// Paths and names holding `#` or `^`, which [`LinkIndex`] reads as the
    /// start of a heading or block. The file closest to the root wins.
    marked: HashMap<String, &'a str>,
}

/// The folding [`LinkIndex`] compares with.
fn fold(s: &str) -> String {
    to_nfc(&s.to_lowercase())
}

fn without_md(folded: &str) -> &str {
    folded.strip_suffix(".md").unwrap_or(folded)
}

impl<'a> VaultIndex<'a> {
    pub fn from_entries(entries: &'a [VaultFileEntry]) -> Self {
        let mut by_path = HashMap::with_capacity(entries.len());
        let mut marked_paths = Vec::new();
        for e in entries {
            let path = e.rel_path.as_str();
            by_path.entry(fold(path)).or_insert(path);
            if path.contains(['#', '^']) {
                marked_paths.push(path);
            }
        }
        marked_paths.sort_by_key(|p| (p.matches('/').count(), *p));
        let mut marked = HashMap::new();
        for path in &marked_paths {
            let folded = fold(path);
            marked
                .entry(without_md(&folded).to_string())
                .or_insert(*path);
            marked.entry(folded).or_insert(*path);
        }
        for path in &marked_paths {
            let name = fold(path.rsplit('/').next().unwrap_or(path));
            marked.entry(without_md(&name).to_string()).or_insert(*path);
            marked.entry(name).or_insert(*path);
        }
        Self {
            links: LinkIndex::new(entries),
            by_path,
            marked,
        }
    }

    /// A file whose own name holds the `#` or `^` in `text`.
    fn resolve_marked(&self, text: &str) -> Option<String> {
        if self.marked.is_empty() || !text.contains(['#', '^']) {
            return None;
        }
        let key = fold(text.trim().trim_start_matches('/'));
        self.marked.get(&key).map(|p| p.to_string())
    }

    /// Resolve a wikilink or embed target (without `#heading` or `|alias`).
    pub fn resolve(&self, target: &str, from_note: &str) -> Option<String> {
        let clean = target.trim();
        if clean.starts_with("./") || clean.starts_with("../") {
            return self.resolve_in_folder(clean, from_note);
        }
        let clean = clean.trim_start_matches('/');
        if clean.is_empty() {
            return None;
        }
        self.resolve_marked(clean)
            .or_else(|| self.links.resolve(clean))
    }

    /// Resolve the path of a Markdown link: relative to the note's folder, then
    /// like a wikilink, for the root-relative and shortest-path forms.
    pub fn resolve_path(&self, path: &str, from_note: &str) -> Option<String> {
        self.resolve_in_folder(path, from_note)
            .or_else(|| self.resolve(path, from_note))
    }

    fn resolve_in_folder(&self, path: &str, from_note: &str) -> Option<String> {
        let joined = fold(&join_relative(parent_dir(from_note), path)?);
        self.by_path
            .get(&joined)
            .or_else(|| self.by_path.get(&format!("{joined}.md")))
            .map(|p| p.to_string())
    }
}

fn parent_dir(path: &str) -> &str {
    path.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

/// Join `path` onto `dir`, resolving `.` and `..`. A leading `/` starts at the
/// vault root. `None` when it leaves the vault.
fn join_relative(dir: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = if path.starts_with('/') {
        Vec::new()
    } else {
        dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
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

/// Decode `%XX`. Invalid escapes stay as they are, and so does the whole input
/// when the result is not UTF-8.
pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |at: usize| {
            bytes
                .get(at)
                .and_then(|b| (*b as char).to_digit(16))
                .map(|d| d as u8)
        };
        if let (b'%', Some(hi), Some(lo)) = (bytes[i], hex(i + 1), hex(i + 2)) {
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

/// The `#fragment` of a heading: written into links here, and as the heading's
/// id by the HTML renderer.
pub fn heading_slug(heading: &str) -> String {
    heading.trim().to_ascii_lowercase().replace(' ', "-")
}

fn is_note_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".md")
}

/// Split the target of a Markdown link into its decoded path and raw fragment.
/// `None` for anything but a path in the vault: URLs, `//host`, `#heading`.
fn local_target(url: &str) -> Option<(String, Option<&str>)> {
    let (path, fragment) = match url.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (url, None),
    };
    let scheme_end = path.find([':', '/', '?']);
    if path.trim().is_empty()
        || path.starts_with("//")
        || scheme_end.is_some_and(|i| path.as_bytes()[i] == b':')
    {
        return None;
    }
    Some((percent_decode(path), fragment))
}

/// Convert `raw` note text according to `wikilink_mode` and `frontmatter_mode`.
///
/// `map_target_out` gets a resolved vault path and whether it is an attachment,
/// and returns the path in the export, or `None` when the export does not hold
/// the file: the link then becomes plain text. Inline Markdown links to vault
/// files are pointed at the same place; every other target stays as written.
#[allow(clippy::too_many_arguments)]
pub fn rewrite_note_markdown(
    raw: &str,
    source_note_rel: &str,
    note_out_rel: &str,
    index: &VaultIndex,
    wikilink_mode: WikilinkMode,
    frontmatter_mode: FrontmatterMode,
    title_as_h1: Option<&str>,
    map_target_out: &mut dyn FnMut(&str, bool) -> Option<String>,
) -> RewrittenMarkdown {
    let (fm_raw, body) = split_frontmatter(raw);
    let mut attachments = BTreeSet::new();
    let mut outgoing_links = BTreeSet::new();

    let note_dir = parent_dir(note_out_rel);

    let mut rewritten_body = String::with_capacity(body.len() + 64);
    if let Some(title) = title_as_h1 {
        let trimmed = body.trim_start();
        if !trimmed.starts_with("# ") {
            rewritten_body.push_str("# ");
            rewritten_body.push_str(title);
            rewritten_body.push_str("\n\n");
        }
    }

    // Replacements never overlap, so they can be applied in source order.
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut wikilinks: Vec<Range<usize>> = Vec::new();
    scan(body, |span| {
        let Span::Link(link) = span else {
            return;
        };
        wikilinks.push(link.range.clone());

        let (target_and_heading, alias) = split_alias(link.inner);
        let (target_and_heading, alias) = (target_and_heading.trim(), alias.map(str::trim));
        let (target, heading) = if index.resolve_marked(target_and_heading).is_some() {
            (target_and_heading, None)
        } else {
            match target_and_heading.split_once('#') {
                Some((t, h)) => (t.trim(), Some(h.trim())),
                None => (target_and_heading, None),
            }
        };
        let heading = heading.filter(|h| !h.is_empty());

        let resolved = index.resolve(target, source_note_rel);
        let is_attachment = resolved.as_ref().is_some_and(|r| !is_note_path(r));
        if let Some(ref res_path) = resolved {
            if is_attachment {
                attachments.insert(res_path.clone());
            } else {
                outgoing_links.insert(res_path.clone());
            }
        }

        if wikilink_mode == WikilinkMode::KeepWikilinks {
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

        let shows_file = link.is_embed && is_attachment;
        if wikilink_mode == WikilinkMode::PlainText && !shows_file {
            edits.push((link.range, display.to_string()));
            return;
        }

        // Only a picture can stand behind `!`: `![Note](Note.md)` is a broken one.
        let mut prefix = "";
        let dest_path = if let Some(res_path) = resolved {
            let Some(target_out) = map_target_out(&res_path, is_attachment) else {
                edits.push((link.range, display.to_string()));
                return;
            };
            let rel = relative_posix_path(note_dir, &target_out);
            if shows_file {
                let alt = alias.unwrap_or("");
                edits.push((
                    link.range,
                    format!("![{alt}]({})", percent_encode_href(&rel)),
                ));
                return;
            }
            rel
        } else if target.is_empty() || target.ends_with(".md") {
            target.to_string()
        } else if link.is_embed && is_image_path(target) {
            prefix = "!";
            target.to_string()
        } else {
            format!("{target}.md")
        };

        let mut encoded_href = percent_encode_href(&dest_path);
        if let Some(h) = heading {
            encoded_href.push('#');
            encoded_href.push_str(&percent_encode_href(&heading_slug(h)));
        }
        edits.push((link.range, format!("{prefix}[{display}]({encoded_href})")));
    });

    for link in inline_links(body) {
        // `[[..]]` belongs to the scanner; around a Markdown link it is not one.
        let first = wikilinks.partition_point(|w| w.end <= link.range.start);
        let clash = wikilinks[first..]
            .iter()
            .take_while(|w| w.start < link.range.end)
            .any(|w| w.start < link.text.start || w.end > link.text.end);
        if clash {
            continue;
        }
        let Some((path, fragment)) = local_target(&link.url) else {
            continue;
        };
        let Some(res_path) = index.resolve_path(&path, source_note_rel) else {
            continue;
        };
        let is_attachment = !is_note_path(&res_path);
        if is_attachment {
            attachments.insert(res_path.clone());
        } else {
            outgoing_links.insert(res_path.clone());
        }
        // The kept mode moves no attachment, so links of an unmoved note hold.
        if wikilink_mode == WikilinkMode::KeepWikilinks && note_out_rel == source_note_rel {
            continue;
        }

        let name = res_path.rsplit('/').next().unwrap_or(&res_path);
        // Shown when the link would be left without any text.
        let label = if link.text.is_empty() {
            name.strip_suffix(".md").unwrap_or(name)
        } else {
            ""
        };
        let Some(target_out) = map_target_out(&res_path, is_attachment) else {
            edits.push((link.range.start..link.text.start, String::new()));
            edits.push((link.text.end..link.range.end, label.to_string()));
            continue;
        };
        if link.is_image && !is_attachment {
            edits.push((link.range.start..link.text.start, format!("[{label}")));
        }
        if join_relative(note_dir, &path).as_deref() == Some(target_out.as_str()) {
            continue;
        }
        let mut href = percent_encode_href(&relative_posix_path(note_dir, &target_out));
        if let Some(fragment) = fragment.filter(|f| !f.is_empty()) {
            href.push('#');
            if is_attachment && !fragment.contains([' ', '(', ')', '<', '>', '\\']) {
                href.push_str(fragment); // `doc.pdf#page=2`
            } else {
                href.push_str(&percent_encode_href(&heading_slug(&percent_decode(
                    fragment,
                ))));
            }
        }
        edits.push((link.dest, href));
    }

    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut last = 0usize;
    for (range, text) in edits {
        if range.start < last {
            continue; // Not expected; slicing backwards would end the whole export.
        }
        rewritten_body.push_str(&body[last..range.start]);
        rewritten_body.push_str(&text);
        last = range.end;
    }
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
    #[test]
    fn an_aliased_link_in_a_table_is_resolved() {
        let entry = |rel: &str| VaultFileEntry {
            rel_path: rel.into(),
            is_markdown: true,
            size: 10,
            modified_ms: None,
            created_ms: None,
        };
        let files = [entry("A.md"), entry("Beta.md")];
        let out = rewrite_note_markdown(
            "| a |\n| - |\n| [[Beta\\|Al]] |\n",
            "A.md",
            "A.md",
            &VaultIndex::from_entries(&files),
            WikilinkMode::StandardMarkdown,
            FrontmatterMode::Keep,
            None,
            &mut |rel, _| Some(rel.to_string()),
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
            &mut |rel, _| Some(rel.to_string()),
        );
        assert!(rewritten
            .markdown
            .contains("[My Note](My%20Note.md#sub-heading)"));
        assert!(rewritten.markdown.contains("[Local Sec](#local-sec)"));
    }
    fn entries(paths: &[&str]) -> Vec<VaultFileEntry> {
        paths
            .iter()
            .map(|p| VaultFileEntry {
                rel_path: p.to_string(),
                is_markdown: p.ends_with(".md"),
                size: 1,
                modified_ms: None,
                created_ms: None,
            })
            .collect()
    }

    fn rewrite(files: &[&str], note: &str, md: &str) -> String {
        let entries = entries(files);
        rewrite_note_markdown(
            md,
            note,
            note,
            &VaultIndex::from_entries(&entries),
            WikilinkMode::StandardMarkdown,
            FrontmatterMode::Keep,
            None,
            &mut |rel, _| Some(rel.replace("images/", "assets/")),
        )
        .markdown
    }

    #[test]
    fn wikilinks_resolve_to_the_note_the_app_opens() {
        let files = [
            "A/Index.md",
            "A/Note.md",
            "Note.md",
            "Very long folder/Deep.md",
            "a/b/Deep.md",
            "Cafe\u{301}.md",
            "C#/C# tips.md",
        ];
        let entries = entries(&files);
        let index = VaultIndex::from_entries(&entries);
        let hit = |t: &str| index.resolve(t, "A/Index.md");
        assert_eq!(hit("Note").as_deref(), Some("Note.md"));
        assert_eq!(hit("./Note").as_deref(), Some("A/Note.md"));
        assert_eq!(hit("../Note").as_deref(), Some("Note.md"));
        assert_eq!(hit("Deep").as_deref(), Some("Very long folder/Deep.md"));
        assert_eq!(hit("caf\u{e9}").as_deref(), Some("Cafe\u{301}.md"));
        assert_eq!(hit("C# tips").as_deref(), Some("C#/C# tips.md"));
        assert_eq!(hit("Nope"), None);
        for t in ["Note", "Deep", "A/Note", "b/Deep", "Nope", "caf\u{e9}"] {
            assert_eq!(
                hit(t),
                jasper_core::link_resolver::resolve_target(t, &files),
                "{t}"
            );
        }
    }

    #[test]
    fn only_a_missing_picture_keeps_the_image_mark() {
        let files = ["A.md", "Beta.md", "images/p.png"];
        let out = rewrite(
            &files,
            "A.md",
            "![[Beta]] ![[Gone]] ![[gone.png]] ![[p.png]]",
        );
        assert_eq!(
            out,
            "[Beta](Beta.md) [Gone](Gone.md) ![gone.png](gone.png) ![](assets/p.png)"
        );
        assert_eq!(rewrite(&files, "A.md", "![](Beta.md)"), "[Beta](Beta.md)");
    }

    #[test]
    fn an_escaped_pipe_in_a_table_is_not_part_of_the_name() {
        let entries = entries(&["A.md", "Beta.md", "p.png"]);
        let run = |mode| {
            rewrite_note_markdown(
                "|a|b|\n|-|-|\n|[[Beta\\|B]]|![[p.png\\|100]]|\n",
                "A.md",
                "A.md",
                &VaultIndex::from_entries(&entries),
                mode,
                FrontmatterMode::Keep,
                None,
                &mut |rel, _| Some(rel.to_string()),
            )
        };
        let out = run(WikilinkMode::StandardMarkdown);
        assert!(
            out.markdown.ends_with("|[B](Beta.md)|![100](p.png)|\n"),
            "{}",
            out.markdown
        );
        assert_eq!(run(WikilinkMode::KeepWikilinks).attachments, ["p.png"]);
    }

    #[test]
    fn markdown_links_follow_the_exported_file() {
        let files = [
            "N/A.md",
            "N/Other.md",
            "N/images/a b(1).png",
            "images/p.png",
        ];
        let cases = [
            ("![x](<images/a b(1).png>)", "![x](assets/a%20b%281%29.png)"),
            (
                "![x](images/a%20b\\(1\\).png \"T (t)\")",
                "![x](assets/a%20b%281%29.png \"T (t)\")",
            ),
            ("![r](images/p.png)", "![r](../assets/p.png)"),
            (
                "[![i](images/p.png)](https://e.org)",
                "[![i](../assets/p.png)](https://e.org)",
            ),
            (
                "[see [[Other]]](images/p.png)",
                "[see [Other](Other.md)](../assets/p.png)",
            ),
            // The target did not move: not a byte changes.
            ("[o](./Other.md#Sub%20H)", "[o](./Other.md#Sub%20H)"),
            // Not ours to touch.
            ("`![r](images/p.png)`", "`![r](images/p.png)`"),
            (
                "```\n![r](images/p.png)\n```",
                "```\n![r](images/p.png)\n```",
            ),
            ("![r](images/none.png)", "![r](images/none.png)"),
            (
                "![r](https://e.org/images/p.png)",
                "![r](https://e.org/images/p.png)",
            ),
            ("![r](//e.org/images/p.png)", "![r](//e.org/images/p.png)"),
            (
                "![r][d]\n\n[d]: images/p.png",
                "![r][d]\n\n[d]: images/p.png",
            ),
            ("[[Other]](images/p.png)", "[Other](Other.md)(images/p.png)"),
        ];
        for (md, want) in cases {
            assert_eq!(rewrite(&files, "N/A.md", md), want, "{md}");
        }
    }

    #[test]
    fn a_link_to_a_file_outside_the_export_becomes_text() {
        let entries = entries(&["A.md", "Beta.md"]);
        let out = rewrite_note_markdown(
            "[[Beta|B]] [see *it*](Beta.md \"t\") [](Beta.md) ![](Beta.md)",
            "A.md",
            "A.md",
            &VaultIndex::from_entries(&entries),
            WikilinkMode::StandardMarkdown,
            FrontmatterMode::Keep,
            None,
            &mut |_, _| None,
        );
        assert_eq!(out.markdown, "B see *it* Beta Beta");
        assert_eq!(out.outgoing_links, ["Beta.md"]);
    }
}
