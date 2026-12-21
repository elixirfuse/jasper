//! Keep a config file that could not be read instead of replacing it.
//!
//! Every loader falls back to defaults on a corrupt or unreadable file, so a
//! bad `.jasper/*.json` never blocks a vault. The next save then wrote those
//! defaults over the file: one truncated or briefly unreadable `jasper.json`
//! cost the vault list and every plugin trust decision for good.

use std::collections::HashSet;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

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

/// Streamed, so a large file costs time but no memory.
fn is_json(path: &Path) -> bool {
    std::fs::File::open(path)
        .ok()
        .and_then(|f| serde_json::from_reader::<_, serde::de::IgnoredAny>(BufReader::new(f)).ok())
        .is_some()
}

/// Call right before replacing `path`. Renames a file that did not load, or
/// is not JSON, to `<stem>.unreadable-<suffix>.json` next to it.
pub(super) fn keep_if_unreadable(path: &Path) -> std::io::Result<()> {
    let failed = failed_loads().as_mut().is_some_and(|s| s.remove(path));
    // Not `exists()`: a directory or FIFO here is not ours to move.
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Ok(());
    }
    if !failed && is_json(path) {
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
    std::fs::rename(path, kept)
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
