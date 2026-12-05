//! Vault output layer: where converted notes land.
//!
//! Importers write through the [`VaultWriter`] trait so the same conversion
//! code serves a real on-disk jasper vault ([`FsVaultWriter`]), an
//! in-memory sink (tests), or an FFI-hosted sink on mobile. All paths given
//! to the writer are vault-relative POSIX-style paths (`Folder/note.md`).

use crate::error::{ImportError, Result};
use crate::time::FileTimes;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Destination for imported notes, attachments, and metadata files.
pub trait VaultWriter: Send + Sync {
    /// Whether a vault-relative path exists (file or folder).
    fn exists(&self, path: &str) -> bool;

    /// Whether a vault-relative path is an existing folder.
    fn is_folder(&self, path: &str) -> bool;

    /// Create a folder (and parents) if missing. No-op when it exists.
    fn create_folder(&self, path: &str) -> Result<()>;

    /// Create or overwrite a file at a vault-relative path with optional
    /// times to restore on the written file.
    fn write_file(&self, path: &str, bytes: &[u8], times: FileTimes) -> Result<()>;

    /// Read a vault-relative file back (duplicate detection needs old
    /// content when comparing for `Update` handling).
    fn read_file(&self, path: &str) -> Result<Vec<u8>>;

    /// Delete a vault-relative file. Used by duplicate `Update` handling
    /// that replaces a stale note.
    fn remove_file(&self, path: &str) -> Result<()>;

    /// List immediate child names of a vault-relative folder (both files
    /// and folders). Empty when the folder does not exist.
    fn list_dir(&self, path: &str) -> Vec<String>;
}

/// A [`VaultWriter`] rooted at a real directory on disk.
pub struct FsVaultWriter {
    root: PathBuf,
}

impl FsVaultWriter {
    /// Create a writer rooted at `root`. The root need not exist yet.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The on-disk root this writer writes into.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolve and validate a vault-relative path: rejects absolute paths,
    /// `..` traversal, empty components, and Windows-hostile names so a
    /// hostile export cannot escape the destination vault.
    pub fn resolve(&self, path: &str) -> Result<PathBuf> {
        let rel = normalize_vault_path(path)?;
        let mut out = self.root.clone();
        for comp in rel.split('/') {
            validate_component(comp)?;
            out.push(comp);
        }
        Ok(out)
    }
}

impl VaultWriter for FsVaultWriter {
    fn exists(&self, path: &str) -> bool {
        match self.resolve(path) {
            Ok(p) => p.symlink_metadata().is_ok(),
            Err(_) => false,
        }
    }

    fn is_folder(&self, path: &str) -> bool {
        match self.resolve(path) {
            Ok(p) => p.is_dir(),
            Err(_) => false,
        }
    }

    fn create_folder(&self, path: &str) -> Result<()> {
        let target = self.resolve(path)?;
        std::fs::create_dir_all(&target)?;
        Ok(())
    }

    fn write_file(&self, path: &str, bytes: &[u8], times: FileTimes) -> Result<()> {
        let target = self.resolve(path)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, bytes)?;
        apply_times(&target, times)?;
        Ok(())
    }

    fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        let target = self.resolve(path)?;
        Ok(std::fs::read(target)?)
    }

    fn remove_file(&self, path: &str) -> Result<()> {
        let target = self.resolve(path)?;
        std::fs::remove_file(target)?;
        Ok(())
    }

    fn list_dir(&self, path: &str) -> Vec<String> {
        let Ok(target) = self.resolve(path) else {
            return Vec::new();
        };
        let Ok(rd) = std::fs::read_dir(&target) else {
            return Vec::new();
        };
        let mut names: Vec<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

/// An in-memory [`VaultWriter`] for tests and FFI hosts that prefer to
/// inspect results without touching disk.
#[derive(Default)]
pub struct MemoryVaultWriter {
    files: std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>,
    folders: std::sync::Mutex<BTreeSet<String>>,
}

impl MemoryVaultWriter {
    pub fn new() -> Self {
        Self::default()
    }

    fn files(&self) -> std::sync::MutexGuard<'_, std::collections::BTreeMap<String, Vec<u8>>> {
        self.files
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn folders(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        self.folders
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Snapshot of all written files, sorted by path.
    pub fn snapshot(&self) -> Vec<(String, Vec<u8>)> {
        self.files()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Number of distinct files written.
    pub fn file_count(&self) -> usize {
        self.files().len()
    }
}

impl VaultWriter for MemoryVaultWriter {
    fn exists(&self, path: &str) -> bool {
        let Ok(p) = normalize_vault_path(path) else {
            return false;
        };
        self.files().contains_key(&p) || self.folders().contains(&p)
    }

    fn is_folder(&self, path: &str) -> bool {
        let Ok(p) = normalize_vault_path(path) else {
            return false;
        };
        self.folders().contains(&p)
    }

    fn create_folder(&self, path: &str) -> Result<()> {
        let p = normalize_vault_path(path)?;
        let mut folders = self.folders();
        let mut cur = String::new();
        for comp in p.split('/') {
            if !cur.is_empty() {
                cur.push('/');
            }
            cur.push_str(comp);
            folders.insert(cur.clone());
        }
        Ok(())
    }

    fn write_file(&self, path: &str, bytes: &[u8], _times: FileTimes) -> Result<()> {
        let p = normalize_vault_path(path)?;
        if let Some(parent) = parent_of(&p) {
            self.create_folder(&parent)?;
        }
        self.files().insert(p, bytes.to_vec());
        Ok(())
    }

    fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        let p = normalize_vault_path(path)?;
        self.files()
            .get(&p)
            .cloned()
            .ok_or_else(|| ImportError::Other(format!("no such file: {p}")))
    }

    fn remove_file(&self, path: &str) -> Result<()> {
        let p = normalize_vault_path(path)?;
        self.files()
            .remove(&p)
            .map(|_| ())
            .ok_or_else(|| ImportError::Other(format!("no such file: {p}")))
    }

    fn list_dir(&self, path: &str) -> Vec<String> {
        let Ok(p) = normalize_vault_path(path) else {
            return Vec::new();
        };
        let prefix = if p.is_empty() {
            String::new()
        } else {
            format!("{p}/")
        };
        let mut names: Vec<String> = self
            .files()
            .keys()
            .chain(self.folders().iter())
            .filter_map(|k| k.strip_prefix(&prefix))
            .filter(|rest| !rest.is_empty() && !rest.contains('/'))
            .map(|s| s.to_string())
            .collect();
        names.sort();
        names.dedup();
        names
    }
}

/// Normalize a vault-relative path: forward slashes, no leading/trailing
/// slashes, no empty or `.`/`..` components. Empty input maps to the vault
/// root (`""`).
pub fn normalize_vault_path(path: &str) -> Result<String> {
    let path = path.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for comp in path.split('/') {
        match comp {
            "" | "." => continue,
            ".." => {
                return Err(ImportError::invalid_data(format!(
                    "path escapes the vault: {path:?}"
                )))
            }
            _ => parts.push(comp),
        }
    }
    Ok(parts.join("/"))
}

/// The parent portion of a normalized path (`""` for top-level entries).
pub fn parent_of(path: &str) -> Option<String> {
    match path.rfind('/') {
        Some(idx) => Some(path[..idx].to_string()),
        None => None,
    }
}

/// The final component of a normalized path.
pub fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn validate_component(comp: &str) -> Result<()> {
    let upper = comp.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or("");
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&stem) {
        return Err(ImportError::invalid_data(format!(
            "reserved file name: {comp:?}"
        )));
    }
    if comp.contains(':') {
        return Err(ImportError::invalid_data(format!(
            "illegal ':' in path component: {comp:?}"
        )));
    }
    if comp.ends_with('.') || comp.ends_with(' ') {
        return Err(ImportError::invalid_data(format!(
            "trailing dot/space in path component: {comp:?}"
        )));
    }
    Ok(())
}

fn apply_times(target: &Path, times: FileTimes) -> Result<()> {
    use std::time::{Duration, UNIX_EPOCH};
    if times.modified_ms.is_none() && times.created_ms.is_none() {
        return Ok(());
    }
    // Write-access handle: set_modified needs write access (read-only open
    // fails on Windows with "Access is denied").
    let file = std::fs::OpenOptions::new().write(true).open(target)?;
    if let Some(ms) = times.modified_ms {
        let t = UNIX_EPOCH + Duration::from_millis(ms.max(0) as u64);
        file.set_modified(t)?;
    }
    #[cfg(target_os = "macos")]
    if let Some(ms) = times.created_ms {
        let t = UNIX_EPOCH + Duration::from_millis(ms.max(0) as u64);
        set_created_macos(target, t);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn set_created_macos(path: &Path, t: std::time::SystemTime) {
    // setattrlist(2) with ATTR_CMN_CRTIME; libSystem is always linked, no
    // extra crate. Birthtime preservation is best-effort: failures are
    // swallowed so an exotic filesystem never fails the import.
    const ATTR_CMN_CRTIME: u32 = 0x0000_0200;
    const FSOPT_ATTR_LIST_CMN: u16 = 5;
    #[repr(C)]
    struct AttrList {
        bitmapcount: u16,
        reserved: u16,
        commonattr: u32,
        volattr: u32,
        dirattr: u32,
        fileattr: u32,
        forkattr: u32,
    }
    #[repr(C)]
    struct TimeSpec {
        sec: i64,
        nsec: i64,
    }
    #[repr(C)]
    struct AttrBuf {
        length: u32,
        crtime: TimeSpec,
    }
    let dur = t
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or(std::time::Duration::from_secs(0));
    let attrs = AttrBuf {
        length: std::mem::size_of::<AttrBuf>() as u32,
        crtime: TimeSpec {
            sec: dur.as_secs() as i64,
            nsec: dur.subsec_nanos() as i64,
        },
    };
    let list = AttrList {
        bitmapcount: FSOPT_ATTR_LIST_CMN,
        reserved: 0,
        commonattr: ATTR_CMN_CRTIME,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    extern "C" {
        fn setattrlist(
            path: *const std::os::raw::c_char,
            alist: *const AttrList,
            attr_buf: *const std::ffi::c_void,
            attr_buf_size: std::os::raw::c_ulong,
            options: u32,
        ) -> i32;
    }
    if let Ok(cpath) = std::ffi::CString::new(path.to_string_lossy().as_bytes()) {
        unsafe {
            let _ = setattrlist(
                cpath.as_ptr(),
                &list,
                &attrs as *const AttrBuf as *const _,
                std::mem::size_of::<AttrBuf>() as u64,
                0,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_paths() {
        assert_eq!(normalize_vault_path("A/B/note.md").unwrap(), "A/B/note.md");
        assert_eq!(normalize_vault_path("/A//B/").unwrap(), "A/B");
        assert_eq!(normalize_vault_path(".").unwrap(), "");
        assert!(normalize_vault_path("../escape").is_err());
        assert!(normalize_vault_path("a/../b").is_err());
    }

    #[test]
    fn memory_vault_roundtrip() {
        let v = MemoryVaultWriter::new();
        v.write_file("Folder/note.md", b"hello", FileTimes::default())
            .unwrap();
        assert!(v.exists("Folder/note.md"));
        assert_eq!(v.read_file("Folder/note.md").unwrap(), b"hello");
        assert!(v.is_folder("Folder"));
        assert_eq!(v.list_dir("Folder"), vec!["note.md"]);
    }

    #[test]
    fn fs_vault_rejects_traversal() {
        let tmp = std::env::temp_dir().join("jasper-vault-writer-test");
        std::fs::create_dir_all(&tmp).ok();
        let v = FsVaultWriter::new(&tmp);
        assert!(v
            .write_file("../evil.md", b"x", FileTimes::default())
            .is_err());
        assert!(v.write_file("CON.md", b"x", FileTimes::default()).is_err());
        assert!(!v.exists("../evil.md"));
        std::fs::remove_dir_all(&tmp).ok();
    }
}
