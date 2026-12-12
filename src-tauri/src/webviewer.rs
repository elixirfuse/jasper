//! Web Viewer core: label/URL validation and Reader Mode HTTP fetch + HTML
//! extraction/sanitization (`ureq` + `ammonia`).

use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

use serde::Serialize;
use tauri::Url;

const MAX_READER_BYTES: usize = 5 * 1024 * 1024;
const READER_TIMEOUT_SECS: u64 = 15;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReaderPage {
    pub url: String,
    pub title: String,
    pub html: String,
}

/// Validate a child webview label (`wv-...`, bounded ASCII).
pub fn validate_label(label: &str) -> Result<(), String> {
    if !label.starts_with("wv-") || label.len() < 4 || label.len() > 56 {
        return Err("invalid webviewer label".into());
    }
    if !label
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("invalid characters in webviewer label".into());
    }
    Ok(())
}

/// Validate a URL destined for a Web Viewer child webview (`http`, `https`, or `about:blank`).
pub fn validate_web_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty URL".into());
    }
    if jasper_core::nav_policy::contains_obfuscated_uri_chars(trimmed) {
        return Err("obfuscated URL rejected".into());
    }
    let parsed = Url::parse(trimmed).map_err(|e| format!("invalid URL: {e}"))?;
    if parsed.as_str() == "about:blank" {
        return Ok(parsed);
    }
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("unsupported URL scheme: {}", parsed.scheme()));
    }
    if parsed.host_str().is_none_or(|h| h == "tauri.localhost") {
        return Err("internal host rejected".into());
    }
    Ok(parsed)
}

/// True for addresses on the public internet. Loopback, private, link-local
/// (cloud metadata lives there) and other reserved ranges are refused.
fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(a == 0
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || (a == 100 && (64..128).contains(&b)))
        }
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_public_ip(IpAddr::V4(v4)),
            None => {
                let first = v6.segments()[0];
                !(v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || (first & 0xfe00) == 0xfc00
                    || (first & 0xffc0) == 0xfe80)
            }
        },
    }
}

fn resolve_public(netloc: &str) -> std::io::Result<Vec<SocketAddr>> {
    let addrs: Vec<SocketAddr> = netloc
        .to_socket_addrs()?
        .filter(|a| is_public_ip(a.ip()))
        .collect();
    if addrs.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "reader mode does not fetch local or private network addresses",
        ));
    }
    Ok(addrs)
}

/// Fetch `url` via `ureq` (no webview cookies, 15s timeout, 5 MB cap), extract
/// `<title>` and main content block, strip non-article blocks, and sanitize
/// via `ammonia`.
pub fn fetch_reader_page(raw_url: &str) -> Result<ReaderPage, String> {
    let url = validate_web_url(raw_url)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("reader mode requires an http or https URL".into());
    }
    // The resolver runs for the first hop and every redirect, so the policy
    // applies to the address actually connected to (no DNS rebinding gap).
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(READER_TIMEOUT_SECS))
        .resolver(resolve_public)
        .build();
    let resp = agent
        .get(url.as_str())
        .set("User-Agent", "Mozilla/5.0 JasperReader/1.0")
        .call()
        .map_err(|e| format!("fetch failed: {e}"))?;

    let final_url = resp.get_url().to_owned();
    let mut buf = Vec::with_capacity(64 * 1024);
    resp.into_reader()
        .take((MAX_READER_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("read failed: {e}"))?;
    if buf.len() > MAX_READER_BYTES {
        return Err("page exceeds 5 MB reader limit".into());
    }
    let raw_html = String::from_utf8_lossy(&buf);
    Ok(extract_and_sanitize(&final_url, &raw_html))
}

/// Pure extraction + sanitization of an HTML document into [`ReaderPage`].
pub fn extract_and_sanitize(url: &str, raw_html: &str) -> ReaderPage {
    let title = extract_tag_text(raw_html, "title")
        .map(|s| decode_basic_entities(s.trim()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| url.to_owned());

    let candidate = extract_tag_block(raw_html, "article")
        .or_else(|| extract_tag_block(raw_html, "main"))
        .or_else(|| extract_tag_block(raw_html, "body"))
        .unwrap_or(raw_html);

    let mut clean_html = ammonia::Builder::default()
        .rm_tags(["nav", "footer", "aside", "form"])
        .add_clean_content_tags(["nav", "footer", "aside", "form", "noscript"])
        .url_relative(ammonia::UrlRelative::PassThrough)
        .clean(candidate)
        .to_string();

    if clean_html.trim().is_empty() {
        clean_html = ammonia::Builder::default().clean(raw_html).to_string();
    }

    ReaderPage {
        url: url.to_owned(),
        title,
        html: clean_html,
    }
}

fn extract_tag_text<'a>(html: &'a str, tag: &str) -> Option<&'a str> {
    let lower = html.to_ascii_lowercase();
    let open_pat = format!("<{tag}");
    let start_tag = lower.find(&open_pat)?;
    let gt = lower[start_tag..].find('>')? + start_tag + 1;
    let close_pat = format!("</{tag}>");
    let end = lower[gt..].find(&close_pat)? + gt;
    Some(&html[gt..end])
}

fn extract_tag_block<'a>(html: &'a str, tag: &str) -> Option<&'a str> {
    let lower = html.to_ascii_lowercase();
    let open_pat = format!("<{tag}");
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(&open_pat) {
        let idx = pos + rel;
        let next = lower.as_bytes().get(idx + open_pat.len()).copied();
        if matches!(next, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')) {
            let gt = lower[idx..].find('>')? + idx + 1;
            let close_pat = format!("</{tag}>");
            if let Some(end_rel) = lower[gt..].rfind(&close_pat) {
                return Some(&html[gt..gt + end_rel]);
            }
        }
        pos = idx + open_pat.len();
    }
    None
}

fn decode_basic_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn reader_refuses_local_and_private_destinations() {
        for bad in [
            "127.0.0.1",
            "10.0.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
        ] {
            assert!(!super::is_public_ip(bad.parse().unwrap()), "{bad}");
        }
        for ok in ["1.1.1.1", "93.184.216.34", "2606:4700:4700::1111"] {
            assert!(super::is_public_ip(ok.parse().unwrap()), "{ok}");
        }
        assert!(super::fetch_reader_page("http://127.0.0.1:9/").is_err());
        assert!(super::resolve_public("localhost:80").is_err());
    }

    use super::*;

    #[test]
    fn validates_labels_and_web_urls() {
        assert!(validate_label("wv-leaf-1").is_ok());
        assert!(validate_label("main").is_err());
        assert!(validate_label("wv-../bad").is_err());

        assert!(validate_web_url("https://example.com/path").is_ok());
        assert!(validate_web_url("about:blank").is_ok());
        assert!(validate_web_url("file:///etc/passwd").is_err());
        assert!(validate_web_url("javascript:alert(1)").is_err());
        assert!(validate_web_url("tauri://localhost").is_err());
    }

    #[test]
    fn extract_and_sanitize_keeps_article_and_strips_scripts() {
        let html = r#"
          <html><head><title>Hello &amp; World</title></head>
          <body>
            <nav><a href="/">Home</a></nav>
            <article>
              <h1>Heading</h1>
              <p onclick="alert(1)">Body text</p>
              <script>evil()</script>
            </article>
            <footer>Copyright</footer>
          </body></html>
        "#;
        let page = extract_and_sanitize("https://example.com", html);
        assert_eq!(page.title, "Hello & World");
        assert!(page.html.contains("<h1>Heading</h1>"));
        assert!(page.html.contains("<p>Body text</p>"));
        assert!(!page.html.contains("evil()"));
        assert!(!page.html.contains("onclick"));
        assert!(!page.html.contains("Copyright"));
    }
}
