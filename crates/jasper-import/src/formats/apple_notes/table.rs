//! Apple Notes table attachment conversion (port of `convert-table.ts`).
//!
//! Tables are stored as CRDT mergeable data: everything is references with
//! layers of indirection. The converter finds the root `ICTable` object,
//! resolves the row/column orderings through their UUID indices, then walks
//! the cell dictionary rendering each cell as a table-cell note (newlines
//! become `<br>`, pipes are escaped).

use super::note::{NoteContext, NoteConverter};
use super::proto::{self, MergeableDataObjectEntry, ObjectId};
use crate::error::{ImportError, Result};
use std::collections::HashMap;

/// Key names in the mergeable data (`MergeableDataObjectKeyItem`s).
mod key {
    pub const ROWS: &str = "crRows";
    pub const COLUMNS: &str = "crColumns";
    pub const CELL_COLUMNS: &str = "cellColumns";
}

/// The root table object's type marker.
const TABLE_TYPE: &str = "com.apple.notes.ICTable";

pub(crate) struct TableConverter {
    keys: Vec<String>,
    types: Vec<String>,
    uuids: Vec<String>,
    objects: Vec<proto::MergeableDataObjectEntry>,
    row_locations: HashMap<String, usize>,
    row_count: usize,
    column_locations: HashMap<String, usize>,
    column_count: usize,
}

impl TableConverter {
    pub fn new(table: proto::MergableDataProto) -> Self {
        let data = table
            .mergable_data_object
            .and_then(|o| o.data)
            .unwrap_or_default();
        Self {
            keys: data.key_items,
            types: data.type_items,
            uuids: data.uuid_items.iter().map(|u| uuid_to_string(u)).collect(),
            objects: data.entries,
            row_locations: HashMap::new(),
            row_count: 0,
            column_locations: HashMap::new(),
            column_count: 0,
        }
    }

    /// Build the cell grid, or `None` when the references do not resolve
    /// (the caller renders an empty table, as the reference does).
    pub fn parse<C: NoteContext>(&mut self, ctx: &mut C) -> Result<Option<Vec<Vec<String>>>> {
        // Find the root table object first.
        let root = self.objects.iter().position(|entry| {
            entry
                .custom_map
                .as_ref()
                .and_then(|m| m.kind)
                .and_then(|kind| self.types.get(kind as usize))
                .map(String::as_str)
                == Some(TABLE_TYPE)
        });
        let Some(root_index) = root else {
            return Ok(None);
        };
        let map_entries: Vec<super::proto::MapEntry> = self.objects[root_index]
            .custom_map
            .as_ref()
            .map(|m| m.map_entries.clone())
            .unwrap_or_default();

        let mut cell_data: Option<MergeableDataObjectEntry> = None;
        for entry in &map_entries {
            let Some(value) = entry.value.as_ref() else {
                continue;
            };
            let key_name = entry
                .key
                .and_then(|k| self.keys.get(k.max(0) as usize).cloned());
            let object = value
                .object_index
                .and_then(|idx| self.objects.get(idx.max(0) as usize))
                .cloned();
            let Some(object) = object else {
                continue;
            };
            match key_name.as_deref() {
                Some(key::ROWS) => {
                    if let Some((locations, count)) = self.find_locations(&object) {
                        self.row_locations = locations;
                        self.row_count = count;
                    }
                }
                Some(key::COLUMNS) => {
                    if let Some((locations, count)) = self.find_locations(&object) {
                        self.column_locations = locations;
                        self.column_count = count;
                    }
                }
                Some(key::CELL_COLUMNS) => cell_data = Some(object),
                _ => {}
            }
        }

        let Some(cell_data) = cell_data else {
            return Ok(None);
        };
        // Both axis lengths come straight from the blob: a few hundred KiB
        // of ordering entries claimed a 10^10-cell grid that compute_cells
        // allocated up front. Real tables are far below this.
        if self.row_count.saturating_mul(self.column_count) > MAX_TABLE_CELLS {
            return Ok(None);
        }
        Ok(Some(self.compute_cells(&cell_data, ctx)?))
    }

    /// Compute row/column locations: a mapping of UUID to position plus the
    /// total count for each axis.
    fn find_locations(
        &self,
        object: &MergeableDataObjectEntry,
    ) -> Option<(HashMap<String, usize>, usize)> {
        let ordering = object.ordered_set.as_ref()?.ordering.as_ref()?;
        let array = ordering.array.as_ref()?;
        let ordering_list: Vec<String> = array
            .attachments
            .iter()
            .map(|a| a.uuid.as_deref().map(uuid_to_string).unwrap_or_default())
            .collect();
        let positions: HashMap<&str, usize> = ordering_list
            .iter()
            .enumerate()
            .map(|(i, uuid)| (uuid.as_str(), i))
            .collect();

        let contents = ordering.contents.as_ref()?;
        let mut indices: HashMap<String, usize> = HashMap::new();
        for element in &contents.elements {
            let key = self.target_uuid(element.key.as_ref())?;
            let value = self.target_uuid(element.value.as_ref())?;
            if let Some(position) = positions.get(key.as_str()).copied() {
                indices.insert(value, position);
            }
        }
        Some((indices, ordering_list.len()))
    }

    /// Build the table array and format each cell.
    fn compute_cells<C: NoteContext>(
        &mut self,
        cell_data: &MergeableDataObjectEntry,
        ctx: &mut C,
    ) -> Result<Vec<Vec<String>>> {
        let mut result = vec![vec![String::new(); self.column_count]; self.row_count];

        let elements = cell_data
            .dictionary
            .as_ref()
            .map(|d| d.elements.clone())
            .unwrap_or_default();
        let mut evaluated = 0usize;
        let mut cell_bytes = 0usize;
        for column in &elements {
            let Some(col) = self
                .target_uuid(column.key.as_ref())
                .and_then(|uuid| self.column_locations.get(&uuid).copied())
            else {
                continue;
            };
            let Some(row_data) = column
                .value
                .as_ref()
                .and_then(|v| v.object_index)
                .and_then(|idx| self.objects.get(idx.max(0) as usize))
                .cloned()
            else {
                continue;
            };
            let row_elements = row_data
                .dictionary
                .as_ref()
                .map(|d| d.elements.clone())
                .unwrap_or_default();
            for row in &row_elements {
                evaluated += 1;
                if evaluated > MAX_TABLE_CELLS {
                    return Ok(result);
                }
                let Some(row_loc) = self
                    .target_uuid(row.key.as_ref())
                    .and_then(|uuid| self.row_locations.get(&uuid).copied())
                else {
                    continue;
                };
                let Some(row_content) = row
                    .value
                    .as_ref()
                    .and_then(|v| v.object_index)
                    .and_then(|idx| self.objects.get(idx.max(0) as usize))
                else {
                    continue;
                };
                if row_loc >= self.row_count || col >= self.column_count {
                    continue;
                }
                let Some(note_ref) = row_content.note.as_ref() else {
                    continue;
                };
                // Many cells may name one long note; each renders it again.
                cell_bytes = cell_bytes.saturating_add(
                    note_ref.note_text.len()
                        + std::mem::size_of_val(note_ref.attribute_runs.as_slice()),
                );
                if cell_bytes > MAX_CELL_BYTES {
                    return Err(ImportError::invalid_data("the table's cells are too large"));
                }
                let note_ref = note_ref.clone();
                let mut converter = NoteConverter::new(proto::Document {
                    version: None,
                    note: Some(note_ref),
                });
                let rendered = converter.format(ctx, true, "")?;
                result[row_loc][col] = rendered;
            }
        }
        Ok(result)
    }

    /// Render the table as markdown.
    pub fn format<C: NoteContext>(&mut self, ctx: &mut C) -> Result<String> {
        let Some(table) = self.parse(ctx)? else {
            return Ok(String::new());
        };

        let mut converted = String::from("\n");
        for (i, row) in table.iter().enumerate() {
            converted.push_str(&format!("| {} |\n", row.join(" | ")));
            if i == 0 {
                let dashes: String = " -- |".repeat(row.len());
                converted.push_str(&format!("|{dashes}\n"));
            }
        }
        converted.push('\n');
        Ok(converted)
    }

    /// The index in `uuids` for a table object reference: the reference
    /// points at another object whose first map entry holds the UUID index.
    fn target_uuid(&self, entry: Option<&ObjectId>) -> Option<String> {
        let entry = entry?;
        let index = entry.object_index?;
        let reference = self.objects.get(index.max(0) as usize)?;
        let uuid_index = reference
            .custom_map
            .as_ref()?
            .map_entries
            .first()?
            .value
            .as_ref()?
            .unsigned_integer_value? as usize;
        self.uuids.get(uuid_index).cloned()
    }
}

fn uuid_to_string(uuid: &[u8]) -> String {
    uuid.iter().map(|b| format!("{b:02x}")).collect()
}

/// Largest grid (rows x columns) a table may claim before it renders empty.
const MAX_TABLE_CELLS: usize = 1_000_000;

/// Most cell text and attributes (decoded size) one table may render in
/// total, far above any real table.
const MAX_CELL_BYTES: usize = 256 * 1024 * 1024;

/// Decode a table blob and render its markdown.
pub(crate) fn format_table<C: NoteContext>(blob: &[u8], ctx: &mut C) -> Result<String> {
    let proto = proto::decode_mergable_data(blob)?;
    let mut converter = TableConverter::new(proto);
    converter.format(ctx)
}
