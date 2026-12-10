//! Clipboard HTML -> Markdown for the editor paste handler
//! (`src/js/editor/paste-handler.js::_htmlToMarkdown`).
//!
//! Clipboard HTML is untrusted input. The JS side runs `_sanitizePastedHtml`
//! before invoking this and keeps the vendored Turndown bundle as the
//! fallback, so any `Err` here just routes the paste to Turndown. The
//! converter is pure (no filesystem, no vault state); it carries its own
//! recursion cap (`html_to_md::MAX_DEPTH`) and is pinned against deep
//! nesting by its hostile tests. html5ever itself is not: its tree builder
//! does O(depth) scope checks per block tag, so deep block nesting costs
//! O(n^2) (minutes for 100k `<div>` in a debug build). `nesting_depth_exceeds`
//! refuses such input up front in linear time.

use jasper_import::html_to_md::{html_to_markdown_with_options, HtmlToMarkdownOptions};

use crate::VaultError;

/// Mirrors `_MAX_HTML_PASTE_BYTES` in `paste-handler.js`. The JS check counts
/// UTF-16 code units; this one counts UTF-8 bytes, so a non-ASCII paste near
/// the limit can pass JS and be refused here. That only sends it to the
/// Turndown fallback, which is the safe direction.
pub const MAX_PASTE_HTML_BYTES: usize = 2 * 1024 * 1024;

/// Deepest element nesting accepted. Real pages and web clips nest 40-70
/// wrappers; past `html_to_md::MAX_DEPTH` (256) the converter flattens
/// anyway. At this depth html5ever's quadratic cost is well under a second.
pub const MAX_PASTE_NESTING: usize = 4096;

/// Void elements never take children.
const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Elements whose end tag is optional: the parser closes them implicitly
/// (`<p>`, `<li>`, `<td>`, ...), so unclosed runs of them do not nest. Not
/// counting them avoids rejecting long, legal lists of unclosed items; the
/// containers that do nest them (`ul`, `table`, ...) are still counted.
const OPTIONAL_END_TAGS: &[&str] = &[
    "p", "li", "dt", "dd", "option", "optgroup", "tr", "td", "th", "thead", "tbody", "tfoot",
    "colgroup", "caption", "rb", "rt", "rtc", "rp",
];

/// Linear-time over-approximation of the element nesting depth html5ever
/// will build, returning true once it passes `limit`. Close tags pop back to
/// their matching open tag the way the tree builder does, and a close tag
/// with no open match is ignored (as the parser ignores it), so stray close
/// tags cannot hide depth. Mis-counting only ever routes a paste to the
/// Turndown fallback; it never changes the conversion.
pub(crate) fn nesting_depth_exceeds(html: &str, limit: usize) -> bool {
    let bytes = html.as_bytes();
    // Lowercased names: the parser matches tags case-insensitively.
    let mut stack: Vec<String> = Vec::new();
    let mut open: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut i = 0usize;
    while let Some(off) = bytes[i..].iter().position(|&b| b == b'<') {
        i += off;
        let rest = &bytes[i..];
        if rest.starts_with(b"<!--") {
            match find(rest, b"-->") {
                Some(end) => i += end + 3,
                None => return false,
            }
            continue;
        }
        let mut j = i + 1;
        let is_close = bytes.get(j) == Some(&b'/');
        if is_close {
            j += 1;
        }
        let name_start = j;
        while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'-') {
            j += 1;
        }
        // Scan to the tag's `>`, skipping quoted attribute values.
        let mut k = j;
        let mut quote: Option<u8> = None;
        while k < bytes.len() {
            match (quote, bytes[k]) {
                (Some(q), b) if b == q => quote = None,
                (None, b'"' | b'\'') => quote = Some(bytes[k]),
                (None, b'>') => break,
                _ => {}
            }
            k += 1;
        }
        if j == name_start {
            // `<!doctype>`, `<?pi>`, `</>` or a literal `<`.
            i = if matches!(bytes.get(i + 1), Some(b'!' | b'?')) {
                k
            } else {
                i + 1
            };
            continue;
        }
        if k >= bytes.len() {
            return false;
        }
        // Tag names are ASCII here, so this slice is on char boundaries.
        let name = html[name_start..j].to_ascii_lowercase();
        let tag = |list: &[&str]| list.contains(&name.as_str());
        if is_close {
            if open.get(&name).copied().unwrap_or(0) > 0 {
                while let Some(top) = stack.pop() {
                    if let Some(n) = open.get_mut(&top) {
                        *n -= 1;
                    }
                    if top == name {
                        break;
                    }
                }
            }
        } else if bytes[k - 1] != b'/' && !tag(VOID_TAGS) && !tag(OPTIONAL_END_TAGS) {
            *open.entry(name.clone()).or_insert(0) += 1;
            stack.push(name);
            if stack.len() > limit {
                return true;
            }
        }
        i = k + 1;
    }
    false
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Size-checked conversion, split out so tests can exercise it without a
/// Tauri runtime.
pub(crate) fn convert_paste_html(html: &str) -> Result<String, VaultError> {
    if html.len() > MAX_PASTE_HTML_BYTES {
        return Err(VaultError::Io(format!(
            "pasted html too large: {} bytes (max {MAX_PASTE_HTML_BYTES})",
            html.len()
        )));
    }
    if nesting_depth_exceeds(html, MAX_PASTE_NESTING) {
        return Err(VaultError::Io(format!(
            "pasted html nests deeper than {MAX_PASTE_NESTING} elements"
        )));
    }
    Ok(html_to_markdown_with_options(
        html,
        &HtmlToMarkdownOptions::default(),
    ))
}

/// Convert sanitized clipboard HTML to Markdown off the UI thread.
///
/// `async` + `spawn_blocking`: a sync Tauri command runs on the main thread,
/// which is exactly the stall this command exists to remove. Tokio blocking
/// threads get a 2 MiB stack, the size the converter's depth cap is sized
/// and tested against.
#[tauri::command]
pub async fn paste_html_to_markdown(html: String) -> Result<String, VaultError> {
    // Reject before handing the string to a worker thread.
    if html.len() > MAX_PASTE_HTML_BYTES {
        return convert_paste_html(&html);
    }
    tokio::task::spawn_blocking(move || convert_paste_html(&html))
        .await
        .map_err(|e| VaultError::Io(format!("paste conversion worker failed: {e}")))?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run on a thread with the 2 MiB stack tokio blocking workers get, so a
    /// recursion regression aborts the test instead of only production.
    fn on_worker_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(f)
            .expect("spawn")
            .join()
            .expect("converter thread panicked")
    }

    #[test]
    fn converts_list_link_and_table() {
        let html = "<ul><li>one</li><li>two</li></ul>\
                    <p><a href=\"https://example.com\">site</a></p>\
                    <table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table>";
        let md = convert_paste_html(html).expect("converts");
        assert!(md.contains("one") && md.contains("two"), "{md}");
        assert!(
            md.lines()
                .filter(|l| l.trim_start().starts_with("- "))
                .count()
                >= 2
                || md
                    .lines()
                    .filter(|l| l.trim_start().starts_with("* "))
                    .count()
                    >= 2,
            "list items: {md}"
        );
        assert!(md.contains("[site](https://example.com)"), "{md}");
        assert!(md.contains("| A | B |"), "{md}");
        assert!(md.contains("| 1 | 2 |"), "{md}");
    }

    #[test]
    fn oversized_input_is_rejected() {
        let html = "a".repeat(MAX_PASTE_HTML_BYTES + 1);
        let err = convert_paste_html(&html).expect_err("over the cap");
        assert!(
            matches!(err, VaultError::Io(ref m) if m.contains("too large")),
            "{err}"
        );
        // Exactly at the cap is accepted.
        let html = "a".repeat(MAX_PASTE_HTML_BYTES);
        assert!(convert_paste_html(&html).is_ok());
    }

    fn nested(open: &str, close: &str, depth: usize) -> String {
        format!("{}deep{}", open.repeat(depth), close.repeat(depth))
    }

    #[test]
    fn hundred_thousand_nested_divs_are_refused_fast() {
        let started = std::time::Instant::now();
        let err = on_worker_stack(|| {
            let html = nested("<div>", "</div>", 100_000);
            assert!(html.len() <= MAX_PASTE_HTML_BYTES);
            convert_paste_html(&html)
        })
        .expect_err("refused by the nesting pre-check");
        assert!(
            matches!(err, VaultError::Io(ref m) if m.contains("nests deeper")),
            "{err}"
        );
        // Before the pre-check this took ~270 s in a debug build.
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn nesting_at_the_limit_converts_on_a_worker_stack() {
        let md =
            on_worker_stack(|| convert_paste_html(&nested("<div>", "</div>", MAX_PASTE_NESTING)))
                .expect("at the limit converts");
        assert!(md.contains("deep"), "{md}");
    }

    #[test]
    fn depth_scan_follows_the_parser() {
        let lim = 3;
        // Siblings do not nest.
        assert!(!nesting_depth_exceeds(&"<div></div>".repeat(100), lim));
        assert!(nesting_depth_exceeds(&nested("<div>", "</div>", 4), lim));
        assert!(!nesting_depth_exceeds(&nested("<div>", "</div>", 3), lim));
        // Case-insensitive close matching.
        assert!(!nesting_depth_exceeds(&"<DIV></div>".repeat(10), lim));
        // Stray close tags the parser ignores cannot hide depth.
        assert!(nesting_depth_exceeds(&"<div></span>".repeat(4), lim));
        // A close tag pops everything above its match, as the parser does.
        assert!(!nesting_depth_exceeds(&"<div><b><i></div>".repeat(10), lim));
        // Void, self-closing, optional-end, comments and quoted `>` are inert.
        assert!(!nesting_depth_exceeds(
            &"<br><img src=x><span/>".repeat(10),
            lim
        ));
        assert!(!nesting_depth_exceeds(&"<li>item<p>para".repeat(1000), lim));
        assert!(!nesting_depth_exceeds(
            &"<!-- <div><div><div><div> -->".repeat(5),
            lim
        ));
        assert!(!nesting_depth_exceeds(
            r#"<a title="<div><div><div><div>">x</a>"#,
            lim
        ));
        // Containers of optional-end items still count.
        assert!(nesting_depth_exceeds(
            &nested("<ul><li>", "</li></ul>", 4),
            lim
        ));
        // Malformed tails do not panic.
        assert!(!nesting_depth_exceeds("<div <!-- <a href=\"", lim));
        assert!(!nesting_depth_exceeds(
            "a < b <3 </> <!doctype html> \u{e9}<",
            lim
        ));
    }

    #[test]
    fn async_command_converts_and_rejects() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .build()
            .expect("runtime");
        let md = rt
            .block_on(paste_html_to_markdown("<p><em>hi</em></p>".into()))
            .expect("converts");
        assert_eq!(md.trim(), "_hi_");
        let big = "a".repeat(MAX_PASTE_HTML_BYTES + 1);
        assert!(rt.block_on(paste_html_to_markdown(big)).is_err());
    }
}
