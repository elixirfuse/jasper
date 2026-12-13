//! Untrusted-CSS guards for themes, snippets, and plugin stylesheets.
//!
//! Two policies, one decoder:
//! - [`contains_remote_reference`] (reject mode): themes/snippets refuse the
//!   whole file, matching Obsidian's "no remote resources" theme policy.
//! - [`sanitize_css`] (rewrite mode): plugin `styles.css` keeps loading but
//!   remote fetch vectors are neutralized in place (formerly the regex scrub
//!   in `src/js/plugins/plugins.js`).
//!
//! Both are defense in depth: the webview CSP (no remote origin in
//! `img-src`/`font-src`/`style-src`/`connect-src`) is the real neutralizer.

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
    // The plugin sanitizer's own passes: if either would rewrite a `url()` or
    // an `image-set()` string, the file reaches something off-origin (bare
    // `image-set("https://…")`, a control-char prefix, `\\host`, another
    // scheme). `asset:` stays allowed here, as documented above.
    let safe = |t: &str| is_safe_target(t) || clean_target(t).starts_with("asset:");
    if neutralize_urls_with(&lower, &safe) != lower
        || neutralize_image_sets_with(&lower, &safe) != lower
    {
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

/// Lowercase, strip `/* */` comments, and decode CSS escapes so the
/// remote-reference scan sees what the CSS parser would.
pub fn normalize_css(css: &str) -> String {
    decode_css(css, EscapeMode::Any).to_ascii_lowercase()
}

/// Rewrite untrusted plugin CSS so it cannot fetch remote resources:
/// - `@import` rules are replaced by a marker comment;
/// - `url(...)` with a remote or unknown-scheme target becomes `url('')`;
/// - remote quoted targets inside `image-set(...)` become empty strings.
///
/// Local targets (relative, `#fragment`, `data:`, `jasper-vault:`) are kept so
/// plugins can ship bundled assets. Comments are stripped and hex/letter
/// escapes decoded first, so obfuscated forms are caught. Unterminated
/// constructs err safe (neutralized).
pub fn sanitize_css(css: &str) -> String {
    let s = decode_css(css, EscapeMode::HexAndLetters);
    let s = strip_imports(&s);
    let s = neutralize_urls(&s);
    neutralize_image_sets(&s)
}

const IMPORT_MARKER: &str = "/* @import removed by plugin CSS sanitizer */";

#[derive(Clone, Copy, PartialEq)]
enum EscapeMode {
    /// Decode every `\x` to `x` (reject mode: maximal visibility).
    Any,
    /// Decode hex escapes and `\<letter>` only; keep `\"` etc. verbatim so the
    /// rewritten stylesheet stays valid CSS.
    HexAndLetters,
}

fn decode_css(css: &str, mode: EscapeMode) -> String {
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
            if !hex.is_empty() {
                let cp = u32::from_str_radix(&hex, 16).ok();
                // NUL is dropped in rewrite mode so the output never carries it.
                let keep_nul = mode == EscapeMode::Any;
                if let Some(ch) = cp.filter(|&v| v != 0 || keep_nul).and_then(char::from_u32) {
                    out.push(ch);
                }
                if j < c.len() && c[j].is_whitespace() {
                    j += 1; // single whitespace terminator belongs to the escape
                }
                i = j;
            } else if mode == EscapeMode::Any || c[i + 1].is_ascii_alphabetic() {
                out.push(c[i + 1]);
                i += 2;
            } else {
                out.push(c[i]);
                out.push(c[i + 1]);
                i += 2;
            }
            continue;
        }
        out.push(c[i]);
        i += 1;
    }
    out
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

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn strip_imports(s: &str) -> String {
    // ASCII lowercasing preserves byte offsets, so indices map 1:1 onto `s`.
    let lower = s.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = String::with_capacity(s.len());
    let (mut last, mut from) = (0, 0);
    while let Some(rel) = lower[from..].find("@import") {
        let pos = from + rel;
        let after = pos + "@import".len();
        if after < bytes.len() && is_word_byte(bytes[after]) {
            from = after;
            continue;
        }
        let end = lower[after..].find(';').map_or(s.len(), |k| after + k + 1);
        out.push_str(&s[last..pos]);
        out.push_str(IMPORT_MARKER);
        last = end;
        from = end;
    }
    out.push_str(&s[last..]);
    out
}

/// Index just past the `)` closing a function whose argument starts at
/// `start`, honoring quotes and nested parens. `None` if unterminated.
fn find_close(bytes: &[u8], start: usize) -> Option<usize> {
    let (mut depth, mut quote, mut k) = (0usize, None::<u8>, start);
    while k < bytes.len() {
        let b = bytes[k];
        match quote {
            Some(_) if b == b'\\' => k += 1,
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'(' => depth += 1,
                b')' if depth == 0 => return Some(k + 1),
                b')' => depth -= 1,
                _ => {}
            },
        }
        k += 1;
    }
    None
}

fn unquote(arg: &str) -> &str {
    let a = arg.trim();
    let b = a.as_bytes();
    if b.len() >= 2 && (b[0] == b'"' || b[0] == b'\'') && b[b.len() - 1] == b[0] {
        &a[1..a.len() - 1]
    } else {
        a
    }
}

fn neutralize_urls(s: &str) -> String {
    neutralize_urls_with(s, &is_safe_target)
}

fn neutralize_urls_with(s: &str, safe: &dyn Fn(&str) -> bool) -> String {
    let lower = s.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let (mut last, mut from) = (0, 0);
    while let Some(rel) = lower[from..].find("url(") {
        let pos = from + rel;
        let arg_start = pos + 4;
        match find_close(s.as_bytes(), arg_start) {
            Some(end) => {
                if !safe(unquote(&s[arg_start..end - 1])) {
                    out.push_str(&s[last..pos]);
                    out.push_str("url('')");
                    last = end;
                }
                from = end;
            }
            None => {
                // Unterminated: drop the tail rather than guess where it ends.
                out.push_str(&s[last..pos]);
                out.push_str("url('')");
                last = s.len();
                break;
            }
        }
    }
    out.push_str(&s[last..]);
    out
}

fn neutralize_image_sets(s: &str) -> String {
    neutralize_image_sets_with(s, &is_safe_target)
}

fn neutralize_image_sets_with(s: &str, safe: &dyn Fn(&str) -> bool) -> String {
    let lower = s.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let (mut last, mut from) = (0, 0);
    while let Some(rel) = lower[from..].find("image-set(") {
        let inner_start = from + rel + "image-set(".len();
        let inner_end = find_close(s.as_bytes(), inner_start).map_or(s.len(), |e| e - 1);
        out.push_str(&s[last..inner_start]);
        out.push_str(&blank_unsafe_strings(&s[inner_start..inner_end], safe));
        last = inner_end;
        from = inner_end;
    }
    out.push_str(&s[last..]);
    out
}

/// Replace each quoted string whose content is an unsafe target with an empty
/// string of the same quote kind.
fn blank_unsafe_strings(inner: &str, safe: &dyn Fn(&str) -> bool) -> String {
    let bytes = inner.as_bytes();
    let mut out = String::with_capacity(inner.len());
    let (mut last, mut k) = (0, 0);
    while k < bytes.len() {
        let q = bytes[k];
        if q != b'"' && q != b'\'' {
            k += 1;
            continue;
        }
        let mut e = k + 1;
        while e < bytes.len() && bytes[e] != q {
            e += if bytes[e] == b'\\' { 2 } else { 1 };
        }
        let content_end = e.min(bytes.len());
        if !safe(&inner[k + 1..content_end]) {
            let quote = q as char;
            out.push_str(&inner[last..k]);
            out.push(quote);
            out.push(quote);
            last = (e + 1).min(bytes.len());
        }
        k = e + 1;
    }
    if last < inner.len() {
        out.push_str(&inner[last..]);
    }
    out
}

#[cfg(test)]
mod tests;
