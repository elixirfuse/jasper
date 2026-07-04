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

/// Split a `jasper-vault://` request URI into the token (host) and the
/// vault-relative path. Strips `?query` and `#fragment` and percent-decodes the
/// path. Returns `None` if there is no path after the token.
///
/// `uri` is the full request target, e.g. `jasper-vault://<token>/a/b.png?mt=1`.
pub(crate) fn vault_uri_rel_path(uri: &str) -> Option<(&str, String)> {
    // Strip scheme + `://`.
    let rest = uri.strip_prefix(&format!("{VAULT_SCHEME}://"))?;
    // Cut query and fragment.
    let rest = rest.split('?').next().unwrap_or(rest);
    let rest = rest.split('#').next().unwrap_or(rest);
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
    // Standard security headers applied to every response (TODO §3).
    fn security_headers(b: ResponseBuilder) -> ResponseBuilder {
        b.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(header::X_FRAME_OPTIONS, "DENY")
            .header(header::ACCEPT_RANGES, "bytes")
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
    if req_token != token {
        // Access-control failure: do NOT echo the token or reveal why.
        return empty(StatusCode::FORBIDDEN);
    }

    // 2. Containment: reuse the same resolver every FS command uses, so there
    //    is a single chokepoint for path validation (CVE-2023-2110 guardrail).
    let abs = match security::resolve_in_vault(root, &rel) {
        Ok(p) => p,
        Err(_) => return empty(StatusCode::BAD_REQUEST),
    };

    // 3. Read the file. Missing/unreadable → 404 (no path leak in the body).
    let data = match std::fs::read(&abs) {
        Ok(d) => d,
        Err(_) => return empty(StatusCode::NOT_FOUND),
    };
    let total = data.len() as u64;
    let mime = mime_for_ext(&rel);

    // 4. Range handling (TODO §3, EH-0003 §3). No Range → full 200.
    if let Some(range_str) = range_header {
        match parse_byte_range(range_str, total) {
            Some(r) => {
                let start = r.start as usize;
                let end = r.end as usize; // inclusive
                                          // Slice is non-empty: parse_byte_range rejects start>end.
                let slice = data[start..=end].to_vec();
                let len = slice.len();
                return security_headers(ResponseBuilder::new())
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {}-{}/{}", r.start, r.end, total),
                    )
                    .header(header::CONTENT_LENGTH, len.to_string())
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

    // 5. Full file (200).
    let len = data.len();
    security_headers(ResponseBuilder::new())
        .status(StatusCode::OK)
        .header(header::CONTENT_LENGTH, len.to_string())
        .header(header::CONTENT_TYPE, mime)
        .body(data)
        .unwrap()
}

/// The Tauri-registered handler. Bridges the Tauri `Request`/`Response` types
/// to [`build_vault_response`] by reading the live token + vault root out of
/// `AppState`. Returns `503` when no vault is open (the frontend never builds
/// resource URLs in that state, but the guard keeps the handler total).
pub(crate) fn handle_vault_uri<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: tauri::http::Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let app = ctx.app_handle();
    let Some(state) = app.try_state::<AppState>() else {
        return ResponseBuilder::new()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .body(Vec::new())
            .unwrap();
    };

    // Snapshot the token + root under their locks (cheap, short hold).
    let (token, root) = {
        let token = state.session_token.lock().unwrap().clone();
        let root = state.vault_root.lock().unwrap().clone();
        (token, root)
    };

    let Some(root) = root else {
        // No vault open: 503 (transient — frontend isn't loading media then).
        return ResponseBuilder::new()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .body(Vec::new())
            .unwrap();
    };

    let uri = request.uri().to_string();
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());
    build_vault_response(&uri, range, &token, &root)
}
