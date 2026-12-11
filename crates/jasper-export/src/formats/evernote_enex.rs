//! Evernote ENEX (.enex) exporter with embedded base64 resources & MD5 hashes.

use crate::context::ExportContext;
use crate::error::{ExportError, Result};
use crate::formats::markdown_shared::note_title_from_path;
use crate::formats::{DestinationKind, ExportFormatId, FormatExporter};
use crate::markdown::{
    escape_xml, md5_hex, parse_note, percent_encode_href, render_markdown_to_html_fragment,
    rewrite_note_markdown, VaultIndex,
};
use crate::options::{ExportOptions, FrontmatterMode, WikilinkMode};
use crate::reader::{select_scope_files, VaultReader};
use crate::sink::SingleFileSink;
use base64::Engine as _;
use std::collections::BTreeMap;
use std::path::Path;

pub struct EvernoteEnexExporter;

fn format_enex_datetime(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;

    // Howard Hinnant civil-from-days algorithm (UTC).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}{m:02}{d:02}T{hour:02}{minute:02}{second:02}Z")
}

fn now_enex_datetime() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    format_enex_datetime(ms)
}

fn guess_mime(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "txt" | "md" => "text/plain",
        _ => "application/octet-stream",
    }
}

fn wrap_base64_lines(b64: &str) -> String {
    let mut out = String::with_capacity(b64.len() + b64.len() / 76 + 4);
    for chunk in b64.as_bytes().chunks(76) {
        if let Ok(s) = std::str::from_utf8(chunk) {
            out.push_str(s);
            out.push('\n');
        }
    }
    out
}

fn enex_placeholder(vault_rel: &str) -> String {
    format!("__jasper_enex_media/{vault_rel}")
}

fn replace_img_src_with_tag(html: &str, placeholder: &str, replacement_tag: &str) -> String {
    let encoded = percent_encode_href(placeholder);
    let mut out = html.to_string();
    let mut matched = false;
    for candidate in [&encoded, placeholder] {
        let needle = format!("src=\"{candidate}\"");
        while let Some(src_pos) = out.find(&needle) {
            let Some(tag_start) = out[..src_pos].rfind("<img") else {
                break;
            };
            let Some(tag_end_rel) = out[src_pos..].find('>') else {
                break;
            };
            let tag_end = src_pos + tag_end_rel + 1;
            out.replace_range(tag_start..tag_end, replacement_tag);
            matched = true;
        }
    }
    if !matched {
        out.push_str(&format!("\n<div>{replacement_tag}</div>"));
    }
    out
}

impl FormatExporter for EvernoteEnexExporter {
    fn id(&self) -> ExportFormatId {
        ExportFormatId::EvernoteEnex
    }

    fn destination_kind(&self) -> DestinationKind {
        DestinationKind::File
    }

    fn default_extension(&self) -> &'static str {
        "enex"
    }

    fn description(&self) -> &'static str {
        "Evernote XML archive (.enex) with embedded base64 attachments."
    }

    fn export(
        &self,
        ctx: &ExportContext,
        reader: &dyn VaultReader,
        opts: &ExportOptions,
        dest_path: &Path,
    ) -> Result<()> {
        let entries = reader.list_files()?;
        let notes = select_scope_files(&entries, &opts.scope, true)?;
        if notes.is_empty() {
            return Err(ExportError::InvalidData(
                "no markdown notes matched the selected scope".into(),
            ));
        }

        let index = VaultIndex::from_entries(&entries);
        let mut xml = String::new();
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        xml.push_str(
            "<!DOCTYPE en-export SYSTEM \"http://xml.evernote.com/pub/evernote-export4.dtd\">\n",
        );
        xml.push_str(&format!(
            "<en-export export-date=\"{}\" application=\"Jasper\" version=\"{}\">\n",
            now_enex_datetime(),
            crate::VERSION
        ));

        let total = notes.len() as u64;
        ctx.report_progress(0, total);

        for (idx, entry) in notes.iter().enumerate() {
            if ctx.should_stop() {
                return Err(ExportError::Cancelled);
            }
            ctx.status(format!("Exporting {}", entry.rel_path));
            let raw = match reader.read_text(&entry.rel_path) {
                Ok(t) => t,
                Err(err) => {
                    ctx.report_failed_err(&entry.rel_path, err);
                    ctx.report_progress(idx as u64 + 1, total);
                    continue;
                }
            };

            let parsed = parse_note(&raw);
            let title = parsed
                .properties
                .get("title")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| note_title_from_path(&entry.rel_path));

            let rewritten = rewrite_note_markdown(
                &raw,
                &entry.rel_path,
                "",
                &index,
                WikilinkMode::PlainText,
                FrontmatterMode::Strip,
                None,
                &mut |vault_rel, is_attachment| {
                    if is_attachment {
                        enex_placeholder(vault_rel)
                    } else {
                        vault_rel.to_string()
                    }
                },
            );

            let mut html_body = render_markdown_to_html_fragment(&rewritten.markdown);
            let mut resources: BTreeMap<String, (String, String, Vec<u8>)> = BTreeMap::new();

            if opts.include_attachments {
                for att in &rewritten.attachments {
                    match reader.read_bytes(att) {
                        Ok(bytes) => {
                            let hash = md5_hex(&bytes);
                            let mime = guess_mime(att).to_string();
                            let file_name = att.rsplit('/').next().unwrap_or(att).to_string();
                            let media_tag = format!(
                                "<en-media type=\"{}\" hash=\"{}\"/>",
                                escape_xml(&mime),
                                escape_xml(&hash)
                            );
                            html_body = replace_img_src_with_tag(
                                &html_body,
                                &enex_placeholder(att),
                                &media_tag,
                            );
                            resources.insert(hash, (mime, file_name, bytes));
                            ctx.report_attachment_success(att);
                        }
                        Err(err) => ctx.report_failed_err(att, err),
                    }
                }
            }

            let cdata_safe = html_body.replace("]]>", "]]]]><![CDATA[>");
            xml.push_str("  <note>\n");
            xml.push_str(&format!("    <title>{}</title>\n", escape_xml(&title)));
            xml.push_str("    <content><![CDATA[<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
            xml.push_str("<!DOCTYPE en-note SYSTEM \"http://xml.evernote.com/pub/enml2.dtd\">\n");
            xml.push_str(&format!("<en-note>{cdata_safe}</en-note>]]></content>\n"));
            if let Some(ms) = entry.created_ms {
                xml.push_str(&format!(
                    "    <created>{}</created>\n",
                    format_enex_datetime(ms)
                ));
            }
            if let Some(ms) = entry.modified_ms {
                xml.push_str(&format!(
                    "    <updated>{}</updated>\n",
                    format_enex_datetime(ms)
                ));
            }
            for tag in &parsed.tags {
                xml.push_str(&format!("    <tag>{}</tag>\n", escape_xml(tag)));
            }
            for (_hash, (mime, file_name, bytes)) in resources {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                xml.push_str("    <resource>\n");
                xml.push_str("      <data encoding=\"base64\">\n");
                xml.push_str(&wrap_base64_lines(&b64));
                xml.push_str("      </data>\n");
                xml.push_str(&format!("      <mime>{}</mime>\n", escape_xml(&mime)));
                xml.push_str("      <resource-attributes>\n");
                xml.push_str(&format!(
                    "        <file-name>{}</file-name>\n",
                    escape_xml(&file_name)
                ));
                xml.push_str("      </resource-attributes>\n");
                xml.push_str("    </resource>\n");
            }
            xml.push_str("  </note>\n");
            ctx.report_note_success(&entry.rel_path);
            ctx.report_progress(idx as u64 + 1, total);
        }

        xml.push_str("</en-export>\n");
        SingleFileSink::write(dest_path, xml.as_bytes())
    }
}
