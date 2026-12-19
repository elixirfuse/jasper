//! Built-in loopback HTTP/1.1 preview server for Jasper Publish.
//!
//! Strictly binds `127.0.0.1:0` (ephemeral local port), caps concurrent
//! connections via a 16-permit `tokio::sync::Semaphore`, enforces canonical
//! containment inside `output_dir`, and refuses `.jasper-publish-*` metadata.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use percent_encoding::percent_decode_str;
use serde::Serialize;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};

use crate::VaultError;

#[cfg(test)]
#[path = "preview_tests.rs"]
mod tests;

const MAX_CONCURRENT_CONNS: usize = 16;
const MAX_PREVIEW_FILE_BYTES: u64 = 100 * 1024 * 1024;
/// Longest request or header line read; a local client must not grow a
/// line buffer without bound.
const MAX_LINE_BYTES: u64 = 8 * 1024;
/// Whole-connection budget, so an idle or trickling client cannot hold one
/// of the 16 permits forever.
const CONN_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewStatus {
    pub running: bool,
    pub site_id: Option<String>,
    pub port: Option<u16>,
    pub url: Option<String>,
}

impl PreviewStatus {
    pub fn stopped() -> Self {
        Self {
            running: false,
            site_id: None,
            port: None,
            url: None,
        }
    }
}

pub struct PreviewHandle {
    pub site_id: String,
    pub output_dir: PathBuf,
    pub port: u16,
    shutdown_tx: watch::Sender<bool>,
}

impl PreviewHandle {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn status(&self) -> PreviewStatus {
        PreviewStatus {
            running: true,
            site_id: Some(self.site_id.clone()),
            port: Some(self.port),
            url: Some(self.url()),
        }
    }

    pub fn stop(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl Drop for PreviewHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Start a loopback preview server for `output_dir` on `127.0.0.1:0`.
pub async fn start_preview(
    site_id: String,
    output_dir: PathBuf,
) -> Result<PreviewHandle, VaultError> {
    let canon_root = output_dir.canonicalize()?;
    if !canon_root.is_dir() {
        return Err(VaultError::InvalidPath(
            "preview output path is not a directory".into(),
        ));
    }

    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| VaultError::Io(e.to_string()))?;
    let port = listener
        .local_addr()
        .map_err(|e| VaultError::Io(e.to_string()))?
        .port();
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNS));

    tokio::spawn(async move {
        loop {
            // Take the permit BEFORE accepting, and race both waits against
            // shutdown: with all 16 permits held, a stop must still end the
            // loop (and drop the listener) instead of waiting for a permit.
            let permit = tokio::select! {
                _ = shutdown_rx.wait_for(|stop| *stop) => break,
                p = Arc::clone(&sem).acquire_owned() => match p {
                    Ok(p) => p,
                    Err(_) => break,
                },
            };
            let stream = tokio::select! {
                _ = shutdown_rx.wait_for(|stop| *stop) => break,
                accept_res = listener.accept() => match accept_res {
                    Ok((stream, _)) => stream,
                    Err(_) => break,
                },
            };
            let root = canon_root.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let _ = tokio::time::timeout(CONN_TIMEOUT, handle_connection(stream, &root, port))
                    .await;
            });
        }
    });

    Ok(PreviewHandle {
        site_id,
        output_dir,
        port,
        shutdown_tx,
    })
}

/// Validate that an HTTP `Host` header refers strictly to loopback (bare or
/// with the preview server's bound port), defending against DNS rebinding.
pub(crate) fn is_valid_loopback_host(raw: &str, port: u16) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b.is_ascii_whitespace()) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower == "localhost"
        || lower == "127.0.0.1"
        || lower == "[::1]"
        || lower == format!("localhost:{port}")
        || lower == format!("127.0.0.1:{port}")
        || lower == format!("[::1]:{port}")
}

/// Reject preview assets exceeding `max` bytes before reading into memory.
pub(crate) fn check_preview_file_size(len: u64, max: u64) -> Result<(), u16> {
    if len > max {
        Err(413)
    } else {
        Ok(())
    }
}

/// `read_line` capped at [`MAX_LINE_BYTES`]. `Ok(None)` for a line that hit
/// the cap without ending, which the caller answers with 400.
async fn read_capped_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut String,
) -> std::io::Result<Option<usize>> {
    let n = reader.take(MAX_LINE_BYTES).read_line(buf).await?;
    if n as u64 >= MAX_LINE_BYTES && !buf.ends_with('\n') {
        return Ok(None);
    }
    Ok(Some(n))
}

async fn handle_connection(mut stream: TcpStream, root: &Path, port: u16) -> std::io::Result<()> {
    let mut reader = BufReader::new(&mut stream);
    let mut request_line = String::new();
    let mut too_long = false;
    match read_capped_line(&mut reader, &mut request_line).await? {
        Some(0) => return Ok(()),
        Some(_) => {}
        None => too_long = true,
    }
    // Drain request headers (capped) and validate Host against DNS rebinding.
    let mut header_line = String::new();
    let mut host_header: Option<String> = None;
    let mut duplicate_host = false;
    for _ in 0..64 {
        if too_long {
            break;
        }
        header_line.clear();
        let Some(n) = read_capped_line(&mut reader, &mut header_line).await? else {
            too_long = true;
            break;
        };
        if n == 0 || header_line == "\r\n" || header_line == "\n" {
            break;
        }
        if let Some((name, val)) = header_line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("host") {
                if host_header.is_some() {
                    duplicate_host = true;
                } else {
                    host_header = Some(val.trim().to_owned());
                }
            }
        }
    }

    drop(reader);
    if too_long {
        return write_response(
            &mut stream,
            400,
            "text/plain; charset=utf-8",
            b"Bad Request",
            true,
        )
        .await;
    }
    let Some(host) = host_header.filter(|_| !duplicate_host) else {
        return write_response(
            &mut stream,
            400,
            "text/plain; charset=utf-8",
            b"Bad Request",
            true,
        )
        .await;
    };
    if !is_valid_loopback_host(&host, port) {
        return write_response(
            &mut stream,
            403,
            "text/plain; charset=utf-8",
            b"Forbidden",
            true,
        )
        .await;
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    if method != "GET" && method != "HEAD" {
        return write_response(&mut stream, 405, "text/plain", b"Method Not Allowed", true).await;
    }

    let path_only = raw_target.split('?').next().unwrap_or("/");
    match resolve_preview_file(root, path_only) {
        Ok(file_path) => {
            let meta = tokio::fs::metadata(&file_path).await?;
            if let Err(code) = check_preview_file_size(meta.len(), MAX_PREVIEW_FILE_BYTES) {
                return write_response(
                    &mut stream,
                    code,
                    "text/plain; charset=utf-8",
                    b"Payload Too Large",
                    method == "HEAD",
                )
                .await;
            }
            let bytes = tokio::fs::read(&file_path).await?;
            let mime = mime_for_path(&file_path);
            write_response(&mut stream, 200, mime, &bytes, method == "HEAD").await
        }
        Err(code) => {
            let msg = if code == 403 {
                b"Forbidden".as_slice()
            } else {
                b"Not Found".as_slice()
            };
            write_response(
                &mut stream,
                code,
                "text/plain; charset=utf-8",
                msg,
                method == "HEAD",
            )
            .await
        }
    }
}

/// Resolve an HTTP request path safely inside `root`, rejecting traversal,
/// hidden `.jasper-publish-*` metadata, and symlink escapes.
pub fn resolve_preview_file(root: &Path, request_path: &str) -> Result<PathBuf, u16> {
    let decoded = percent_decode_str(request_path)
        .decode_utf8()
        .map_err(|_| 400u16)?;
    if decoded.contains('\0') || decoded.contains('\\') {
        return Err(403);
    }
    let trimmed = decoded.trim_start_matches('/');
    let mut rel = PathBuf::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.starts_with(".jasper-publish-") || seg.starts_with('.') {
            return Err(403);
        }
        rel.push(seg);
    }
    let mut candidate = if rel.as_os_str().is_empty() {
        root.join("index.html")
    } else {
        root.join(&rel)
    };
    if candidate.is_dir() {
        candidate = candidate.join("index.html");
    }
    let canon = candidate.canonicalize().map_err(|_| 404u16)?;
    if !canon.starts_with(root) || !canon.is_file() {
        return Err(403);
    }
    Ok(canon)
}

async fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
    head_only: bool,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    if !head_only {
        stream.write_all(body).await?;
    }
    stream.flush().await
}

fn mime_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}
