//! Tree-path and link resolution for the HTML importer, plus the final
//! markdown pass that turns resolvable link destinations into the jasper
//! vault's wikilink form.
//!
//! A page's links and media sources are resolved against the *source tree*
//! (the picked folder or the unrolled zip, addressed by tree-relative
//! paths): a link is resolved relative to its page's folder, a
//! root-anchored `/link` against the site root (the page's first tree
//! component), and scheme'd or `//host` links are external and left alone.
//! After conversion, destinations that map onto another planned page or a
//! written attachment become `[[wikilinks]]` (`[[Note|text]]`,
//! `[[Note#Heading|text]]`, `![[file]]` embeds), matching the shape the
//! destination vault itself writes for a resolved link.

use std::collections::HashMap;

/// One planned page or written attachment a link may point at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkTarget {
    /// The wikilink target to write: a note's name without `.md` (`About`)
    /// or an attachment's file name (`cover.png`), falling back to the full
    /// path form when the short form is ambiguous in the vault. Decided by
    /// the importer when it builds the finalize context.
    pub short: String,
    /// The vault path the target landed at (notes keep `.md`).
    pub full: String,
    /// For notes: `fragment id -> heading text`, so `#sec` becomes
    /// `#Section Two`. Empty for attachments.
    pub headings: HashMap<String, String>,
}

impl LinkTarget {
    /// A page target: `wikilink_text` is the resolved link form (short or
    /// full, without `.md`).
    pub fn page(note_path: &str, wikilink_text: String, headings: HashMap<String, String>) -> Self {
        Self {
            short: wikilink_text,
            full: note_path.to_string(),
            headings,
        }
    }

    /// An attachment target from its vault path.
    pub fn attachment(vault_path: &str, wikilink_text: String) -> Self {
        Self {
            short: wikilink_text,
            full: vault_path.to_string(),
            headings: HashMap::new(),
        }
    }
}

/// Everything the finalize pass needs to resolve one page's links.
pub struct LinkContext<'a> {
    /// Tree directory of the page being finalized (`Site`; empty at the
    /// tree root). Relative links resolve against it.
    pub page_dir: &'a str,
    /// Site root for `/`-anchored links: the page's first tree component.
    pub page_root: &'a str,
    /// This page's `id -> heading text` map, for same-page fragments.
    pub headings: &'a HashMap<String, String>,
    /// Planned pages by source tree path.
    pub pages: &'a HashMap<String, LinkTarget>,
    /// Written attachments by source tree path.
    pub attachments_by_tree: &'a HashMap<String, LinkTarget>,
    /// Written attachments by the vault path they landed at (media sources
    /// arrive at the finalize pass already rewritten to these).
    pub attachments_by_vault: &'a HashMap<String, LinkTarget>,
}

/// Join a base tree path and a relative link path, resolving `.` and `..`
/// segments; a link climbing above the root clamps there.
pub fn resolve_tree_path(base: &str, relative: &str) -> String {
    let mut parts: Vec<&str> = base.split('/').filter(|p| !p.is_empty()).collect();
    for segment in relative.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// The tree directory of a page's tree path (`Site/Pages` for
/// `Site/Pages/A.html`; empty without a slash).
pub fn parent_tree_path(path: &str) -> &str {
    match path.rfind('/') {
        Some(idx) => &path[..idx],
        None => "",
    }
}

/// The site root of a page's tree path: everything before the first slash
/// (`Site` for `Site/Index.html`; empty for root-level pages).
pub fn root_tree_path(path: &str) -> &str {
    match path.find('/') {
        Some(idx) => &path[..idx],
        None => "",
    }
}

/// Decode `%xx` escapes; invalid escapes and non-UTF-8 results degrade to
/// the raw text (the reference's `safeDecode`).
pub fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        // Check the two bytes are hex digits before slicing: a `%x`
        // followed by a multibyte char put the slice end mid-char (panic),
        // and `from_str_radix` alone would also accept a `+` sign.
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            if let Ok(byte) = u8::from_str_radix(&value[i + 1..i + 3], 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether a link leaves the source tree: carries a URI scheme
/// (`^[a-z][a-z\d+.-]*:`, case-insensitive) or is protocol-relative.
pub fn is_external_link(link: &str) -> bool {
    if link.starts_with("//") {
        return true;
    }
    let bytes = link.as_bytes();
    match bytes.first() {
        Some(&b) if b.is_ascii_alphabetic() => {
            let scheme_len = bytes
                .iter()
                .take_while(|&&c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.'))
                .count();
            scheme_len > 0 && bytes.get(scheme_len) == Some(&b':')
        }
        _ => false,
    }
}

/// Split a link into its path part and its `#fragment`, dropping any
/// `?query`. Both parts are percent-decoded.
pub fn split_link(link: &str) -> (String, Option<String>) {
    let (path, fragment) = match link.find('#') {
        Some(idx) => (&link[..idx], Some(link[idx + 1..].to_string())),
        None => (link, None),
    };
    let path = match path.find('?') {
        Some(idx) => &path[..idx],
        None => path,
    };
    (percent_decode(path), fragment.map(|f| percent_decode(&f)))
}

/// Resolve a decoded path part against the source tree, returning the tree
/// path a page/attachment lookup should use. Media sources use exact
/// paths; page links may append `.html`/`.htm` and fall back to the tree
/// root.
pub fn resolve_source_path(
    cx: &LinkContext,
    path_part: &str,
    try_extensions: bool,
) -> Option<String> {
    if path_part.is_empty() {
        return None;
    }
    let exists = |candidate: &str| {
        cx.pages.contains_key(candidate) || cx.attachments_by_tree.contains_key(candidate)
    };
    let mut candidates = Vec::new();
    if let Some(stripped) = path_part.strip_prefix('/') {
        for base in [cx.page_root, ""] {
            candidates.push(resolve_tree_path(base, stripped));
        }
    } else {
        candidates.push(resolve_tree_path(cx.page_dir, path_part));
        candidates.push(resolve_tree_path("", path_part));
    }
    let mut with_extensions = Vec::new();
    for path in &candidates {
        with_extensions.push(path.clone());
        if try_extensions {
            with_extensions.push(format!("{path}.html"));
            with_extensions.push(format!("{path}.htm"));
        }
    }
    // Exact hits first (a media lookup for `file` must win over a page at
    // `file.html`), then extension-augmented ones.
    candidates
        .iter()
        .chain(with_extensions.iter())
        .find(|candidate| exists(candidate.as_str()))
        .cloned()
}

/// Rewrite resolvable link destinations in converted markdown into jasper
/// wikilinks. Fenced code is never touched; inline code spans are skipped.
pub fn finalize_links(markdown: &str, cx: &LinkContext) -> String {
    crate::markdown_output::outside_markdown_fences(markdown, &mut |segment| {
        rewrite_segment(segment, cx)
    })
}

fn rewrite_segment(segment: &str, cx: &LinkContext) -> String {
    let mut out = String::with_capacity(segment.len());
    for line in segment.split_inclusive('\n') {
        rewrite_line(line, cx, &mut out);
    }
    out
}

fn rewrite_line(line: &str, cx: &LinkContext, out: &mut String) {
    let bytes = line.as_bytes();
    let mut scan = LinkScan::default();
    let mut i = 0usize;
    // Inline code spans: the run length that opened the current span.
    let mut code_run: Option<usize> = None;
    // The converter writes every table row with a leading pipe.
    let in_table = line.trim_start().starts_with('|');
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let run = i - start;
            code_run = match code_run {
                Some(open) if open == run => None,
                Some(_) => code_run,
                None => Some(run),
            };
            out.push_str(&line[start..i]);
            continue;
        }
        if code_run.is_some() || bytes[i] != b'[' {
            copy_char(line, &mut i, out);
            continue;
        }
        // An image embed when a `!` immediately precedes the bracket.
        let is_image = out.ends_with('!');
        if !is_image {
            if let Some((replacement, after)) = rewrite_linked_images(line, i, cx, &mut scan) {
                out.push_str(&replacement);
                i = after;
                continue;
            }
        }
        match parse_link_with(line, i, &mut scan) {
            Some((content, dest, after)) => {
                match resolve_destination(cx, dest, content, is_image) {
                    Some(mut replacement) => {
                        if in_table {
                            if let Some(link) = table_cell_link(cx, dest, &replacement) {
                                replacement = link;
                            }
                        }
                        // The `!` of an embed was already copied; the
                        // replacement carries its own.
                        if is_image {
                            out.pop();
                        }
                        out.push_str(&replacement);
                        i = after;
                    }
                    None => copy_char(line, &mut i, out),
                }
            }
            None => copy_char(line, &mut i, out),
        }
    }
}

/// Rewrite a link whose text holds images (`[![alt](img)](target)`, every
/// thumbnail), returning the replacement and the index after it. `None`
/// when the bracket at `at` is followed by no image.
fn rewrite_linked_images(
    line: &str,
    at: usize,
    cx: &LinkContext,
    scan: &mut LinkScan,
) -> Option<(String, usize)> {
    let bytes = line.as_bytes();
    let mut text = String::new();
    let mut images = 0usize;
    let mut copied = at + 1;
    let mut i = at + 1;
    // Stops at the first bracket that is not an image's, so each byte is
    // read for one opener only.
    let closed = loop {
        match bytes.get(i) {
            Some(b'\\') => i += 2,
            Some(b'!') if bytes.get(i + 1) == Some(&b'[') => {
                let (alt, dest, after) = parse_link_with(line, i + 1, scan)?;
                images += 1;
                if let Some(embed) = resolve_destination(cx, dest, alt, true) {
                    text.push_str(&line[copied..i]);
                    text.push_str(&embed);
                    copied = after;
                }
                i = after;
            }
            Some(b']') => break true,
            Some(b'[') | None => break false,
            Some(_) => i += 1,
        }
    };
    if images == 0 {
        return None;
    }
    let destination = closed
        .then(|| {
            *scan
                .dests
                .entry(i)
                .or_insert_with(|| parse_destination(line, i))
        })
        .flatten();
    let Some((start, end, after)) = destination else {
        // A bracket that opens no link: the images are handled as the scan
        // of the line reaches them.
        return Some(("[".to_string(), at + 1));
    };
    text.push_str(&line[copied..i]);
    // A wikilink cannot show an embed as its text, so the link stays a
    // Markdown one and only its target is repaired.
    Some(match landed_path(cx, &line[start..end]) {
        Some(path) => (format!("[{text}](<{path}>)"), after),
        None => (format!("[{text}{}", &line[i..after]), after),
    })
}

/// The vault path a destination landed at, as the inside of a `<...>`
/// destination.
fn landed_path(cx: &LinkContext, raw_dest: &str) -> Option<String> {
    let (path_part, fragment) = split_link(&strip_link_destination(raw_dest));
    if is_external_link(&path_part) {
        return None;
    }
    let (path, headings) = if path_part.is_empty() {
        ("", cx.headings)
    } else {
        let target = cx.attachments_by_vault.get(&path_part).or_else(|| {
            let hit = resolve_source_path(cx, &path_part, true)?;
            cx.pages
                .get(&hit)
                .or_else(|| cx.attachments_by_tree.get(&hit))
        })?;
        (target.full.as_str(), &target.headings)
    };
    let mut out = path.to_string();
    if let Some(fragment) = fragment.filter(|f| !f.is_empty()) {
        out.push('#');
        out.push_str(headings.get(&fragment).unwrap_or(&fragment));
    }
    if out.is_empty() || out.contains(['<', '>', '\n']) {
        return None;
    }
    // Readers percent-decode a Markdown destination.
    Some(out.replace('%', "%25"))
}

fn copy_char(line: &str, i: &mut usize, out: &mut String) {
    let len = line[*i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    out.push_str(&line[*i..*i + len]);
    *i += len;
}

/// Resolve one destination string as emitted by the converter (optionally
/// `<angle wrapped>`, backslash-escaped, percent-encoded, with `?query`
/// and/or `#fragment`), returning the full wikilink replacement (`![[…]]`
/// for embeds) or `None` to leave the link as converted.
fn resolve_destination(
    cx: &LinkContext,
    raw_dest: &str,
    content: &str,
    is_image: bool,
) -> Option<String> {
    let dest = strip_link_destination(raw_dest);
    let (path_part, fragment) = split_link(&dest);
    // A trailing `#` with nothing after it is not an anchor.
    let fragment = fragment.filter(|f| !f.is_empty());

    let write = |target: String, alias: Option<String>, embed: bool| -> String {
        let bang = if embed { "!" } else { "" };
        match alias {
            Some(alias) => format!("{bang}[[{target}|{alias}]]"),
            None => format!("{bang}[[{target}]]"),
        }
    };
    let alias = |target: &str| -> Option<String> {
        // Embeds carry no alias (the vault writes plain `![[file]]`).
        if is_image {
            return None;
        }
        let trimmed = content.trim();
        if trimmed.is_empty() || trimmed == target {
            None
        } else {
            Some(trimmed.to_string())
        }
    };
    // A bare fragment is a same-page heading anchor.
    if path_part.is_empty() {
        let fragment = fragment.as_deref()?;
        let heading = cx.headings.get(fragment)?;
        let alias = alias(&format!("#{heading}"));
        return Some(write(format!("#{heading}"), alias, is_image));
    }

    if is_external_link(&path_part) {
        return None;
    }

    // An already-rewritten attachment destination (media srcs flow through
    // the converter's URL rewriter and land here with their vault path).
    if let Some(target) = cx.attachments_by_vault.get(&path_part) {
        let embed = is_image || content.trim().is_empty();
        let target_text = target.short.clone();
        let alias = alias(&target_text);
        return Some(write(target_text, alias, embed));
    }

    // Page links may drop the source extension; media sources may not.
    let hit = resolve_source_path(cx, &path_part, true)?;
    if let Some(target) = cx.pages.get(&hit) {
        let mut target_text = target.short.clone();
        if let Some(fragment) = fragment.as_deref() {
            // A known id becomes the target's heading text; an unknown
            // fragment is kept so the link still resolves after import.
            let heading = target.headings.get(fragment);
            target_text.push('#');
            target_text.push_str(heading.map(String::as_str).unwrap_or(fragment));
        }
        let alias = alias(&target_text);
        return Some(write(target_text, alias, is_image));
    }
    if let Some(target) = cx.attachments_by_tree.get(&hit) {
        let embed = is_image || content.trim().is_empty();
        let target_text = target.short.clone();
        let alias = alias(&target_text);
        return Some(write(target_text, alias, embed));
    }
    None
}

/// The Markdown form of a wikilink with an alias, for a table cell: the
/// wikilink's pipe would end the cell. `None` when `wikilink` has no alias.
fn table_cell_link(cx: &LinkContext, raw_dest: &str, wikilink: &str) -> Option<String> {
    let (target, alias) = wikilink
        .strip_prefix("[[")?
        .strip_suffix("]]")?
        .split_once('|')?;
    let heading = target.find('#').map_or("", |at| &target[at..]);
    let (path_part, _) = split_link(&strip_link_destination(raw_dest));
    let path = if path_part.is_empty() {
        // A heading of the same page.
        ""
    } else if let Some(attachment) = cx.attachments_by_vault.get(&path_part) {
        &attachment.full
    } else {
        let hit = resolve_source_path(cx, &path_part, true)?;
        let target = cx
            .pages
            .get(&hit)
            .or_else(|| cx.attachments_by_tree.get(&hit))?;
        &target.full
    };
    // Readers percent-decode a Markdown destination, and a `<` or `>` in a
    // heading would end it.
    let dest = format!("{path}{heading}")
        .replace('%', "%25")
        .replace('<', "%3C")
        .replace('>', "%3E")
        .replace('|', "%7C");
    Some(format!("[{alias}](<{dest}>)"))
}

/// Unwrap a `<...>` destination and remove the converter's backslash
/// escapes.
fn strip_link_destination(dest: &str) -> String {
    let unwrapped = if dest.starts_with('<') && dest.ends_with('>') && dest.len() >= 2 {
        dest[1..dest.len() - 1].to_string()
    } else {
        dest.to_string()
    };
    unwrapped.replace('\\', "")
}

/// Parse a `[content](dest)` shape starting at `at` (the `[`). Returns
/// `(content, destination, index after `)`)` when the line holds a
/// well-formed link. Image embeds are the same shape preceded by `!`.
#[cfg(test)]
fn parse_link(line: &str, at: usize) -> Option<(&str, &str, usize)> {
    parse_link_with(line, at, &mut LinkScan::default())
}

/// Per-line memo for [`parse_link_with`]. Scanning from every `[` to its
/// `]` (and on through the destination) was quadratic on a line of many
/// `[`: both scans depend only on where they start, so each is done once.
#[derive(Default)]
struct LinkScan {
    /// `close[p]`: the first unescaped `]` scanning from `p` (escapes
    /// skip two bytes), or the line length when there is none.
    close: Option<Vec<usize>>,
    /// Destination parse keyed by the `]` it follows:
    /// `(dest_start, dest_end, after)`.
    dests: std::collections::HashMap<usize, Option<(usize, usize, usize)>>,
}

impl LinkScan {
    fn close_from(&mut self, bytes: &[u8], from: usize) -> usize {
        let len = bytes.len();
        let close = self.close.get_or_insert_with(|| {
            let mut close = vec![len; len + 2];
            for p in (0..len).rev() {
                close[p] = match bytes[p] {
                    b'\\' => close[(p + 2).min(len)],
                    b']' => p,
                    _ => close[p + 1],
                };
            }
            close
        });
        close[from.min(len)]
    }
}

fn parse_link_with<'l>(
    line: &'l str,
    at: usize,
    scan: &mut LinkScan,
) -> Option<(&'l str, &'l str, usize)> {
    let bytes = line.as_bytes();
    // Content: no raw `]` inside (the converter escapes them); escapes
    // honored.
    let j = scan.close_from(bytes, at + 1);
    if j >= line.len() {
        return None;
    }
    let content = &line[at + 1..j];
    let (dest_start, dest_end, after) = *scan
        .dests
        .entry(j)
        .or_insert_with(|| parse_destination(line, j))
        .as_ref()?;
    Some((content, &line[dest_start..dest_end], after))
}

/// The `(destination)` after the `]` at `j`, as byte offsets
/// `(start, end, after)`.
fn parse_destination(line: &str, j: usize) -> Option<(usize, usize, usize)> {
    let bytes = line.as_bytes();
    if bytes.get(j + 1) != Some(&b'(') {
        return None;
    }
    // Destination: `<...>` wrapped, or bare up to the closing `)` (a
    // trailing `"title"` trimmed). Angled destinations may contain `)`.
    let dest_begin = j + 2;
    let mut k = dest_begin;
    let angled = bytes.get(k) == Some(&b'<');
    let mut closed_angle = false;
    while k < bytes.len() {
        match bytes[k] {
            b'\\' => k += 2,
            b'>' if angled => {
                closed_angle = true;
                break;
            }
            b')' if !angled => break,
            _ => k += 1,
        }
    }
    if k >= line.len() {
        return None;
    }
    if angled {
        // The `>` closes an angled destination; a `)` must follow it.
        if !closed_angle || bytes.get(k + 1) != Some(&b')') {
            return None;
        }
        return Some((dest_begin, k + 1, k + 2));
    }
    let mut dest = &line[dest_begin..k];
    if let Some(idx) = dest.find(" \"") {
        dest = dest[..idx].trim_end();
    }
    Some((dest_begin, dest_begin + dest.len(), k + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page_target(note_path: &str, short: &str, headings: &[(&str, &str)]) -> LinkTarget {
        LinkTarget::page(
            note_path,
            short.to_string(),
            headings
                .iter()
                .map(|(id, text)| (id.to_string(), text.to_string()))
                .collect(),
        )
    }

    fn attachment_target(vault_path: &str, short: &str) -> LinkTarget {
        LinkTarget::attachment(vault_path, short.to_string())
    }

    type SampleMaps = (
        HashMap<String, LinkTarget>,
        HashMap<String, LinkTarget>,
        HashMap<String, LinkTarget>,
        HashMap<String, String>,
    );

    fn sample_maps() -> SampleMaps {
        let mut pages = HashMap::new();
        pages.insert(
            "Site/Pages/About.html".to_string(),
            page_target("Import/Site/Pages/About.md", "About", &[]),
        );
        pages.insert(
            "Site/B.html".to_string(),
            page_target("Import/Site/B.md", "B", &[("sec", "Section Two")]),
        );
        let mut by_tree = HashMap::new();
        by_tree.insert(
            "Site/cover.png".to_string(),
            attachment_target("Import/Attachments/cover.png", "cover.png"),
        );
        let mut by_vault = HashMap::new();
        by_vault.insert(
            "Import/Attachments/cover.png".to_string(),
            attachment_target("Import/Attachments/cover.png", "cover.png"),
        );
        let mut headings = HashMap::new();
        headings.insert("sec".to_string(), "Section Two".to_string());
        (pages, by_tree, by_vault, headings)
    }

    fn cx<'a>(
        page_dir: &'a str,
        page_root: &'a str,
        headings: &'a HashMap<String, String>,
        pages: &'a HashMap<String, LinkTarget>,
        by_tree: &'a HashMap<String, LinkTarget>,
        by_vault: &'a HashMap<String, LinkTarget>,
    ) -> LinkContext<'a> {
        LinkContext {
            page_dir,
            page_root,
            headings,
            pages,
            attachments_by_tree: by_tree,
            attachments_by_vault: by_vault,
        }
    }

    #[test]
    fn resolves_tree_paths() {
        assert_eq!(
            resolve_tree_path("Site/Pages", "../img/a.png"),
            "Site/img/a.png"
        );
        assert_eq!(resolve_tree_path("", "a/b.html"), "a/b.html");
        assert_eq!(resolve_tree_path("a/b", "../../c"), "c");
        // A link climbing above the tree root clamps at the root, exactly
        // like the reference's normalizeTreePath.
        assert_eq!(resolve_tree_path("a", "../escape"), "escape");
        assert_eq!(parent_tree_path("Site/Pages/A.html"), "Site/Pages");
        assert_eq!(root_tree_path("Site/Index.html"), "Site");
        assert_eq!(root_tree_path("loose.html"), "");
    }

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(percent_decode("a%20b%23c"), "a b#c");
        assert_eq!(percent_decode("bad%2"), "bad%2");
        assert_eq!(percent_decode("plain"), "plain");
    }

    #[test]
    fn classifies_external_links() {
        assert!(is_external_link("https://example.com"));
        assert!(is_external_link("mailto:a@b.c"));
        assert!(is_external_link("HTTPS://EXAMPLE.COM"));
        assert!(is_external_link("//example.com/x"));
        assert!(!is_external_link("pages/about.html"));
        assert!(!is_external_link("embeds.html"));
    }

    #[test]
    fn splits_query_and_fragment() {
        assert_eq!(
            split_link("B.html#sec"),
            ("B.html".to_string(), Some("sec".to_string()))
        );
        assert_eq!(split_link("a.html?x=1"), ("a.html".to_string(), None));
        assert_eq!(split_link("#own"), (String::new(), Some("own".to_string())));
        assert_eq!(
            split_link("special%20filename%23.html"),
            ("special filename#.html".to_string(), None)
        );
    }

    #[test]
    fn finalize_rewrites_page_links_with_alias() {
        let (pages, by_tree, by_vault, headings) = sample_maps();
        let cx = cx("Site", "Site", &headings, &pages, &by_tree, &by_vault);
        assert_eq!(
            finalize_links("[About page](Pages/About.html)", &cx),
            "[[About|About page]]"
        );
        // A same-text alias is dropped, as the vault writes it.
        assert_eq!(finalize_links("[B](B.html)", &cx), "[[B]]");
        // External links stay markdown.
        assert_eq!(
            finalize_links("[site](https://example.com)", &cx),
            "[site](https://example.com)"
        );
        // Unresolvable links stay markdown.
        assert_eq!(
            finalize_links("[missing](404.html)", &cx),
            "[missing](404.html)"
        );
    }

    #[test]
    fn finalize_rewrites_heading_fragments() {
        let (pages, by_tree, by_vault, headings) = sample_maps();
        let cx = cx("Site", "Site", &headings, &pages, &by_tree, &by_vault);
        // Cross-page heading uses the target's heading text.
        assert_eq!(
            finalize_links("[to B sec](B.html#sec)", &cx),
            "[[B#Section Two|to B sec]]"
        );
        // Unknown fragments are kept verbatim.
        assert_eq!(
            finalize_links("[to B other](B.html#nope)", &cx),
            "[[B#nope|to B other]]"
        );
        // Same-page anchors use the current page's headings.
        assert_eq!(finalize_links("[own](#sec)", &cx), "[[#Section Two|own]]");
    }

    #[test]
    fn finalize_rewrites_attachment_embeds() {
        let (pages, by_tree, by_vault, headings) = sample_maps();
        let cx = cx("Site", "Site", &headings, &pages, &by_tree, &by_vault);
        assert_eq!(
            finalize_links("![cover art](<Import/Attachments/cover.png>)", &cx),
            "![[cover.png]]"
        );
        assert_eq!(
            finalize_links("[get](<Import/Attachments/cover.png>)", &cx),
            "[[cover.png|get]]"
        );
    }

    #[test]
    fn finalize_keeps_links_around_images() {
        let (pages, by_tree, by_vault, headings) = sample_maps();
        let cx = cx("Site", "Site", &headings, &pages, &by_tree, &by_vault);
        let image = "![a](Import/Attachments/cover.png)";
        for (link, expected) in [
            (
                format!("[{image}](B.html)"),
                "[![[cover.png]]](<Import/Site/B.md>)",
            ),
            (
                format!("x [{image}](B.html#sec) [B](B.html)"),
                "x [![[cover.png]]](<Import/Site/B.md#Section Two>) [[B]]",
            ),
            (
                format!("[{image}](https://x.com \"t\")"),
                "[![[cover.png]]](https://x.com \"t\")",
            ),
            (
                format!("[one {image} two {image}](cover.png)"),
                "[one ![[cover.png]] two ![[cover.png]]](<Import/Attachments/cover.png>)",
            ),
            // The image is remote, the link is not.
            (
                "[![](https://x.com/i.png)](B.html)".to_string(),
                "[![](https://x.com/i.png)](<Import/Site/B.md>)",
            ),
            (format!("[{image}](404.html)"), "[![[cover.png]]](404.html)"),
            // Not a link after all: the image is still an embed.
            (format!("[{image}] (B.html)"), "[![[cover.png]]] (B.html)"),
            (format!("[{image}"), "[![[cover.png]]"),
        ] {
            assert_eq!(finalize_links(&link, &cx), expected, "{link}");
        }
    }

    #[test]
    fn finalize_leaves_code_alone() {
        let (pages, by_tree, by_vault, headings) = sample_maps();
        let cx = cx("Site", "Site", &headings, &pages, &by_tree, &by_vault);
        let markdown = "see [About](Pages/About.html)\n\n```\n[About](Pages/About.html)\n```\n\n`[About](Pages/About.html)` tail\n[About](Pages/About.html)";
        // An alias equal to the target is dropped, as the vault writes it.
        assert_eq!(
            finalize_links(markdown, &cx),
            "see [[About]]\n\n```\n[About](Pages/About.html)\n```\n\n`[About](Pages/About.html)` tail\n[[About]]"
        );
    }

    #[test]
    fn root_anchored_links_resolve_against_the_site_root() {
        let mut pages = HashMap::new();
        pages.insert(
            "Site/B.html".to_string(),
            page_target("Import/Site/B.md", "B", &[]),
        );
        let headings = HashMap::new();
        let empty = HashMap::new();
        let cx = cx("Site/Pages", "Site", &headings, &pages, &empty, &empty);
        assert_eq!(finalize_links("[b](/B.html)", &cx), "[[B|b]]");
    }

    #[test]
    fn parses_links_with_wrapped_and_titled_destinations() {
        assert_eq!(
            parse_link("[a](<my file.png>)", 0),
            Some(("a", "<my file.png>", 18))
        );
        assert_eq!(
            parse_link("[a](x.html \"title\")", 0),
            Some(("a", "x.html", 19))
        );
        assert_eq!(parse_link("[a](x.html", 0), None);
        assert_eq!(parse_link("[unclosed x.html", 0), None);
        assert_eq!(parse_link("[unterminated](x.html", 0), None);
        assert_eq!(
            parse_link("[unclosed](x.html)", 0),
            Some(("unclosed", "x.html", 18))
        );
        assert_eq!(parse_link("plain text", 0), None);
    }
}
