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

    /// Modification time of an existing vault file, in Unix milliseconds.
    /// `Update` handling compares it with the source note's time to keep a
    /// note the user edited after the last import. `None` means unknown, and
    /// callers fall back to comparing content; the default keeps existing
    /// implementors on that behavior.
    fn modified_ms(&self, _path: &str) -> Option<i64> {
        None
    }

    /// Creation time of an existing vault file, in Unix milliseconds. An
    /// import stamps the source's creation time on what it writes, and
    /// editing a file does not change it, so a match identifies an
    /// attachment written by an earlier import. `None` means unknown.
    fn created_ms(&self, _path: &str) -> Option<i64> {
        None
    }

    /// Size in bytes of an existing vault file, when cheap to learn, so a
    /// byte comparison can be skipped for files that cannot match.
    fn file_size(&self, _path: &str) -> Option<u64> {
        None
    }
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
    /// `..` traversal, empty components, NUL bytes, hidden dot-prefixed
    /// components (`.jasper`, `.git`, `.obsidian`, `.trash`), and
    /// Windows-hostile names so a hostile export cannot escape the
    /// destination vault or plant config/plugins.
    pub fn resolve(&self, path: &str) -> Result<PathBuf> {
        let rel = normalize_vault_path(path)?;
        let mut out = self.root.clone();
        if !rel.is_empty() {
            for comp in rel.split('/') {
                validate_component(comp)?;
                if comp.starts_with('.') {
                    return Err(ImportError::invalid_data(format!(
                        "refusing hidden path component: {comp:?}"
                    )));
                }
                out.push(comp);
            }
        }
        Ok(out)
    }

    /// [`resolve`](Self::resolve), then refuse any existing component below
    /// the root that is a symlink, and canonicalize the deepest existing
    /// ancestor to verify containment and catch Windows 8.3 short-name aliases
    /// (e.g. `JASPER~1` -> `.jasper`) or links into hidden directories.
    /// The root itself may be a link.
    fn resolve_contained(&self, path: &str) -> Result<PathBuf> {
        let target = self.resolve(path)?;
        let mut cur = self.root.clone();
        for comp in target
            .strip_prefix(&self.root)
            .unwrap_or(&target)
            .components()
        {
            cur.push(comp);
            match cur.symlink_metadata() {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(ImportError::invalid_data(format!(
                        "refusing to follow symlink inside the vault: {path:?}"
                    )));
                }
                Ok(_) => {}
                // Nothing further down can exist (or be a link) yet.
                Err(_) => break,
            }
        }
        if let Ok(canon_root) = self.root.canonicalize() {
            let canon = match target.canonicalize() {
                Ok(p) => p,
                Err(_) => {
                    let mut existing = target.as_path();
                    let mut found = None;
                    while let Some(parent) = existing.parent() {
                        if let Ok(cp) = parent.canonicalize() {
                            found = Some(cp);
                            break;
                        }
                        if parent == self.root {
                            break;
                        }
                        existing = parent;
                    }
                    match found {
                        Some(cp) => cp,
                        None => canon_root.clone(),
                    }
                }
            };
            if !canon.starts_with(&canon_root) {
                return Err(ImportError::invalid_data(format!(
                    "path escapes the vault: {path:?}"
                )));
            }
            if let Ok(inside) = canon.strip_prefix(&canon_root) {
                if has_hidden_component(inside) {
                    return Err(ImportError::invalid_data(format!(
                        "refusing hidden path inside the vault: {path:?}"
                    )));
                }
            }
        }
        Ok(target)
    }
}

/// Reject importing paths that live inside, equal, or contain the destination
/// vault root, preventing recursive self-import.
///
/// Works even when `vault_root` does not exist yet (resolves its nearest
/// existing ancestor canonically and reattaches the remaining tail).
pub fn validate_import_source(vault_root: &Path, source: &Path) -> Result<PathBuf> {
    let canon_source = source.canonicalize().map_err(|_| {
        ImportError::invalid_data(format!("import source not found: {}", source.display()))
    })?;
    let canon_vault = canonicalize_best_effort(vault_root)?;
    if canon_source == canon_vault
        || canon_source.starts_with(&canon_vault)
        || canon_vault.starts_with(&canon_source)
    {
        return Err(ImportError::invalid_data(
            "cannot import from inside or containing the destination vault",
        ));
    }
    Ok(canon_source)
}

fn canonicalize_best_effort(path: &Path) -> Result<PathBuf> {
    if let Ok(p) = path.canonicalize() {
        return Ok(p);
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut existing = abs.as_path();
    let mut tail = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            break;
        };
        existing = parent;
    }
    let mut canon = existing
        .canonicalize()
        .unwrap_or_else(|_| existing.to_path_buf());
    for seg in tail.into_iter().rev() {
        canon.push(seg);
    }
    Ok(canon)
}

fn has_hidden_component(p: &Path) -> bool {
    p.components().any(|c| match c {
        std::path::Component::Normal(s) => s.to_string_lossy().starts_with('.'),
        _ => false,
    })
}

/// Maximum bytes [`FsVaultWriter::read_file`] will read into memory.
const MAX_VAULT_READ_BYTES: u64 = 100 * 1024 * 1024; // 100 MiB

fn tmp_suffix() -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{nanos}-{seq}")
}

fn atomic_write_via_tmp(target: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = target
        .parent()
        .ok_or_else(|| ImportError::invalid_data("target has no parent directory"))?;
    let tmp = parent.join(format!(".jasper-tmp-{}", tmp_suffix()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    if let Err(e) = file.write_all(bytes) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    drop(file);
    std::fs::rename(&tmp, target).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(())
}

fn read_regular_file_capped(target: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(unix_open_nofollow_nonblock_flags());
    }
    let file = opts.open(target)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(ImportError::invalid_data(
            "refusing to read non-regular file inside vault",
        ));
    }
    if meta.len() > max_bytes {
        return Err(ImportError::invalid_data(
            "vault file exceeds maximum allowed read size",
        ));
    }
    let mut buf = Vec::with_capacity(meta.len().min(1 << 20) as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        return Err(ImportError::invalid_data(
            "vault file exceeds maximum allowed read size",
        ));
    }
    Ok(buf)
}

#[cfg(unix)]
pub(crate) fn unix_open_nofollow_nonblock_flags() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100 | 0x0004 // O_NOFOLLOW | O_NONBLOCK
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(target_arch = "aarch64", target_arch = "arm")
    ))]
    {
        0x8000 | 0x0800 // O_NOFOLLOW | O_NONBLOCK
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(target_arch = "aarch64", target_arch = "arm"))
    ))]
    {
        0x20000 | 0x0800 // O_NOFOLLOW | O_NONBLOCK
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        0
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
        let target = self.resolve_contained(path)?;
        std::fs::create_dir_all(&target)?;
        Ok(())
    }

    fn write_file(&self, path: &str, bytes: &[u8], times: FileTimes) -> Result<()> {
        let target = self.resolve_contained(path)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        atomic_write_via_tmp(&target, bytes)?;
        apply_times(&target, times)?;
        Ok(())
    }

    fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        let target = self.resolve_contained(path)?;
        read_regular_file_capped(&target, MAX_VAULT_READ_BYTES)
    }

    fn remove_file(&self, path: &str) -> Result<()> {
        let target = self.resolve_contained(path)?;
        std::fs::remove_file(target)?;
        Ok(())
    }

    fn list_dir(&self, path: &str) -> Vec<String> {
        let Ok(target) = self.resolve_contained(path) else {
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

    fn modified_ms(&self, path: &str) -> Option<i64> {
        let target = self.resolve_contained(path).ok()?;
        unix_ms(target.symlink_metadata().ok()?.modified().ok()?)
    }

    fn created_ms(&self, path: &str) -> Option<i64> {
        let target = self.resolve_contained(path).ok()?;
        unix_ms(target.symlink_metadata().ok()?.created().ok()?)
    }

    fn file_size(&self, path: &str) -> Option<u64> {
        let target = self.resolve_contained(path).ok()?;
        Some(target.symlink_metadata().ok()?.len())
    }
}

fn unix_ms(t: std::time::SystemTime) -> Option<i64> {
    let ms = t.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
    i64::try_from(ms).ok()
}

/// An in-memory [`VaultWriter`] for tests and FFI hosts that prefer to
/// inspect results without touching disk.
#[derive(Default)]
pub struct MemoryVaultWriter {
    files: std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>,
    folders: std::sync::Mutex<BTreeSet<String>>,
    /// Modification times given to `write_file`, so `Update` handling can be
    /// tested against a note the user edited after an import.
    mtimes: std::sync::Mutex<std::collections::BTreeMap<String, i64>>,
    /// Creation times given to `write_file`, as a disk vault records them.
    ctimes: std::sync::Mutex<std::collections::BTreeMap<String, i64>>,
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

    fn write_file(&self, path: &str, bytes: &[u8], times: FileTimes) -> Result<()> {
        let p = normalize_vault_path(path)?;
        if let Some(parent) = parent_of(&p) {
            self.create_folder(&parent)?;
        }
        let mut mtimes = self
            .mtimes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match times.modified_ms {
            Some(ms) => mtimes.insert(p.clone(), ms),
            None => mtimes.remove(&p),
        };
        drop(mtimes);
        let mut ctimes = self
            .ctimes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match times.created_ms {
            Some(ms) => ctimes.insert(p.clone(), ms),
            None => ctimes.remove(&p),
        };
        drop(ctimes);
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
        self.mtimes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&p);
        self.ctimes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&p);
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

    fn modified_ms(&self, path: &str) -> Option<i64> {
        let p = normalize_vault_path(path).ok()?;
        self.mtimes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&p)
            .copied()
    }

    fn created_ms(&self, path: &str) -> Option<i64> {
        let p = normalize_vault_path(path).ok()?;
        self.ctimes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&p)
            .copied()
    }

    fn file_size(&self, path: &str) -> Option<u64> {
        let p = normalize_vault_path(path).ok()?;
        self.files().get(&p).map(|bytes| bytes.len() as u64)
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
    path.rfind('/').map(|idx| path[..idx].to_string())
}

/// The final component of a normalized path.
pub fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn validate_component(comp: &str) -> Result<()> {
    if comp.contains('\0') {
        return Err(ImportError::invalid_data(format!(
            "NUL byte in path component: {comp:?}"
        )));
    }
    let upper = comp.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or("");
    const RESERVED: [&str; 30] = [
        "CON",
        "PRN",
        "AUX",
        "NUL",
        "CONIN$",
        "CONOUT$",
        "COM1",
        "COM2",
        "COM3",
        "COM4",
        "COM5",
        "COM6",
        "COM7",
        "COM8",
        "COM9",
        "COM\u{b9}",
        "COM\u{b2}",
        "COM\u{b3}",
        "LPT1",
        "LPT2",
        "LPT3",
        "LPT4",
        "LPT5",
        "LPT6",
        "LPT7",
        "LPT8",
        "LPT9",
        "LPT\u{b9}",
        "LPT\u{b2}",
        "LPT\u{b3}",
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
    // Times come from the source export. checked_add: `SystemTime + Duration`
    // panics on overflow, and Windows' FILETIME range ends ~30828 AD, well
    // inside i64 milliseconds. An unrepresentable time is skipped.
    let to_time = |ms: i64| UNIX_EPOCH.checked_add(Duration::from_millis(ms.max(0) as u64));
    if let Some(t) = times.modified_ms.and_then(to_time) {
        file.set_modified(t)?;
    }
    // Windows: std sets birthtime directly. Best-effort like macOS, since
    // `Update` uses it only to recognise an earlier import's attachment.
    #[cfg(windows)]
    if let Some(t) = times.created_ms.and_then(to_time) {
        use std::os::windows::fs::FileTimesExt;
        let _ = file.set_times(std::fs::FileTimes::new().set_created(t));
    }
    #[cfg(target_os = "macos")]
    if let Some(t) = times.created_ms.and_then(to_time) {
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
    let dur = t
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or(std::time::Duration::from_secs(0));
    // setattrlist's buffer is the attribute values alone. A leading length
    // word (that is getattrlist's output shape) was read as part of the
    // timespec and stamped every file with a creation date in 2106.
    let crtime = TimeSpec {
        sec: dur.as_secs() as i64,
        nsec: dur.subsec_nanos() as i64,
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
        const FSOPT_NOFOLLOW: u32 = 0x0000_0001;
        unsafe {
            let _ = setattrlist(
                cpath.as_ptr(),
                &list,
                &crtime as *const TimeSpec as *const _,
                std::mem::size_of::<TimeSpec>() as u64,
                FSOPT_NOFOLLOW,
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

    fn scratch(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "jasper-vault-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[cfg(unix)]
    #[test]
    fn fs_vault_refuses_symlinked_folder_escape() {
        let base = scratch("symdir");
        let (root, outside) = (base.join("vault"), base.join("outside"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let v = FsVaultWriter::new(&root);
        assert!(v
            .write_file("link/x.md", b"x", FileTimes::default())
            .is_err());
        assert!(v.create_folder("link/sub").is_err());
        assert!(!outside.join("x.md").exists());
        assert!(!outside.join("sub").exists());
        std::fs::write(outside.join("secret.md"), b"s").unwrap();
        assert!(v.read_file("link/secret.md").is_err());
        assert!(v.remove_file("link/secret.md").is_err());
        assert!(outside.join("secret.md").exists());
        assert!(v.list_dir("link").is_empty());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn fs_vault_refuses_symlinked_file_overwrite() {
        let base = scratch("symfile");
        let root = base.join("vault");
        std::fs::create_dir_all(&root).unwrap();
        let victim = base.join("victim.txt");
        std::fs::write(&victim, b"keep").unwrap();
        std::os::unix::fs::symlink(&victim, root.join("note.md")).unwrap();
        let v = FsVaultWriter::new(&root);
        assert!(v.write_file("note.md", b"x", FileTimes::default()).is_err());
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn fs_vault_root_may_itself_be_a_symlink() {
        let base = scratch("symroot");
        let real = base.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, base.join("alias")).unwrap();
        let v = FsVaultWriter::new(base.join("alias"));
        v.write_file("A/n.md", b"ok", FileTimes::default()).unwrap();
        assert_eq!(std::fs::read(real.join("A/n.md")).unwrap(), b"ok");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn fs_vault_extreme_times_do_not_panic_or_fail() {
        let root = scratch("times");
        let v = FsVaultWriter::new(&root);
        for ms in [i64::MAX, i64::MIN, -1, 0] {
            let t = FileTimes {
                modified_ms: Some(ms),
                created_ms: Some(ms),
            };
            v.write_file("t.md", b"x", t).unwrap();
        }
        let t = FileTimes {
            modified_ms: Some(1_600_000_000_000),
            created_ms: None,
        };
        v.write_file("m.md", b"x", t).unwrap();
        let mtime = std::fs::metadata(root.join("m.md"))
            .unwrap()
            .modified()
            .unwrap();
        let ms = mtime
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        assert_eq!(ms, 1_600_000_000_000);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn both_vaults_report_the_modified_time_they_wrote() {
        let t = FileTimes {
            modified_ms: Some(1_600_000_000_000),
            created_ms: None,
        };
        let mem = MemoryVaultWriter::new();
        mem.write_file("n.md", b"x", t).unwrap();
        assert_eq!(mem.modified_ms("n.md"), Some(1_600_000_000_000));
        mem.write_file("n.md", b"x", FileTimes::default()).unwrap();
        assert_eq!(mem.modified_ms("n.md"), None);

        let root = scratch("mtime");
        let fs = FsVaultWriter::new(&root);
        fs.write_file("n.md", b"x", t).unwrap();
        assert_eq!(fs.modified_ms("n.md"), Some(1_600_000_000_000));
        assert_eq!(fs.modified_ms("missing.md"), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn fs_vault_rejects_hostile_components() {
        let root = scratch("hostile");
        let v = FsVaultWriter::new(&root);
        for bad in [
            "a/../../x.md",
            "nul.txt",
            "lpt9",
            "note.md:ads",
            "trail.",
            "trail ",
            "C:/x.md",
        ] {
            assert!(
                v.write_file(bad, b"x", FileTimes::default()).is_err(),
                "{bad} should be rejected"
            );
        }
        v.write_file("ok/con-tent.md", b"x", FileTimes::default())
            .unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn memory_vault_list_dir_and_remove() {
        let v = MemoryVaultWriter::new();
        v.write_file("A/B/c.md", b"1", FileTimes::default())
            .unwrap();
        v.write_file("A/d.md", b"2", FileTimes::default()).unwrap();
        assert_eq!(v.list_dir("A"), vec!["B", "d.md"]);
        assert_eq!(v.list_dir(""), vec!["A"]);
        assert!(v.remove_file("A/d.md").is_ok());
        assert!(v.remove_file("A/d.md").is_err());
        assert!(v.write_file("../x.md", b"x", FileTimes::default()).is_err());
        assert!(!v.exists("../x.md"));
    }
}
