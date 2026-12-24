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

/// A seekable byte stream, for formats (zip) that need random access.
pub trait ReadSeek: std::io::Read + std::io::Seek + Send {}
impl<T: std::io::Read + std::io::Seek + Send> ReadSeek for T {}

/// Provides the bytes of a source file on demand.
pub trait SourceLoader: Send + Sync {
    /// Load the full byte content of the file.
    fn read(&self) -> Result<Vec<u8>>;

    /// Open the file as a seekable stream without loading it, when the
    /// backing store allows it (disk files). `None` means callers fall back
    /// to [`SourceLoader::read`].
    fn open_seekable(&self) -> Option<Result<Box<dyn ReadSeek>>> {
        None
    }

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

/// Largest on-disk source file read into memory. It exists so a huge or
/// endless file fails cleanly instead of exhausting memory. On-disk zips do
/// not go through it: they are opened as a stream (`open_seekable`), so an
/// export larger than this still imports.
pub const MAX_SOURCE_FILE_BYTES: u64 = 4 << 30;

/// Read a regular file, refusing anything else and anything over `cap`.
/// `std::fs::read` on a FIFO blocks forever and on a device such as
/// `/dev/zero` (reachable through a symlink in a picked folder) never ends.
/// The type check runs on the opened handle (fstat), not the path, so a
/// swap between stat and open cannot slip a special file past it.
fn read_regular_capped(path: &Path, cap: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let (file, meta) = open_regular(path)?;
    if meta.len() > cap {
        return Err(too_large(path, cap));
    }
    // The file can grow after the stat; take() bounds the read regardless, and
    // capping the initial reservation avoids OOM on huge sparse files.
    let mut out = Vec::with_capacity(meta.len().min(1 << 20) as usize);
    file.take(cap + 1).read_to_end(&mut out)?;
    if out.len() as u64 > cap {
        return Err(too_large(path, cap));
    }
    Ok(out)
}

/// Open `path` and confirm, on the opened handle, that it is a regular file.
fn open_regular(path: &Path) -> Result<(std::fs::File, std::fs::Metadata)> {
    let file = open_nonblocking(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(ImportError::invalid_data(format!(
            "not a regular file: {}",
            path.display()
        )));
    }
    Ok((file, meta))
}

fn too_large(path: &Path, cap: u64) -> ImportError {
    ImportError::invalid_data(format!(
        "{} is larger than the {} MiB import limit",
        path.display(),
        cap >> 20
    ))
}

/// Opening a FIFO for reading blocks until a writer appears, before any
/// fstat can reject it, so open with `O_NONBLOCK | O_NOFOLLOW` on Unix.
/// Regular-file reads ignore `O_NONBLOCK`; `O_NOFOLLOW` prevents following a
/// symlink to sensitive files or devices.
#[cfg(unix)]
fn open_nonblocking(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(crate::vault::unix_open_nofollow_nonblock_flags())
        .open(path)
}

/// Windows answers "Access is denied" when asked to open a folder, so say what
/// is wrong first. The check on the open handle still decides.
#[cfg(not(unix))]
fn open_nonblocking(path: &Path) -> std::io::Result<std::fs::File> {
    if std::fs::metadata(path)?.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("not a regular file: {}", path.display()),
        ));
    }
    std::fs::File::open(path)
}

impl SourceLoader for FsLoader {
    fn read(&self) -> Result<Vec<u8>> {
        read_regular_capped(&self.path, MAX_SOURCE_FILE_BYTES)
    }

    fn open_seekable(&self) -> Option<Result<Box<dyn ReadSeek>>> {
        Some(open_regular(&self.path).map(|(file, _)| Box::new(file) as Box<dyn ReadSeek>))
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

    /// Open the file as a seekable stream when its loader supports it (disk
    /// files); `None` means read it whole with [`SourceFile::read_bytes`].
    pub fn open_seekable(&self) -> Option<Result<Box<dyn ReadSeek>>> {
        self.loader.open_seekable()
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

/// Deepest folder level [`SourceFolder::from_disk`] reads.
pub(crate) const MAX_DISK_FOLDER_DEPTH: usize = 64;

/// One folder in the source tree: an immutable snapshot of its children.
#[derive(Clone, Debug, Default)]
pub struct SourceFolder {
    /// Folder name only (no path components).
    pub name: String,
    /// Display path, including container names, for reporting.
    pub fullpath: String,
    pub children: Vec<SourceEntry>,
    /// Past the depth [`Self::from_disk`] reads, so `children` is empty
    /// whatever the folder holds. [`crate::formats::importer_for`] reports it.
    pub(crate) too_deep: bool,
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
            too_deep: false,
        }
    }

    /// Deepest directory recursion performed by [`Self::from_disk`], matching
    /// `zipio::MAX_ENTRY_DEPTH` and `source_ids::MAX_FOLDER_DEPTH`.
    pub const MAX_FOLDER_DEPTH: usize = 128;

    /// Recursively snapshot a folder from disk. Bytes stay lazy.
    ///
    /// Skips symlinks (both directory and file symlinks), enforces a maximum
    /// nesting depth (64) and total entry budget (500,000) to prevent stack
    /// overflow and resource exhaustion on untrusted exports. A folder past
    /// the depth limit is kept, empty, and marked `too_deep`.
    pub fn from_disk(path: impl Into<PathBuf>) -> Result<Self> {
        const MAX_WALK_DEPTH: usize = MAX_DISK_FOLDER_DEPTH;
        const MAX_WALK_ENTRIES: usize = 500_000;

        fn walk(
            dir: &Path,
            display: &str,
            depth: usize,
            count: &mut usize,
        ) -> Result<Vec<SourceEntry>> {
            if depth > MAX_WALK_DEPTH {
                return Ok(Vec::new());
            }
            let mut entries = Vec::new();
            for item in std::fs::read_dir(dir)? {
                let item = item?;
                let ft = item.file_type()?;
                if ft.is_symlink() {
                    continue;
                }
                *count += 1;
                if *count > MAX_WALK_ENTRIES {
                    return Err(ImportError::invalid_data(format!(
                        "import source directory exceeds maximum entry count ({MAX_WALK_ENTRIES})"
                    )));
                }
                let child_display = format!("{display}/{}", item.file_name().to_string_lossy());
                if ft.is_dir() {
                    let name = item.file_name().to_string_lossy().into_owned();
                    let children = walk(&item.path(), &child_display, depth + 1, count)?;
                    let mut folder = SourceFolder::new(name, child_display, children);
                    folder.too_deep = depth + 1 > MAX_WALK_DEPTH;
                    entries.push(SourceEntry::Folder(folder));
                } else if ft.is_file() {
                    let mut file = SourceFile::on_disk(item.path()).unwrap_or_else(|_| {
                        let path = item.path();
                        SourceFile::new(
                            path.to_string_lossy().into_owned(),
                            Arc::new(FsLoader {
                                path,
                                times: FileTimes::default(),
                            }),
                        )
                    });
                    // The importers compare this with the folder's path and
                    // look for "/", which a Windows path does not have. The
                    // loader keeps the real path.
                    file.fullpath = child_display;
                    entries.push(SourceEntry::File(file));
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
        let mut count = 0usize;
        let children = walk(&path, &display, 0, &mut count)?;
        Ok(Self {
            name,
            fullpath: display,
            children,
            too_deep: false,
        })
    }

    /// Recompute display paths from a parent prefix (test-tree builder
    /// helper: nested `folder()` calls otherwise repeat bare names).
    pub fn with_display_paths(mut self, parent: &str) -> Self {
        self.fullpath = if parent.is_empty() {
            self.name.clone()
        } else {
            format!("{parent}/{}", self.name)
        };
        let prefix = self.fullpath.clone();
        for child in &mut self.children {
            match child {
                SourceEntry::Folder(f) => *f = f.clone().with_display_paths(&prefix),
                SourceEntry::File(f) => {
                    let display = format!("{prefix}/{}", f.name);
                    f.fullpath = display;
                }
            }
        }
        self
    }

    /// Collect every file in this subtree, depth-first.
    pub fn files(&self) -> Vec<&SourceFile> {
        let mut out = Vec::new();
        self.collect_files(&mut out);
        out
    }

    fn collect_files<'a>(&'a self, out: &mut Vec<&'a SourceFile>) {
        let mut stack: Vec<&'a SourceEntry> = self.children.iter().rev().collect();
        while let Some(entry) = stack.pop() {
            match entry {
                SourceEntry::File(f) => out.push(f),
                SourceEntry::Folder(sub) => {
                    stack.extend(sub.children.iter().rev());
                }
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

impl Drop for SourceFolder {
    fn drop(&mut self) {
        let mut stack = std::mem::take(&mut self.children);
        while let Some(entry) = stack.pop() {
            if let SourceEntry::Folder(mut sub) = entry {
                stack.extend(std::mem::take(&mut sub.children));
            }
        }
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

    /// Folders whose contents were not read (see `SourceFolder::too_deep`).
    pub(crate) fn too_deep_folders(&self) -> Vec<&SourceFolder> {
        let mut out = Vec::new();
        let mut stack: Vec<&SourceEntry> = self.entries.iter().rev().collect();
        while let Some(entry) = stack.pop() {
            if let SourceEntry::Folder(folder) = entry {
                if folder.too_deep {
                    out.push(folder);
                }
                stack.extend(folder.children.iter().rev());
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

    #[test]
    fn capped_read_rejects_oversized_file() {
        let tmp = tempfile_dir();
        let p = tmp.join("big.bin");
        std::fs::write(&p, vec![0u8; 2048]).unwrap();
        assert_eq!(read_regular_capped(&p, 2048).unwrap().len(), 2048);
        let err = read_regular_capped(&p, 1024).unwrap_err();
        assert!(err.to_string().contains("limit"), "{err}");
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn directory_is_not_read_as_file() {
        let tmp = tempfile_dir();
        assert!(read_regular_capped(&tmp, 1024).is_err());
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[cfg(unix)]
    #[test]
    fn fifo_is_refused_without_blocking() {
        // Regression: std::fs::read on a FIFO with no writer blocks forever.
        let tmp = tempfile_dir();
        let fifo = tmp.join("pipe.md");
        let status = std::process::Command::new("mkfifo").arg(&fifo).status();
        if !matches!(status, Ok(s) if s.success()) {
            return; // mkfifo unavailable on this host
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let p = fifo.clone();
        std::thread::spawn(move || {
            let _ = tx.send(SourceFile::on_disk(&p).map(|f| f.read_bytes().is_err()));
        });
        let refused = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("reading a FIFO must not block");
        assert!(refused.unwrap(), "FIFO read must be refused");
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[cfg(unix)]
    #[test]
    fn endless_device_symlink_is_refused() {
        let tmp = tempfile_dir();
        std::os::unix::fs::symlink("/dev/zero", tmp.join("zero.md")).unwrap();
        let folder = SourceFolder::from_disk(&tmp).unwrap();
        assert!(folder.files().is_empty(), "symlinks must be skipped");
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_does_not_abort_snapshot() {
        // Regression: one broken link failed SourceFolder::from_disk outright.
        let tmp = tempfile_dir();
        std::fs::write(tmp.join("a.md"), "A").unwrap();
        std::os::unix::fs::symlink(tmp.join("missing"), tmp.join("b.md")).unwrap();
        let folder = SourceFolder::from_disk(&tmp).unwrap();
        let files = folder.files();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].read_text().unwrap(), "A");
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn disk_folder_caps_recursion_depth() {
        let tmp = tempfile_dir();
        let mut cur = tmp.clone();
        for i in 0..(SourceFolder::MAX_FOLDER_DEPTH + 5) {
            cur.push(format!("d{i}"));
        }
        std::fs::create_dir_all(&cur).unwrap();
        std::fs::write(cur.join("deep.md"), "too deep").unwrap();

        let folder = SourceFolder::from_disk(&tmp).unwrap();
        assert!(folder.files().is_empty());
        std::fs::remove_dir_all(&tmp).ok();
    }

    /// A fresh directory per call. Parallel tests can read the same clock
    /// tick, so the pid and a counter keep the names apart.
    fn tempfile_dir() -> PathBuf {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "jasper-import-test-{}-{n}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
