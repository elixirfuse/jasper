//! Zip archive helpers for container-based exports.
//!
//! Many sources ship as zip containers (enex media, Google Keep takeout,
//! TextBundle, Notion HTML export, Samsung Notes backups). [`ZipSource`]
//! adapts an archive into the same [`SourceFile`] abstraction on-disk
//! sources use, so importers never know the difference. Feature `zip`.

#[cfg(feature = "zip")]
mod full {
    use crate::error::{ImportError, Result};
    use crate::model::{ReadSeek, SourceEntry, SourceFile, SourceFolder, SourceLoader};

    use std::collections::BTreeMap;
    use std::io::Read;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    type SharedArchive = Arc<Mutex<zip::ZipArchive<Box<dyn ReadSeek>>>>;
    /// Normalized entry path -> archive index. Lookups go through this map
    /// because the archive's own `by_name` only matches the raw stored name:
    /// a `./a.md` or `dir\\b.md` entry (common in Windows-made zips) was
    /// listed under its normalized name but then failed to load.
    type EntryIndex = Arc<BTreeMap<String, usize>>;

    /// Largest decompressed size accepted for a single entry. The declared
    /// size in the central directory is attacker-controlled and a deflate
    /// stream can expand ~1000x, so a small archive could otherwise ask for
    /// gigabytes (zip bomb). Real note exports stay far below this.
    pub const MAX_ENTRY_BYTES: u64 = 1 << 30;

    /// Maximum cumulative decompressed bytes allowed across all entries read
    /// from one [`ZipSource`] (stops multi-entry zip bombs).
    pub const MAX_TOTAL_BYTES: u64 = 2 << 30;

    /// Maximum number of entries indexed from one zip archive.
    pub const MAX_ARCHIVE_ENTRIES: usize = 100_000;

    /// Deepest entry path accepted (in components). Folder snapshots are
    /// built recursively, so an entry like `a/a/a/...` thousands deep
    /// would otherwise overflow the stack, an uncatchable abort.
    pub const MAX_ENTRY_DEPTH: usize = 128;

    /// Cap on the up-front allocation taken from the declared entry size,
    /// so a lying header cannot force a huge reservation before any byte is
    /// actually decompressed.
    const MAX_PREALLOC: u64 = 16 << 20;

    /// Loader that pulls one entry's bytes out of a shared archive on demand.
    struct ZipEntryLoader {
        archive: SharedArchive,
        index: usize,
        name: String,
        total_bytes: Arc<AtomicU64>,
    }

    impl SourceLoader for ZipEntryLoader {
        fn read(&self) -> Result<Vec<u8>> {
            let used = self.total_bytes.load(Ordering::Relaxed);
            if used >= MAX_TOTAL_BYTES {
                return Err(ImportError::Archive(
                    "zip archive exceeded cumulative decompressed size limit".into(),
                ));
            }
            let remaining = MAX_TOTAL_BYTES - used;
            let cap = MAX_ENTRY_BYTES.min(remaining);
            // A poisoned lock only means another reader panicked mid-read;
            // every read re-seeks via by_index, so the archive is still usable.
            let mut archive = self
                .archive
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let file = archive.by_index(self.index).map_err(|e| {
                ImportError::Archive(format!("missing zip entry {:?}: {e}", self.name))
            })?;
            let declared = file.size();
            let bytes = read_capped(file, declared, &self.name, cap)?;
            let new_total = self
                .total_bytes
                .fetch_add(bytes.len() as u64, Ordering::Relaxed)
                + bytes.len() as u64;
            if new_total > MAX_TOTAL_BYTES {
                return Err(ImportError::Archive(
                    "zip archive exceeded cumulative decompressed size limit".into(),
                ));
            }
            Ok(bytes)
        }
    }

    /// Read a decompressing entry stream, refusing anything that expands past
    /// `cap` bytes regardless of the size the header claims.
    fn read_capped(file: impl Read, declared: u64, name: &str, cap: u64) -> Result<Vec<u8>> {
        if declared > cap {
            return Err(too_large(name, cap));
        }
        let mut out = Vec::with_capacity(declared.min(MAX_PREALLOC) as usize);
        file.take(cap + 1).read_to_end(&mut out)?;
        if out.len() as u64 > cap {
            return Err(too_large(name, cap));
        }
        Ok(out)
    }

    fn too_large(name: &str, cap: u64) -> ImportError {
        ImportError::Archive(format!(
            "zip entry {name:?} is larger than the {} MiB limit",
            cap >> 20
        ))
    }

    /// An opened zip archive, in memory or streamed from disk; entries load
    /// lazily.
    pub struct ZipSource {
        archive: SharedArchive,
        index: EntryIndex,
        total_bytes: Arc<AtomicU64>,
    }

    impl ZipSource {
        /// Open an archive from raw bytes.
        pub fn open(bytes: Vec<u8>) -> Result<Self> {
            Self::open_reader(Box::new(std::io::Cursor::new(bytes)))
        }

        /// Open an archive source file. A file on disk is read through a
        /// handle, not loaded whole, so exports past the in-memory source
        /// cap (`MAX_SOURCE_FILE_BYTES`) still import.
        pub fn from_source(file: &SourceFile) -> Result<Self> {
            match file.open_seekable() {
                Some(reader) => Self::open_reader(reader?),
                None => Self::open(file.read_bytes()?),
            }
        }

        /// Open an archive from any seekable stream.
        pub fn open_reader(reader: Box<dyn ReadSeek>) -> Result<Self> {
            let mut archive = zip::ZipArchive::new(reader)
                .map_err(|e| ImportError::Archive(format!("could not open zip: {e}")))?;
            let mut index = BTreeMap::new();
            if archive.len() > MAX_ARCHIVE_ENTRIES {
                return Err(ImportError::Archive(format!(
                    "zip archive has more than {MAX_ARCHIVE_ENTRIES} entries"
                )));
            }
            for i in 0..archive.len() {
                let Ok(f) = archive.by_index_raw(i) else {
                    continue;
                };
                if f.is_dir() {
                    continue;
                }
                let Ok(raw) = f.name() else {
                    continue;
                };
                let Some(name) = safe_entry_name(raw.as_ref()) else {
                    continue;
                };
                // First occurrence wins so duplicate names resolve stably.
                index.entry(name).or_insert(i);
            }
            Ok(Self {
                archive: Arc::new(Mutex::new(archive)),
                index: Arc::new(index),
                total_bytes: Arc::new(AtomicU64::new(0)),
            })
        }

        /// Read one entry by its archive path (forward-slash separated).
        pub fn read_entry(&self, name: &str) -> Result<Vec<u8>> {
            let normalized = super::normalize_entry_name(name);
            let Some(&index) = self.index.get(&normalized) else {
                return Err(ImportError::Archive(format!(
                    "missing zip entry {name:?}: specified file not found in archive"
                )));
            };
            ZipEntryLoader {
                archive: Arc::clone(&self.archive),
                index,
                name: normalized,
                total_bytes: Arc::clone(&self.total_bytes),
            }
            .read()
        }

        /// Whether an entry path exists in the archive.
        pub fn contains(&self, name: &str) -> bool {
            self.index.contains_key(&super::normalize_entry_name(name))
        }

        /// All file entry names, sorted and deduplicated, paths normalized.
        pub fn names(&self) -> Vec<String> {
            self.index.keys().cloned().collect()
        }

        /// Inspect up to `limit` normalized file entry names without reading
        /// every entry or decompressing payloads (for format auto-detection).
        pub fn peek_entry_names(file: &SourceFile, limit: usize) -> Vec<String> {
            let reader: Box<dyn ReadSeek> = match file.open_seekable() {
                Some(Ok(r)) => r,
                Some(Err(_)) => return Vec::new(),
                None => match file.read_bytes() {
                    Ok(bytes) => Box::new(std::io::Cursor::new(bytes)),
                    Err(_) => return Vec::new(),
                },
            };
            let Ok(mut archive) = zip::ZipArchive::new(reader) else {
                return Vec::new();
            };
            let mut out = Vec::with_capacity(limit.min(archive.len()));
            for i in 0..archive.len() {
                if out.len() >= limit {
                    break;
                }
                let Ok(f) = archive.by_index_raw(i) else {
                    continue;
                };
                if f.is_dir() {
                    continue;
                }
                let Ok(raw) = f.name() else {
                    continue;
                };
                if let Some(name) = safe_entry_name(raw.as_ref()) {
                    out.push(name);
                }
            }
            out
        }

        /// Adapt every file entry into a [`SourceFolder`] snapshot rooted at
        /// `root_name`. Nested paths become nested folders; bytes load lazily.
        pub fn to_source_folder(&self, root_name: &str) -> Result<SourceFolder> {
            let names = self.names();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            let children = build_children(&refs, self, root_name, "");
            Ok(SourceFolder::new(root_name, root_name, children))
        }

        /// Adapt a subtree of the archive (entries under `prefix`) into a
        /// folder whose children live directly under the returned root.
        pub fn to_source_folder_prefix(
            &self,
            root_name: &str,
            prefix: &str,
        ) -> Result<SourceFolder> {
            let prefix = prefix.trim_matches('/');
            let names: Vec<&str> = self
                .index
                .keys()
                .filter_map(|n| {
                    if prefix.is_empty() {
                        Some(n.as_str())
                    } else {
                        n.strip_prefix(prefix)
                            .and_then(|rest| rest.strip_prefix('/'))
                            .filter(|rest| !rest.is_empty())
                    }
                })
                .collect();
            let archive_prefix = if prefix.is_empty() {
                String::new()
            } else {
                format!("{prefix}/")
            };
            let children = build_children(&names, self, root_name, &archive_prefix);
            Ok(SourceFolder::new(root_name, root_name, children))
        }
    }

    /// Normalize an entry name and reject the ones that cannot be imported
    /// safely: `..` components (zip-slip) and paths deeper than
    /// [`MAX_ENTRY_DEPTH`].
    fn safe_entry_name(raw: &str) -> Option<String> {
        let name = super::normalize_entry_name(raw);
        if name.is_empty() {
            return None;
        }
        let mut depth = 0;
        for comp in name.split('/') {
            if comp == ".." {
                return None;
            }
            depth += 1;
        }
        (depth <= MAX_ENTRY_DEPTH).then_some(name)
    }

    fn build_children(
        names: &[&str],
        zip: &ZipSource,
        root_name: &str,
        archive_prefix: &str,
    ) -> Vec<SourceEntry> {
        // Direct child files, plus first path components that are folders.
        // `names` are paths relative to `archive_prefix`; archive lookups
        // prepend `archive_prefix`, display paths prepend `root_name`. One
        // grouping pass per level keeps this linear in total path length
        // (the old per-folder rescan was O(entries x folders)).
        let mut children = Vec::new();
        let mut folders: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for n in names {
            match n.split_once('/') {
                None => {
                    let archive_path = format!("{archive_prefix}{n}");
                    if let Some(entry) = make_entry(format!("{root_name}/{n}"), &archive_path, zip)
                    {
                        children.push(SourceEntry::File(entry));
                    }
                }
                Some((folder, rest)) if !folder.is_empty() => {
                    folders.entry(folder).or_default().push(rest);
                }
                Some(_) => {}
            }
        }

        for (folder, sub_names) in folders {
            let child_prefix = format!("{archive_prefix}{folder}/");
            let sub_children = build_children(
                &sub_names,
                zip,
                &format!("{root_name}/{folder}"),
                &child_prefix,
            );
            children.push(SourceEntry::Folder(crate::model::SourceFolder::new(
                folder,
                format!("{root_name}/{folder}"),
                sub_children,
            )));
        }

        children.sort_by(|a, b| a.name().cmp(b.name()));
        children
    }

    fn make_entry(display: String, archive_path: &str, zip: &ZipSource) -> Option<SourceFile> {
        let index = *zip.index.get(archive_path)?;
        Some(SourceFile::new(
            display,
            Arc::new(ZipEntryLoader {
                archive: Arc::clone(&zip.archive),
                index,
                name: archive_path.to_string(),
                total_bytes: Arc::clone(&zip.total_bytes),
            }),
        ))
    }

    /// Write a zip archive from `(path, bytes)` pairs; used by importers that
    /// must package attachments and by tests building fixtures.
    pub fn write_zip(entries: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buf);
            let options: zip::write::SimpleFileOptions = Default::default();
            for (name, bytes) in entries {
                writer
                    .start_file(name.as_str(), options)
                    .map_err(|e| ImportError::Archive(e.to_string()))?;
                writer.write_all(bytes)?;
            }
            writer
                .finish()
                .map_err(|e| ImportError::Archive(e.to_string()))?;
        }
        Ok(buf.into_inner())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::zipio::normalize_entry_name;

        #[test]
        fn write_and_read_roundtrip() {
            let bytes = write_zip(&[
                ("a.md".to_string(), b"alpha".to_vec()),
                ("sub/b.md".to_string(), b"beta".to_vec()),
            ])
            .unwrap();

            let zip = ZipSource::open(bytes).unwrap();
            assert_eq!(zip.read_entry("a.md").unwrap(), b"alpha");
            assert!(zip.contains("sub/b.md"));
            assert_eq!(
                zip.names(),
                vec!["a.md".to_string(), "sub/b.md".to_string()]
            );

            let folder = zip.to_source_folder("Export").unwrap();
            let files = folder.files();
            assert_eq!(files.len(), 2);
            assert_eq!(files[0].read_text().unwrap(), "alpha");
            assert_eq!(files[1].read_text().unwrap(), "beta");
            assert_eq!(files[1].fullpath, "Export/sub/b.md");
        }

        #[test]
        fn prefix_subtree_extraction() {
            let bytes = write_zip(&[
                ("Content/data.md".to_string(), b"body".to_vec()),
                ("assets/icon.png".to_string(), b"png!".to_vec()),
                ("info.json".to_string(), b"{}".to_vec()),
            ])
            .unwrap();
            let zip = ZipSource::open(bytes).unwrap();
            let bundle = zip
                .to_source_folder_prefix("Example.textbundle", "Content")
                .unwrap();
            let files = bundle.files();
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].read_text().unwrap(), "body");
        }

        #[test]
        fn non_canonical_entry_names_still_load() {
            // Regression: names() listed the normalized path but the loader
            // looked it up by that name in the raw archive and failed.
            let bytes = write_zip(&[
                ("./dot.md".to_string(), b"dot".to_vec()),
                ("win\\back.md".to_string(), b"back".to_vec()),
                ("/abs/lead.md".to_string(), b"lead".to_vec()),
            ])
            .unwrap();
            let zip = ZipSource::open(bytes).unwrap();
            assert_eq!(zip.names(), vec!["abs/lead.md", "dot.md", "win/back.md"]);
            assert_eq!(zip.read_entry("win/back.md").unwrap(), b"back");
            assert_eq!(zip.read_entry("win\\back.md").unwrap(), b"back");
            assert!(zip.contains("./dot.md"));
            let folder = zip.to_source_folder("E").unwrap();
            let read: Vec<Vec<u8>> = folder
                .files()
                .iter()
                .map(|f| f.read_bytes().unwrap())
                .collect();
            assert_eq!(
                read,
                vec![b"lead".to_vec(), b"dot".to_vec(), b"back".to_vec()]
            );
        }

        #[test]
        fn zip_slip_entries_are_dropped() {
            let bytes = write_zip(&[
                ("../../evil.md".to_string(), b"x".to_vec()),
                ("a/../../evil2.md".to_string(), b"x".to_vec()),
                ("ok.md".to_string(), b"ok".to_vec()),
            ])
            .unwrap();
            let zip = ZipSource::open(bytes).unwrap();
            assert_eq!(zip.names(), vec!["ok.md"]);
            assert!(zip.read_entry("../../evil.md").is_err());
            let folder = zip.to_source_folder("E").unwrap();
            assert_eq!(folder.files().len(), 1);
        }

        #[test]
        fn over_deep_entries_are_dropped_not_overflowing() {
            let deep = format!("{}leaf.md", "d/".repeat(MAX_ENTRY_DEPTH * 40));
            let ok = format!("{}leaf.md", "d/".repeat(MAX_ENTRY_DEPTH - 1));
            let bytes = write_zip(&[(deep, b"x".to_vec()), (ok.clone(), b"y".to_vec())]).unwrap();
            let zip = ZipSource::open(bytes).unwrap();
            assert_eq!(zip.names(), vec![ok]);
            let folder = zip.to_source_folder("E").unwrap();
            assert_eq!(folder.files()[0].read_bytes().unwrap(), b"y");
        }

        #[test]
        fn wide_archive_builds_in_linear_time() {
            // 20k sibling folders: the old per-folder rescan did 4e8 steps.
            let entries: Vec<(String, Vec<u8>)> = (0..20_000)
                .map(|i| (format!("f{i}/n.md"), Vec::new()))
                .collect();
            let zip = ZipSource::open(write_zip(&entries).unwrap()).unwrap();
            let started = std::time::Instant::now();
            let folder = zip.to_source_folder("E").unwrap();
            assert_eq!(folder.files().len(), 20_000);
            assert!(started.elapsed() < std::time::Duration::from_secs(5));
        }

        #[test]
        fn capped_read_rejects_expansion_past_limit() {
            // The header claims 4 bytes; the stream keeps producing.
            let endless = std::io::repeat(b'a');
            let err = read_capped(endless, 4, "bomb", 1024).unwrap_err();
            assert!(err.to_string().contains("limit"), "{err}");
            let exact = read_capped(&[1u8; 1024][..], 1024, "ok", 1024).unwrap();
            assert_eq!(exact.len(), 1024);
        }

        #[test]
        fn capped_read_rejects_lying_declared_size_without_allocating() {
            let err = read_capped(&b"tiny"[..], u64::MAX, "liar", 1024).unwrap_err();
            assert!(err.to_string().contains("limit"), "{err}");
        }

        #[test]
        fn real_deflate_bomb_entry_is_refused() {
            use std::io::Write;
            let mut buf = std::io::Cursor::new(Vec::new());
            {
                let mut w = zip::ZipWriter::new(&mut buf);
                let opts: zip::write::SimpleFileOptions = Default::default();
                w.start_file("bomb.bin", opts).unwrap();
                let chunk = vec![0u8; 1 << 20];
                for _ in 0..4 {
                    w.write_all(&chunk).unwrap();
                }
                w.finish().unwrap();
            }
            let zip = ZipSource::open(buf.into_inner()).unwrap();
            let archive = Arc::clone(&zip.archive);
            let mut guard = archive.lock().unwrap();
            let file = guard.by_index(0).unwrap();
            let err = read_capped(file, 0, "bomb.bin", 1 << 20).unwrap_err();
            assert!(err.to_string().contains("limit"), "{err}");
        }

        #[test]
        fn normalizes_entry_names() {
            assert_eq!(normalize_entry_name("./x/y.md"), "x/y.md");
            assert_eq!(normalize_entry_name("/top.md"), "top.md");
            assert_eq!(normalize_entry_name("a\\b.md"), "a/b.md");
            assert_eq!(normalize_entry_name("a//./b.md"), "a/b.md");
            assert_eq!(normalize_entry_name("a/../b.md"), "a/../b.md");
        }
    }
}

#[cfg(feature = "zip")]
pub use full::*;

#[cfg(not(feature = "zip"))]
// No-zip fallback: same public surface, operations report Unsupported so
// importers compile (and fail at runtime) without the feature.
mod stub_impl {
    use crate::error::{ImportError, Result};
    use crate::model::SourceFolder;
    use crate::time::FileTimes;

    /// Placeholder archive handle when the `zip` feature is disabled.
    pub struct ZipSource;

    impl ZipSource {
        pub fn open(_bytes: Vec<u8>) -> Result<Self> {
            Err(unsupported())
        }
        pub fn from_source(_file: &crate::model::SourceFile) -> Result<Self> {
            Err(unsupported())
        }
        pub fn read_entry(&self, _name: &str) -> Result<Vec<u8>> {
            Err(unsupported())
        }
        pub fn contains(&self, _name: &str) -> bool {
            false
        }
        pub fn names(&self) -> Vec<String> {
            Vec::new()
        }
        pub fn peek_entry_names(_file: &crate::model::SourceFile, _limit: usize) -> Vec<String> {
            Vec::new()
        }
        pub fn to_source_folder(&self, _root_name: &str) -> Result<SourceFolder> {
            Err(unsupported())
        }
        pub fn to_source_folder_prefix(
            &self,
            _root_name: &str,
            _prefix: &str,
        ) -> Result<SourceFolder> {
            Err(unsupported())
        }
    }

    fn unsupported() -> ImportError {
        ImportError::Unsupported("compiled without zip support".into())
    }

    /// Build a [`SourceFile`] from known bytes with explicit times.
    pub fn write_zip(_entries: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
        Err(unsupported())
    }

    /// Times type re-export to keep signatures symmetric.
    pub type ZipFileTimes = FileTimes;
}
#[cfg(not(feature = "zip"))]
pub use stub_impl::*;

/// A [`SourceFile`] built from known bytes with explicit times (helper for
/// importers synthesizing files, e.g. extracted media).
pub fn file_from_bytes(
    fullpath: &str,
    bytes: Vec<u8>,
    times: crate::time::FileTimes,
) -> crate::model::SourceFile {
    crate::model::SourceFile::with_times(
        fullpath,
        std::sync::Arc::new(crate::model::MemoryLoader::new(bytes)),
        times,
    )
}

/// Normalize a zip entry path: backslashes to slashes, drop empty and `.`
/// components (so `./a`, `/a`, `a//b`, `a/./b` all name the same entry).
/// `..` is kept so callers can see and reject it.
pub fn normalize_entry_name(name: &str) -> String {
    let name = name.replace('\\', "/");
    name.split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(all(test, feature = "zip"))]
#[path = "zipio_stream_tests.rs"]
mod stream_tests;
