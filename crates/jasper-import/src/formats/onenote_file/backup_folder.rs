//! Finds a OneNote backup folder inside a picked source tree (port of
//! `backup-folder.ts`, adapted to the snapshot source model: the walk is
//! synchronous over already-listed folders).

use crate::model::{SourceEntry, SourceFolder};

const SECTION_SUFFIX: &str = ".one";
const MAX_DEPTH: u32 = 2;

fn is_version(name: &str) -> bool {
    // `^\d+\.\d+$`
    let Some(dot) = name.find('.') else {
        return false;
    };
    let (major, rest) = name.split_at(dot);
    let minor = &rest[1..];
    !major.is_empty()
        && !minor.is_empty()
        && major.chars().all(|ch| ch.is_ascii_digit())
        && minor.chars().all(|ch| ch.is_ascii_digit())
}

fn is_section(name: &str) -> bool {
    name.to_lowercase().ends_with(SECTION_SUFFIX)
}

fn holds_a_section(folder: &SourceFolder, depth: u32) -> bool {
    let children = &folder.children;
    if children
        .iter()
        .any(|entry| matches!(entry, SourceEntry::File(file) if is_section(&file.name)))
    {
        return true;
    }
    if depth == 0 {
        return false;
    }

    for entry in children {
        if let SourceEntry::Folder(sub) = entry {
            if holds_a_section(sub, depth - 1) {
                return true;
            }
        }
    }

    false
}

fn version_number(name: &str) -> f64 {
    name.parse().unwrap_or(0.0)
}

/// The folder whose sections the importer should read: the first
/// version-numbered folder that holds a `.one` file (at any depth), or
/// the newest version folder, or the picked root itself.
pub(crate) fn find_backup_folder(root: &SourceFolder) -> &SourceFolder {
    let mut versions: Vec<&SourceFolder> = root
        .children
        .iter()
        .filter_map(|entry| entry.as_folder())
        .filter(|folder| is_version(&folder.name))
        .collect();
    versions.sort_by(|left, right| {
        version_number(&right.name)
            .partial_cmp(&version_number(&left.name))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    for version in &versions {
        for entry in &version.children {
            if let SourceEntry::Folder(candidate) = entry {
                if holds_a_section(candidate, MAX_DEPTH) {
                    return candidate;
                }
            }
        }
    }

    versions.into_iter().next().unwrap_or(root)
}
