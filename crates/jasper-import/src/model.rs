//! Source-tree model: the files and folders a host hands to an importer.
//!
//! This is the portable equivalent of a "picked folder" in a file chooser:
//! importers never touch the filesystem directly, they walk a
//! [`SourceRoot`] snapshot. Bytes load lazily through a [`SourceLoader`],
//! so walking a large on-disk export only stats it up front. In-memory
//! sources (zip entries, FFI-hosted buffers, tests) use [`MemoryLoader`].

use crate::encoding::decode_text;
use crate::error::{ImportError, Result};
use crate::time::FileTimes;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Provides the bytes of a source file on demand.
pub trait SourceLoader: Send + Sync {
    /// Load the full byte content of the file.
    fn read(&self) -> Result<Vec<u8>>;

    /// Birth/modification times when the host can provide them (disk files).
    fn times(&self) -> FileTimes {
        FileTimes::default()
    }
}

/// Loader holding the bytes in memory (zip entries, tests, FFI buffers).
pub struct MemoryLoader {
    bytes: Vec<u8>,
}

impl MemoryLoader {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }
}

impl SourceLoader for MemoryLoader {
    fn read(&self) -> Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }
}

/// Loader reading from disk on demand, capturing file times.
pub struct FsLoader {
    path: PathBuf,
    times: FileTimes,
}

impl FsLoader {
    pub fn new(path: PathBuf) -> Result<Self> {
        let meta = std::fs::metadata(&path)?;
        let times = FileTimes {
            created_ms: meta
                .created()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64),
            modified_ms: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64),
        };
        Ok(Self { path, times })
    }
}

impl SourceLoader for FsLoader {
    fn read(&self) -> Result<Vec<u8>> {
        Ok(std::fs::read(&self.path)?)
    }

    fn times(&self) -> FileTimes {
        self.times
    }
}

/// One file in the source tree.
///
/// Path fields mirror the display conventions of a picked file: `fullpath`
/// includes container names (e.g. `Export.zip/Folder/note.md`), `name`
/// includes the extension, `basename` is the stem, `extension` is the
/// lowercased extension without the dot.
#[derive(Clone)]
pub struct SourceFile {
    pub fullpath: String,
    pub name: String,
    pub basename: String,
    pub extension: String,
    loader: Arc<dyn SourceLoader>,
    times_override: Option<FileTimes>,
}

impl SourceFile {
    /// Build a source file from explicit fields plus a loader.
    pub fn new(fullpath: impl Into<String>, loader: Arc<dyn SourceLoader>) -> Self {
        let fullpath = fullpath.into();
        let (name, basename, extension) = split_path_parts(&fullpath);
        Self {
            fullpath,
            name,
            basename,
            extension,
            loader,
            times_override: None,
        }
    }

    /// An in-memory file (tests, zip entries).
    pub fn from_bytes(fullpath: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self::new(fullpath, Arc::new(MemoryLoader::new(bytes)))
    }

    /// A file backed by an explicit loader with explicit times (zip entries
    /// carrying mtimes, synthesized media).
    pub fn with_times(
        fullpath: impl Into<String>,
        loader: Arc<dyn SourceLoader>,
        times: FileTimes,
    ) -> Self {
        let file = Self::new(fullpath, loader);
        file.override_times(times)
    }

    /// Replace the reported times of this file (builder-style).
    pub fn override_times(mut self, times: FileTimes) -> Self {
        self.times_override = Some(times);
        self
    }

    /// A file on disk. The path exists at construction time.
    pub fn on_disk(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let loader = Arc::new(FsLoader::new(path.clone())?);
        Ok(Self::new(path.to_string_lossy().into_owned(), loader))
    }

    /// Read the raw bytes of the file.
    pub fn read_bytes(&self) -> Result<Vec<u8>> {
        self.loader.read()
    }

    /// Read the file as text with charset detection (BOM sniffing, HTML/XML
    /// charset declarations, UTF-16, legacy labels).
    pub fn read_text(&self) -> Result<String> {
        Ok(decode_text(&self.read_bytes()?))
    }

    /// Birth/modification times when the host can provide them. An explicit
    /// override (zip mtimes, synthesized files) wins.
    pub fn times(&self) -> FileTimes {
        match self.times_override {
            Some(times) => times,
            None => self.loader.times(),
        }
    }
}

impl std::fmt::Debug for SourceFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceFile")
            .field("fullpath", &self.fullpath)
            .finish()
    }
}

/// One folder in the source tree: an immutable snapshot of its children.
#[derive(Clone, Debug, Default)]
pub struct SourceFolder {
    /// Folder name only (no path components).
    pub name: String,
    /// Display path, including container names, for reporting.
    pub fullpath: String,
    pub children: Vec<SourceEntry>,
}

impl SourceFolder {
    pub fn new(
        name: impl Into<String>,
        fullpath: impl Into<String>,
        children: Vec<SourceEntry>,
    ) -> Self {
        Self {
            name: name.into(),
            fullpath: fullpath.into(),
            children,
        }
    }

    /// Recursively snapshot a folder from disk. Bytes stay lazy.
    pub fn from_disk(path: impl Into<PathBuf>) -> Result<Self> {
        fn walk(dir: &Path, display: &str) -> Result<Vec<SourceEntry>> {
            let mut entries = Vec::new();
            for item in std::fs::read_dir(dir)? {
                let item = item?;
                let child_display = format!("{display}/{}", item.file_name().to_string_lossy());
                if item.file_type()?.is_dir() {
                    let name = item.file_name().to_string_lossy().into_owned();
                    let children = walk(&item.path(), &child_display)?;
                    entries.push(SourceEntry::Folder(SourceFolder::new(
                        name,
                        child_display,
                        children,
                    )));
                } else {
                    entries.push(SourceEntry::File(SourceFile::on_disk(&item.path())?));
                }
            }
            entries.sort_by(|a, b| a.name().cmp(b.name()));
            Ok(entries)
        }

        let path = path.into();
        let meta = std::fs::metadata(&path)?;
        if !meta.is_dir() {
            return Err(ImportError::invalid_data(format!(
                "not a folder: {}",
                path.display()
            )));
        }
        let display = path.to_string_lossy().into_owned();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| display.clone());
        let children = walk(&path, &display)?;
        Ok(Self {
            name,
            fullpath: display,
            children,
        })
    }

    /// Collect every file in this subtree, depth-first.
    pub fn files(&self) -> Vec<&SourceFile> {
        let mut out = Vec::new();
        self.collect_files(&mut out);
        out
    }

    fn collect_files<'a>(&'a self, out: &mut Vec<&'a SourceFile>) {
        for entry in &self.children {
            match entry {
                SourceEntry::File(f) => out.push(f),
                SourceEntry::Folder(sub) => sub.collect_files(out),
            }
        }
    }

    /// Direct child folders.
    pub fn folders(&self) -> Vec<&SourceFolder> {
        self.children
            .iter()
            .filter_map(|e| match e {
                SourceEntry::Folder(f) => Some(f),
                SourceEntry::File(_) => None,
            })
            .collect()
    }
}

/// A file-or-folder node in the source tree.
#[derive(Clone, Debug)]
pub enum SourceEntry {
    File(SourceFile),
    Folder(SourceFolder),
}

impl SourceEntry {
    /// Display name of the node (file name with extension, or folder name).
    pub fn name(&self) -> &str {
        match self {
            SourceEntry::File(f) => &f.name,
            SourceEntry::Folder(f) => &f.name,
        }
    }

    /// Lowercased extension for files; empty string for folders.
    pub fn extension(&self) -> &str {
        match self {
            SourceEntry::File(f) => &f.extension,
            SourceEntry::Folder(_) => "",
        }
    }

    /// View this entry as a file, if it is one.
    pub fn as_file(&self) -> Option<&SourceFile> {
        match self {
            SourceEntry::File(f) => Some(f),
            SourceEntry::Folder(_) => None,
        }
    }

    /// View this entry as a folder, if it is one.
    pub fn as_folder(&self) -> Option<&SourceFolder> {
        match self {
            SourceEntry::Folder(f) => Some(f),
            SourceEntry::File(_) => None,
        }
    }
}

/// The top-level selection an importer receives.
#[derive(Clone, Debug, Default)]
pub struct SourceRoot {
    pub entries: Vec<SourceEntry>,
}

impl SourceRoot {
    pub fn new(entries: Vec<SourceEntry>) -> Self {
        Self { entries }
    }

    /// Build a root from one or more on-disk paths (files or folders).
    pub fn from_disk_paths(paths: &[impl AsRef<Path>]) -> Result<Self> {
        let mut entries = Vec::new();
        for path in paths {
            let path = path.as_ref();
            let meta = std::fs::metadata(path)?;
            if meta.is_dir() {
                entries.push(SourceEntry::Folder(SourceFolder::from_disk(path)?));
            } else {
                entries.push(SourceEntry::File(SourceFile::on_disk(path)?));
            }
        }
        Ok(Self { entries })
    }

    /// Every file in the whole selection, depth-first.
    pub fn files(&self) -> Vec<&SourceFile> {
        let mut out = Vec::new();
        for entry in &self.entries {
            match entry {
                SourceEntry::File(f) => out.push(f),
                SourceEntry::Folder(sub) => sub.collect_files(&mut out),
            }
        }
        out
    }

    /// Top-level folders in the selection.
    pub fn folders(&self) -> Vec<&SourceFolder> {
        self.entries.iter().filter_map(|e| e.as_folder()).collect()
    }
}

/// Split a display path into `(name, basename, extension)` using its last
/// component. Extension is lowercased without the dot; dotfiles get an
/// empty extension.
fn split_path_parts(fullpath: &str) -> (String, String, String) {
    let last = fullpath.rsplit(['/', '\\']).next().unwrap_or(fullpath);
    let (basename, extension) = match last.rfind('.') {
        Some(idx) if idx > 0 => (
            last[..idx].to_string(),
            last[idx + 1..].to_ascii_lowercase(),
        ),
        _ => (last.to_string(), String::new()),
    };
    (last.to_string(), basename, extension)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_path_parts() {
        let (name, base, ext) = split_path_parts("Export.zip/Sub/Note Final.MD");
        assert_eq!(name, "Note Final.MD");
        assert_eq!(base, "Note Final");
        assert_eq!(ext, "md");
    }

    #[test]
    fn dotfile_has_no_extension() {
        let (_, base, ext) = split_path_parts("x/.gitignore");
        assert_eq!(base, ".gitignore");
        assert_eq!(ext, "");
    }

    #[test]
    fn memory_file_reads() {
        let f = SourceFile::from_bytes("zip/note.md", "# hello".as_bytes().to_vec());
        assert_eq!(f.basename, "note");
        assert_eq!(f.read_text().unwrap(), "# hello");
    }

    #[test]
    fn disk_folder_snapshot() {
        let tmp = tempfile_dir();
        std::fs::create_dir_all(tmp.join("inner")).unwrap();
        std::fs::write(tmp.join("a.md"), "A").unwrap();
        std::fs::write(tmp.join("inner/b.md"), "B").unwrap();

        let folder = SourceFolder::from_disk(&tmp).unwrap();
        let files = folder.files();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].basename, "a");
        assert_eq!(files[1].read_text().unwrap(), "B");
        std::fs::remove_dir_all(&tmp).ok();
    }

    fn tempfile_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "jasper-import-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
