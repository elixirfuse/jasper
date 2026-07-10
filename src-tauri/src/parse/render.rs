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
/// and `data-*` attribute prefixes so the unresolved-wikilink markup
/// (`data-wikilink`, `wikilink-unresolved`) the frontend relies on survives.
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
    let preprocessed = preprocess_links(markdown, &resolve_wikilink);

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
        | Options::ENABLE_MATH;
    let parser = Parser::new_ext(&preprocessed, opts);

    let mut html_output = String::with_capacity(preprocessed.len() + 128);
    pulldown_cmark::html::push_html(&mut html_output, parser);

    // Sanitize: strip raw HTML / event-handler attributes / dangerous URIs
    // before the string leaves the backend. This is the primary XSS gate;
    // the frontend re-sanitizes with DOMPurify as defense-in-depth. We keep
    // `class` and `data-*` attributes so frontend CSS hooks (broken-link
    // styling, embed selectors) survive the sanitize pass. Ammonia passes
    // relative URLs (e.g. `src="Notes/photo.png"`) through unchanged by
    // default, so the vault-relative `src` emitted by `preprocess_links`
    // reaches the frontend intact for its `jasper-vault://` rewrite.
    ammonia::Builder::default()
        .add_generic_attributes(&["class"])
        .add_generic_attribute_prefixes(&["data-"])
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
        .add_url_schemes(&["jasper-vault"])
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
        Some(pipe) => (&inner[..pipe], &inner[pipe + 1..]),
        None => (inner, inner),
    };
    let target = target.trim();
    let alias = alias.trim();
    if target.is_empty() {
        // `[[]]` / `![[|x]]` — not a valid link; emit the source verbatim.
        out.push_str(raw);
        return;
    }
    match resolve(target) {
        Some(href) => {
            if is_embed {
                out.push_str(&format!(
                    "<img src=\"{}\" alt=\"{}\">",
                    html_escape(&href),
                    html_escape(alias)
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

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
