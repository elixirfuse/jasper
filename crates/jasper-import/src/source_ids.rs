//! Source ids: a stable identifier from the source (a Bear note id, a
//! Notion page id, a Roam uid) stamped into each imported note's
//! frontmatter, so `Update` can find the note again after the source
//! renamed it. This mirrors the reference importer's `idProperty` /
//! `previouslyImported` / `indexImportedNotes`.
//!
//! Ids come from untrusted exports and the index is read from a synced,
//! untrusted vault, so both sides are validated and size-capped, and the
//! vault scan stats every file before reading it.

use crate::vault::VaultWriter;
use std::collections::HashMap;

/// Longest source id accepted, in bytes. Real ids are UUIDs, hex hashes or
/// short paths; anything longer is not an identifier.
pub const MAX_SOURCE_ID_BYTES: usize = 256;

/// Largest vault file the index reads (the app's text-file cap).
pub const MAX_TEXT_FILE_SIZE: u64 = 10 << 20;

/// Upper bound on markdown files the index reads in one run, and on folder
/// depth, so a pathological vault cannot stall or overflow an import.
const MAX_INDEXED_FILES: usize = 200_000;
const MAX_FOLDER_DEPTH: usize = 128;

/// The id as stored, or `None` when it cannot serve as one: empty, longer
/// than [`MAX_SOURCE_ID_BYTES`], or holding a control or line-break
/// character (which could end the frontmatter line and inject properties).
pub fn valid_source_id(raw: &str) -> Option<&str> {
    let id = raw.trim();
    if id.is_empty() || id.len() > MAX_SOURCE_ID_BYTES {
        return None;
    }
    let bad = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}');
    if id.chars().any(bad) {
        return None;
    }
    Some(id)
}

/// Put `property: id` first in the note's frontmatter, or add a block.
/// A note whose frontmatter already carries `property` is left as is (the
/// importer stamped it itself). The value goes through the YAML emitter,
/// so an id like `123` or `true` stays a string when read back.
pub fn stamp(content: &str, property: &str, id: &str) -> String {
    let value = crate::yaml::emit_document(&crate::yaml::Yaml::Str(id.to_string()));
    let line = format!("{property}: {}\n", value.trim_end());
    match frontmatter_lines(content) {
        Some(lines) => {
            if lines.iter().any(|l| is_key_line(l, property)) {
                return content.to_string();
            }
            let open = if content.starts_with("---\r\n") { 5 } else { 4 };
            format!("{}{line}{}", &content[..open], &content[open..])
        }
        None => format!("---\n{line}---\n{content}"),
    }
}

/// The source id recorded in a note's frontmatter, if valid.
pub fn recorded_id(content: &str, property: &str) -> Option<String> {
    // Cheap reject before a YAML parse: most notes do not carry the key.
    let lines = frontmatter_lines(content)?;
    if !lines.iter().any(|l| is_key_line(l, property)) {
        return None;
    }
    let (map, _) = crate::util::parse_front_matter_block(content)?;
    let id = map.get(property)?.as_str()?;
    valid_source_id(id).map(str::to_string)
}

/// Lines between an opening `---` and its closing `---`, when the note
/// starts with a closed frontmatter block.
fn frontmatter_lines(content: &str) -> Option<Vec<&str>> {
    let rest = content
        .strip_prefix("---\r\n")
        .or_else(|| content.strip_prefix("---\n"))?;
    let mut lines = Vec::new();
    for line in rest.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line == "---" {
            return Some(lines);
        }
        lines.push(line);
    }
    None
}

/// A top-level `key:` line (quoted keys are not used for ids).
fn is_key_line(line: &str, key: &str) -> bool {
    line.strip_prefix(key)
        .is_some_and(|rest| rest.starts_with(':'))
}

/// Vault notes by recorded source id, read once per run.
#[derive(Debug, Default)]
pub struct SourceIdIndex {
    /// `None` marks an id more than one note records: ambiguous, so it is
    /// never matched by id (the path fallback still applies). A note the
    /// user duplicated must not have the import pick one copy at random.
    by_id: HashMap<String, Option<String>>,
}

impl SourceIdIndex {
    /// Walk the vault's markdown files (dot-folders excluded) and index
    /// those recording `property`.
    pub fn scan(vault: &dyn VaultWriter, property: &str) -> Self {
        let mut index = Self::default();
        let mut stack = vec![(String::new(), 0usize)];
        let mut read = 0usize;
        while let Some((folder, depth)) = stack.pop() {
            for name in vault.list_dir(&folder) {
                if name.starts_with('.') {
                    continue;
                }
                let path = if folder.is_empty() {
                    name.clone()
                } else {
                    format!("{folder}/{name}")
                };
                if vault.is_folder(&path) {
                    if depth < MAX_FOLDER_DEPTH {
                        stack.push((path, depth + 1));
                    }
                    continue;
                }
                if !name.to_ascii_lowercase().ends_with(".md") {
                    continue;
                }
                // Stat before read: an unknown or oversized file is skipped.
                match vault.file_size(&path) {
                    Some(len) if len <= MAX_TEXT_FILE_SIZE => {}
                    _ => continue,
                }
                if read >= MAX_INDEXED_FILES {
                    return index;
                }
                read += 1;
                let Ok(bytes) = vault.read_file(&path) else {
                    continue;
                };
                let text = String::from_utf8_lossy(&bytes);
                if let Some(id) = recorded_id(&text, property) {
                    index.insert(id, path);
                }
            }
        }
        index
    }

    fn insert(&mut self, id: String, path: String) {
        self.by_id
            .entry(id)
            .and_modify(|slot| *slot = None)
            .or_insert(Some(path));
    }

    /// The one note recording `id`, if exactly one does.
    pub fn get(&self, id: &str) -> Option<&str> {
        self.by_id.get(id)?.as_deref()
    }
}

#[cfg(test)]
#[path = "source_ids_tests.rs"]
mod tests;
