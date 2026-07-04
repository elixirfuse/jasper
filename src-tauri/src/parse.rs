//! Markdown parser (shared by render, graph, search).
//!
//! All markdown parsing lives here so link/tag extraction is a single
//! implementation shared by: [`render`](crate::parse::render) (reading view),
//! the graph card (link index), and the search card (tag/section operators).

use pulldown_cmark::{Options, Parser};

/// Links and tags extracted from a markdown document.
#[derive(Debug, PartialEq)]
pub struct DocMeta {
    /// Wikilink targets: the raw text between [[ and ]].
    /// E.g. `[[Welcome]]` yields `"Welcome"`.
    pub wikilinks: Vec<String>,
    /// Tag text without the leading `#`.
    /// E.g. `#tag` yields `"tag"`.
    pub tags: Vec<String>,
}

/// Extract `[[wikilinks]]` and `#tags` from `markdown`.
///
/// Raw-string scanning with a simple state machine that skips fenced code
/// blocks and inline code spans. This avoids a pulldown-cmark limitation
/// where `[[X]]` is split into multiple single-character Text events,
/// making substring search impossible on individual events.
///
/// Wikilinks inside code (backtick spans or fenced blocks) are silently
/// ignored, matching Obsidian-compatible behaviour.
pub fn extract(markdown: &str) -> DocMeta {
    let mut wikilinks = Vec::new();
    let mut tags = Vec::new();

    // Scan raw bytes; we track whether we are inside a code context.
    // State: Normal | InlineCode (single backtick) | FencedCode
    let mut in_inline_code = false;
    let mut in_fenced_code = false;
    let bytes = markdown.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        // Fenced code blocks: ``` or ~~~
        if !in_inline_code
            && i + 2 < len
            && ((bytes[i] == b'`' && bytes[i + 1] == b'`' && bytes[i + 2] == b'`')
                || (bytes[i] == b'~' && bytes[i + 1] == b'~' && bytes[i + 2] == b'~'))
        {
            let fence_char = bytes[i];
            in_fenced_code = !in_fenced_code;
            i += 3;
            // Skip to end of fence opener line if opening.
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            // If closing, just move past it.
            // If opening, scan for closing fence.
            if in_fenced_code {
                // Already set in_fenced_code = true; skip until closing fence.
                while i < len {
                    // Look for fence_char*3 at line start.
                    if bytes[i] == b'\n' {
                        i += 1;
                        if i + 2 < len
                            && bytes[i] == fence_char
                            && bytes[i + 1] == fence_char
                            && bytes[i + 2] == fence_char
                        {
                            // Closing fence found.
                            in_fenced_code = false;
                            i += 3;
                            while i < len && bytes[i] != b'\n' {
                                i += 1;
                            }
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            continue;
        }

        // Skip if we're inside a fenced block.
        if in_fenced_code {
            i += 1;
            continue;
        }

        // Inline code span: single backtick.
        if bytes[i] == b'`' {
            in_inline_code = !in_inline_code;
            i += 1;
            continue;
        }

        // Skip if inside inline code.
        if in_inline_code {
            i += 1;
            continue;
        }

        // [[wikilink]] detection.
        if i + 1 < len && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let start = i + 2;
            if let Some(rel) = markdown[start..].find("]]") {
                let inner = &markdown[start..start + rel];
                // Strip alias (after |).
                let target = if let Some(pipe) = inner.find('|') {
                    &inner[..pipe]
                } else {
                    inner
                };
                let target = target.trim();
                if !target.is_empty() {
                    wikilinks.push(target.to_owned());
                }
                i = start + rel + 2;
                continue;
            }
        }

        // #tag detection: '#' followed by word chars.
        if bytes[i] == b'#' {
            let rest = &markdown[i + 1..];
            let tag: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if !tag.is_empty() {
                tags.push(tag);
            }
        }

        i += 1;
    }

    DocMeta { wikilinks, tags }
}

/// Render `markdown` to sanitized HTML with resolved wikilinks.
///
/// `resolve_wikilink` is called with the raw link target (e.g. `"Welcome"`)
/// and should return either a vault-relative path (used as the `href`) or
/// `None` to render as unresolvable (still emits an `<a>` with
/// `data-wikilink` so the frontend can style broken links).
///
/// Output is passed through an ammonia `Builder` before return: pulldown-cmark
/// emits raw HTML blocks/inline HTML verbatim per the CommonMark spec, so a
/// note containing `<script>` or `onerror=` would otherwise reach the frontend
/// reading-view `innerHTML` sink unstripped. The builder starts from ammonia's
/// defaults (drops `<script>`, event-handler attributes, `javascript:` URIs,
/// keeps normal markdown-rendered tags) and additionally allows the `class`
/// and `data-*` attribute prefixes so the unresolved-wikilink markup
/// (`data-wikilink`, `wikilink-unresolved`) the frontend relies on survives.
/// The frontend additionally runs DOMPurify as defense-in-depth (§8 XSS gate).
pub fn render(markdown: &str, resolve_wikilink: impl Fn(&str) -> Option<String>) -> String {
    // Pre-process: replace [[wikilinks]] with standard markdown links
    // before feeding to pulldown-cmark. This keeps the AST simple.
    let preprocessed = preprocess_wikilinks(markdown, &resolve_wikilink);

    let opts = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let parser = Parser::new_ext(&preprocessed, opts);

    let mut html_output = String::with_capacity(preprocessed.len() + 128);
    pulldown_cmark::html::push_html(&mut html_output, parser);

    // Sanitize: strip raw HTML / event-handler attributes / dangerous URIs
    // before the string leaves the backend. This is the primary XSS gate;
    // the frontend re-sanitizes with DOMPurify as defense-in-depth. We keep
    // `class` and `data-*` attributes so frontend CSS hooks (broken-link
    // styling, embed selectors) survive the sanitize pass.
    ammonia::Builder::default()
        .add_generic_attributes(&["class"])
        .add_generic_attribute_prefixes(&["data-"])
        .clean(&html_output)
        .to_string()
}

/// Replace `[[Target]]` and `[[Target|Alias]]` with Markdown links.
fn preprocess_wikilinks(s: &str, resolve: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    while let Some(open) = s[pos..].find("[[") {
        let start = pos + open;
        out.push_str(&s[pos..start]);
        let inner_start = start + 2;
        if let Some(close) = s[inner_start..].find("]]") {
            let inner = &s[inner_start..inner_start + close];
            // Support [[Target|Alias]] syntax.
            let (target, alias) = if let Some(pipe) = inner.find('|') {
                (&inner[..pipe], &inner[pipe + 1..])
            } else {
                (inner, inner)
            };
            let target = target.trim();
            let alias = alias.trim();
            match resolve(target) {
                Some(href) => {
                    out.push_str(&format!("[{}]({})", alias, href));
                }
                None => {
                    // Unresolved: emit an anchor with a data attribute so
                    // the frontend can style broken links.
                    out.push_str(&format!(
                        "<a href=\"#\" data-wikilink=\"{}\" class=\"wikilink-unresolved\">{}</a>",
                        html_escape(target),
                        html_escape(alias)
                    ));
                }
            }
            pos = inner_start + close + 2;
        } else {
            // No closing ]] — emit literally.
            out.push_str("[[");
            pos = inner_start;
        }
    }
    out.push_str(&s[pos..]);
    out
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
