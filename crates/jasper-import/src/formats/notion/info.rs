//! The resolver index built over an export before anything is written
//! (port of `notion-types.ts` + `parse-info.ts`).
//!
//! Pass one records every HTML page (id, title, parents, created/edited
//! readings) and every attachment (decoded name, parents). The pass is
//! lazily resolved: the ctime/mtime instants are only computed once the
//! whole export's date evidence has been observed, mirroring the
//! reference's getter-based deferral.

use crate::error::{ImportError, Result};
#[cfg(test)]
use crate::formats::notion::dates::export_year;
use crate::formats::notion::dates::{notion_date_value, NotionDateParser, NotionDateValue};
use crate::formats::notion::dom as dom_help;
use crate::formats::notion::utils::{get_notion_id, parse_parent_ids};
use crate::util;
use markup5ever_rcdom::Handle;
use std::collections::HashMap;

/// One exported page.
#[derive(Debug, Clone)]
pub struct NotionFileInfo {
    /// Tree-relative path of the source entry.
    pub path: String,
    /// Notion ids of the folder segments above the page.
    pub parent_ids: Vec<String>,
    pub title: String,
    /// Bare wikilinks need a path when the title collides anywhere.
    pub full_link_path_needed: bool,
    /// The `created_time` / `last_edited_time` property readings.
    created: Option<NotionDateValue>,
    modified: Option<NotionDateValue>,
    /// The export archive's year, for values written without one.
    year: Option<i32>,
    /// Instants, resolved after indexing (see `resolve_timestamps`).
    pub ctime_ms: Option<i64>,
    pub mtime_ms: Option<i64>,
}

/// One exported attachment.
#[derive(Debug, Clone)]
pub struct NotionAttachmentInfo {
    pub path: String,
    pub parent_ids: Vec<String>,
    /// The percent-decoded, sanitized file name.
    pub name_with_extension: String,
    /// The folder the attachment is written into (with trailing slash).
    pub target_parent_folder: String,
    pub full_link_path_needed: bool,
}

/// What one export entry hands to `parse_file_info`.
pub struct NotionExportEntry {
    pub filepath: String,
    pub name: String,
    pub extension: String,
    /// The archive's export year (from the file's mtime), when known.
    pub year: Option<i32>,
    /// The decoded text of HTML entries.
    pub text: Option<String>,
}

/// The pass-one index over an export.
#[derive(Default)]
pub struct NotionResolverInfo {
    pages: Vec<(String, NotionFileInfo)>,
    page_index: HashMap<String, usize>,
    attachments: Vec<(String, NotionAttachmentInfo)>,
    attachment_index: HashMap<String, usize>,
    /// The configured attachment location (`""` vault root, `/` same
    /// folder as the note, `./sub` note-relative, else a vault path).
    pub attachment_path: String,
    pub single_line_breaks: bool,
    pub date_parser: NotionDateParser,
}

impl NotionResolverInfo {
    pub fn new(attachment_path: String, single_line_breaks: bool) -> Self {
        Self {
            attachment_path,
            single_line_breaks,
            ..Default::default()
        }
    }

    pub fn page(&self, id: &str) -> Option<&NotionFileInfo> {
        self.page_index.get(id).map(|&i| &self.pages[i].1)
    }

    pub fn page_mut(&mut self, id: &str) -> Option<&mut NotionFileInfo> {
        let idx = *self.page_index.get(id)?;
        Some(&mut self.pages[idx].1)
    }

    /// Every recorded page id, in insertion order.
    pub fn page_ids(&self) -> Vec<String> {
        self.pages.iter().map(|(id, _)| id.clone()).collect()
    }

    pub fn pages(&self) -> impl Iterator<Item = &NotionFileInfo> {
        self.pages.iter().map(|(_, info)| info)
    }

    pub fn pages_mut(&mut self) -> impl Iterator<Item = &mut NotionFileInfo> {
        self.pages.iter_mut().map(|(_, info)| info)
    }

    pub fn attachment(&self, path: &str) -> Option<&NotionAttachmentInfo> {
        self.attachment_index
            .get(path)
            .map(|&i| &self.attachments[i].1)
    }

    pub fn attachment_mut(&mut self, path: &str) -> Option<&mut NotionAttachmentInfo> {
        let idx = *self.attachment_index.get(path)?;
        Some(&mut self.attachments[idx].1)
    }

    pub fn attachments(&self) -> impl Iterator<Item = &NotionAttachmentInfo> {
        self.attachments.iter().map(|(_, info)| info)
    }

    /// Any attachment whose source path contains `needle` (the reference's
    /// `Object.keys(info.pathsToAttachmentInfo).find(filename =>
    /// filename.includes(needle))`).
    pub fn attachment_containing(&self, needle: &str) -> Option<&NotionAttachmentInfo> {
        self.attachments
            .iter()
            .find(|(path, _)| path.contains(needle))
            .map(|(_, info)| info)
    }

    pub fn counts(&self) -> (usize, usize) {
        (self.pages.len(), self.attachments.len())
    }

    /// Compute ctime/mtime instants for every page. Called once after the
    /// indexing pass, when the export's date evidence is complete.
    pub fn resolve_timestamps(&mut self) {
        for (_, info) in self.pages.iter_mut() {
            info.ctime_ms = info
                .created
                .as_ref()
                .and_then(|v| self.date_parser.timestamp(v, info.year));
            info.mtime_ms = info
                .modified
                .as_ref()
                .and_then(|v| self.date_parser.timestamp(v, info.year));
        }
    }
}

/// Record one export entry into the index. HTML entries must carry a page
/// id on one of `<article>`'s / `<body>`'s children.
pub fn parse_file_info(info: &mut NotionResolverInfo, entry: &NotionExportEntry) -> Result<()> {
    if entry.extension == "html" {
        let text = entry.text.as_deref().unwrap_or("");
        let dom = dom_help::parse_document(text);
        info.date_parser.observe(&dom.document);
        let body =
            dom_help::find_first(&dom.document, &["body"]).unwrap_or_else(|| dom.document.clone());
        let mut id = None;
        for child in dom_help::element_children_of(&body) {
            let attr = dom_help::get_attr(&child, "id").unwrap_or_default();
            if let Some(found) = get_notion_id(&attr) {
                id = Some(found);
                break;
            }
        }
        let Some(id) = id else {
            return Err(ImportError::other(format!(
                "no id found for: {}",
                entry.filepath
            )));
        };

        let created =
            property_time(&body, "property-row-created_time").map(|t| notion_date_value(&t));
        let modified =
            property_time(&body, "property-row-last_edited_time").map(|t| notion_date_value(&t));

        // Notion cuts titles short and chops words in half; the complete
        // title is read from `<title>`.
        let parsed_title = dom_help::find_first(&dom.document, &["title"])
            .map(|t| dom_help::text_content(&t))
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "Untitled".to_string());

        let cleaned: String = parsed_title
            .replace('\n', " ")
            .replace([':', '/'], "-")
            .replace('#', "")
            .trim()
            .to_string();
        let title = strip_to_200(&util::sanitize_file_name(&cleaned, ""));

        info.pages.push((
            id.clone(),
            NotionFileInfo {
                path: entry.filepath.clone(),
                parent_ids: parse_parent_ids(&entry.filepath),
                title,
                full_link_path_needed: false,
                created,
                modified,
                year: entry.year,
                ctime_ms: None,
                mtime_ms: None,
            },
        ));
        info.page_index.insert(id, info.pages.len() - 1);
    } else {
        // Notion percent-encodes attachment names on export; decode them.
        // (Some unicode names are destroyed by Notion itself and cannot be
        // recovered.)
        let decoded = crate::formats::notion::utils::decode_uri_component(&entry.name);
        let name_with_extension = util::sanitize_attachment_name(&decoded, "");
        info.attachments.push((
            entry.filepath.clone(),
            NotionAttachmentInfo {
                path: entry.filepath.clone(),
                parent_ids: parse_parent_ids(&entry.filepath),
                name_with_extension,
                target_parent_folder: String::new(),
                full_link_path_needed: false,
            },
        ));
        info.attachment_index
            .insert(entry.filepath.clone(), info.attachments.len() - 1);
    }
    Ok(())
}

/// The first `<time>` inside the row classed `property-row-<kind>`.
fn property_time(body: &Handle, class_token: &str) -> Option<Handle> {
    for tr in dom_help::find_all_where(body, "tr", &|classes: &[String]| {
        classes.iter().any(|c| c == class_token)
    }) {
        if let Some(time) = dom_help::find_first(&tr, &["time"]) {
            return Some(time);
        }
    }
    None
}

/// Cut an over-long title at a word boundary around 200 characters.
fn strip_to_200(title: &str) -> String {
    if title.chars().count() < 200 {
        return title.to_string();
    }
    let words: Vec<&str> = title.split(' ').collect();
    let mut title_list: Vec<&str> = Vec::new();
    let mut length = 0usize;
    let mut i = 0usize;
    let mut has_complete_title = false;
    while length < 200 {
        match words.get(i) {
            None => {
                has_complete_title = true;
                break;
            }
            Some(word) => {
                title_list.push(word);
                length += word.chars().count() + 1;
                i += 1;
            }
        }
    }
    let mut stripped = title_list.join(" ");
    if !has_complete_title {
        stripped.push_str("...");
    }
    stripped
}

/// The vault path a page or attachment lives under: parent ids resolve to
/// their page titles (folder-note nesting); without ids the export's own
/// folder structure is used with the id suffixes stripped. The result is
/// the parent path with a trailing slash.
pub fn get_path_for_file(info: &NotionResolverInfo, entry: PathEntry) -> String {
    let path_names: Vec<&str> = entry.path.split('/').collect();

    if !entry.parent_ids.is_empty() {
        let mapped: Vec<String> = entry
            .parent_ids
            .iter()
            .filter_map(|parent_id| {
                if let Some(parent) = info.page(parent_id) {
                    return Some(parent.title.clone());
                }
                // Inline databases have no page and no folder-note title;
                // fall back to the folder segment that carries the id.
                path_names
                    .iter()
                    .find(|segment| segment.contains(parent_id.as_str()))
                    .map(|segment| segment.replace(&format!(" {parent_id}"), ""))
            })
            .filter(|part| !part.is_empty())
            // Folder names cannot end in a dot or a space.
            .map(|folder| folder.trim_end_matches(['.', ' ']).to_string())
            .filter(|part| !part.is_empty())
            .collect();

        if !mapped.is_empty() {
            return format!("{}/", mapped.join("/"));
        }
    }

    // Fall back to the original folder structure, ids stripped.
    let parent = match entry.path.rfind('/') {
        Some(idx) => &entry.path[..idx],
        None => return String::new(),
    };
    let folder_path: Vec<String> = parent
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| {
            // `FolderName <id>` keeps only the folder name.
            let mut name = segment.to_string();
            if let Some(id) = get_notion_id(segment) {
                if let Some(stripped) = name.strip_suffix(&format!(" {id}")) {
                    name = stripped.to_string();
                }
            }
            name.trim().to_string()
        })
        .filter(|segment| !segment.is_empty())
        .map(|folder| folder.trim_end_matches(['.', ' ']).to_string())
        .filter(|segment| !segment.is_empty())
        .collect();

    if folder_path.is_empty() {
        String::new()
    } else {
        format!("{}/", folder_path.join("/"))
    }
}

/// The path/parent-ids pair `get_path_for_file` needs (both info shapes
/// carry the same two fields).
pub struct PathEntry<'a> {
    pub path: &'a str,
    pub parent_ids: &'a [String],
}

impl<'a> From<&'a NotionFileInfo> for PathEntry<'a> {
    fn from(info: &'a NotionFileInfo) -> Self {
        PathEntry {
            path: &info.path,
            parent_ids: &info.parent_ids,
        }
    }
}

impl<'a> From<&'a NotionAttachmentInfo> for PathEntry<'a> {
    fn from(info: &'a NotionAttachmentInfo) -> Self {
        PathEntry {
            path: &info.path,
            parent_ids: &info.parent_ids,
        }
    }
}

/// A page's wall-clock timestamps for the written note file.
pub fn file_times(info: &NotionFileInfo) -> crate::time::FileTimes {
    // The reference writes ctime into both fields, then overrides mtime
    // when a distinct edited time exists.
    crate::time::FileTimes::from_millis(info.ctime_ms, info.mtime_ms.or(info.ctime_ms))
}

// The wall-clock `created`/`modified` readings are kept private; the
// resolved instants live on [`NotionFileInfo`].

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::notion::utils;

    fn entry(
        filepath: &str,
        name: &str,
        extension: &str,
        text: Option<String>,
    ) -> NotionExportEntry {
        NotionExportEntry {
            filepath: filepath.to_string(),
            name: name.to_string(),
            extension: extension.to_string(),
            year: None,
            text,
        }
    }

    fn page_html(title: &str, id: &str) -> String {
        format!(
            "<html><head><title>{title}</title></head><body><article id=\"{id}\"><div class=\"page-body\"><p>Body.</p></div></article></body></html>"
        )
    }

    #[test]
    fn records_pages_and_attachments() {
        let id = "0123456789abcdef0123456789abcdef";
        let mut info = NotionResolverInfo::new(String::new(), false);
        let path = format!("Export/Page {id}.html");
        parse_file_info(
            &mut info,
            &entry(
                &path,
                &format!("Page {id}.html"),
                "html",
                Some(page_html("My Page", id)),
            ),
        )
        .unwrap();
        parse_file_info(
            &mut info,
            &entry("Export/image%20one.png", "image%20one.png", "png", None),
        )
        .unwrap();

        let page = info.page(id).unwrap();
        assert_eq!(page.title, "My Page");
        assert!(page.parent_ids.is_empty());
        assert_eq!(page.path, path);

        let attachment = info.attachment("Export/image%20one.png").unwrap();
        assert_eq!(attachment.name_with_extension, "image one.png");

        // A name over the vault's limit is cut before its extension.
        let long = format!("{}.pdf", "\u{6587}".repeat(81));
        let path = format!("Export/{long}");
        parse_file_info(&mut info, &entry(&path, &long, "pdf", None)).unwrap();
        let attachment = info.attachment(&path).unwrap();
        assert!(attachment.name_with_extension.ends_with("\u{6587}.pdf"));
    }

    #[test]
    fn html_without_a_page_id_is_rejected() {
        let mut info = NotionResolverInfo::new(String::new(), false);
        let err = parse_file_info(
            &mut info,
            &entry(
                "Export/index.html",
                "index.html",
                "html",
                Some("<html><body></body></html>".into()),
            ),
        )
        .unwrap_err();
        assert!(err.to_string().contains("no id found"));
    }

    #[test]
    fn paths_resolve_through_parent_titles() {
        let parent_id = "0123456789abcdef0123456789abcdef";
        let child_id = "1123456789abcdef0123456789abcdef";
        let mut info = NotionResolverInfo::new(String::new(), false);
        parse_file_info(
            &mut info,
            &entry(
                &format!("Root/Parent {parent_id}.html"),
                &format!("Parent {parent_id}.html"),
                "html",
                Some(page_html("The Parent", parent_id)),
            ),
        )
        .unwrap();
        parse_file_info(
            &mut info,
            &entry(
                &format!("Root/Parent {parent_id}/Child {child_id}.html"),
                &format!("Child {child_id}.html"),
                "html",
                Some(page_html("The Child", child_id)),
            ),
        )
        .unwrap();

        let child = info.page(child_id).unwrap();
        assert_eq!(
            get_path_for_file(&info, PathEntry::from(child)),
            "The Parent/".to_string()
        );
        // Without resolvable parent ids the export's own folder structure
        // (ids stripped) is the path.
        let parent = info.page(parent_id).unwrap();
        assert_eq!(get_path_for_file(&info, PathEntry::from(parent)), "Root/");
    }

    #[test]
    fn paths_fall_back_to_id_stripped_folders() {
        let id = "0123456789abcdef0123456789abcdef";
        let mut info = NotionResolverInfo::new(String::new(), false);
        parse_file_info(
            &mut info,
            &entry(
                &format!("Work Folder 9123456789abcdef0123456789abcdez/Page {id}.html"),
                &format!("Page {id}.html"),
                "html",
                Some(page_html("Page", id)),
            ),
        )
        .unwrap();
        let page = info.page(id).unwrap();
        // The folder segment carries a 32-char run that resolves to no
        // page; it is used with its id suffix stripped.
        let path = get_path_for_file(&info, PathEntry::from(page));
        assert_eq!(path, "Work Folder/");
    }

    #[test]
    fn long_titles_cut_at_word_boundaries() {
        let id = "0123456789abcdef0123456789abcdef";
        let long_title = "word ".repeat(60);
        let mut info = NotionResolverInfo::new(String::new(), false);
        parse_file_info(
            &mut info,
            &entry(
                &format!("Page {id}.html"),
                &format!("Page {id}.html"),
                "html",
                Some(page_html(long_title.trim(), id)),
            ),
        )
        .unwrap();
        let page = info.page(id).unwrap();
        assert!(page.title.chars().count() <= 210, "{}", page.title.len());
        assert!(page.title.ends_with("...") || page.title.split(' ').count() < 60);
    }

    #[test]
    fn year_comes_from_the_entry() {
        let id = "0123456789abcdef0123456789abcdef";
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{id}\"><div class=\"page-body\"></div></article></body></html>"
        );
        let mut info = NotionResolverInfo::new(String::new(), false);
        parse_file_info(
            &mut info,
            &NotionExportEntry {
                filepath: format!("P {id}.html"),
                name: format!("P {id}.html"),
                extension: "html".to_string(),
                year: export_year(Some(1_704_067_200_000)),
                text: Some(html),
            },
        )
        .unwrap();
        assert_eq!(info.page(id).unwrap().year, Some(2024));
        let _ = utils::get_notion_id(id);
    }
}
