//! Attachment download and link formatting for the Notion API importer.
//!
//! Media blocks, covers, and `files` properties all funnel through
//! [`download_and_format`]: fetch over the injected transport (with the
//! attachment retry policy), infer an extension from the content type,
//! write through the shared attachment writer (duplicate handling comes
//! from the run options), and emit a vault link. Downloads the host asked
//! to skip — and failures on Notion-hosted files — degrade to the original
//! URL, matching the reference behavior of keeping external links alive.

use crate::context::ImportContext;
use crate::formats::base::ImporterBase;
use crate::http::HttpResponse;
use crate::mime::extension_for_mime;
use crate::util;
use crate::vault::VaultWriter;

use super::client::NotionClient;
use super::model::MediaRef;

/// Filenames from URLs that name a script or a generic download, not what
/// the file is.
const GENERIC_EXTENSION: [&str; 5] = ["bin", "ashx", "aspx", "php", "jsp"];

/// Everything the attachment path needs from the current conversion.
pub(crate) struct AttachmentSite<'a> {
    pub client: &'a NotionClient<'a>,
    pub base: &'a ImporterBase,
    pub ctx: &'a ImportContext,
    pub vault: &'a dyn VaultWriter,
    /// Folder the current note lives in; attachments land beside it.
    pub note_folder: &'a str,
    /// Title of the page being imported (filename fallback).
    pub page_title: &'a str,
    /// Read the file's URL again once Notion's signed link has expired.
    pub refresh_url: &'a dyn Fn() -> Option<String>,
}

/// Download (when allowed) and render the link for one media reference.
/// `is_embed` produces `![[...]]`; `error_fallback` names the link when
/// the download fails.
pub(crate) fn download_and_format(
    site: &AttachmentSite,
    media: &MediaRef,
    caption: &str,
    is_embed: bool,
    error_fallback: &str,
    download_external: bool,
    for_children_only: bool,
) -> String {
    // Notion-hosted files always download; external URLs only when asked.
    // Walking a page only to reach its children throws the markdown away,
    // so nothing it points at is fetched either way.
    let should_download = !for_children_only && (media.hosted || download_external);
    if !should_download {
        return remote_link(&media.url, caption, is_embed, "Link");
    }

    let is_data_url = media.url.to_ascii_lowercase().starts_with("data:");
    // Priority: attachment name > URL extraction > page title > generic.
    let from_url = if is_data_url {
        None
    } else {
        filename_from_url(&media.url)
    };
    let url_extension = from_url
        .as_deref()
        .and_then(util::extension_from_name)
        .map(str::to_string);
    let from_page = media.name_is_title || (media.name.is_none() && from_url.is_none());
    let mut filename = media
        .name
        .clone()
        .or(from_url)
        .unwrap_or_else(|| site.page_title.to_string());
    if filename.trim().is_empty() {
        filename = site.page_title.to_string();
    }
    if filename.trim().is_empty() {
        filename = "attachment".to_string();
    }
    filename = util::sanitize_attachment_name(&filename, site.note_folder);

    site.ctx.status(format!("Downloading {filename}"));

    let times = crate::time::FileTimes {
        created_ms: media.created_ms,
        modified_ms: media.modified_ms,
    };

    let bytes = if is_data_url {
        match decode_data_url(&media.url) {
            Some((bytes, content_type)) => {
                filename = with_inferred_extension(&filename, content_type.as_deref(), from_page);
                bytes
            }
            None => {
                return undownloadable(
                    site,
                    media,
                    &filename,
                    "malformed data URL",
                    caption,
                    is_embed,
                    error_fallback,
                );
            }
        }
    } else {
        let response = match fetch(site, media) {
            Ok(response) => response,
            Err(error) => {
                return undownloadable(
                    site,
                    media,
                    &filename,
                    &error.to_string(),
                    caption,
                    is_embed,
                    error_fallback,
                );
            }
        };
        if response.status != 200 {
            let reason = format!("HTTP {}", response.status);
            return undownloadable(
                site,
                media,
                &filename,
                &reason,
                caption,
                is_embed,
                error_fallback,
            );
        }
        let content_type = response.header("content-type").map(str::to_string);
        let inferred = with_inferred_extension(&filename, content_type.as_deref(), from_page);
        filename = match url_extension {
            // A title is no source for the extension; the URL may be.
            Some(extension) if from_page && inferred == filename => {
                format!("{filename}.{extension}")
            }
            _ => inferred,
        };
        response.body
    };

    match write_bytes(site, &filename, &bytes, times) {
        Ok(Some(path)) => local_link(&path, caption, is_embed),
        Ok(None) => {
            // Skipped as an existing duplicate; link to what is there.
            let existing = if site.note_folder.is_empty() {
                filename.clone()
            } else {
                format!("{}/{filename}", site.note_folder)
            };
            site.ctx.report_skipped(
                format!("Attachment {filename}"),
                Some(format!("already in vault: {existing}")),
            );
            local_link(&existing, caption, is_embed)
        }
        Err(error) => undownloadable(
            site,
            media,
            &filename,
            &error.to_string(),
            caption,
            is_embed,
            error_fallback,
        ),
    }
}

/// Download one media URL, asking for a new link once when Notion's signed
/// one has expired (403).
fn fetch(site: &AttachmentSite, media: &MediaRef) -> crate::error::Result<HttpResponse> {
    let response = site.client.download(site.ctx, &media.url, media.hosted)?;
    if response.status != 403 || !media.hosted || site.ctx.should_stop() {
        return Ok(response);
    }
    match (site.refresh_url)() {
        Some(url) if url != media.url => site.client.download(site.ctx, &url, media.hosted),
        _ => Ok(response),
    }
}

/// Write through the shared attachment writer so duplicate handling and
/// reporting match every other format.
fn write_bytes(
    site: &AttachmentSite,
    filename: &str,
    bytes: &[u8],
    times: crate::time::FileTimes,
) -> crate::error::Result<Option<String>> {
    site.base.write_attachment(
        site.ctx,
        site.vault,
        site.note_folder,
        filename,
        bytes,
        times,
    )
}

/// A failed download: external links stay links (reported as skipped),
/// Notion-hosted files are import failures. Either way the URL remains in
/// the note.
fn undownloadable(
    site: &AttachmentSite,
    media: &MediaRef,
    filename: &str,
    reason: &str,
    caption: &str,
    is_embed: bool,
    fallback_text: &str,
) -> String {
    let is_link = !media.hosted && !media.url.to_ascii_lowercase().starts_with("data:");
    if is_link {
        site.ctx.report_skipped(
            format!("Attachment {filename}"),
            Some(format!("{reason}; keeping the link to {}", media.url)),
        );
    } else {
        site.ctx
            .report_failed(format!("Attachment {filename}"), Some(reason.to_string()));
    }
    let text = if caption.is_empty() {
        fallback_text
    } else {
        caption
    };
    remote_link(&media.url, text, is_embed, fallback_text)
}

fn remote_link(url: &str, text: &str, is_embed: bool, _fallback: &str) -> String {
    let prefix = if is_embed { "!" } else { "" };
    if is_embed {
        // `![caption](url)`; an empty caption is still an embed.
        format!("![{text}]({url})", text = text)
    } else {
        format!("{prefix}[{text}]({url})")
    }
}

/// Local files are linked as wiki links (this importer writes wiki links
/// everywhere, so frontmatter values and body links agree).
fn local_link(path: &str, caption: &str, is_embed: bool) -> String {
    let prefix = if is_embed { "!" } else { "" };
    if caption.is_empty() {
        format!("{prefix}[[{path}]]")
    } else {
        format!("{prefix}[[{path}|{caption}]]")
    }
}

/// Add an extension inferred from the content type when the name lacks a
/// usable one (or carries a generic script-like one).
fn with_inferred_extension(
    filename: &str,
    content_type: Option<&str>,
    from_page_title: bool,
) -> String {
    let Some(content_type) = content_type else {
        return filename.to_string();
    };
    let inferred = extension_for_mime(content_type);
    if inferred.is_empty() {
        return filename.to_string();
    }
    let existing = if from_page_title {
        None
    } else {
        util::extension_from_name(filename)
    };
    let Some(existing) = existing else {
        return format!("{filename}.{inferred}");
    };
    if GENERIC_EXTENSION.contains(&existing.to_ascii_lowercase().as_str())
        && content_type
            .trim()
            .to_ascii_lowercase()
            .starts_with("image/")
    {
        let stem = &filename[..filename.len() - existing.len()];
        return format!("{stem}{inferred}");
    }
    filename.to_string()
}

/// The last path segment of a URL, percent-decoded.
fn filename_from_url(url: &str) -> Option<String> {
    let without_query = url.split(['?', '#']).next()?;
    let segment = without_query.rsplit('/').next()?;
    if segment.is_empty() {
        return None;
    }
    let decoded = percent_decode(segment);
    if decoded.is_empty() {
        None
    } else {
        Some(decoded)
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = text.get(i + 1..i + 3).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `data:` URLs carry their bytes inline. Returns `(bytes, content type)`.
fn decode_data_url(url: &str) -> Option<(Vec<u8>, Option<String>)> {
    let prefix_len = "data:".len();
    if url.len() < prefix_len || !url[..prefix_len].eq_ignore_ascii_case("data:") {
        return None;
    }
    let rest = &url[prefix_len..];
    let (media_type, body) = rest.split_once(',')?;
    let mut content_type = None;
    let mut is_base64 = false;
    for parameter in media_type.split(';') {
        let parameter = parameter.trim();
        if parameter.eq_ignore_ascii_case("base64") {
            is_base64 = true;
        } else if content_type.is_none() && parameter.contains('/') {
            content_type = Some(parameter.to_string());
        }
    }
    let bytes = if is_base64 {
        decode_base64(&body.replace(char::is_whitespace, ""))
    } else {
        percent_decode(body).into_bytes()
    };
    Some((bytes, content_type))
}

fn decode_base64(encoded: &str) -> Vec<u8> {
    fn value_of(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(encoded.len() / 4 * 3);
    let mut quad = [0u8; 4];
    let mut filled = 0usize;
    for byte in encoded.bytes() {
        let Some(value) = value_of(byte) else {
            continue;
        };
        quad[filled] = value;
        filled += 1;
        if filled == 4 {
            out.push((quad[0] << 2) | (quad[1] >> 4));
            out.push(((quad[1] & 0x0f) << 4) | (quad[2] >> 2));
            out.push(((quad[2] & 0x03) << 6) | quad[3]);
            filled = 0;
        }
    }
    match filled {
        2 => out.push((quad[0] << 2) | (quad[1] >> 4)),
        3 => {
            out.push((quad[0] << 2) | (quad[1] >> 4));
            out.push(((quad[1] & 0x0f) << 4) | (quad[2] >> 2));
        }
        _ => {}
    }
    out
}
