//! Opens `.onepkg2`/`.onepkg` cabinets and bare `.one` stores, listing and
//! reading their sections (port of `package.ts`).

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

use super::cabinet::{read_cabinet, read_cabinet_index, CabinetLimits};
use super::errors::{OneNoteError, OrResult};
use super::onestore::options::ReaderOptions;
use super::onestore::revision_store::{read_revision_store, RevisionStore};
use super::onex::{inspect_onex, is_compound_file, OnexKind};
use super::semantic::content::Section;
use super::semantic::map::map_section;

/// One section found in a package: its archive path, display title, the
/// section groups it sits in (outermost first), and its bytes.
#[derive(Debug, Clone)]
pub(crate) struct SectionEntry {
    pub name: String,
    pub title: String,
    pub groups: Vec<String>,
    pub data: Vec<u8>,
}

impl SectionEntry {
    /// Parses and maps the section.
    pub fn read(&self, options: &ReaderOptions) -> OrResult<Section> {
        let store = read_revision_store(&self.data, options)?;
        map_section(&store, options)
    }

    /// Parses the section's object graph without mapping it.
    pub fn store(&self, options: &ReaderOptions) -> OrResult<RevisionStore> {
        read_revision_store(&self.data, options)
    }
}

fn is_section(name: &str) -> bool {
    let lowered = name.to_lowercase();
    lowered.len() >= 4 && lowered.ends_with(".one")
}

fn title_of(name: &str) -> String {
    let without_path = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let lowered = without_path.to_lowercase();
    if lowered.ends_with(".one") {
        without_path[..without_path.len() - 4].to_string()
    } else {
        without_path.to_string()
    }
}

/// A packaged section may sit inside section groups, which the archive
/// records as a path on its entry. Keeping them is what stops a grouped
/// notebook arriving flat.
pub(crate) fn groups_of(name: &str) -> Vec<String> {
    let mut parts: Vec<&str> = name.split(['\\', '/']).collect();
    parts.pop();
    parts
        .iter()
        .filter(|part| !part.is_empty() && **part != ".")
        .map(|part| (*part).to_string())
        .collect()
}

pub(crate) fn is_package(data: &[u8]) -> bool {
    data.len() >= 4 && data[0] == 0x4d && data[1] == 0x53 && data[2] == 0x43 && data[3] == 0x46
}

/// Names the sections inside a package (or a bare section file) without
/// expanding them.
pub(crate) fn list_sections(
    data: &[u8],
    fallback_name: &str,
    limits: &CabinetLimits,
) -> OrResult<Vec<(String, String, Vec<String>)>> {
    if !is_package(data) {
        return Ok(vec![(
            fallback_name.to_string(),
            title_of(fallback_name),
            Vec::new(),
        )]);
    }

    let index = read_cabinet_index(data, limits)?;
    Ok(index
        .entries
        .iter()
        .filter(|entry| is_section(&entry.name))
        .map(|entry| {
            (
                entry.name.clone(),
                title_of(&entry.name),
                groups_of(&entry.name),
            )
        })
        .collect())
}

/// Expands the requested sections out of a package (or reads a bare
/// section file).
pub(crate) fn read_sections(
    data: &[u8],
    fallback_name: &str,
    wanted: Option<&std::collections::HashSet<String>>,
    limits: &CabinetLimits,
) -> OrResult<Vec<SectionEntry>> {
    if is_compound_file(data) {
        let kind = inspect_onex(data)?;
        return Err(if kind == OnexKind::RightsProtected {
            OneNoteError::new(
                "ONENOTE_ONEX_PROTECTED",
                "The .onex file is rights-protected and its contents are encrypted.",
            )
        } else {
            OneNoteError::new(
                "ONENOTE_ONEX_UNSUPPORTED",
                "The .onex file is a compound document this importer does not recognise.",
            )
        });
    }

    if !is_package(data) {
        return Ok(vec![SectionEntry {
            name: fallback_name.to_string(),
            title: title_of(fallback_name),
            groups: Vec::new(),
            data: data.to_vec(),
        }]);
    }

    Ok(read_cabinet(
        data,
        limits,
        Some(&|name: &str| is_section(name) && wanted.is_none_or(|wanted| wanted.contains(name))),
    )?
    .into_iter()
    .map(|entry| {
        let groups = groups_of(&entry.name);
        let title = title_of(&entry.name);
        SectionEntry {
            name: entry.name,
            title,
            groups,
            data: entry.data,
        }
    })
    .collect())
}
