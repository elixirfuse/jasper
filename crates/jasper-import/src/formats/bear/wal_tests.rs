//! Application Data exports whose database sits beside a `-wal` log.

use super::*;
use crate::error::LogOutcome;

const WAL_ENTRY: &str = "Application Data/database.sqlite-wal";

/// A WAL-mode database with note `Old` in the main file and note `Recent`
/// only in the log. Returns (main file bytes, log bytes).
fn wal_database() -> (Vec<u8>, Vec<u8>) {
    let path = temp_db_path("wal");
    create_database(
        &path,
        "INSERT INTO ZSFNOTE VALUES
            (1, 0, 0, 0, 0, 1, 2, NULL, NULL, 'Old', '# Old\nchecked in', 'NOTE-1');",
    );
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    conn.execute(
        "INSERT INTO ZSFNOTE VALUES
            (2, 0, 0, 0, 0, 1, 2, NULL, NULL, 'Recent', '# Recent\nonly in the log', 'NOTE-2')",
        [],
    )
    .unwrap();
    // Read both files while the connection still holds the WAL open.
    let main = std::fs::read(&path).unwrap();
    let wal_path = PathBuf::from(format!("{}-wal", path.display()));
    let wal = std::fs::read(&wal_path).unwrap();
    assert!(!wal.is_empty());
    drop(conn);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&wal_path);
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    (main, wal)
}

/// Flip a byte inside the stored data of the local entry `name`, so reading
/// it fails (deflate error or CRC mismatch).
fn corrupt_entry(zip: &mut [u8], name: &str) {
    let needle = name.as_bytes();
    let at = zip
        .windows(needle.len())
        .position(|w| w == needle)
        .expect("local header name");
    let header = at - 30;
    assert_eq!(&zip[header..header + 4], b"PK\x03\x04");
    let name_len = u16::from_le_bytes([zip[header + 26], zip[header + 27]]) as usize;
    let extra_len = u16::from_le_bytes([zip[header + 28], zip[header + 29]]) as usize;
    let compressed = u32::from_le_bytes(zip[header + 18..header + 22].try_into().unwrap()) as usize;
    let data = header + 30 + name_len + extra_len;
    zip[data + compressed / 2] ^= 0xFF;
}

#[test]
fn notes_still_in_the_write_ahead_log_are_imported() {
    // A WAL-mode database keeps recent writes in `database.sqlite-wal`
    // until a checkpoint; copying only the main file lost those notes.
    let (main, wal) = wal_database();
    let zip = application_database_zip(main, &[(WAL_ENTRY, wal)]);
    let (ctx, vault) = run_import(vec![zip_entry("ApplicationData.zip", zip)]);
    assert!(vault.exists("Bear/Old.md"), "{:?}", vault.snapshot());
    assert!(
        vault_text(&vault, "Bear/Recent.md").contains("only in the log"),
        "{:?}",
        ctx.log()
    );
}

#[test]
fn a_log_named_in_another_case_is_still_replayed() {
    // The database is found case-insensitively; its log must be too.
    let (main, wal) = wal_database();
    let zip = application_database_zip(main, &[("Application Data/database.sqlite-WAL", wal)]);
    let (ctx, vault) = run_import(vec![zip_entry("ApplicationData.zip", zip)]);
    assert!(
        vault_text(&vault, "Bear/Recent.md").contains("only in the log"),
        "{:?}",
        ctx.log()
    );
}

#[test]
fn an_unreadable_log_is_reported_and_the_main_file_still_imports() {
    // Before: the failed log read aborted the whole export, importing nothing.
    let (main, wal) = wal_database();
    let mut zip = application_database_zip(main, &[(WAL_ENTRY, wal)]);
    corrupt_entry(&mut zip, WAL_ENTRY);
    let (ctx, vault) = run_import(vec![zip_entry("ApplicationData.zip", zip)]);
    assert!(vault.exists("Bear/Old.md"), "{:?}", ctx.log());
    assert!(!vault.exists("Bear/Recent.md"));
    assert!(
        ctx.log()
            .iter()
            .any(|entry| entry.outcome == LogOutcome::Failed && entry.name.ends_with("-wal")),
        "{:?}",
        ctx.log()
    );
}
