use pulldown_cmark::{Options, Parser};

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
/// attribute plus — per tag, by name — the four `data-*` attributes the
/// renderer itself emits, so the unresolved-wikilink markup (`data-wikilink`,
/// `wikilink-unresolved`) the frontend relies on survives. Raw-HTML `data-*`
/// written in a note is stripped (see the note at the builder below).
/// The frontend additionally runs DOMPurify as defense-in-depth (§8 XSS gate).
///
/// Media embeds (§3/§8): `audio`, `video`, and `source` are NOT in ammonia's
/// default tag set, and the `jasper-vault` URL scheme is NOT in its default
/// scheme set — both are added below so media embeds rendered from
/// `![[media.png]]` survive sanitization. The frontend rewrites the
/// vault-relative `src` we emit here into a `jasper-vault://<token>/…` URL
/// after sanitization (reading_view.js::_rewriteMediaSrcs), keeping the parser
/// pure and token-free; the scheme allowlist is defensive insurance for any
/// raw-HTML `<img src="jasper-vault://…">` block a note might contain.
pub fn render(markdown: &str, resolve_wikilink: impl Fn(&str) -> Option<String>) -> String {
    // Pre-process `![[embed]]` and `[[wikilink]]` syntax in a single scan
    // before handing off to pulldown-cmark (see `preprocess_links`).
    // Frontmatter is left verbatim: `[[links]]` inside YAML must not become
    // raw HTML tags.
    let body = crate::parse::extract::skip_frontmatter(markdown);
    let fm_len = markdown.len() - body.len();
    let mut preprocessed = String::with_capacity(markdown.len() + 64);
    preprocessed.push_str(&markdown[..fm_len]);
    let stripped = strip_comments(body);
    preprocessed.push_str(&preprocess_links(&stripped, &resolve_wikilink));

    // ENABLE_MATH (§8 MathJax): turns `$...$`/`$$...$$` into
    // `<span class="math math-inline">`/`<span class="math math-display">`
    // (delimiters stripped, raw TeX left as the span's text content) instead
    // of passing the `$` literally through as plain text. This is the ONLY
    // server-side hook math rendering needs — the frontend's mathjax.js
    // postprocessor gates on the `.math` selector and does the actual TeX
    // typeset client-side. `class` is already a generic allowed attribute
    // below with no value allowlist, so `math`/`math-inline`/`math-display`
    // survive ammonia unstripped; `span` is one of ammonia's default tags.
    let opts = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES;
    let parser = Parser::new_ext(&preprocessed, opts);

    let mut html_output = String::with_capacity(preprocessed.len() + 128);
    // Obsidian syntax pulldown lacks: `==highlights==`, `> [!callouts]`,
    // and anchor-safe footnotes (see `inline.rs`).
    pulldown_cmark::html::push_html(
        &mut html_output,
        super::inline::transform(parser).into_iter(),
    );
    let html_output = apply_image_sizes(&html_output);

    // Sanitize: strip raw HTML / event-handler attributes / dangerous URIs
    // before the string leaves the backend. This is the primary XSS gate;
    // the frontend re-sanitizes with DOMPurify as defense-in-depth. We keep
    // `class` so frontend CSS hooks survive the sanitize pass, and allow
    // `data-*` ONLY by exact name on the tag that carries it — a blanket
    // `data-` prefix looks inert, but the frontend's delegated `[data-action]`
    // click handler (events.js) runs any surviving `data-action` as an app
    // command, so a note's raw `<span data-action="create-base">` could drive
    // the app on click (the CVE-2026-104077 shape: "just data" promoted into
    // an action by a consumer). The frontend DOMPurify config mirrors these
    // names (reading_view.js) — by name only, it has no per-tag form; this
    // pass is what scopes each to its tag. Ammonia passes relative URLs (e.g.
    // `src="Notes/photo.png"`) through unchanged, so the vault-relative `src`
    // emitted by `preprocess_links` reaches the frontend for its rewrite.
    ammonia::Builder::default()
        .add_generic_attributes(&["class"])
        // KEEP IN SYNC with the four emitted attributes above and with
        // `_DOMPURIFY_MEDIA_CONFIG` (src/js/editor/reading_view.js).
        .add_tag_attributes("a", &["data-wikilink"])
        .add_tag_attributes("span", &["data-embed"])
        .add_tag_attributes("div", &["data-callout", "data-callout-fold"])
        // Media embed tags (§3/§8): `audio`/`video`/`source` are absent from
        // ammonia's default tag set, and even after allowlisting the tags
        // themselves ammonia does not by default permit `src` on them — so a
        // raw `<audio src="x.mp3">` block would render tag-intact but
        // src-stripped, defeating the embed. Allow `src` (+ the boolean
        // `controls` affordance) on each so media embeds survive intact.
        // (Plain markdown `![[x.png]]` → `<img src=…>` needs none of this —
        // `img`+`src`+`alt` are already default-allowed; this is for raw-HTML
        // media blocks and the frontend's `<audio>`/`<video>` post-processor.)
        .add_tags(&["audio", "video", "source"])
        .add_tag_attributes("audio", &["src", "controls"])
        .add_tag_attributes("video", &["src", "controls"])
        .add_tag_attributes("source", &["src"])
        // Callout title/content carry `dir="auto"` (RTL text); footnote
        // refs/definitions carry `id`s for their anchors and backrefs.
        // Scoped to the two tags inline.rs emits them on, and every id is
        // prefixed (`user-content-`) so raw-HTML ids in a note can't clobber
        // app globals (DOM clobbering) or collide with app element ids.
        .add_tag_attributes("div", &["dir", "id"])
        .add_tag_attributes("sup", &["id"])
        .id_prefix(Some(super::inline::ID_PREFIX))
        // `jasper:`/`obsidian:` deep links: clicks are intercepted in-app and
        // validated by `deep_link::parse` (commands/deep_link.rs); if that
        // ever misses, nav_policy still confirms before any OS handoff.
        .add_url_schemes(&["jasper-vault", "jasper", "obsidian"])
        .clean(&html_output)
        .to_string()
}

/// Rewrite `![[embed]]` and `[[wikilink]]` syntax to HTML, skipping fenced and
/// inline code, by driving the ONE shared code-skip scanner
/// ([`crate::parse::scanner::scan`]) instead of a private state machine. This
/// used to be a 5th hand-maintained copy of that scanner (the module doc on
/// `scanner.rs` still warns about drift); routing it through `scan` means a
/// fence/boundary fix can never again land in the extractor but miss the
/// renderer. `Text` spans (which include inline/fenced code and the bytes of
/// any `#tag`) pass through verbatim; each `Link` span is rewritten by
/// [`emit_link`].
///
/// Resolved targets are emitted as raw HTML (`<img>` / `<a>`) with every
/// interpolated value html-escaped, NOT as markdown `![alt](href)` /
/// `[alias](href)`. A markdown link destination can't contain a space without
/// `<…>` bracketing (and downloaded media / multi-word note filenames very
/// commonly contain spaces), so the markdown form silently rendered as literal
/// text; even bracketed, pulldown-cmark percent-encodes the URL and that
/// double-encodes against the frontend's own per-segment encode. Emitting the
/// tag directly keeps `src`/`href` a raw vault-relative path for
/// reading_view.js to rewrite. It also closes an injection: interpolating the
/// alias into markdown alt/link text let a crafted alias like
/// `![[real.png|x](https://evil/track)]]` break out and inject an
/// attacker-chosen destination; html-escaping the alias makes it inert text.
fn preprocess_links(s: &str, resolve: &impl Fn(&str) -> Option<String>) -> String {
    use crate::parse::scanner::{scan, Span};
    let mut out = String::with_capacity(s.len() + 64);
    scan(s, |span| match span {
        Span::Text(t) => out.push_str(t),
        // `#tag` bytes are also delivered inside the surrounding `Text`, so the
        // non-consuming Tag annotation is ignored here — tags render verbatim.
        Span::Tag { .. } => {}
        Span::Link(link) => emit_link(link.inner, link.is_embed, &s[link.range], resolve, &mut out),
    });
    out
}

/// Emit the HTML for one scanned `[[…]]` / `![[…]]` span. `inner` is the text
/// between the brackets, `is_embed` selects `<img>` vs `<a>`, and `raw` is the
/// whole matched source (`![[…]]` / `[[…]]`) used to pass an empty-target link
/// through verbatim. Every interpolated value (`href`, `alias`, `target`) is
/// html-escaped, so a space or paren in a path — or a `]`/`(` in a crafted
/// alias — can neither break the markup nor inject an attacker-chosen
/// destination. Unresolved targets keep their styled `embed-unresolved` /
/// `wikilink-unresolved` placeholders.
fn emit_link(
    inner: &str,
    is_embed: bool,
    raw: &str,
    resolve: &impl Fn(&str) -> Option<String>,
    out: &mut String,
) {
    // Split alias (after the first `|`); `[[Target|Alias]]`.
    let (target, alias) = match inner.find('|') {
        Some(pipe) => (&inner[..pipe], Some(&inner[pipe + 1..])),
        None => (inner, None),
    };
    let mut target = target.trim();
    // `![[img.png#invert]]` / `![[img.png#invert|300]]`: a dark-mode display
    // hint, not part of the file name. Only honored on image targets so a note
    // embed of a heading literally named "invert" keeps its anchor.
    let mut invert = false;
    if is_embed {
        if let Some(t) = target.strip_suffix("#invert") {
            if is_image_target(t.trim_end()) {
                target = t.trim_end();
                invert = true;
            }
        }
    }
    // No `|alias`: the visible/alt text is the target, minus any `#invert`.
    let alias = alias.unwrap_or(target).trim();
    if target.is_empty() {
        // `[[]]` / `![[|x]]` — not a valid link; emit the source verbatim.
        out.push_str(raw);
        return;
    }
    match resolve(target) {
        Some(href) => {
            if is_embed {
                out.push_str(&format!(
                    "<img src=\"{}\" alt=\"{}\"{}>",
                    html_escape(&href),
                    html_escape(alias),
                    if invert { " class=\"img-invert\"" } else { "" }
                ));
            } else {
                out.push_str(&format!(
                    "<a href=\"{}\">{}</a>",
                    html_escape(&href),
                    html_escape(alias)
                ));
            }
        }
        None => {
            if is_embed {
                // `<span>` (not `<a>`) so it isn't clickable as a link; the
                // frontend can swap it for a "create this file" affordance.
                out.push_str(&format!(
                    "<span class=\"embed-unresolved\" data-embed=\"{}\">{}</span>",
                    html_escape(target),
                    html_escape(alias)
                ));
            } else {
                out.push_str(&format!(
                    "<a href=\"#\" data-wikilink=\"{}\" class=\"wikilink-unresolved\">{}</a>",
                    html_escape(target),
                    html_escape(alias)
                ));
            }
        }
    }
}

/// True when `target` names a raster/vector image by extension (case-insensitive).
fn is_image_target(target: &str) -> bool {
    const EXTS: [&str; 9] = [
        "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "avif", "ico",
    ];
    target
        .rsplit_once('.')
        .is_some_and(|(_, ext)| EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Find a `%%` that is exactly two percent signs (not part of a longer run),
/// at or after `from`. `%%%%` therefore never opens-and-closes a comment that
/// could swallow the document (Obsidian 1.13.2).
fn find_comment_marker(s: &str, from: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = from;
    while i + 1 < b.len() {
        if b[i] == b'%' {
            let mut j = i;
            while j < b.len() && b[j] == b'%' {
                j += 1;
            }
            if j - i == 2 {
                return Some(i);
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

/// Remove `%%comment%%` regions. Skipped entirely when the non-code markers are
/// unbalanced so a stray `%%` cannot hide the rest of the note. Fenced and
/// inline code are left alone.
fn strip_comments(s: &str) -> String {
    if find_comment_marker(s, 0).is_none() {
        return s.to_string();
    }
    // Mask code regions so markers inside them are ignored: an odd number of
    // `%%` inside code must NOT abort stripping real `%%comment%%` in prose.
    let mut out = String::with_capacity(s.len());
    let mut in_comment = false;
    let mut code_ranges: Vec<(usize, usize)> = Vec::new();
    code_regions(s, &mut code_ranges);
    let in_code = |p: usize| code_ranges.iter().any(|&(a, b)| p >= a && p < b);
    let mut pos = 0;
    let mut from = 0;
    while let Some(p) = find_comment_marker(s, from) {
        from = p + 2;
        if in_code(p) {
            continue;
        }
        if !in_comment {
            out.push_str(&s[pos..p]);
        }
        in_comment = !in_comment;
        pos = p + 2;
    }
    if in_comment {
        // Unbalanced once code markers were excluded: restore the original.
        return s.to_string();
    }
    out.push_str(&s[pos..]);
    out
}

/// Byte ranges of fenced blocks and inline code spans in `s`.
fn code_regions(s: &str, out: &mut Vec<(usize, usize)>) {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let ls = i == 0 || b[i - 1] == b'\n';
        if ls && (s[i..].starts_with("```") || s[i..].starts_with("~~~")) {
            let fc = &s[i..i + 3];
            let mut j = i;
            let mut end = s.len();
            while j < s.len() {
                let nl = s[j..].find('\n').map(|n| j + n + 1).unwrap_or(s.len());
                if j > i && s[j..nl].starts_with(fc) {
                    end = nl;
                    break;
                }
                j = nl;
            }
            out.push((i, end));
            i = end;
        } else if b[i] == b'`' {
            let end = s[i + 1..]
                .find(['`', '\n'])
                .filter(|&n| b[i + 1 + n] == b'`')
                .map(|n| i + 2 + n);
            match end {
                Some(e) => {
                    out.push((i, e));
                    i = e;
                }
                None => i += 1,
            }
        } else {
            i += 1;
        }
    }
}

/// Turn Obsidian-style `|200` / `|200x100` alt-text size hints on `<img>` into
/// `width`/`height` attributes (`![[a.png|200]]`, `![alt|200](url)`,
/// `![200](url)`). The size token is removed from the alt text.
fn apply_image_sizes(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<img ") {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let Some(end) = after.find('>') else {
            out.push_str(after);
            return out;
        };
        out.push_str(&size_img_tag(&after[..end]));
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn size_img_tag(tag: &str) -> String {
    let Some(a) = tag.find("alt=\"") else {
        return tag.to_string();
    };
    let vs = a + 5;
    let Some(len) = tag[vs..].find('"') else {
        return tag.to_string();
    };
    let alt = &tag[vs..vs + len];
    let (text, size) = match alt.rsplit_once('|') {
        Some((t, s)) => (t, s),
        None => ("", alt),
    };
    let (w, h) = match size.split_once('x') {
        Some((w, h)) => (w, Some(h)),
        None => (size, None),
    };
    let digits = |x: &str| !x.is_empty() && x.len() <= 5 && x.bytes().all(|c| c.is_ascii_digit());
    if !digits(w) || h.is_some_and(|h| !digits(h)) {
        return tag.to_string();
    }
    let mut new = String::new();
    new.push_str(&tag[..vs]);
    new.push_str(text);
    new.push_str(&tag[vs + len..]);
    new.push_str(&format!(" width=\"{w}\""));
    if let Some(h) = h {
        new.push_str(&format!(" height=\"{h}\""));
    }
    new
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
