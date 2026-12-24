//! Destination-name planning (port of `clean-duplicates.ts`).
//!
//! Notion links are written as `[[title]]` while pages convert, so every
//! title has to be settled before a single file exists. This pass:
//! renames colliding titles/attachment names per case-insensitive
//! filesystem semantics, flags entries whose names collide with anything
//! already in the vault (those links need the full path), and — with
//! `parents_in_subfolders` — nests pages that have children into their own
//! subfolder so folder-note layouts keep working.
//!
//! Unlike the reference, a run that updates or skips earlier imports plans
//! each page it already imported under that note's name. The reference
//! suffixes every name the vault holds, so its links pointed at `Page 1`
//! while the update went to `Page`.

use crate::formats::notion::info::{get_path_for_file, NotionResolverInfo, PathEntry};
use crate::util;
use std::collections::{HashMap, HashSet};

/// Every path already in the vault, collected case-insensitively.
struct ReservedPaths {
    taken: HashSet<String>,
}

impl ReservedPaths {
    fn new(existing: &[String]) -> Self {
        Self {
            taken: existing.iter().map(|p| normalize_lower(p)).collect(),
        }
    }

    fn add(&mut self, path: &str) {
        self.taken.insert(normalize_lower(path));
    }

    fn has(&self, path: &str) -> bool {
        self.taken.contains(&normalize_lower(path))
    }

    /// A free variant of `file_name` under `parent_path`, appending ` 1`,
    /// ` 2`, ... while taken, and reserving the result.
    fn take(&mut self, parent_path: &str, file_name: &str) -> String {
        let full = |candidate: &str| format!("{parent_path}{candidate}");
        let name = util::available_file_name(file_name, |candidate| self.has(&full(candidate)));
        self.add(&full(&name));
        name
    }
}

fn normalize_lower(path: &str) -> String {
    path.trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
        .to_lowercase()
}

/// Finds the note an earlier import wrote for a page, from the path the
/// page would get and its id.
pub type EarlierNote<'a> = &'a dyn Fn(&str, &str) -> Option<String>;

/// Plan destination names for every page and attachment in the export.
///
/// `earlier` is given when the run updates or skips earlier imports.
/// Attachments then keep their own names: writing one finds its earlier
/// copy, and the caller records where it landed.
pub fn clean_duplicates(
    info: &mut NotionResolverInfo,
    existing_vault_paths: &[String],
    target_folder_path: &str,
    parents_in_subfolders: bool,
    earlier: Option<EarlierNote>,
) {
    let mut reserved = ReservedPaths::new(existing_vault_paths);

    if parents_in_subfolders {
        move_parents_to_subfolders(info);
    }

    let is_windows = cfg!(windows);
    clean_duplicate_notes(info, target_folder_path, &mut reserved, earlier, is_windows);
    clean_duplicate_attachments(
        info,
        target_folder_path,
        &mut reserved,
        earlier.is_some(),
        is_windows,
    );
}

/// Flag the entries whose name occurs elsewhere in the export or the vault:
/// a bare wikilink to them needs a path. Runs once every name is final.
pub fn flag_ambiguous_names(info: &mut NotionResolverInfo, existing_vault_paths: &[String]) {
    let mut names: HashMap<String, usize> = HashMap::new();
    let mut existing: HashSet<String> = HashSet::new();
    for path in existing_vault_paths {
        *names.entry(base_name_lower(path)).or_default() += 1;
        existing.insert(normalize_lower(path));
    }
    // What an earlier import of this export left is not another file.
    let own: HashSet<String> = info
        .pages()
        .filter_map(|page| page.earlier_path.as_deref().map(normalize_lower))
        .chain(info.attachments().map(|a| {
            normalize_lower(&format!(
                "{}{}",
                a.target_parent_folder, a.name_with_extension
            ))
        }))
        .collect();
    for path in own.intersection(&existing) {
        if let Some(count) = names.get_mut(&base_name_lower(path)) {
            *count -= 1;
        }
    }
    names.retain(|_, count| *count > 0);

    for page in info.pages_mut() {
        let count = names
            .entry(format!("{}.md", page.title).to_lowercase())
            .or_default();
        page.full_link_path_needed = *count > 0;
        *count += 1;
    }
    for attachment in info.attachments_mut() {
        let count = names
            .entry(attachment.name_with_extension.to_lowercase())
            .or_default();
        attachment.full_link_path_needed = *count > 0;
        *count += 1;
    }
}

fn base_name_lower(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_lowercase()
}

fn clean_duplicate_notes(
    info: &mut NotionResolverInfo,
    target_folder_path: &str,
    reserved: &mut ReservedPaths,
    earlier: Option<EarlierNote>,
    is_windows: bool,
) {
    let page_ids: Vec<String> = info.page_ids();
    for id in page_ids {
        let (path, parent_ids, title) = {
            let page = info.page(&id).unwrap();
            (
                page.path.clone(),
                page.parent_ids.clone(),
                page.title.clone(),
            )
        };
        let parent_path = format!(
            "{target_folder_path}{}",
            get_path_for_file(
                info,
                PathEntry {
                    path: &path,
                    parent_ids: &parent_ids,
                }
            )
        );
        // Windows limits the whole path, so the writer cuts a long title by
        // its folder. Cut here too, or links name a note that is not there.
        let title =
            util::sanitize_file_name_for(&title, parent_path.trim_end_matches('/'), is_windows);
        let file_name = format!("{title}.md");
        let earlier_path = earlier.and_then(|find| find(&format!("{parent_path}{file_name}"), &id));
        let file_name = match &earlier_path {
            Some(path) => path.rsplit('/').next().unwrap_or(path).to_string(),
            None => reserved.take(&parent_path, &file_name),
        };
        if let Some(page) = info.page_mut(&id) {
            page.title = file_name
                .strip_suffix(".md")
                .unwrap_or(&file_name)
                .to_string();
            page.earlier_path = earlier_path;
        }
    }
}

/// Pages with children nest under their own id as a final parent, so the
/// folder-note layout survives (a parent page and its folder become one).
fn move_parents_to_subfolders(info: &mut NotionResolverInfo) {
    let mut notes_by_last_parent: HashSet<String> = HashSet::new();
    for page in info.pages() {
        if let Some(last) = page.parent_ids.last() {
            notes_by_last_parent.insert(last.clone());
        }
    }
    for attachment in info.attachments() {
        if let Some(last) = attachment.parent_ids.last() {
            notes_by_last_parent.insert(last.clone());
        }
    }
    let ids = info.page_ids();
    for id in ids {
        if notes_by_last_parent.contains(&id) {
            if let Some(page) = info.page_mut(&id) {
                page.parent_ids.push(id.clone());
            }
        }
    }
}

fn clean_duplicate_attachments(
    info: &mut NotionResolverInfo,
    target_folder_path: &str,
    reserved: &mut ReservedPaths,
    keep_names: bool,
    is_windows: bool,
) {
    let attachment_path = info.attachment_path.clone();
    // The reference's `./<folder>` shape writes into the note's own
    // folder; any other location is used as-is.
    let (in_note_folder, note_subfolder) = match attachment_path.strip_prefix("./") {
        Some(sub) => (true, Some(sub.trim_end_matches('/').to_string())),
        None => (false, None),
    };

    let paths: Vec<(String, String)> = info
        .attachments()
        .map(|a| (a.path.clone(), a.name_with_extension.clone()))
        .collect();

    for (path, original_name) in paths {
        let parent_folder_path = if in_note_folder {
            let attachment = info.attachment(&path).unwrap();
            let base = format!(
                "{target_folder_path}{}",
                get_path_for_file(
                    info,
                    PathEntry {
                        path: &attachment.path,
                        parent_ids: &attachment.parent_ids,
                    }
                )
            );
            match &note_subfolder {
                Some(sub) if !sub.is_empty() => format!("{base}{sub}/"),
                _ => base,
            }
        } else {
            format!("{}/", attachment_path.trim_end_matches('/'))
        };

        let original_name = util::sanitize_attachment_name_for(
            &original_name,
            parent_folder_path.trim_end_matches('/'),
            is_windows,
        );
        let new_name = if keep_names {
            original_name
        } else {
            reserved.take(&parent_folder_path, &original_name)
        };

        if let Some(attachment) = info.attachment_mut(&path) {
            attachment.name_with_extension = new_name;
            attachment.target_parent_folder = parent_folder_path;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::notion::info::{parse_file_info, NotionExportEntry, NotionResolverInfo};

    const ID1: &str = "a0000000000000000000000000000001";
    const ID2: &str = "a0000000000000000000000000000002";
    const ID3: &str = "a0000000000000000000000000000003";

    fn page_entry(title: &str, id: &str, folder: &str) -> (String, NotionExportEntry) {
        let name = format!("{title} {id}.html");
        let filepath = format!("{folder}/{name}");
        let html = format!(
            "<html><head><title>{title}</title></head><body><article id=\"{id}\"></article></body></html>"
        );
        (
            filepath.clone(),
            NotionExportEntry {
                filepath,
                name,
                extension: "html".to_string(),
                year: None,
                text: Some(html),
            },
        )
    }

    fn planned(
        entries: Vec<NotionExportEntry>,
        existing: &[String],
        attachment_path: &str,
    ) -> NotionResolverInfo {
        let mut info = NotionResolverInfo::new(attachment_path.to_string(), false);
        for entry in entries {
            let filepath = entry.filepath.clone();
            parse_file_info(&mut info, &entry)
                .map_err(|e| format!("{e} for {filepath}"))
                .unwrap();
        }
        clean_duplicates(&mut info, existing, "Out/", false, None);
        flag_ambiguous_names(&mut info, existing);
        info
    }

    fn titles(info: &NotionResolverInfo) -> Vec<String> {
        info.pages().map(|p| p.title.clone()).collect()
    }

    #[test]
    fn long_names_are_planned_as_the_writer_cuts_them_on_windows() {
        let long = "word ".repeat(38);
        let long = long.trim();
        let mut info = NotionResolverInfo::new("Out/Attachments".to_string(), false);
        parse_file_info(&mut info, &page_entry(long, ID1, "Export").1).unwrap();
        // Has a child, so it moves into a folder of its own name.
        parse_file_info(
            &mut info,
            &page_entry("Child", ID2, &format!("Export/{long} {ID1}")).1,
        )
        .unwrap();
        let name = format!("{long}.png");
        parse_file_info(
            &mut info,
            &NotionExportEntry {
                filepath: format!("Export/{name}"),
                name: name.clone(),
                extension: "png".to_string(),
                year: None,
                text: None,
            },
        )
        .unwrap();
        move_parents_to_subfolders(&mut info);
        let mut reserved = ReservedPaths::new(&[]);
        clean_duplicate_notes(&mut info, "Out/", &mut reserved, None, true);
        clean_duplicate_attachments(&mut info, "Out/", &mut reserved, false, true);

        assert!(titles(&info)[0].len() < long.len());
        for page in info.pages() {
            let parent = format!("Out/{}", get_path_for_file(&info, page.into()));
            let parent = parent.trim_end_matches('/');
            assert_eq!(
                util::sanitize_file_name_for(&page.title, parent, true),
                page.title,
                "the writer would cut it again"
            );
        }
        let image = info.attachments().next().unwrap();
        assert!(image.name_with_extension.len() < name.len());
        assert!(image.name_with_extension.ends_with(".png"));
        assert_eq!(
            util::sanitize_attachment_name_for(&image.name_with_extension, "Out/Attachments", true),
            image.name_with_extension
        );
    }

    #[test]
    fn pages_differing_only_in_case_each_get_a_name() {
        let info = planned(
            vec![
                page_entry("MYITEM", ID1, "Export").1,
                page_entry("MYITEM", ID2, "Export").1,
                page_entry("Myitem", ID3, "Export").1,
            ],
            &[],
            "",
        );
        assert_eq!(titles(&info), vec!["MYITEM", "MYITEM 1", "Myitem 2"]);
    }

    #[test]
    fn a_name_the_vault_already_holds_is_taken() {
        let info = planned(
            vec![page_entry("MYITEM", ID1, "Export").1],
            &["Out/Export/myitem.md".to_string()],
            "",
        );
        assert_eq!(titles(&info), vec!["MYITEM 1"]);
    }

    #[test]
    fn same_title_in_two_folders_is_two_free_names() {
        let info = planned(
            vec![
                page_entry("MYITEM", ID1, "Export").1,
                page_entry("MYITEM", ID2, "Export/Nested").1,
            ],
            &[],
            "",
        );
        assert_eq!(titles(&info), vec!["MYITEM", "MYITEM"]);
    }

    #[test]
    fn a_title_elsewhere_in_the_vault_needs_a_full_link_path() {
        let info = planned(
            vec![page_entry("MYITEM", ID1, "Export").1],
            &["Elsewhere/myitem.md".to_string()],
            "",
        );
        assert_eq!(titles(&info), vec!["MYITEM"]);
        assert!(info.pages().next().unwrap().full_link_path_needed);
    }

    #[test]
    fn attachments_differing_only_in_case_get_their_own_names() {
        let mut info = NotionResolverInfo::new("Attachments".to_string(), false);
        for (folder, name) in [
            ("Export", "Photo.png"),
            ("Export/Nested", "Photo.png"),
            ("Export/Deeper", "photo.png"),
        ] {
            let filepath = format!("{folder}/{name}");
            parse_file_info(
                &mut info,
                &NotionExportEntry {
                    filepath: filepath.clone(),
                    name: name.to_string(),
                    extension: "png".to_string(),
                    year: None,
                    text: None,
                },
            )
            .unwrap();
        }
        clean_duplicates(&mut info, &[], "Out/", false, None);
        let names: Vec<String> = info
            .attachments()
            .map(|a| a.name_with_extension.clone())
            .collect();
        assert_eq!(names, vec!["Photo.png", "Photo 1.png", "photo 2.png"]);
    }

    #[test]
    fn decoded_attachment_names_keep_their_extension_when_renamed() {
        let mut info = NotionResolverInfo::new("Attachments".to_string(), false);
        for folder in ["Export", "Export/Nested"] {
            let name = "My%20Photo.PNG";
            let filepath = format!("{folder}/{name}");
            parse_file_info(
                &mut info,
                &NotionExportEntry {
                    filepath: filepath.clone(),
                    name: name.to_string(),
                    extension: "PNG".to_string(),
                    year: None,
                    text: None,
                },
            )
            .unwrap();
        }
        clean_duplicates(&mut info, &[], "Out/", false, None);
        let names: Vec<String> = info
            .attachments()
            .map(|a| a.name_with_extension.clone())
            .collect();
        assert_eq!(names, vec!["My Photo.PNG", "My Photo 1.PNG"]);
    }

    #[test]
    fn parent_pages_nest_into_subfolders() {
        let parent_id = "b0000000000000000000000000000001";
        let child_id = "b0000000000000000000000000000002";
        let mut info = NotionResolverInfo::new(String::new(), false);
        let e = page_entry("The Parent", parent_id, "Export").1;
        parse_file_info(&mut info, &e).unwrap();
        parse_file_info(
            &mut info,
            &NotionExportEntry {
                filepath: format!("Export/The Parent {parent_id}/Child {child_id}.html"),
                name: format!("Child {child_id}.html"),
                extension: "html".to_string(),
                year: None,
                text: Some(format!(
                    "<html><head><title>Child</title></head><body><article id=\"{child_id}\"></article></body></html>"
                )),
            },
        )
        .unwrap();
        clean_duplicates(&mut info, &[], "Out/", true, None);

        let parent = info.page(parent_id).unwrap();
        // The parent page gains its own id as a final parent: it nests
        // under its own folder-note folder.
        assert_eq!(
            parent.parent_ids.last().map(String::as_str),
            Some(parent_id)
        );
        let child = info.page(child_id).unwrap();
        assert_eq!(
            crate::formats::notion::info::get_path_for_file(
                &info,
                PathEntry {
                    path: &child.path,
                    parent_ids: &child.parent_ids,
                }
            ),
            "The Parent/"
        );
    }
}
