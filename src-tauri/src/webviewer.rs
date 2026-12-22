//! Web Viewer core: label/URL validation and Reader Mode HTTP fetch + HTML
//! extraction/sanitization (`ureq` + `ammonia`).

use std::io::Read;
use std::net::IpAddr;
use std::time::Duration;

use serde::Serialize;
use tauri::Url;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use ureq::ResponseExt;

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
    if parsed
        .host_str()
        .is_none_or(|h| h == "tauri.localhost" || crate::nav_policy::is_vault_media_host(h))
    {
        return Err("internal host rejected".into());
    }
    Ok(parsed)
}

/// True for addresses on the public internet. Loopback, private, link-local
/// (cloud metadata lives there) and other reserved ranges are refused.
pub(crate) fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(a == 0
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || (a == 100 && (64..128).contains(&b))
                // 198.18.0.0/15 (benchmarking, often used internally) and
                // 240.0.0.0/4 (reserved, includes broadcast).
                || (a == 198 && (b == 18 || b == 19))
                || a >= 240)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped().or_else(|| embedded_v4(v6)) {
                return is_public_ip(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00
                || (seg[0] & 0xffc0) == 0xfe80
                // 64:ff9b:1::/48, local-use NAT64: translates to private space.
                || (seg[0] == 0x64 && seg[1] == 0xff9b && seg[2] == 1))
        }
    }
}

/// The IPv4 address a gateway connects to for a NAT64 (`64:ff9b::/96`) or
/// 6to4 (`2002::/16`) address. Judged as that IPv4 address.
fn embedded_v4(v6: std::net::Ipv6Addr) -> Option<std::net::Ipv4Addr> {
    let s = v6.segments();
    let v4 = |hi: u16, lo: u16| {
        let [a, b] = hi.to_be_bytes();
        let [c, d] = lo.to_be_bytes();
        std::net::Ipv4Addr::new(a, b, c, d)
    };
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        Some(v4(s[6], s[7]))
    } else if s[0] == 0x2002 {
        Some(v4(s[1], s[2]))
    } else {
        None
    }
}

/// ureq's own resolver, with every non-public address dropped. It runs for
/// the first hop and every redirect, so the policy applies to the address
/// actually connected to (no DNS rebinding gap). Proxies are off
/// (`http_agent`), so nothing else resolves a host.
#[derive(Debug, Default)]
pub(crate) struct PublicResolver(DefaultResolver);

impl Resolver for PublicResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let all = self.0.resolve(uri, config, timeout)?;
        let mut public = self.empty();
        for addr in all.iter().filter(|a| is_public_ip(a.ip())) {
            public.push(*addr);
        }
        if public.is_empty() {
            return Err(ureq::Error::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "reader mode does not fetch local or private network addresses",
            )));
        }
        Ok(public)
    }
}

fn reader_agent() -> ureq::Agent {
    let config = crate::http_agent::config()
        .timeout_global(Some(Duration::from_secs(READER_TIMEOUT_SECS)))
        .user_agent("Mozilla/5.0 JasperReader/1.0")
        .build();
    ureq::Agent::with_parts(config, DefaultConnector::new(), PublicResolver::default())
}

/// Fetch `url` via `ureq` (no webview cookies, 15s timeout, 5 MB cap), extract
/// `<title>` and main content block, strip non-article blocks, and sanitize
/// via `ammonia`.
pub fn fetch_reader_page(raw_url: &str) -> Result<ReaderPage, String> {
    let url = validate_web_url(raw_url)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("reader mode requires an http or https URL".into());
    }
    // An error status is an error here, as it was under ureq 2.
    let resp = reader_agent()
        .get(url.as_str())
        .call()
        .map_err(|e| format!("fetch failed: {e}"))?;

    let final_url = resp.get_uri().to_string();
    // `into_reader` has no limit of its own: the `take` is the cap.
    let mut buf = Vec::with_capacity(64 * 1024);
    resp.into_body()
        .into_reader()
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

    // Relative URLs are made absolute against the page itself. Left as they
    // were, `href="/index.html"` resolved against the app origin and a click
    // reloaded the app. A base that does not parse drops relative URLs.
    let relative = || match ammonia::Url::parse(url) {
        Ok(base) => ammonia::UrlRelative::RewriteWithBase(base),
        Err(_) => ammonia::UrlRelative::Deny,
    };
    let mut clean_html = ammonia::Builder::default()
        .rm_tags(["nav", "footer", "aside", "form"])
        .add_clean_content_tags(["nav", "footer", "aside", "form", "noscript"])
        .url_relative(relative())
        .clean(candidate)
        .to_string();

    if clean_html.trim().is_empty() {
        clean_html = ammonia::Builder::default()
            .url_relative(relative())
            .clean(raw_html)
            .to_string();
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
            // Benchmarking (often internal), reserved, and IPv4 inside the
            // NAT64 and 6to4 prefixes (the gateway connects to that v4).
            "198.18.0.1",
            "198.19.255.254",
            "240.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "64:ff9b::7f00:1",
            "64:ff9b:1::a00:1",
            "2002:7f00:1::",
            "2002:a9fe:a9fe::1",
        ] {
            assert!(!super::is_public_ip(bad.parse().unwrap()), "{bad}");
        }
        for ok in [
            "1.1.1.1",
            "93.184.216.34",
            "2606:4700:4700::1111",
            "198.20.0.1",
            "64:ff9b::101:101",
        ] {
            assert!(super::is_public_ip(ok.parse().unwrap()), "{ok}");
        }
        assert!(super::fetch_reader_page("http://127.0.0.1:9/").is_err());
        assert!(super::fetch_reader_page("http://localhost:9/")
            .unwrap_err()
            .contains("local or private"));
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

    /// A relative link left as is resolves against the app origin: a click on
    /// `/index.html` in reader mode reloaded the app. Links and images are
    /// made absolute against the page they came from instead.
    #[test]
    fn reader_links_resolve_against_the_page_not_the_app() {
        let html = r#"<article><p><a href="/index.html">a</a> <a href="next">b</a>
            <a href="//cdn.example.org/x">c</a> <img src="img/p.png"></p></article>"#;
        let page = extract_and_sanitize("https://example.com/blog/post", html);
        assert!(
            page.html
                .contains(r#"href="https://example.com/index.html""#),
            "{}",
            page.html
        );
        assert!(
            page.html
                .contains(r#"href="https://example.com/blog/next""#),
            "{}",
            page.html
        );
        assert!(
            page.html.contains(r#"href="https://cdn.example.org/x""#),
            "{}",
            page.html
        );
        assert!(
            page.html
                .contains(r#"src="https://example.com/blog/img/p.png""#),
            "{}",
            page.html
        );
        assert!(!page.html.contains(r#"href="/"#), "{}", page.html);
        assert!(!page.html.contains(r#"href="next""#), "{}", page.html);
    }

    #[test]
    fn reader_mode_never_connects_to_a_private_address() {
        use crate::http_test_server::{response, TestServer};
        let server = TestServer::start(|_| response(200, &[], b"<title>leak</title>"));
        // `localhost` resolves to loopback too; both must stop at the resolver.
        let port = server.base.rsplit(':').next().unwrap().to_owned();
        for url in [
            format!("{}/", server.base),
            format!("http://localhost:{port}/"),
        ] {
            let err = fetch_reader_page(&url).unwrap_err();
            assert!(err.contains("local or private"), "{url}: {err}");
        }
        assert!(
            server.heads().is_empty(),
            "the server must never be reached"
        );
    }

    #[test]
    fn reader_agent_uses_no_proxy_and_a_total_timeout() {
        let agent = reader_agent();
        assert!(agent.config().proxy().is_none());
        assert_eq!(
            agent.config().timeouts().global,
            Some(Duration::from_secs(READER_TIMEOUT_SECS))
        );
    }
}
