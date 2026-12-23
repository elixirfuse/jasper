//! Read-only vault access layer for `jasper-export`.

use crate::error::{ExportError, Result};
use crate::options::ExportScope;
use jasper_core::security::{
    validate_component_name, validate_vault_rel_path, MAX_BINARY_FILE_SIZE, MAX_TEXT_FILE_SIZE,
};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

/// Metadata for a single file inside the vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultFileEntry {
    pub rel_path: String,
    pub is_markdown: bool,
    pub size: u64,
    pub created_ms: Option<i64>,
    pub modified_ms: Option<i64>,
}

/// By path, so a listing can be indexed for link resolution as it is.
impl AsRef<str> for VaultFileEntry {
    fn as_ref(&self) -> &str {
        &self.rel_path
    }
}

/// Abstract read-only view over a Jasper vault.
pub trait VaultReader: Send + Sync {
    fn vault_name(&self) -> &str;
    fn list_files(&self) -> Result<Vec<VaultFileEntry>>;
    fn exists(&self, rel_path: &str) -> bool;
    fn read_bytes(&self, rel_path: &str) -> Result<Vec<u8>>;
    fn read_text(&self, rel_path: &str) -> Result<String>;
    fn file_times(&self, rel_path: &str) -> (Option<i64>, Option<i64>);
}

const IGNORED_DIRS: &[&str] = &[".jasper", ".obsidian", ".git", ".trash"];

fn is_hidden_or_config(name: &OsStr) -> bool {
    let s = name.to_string_lossy();
    IGNORED_DIRS.iter().any(|d| *d == s) || s.starts_with('.')
}

fn to_unix_ms(t: std::io::Result<std::time::SystemTime>) -> Option<i64> {
    let dur = t.ok()?.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(dur.as_millis()).ok()
}

/// On-disk [`VaultReader`] enforcing containment, symlink refusal, and size caps.
pub struct FsVaultReader {
    root: PathBuf,
    name: String,
    unlisted: Mutex<Vec<(String, String)>>,
}

impl FsVaultReader {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let raw = root.into();
        let canonical = raw.canonicalize()?;
        if !canonical.is_dir() {
            return Err(ExportError::InvalidPath(
                "vault root is not a directory".into(),
            ));
        }
        let name = canonical
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Jasper Vault".to_string());
        Ok(Self {
            root: canonical,
            name,
            unlisted: Mutex::new(Vec::new()),
        })
    }

    /// What the last [`VaultReader::list_files`] had to leave out of `scope`,
    /// as `(path, reason)`: folders it may not open, names that are not portable.
    /// An export must report these, or a "complete" backup lacks them silently.
    pub fn unlisted(&self, scope: &ExportScope) -> Vec<(String, String)> {
        let folder = match scope {
            ExportScope::Vault => "",
            ExportScope::Folder(folder) => folder.trim_matches('/'),
            // Named notes that are missing are an error of their own.
            ExportScope::SingleNote(_) | ExportScope::Notes(_) => return Vec::new(),
        };
        let inside = |path: &str| {
            path.strip_prefix(folder)
                .is_some_and(|rest| folder.is_empty() || rest.is_empty() || rest.starts_with('/'))
        };
        let all = self.unlisted.lock().unwrap_or_else(|e| e.into_inner());
        all.iter()
            .filter(|(path, _)| inside(path))
            .cloned()
            .collect()
    }

    fn resolve_contained(&self, rel_path: &str) -> Result<PathBuf> {
        validate_vault_rel_path(rel_path)?;
        let mut cur = self.root.clone();
        for seg in rel_path.split('/') {
            cur.push(seg);
            let meta = cur.symlink_metadata()?;
            if meta.file_type().is_symlink() {
                return Err(ExportError::InvalidPath(format!(
                    "refusing to follow symlink inside vault: {rel_path:?}"
                )));
            }
        }
        let canon = cur.canonicalize()?;
        if !canon.starts_with(&self.root) {
            return Err(ExportError::InvalidPath(format!(
                "path escaped vault: {rel_path:?}"
            )));
        }
        Ok(canon)
    }

    fn read_capped(&self, rel_path: &str, max_bytes: u64) -> Result<Vec<u8>> {
        let path = self.resolve_contained(rel_path)?;
        let file = std::fs::File::open(&path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(ExportError::InvalidPath(format!(
                "not a regular file: {rel_path:?}"
            )));
        }
        if meta.len() > max_bytes {
            return Err(ExportError::InvalidData(format!(
                "{rel_path:?} exceeds the {} MiB read limit",
                max_bytes >> 20
            )));
        }
        let mut out = Vec::with_capacity((meta.len().min(4 * 1024 * 1024)) as usize);
        file.take(max_bytes + 1).read_to_end(&mut out)?;
        if out.len() as u64 > max_bytes {
            return Err(ExportError::InvalidData(format!(
                "{rel_path:?} exceeds the {} MiB read limit",
                max_bytes >> 20
            )));
        }
        Ok(out)
    }
}

impl VaultReader for FsVaultReader {
    fn vault_name(&self) -> &str {
        &self.name
    }

    fn list_files(&self) -> Result<Vec<VaultFileEntry>> {
        let mut entries = Vec::new();
        let mut unlisted = Vec::new();
        let walker = WalkDir::new(&self.root)
            .follow_links(false)
            .max_open(10)
            .into_iter()
            .filter_entry(|e| e.depth() == 0 || !is_hidden_or_config(e.file_name()));

        for entry in walker {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    let path = err.path().unwrap_or(&self.root);
                    let rel = path.strip_prefix(&self.root).unwrap_or(path);
                    unlisted.push((rel.to_string_lossy().into_owned(), err.to_string()));
                    continue;
                }
            };
            if entry.depth() == 0 {
                continue;
            }
            if entry.file_type().is_symlink() || !entry.file_type().is_file() {
                continue;
            }
            let Ok(rel) = entry.path().strip_prefix(&self.root) else {
                continue;
            };
            let rel_path = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if rel_path.is_empty() {
                continue;
            }
            let bad_name = rel_path
                .split('/')
                .find_map(|s| validate_component_name(OsStr::new(s)).err());
            if let Some(err) = bad_name {
                unlisted.push((rel_path, err.to_string()));
                continue;
            }
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(err) => {
                    unlisted.push((rel_path, err.to_string()));
                    continue;
                }
            };
            let is_markdown = rel_path.to_ascii_lowercase().ends_with(".md");
            entries.push(VaultFileEntry {
                rel_path,
                is_markdown,
                size: meta.len(),
                created_ms: to_unix_ms(meta.created()),
                modified_ms: to_unix_ms(meta.modified()),
            });
        }
        entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        *self.unlisted.lock().unwrap_or_else(|e| e.into_inner()) = unlisted;
        Ok(entries)
    }

    fn exists(&self, rel_path: &str) -> bool {
        self.resolve_contained(rel_path)
            .map(|p| p.is_file())
            .unwrap_or(false)
    }

    fn read_bytes(&self, rel_path: &str) -> Result<Vec<u8>> {
        self.read_capped(rel_path, MAX_BINARY_FILE_SIZE)
    }

    fn read_text(&self, rel_path: &str) -> Result<String> {
        let bytes = self.read_capped(rel_path, MAX_TEXT_FILE_SIZE)?;
        Ok(String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
    }

    fn file_times(&self, rel_path: &str) -> (Option<i64>, Option<i64>) {
        let Ok(path) = self.resolve_contained(rel_path) else {
            return (None, None);
        };
        let Ok(meta) = path.symlink_metadata() else {
            return (None, None);
        };
        (to_unix_ms(meta.created()), to_unix_ms(meta.modified()))
    }
}

/// In-memory [`VaultReader`] for tests and synthetic vaults.
#[derive(Default)]
pub struct MemoryVaultReader {
    name: String,
    files: BTreeMap<String, Vec<u8>>,
    times: BTreeMap<String, (Option<i64>, Option<i64>)>,
}

impl MemoryVaultReader {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Default::default()
        }
    }

    pub fn insert_text(&mut self, rel_path: impl Into<String>, content: impl Into<String>) {
        let p = rel_path.into().trim_start_matches('/').to_string();
        self.files.insert(p, content.into().into_bytes());
    }

    pub fn insert_bytes(&mut self, rel_path: impl Into<String>, bytes: Vec<u8>) {
        let p = rel_path.into().trim_start_matches('/').to_string();
        self.files.insert(p, bytes);
    }

    pub fn set_times(
        &mut self,
        rel_path: impl Into<String>,
        created_ms: Option<i64>,
        modified_ms: Option<i64>,
    ) {
        self.times
            .insert(rel_path.into(), (created_ms, modified_ms));
    }
}

impl VaultReader for MemoryVaultReader {
    fn vault_name(&self) -> &str {
        if self.name.is_empty() {
            "Memory Vault"
        } else {
            &self.name
        }
    }

    fn list_files(&self) -> Result<Vec<VaultFileEntry>> {
        Ok(self
            .files
            .iter()
            .map(|(rel_path, bytes)| {
                let (created_ms, modified_ms) =
                    self.times.get(rel_path).copied().unwrap_or((None, None));
                VaultFileEntry {
                    rel_path: rel_path.clone(),
                    is_markdown: rel_path.to_ascii_lowercase().ends_with(".md"),
                    size: bytes.len() as u64,
                    created_ms,
                    modified_ms,
                }
            })
            .collect())
    }

    fn exists(&self, rel_path: &str) -> bool {
        self.files.contains_key(rel_path)
    }

    fn read_bytes(&self, rel_path: &str) -> Result<Vec<u8>> {
        self.files
            .get(rel_path)
            .cloned()
            .ok_or_else(|| ExportError::InvalidPath(format!("missing vault file: {rel_path:?}")))
    }

    fn read_text(&self, rel_path: &str) -> Result<String> {
        let bytes = self.read_bytes(rel_path)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn file_times(&self, rel_path: &str) -> (Option<i64>, Option<i64>) {
        self.times.get(rel_path).copied().unwrap_or((None, None))
    }
}

/// Filter vault entries to the requested [`ExportScope`].
pub fn select_scope_files<'a>(
    entries: &'a [VaultFileEntry],
    scope: &ExportScope,
    markdown_only: bool,
) -> Result<Vec<&'a VaultFileEntry>> {
    let matches_type = |e: &VaultFileEntry| !markdown_only || e.is_markdown;
    match scope {
        ExportScope::Vault => Ok(entries.iter().filter(|e| matches_type(e)).collect()),
        ExportScope::SingleNote(path) => {
            let norm = path.trim_start_matches('/');
            validate_vault_rel_path(norm)?;
            let found: Vec<&VaultFileEntry> = entries
                .iter()
                .filter(|e| e.rel_path == norm && matches_type(e))
                .collect();
            if found.is_empty() {
                return Err(ExportError::InvalidPath(format!(
                    "note not found in vault: {norm:?}"
                )));
            }
            Ok(found)
        }
        ExportScope::Folder(folder) => {
            let trimmed = folder.trim_matches('/');
            if trimmed.is_empty() {
                return Ok(entries.iter().filter(|e| matches_type(e)).collect());
            }
            validate_vault_rel_path(trimmed)?;
            let prefix = format!("{trimmed}/");
            Ok(entries
                .iter()
                .filter(|e| e.rel_path.starts_with(&prefix) && matches_type(e))
                .collect())
        }
        ExportScope::Notes(paths) => {
            let mut out = Vec::new();
            for p in paths {
                let norm = p.trim_start_matches('/');
                validate_vault_rel_path(norm)?;
                if let Some(entry) = entries
                    .iter()
                    .find(|e| e.rel_path == norm && matches_type(e))
                {
                    out.push(entry);
                }
            }
            Ok(out)
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn files_an_export_cannot_carry_are_named() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub/locked")).unwrap();
        std::fs::write(dir.path().join("ok.md"), "x").unwrap();
        std::fs::write(dir.path().join("sub/a:b.md"), "x").unwrap();
        let locked = dir.path().join("sub/locked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let root_user = std::fs::read_dir(&locked).is_ok(); // CI containers

        let reader = FsVaultReader::new(dir.path()).unwrap();
        let listed = reader.list_files().unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(listed.len(), 1);
        let names = |scope: &ExportScope| -> Vec<String> {
            let mut v: Vec<_> = reader.unlisted(scope).into_iter().map(|(p, _)| p).collect();
            v.sort();
            v
        };
        let mut want = vec!["sub/a:b.md".to_string()];
        if !root_user {
            want.push("sub/locked".into());
        }
        assert_eq!(names(&ExportScope::Vault), want);
        assert_eq!(names(&ExportScope::Folder("sub".into())), want);
        assert!(names(&ExportScope::Folder("su".into())).is_empty());
        assert!(names(&ExportScope::SingleNote("ok.md".into())).is_empty());
    }
}
