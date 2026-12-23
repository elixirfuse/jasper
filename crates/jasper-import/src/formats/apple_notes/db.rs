//! Reading the Apple Notes `NoteStore.sqlite` database.
//!
//! Notes live in a Core Data store: rows of `ZICCLOUDSYNCINGOBJECT` typed
//! by `Z_ENT` (looked up through the `z_primarykey` entity table), with the
//! note bodies as gzipped protobufs in `ZICNOTEDATA.ZDATA`. Some columns
//! only exist on newer schema versions, so the reader inspects
//! `PRAGMA table_info` once and reads absent columns as NULL instead of
//! failing the query.
//!
//! The connection is opened read-only over a snapshot copy of the picked
//! database bytes (the reference importer clones the database and its WAL
//! files so Notes cannot change them mid-import; a materialized copy gives
//! the same isolation here).

use crate::error::{ImportError, Result};
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Apple CoreTime timestamps count seconds from 2001-01-01.
pub(crate) const CORETIME_OFFSET: f64 = 978_307_200.0;
const MAX_SQLITE_ROWS: usize = 500_000;
const MAX_SQLITE_PROGRESS_TICKS: usize = 50_000;

/// A snapshot copy of the picked database, deleted when the run ends.
pub(crate) struct TempDb {
    dir: std::path::PathBuf,
}

impl TempDb {
    /// `wal` is the database's `-wal` file, when the source has one: Notes
    /// keeps the store in WAL mode, so un-checkpointed notes live only there.
    pub fn from_bytes(bytes: &[u8], wal: Option<&[u8]>) -> Result<Self> {
        let dir = crate::util::create_private_temp_dir("jasper-import-apple-notes")?;
        // Own the directory before any write so a failed write still cleans up.
        let snapshot = Self { dir };
        let dir = &snapshot.dir;
        let path = dir.join("NoteStore.sqlite");
        std::fs::write(&path, bytes)?;
        if let Some(wal) = wal {
            std::fs::write(dir.join("NoteStore.sqlite-wal"), wal)?;
        }
        Ok(snapshot)
    }

    pub fn path(&self) -> std::path::PathBuf {
        self.dir.join("NoteStore.sqlite")
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Classify a database error into a host-displayable message (port of the
/// reference `describeFolderFailure`).
pub(crate) fn describe_db_error(error: &ImportError) -> String {
    let detail = error.to_string();
    let lowered = detail.to_lowercase();
    if lowered.contains("locked") || lowered.contains("busy") {
        return "the notes database is busy - quit Apple Notes and try the import again"
            .to_string();
    }
    if lowered.contains("unable to open")
        || lowered.contains("no such file")
        || lowered.contains("not authorized")
    {
        return "could not open your Apple Notes database - allow access to your notes in \
                System Settings and pick the notes data folder again"
            .to_string();
    }
    if detail.trim().is_empty() {
        return "could not read your notes".to_string();
    }
    format!("could not read your notes: {detail}")
}

/// One account row.
#[derive(Debug, Clone)]
pub(crate) struct AccountRow {
    pub pk: i64,
    pub name: String,
    pub identifier: String,
}

/// One folder row.
#[derive(Debug, Clone)]
pub(crate) struct FolderRow {
    pub pk: i64,
    pub title: String,
    pub parent: Option<i64>,
    pub identifier: String,
    pub folder_type: i64,
    pub owner: i64,
}

/// One note's metadata plus its (gzipped protobuf) body.
#[derive(Debug, Clone)]
pub(crate) struct NoteRow {
    pub data: Vec<u8>,
    pub title: String,
    pub folder: Option<i64>,
    pub identifier: String,
    pub creation_date1: Option<f64>,
    pub creation_date2: Option<f64>,
    pub creation_date3: Option<f64>,
    pub modification_date1: Option<f64>,
    pub password_protected: Option<i64>,
    pub pinned: Option<i64>,
}

/// One attachment (or media) row the importer copies from disk.
#[derive(Debug, Clone)]
pub(crate) struct AttachmentRow {
    pub identifier: String,
    pub generation: Option<String>,
    pub filename: Option<String>,
    pub creation_date: Option<f64>,
    pub modification_date: Option<f64>,
    pub note: Option<i64>,
    pub size_width: Option<i64>,
    pub size_height: Option<i64>,
    pub fallback_generation: Option<String>,
    pub fallback_pdf_generation: Option<String>,
    pub has_drawing: bool,
}

/// A scan page's referenced row.
#[derive(Debug, Clone)]
pub(crate) struct ScanRow {
    pub pk: i64,
    pub media: Option<i64>,
    pub type_uti: String,
}

pub(crate) struct NotesDb {
    conn: Connection,
    keys: HashMap<String, i64>,
    object_columns: HashSet<String>,
}

impl NotesDb {
    /// Open the snapshot read-only with defensive SQLite hardening and load the entity key table.
    pub fn open(path: &Path) -> Result<Self> {
        let mut conn = crate::util::open_untrusted_readonly(path)?;
        let mut ticks = 0usize;
        conn.progress_handler(
            10_000,
            Some(move || {
                ticks += 1;
                ticks > MAX_SQLITE_PROGRESS_TICKS
            }),
        )
        .map_err(db_err)?;
        conn.set_limit(
            rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH,
            64 * 1024 * 1024,
        )
        .map_err(db_err)?;
        for table in ["z_primarykey", "ziccloudsyncingobject", "zicnotedata"] {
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
        let mut keys = HashMap::new();
        {
            let mut stmt = conn
                .prepare("SELECT z_ent, z_name FROM z_primarykey")
                .map_err(db_err)?;
            let mut rows = stmt.query([]).map_err(db_err)?;
            let mut count = 0usize;
            while let Some(row) = rows.next().map_err(db_err)? {
                count += 1;
                if count > MAX_SQLITE_ROWS {
                    return Err(ImportError::Database("SQLite row limit exceeded".into()));
                }
                let ent: i64 = row.get(0).map_err(db_err)?;
                let name: String = row.get(1).map_err(db_err)?;
                keys.insert(name, ent);
            }
        }
        let mut object_columns = HashSet::new();
        {
            let mut stmt = conn
                .prepare("PRAGMA table_info(ziccloudsyncingobject)")
                .map_err(db_err)?;
            let mut rows = stmt.query([]).map_err(db_err)?;
            let mut count = 0usize;
            while let Some(row) = rows.next().map_err(db_err)? {
                count += 1;
                if count > MAX_SQLITE_ROWS {
                    return Err(ImportError::Database("SQLite row limit exceeded".into()));
                }
                let name: String = row.get(1).map_err(db_err)?;
                object_columns.insert(name.to_ascii_lowercase());
            }
        }
        Ok(Self {
            conn,
            keys,
            object_columns,
        })
    }

    fn ent(&self, name: &str) -> Result<i64> {
        self.keys.get(name).copied().ok_or_else(|| {
            ImportError::invalid_data(format!(
                "not an Apple Notes database: missing {name} entity"
            ))
        })
    }

    pub fn account_ent(&self) -> Result<i64> {
        self.ent("ICAccount")
    }

    pub fn folder_ent(&self) -> Result<i64> {
        self.ent("ICFolder")
    }

    pub fn note_ent(&self) -> Result<i64> {
        self.ent("ICNote")
    }

    pub fn attachment_ent(&self) -> Result<i64> {
        self.ent("ICAttachment")
    }

    pub fn media_ent(&self) -> Result<i64> {
        self.ent("ICMedia")
    }

    /// Whether the cloud-syncing table carries a column (schema versions vary).
    fn has_column(&self, name: &str) -> bool {
        self.object_columns.contains(name)
    }

    /// Build a select list: the real column when present, else a NULL alias,
    /// so the same row-read code serves every schema version.
    fn select_column(&self, name: &str) -> String {
        if self.has_column(name) {
            name.to_string()
        } else {
            format!("NULL AS {name}")
        }
    }

    pub fn accounts(&self, ent: i64) -> Result<Vec<AccountRow>> {
        let mut stmt = self
            .conn
            .prepare("SELECT z_pk, zname, zidentifier FROM ziccloudsyncingobject WHERE z_ent = ?1")
            .map_err(db_err)?;
        let mut rows = stmt.query([ent]).map_err(db_err)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(db_err)? {
            if out.len() >= MAX_SQLITE_ROWS {
                return Err(ImportError::Database(
                    "Apple Notes database exceeded maximum account row limit".into(),
                ));
            }
            out.push(AccountRow {
                pk: row.get::<_, Option<i64>>(0).map_err(db_err)?.unwrap_or(0),
                name: row
                    .get::<_, Option<String>>(1)
                    .map_err(db_err)?
                    .unwrap_or_default(),
                identifier: row
                    .get::<_, Option<String>>(2)
                    .map_err(db_err)?
                    .unwrap_or_default(),
            });
        }
        Ok(out)
    }

    pub fn folders(&self, ent: i64) -> Result<Vec<FolderRow>> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT z_pk, ztitle2, zparent, zidentifier, {}, zowner \
                 FROM ziccloudsyncingobject WHERE z_ent = ?1 AND ztitle2 IS NOT NULL",
                self.select_column("zfoldertype"),
            ))
            .map_err(db_err)?;
        let mut rows = stmt.query([ent]).map_err(db_err)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(db_err)? {
            if out.len() >= MAX_SQLITE_ROWS {
                return Err(ImportError::Database(
                    "Apple Notes database exceeded maximum folder row limit".into(),
                ));
            }
            out.push(FolderRow {
                pk: row.get::<_, Option<i64>>(0).map_err(db_err)?.unwrap_or(0),
                title: row
                    .get::<_, Option<String>>(1)
                    .map_err(db_err)?
                    .unwrap_or_default(),
                parent: row.get::<_, Option<i64>>(2).map_err(db_err)?,
                identifier: row
                    .get::<_, Option<String>>(3)
                    .map_err(db_err)?
                    .unwrap_or_default(),
                folder_type: row.get::<_, Option<i64>>(4).map_err(db_err)?.unwrap_or(0),
                owner: row.get::<_, Option<i64>>(5).map_err(db_err)?.unwrap_or(0),
            });
        }
        Ok(out)
    }

    /// One folder row by primary key.
    pub fn folder_row(&self, pk: i64, ent: i64) -> Result<Option<FolderRow>> {
        Ok(self.folders(ent)?.into_iter().find(|f| f.pk == pk))
    }

    /// Note summaries: (pk, title, folder) for every note with a title,
    /// optionally restricted to a set of folder pks.
    pub fn note_summaries(&self, ent: i64, folders: &[i64]) -> Result<Vec<(i64, String, i64)>> {
        let mut out = Vec::new();
        let mut stmt = self
            .conn
            .prepare(
                "SELECT z_pk, ztitle1, zfolder FROM ziccloudsyncingobject \
                      WHERE z_ent = ?1 AND ztitle1 IS NOT NULL",
            )
            .map_err(db_err)?;
        let mut rows = stmt.query([ent]).map_err(db_err)?;
        let mut count = 0usize;
        while let Some(row) = rows.next().map_err(db_err)? {
            count += 1;
            if count > MAX_SQLITE_ROWS {
                return Err(ImportError::Database(
                    "Apple Notes database exceeded maximum note row limit".into(),
                ));
            }
            let pk: i64 = row.get::<_, Option<i64>>(0).map_err(db_err)?.unwrap_or(0);
            let title: String = row
                .get::<_, Option<String>>(1)
                .map_err(db_err)?
                .unwrap_or_default();
            let folder: Option<i64> = row.get::<_, Option<i64>>(2).map_err(db_err)?;
            if let Some(folder) = folder {
                if folders.contains(&folder) {
                    out.push((pk, title, folder));
                }
            }
        }
        Ok(out)
    }

    /// One note's data row (body blob + metadata), or None when missing.
    pub fn note_row(&self, pk: i64, ent: i64) -> Result<Option<NoteRow>> {
        let sql = format!(
            "SELECT nd.zdata AS zdata, zcso.ztitle1 AS ztitle1, zcso.zfolder AS zfolder, \
             zcso.zidentifier AS zidentifier, {}, {}, {}, {}, {}, {} \
             FROM zicnotedata AS nd, ziccloudsyncingobject AS zcso \
             WHERE zcso.z_pk = nd.znote AND zcso.z_pk = ?1 AND zcso.z_ent = ?2",
            self.select_column("zcreationdate1"),
            self.select_column("zcreationdate2"),
            self.select_column("zcreationdate3"),
            self.select_column("zmodificationdate1"),
            self.select_column("zispasswordprotected"),
            self.select_column("zispinned"),
        );
        let mut stmt = self.conn.prepare(&sql).map_err(db_err)?;
        let mut rows = stmt.query([pk, ent]).map_err(db_err)?;
        let Some(row) = rows.next().map_err(db_err)? else {
            return Ok(None);
        };
        Ok(Some(NoteRow {
            data: row
                .get::<_, Option<Vec<u8>>>(0)
                .map_err(db_err)?
                .unwrap_or_default(),
            title: row
                .get::<_, Option<String>>(1)
                .map_err(db_err)?
                .unwrap_or_default(),
            folder: row.get::<_, Option<i64>>(2).map_err(db_err)?,
            identifier: row
                .get::<_, Option<String>>(3)
                .map_err(db_err)?
                .unwrap_or_default(),
            creation_date1: row.get(4).map_err(db_err)?,
            creation_date2: row.get(5).map_err(db_err)?,
            creation_date3: row.get(6).map_err(db_err)?,
            modification_date1: row.get(7).map_err(db_err)?,
            password_protected: row.get::<_, Option<i64>>(8).map_err(db_err)?,
            pinned: row.get::<_, Option<i64>>(9).map_err(db_err)?,
        }))
    }

    /// A text column of a row found by its `zidentifier`. The column is one
    /// of a fixed whitelist, so the query string stays static-safe.
    pub fn string_by_identifier(&self, column: &str, identifier: &str) -> Option<String> {
        const ALLOWED: [&str; 5] = [
            "zalttext",
            "ztokencontentidentifier",
            "ztitle",
            "zurlstring",
            "ztitle1",
        ];
        if !ALLOWED.contains(&column) {
            return None;
        }
        self.conn
            .query_row(
                &format!("SELECT {column} FROM ziccloudsyncingobject WHERE zidentifier = ?1"),
                [identifier],
                |row| row.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
    }

    /// A blob column (`zmergeabledata1`) by identifier.
    pub fn blob_by_identifier(&self, column: &str, identifier: &str) -> Option<Vec<u8>> {
        if column != "zmergeabledata1" {
            return None;
        }
        self.conn
            .query_row(
                &format!("SELECT {column} FROM ziccloudsyncingobject WHERE zidentifier = ?1"),
                [identifier],
                |row| row.get::<_, Option<Vec<u8>>>(0),
            )
            .ok()
            .flatten()
    }

    /// The note row a `applenotes:note/<uuid>` link points at.
    pub fn pk_by_identifier_upper(&self, identifier: &str) -> Option<i64> {
        self.conn
            .query_row(
                "SELECT z_pk FROM ziccloudsyncingobject WHERE zidentifier = ?1",
                [identifier.to_uppercase()],
                |row| row.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten()
    }

    /// The media row an attachment reference points at.
    pub fn media_pk_by_identifier(&self, identifier: &str) -> Option<i64> {
        self.conn
            .query_row(
                "SELECT zmedia FROM ziccloudsyncingobject WHERE zidentifier = ?1",
                [identifier],
                |row| row.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten()
    }

    /// A drawing attachment's row: its primary key and handwriting summary.
    pub fn drawing_summary_by_identifier(&self, identifier: &str) -> Option<(i64, Option<String>)> {
        let sql = format!(
            "SELECT z_pk, {} FROM ziccloudsyncingobject WHERE zidentifier = ?1",
            self.select_column("zhandwritingsummary")
        );
        self.conn
            .query_row(&sql, [identifier], |row| {
                Ok((
                    row.get::<_, Option<i64>>(0)?.unwrap_or(0),
                    row.get::<_, Option<String>>(1)?,
                ))
            })
            .ok()
    }

    /// A scan page's referenced row (pk of the preview, media pk, UTI).
    pub fn attachment_ref_by_identifier(&self, identifier: &str) -> Option<ScanRow> {
        self.conn
            .query_row(
                "SELECT z_pk, zmedia, ztypeuti FROM ziccloudsyncingobject \
                 WHERE zidentifier = ?1",
                [identifier],
                |row| {
                    Ok(ScanRow {
                        pk: row.get::<_, Option<i64>>(0)?.unwrap_or(0),
                        media: row.get::<_, Option<i64>>(1)?,
                        type_uti: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    })
                },
            )
            .ok()
    }

    /// A note title by primary key (attachment failure descriptions).
    pub fn title_by_pk(&self, pk: i64) -> Option<String> {
        self.conn
            .query_row(
                "SELECT ztitle1 FROM ziccloudsyncingobject WHERE z_pk = ?1",
                [pk],
                |row| row.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
    }

    /// A note's folder primary key.
    pub fn note_folder_of(&self, pk: i64, _ent: i64) -> Result<Option<i64>> {
        match self.conn.query_row(
            "SELECT zfolder FROM ziccloudsyncingobject WHERE z_pk = ?1",
            [pk],
            |row| row.get::<_, Option<i64>>(0),
        ) {
            Ok(folder) => Ok(folder),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(db_err(e)),
        }
    }

    /// Core Data seconds to Unix epoch ms (reference `decodeTime`).
    pub fn decode_note_time(&self, timestamp: Option<f64>) -> i64 {
        decode_time(timestamp)
    }

    /// An attachment row for one of the handled attachment kinds (modified
    /// scans, scans, drawings) or the generic media join.
    pub fn attachment_row(&self, pk: i64, ent: i64) -> Result<Option<AttachmentRow>> {
        let sql = format!(
            "SELECT zidentifier, {}, {}, zcreationdate, zmodificationdate, znote, {}, \
             {}, {}, ({} IS NOT NULL) AS hasdrawing \
             FROM ziccloudsyncingobject WHERE z_ent = ?1 AND z_pk = ?2",
            self.select_column("zfallbackimagegeneration"),
            self.select_column("zfallbackpdfgeneration"),
            self.select_column("zhandwritingsummary"),
            self.select_column("zsizeheight"),
            self.select_column("zsizewidth"),
            self.select_column("zmergeabledata1"),
        );
        let mut stmt = self.conn.prepare(&sql).map_err(db_err)?;
        let mut rows = stmt.query([ent, pk]).map_err(db_err)?;
        let Some(row) = rows.next().map_err(db_err)? else {
            return Ok(None);
        };
        Ok(Some(AttachmentRow {
            identifier: row
                .get::<_, Option<String>>(0)
                .map_err(db_err)?
                .unwrap_or_default(),
            generation: None,
            filename: None,
            creation_date: row.get::<_, Option<f64>>(3).map_err(db_err)?,
            modification_date: row.get::<_, Option<f64>>(4).map_err(db_err)?,
            note: row.get::<_, Option<i64>>(5).map_err(db_err)?,
            // Core Data declares both FLOAT, and a REAL value does not read
            // as i64. Whole numbers are what the preview file name uses.
            size_height: row
                .get::<_, Option<f64>>(7)
                .map_err(db_err)?
                .map(|v| v as i64),
            size_width: row
                .get::<_, Option<f64>>(8)
                .map_err(db_err)?
                .map(|v| v as i64),
            fallback_generation: row.get::<_, Option<String>>(1).map_err(db_err)?,
            fallback_pdf_generation: row.get::<_, Option<String>>(2).map_err(db_err)?,
            has_drawing: row.get::<_, Option<i64>>(9).map_err(db_err)?.unwrap_or(0) != 0,
        }))
    }

    /// The media row behind a generic attachment: filename, generation, and
    /// the owning note, joined through `zmedia`.
    pub fn media_row(&self, pk: i64, media_ent: i64) -> Result<Option<AttachmentRow>> {
        let generation = if self.has_column("zgeneration1") {
            "a.zgeneration1".to_string()
        } else {
            "NULL AS zgeneration1".to_string()
        };
        let sql = format!(
            "SELECT a.zidentifier, a.zfilename, {generation}, b.zcreationdate, b.zmodificationdate, b.znote, \
             NULL, NULL, NULL, NULL \
             FROM ziccloudsyncingobject AS a, ziccloudsyncingobject AS b \
             WHERE a.z_ent = ?1 AND a.z_pk = ?2 AND a.z_pk = b.zmedia"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(db_err)?;
        let mut rows = stmt.query([media_ent, pk]).map_err(db_err)?;
        let Some(row) = rows.next().map_err(db_err)? else {
            return Ok(None);
        };
        Ok(Some(AttachmentRow {
            identifier: row
                .get::<_, Option<String>>(0)
                .map_err(db_err)?
                .unwrap_or_default(),
            filename: row.get::<_, Option<String>>(1).map_err(db_err)?,
            generation: row.get::<_, Option<String>>(2).map_err(db_err)?,
            creation_date: row.get::<_, Option<f64>>(3).map_err(db_err)?,
            modification_date: row.get::<_, Option<f64>>(4).map_err(db_err)?,
            note: row.get::<_, Option<i64>>(5).map_err(db_err)?,
            size_width: None,
            size_height: None,
            fallback_generation: None,
            fallback_pdf_generation: None,
            has_drawing: false,
        }))
    }
}

fn db_err(e: rusqlite::Error) -> ImportError {
    ImportError::Database(e.to_string())
}

/// Convert Core Data seconds to Unix epoch milliseconds, mirroring the
/// reference `decodeTime` (missing or tiny values become "now").
pub(crate) fn decode_time(timestamp: Option<f64>) -> i64 {
    match timestamp {
        Some(t) if t >= 1.0 => ((t + CORETIME_OFFSET) * 1000.0).floor() as i64,
        _ => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_time_converts_core_data_seconds() {
        let ts = 700_000_000.0;
        assert_eq!(
            decode_time(Some(ts)),
            700_000_000i64 * 1000 + 978_307_200_000
        );
        // Missing or tiny: "now", exactly as the reference decodeTime does.
        let before = decode_time(None);
        assert!(before > 1_600_000_000_000);
        // The clock can tick between calls; each "now" result must land in
        // the window the surrounding calls bracket.
        let after = decode_time(Some(0.0));
        assert!(after >= before);
        assert!(decode_time(Some(0.5)) >= before);
        let one = decode_time(Some(1.0));
        assert_eq!(one, 1_000 + 978_307_200_000);
    }
}

#[cfg(test)]
mod temp_race_tests {
    use super::TempDb;

    #[test]
    fn concurrent_snapshots_never_share_a_directory() {
        // Regression: the directory name was only a timestamp, and macOS
        // clocks tick in microseconds, so parallel imports collided: one
        // overwrote (or on drop deleted) the other's database copy.
        let handles: Vec<_> = (0..32u8)
            .map(|i| {
                std::thread::spawn(move || {
                    let db = TempDb::from_bytes(&[i; 64], None).unwrap();
                    let read = std::fs::read(db.path()).unwrap();
                    (db.path(), read == vec![i; 64], db)
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let mut paths: Vec<_> = results.iter().map(|r| r.0.clone()).collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), 32, "temp snapshots collided");
        assert!(
            results.iter().all(|r| r.1),
            "a snapshot held another run's bytes"
        );
    }
}
