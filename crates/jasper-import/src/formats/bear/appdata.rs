//! Bear's iPhone/iPad "Application Data" export: the Core Data SQLite
//! database (notes, attachments, todo/archive/trash state) plus the
//! markdown preparation that turns its raw attachment references into the
//! `assets/` links the Bear converter resolves (port of the reference
//! `bear/application-data.ts`).
//!
//! Requires the `sqlite` feature; everything here is pure reading and text
//! rewriting (no vault access), so the importer can stay resilient: a
//! database that will not open fails its one backup, not the run.

use super::convert::{
    compose_nfc, decoded_target, encode_bear_target, markdown_link_targets, normalize_path,
    transform_markdown_links,
};
use crate::error::{ImportError, Result};
use rusqlite::types::Value as SqlValue;
use rusqlite::Connection;
use std::collections::HashMap;

/// Core Data files count seconds from 2001-01-01T00:00:00Z.
const CORE_DATA_EPOCH: f64 = 978_307_200.0;
const MAX_SQLITE_ROWS: usize = 500_000;
const MAX_SQLITE_PROGRESS_TICKS: usize = 50_000;

/// One attachment row: its Bear id and stored file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BearApplicationAttachment {
    pub id: String,
    pub filename: String,
}

/// One note row of the Application Data database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BearApplicationNote {
    pub key: i64,
    pub id: String,
    pub title: String,
    pub text: String,
    /// Unix epoch milliseconds, when the row carried a creation date.
    pub ctime: Option<i64>,
    pub mtime: Option<i64>,
    /// Set only when the note is archived (with its archive date).
    pub archivedtime: Option<i64>,
    /// Set only when the note is trashed (with its trash date).
    pub trashedtime: Option<i64>,
    pub encrypted: bool,
    pub attachments: Vec<BearApplicationAttachment>,
}

/// JS `typeof value === 'number' ? value : 0` over a SQLite cell.
fn sql_number(value: Option<SqlValue>) -> f64 {
    match value {
        Some(SqlValue::Integer(i)) => i as f64,
        Some(SqlValue::Real(f)) => f,
        _ => 0.0,
    }
}

/// JS `typeof value === 'string' ? value : ''` over a SQLite cell.
fn sql_string(value: Option<SqlValue>) -> String {
    match value {
        Some(SqlValue::Text(s)) => s,
        _ => String::new(),
    }
}

/// Core Data seconds to Unix epoch milliseconds, floored at the
/// millisecond boundary; `None` when the cell is absent.
fn core_data_time(value: Option<SqlValue>) -> Option<i64> {
    let secs = match value {
        Some(SqlValue::Integer(i)) => i as f64,
        Some(SqlValue::Real(f)) if f.is_finite() => f,
        _ => return None,
    };
    Some(((secs + CORE_DATA_EPOCH) * 1000.0).floor() as i64)
}

fn cell(row: &rusqlite::Row<'_>, idx: usize) -> Result<Option<SqlValue>> {
    row.get(idx)
        .map_err(|e| ImportError::Database(e.to_string()))
}

/// Read the Core Data database inside Bear's iPhone/iPad Application Data
/// export (port of `readBearApplicationDatabase`).
pub fn read_bear_application_database(bytes: &[u8]) -> Result<Vec<BearApplicationNote>> {
    read_bear_application_database_with_wal(bytes, None)
}

/// [`read_bear_application_database`] with the database's `-wal` file, when
/// the export has one: a WAL-mode store keeps writes made since the last
/// checkpoint only there, so copying the main file alone lost those notes.
pub fn read_bear_application_database_with_wal(
    bytes: &[u8],
    wal: Option<&[u8]>,
) -> Result<Vec<BearApplicationNote>> {
    // A private per-run directory: a pid+timestamp file name collided
    // between concurrent imports in one process, and removing only the main
    // file left SQLite's -wal/-shm side files behind.
    let dir = crate::util::create_private_temp_dir("jasper-import-bear")?;
    let db_path = dir.join("database.sqlite");
    let result = std::fs::write(&db_path, bytes)
        .map_err(ImportError::from)
        .and_then(|()| match wal {
            // SQLite replays the log on open when it sits beside the copy.
            Some(wal) => {
                std::fs::write(dir.join("database.sqlite-wal"), wal).map_err(ImportError::from)
            }
            None => Ok(()),
        })
        .and_then(|()| {
            crate::util::open_untrusted_readonly(&db_path).and_then(|mut conn| {
                let mut ticks = 0usize;
                conn.progress_handler(
                    10_000,
                    Some(move || {
                        ticks += 1;
                        ticks > MAX_SQLITE_PROGRESS_TICKS
                    }),
                )
                .map_err(|e| ImportError::Database(e.to_string()))?;
                read_notes(&conn)
            })
        });
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn read_notes(conn: &Connection) -> Result<Vec<BearApplicationNote>> {
    let db_err = |e: rusqlite::Error| ImportError::Database(e.to_string());
    conn.set_limit(
        rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH,
        64 * 1024 * 1024,
    )
    .map_err(db_err)?;
    for table in ["zsfnote", "zsfnotefile"] {
        let kind: Option<String> = conn
            .query_row(
                "SELECT type FROM sqlite_master WHERE lower(name) = ?1",
                [table],
                |row| row.get(0),
            )
            .ok();
        if let Some(kind) = kind {
            if kind != "table" {
                return Err(ImportError::Database(format!(
                    "expected {table} to be a table, found {kind}"
                )));
            }
        }
    }

    const MAX_BEAR_NOTES: usize = 200_000;
    const MAX_BEAR_ATTACHMENTS: usize = 500_000;

    let mut notes = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT Z_PK, ZUNIQUEIDENTIFIER, ZTITLE, ZTEXT, ZCREATIONDATE, \
                 ZMODIFICATIONDATE, ZARCHIVED, ZARCHIVEDDATE, ZTRASHED, ZTRASHEDDATE, \
                 ZENCRYPTED FROM ZSFNOTE WHERE COALESCE(ZPERMANENTLYDELETED, 0) = 0 \
                 ORDER BY Z_PK",
            )
            .map_err(db_err)?;
        let mut rows = stmt.query([]).map_err(db_err)?;
        while let Some(row) = rows.next().map_err(db_err)? {
            if notes.len() >= MAX_BEAR_NOTES {
                return Err(ImportError::Database(
                    "Bear database exceeded maximum note row limit".into(),
                ));
            }
            notes.push((
                sql_number(cell(row, 0)?) as i64,
                BearApplicationNote {
                    key: sql_number(cell(row, 0)?) as i64,
                    id: sql_string(cell(row, 1)?),
                    title: sql_string(cell(row, 2)?),
                    text: sql_string(cell(row, 3)?),
                    ctime: core_data_time(cell(row, 4)?),
                    mtime: core_data_time(cell(row, 5)?),
                    archivedtime: if sql_number(cell(row, 6)?) != 0.0 {
                        core_data_time(cell(row, 7)?)
                    } else {
                        None
                    },
                    trashedtime: if sql_number(cell(row, 8)?) != 0.0 {
                        core_data_time(cell(row, 9)?)
                    } else {
                        None
                    },
                    encrypted: sql_number(cell(row, 10)?) != 0.0,
                    attachments: Vec::new(),
                },
            ));
        }
    }

    // Attachments keep their database order; ones with no owning note are
    // matched later against the note text's markdown links.
    let mut owned: HashMap<i64, Vec<(usize, BearApplicationAttachment)>> = HashMap::new();
    let mut unowned: HashMap<String, (usize, BearApplicationAttachment)> = HashMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT ZNOTE, ZUNIQUEIDENTIFIER, ZFILENAME FROM ZSFNOTEFILE \
                 WHERE COALESCE(ZPERMANENTLYDELETED, 0) = 0 \
                 AND COALESCE(ZUNUSED, 0) = 0 ORDER BY Z_PK",
            )
            .map_err(db_err)?;
        let mut rows = stmt.query([]).map_err(db_err)?;
        let mut order = 0usize;
        let mut row_count = 0usize;
        while let Some(row) = rows.next().map_err(db_err)? {
            row_count += 1;
            if row_count > MAX_BEAR_ATTACHMENTS {
                return Err(ImportError::Database(
                    "Bear database exceeded maximum attachment row limit".into(),
                ));
            }
            let note_key = sql_number(cell(row, 0)?) as i64;
            let id = sql_string(cell(row, 1)?);
            let filename = sql_string(cell(row, 2)?);
            if id.is_empty() || filename.is_empty() {
                continue;
            }
            let attachment = BearApplicationAttachment {
                id: id.clone(),
                filename: filename.clone(),
            };
            if note_key == 0 {
                let key = compose_nfc(&format!("{id}/{filename}"));
                unowned.insert(key, (order, attachment));
            } else {
                owned.entry(note_key).or_default().push((order, attachment));
            }
            order += 1;
        }
    }

    let unowned_empty = unowned.is_empty();
    let mut result = Vec::with_capacity(notes.len());
    for (key, mut note) in notes {
        let mut referenced: Vec<(usize, BearApplicationAttachment)> = Vec::new();
        if !unowned_empty {
            for target in markdown_link_targets(&note.text) {
                if let Some((order, attachment)) = unowned.get(&target) {
                    referenced.push((*order, attachment.clone()));
                }
            }
        }
        let mut all = owned.remove(&key).unwrap_or_default();
        all.extend(referenced);
        all.sort_by_key(|(order, _)| *order);
        note.attachments = all.into_iter().map(|(_, attachment)| attachment).collect();
        result.push(note);
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// Markdown preparation
// ---------------------------------------------------------------------------

/// The output of [`prepare_bear_application_markdown`].
pub struct PreparedBearApplicationMarkdown {
    /// Note text with attachment references rewritten into `assets/` links.
    pub content: String,
    /// `assets/` path (under the note's `.textbundle` parent) -> attachment.
    pub assets: HashMap<String, BearApplicationAttachment>,
}

#[derive(Clone)]
struct AssetCandidate {
    relative: String,
    #[allow(dead_code)] // the attachment travels with its candidate path
    attachment: BearApplicationAttachment,
}

/// Make Application Data attachment links look like the `assets/` links in
/// a .bear2bk textbundle, so the Bear converter resolves both formats the
/// same way. The attachment id keeps duplicate names distinct (port of
/// `prepareBearApplicationMarkdown`).
pub fn prepare_bear_application_markdown(
    note: &BearApplicationNote,
) -> PreparedBearApplicationMarkdown {
    let parent = format!("{}.textbundle", note.id);
    let mut assets: HashMap<String, BearApplicationAttachment> = HashMap::new();
    let mut by_target: HashMap<String, Vec<AssetCandidate>> = HashMap::new();

    for attachment in &note.attachments {
        let filename = compose_nfc(&attachment.filename);
        let id = compose_nfc(&attachment.id);
        let relative = format!("assets/{id}/{filename}");
        let path = format!("{parent}/{relative}");
        let found = AssetCandidate {
            relative: relative.clone(),
            attachment: attachment.clone(),
        };
        assets.insert(path, attachment.clone());
        by_target
            .entry(filename.clone())
            .or_default()
            .push(found.clone());
        by_target.insert(format!("{id}/{filename}"), vec![found]);
    }

    let mut uses: HashMap<String, usize> = HashMap::new();
    let content = transform_markdown_links(&note.text, &mut |target| {
        let decoded = decoded_target(target);
        let Some(candidates) = by_target.get(&decoded) else {
            return target.to_string();
        };
        let used = uses.entry(decoded.clone()).or_insert(0);
        let found = &candidates[(*used).min(candidates.len() - 1)];
        *used += 1;
        encode_bear_target(&found.relative)
    });

    PreparedBearApplicationMarkdown { content, assets }
}

/// The lowercase NFC key an attachment is matched by between the database
/// and the export's `Local Files` tree.
pub fn application_attachment_key(attachment: &BearApplicationAttachment) -> String {
    compose_nfc(&normalize_path(&format!(
        "{}/{}",
        attachment.id, attachment.filename
    )))
    .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Result;

    fn database_fixture() -> Vec<u8> {
        // pid + counter: parallel tests can read the same clock tick.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "jasper-import-bear-fixture-{}-{n}-{}.sqlite",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default(),
        ));
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE ZSFNOTE (
                Z_PK INTEGER PRIMARY KEY,
                ZPERMANENTLYDELETED INTEGER,
                ZARCHIVED INTEGER,
                ZTRASHED INTEGER,
                ZENCRYPTED INTEGER,
                ZCREATIONDATE REAL,
                ZMODIFICATIONDATE REAL,
                ZARCHIVEDDATE REAL,
                ZTRASHEDDATE REAL,
                ZTITLE TEXT,
                ZTEXT TEXT,
                ZUNIQUEIDENTIFIER TEXT
            );
            CREATE TABLE ZSFNOTEFILE (
                Z_PK INTEGER PRIMARY KEY,
                ZNOTE INTEGER,
                ZPERMANENTLYDELETED INTEGER,
                ZUNUSED INTEGER,
                ZFILENAME TEXT,
                ZUNIQUEIDENTIFIER TEXT
            );
            INSERT INTO ZSFNOTE VALUES
                (1, 0, 1, 0, 0, 1.0004, 2.9996, 3, NULL, 'A note',
                 '# A note\n![](photo%201.png)\n![](FILE-3/orphan.png)', 'NOTE-1'),
                (2, 0, 0, 1, 1, 4, 5, NULL, 6, 'Secret', NULL, 'NOTE-2'),
                (3, 1, 0, 0, 0, 7, 8, NULL, NULL, 'Deleted', 'gone', 'NOTE-3');
            INSERT INTO ZSFNOTEFILE VALUES
                (0, NULL, 0, 0, 'orphan.png', 'FILE-3'),
                (1, 1, 0, 0, 'photo 1.png', 'FILE-1'),
                (2, 1, 0, 1, 'unused.png', 'FILE-2');",
        )
        .unwrap();
        drop(conn);
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        bytes
    }

    #[test]
    fn reads_notes_metadata_and_live_attachments() -> Result<()> {
        let notes = read_bear_application_database(&database_fixture())?;

        assert_eq!(notes.len(), 2);
        let first = &notes[0];
        assert_eq!(first.key, 1);
        assert_eq!(first.id, "NOTE-1");
        assert_eq!(first.title, "A note");
        assert_eq!(
            first.text,
            "# A note\n![](photo%201.png)\n![](FILE-3/orphan.png)"
        );
        assert_eq!(first.ctime, Some(978307201000));
        assert_eq!(first.mtime, Some(978307202999));
        assert_eq!(first.archivedtime, Some(978307203000));
        assert_eq!(first.trashedtime, None);
        assert!(!first.encrypted);
        assert_eq!(
            first.attachments,
            vec![
                BearApplicationAttachment {
                    id: "FILE-3".into(),
                    filename: "orphan.png".into()
                },
                BearApplicationAttachment {
                    id: "FILE-1".into(),
                    filename: "photo 1.png".into()
                },
            ]
        );

        let second = &notes[1];
        assert!(second.encrypted);
        assert_eq!(second.trashedtime, Some(978307206000));
        Ok(())
    }

    #[test]
    fn rewrites_only_known_local_attachment_targets() -> Result<()> {
        let mut notes = read_bear_application_database(&database_fixture())?;
        let note = &mut notes[0];
        note.attachments.push(BearApplicationAttachment {
            id: "FILE-4".into(),
            filename: "diagram (final).png".into(),
        });
        note.text
            .push_str("\n![](diagram%20(final).png)\n[site](https://bear.app/)\n![](missing.png)");

        let prepared = prepare_bear_application_markdown(note);

        assert_eq!(
            prepared.content,
            "# A note\n![](assets/FILE-1/photo%201.png)\n![](assets/FILE-3/orphan.png)\
             \n![](assets/FILE-4/diagram%20%28final%29.png)\n[site](https://bear.app/)\n![](missing.png)"
        );
        let mut keys: Vec<&String> = prepared.assets.keys().collect();
        keys.sort();
        assert_eq!(
            keys,
            vec![
                "NOTE-1.textbundle/assets/FILE-1/photo 1.png",
                "NOTE-1.textbundle/assets/FILE-3/orphan.png",
                "NOTE-1.textbundle/assets/FILE-4/diagram (final).png",
            ]
        );
        Ok(())
    }

    #[test]
    fn does_not_rewrite_attachment_examples_inside_code() {
        let note = BearApplicationNote {
            key: 1,
            id: "NOTE-1".into(),
            title: "Examples".into(),
            text: "![](photo.png)\n`![](photo.png)`\n```md\n![](photo.png)\n```".into(),
            ctime: None,
            mtime: None,
            archivedtime: None,
            trashedtime: None,
            encrypted: false,
            attachments: vec![BearApplicationAttachment {
                id: "FILE-1".into(),
                filename: "photo.png".into(),
            }],
        };
        let prepared = prepare_bear_application_markdown(&note);
        assert_eq!(
            prepared.content,
            "![](assets/FILE-1/photo.png)\n`![](photo.png)`\n```md\n![](photo.png)\n```"
        );
    }

    #[test]
    fn same_named_attachment_links_resolve_in_attachment_list_order() {
        let note = BearApplicationNote {
            key: 1,
            id: "NOTE-1".into(),
            title: "Duplicates".into(),
            text: "![](photo.png)\n![](photo.png)".into(),
            ctime: None,
            mtime: None,
            archivedtime: None,
            trashedtime: None,
            encrypted: false,
            attachments: vec![
                BearApplicationAttachment {
                    id: "FILE-1".into(),
                    filename: "photo.png".into(),
                },
                BearApplicationAttachment {
                    id: "FILE-2".into(),
                    filename: "photo.png".into(),
                },
            ],
        };
        let prepared = prepare_bear_application_markdown(&note);
        assert_eq!(
            prepared.content,
            "![](assets/FILE-1/photo.png)\n![](assets/FILE-2/photo.png)"
        );
    }

    #[test]
    fn a_broken_database_is_reported_not_panicked() {
        assert!(read_bear_application_database(&[1, 2, 3]).is_err());
        assert!(read_bear_application_database(b"not a database at all").is_err());
    }
}
