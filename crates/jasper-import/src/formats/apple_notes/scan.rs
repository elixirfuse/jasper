//! Apple Notes document-scan attachment conversion (port of
//! `convert-scan.ts`).
//!
//! A scan attachment's mergeable data references its page images by UUID;
//! each resolves to a row that carries the cropped preview and the raw
//! media. Missing cropped previews are expected (the importer falls back to
//! the raw image); when neither resolves the scan is reported as undecodable
//! rather than failing the note.

use super::note::uti;
use super::note::{link_to, NoteContext};
use super::proto;
use crate::error::Result;

/// Render a scan blob as a series of image embeds, one per page.
pub(crate) fn format_scan<C: NoteContext>(
    blob: &[u8],
    ctx: &mut C,
    _parent_note_path: &str,
) -> Result<String> {
    let proto = proto::decode_mergable_data(blob)?;
    let objects = proto
        .mergable_data_object
        .and_then(|o| o.data)
        .map(|d| d.entries)
        .unwrap_or_default();

    let mut links: Vec<String> = Vec::new();
    for object in &objects {
        let Some(map) = object.custom_map.as_ref() else {
            continue;
        };
        let Some(image_uuid) = map
            .map_entries
            .first()
            .and_then(|e| e.value.as_ref())
            .and_then(|v| v.string_value.clone())
        else {
            return Ok("**Cannot decode scan**".to_string());
        };

        let Some(row) = ctx.db().attachment_ref_by_identifier(&image_uuid) else {
            return Ok("**Cannot decode scan**".to_string());
        };

        // Missing cropped previews are expected; fail only if the raw image
        // is gone too.
        let mut file = ctx.resolve_attachment(row.pk, uti::SCAN, true);
        if file.is_none() {
            if let Some(media) = row.media {
                file = ctx.resolve_attachment(media, &row.type_uti, false);
            }
        }

        match file {
            Some(path) => links.push(format!("!{}", link_to(&path, None))),
            None => return Ok("**Cannot decode scan**".to_string()),
        }
    }

    Ok(format!("\n{}\n", links.join("\n")))
}
