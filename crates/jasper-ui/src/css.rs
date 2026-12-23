//! Untrusted-CSS guards for themes, snippets, and plugin stylesheets.
//!
//! Two policies, one pass (`css/scan.rs`):
//! - [`contains_remote_reference`] (reject mode): themes/snippets refuse the
//!   whole file, matching Obsidian's "no remote resources" theme policy.
//! - [`sanitize_css`] (rewrite mode): plugin `styles.css` keeps loading but
//!   remote fetch vectors are neutralized in place and nothing else changes.
//!
//! Both are defense in depth: the webview CSP (no remote origin in
//! `img-src`/`font-src`/`style-src`/`connect-src`) is the real neutralizer.

mod scan;

/// Whether untrusted CSS references a remote resource we refuse to load:
/// a CSS `@import`, or any `url(...)` whose target is off-origin
/// (`http:`, `https:`, or protocol-relative `//`). Whitespace- and
/// quote-tolerant. Relative, `data:`, `jasper-vault:`, and `asset:` targets
/// are allowed. Case-insensitive. Used to reject the WHOLE file (auditable)
/// rather than silently stripping parts of it.
pub fn contains_remote_reference(css: &str) -> bool {
    // Normalize first so comment/escape tricks (`@\69mport`, `url(/*x*/http:`)
    // can't hide a remote reference from the literal scan below.
    let lower = normalize_css(css);
    if lower.contains("@import") {
        return true;
    }
    // The plugin sanitizer's own pass, on the text as written: comments must
    // not be stripped first, or `content:"/*"` hides the rules after it.
    // `asset:` stays allowed here, as documented above.
    let safe = |t: &str| is_safe_target(t) || clean_target(t).starts_with("asset:");
    if scan::neutralize(css, IMPORT_MARKER, &safe) != css {
        return true;
    }
    let bytes = lower.as_bytes();
    let mut i = 0;
    while let Some(rel) = lower[i..].find("url(") {
        let mut j = i + rel + 4;
        while j < bytes.len() && (bytes[j] as char).is_whitespace() {
            j += 1;
        }
        if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
            j += 1;
            while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                j += 1;
            }
        }
        let arg = &lower[j..];
        if arg.starts_with("http:") || arg.starts_with("https:") || arg.starts_with("//") {
            return true;
        }
        i = i + rel + 4;
    }
    false
}

/// Rewrite untrusted plugin CSS so it cannot fetch remote resources:
/// - `@import` rules are replaced by a marker comment;
/// - `url(...)` with a remote or unknown-scheme target becomes `url('')`;
/// - remote quoted targets inside `image-set(...)` become empty strings.
///
/// Local targets (relative, `#fragment`, `data:`, `jasper-vault:`) are kept so
/// plugins can ship bundled assets. Everything else is returned byte for byte,
/// escapes and comments included. Unterminated constructs err safe.
pub fn sanitize_css(css: &str) -> String {
    scan::neutralize(css, IMPORT_MARKER, &is_safe_target)
}

const IMPORT_MARKER: &str = "/* @import removed by plugin CSS sanitizer */";

/// Lowercase, strip `/* */` comments, and decode every CSS escape (`\x` to `x`)
/// for the literal scan in [`contains_remote_reference`].
pub fn normalize_css(css: &str) -> String {
    let mut no_comments = String::with_capacity(css.len());
    let b: Vec<char> = css.chars().collect();
    let mut i = 0;
    while i < b.len() {
        if b[i] == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i < b.len() && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
            continue;
        }
        no_comments.push(b[i]);
        i += 1;
    }
    let c: Vec<char> = no_comments.chars().collect();
    let mut out = String::with_capacity(c.len());
    let mut i = 0;
    while i < c.len() {
        if c[i] == '\\' && i + 1 < c.len() {
            let mut j = i + 1;
            let mut hex = String::new();
            while j < c.len() && hex.len() < 6 && c[j].is_ascii_hexdigit() {
                hex.push(c[j]);
                j += 1;
            }
            if hex.is_empty() {
                out.push(c[i + 1]);
                i += 2;
                continue;
            }
            if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                out.push(ch);
            }
            if j < c.len() && c[j].is_whitespace() {
                j += 1; // single whitespace terminator belongs to the escape
            }
            i = j;
            continue;
        }
        out.push(c[i]);
        i += 1;
    }
    out.to_ascii_lowercase()
}

/// Classify a url()/image-set target. Mirrors the WHATWG URL parser enough to
/// err safe: tab/CR/LF are removed and `\` acts as `/`, so `ht\ntp://x` and
/// `\\evil/x` are seen as the remote URLs a browser would resolve.
fn is_safe_target(raw: &str) -> bool {
    let t = clean_target(raw);
    is_safe_clean_target(&t)
}

/// What the URL parser sees: leading/trailing C0 controls and spaces
/// stripped (a CSS escape `\1 ` survives `trim()`), tab/CR/LF removed, `\`
/// read as `/`, lowercased.
fn clean_target(raw: &str) -> String {
    raw.trim_matches(|c: char| c <= '\u{20}')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .map(|c| {
            if c == '\\' {
                '/'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect()
}

fn is_safe_clean_target(t: &str) -> bool {
    if t.is_empty() {
        return true;
    }
    if t.starts_with("//") || t.starts_with("http:") || t.starts_with("https:") {
        return false;
    }
    if let Some(colon) = t.find(':') {
        let scheme = &t[..colon];
        let is_scheme = scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
        if is_scheme && scheme != "data" && scheme != "jasper-vault" {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests;
