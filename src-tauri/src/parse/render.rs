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

    let opts = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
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

/// Single-pass rewrite of `![[embed]]` and `[[wikilink]]` syntax to HTML,
/// skipping fenced/inline code. One scan handles both forms: at each position
/// an `![[` opens an embed and a bare `[[` opens a wikilink, and the embed arm
/// is checked first so the leading `!` is consumed before the `[[` arm can see
/// it. This removes the previous two-pass (embeds-then-wikilinks) design and,
/// with it, the duplicated code-skip state machine that had already drifted
/// once into disagreeing about "what counts as in code".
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
/// Unresolved targets keep their styled `embed-unresolved` /
/// `wikilink-unresolved` placeholders (already raw HTML, already escaped).
fn preprocess_links(s: &str, resolve: &impl Fn(&str) -> Option<String>) -> String {
    // Byte-index scan over `s`. `i` advances one BYTE per step, but we never
    // push a raw byte onto `out` — instead we push whole `&s[a..b]` slices,
    // which Rust requires to land on UTF-8 char boundaries. This holds because
    // every multi-byte UTF-8 sequence has its continuation bytes with the high
    // bit set (≥ 0x80), so they never match any of the ASCII delimiters
    // (`!`, `[`, `]`, `` ` ``, `~`, `\n`) this scanner keys on — meaning `i`
    // only ever stops at ASCII char boundaries, which are always valid UTF-8
    // boundaries. Slicing `s` between any two such stops is always safe.
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(s.len() + 64);
    let mut i = 0;
    let mut in_inline_code = false;
    let mut in_fenced_code = false;
    // Fence char of the currently-open block fence (b'`' or b'~'); only
    // meaningful while `in_fenced_code` is true. Kept across loop iterations
    // so the close-detection arm matches the same char the opener used.
    let mut fence_char = 0u8;

    while i < len {
        // Inside a fenced block, copy line-by-line and watch for the matching
        // close fence at a line start; everything else (including literal
        // `![[embeds]]` / `[[wikilinks]]`) passes through verbatim.
        if in_fenced_code {
            let line_end = {
                let mut j = i;
                while j < len && bytes[j] != b'\n' {
                    j += 1;
                }
                j
            };
            let is_close = line_end - i >= 3
                && bytes[i] == fence_char
                && bytes[i + 1] == fence_char
                && bytes[i + 2] == fence_char;
            let mut after = line_end;
            if after < len && bytes[after] == b'\n' {
                after += 1;
            }
            out.push_str(&s[i..after]);
            i = after;
            if is_close {
                in_fenced_code = false;
            }
            continue;
        }

        // Fenced code block opener (``` or ~~~) — only at a LINE START. A
        // triple-backtick mid-line is inline code (handled below), not a block
        // fence; without this guard an inline ```code``` would flip the scanner
        // into fenced mode with no same-line close and silently stop rewriting
        // the rest of the document.
        let at_line_start = i == 0 || bytes[i - 1] == b'\n';
        if at_line_start
            && !in_inline_code
            && i + 2 < len
            && ((bytes[i] == b'`' && bytes[i + 1] == b'`' && bytes[i + 2] == b'`')
                || (bytes[i] == b'~' && bytes[i + 1] == b'~' && bytes[i + 2] == b'~'))
        {
            fence_char = bytes[i];
            in_fenced_code = true;
            // Emit the opening fence line verbatim (fence + any info string).
            let mut j = i + 3;
            while j < len && bytes[j] != b'\n' {
                j += 1;
            }
            if j < len && bytes[j] == b'\n' {
                j += 1;
            }
            out.push_str(&s[i..j]);
            i = j;
            continue;
        }

        // Inline code span toggle.
        if bytes[i] == b'`' {
            in_inline_code = !in_inline_code;
            out.push('`');
            i += 1;
            continue;
        }
        if in_inline_code {
            let next = next_char_boundary(s, i);
            out.push_str(&s[i..next]);
            i = next;
            continue;
        }

        // `![[Target]]` embed — checked before the bare `[[` arm so the leading
        // `!` is consumed here.
        if i + 2 < len && bytes[i] == b'!' && bytes[i + 1] == b'[' && bytes[i + 2] == b'[' {
            if let Some(consumed) = rewrite_link(s, i + 3, resolve, true, &mut out) {
                i = consumed;
                continue;
            }
            // No closing `]]` — emit the `![[` literally and continue past it.
            out.push_str("![[");
            i += 3;
            continue;
        }

        // `[[Target]]` wikilink.
        if i + 1 < len && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            if let Some(consumed) = rewrite_link(s, i + 2, resolve, false, &mut out) {
                i = consumed;
                continue;
            }
            out.push_str("[[");
            i += 2;
            continue;
        }

        // Default: advance one UTF-8 char and copy it through.
        let next = next_char_boundary(s, i);
        out.push_str(&s[i..next]);
        i = next;
    }

    out
}

/// Rewrite one `[[…]]` / `![[…]]` body whose inner text starts at `inner_start`
/// (the byte just past the opening brackets). `is_embed` selects `<img>` vs
/// `<a>`. On a valid `…]]` close, appends the rewritten HTML (or the literal
/// source for an empty target) to `out` and returns the byte index just past
/// the closing `]]`. Returns `None` when there is no closing `]]`, so the
/// caller can emit the opener literally.
///
/// Every interpolated value (`href`, `alias`, `target`) is html-escaped, so a
/// space or paren in a path — or a `]`/`(` in a crafted alias — can neither
/// break the markup nor inject an attacker-chosen destination.
fn rewrite_link(
    s: &str,
    inner_start: usize,
    resolve: &impl Fn(&str) -> Option<String>,
    is_embed: bool,
    out: &mut String,
) -> Option<usize> {
    let close = s[inner_start..].find("]]")?;
    let end = inner_start + close + 2;
    let inner = &s[inner_start..inner_start + close];
    // Split alias (after the first `|`); `[[Target|Alias]]`.
    let (target, alias) = match inner.find('|') {
        Some(pipe) => (&inner[..pipe], &inner[pipe + 1..]),
        None => (inner, inner),
    };
    let target = target.trim();
    let alias = alias.trim();
    if target.is_empty() {
        // `[[]]` / `![[|x]]` — not a valid link; emit the source verbatim,
        // including the opening brackets the caller has not emitted yet.
        out.push_str(if is_embed { "![[" } else { "[[" });
        out.push_str(&s[inner_start..end]);
        return Some(end);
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
    Some(end)
}

/// Advance `i` to the next UTF-8 character boundary in `s`. `i` must already
/// be on a char boundary. Used by `preprocess_links` to step over multibyte
/// characters one codepoint at a time without pushing raw bytes onto `out`.
fn next_char_boundary(s: &str, i: usize) -> usize {
    // s[i..] is a valid str slice; its first char's UTF-8 length advances us.
    match s[i..].chars().next() {
        Some(c) => i + c.len_utf8(),
        None => i,
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
