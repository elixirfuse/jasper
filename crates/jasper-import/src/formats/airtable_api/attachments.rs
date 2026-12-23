//! Attachment handling for Airtable (port of `attachment-helpers.ts`):
//! downloading an attachment field's files into the vault, falling back to
//! the remote URL when a download does not arrive, and formatting the
//! results for the note body and for YAML frontmatter.

use super::client::AirtableClient;
use super::model::Attachment;
use crate::context::ImportContext;
use crate::formats::base::ImporterBase;
use crate::time::FileTimes;
use crate::vault::VaultWriter;
use serde_json::Value as Json;

/// One attachment's destination: a vault path when the bytes are local,
/// the Airtable URL when they are not.
#[derive(Debug, Clone, PartialEq)]
pub struct AttachmentResult {
    pub path: String,
    pub is_local: bool,
    pub filename: String,
    /// MIME type from Airtable, used to decide whether the link is an embed.
    pub mime_type: String,
    /// The vault already held it, so it is not one this import brought in.
    pub reused: bool,
}

impl AttachmentResult {
    /// The remote file this fell back to (the note points at Airtable's own
    /// URL, so the attachment stays reachable even though it is not local).
    pub fn remote(attachment: &Attachment) -> Self {
        Self {
            path: attachment.url.clone(),
            is_local: false,
            filename: attachment.filename.clone(),
            mime_type: attachment.mime_type.clone(),
            reused: false,
        }
    }

    /// The YAML frontmatter value: a wikilink for a vault file, the plain
    /// URL for a remote one.
    pub fn yaml_value(&self) -> String {
        if self.is_local {
            format!("[[{}]]", self.path)
        } else {
            self.path.clone()
        }
    }

    /// The markdown body form: images and video embed, other local files
    /// link, remote files use a plain markdown link.
    pub fn body_value(&self) -> String {
        if !self.is_local {
            let name = if self.filename.is_empty() {
                "Attachment"
            } else {
                &self.filename
            };
            return format!("[{name}]({})", self.path);
        }
        let embeddable =
            self.mime_type.starts_with("image/") || self.mime_type.starts_with("video/");
        let link = format!("[[{}]]", self.path);
        if embeddable {
            format!("!{link}")
        } else {
            link
        }
    }
}

/// Context one download list needs: where attachments go, and whether they
/// are fetched at all.
pub struct DownloadContext<'a> {
    pub ctx: &'a ImportContext,
    pub base: &'a ImporterBase,
    pub vault: &'a dyn VaultWriter,
    pub client: &'a AirtableClient<'a>,
    /// Fetch bytes; when false every attachment falls back to its URL.
    pub download_attachments: bool,
    /// Vault-relative folder the files land in.
    pub folder: &'a str,
}

/// Download a field's attachments once, in order.
///
/// Downloading is done here exactly once so both renderings (note body and
/// YAML property) reference the same vault file — downloading per rendering
/// would write a second copy under a deduplicated name and double-count
/// attachments.
///
/// Every failure path leaves the note pointing at Airtable's own URL.
pub fn download_attachment_list(
    attachments: &[Attachment],
    dl: &mut DownloadContext<'_>,
) -> Vec<AttachmentResult> {
    let mut results = Vec::new();
    for attachment in attachments {
        let result = download_attachment(attachment, dl);
        // A reused file was reported as passed over; counting it as an
        // import as well would count it twice.
        if result.is_local && !result.reused {
            dl.ctx.report_attachment_success(&result.filename);
        }
        results.push(result);
    }
    results
}

fn download_attachment(attachment: &Attachment, dl: &mut DownloadContext<'_>) -> AttachmentResult {
    let remote = AttachmentResult::remote(attachment);
    if !dl.download_attachments || attachment.url.is_empty() {
        return remote;
    }

    let sanitized = crate::util::sanitize_attachment_name(&attachment.filename, dl.folder);
    let desired = if dl.folder.is_empty() {
        sanitized.clone()
    } else {
        format!("{}/{sanitized}", dl.folder)
    };

    // Settled before the download: a name holding the same number of bytes
    // is this attachment again (the id Airtable hands out is not written
    // anywhere a later import could read it back from). With no size to
    // compare, it is never mistaken for another.
    if let Some(size) = attachment.size {
        if dl.vault.exists(&desired) {
            let existing_size = dl
                .vault
                .file_size(&desired)
                .or_else(|| dl.vault.read_file(&desired).ok().map(|b| b.len() as u64));
            if existing_size == Some(size) {
                dl.ctx
                    .report_skipped(&sanitized, Some("already in vault".into()));
                return AttachmentResult {
                    path: desired,
                    is_local: true,
                    filename: sanitized,
                    mime_type: attachment.mime_type.clone(),
                    reused: true,
                };
            }
        }
    }

    dl.ctx
        .status(format!("Downloading {}", attachment.filename));

    let response = match dl.client.download_attachment(dl.ctx, &attachment.url) {
        Ok(response) => response,
        Err(_) => return remote,
    };
    if response.status != 200 {
        return remote;
    }

    match dl.base.write_attachment(
        dl.ctx,
        dl.vault,
        dl.folder,
        &sanitized,
        &response.body,
        FileTimes::default(),
    ) {
        Ok(Some(path)) => AttachmentResult {
            path,
            is_local: true,
            filename: sanitized,
            mime_type: attachment.mime_type.clone(),
            reused: false,
        },
        // Duplicate handling skipped the write (Skip mode meets a
        // different file of the same name); fall back to the URL.
        Ok(None) => remote,
        Err(_) => remote,
    }
}

/// Format downloaded attachments as markdown for the note body.
pub fn format_attachments_for_body(results: &[AttachmentResult]) -> Vec<String> {
    results.iter().map(|r| r.body_value()).collect()
}

/// Format downloaded attachments for YAML frontmatter.
pub fn format_attachments_for_yaml(results: &[AttachmentResult]) -> Vec<String> {
    results.iter().map(|r| r.yaml_value()).collect()
}

/// Parse an attachments cell into attachment objects.
#[allow(dead_code)] // fixture helper
pub fn attachments_from_value(value: &Json) -> Vec<Attachment> {
    value
        .as_array()
        .map(|items| items.iter().filter_map(Attachment::from_json).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn result(path: &str, local: bool, mime: &str) -> AttachmentResult {
        AttachmentResult {
            path: path.into(),
            is_local: local,
            filename: "f".into(),
            mime_type: mime.into(),
            reused: false,
        }
    }

    #[test]
    fn yaml_and_body_forms() {
        let local_png = result("Books/Attachments/cover.png", true, "image/png");
        assert_eq!(local_png.yaml_value(), "[[Books/Attachments/cover.png]]");
        assert_eq!(local_png.body_value(), "![[Books/Attachments/cover.png]]");

        let local_pdf = result("Books/Attachments/notes.pdf", true, "application/pdf");
        assert_eq!(local_pdf.body_value(), "[[Books/Attachments/notes.pdf]]");

        let remote = result("https://example.test/x.png", false, "image/png");
        assert_eq!(remote.yaml_value(), "https://example.test/x.png");
        assert_eq!(remote.body_value(), "[f](https://example.test/x.png)");
    }

    #[test]
    fn parses_attachment_cells() {
        let value = json!([
            {"id": "att1", "url": "https://example.test/cover.png",
             "filename": "cover.png", "size": 2048, "type": "image/png"}
        ]);
        let list = attachments_from_value(&value);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].filename, "cover.png");
        assert!(attachments_from_value(&json!("not a list")).is_empty());
    }
}
