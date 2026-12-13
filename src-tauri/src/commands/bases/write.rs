//! Bases write-back: the Kanban "move card to another column" property write.
//! (A `file.folder`-grouped board moves the file instead; that reuses the
//! existing `rename_entry` command from the frontend, so link rewriting and
//! its echo suppression stay in one place.)

use crate::session::Session;

use crate::bases::frontmatter_set::set_frontmatter_value;
use crate::commands::fs::reindex_written;
use crate::commands::helpers::mutate_and_record;
use crate::commands::helpers::VaultStamp;
use crate::{fsio, VaultError};

/// Set (`value: Some`) or remove (`value: None`) ONE top-level frontmatter
/// property in the markdown note `rel`, leaving the rest of the file
/// byte-identical (see [`set_frontmatter_value`]).
///
/// Read-modify-write runs INSIDE the serialized mutation worker so a
/// concurrent editor save or rename can't interleave between the read and
/// the write. `mutate_and_record` logs the watcher echo-suppression entry
/// BEFORE submitting (CLAUDE.md ordering rule); the metadata cache is then
/// reindexed directly because that suppressed watcher event never will.
#[tauri::command]
pub async fn set_frontmatter_property(
    rel: String,
    key: String,
    value: Option<String>,
    state: Session,
) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        if !rel.to_ascii_lowercase().ends_with(".md") {
            return Err(VaultError::InvalidPath(
                "frontmatter can only be set on a .md note".into(),
            ));
        }
        let rel_for_op = rel.clone();
        let stamp = VaultStamp::capture(&state);
        mutate_and_record(&state, &rel, move |root| {
            let text = fsio::read_file_at(root, &rel_for_op)?;
            let updated =
                set_frontmatter_value(&text, &key, value.as_deref()).map_err(VaultError::Bases)?;
            if updated != text {
                fsio::write_file_at(root, &rel_for_op, &updated, None)?;
            }
            Ok(())
        })?;
        if let Some(stamp) = &stamp {
            reindex_written(&state, stamp, &rel);
        }
        Ok(())
    })
    .await
}
