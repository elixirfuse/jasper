//! Airtable API data model: the shapes the Meta and Data endpoints answer
//! with, parsed loosely from JSON the way the reference importer reads them
//! (absent lists default to empty, unknown options pass through untouched).

use serde_json::{Map, Value as Json};

/// One field of a table's schema. `options` is the raw options object the
/// field model carries (`formula`, `result`, `choices`, `linkedTableId`,
/// `recordLinkFieldId`, `fieldIdInLinkedTable`, ...), interpreted by the
/// converters that need it.
#[derive(Debug, Clone)]
pub struct FieldSchema {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub options: Json,
}

impl FieldSchema {
    pub fn from_json(value: &Json) -> Option<Self> {
        let obj = value.as_object()?;
        let id = str_of(obj, "id");
        let name = str_of(obj, "name");
        // Junk schema entries (sync artifacts) carry no id/name; drop them.
        if id.is_empty() || name.is_empty() {
            return None;
        }
        Some(Self {
            id,
            name,
            kind: str_of(obj, "type"),
            options: obj.get("options").cloned().unwrap_or(Json::Null),
        })
    }

    /// A string out of `options` (e.g. a formula's `recordLinkFieldId`).
    pub fn option_str(&self, key: &str) -> Option<&str> {
        self.options.get(key).and_then(Json::as_str)
    }

    /// The result-type object of a formula/rollup field (`result.type`).
    pub fn result_type(&self) -> Option<&str> {
        self.options
            .get("result")?
            .get("type")
            .and_then(Json::as_str)
    }

    /// The formula expression of a formula/rollup field.
    pub fn formula(&self) -> Option<&str> {
        self.option_str("formula")
    }
}

/// One view of a table. `visible_field_ids` is present only when the schema
/// was requested with `include[]=visibleFieldIds` and the view is a grid.
#[derive(Debug, Clone)]
#[allow(dead_code)] // full view shape kept for the views option
pub struct ViewInfo {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub visible_field_ids: Option<Vec<String>>,
}

impl ViewInfo {
    pub fn from_json(value: &Json) -> Option<Self> {
        let obj = value.as_object()?;
        Some(Self {
            id: str_of(obj, "id"),
            name: str_of(obj, "name"),
            kind: str_of(obj, "type"),
            visible_field_ids: string_list(obj.get("visibleFieldIds")),
        })
    }
}

/// One table of a base, from `GET /v0/meta/bases/{baseId}/tables`.
#[derive(Debug, Clone)]
pub struct TableInfo {
    pub id: String,
    pub name: String,
    pub primary_field_id: String,
    pub fields: Vec<FieldSchema>,
    pub views: Vec<ViewInfo>,
}

impl TableInfo {
    pub fn from_json(value: &Json) -> Option<Self> {
        let obj = value.as_object()?;
        let fields = obj
            .get("fields")
            .and_then(Json::as_array)
            .map(|list| list.iter().filter_map(FieldSchema::from_json).collect())
            .unwrap_or_default();
        let views = obj
            .get("views")
            .and_then(Json::as_array)
            .map(|list| list.iter().filter_map(ViewInfo::from_json).collect())
            .unwrap_or_default();
        Some(Self {
            id: str_of(obj, "id"),
            name: str_of(obj, "name"),
            primary_field_id: str_of(obj, "primaryFieldId"),
            fields,
            views,
        })
    }

    /// The name of the table's primary field, falling back to the first
    /// field (the reference never assumes `fields[0]` is primary, but has
    /// the same fallback).
    pub fn primary_field_name(&self) -> Option<&str> {
        self.fields
            .iter()
            .find(|f| f.id == self.primary_field_id)
            .map(|f| f.name.as_str())
            .or_else(|| self.fields.first().map(|f| f.name.as_str()))
    }
}

/// One record of a table, from `GET /v0/{baseId}/{tableIdOrName}`.
#[derive(Debug, Clone)]
pub struct Record {
    pub id: String,
    pub fields: Map<String, Json>,
    pub created_time: Option<String>,
}

impl Record {
    pub fn from_json(value: &Json) -> Option<Self> {
        let obj = value.as_object()?;
        Some(Self {
            id: str_of(obj, "id"),
            fields: obj
                .get("fields")
                .and_then(Json::as_object)
                .cloned()
                .unwrap_or_default(),
            created_time: obj
                .get("createdTime")
                .and_then(Json::as_str)
                .map(str::to_string),
        })
    }
}

/// One attachment of a `multipleAttachments` cell.
#[derive(Debug, Clone)]
pub struct Attachment {
    pub url: String,
    pub filename: String,
    pub size: Option<u64>,
    /// MIME type as Airtable reports it; decides embed vs link.
    pub mime_type: String,
}

impl Attachment {
    pub fn from_json(value: &Json) -> Option<Self> {
        let obj = value.as_object()?;
        Some(Self {
            url: str_of(obj, "url"),
            filename: str_of(obj, "filename"),
            size: obj.get("size").and_then(Json::as_u64),
            mime_type: str_of(obj, "type"),
        })
    }
}

/// The name of the field a `multipleRecordLinks` field points at, when the
/// schema reports one.
#[allow(dead_code)] // used when link-table rows import
pub fn linked_table_id(field: &FieldSchema) -> Option<&str> {
    field.option_str("linkedTableId")
}

fn str_of(obj: &Map<String, Json>, key: &str) -> String {
    obj.get(key)
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_string()
}

fn string_list(value: Option<&Json>) -> Option<Vec<String>> {
    value?.as_array().map(|list| {
        list.iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_table_schema() {
        let table = TableInfo::from_json(&json!({
            "id": "tbl1", "name": "Books", "primaryFieldId": "fld1",
            "fields": [
                {"id": "fld1", "name": "Title", "type": "singleLineText"},
                {"id": "fld2", "name": "Price", "type": "currency",
                 "options": {"precision": 2, "symbol": "$"}},
                {"broken": true}
            ],
            "views": [
                {"id": "viw1", "name": "All", "type": "grid",
                 "visibleFieldIds": ["fld1", "fld2"]},
                {"id": "viw2", "name": "Covers", "type": "gallery"}
            ]
        }))
        .unwrap();
        assert_eq!(table.fields.len(), 2);
        assert_eq!(table.fields[1].option_str("symbol"), Some("$"));
        assert_eq!(
            table.views[0].visible_field_ids,
            Some(vec!["fld1".into(), "fld2".into()])
        );
        assert_eq!(table.views[1].visible_field_ids, None);
        assert_eq!(table.primary_field_name(), Some("Title"));
    }

    #[test]
    fn primary_field_name_falls_back_to_first_field() {
        let table = TableInfo::from_json(&json!({
            "id": "tbl1", "name": "Books", "primaryFieldId": "fldMissing",
            "fields": [{"id": "fld1", "name": "First", "type": "text"}]
        }))
        .unwrap();
        assert_eq!(table.primary_field_name(), Some("First"));
    }

    #[test]
    fn parses_record_and_attachment() {
        let record = Record::from_json(&json!({
            "id": "rec1", "createdTime": "2024-01-05T09:00:00.000Z",
            "fields": {"Title": "The Long Way", "Pages": 512}
        }))
        .unwrap();
        assert_eq!(record.fields["Pages"], json!(512));
        assert_eq!(
            record.created_time.as_deref(),
            Some("2024-01-05T09:00:00.000Z")
        );

        let att = Attachment::from_json(&json!({
            "id": "att1", "url": "https://example.test/cover.png",
            "filename": "cover.png", "size": 2048, "type": "image/png"
        }))
        .unwrap();
        assert_eq!(att.size, Some(2048));
        assert_eq!(att.mime_type, "image/png");

        // An older response may omit the size.
        let att =
            Attachment::from_json(&json!({"url": "u", "filename": "f", "type": "t"})).unwrap();
        assert_eq!(att.size, None);
    }
}
