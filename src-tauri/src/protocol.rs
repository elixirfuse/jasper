use std::path::Path;
use tauri::http::{header, response::Builder as ResponseBuilder, Response, StatusCode};
use tauri::{Manager, Runtime, UriSchemeContext};

use crate::{security, AppState, VAULT_SCHEME};

// ── A parsed HTTP byte-range request. ──────────────────
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ByteRange {
    pub(crate) start: u64,
    pub(crate) end: u64, // inclusive
}

/// Parse a `Range: bytes=start-end` header value. Supports:
/// - `bytes=0-9`      → Some(0..=9)
/// - `bytes=10-`      → Some(10..=total-1) (suffix-from)
/// - `bytes=-500`     → Some(total-500..=total-1) (last 500 bytes)
///
/// Returns `None` for malformed values (caller emits `416`). `total` is the
/// full file size, needed to resolve open-ended / suffix ranges.
pub(crate) fn parse_byte_range(header: &str, total: u64) -> Option<ByteRange> {
    let h = header.strip_prefix("bytes=")?.trim();
    let (start_s, end_s) = h.split_once('-')?;

    // bytes=-N  → last N bytes
    if start_s.is_empty() {
        let n: u64 = end_s.trim().parse().ok()?;
        if n == 0 || total == 0 {
            return None;
        }
        let start = total.saturating_sub(n);
        return Some(ByteRange {
            start,
            end: total - 1,
        });
    }

    let start: u64 = start_s.trim().parse().ok()?;
    // bytes=N-  → from N to end
    if end_s.is_empty() {
        if start >= total || total == 0 {
            return None;
        }
        return Some(ByteRange {
            start,
            end: total - 1,
        });
    }

    // bytes=N-M → N..=M
    let end: u64 = end_s.trim().parse().ok()?;
    if start > end || total == 0 {
        return None;
    }
    // Clamp end to the last byte; RFC 7233 allows end >= total (serve to EOF).
    let end = end.min(total - 1);
    if start > end {
        return None;
    }
    Some(ByteRange { start, end })
}

/// Map a file extension to a MIME type for `Content-Type`. Falls back to
/// `application/octet-stream` for unknown types — the browser still renders
/// images/audio/video correctly because the tag, not the header, drives
/// handling. Stays tiny: only the embeddable vault media types.
pub(crate) fn mime_for_ext(path: &str) -> &'static str {
    // Only the last path SEGMENT's extension counts, and only if that segment
    // actually contains a dot — a dot-less filename (e.g. a vault-root file
    // literally named "pdf") must fall through to the default arm, not be
    // treated as if its whole name were the extension.
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = match name.rfind('.') {
        Some(idx) => &name[idx + 1..],
        None => "",
    };
    // Lowercase ASCII compare without allocating.
    match ext.to_ascii_lowercase().as_str() {
        // images
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        // audio
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        // video
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        // documents (§8 embeds)
        "pdf" => "application/pdf",
        // text-ish
        "md" => "text/markdown; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// URL prefix the webview loads vault media from, for session `token`.
///
/// WebView2 has no custom schemes: wry serves them there as
/// `http://<scheme>.<rest>`, and only URLs already in that form reach the
/// handler. The host is fixed (the CSP must name it), so the token moves into
/// the path; [`vault_uri_rel_path`] reads both forms.
pub(crate) fn resource_prefix(token: &str) -> String {
    prefix_for(token, cfg!(windows))
}

fn prefix_for(token: &str, http_form: bool) -> String {
    if http_form {
        format!("http://{VAULT_SCHEME}.localhost/{token}/")
    } else {
        format!("{VAULT_SCHEME}://{token}/")
    }
}

/// Split a `jasper-vault://` request URI into the token (host) and the
/// vault-relative path. Strips `?query` and `#fragment` and percent-decodes the
/// path. Returns `None` if there is no path after the token.
///
/// `uri` is the full request target, e.g. `jasper-vault://<token>/a/b.png?mt=1`,
/// or on Windows `jasper-vault://localhost/<token>/a/b.png` (wry has undone its
/// `http://jasper-vault.localhost` form by then, see [`resource_prefix`]).
pub(crate) fn vault_uri_rel_path(uri: &str) -> Option<(&str, String)> {
    // Strip scheme + `://`.
    let rest = uri.strip_prefix(&format!("{VAULT_SCHEME}://"))?;
    // Cut query and fragment.
    let rest = rest.split('?').next().unwrap_or(rest);
    let rest = rest.split('#').next().unwrap_or(rest);
    let rest = rest.strip_prefix("localhost/").unwrap_or(rest);
    // Token is everything up to the first `/`; the path is the rest (still
    // percent-encoded at this point).
    let (token, encoded_path) = rest.split_once('/')?;
    if token.is_empty() {
        return None;
    }
    // Percent-decode the path (frontends build URLs from vault paths that may
    // contain spaces / non-ASCII). `+` is NOT treated as space here (this is the
    // path component, not the query).
    let decoded = percent_decode_path(encoded_path);
    if decoded.is_empty() {
        return None;
    }
    Some((token, decoded))
}

/// Percent-decode a path component. Replaces `%XX` sequences with the raw bytes
/// and decodes them as UTF-8 lossily (vault paths are UTF-8 on all target OSes).
/// `+` is NOT treated as space (that's a query-string convention, not this
/// path component) — `percent_decode_str` matches that, unlike `form_urlencoded`.
pub(crate) fn percent_decode_path(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}

/// Build the HTTP response for one vault-file request. This is the pure core
/// of the protocol handler — it takes the resolved inputs (token, vault root,
/// raw request URI, optional Range header) and returns a `Response<Vec<u8>>`,
/// so it is unit-testable without a Tauri runtime.
///
/// Status matrix (TODO §3):
///  - token mismatch                                 → `403 Forbidden`
///  - path that escapes the vault (`..` / absolute)  → `400 Bad Request`
///  - missing / unreadable file                      → `404 Not Found`
///  - malformed Range                                → `416 Range Not Satisfiable`
///  - valid Range                                    → `206 Partial Content`
///  - otherwise                                      → `200 OK`
///
/// Every response carries `Access-Control-Allow-Origin: *`,
/// `X-Frame-Options: DENY`, and `Accept-Ranges: bytes` (TODO §3 security
/// headers).
pub(crate) fn build_vault_response(
    uri: &str,
    range_header: Option<&str>,
    token: &str,
    root: &Path,
) -> Response<Vec<u8>> {
    // Standard security headers applied to every response.
    // - CORS: reflect the app's own webview origin — the wildcard was
    //   unnecessarily permissive for a desktop app protocol handler.
    // - CSP sandbox neuters script in SVG/PDF documents loaded as top-level
    //   navigation (a malicious SVG could otherwise read its own URL containing
    //   the session token, then fetch arbitrary vault files).
    // - nosniff prevents MIME-type confusion attacks on user-controlled content.
    // - Accept-Ranges allows media seeking (range-request chaining is §3).
    fn security_headers(b: ResponseBuilder) -> ResponseBuilder {
        b.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "tauri://localhost")
            .header(header::X_FRAME_OPTIONS, "DENY")
            .header(header::ACCEPT_RANGES, "bytes")
            .header("Content-Security-Policy", "sandbox")
            .header("X-Content-Type-Options", "nosniff")
    }

    let empty = |status: StatusCode| {
        security_headers(ResponseBuilder::new())
            .status(status)
            .body(Vec::new())
            .unwrap()
    };

    // 1. Parse + token check.
    let (req_token, rel) = match vault_uri_rel_path(uri) {
        Some(v) => v,
        None => return empty(StatusCode::BAD_REQUEST),
    };
    if !constant_time_eq(req_token.as_bytes(), token.as_bytes()) {
        // Access-control failure: do NOT echo the token or reveal why.
        return empty(StatusCode::FORBIDDEN);
    }

    // 2. Containment: reuse the same resolver every FS command uses, so there
    //    is a single chokepoint for path validation (CVE-2023-2110 guardrail).
    let abs = match security::resolve_in_vault(root, &rel) {
        Ok(p) => p,
        Err(_) => return empty(StatusCode::BAD_REQUEST),
    };

    // 3. Stat the file for its size. Reject files over 100 MB with 413.
    //    Missing/unreadable → 404 (no path leak in the body). We deliberately
    //    do NOT read the whole file here: a ranged request seeks and reads only
    //    its span (step 4), so seeking through a multi-GB video doesn't re-read
    //    the entire file into memory on every Range request (EH review #15).
    const MAX_PROTOCOL_FILE_SIZE: u64 = 100 * 1024 * 1024;
    let total = match std::fs::metadata(&abs) {
        Ok(m) if m.is_file() => m.len(),
        _ => return empty(StatusCode::NOT_FOUND),
    };
    if total > MAX_PROTOCOL_FILE_SIZE {
        return security_headers(ResponseBuilder::new())
            .status(StatusCode::PAYLOAD_TOO_LARGE)
            .body(Vec::new())
            .unwrap();
    }
    let mime = mime_for_ext(&rel);

    // 4. Range handling (TODO §3, EH-0003 §3): seek + read only the requested
    //    span. No Range → full 200.
    if let Some(range_str) = range_header {
        match parse_byte_range(range_str, total) {
            Some(r) => {
                // Non-empty and in-bounds: parse_byte_range rejects start>end
                // and clamps end to total-1.
                //
                // #11: the requested length is CLIENT-controlled — `bytes=0-`
                // on a 100 MB file asks for the whole 100 MB in one buffer.
                // Serve at most MAX_RANGE_CHUNK per 206 and report the
                // actually-served end; browsers chain the next range for media
                // natively, so playback stays correct while worst-case memory
                // is bounded to MAX_RANGE_CHUNK × concurrent requests.
                // ponytail: fixed 16 MB chunk; only revisit if a client needs bigger single reads.
                const MAX_RANGE_CHUNK: u64 = 16 * 1024 * 1024;
                let served_end = r.end.min(r.start + MAX_RANGE_CHUNK - 1);
                let len = (served_end - r.start + 1) as usize;
                let slice = match read_span(&abs, r.start, len) {
                    Ok(s) => s,
                    Err(_) => return empty(StatusCode::NOT_FOUND),
                };
                return security_headers(ResponseBuilder::new())
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {}-{}/{}", r.start, served_end, total),
                    )
                    .header(header::CONTENT_LENGTH, slice.len().to_string())
                    .header(header::CONTENT_TYPE, mime)
                    .body(slice)
                    .unwrap();
            }
            None => {
                // Malformed / unsatisfiable range.
                return security_headers(ResponseBuilder::new())
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                    .body(Vec::new())
                    .unwrap();
            }
        }
    }

    // 5. Full file (200) — a non-ranged request wants the whole body anyway.
    let data = match jasper_core::vault_io::read_regular_capped(
        &abs,
        MAX_PROTOCOL_FILE_SIZE,
        "protocol",
    ) {
        Ok(d) => d,
        Err(crate::VaultError::Io(ref msg)) if msg.starts_with("file too large") => {
            return security_headers(ResponseBuilder::new())
                .status(StatusCode::PAYLOAD_TOO_LARGE)
                .body(Vec::new())
                .unwrap();
        }
        Err(_) => return empty(StatusCode::NOT_FOUND),
    };
    security_headers(ResponseBuilder::new())
        .status(StatusCode::OK)
        .header(header::CONTENT_LENGTH, data.len().to_string())
        .header(header::CONTENT_TYPE, mime)
        .body(data)
        .unwrap()
}

/// Read exactly `len` bytes starting at byte offset `start` from `path` without
/// loading the whole file. Backs HTTP Range responses so seeking a large media
/// file reads only the requested span (EH review #15).
fn read_span(path: &Path, start: u64, len: usize) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let (mut file, _meta) = jasper_core::vault_io::open_regular_file(path)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    file.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

/// Constant-time byte equality for the session-token check, so a timing side
/// channel can't recover the token byte by byte. Tokens are fixed length, so
/// the early length-mismatch return leaks nothing useful (EH review #13).
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

/// The Tauri-registered handler (asynchronous form). Bridges the Tauri
/// `Request`/`Response` types to [`build_vault_response`] by reading the
/// requesting window's live token + vault root. Responds `503` when no vault
/// is open (the frontend never builds resource URLs in that state, but the
/// guard keeps the handler total).
///
/// The webview calls this on the MAIN thread. Only the identity lookup runs
/// there; the file read (up to 100 MB, or a stalled network mount) runs on
/// the blocking pool, so a media load can no longer freeze every window.
pub(crate) fn handle_vault_uri<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    let unavailable = || {
        ResponseBuilder::new()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .body(Vec::new())
            .unwrap()
    };
    let app = ctx.app_handle();
    let Some(state) = app.try_state::<AppState>() else {
        responder.respond(unavailable());
        return;
    };

    // The vault is the REQUESTING window's (per-window sessions): a URL minted
    // in one window never resolves against another window's vault, because
    // the label comes from Tauri, not the request. Root + token come from one
    // identity lock read so the pair is coherent (#12), and are captured HERE,
    // before the read is handed off: a vault switch during the read then
    // serves (at worst) the vault the token was minted for, never the next
    // one. `None` means no vault open in that window -> 503.
    let Some((root, token)) = state
        .existing_session(ctx.webview_label())
        .and_then(|s| s.root_and_token())
    else {
        responder.respond(unavailable());
        return;
    };

    let uri = request.uri().to_string();
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    tauri::async_runtime::spawn_blocking(move || {
        responder.respond(build_vault_response(&uri, range.as_deref(), &token, &root));
    });
}

#[cfg(test)]
mod resource_prefix_tests {
    use super::*;

    #[test]
    fn both_url_forms_reach_the_handler_with_token_and_path() {
        let plain = prefix_for("tok", false) + "a%20b/c.png?mtime=1";
        assert_eq!(plain, "jasper-vault://tok/a%20b/c.png?mtime=1");
        let http = prefix_for("tok", true) + "a%20b/c.png?mtime=1";
        assert_eq!(
            http,
            "http://jasper-vault.localhost/tok/a%20b/c.png?mtime=1"
        );
        // What wry 0.58 hands the handler on Windows (`revert_uri_work_around`).
        let reverted = http.replace("http://jasper-vault.", "jasper-vault://");
        for uri in [plain, reverted] {
            assert_eq!(
                vault_uri_rel_path(&uri),
                Some(("tok", "a b/c.png".to_string())),
                "{uri}"
            );
        }
        // No token in the Windows form: nothing to serve.
        assert_eq!(vault_uri_rel_path("jasper-vault://localhost/c.png"), None);
    }

    #[test]
    fn the_csp_allows_both_media_forms() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let csp = conf["app"]["security"]["csp"].as_str().unwrap();
        for name in ["img-src", "media-src"] {
            let directive = csp.split(';').find(|d| d.trim().starts_with(name)).unwrap();
            for source in ["jasper-vault:", "http://jasper-vault.localhost"] {
                assert!(
                    directive.split_whitespace().any(|s| s == source),
                    "{name} lacks {source}"
                );
            }
        }
    }
}
