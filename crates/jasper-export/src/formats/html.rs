//! HTML exporters: single self-contained HTML file and multi-page HTML site folder.

use crate::context::ExportContext;
use crate::error::{ExportError, Result};
use crate::formats::markdown_shared::note_title_from_path;
use crate::formats::{DestinationKind, ExportFormatId, FormatExporter};
use crate::html_render::{is_image_path, render_note_html, HtmlDialect, TargetOut};
use crate::markdown::{
    escape_xml, percent_decode, percent_encode_href, relative_posix_path, rewrite_note_markdown,
    wrap_html_document, VaultIndex,
};
use crate::options::{ExportOptions, FrontmatterMode, WikilinkMode};
use crate::reader::{select_scope_files, VaultReader};
use crate::sink::{ExportSink, FsExportSink, SingleFileSink};
use base64::Engine as _;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

const MAX_INLINE_IMAGE_BYTES: usize = 25 * 1024 * 1024;

pub struct HtmlFileExporter;
pub struct HtmlFolderExporter;

fn mime_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "tif" | "tiff" => "image/tiff",
        _ => "application/octet-stream",
    }
}

const INLINE_PLACEHOLDER: &str = "__jasper_inline/";
/// Followed by the note's number and an optional `#heading-slug`.
const NOTE_PLACEHOLDER: &str = "__jasper_note/";

/// Point the links between the notes of one page at their sections. This runs
/// when every note is rendered, because a link can lead to a later one. A link
/// to a missing heading goes to its note, and one to a note that could not be
/// rendered keeps only its text.
fn link_sections(html: &str, anchors: &HashSet<String>, multi: bool) -> String {
    // Note text cannot contain this: the renderer escapes `<`.
    let open = format!("<a href=\"{NOTE_PLACEHOLDER}");
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find(&open) {
        out.push_str(&rest[..at]);
        let tail = &rest[at + open.len()..];
        let Some(quote) = tail.find('"') else {
            rest = &rest[at..];
            break;
        };
        let (note, slug) = tail[..quote]
            .split_once('#')
            .unwrap_or((&tail[..quote], ""));
        let section = format!("note-{note}");
        let slug = percent_decode(slug);
        let heading = if multi {
            format!("{section}-{slug}")
        } else {
            slug
        };
        if let Some(id) = [heading, section].iter().find(|id| anchors.contains(*id)) {
            out.push_str(&format!("<a href=\"#{}", percent_encode_href(id)));
            rest = &tail[quote..];
        } else {
            let text = tail.find('>').map_or("", |end| &tail[end + 1..]);
            let end = text.find("</a>").unwrap_or(text.len());
            out.push_str(&text[..end]);
            rest = text[end..].strip_prefix("</a>").unwrap_or("");
        }
    }
    out.push_str(rest);
    out
}

impl FormatExporter for HtmlFileExporter {
    fn id(&self) -> ExportFormatId {
        ExportFormatId::Html
    }

    fn destination_kind(&self) -> DestinationKind {
        DestinationKind::File
    }

    fn default_extension(&self) -> &'static str {
        "html"
    }

    fn description(&self) -> &'static str {
        "Self-contained HTML document with embedded images."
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
        let total = notes.len() as u64;
        ctx.report_progress(0, total);

        let mut combined_body = String::new();
        let multi = notes.len() > 1;
        let note_numbers: HashMap<&str, usize> = notes
            .iter()
            .enumerate()
            .map(|(idx, entry)| (entry.rel_path.as_str(), idx))
            .collect();
        let mut anchors: HashSet<String> = HashSet::new();
        if multi {
            combined_body.push_str("<nav class=\"jasper-toc\"><h2>Notes</h2><ul>");
            for (idx, entry) in notes.iter().enumerate() {
                let title = note_title_from_path(&entry.rel_path);
                combined_body.push_str(&format!(
                    "<li><a href=\"#note-{idx}\">{}</a></li>",
                    escape_xml(&title)
                ));
            }
            combined_body.push_str("</ul></nav><hr/>");
        }

        for (idx, entry) in notes.iter().enumerate() {
            if ctx.should_stop() {
                return Err(ExportError::Cancelled);
            }
            ctx.status(format!("Rendering {}", entry.rel_path));
            let raw = match reader.read_text(&entry.rel_path) {
                Ok(t) => t,
                Err(err) => {
                    ctx.report_failed_err(&entry.rel_path, err);
                    ctx.report_progress(idx as u64 + 1, total);
                    continue;
                }
            };
            let title = note_title_from_path(&entry.rel_path);
            let h1 = if opts.title_as_h1 {
                Some(title.as_str())
            } else {
                None
            };
            let rewritten = rewrite_note_markdown(
                &raw,
                &entry.rel_path,
                "",
                &index,
                if opts.wikilink_mode == WikilinkMode::KeepWikilinks {
                    WikilinkMode::PlainText
                } else {
                    opts.wikilink_mode
                },
                FrontmatterMode::Strip,
                h1,
                &mut |vault_rel, is_attachment| {
                    if is_attachment {
                        return Some(format!("{INLINE_PLACEHOLDER}{vault_rel}"));
                    }
                    let number = note_numbers.get(vault_rel)?;
                    Some(format!("{NOTE_PLACEHOLDER}{number}"))
                },
            );

            let mut embedded: HashMap<&str, String> = HashMap::new();
            if opts.include_attachments {
                for att in &rewritten.attachments {
                    if !is_image_path(att) {
                        continue;
                    }
                    let bytes = match reader.read_bytes(att) {
                        Ok(bytes) => bytes,
                        Err(err) => {
                            ctx.report_failed_err(att, err);
                            continue;
                        }
                    };
                    if bytes.len() > MAX_INLINE_IMAGE_BYTES {
                        let limit = MAX_INLINE_IMAGE_BYTES >> 20;
                        ctx.report_skipped(att, Some(format!("over {limit} MiB, not embedded")));
                        continue;
                    }
                    let ext = att.rsplit('.').next().unwrap_or("");
                    let mime = mime_for_ext(ext);
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    let data_uri = format!("data:{mime};base64,{b64}");
                    embedded.insert(att, data_uri);
                    ctx.report_attachment_success(att);
                }
            }

            let section = format!("note-{idx}");
            let rendered = render_note_html(
                &rewritten.markdown,
                HtmlDialect::Html {
                    section: multi.then_some(section.as_str()),
                },
                &mut |url, _| {
                    let decoded = percent_decode(&url);
                    match decoded.strip_prefix(INLINE_PLACEHOLDER) {
                        // What is not embedded has no place to link to.
                        Some(att) => match embedded.get(att) {
                            Some(data_uri) => TargetOut::Url(data_uri.clone()),
                            None => TargetOut::Text,
                        },
                        None => TargetOut::Url(url),
                    }
                },
            );
            anchors.extend(rendered.anchors);
            let frag = rendered.html;
            if multi {
                combined_body.push_str(&format!("<section id=\"{section}\">{frag}</section><hr/>"));
                anchors.insert(section);
            } else {
                combined_body.push_str(&frag);
            }
            ctx.report_note_success(&entry.rel_path);
            ctx.report_progress(idx as u64 + 1, total);
        }

        let doc_title = if notes.len() == 1 {
            note_title_from_path(&notes[0].rel_path)
        } else {
            reader.vault_name().to_string()
        };
        let combined_body = link_sections(&combined_body, &anchors, multi);
        let doc = wrap_html_document(&doc_title, &combined_body, None);
        SingleFileSink::write(dest_path, doc.as_bytes())
    }
}

fn alloc_unique_rel_path(candidate: &str, used: &mut BTreeSet<String>) -> String {
    if used.insert(candidate.to_ascii_lowercase()) {
        return candidate.to_string();
    }
    let (dir, file) = match candidate.rsplit_once('/') {
        Some((d, f)) => (Some(d), f),
        None => (None, candidate),
    };
    let (stem, ext) = match file.rfind('.') {
        Some(idx) if idx > 0 => (&file[..idx], &file[idx..]),
        _ => (file, ""),
    };
    for n in 2..10_000u32 {
        let numbered = match dir {
            Some(d) => format!("{d}/{stem}-{n}{ext}"),
            None => format!("{stem}-{n}{ext}"),
        };
        if used.insert(numbered.to_ascii_lowercase()) {
            return numbered;
        }
    }
    candidate.to_string()
}

fn alloc_asset_out(
    vault_rel: &str,
    asset_out_map: &mut BTreeMap<String, String>,
    used_asset_paths: &mut BTreeSet<String>,
) -> String {
    if let Some(existing) = asset_out_map.get(vault_rel) {
        return existing.clone();
    }
    let base = vault_rel.rsplit('/').next().unwrap_or(vault_rel);
    let candidate = format!("assets/{base}");
    let out = alloc_unique_rel_path(&candidate, used_asset_paths);
    asset_out_map.insert(vault_rel.to_string(), out.clone());
    out
}

impl FormatExporter for HtmlFolderExporter {
    fn id(&self) -> ExportFormatId {
        ExportFormatId::HtmlFolder
    }

    fn destination_kind(&self) -> DestinationKind {
        DestinationKind::Folder
    }

    fn default_extension(&self) -> &'static str {
        ""
    }

    fn description(&self) -> &'static str {
        "Multi-page HTML folder with index.html, linked pages, and assets."
    }

    fn export(
        &self,
        ctx: &ExportContext,
        reader: &dyn VaultReader,
        opts: &ExportOptions,
        dest_path: &Path,
    ) -> Result<()> {
        let sink = FsExportSink::new(dest_path)?;
        let entries = reader.list_files()?;
        let notes = select_scope_files(&entries, &opts.scope, true)?;
        if notes.is_empty() {
            ctx.report_message("No markdown notes matched the selected scope.");
            return Ok(());
        }

        let index = VaultIndex::from_entries(&entries);
        let mut note_out_map: BTreeMap<String, String> = BTreeMap::new();
        let mut used_note_paths = BTreeSet::new();
        for entry in &notes {
            let stem = entry
                .rel_path
                .strip_suffix(".md")
                .or_else(|| entry.rel_path.strip_suffix(".MD"))
                .unwrap_or(&entry.rel_path);
            let candidate = if opts.flatten_folders {
                let base = stem.rsplit('/').next().unwrap_or(stem);
                format!("{base}.html")
            } else {
                format!("{stem}.html")
            };
            let out_rel = alloc_unique_rel_path(&candidate, &mut used_note_paths);
            note_out_map.insert(entry.rel_path.clone(), out_rel);
        }

        let index_filename = if !used_note_paths.contains("index.html") {
            "index.html"
        } else if !used_note_paths.contains("_index.html") {
            "_index.html"
        } else {
            "_jasper_index.html"
        };

        let mut asset_out_map: BTreeMap<String, String> = BTreeMap::new();
        let mut used_asset_paths = BTreeSet::new();
        let mut written_assets = BTreeSet::new();
        let total = notes.len() as u64;
        ctx.report_progress(0, total);

        for (idx, entry) in notes.iter().enumerate() {
            if ctx.should_stop() {
                return Err(ExportError::Cancelled);
            }
            let out_rel = &note_out_map[&entry.rel_path];
            ctx.status(format!("Exporting {out_rel}"));
            let raw = match reader.read_text(&entry.rel_path) {
                Ok(t) => t,
                Err(err) => {
                    ctx.report_failed_err(&entry.rel_path, err);
                    ctx.report_progress(idx as u64 + 1, total);
                    continue;
                }
            };
            let title = note_title_from_path(&entry.rel_path);
            let h1 = if opts.title_as_h1 {
                Some(title.as_str())
            } else {
                None
            };
            let rewritten = rewrite_note_markdown(
                &raw,
                &entry.rel_path,
                out_rel,
                &index,
                WikilinkMode::StandardMarkdown,
                FrontmatterMode::Strip,
                h1,
                &mut |vault_rel, is_attachment| {
                    if is_attachment {
                        Some(alloc_asset_out(
                            vault_rel,
                            &mut asset_out_map,
                            &mut used_asset_paths,
                        ))
                    } else {
                        note_out_map.get(vault_rel).cloned()
                    }
                },
            );

            if opts.include_attachments {
                for att in &rewritten.attachments {
                    if written_assets.insert(att.clone()) {
                        let asset_out =
                            alloc_asset_out(att, &mut asset_out_map, &mut used_asset_paths);
                        match reader.read_bytes(att) {
                            Ok(bytes) => {
                                if let Err(err) = sink.write_file(&asset_out, &bytes) {
                                    ctx.report_failed_err(att, err);
                                } else {
                                    ctx.report_attachment_success(&asset_out);
                                }
                            }
                            Err(err) => ctx.report_failed_err(att, err),
                        }
                    }
                }
            }

            let frag = render_note_html(
                &rewritten.markdown,
                HtmlDialect::Html { section: None },
                &mut |url, _| TargetOut::Url(url),
            )
            .html;
            let note_dir = out_rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
            let back = relative_posix_path(note_dir, index_filename);
            let doc = wrap_html_document(&title, &frag, Some(&back));
            if let Err(err) = sink.write_file(out_rel, doc.as_bytes()) {
                ctx.report_failed_err(&entry.rel_path, err);
            } else {
                ctx.report_note_success(out_rel);
            }
            ctx.report_progress(idx as u64 + 1, total);
        }

        let mut list_html = String::from("<h1>");
        list_html.push_str(&escape_xml(reader.vault_name()));
        list_html.push_str("</h1><ul>");
        for (src, html_rel) in &note_out_map {
            let label = note_title_from_path(src);
            list_html.push_str(&format!(
                "<li><a href=\"{}\">{}</a></li>",
                escape_xml(&percent_encode_href(html_rel)),
                escape_xml(&label)
            ));
        }
        list_html.push_str("</ul>");
        let index_doc = wrap_html_document(reader.vault_name(), &list_html, None);
        sink.write_file(index_filename, index_doc.as_bytes())?;
        sink.finish()
    }
}
