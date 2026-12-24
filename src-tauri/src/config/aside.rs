//! Keep a config file that could not be read instead of replacing it.
//!
//! Every loader falls back to defaults on a corrupt or unreadable file, so a
//! bad `.jasper/*.json` never blocks a vault. The next save then wrote those
//! defaults over the file: one truncated or briefly unreadable `jasper.json`
//! cost the vault list and every plugin trust decision for good.

use std::collections::HashSet;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Files whose last load failed for a reason a syntax check at save time
/// cannot see (an IO error since gone, valid JSON of the wrong shape).
static FAILED_LOADS: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

fn failed_loads() -> MutexGuard<'static, Option<HashSet<PathBuf>>> {
    FAILED_LOADS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Record how loading `path` went. A failure makes the next save of it keep
/// the old file; a later good load clears that.
pub(crate) fn note_load(path: &Path, ok: bool) {
    let mut guard = failed_loads();
    let set = guard.get_or_insert_with(HashSet::new);
    if ok {
        set.remove(path);
    } else {
        set.insert(path.to_owned());
    }
}

/// Windows refuses to open or replace a file for the moment another thread or
/// program (a virus scanner, a sync client) has it: access denied, sharing
/// violation, lock violation. A real lack of permission looks the same, hence
/// the limit.
const BUSY_LIMIT: Duration = Duration::from_secs(2);

fn is_busy(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

pub(super) fn retry_while_busy<T>(op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    retry_while(is_busy, BUSY_LIMIT, op)
}

fn retry_while<T>(
    again: impl Fn(&io::Error) -> bool,
    limit: Duration,
    mut op: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let start = Instant::now();
    let mut pause = Duration::from_millis(1);
    loop {
        match op() {
            Err(e) if again(&e) && start.elapsed() < limit => std::thread::sleep(pause),
            done => return done,
        }
        pause = (pause * 2).min(Duration::from_millis(32));
    }
}

/// Streamed, so a large file costs time but no memory.
fn is_json(file: std::fs::File) -> bool {
    serde_json::from_reader::<_, serde::de::IgnoredAny>(BufReader::new(file)).is_ok()
}

/// Call right before replacing `path`. Renames a file that did not load, or
/// is not JSON, to `<stem>.unreadable-<suffix>.json` next to it.
pub(super) fn keep_if_unreadable(path: &Path) -> io::Result<()> {
    let failed = failed_loads().as_mut().is_some_and(|s| s.remove(path));
    // Not `exists()`: a directory or FIFO here is not ours to move.
    if !retry_while_busy(|| std::fs::symlink_metadata(path)).is_ok_and(|m| m.is_file()) {
        return Ok(());
    }
    // Busy is not unreadable: a good file was moved aside when another save had
    // it open at that moment.
    if !failed && retry_while_busy(|| std::fs::File::open(path)).is_ok_and(is_json) {
        return Ok(());
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let kept = path.with_file_name(format!(
        "{stem}.unreadable-{}.json",
        crate::fsio::tmp_suffix()
    ));
    eprintln!(
        "[config] {} could not be read, kept as {}",
        path.display(),
        kept.display()
    );
    match retry_while_busy(|| std::fs::rename(path, &kept)) {
        // Another save moved it first: nothing left to keep.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{atomic_write_json, read_capped_json};
    use super::*;

    fn kept(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".unreadable-"))
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect()
    }

    #[test]
    fn a_busy_file_is_tried_again_but_not_forever() {
        let busy = |e: &io::Error| e.kind() == io::ErrorKind::PermissionDenied;
        let failing = |kind, times: u32| {
            let mut left = times;
            let mut calls = 0;
            let limit = Duration::from_millis(60);
            let res = retry_while(busy, limit, || {
                calls += 1;
                if left == 0 {
                    return Ok(());
                }
                left -= 1;
                Err(io::Error::from(kind))
            });
            (res.map_err(|e| e.kind()), calls)
        };
        let denied = io::ErrorKind::PermissionDenied;
        assert_eq!(failing(denied, 3), (Ok(()), 4));
        assert_eq!(failing(denied, u32::MAX).0, Err(denied));
        let missing = io::ErrorKind::NotFound;
        assert_eq!(failing(missing, 3), (Err(missing), 1));
    }

    #[test]
    fn a_corrupt_file_is_kept_when_defaults_replace_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jasper.json");
        std::fs::write(&path, "{\"vaults\": {\"a\": 1").unwrap();
        atomic_write_json(&path, "{}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
        assert_eq!(kept(dir.path()), ["{\"vaults\": {\"a\": 1"]);
        // A readable file is simply replaced.
        atomic_write_json(&path, "[]").unwrap();
        assert_eq!(kept(dir.path()).len(), 1);
    }

    #[test]
    fn a_file_whose_load_failed_is_kept_once_even_if_it_is_json_now() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.json");
        let big = format!("{{\"k\":\"{}\"}}", "x".repeat(1024 * 1024));
        std::fs::write(&path, &big).unwrap();
        assert!(read_capped_json(&path).is_err());
        atomic_write_json(&path, "{}").unwrap();
        assert_eq!(kept(dir.path()), [big]);
        atomic_write_json(&path, "{}").unwrap();
        assert_eq!(kept(dir.path()).len(), 1);
    }

    #[test]
    fn a_workspace_of_an_unknown_shape_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".jasper")).unwrap();
        let path = dir.path().join(".jasper/workspace.json");
        std::fs::write(&path, r#"{"root":{"kind":"future"}}"#).unwrap();
        let ws = crate::workspace::load(dir.path()).unwrap();
        crate::workspace::save(dir.path(), &ws).unwrap();
        assert_eq!(kept(&dir.path().join(".jasper")).len(), 1);
    }

    #[test]
    fn a_global_config_of_the_wrong_shape_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jasper.json");
        std::fs::write(&path, r#"{"vaults": 5}"#).unwrap();
        assert!(super::super::io::read_global(&path).is_err());
        let cfg = Mutex::new(crate::config::GlobalConfig::default());
        super::super::persist_to(&path, &cfg).unwrap();
        assert_eq!(kept(dir.path()), [r#"{"vaults": 5}"#]);
    }
}
