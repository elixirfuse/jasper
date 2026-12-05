//! Zip archive helpers for container-based exports.
//!
//! Many sources ship as zip containers (enex media, Google Keep takeout,
//! TextBundle, Notion HTML export, Samsung Notes backups). [`ZipSource`]
//! adapts an archive into the same [`SourceFile`] abstraction on-disk
//! sources use, so importers never know the difference. Feature `zip`.

#[cfg(feature = "zip")]
mod full {
    use crate::error::{ImportError, Result};
    use crate::model::{SourceEntry, SourceFile, SourceFolder, SourceLoader};
    use crate::time::FileTimes;
    use std::io::Read;
    use std::sync::{Arc, Mutex};

    type SharedArchive = Arc<Mutex<zip::ZipArchive<std::io::Cursor<Vec<u8>>>>>;

    /// Loader that pulls one entry's bytes out of a shared archive on demand.
    struct ZipEntryLoader {
        archive: SharedArchive,
        name: String,
    }

    impl SourceLoader for ZipEntryLoader {
        fn read(&self) -> Result<Vec<u8>> {
            let mut archive = self
                .archive
                .lock()
                .map_err(|_| ImportError::Archive("zip archive lock poisoned".into()))?;
            let mut file = archive.by_name(&self.name).map_err(|e| {
                ImportError::Archive(format!("missing zip entry {:?}: {e}", self.name))
            })?;
            let mut out = Vec::with_capacity(file.size() as usize);
            file.read_to_end(&mut out)?;
            Ok(out)
        }
    }

    /// An opened zip archive held fully in memory; entries load lazily.
    pub struct ZipSource {
        archive: SharedArchive,
    }

    impl ZipSource {
        /// Open an archive from raw bytes.
        pub fn open(bytes: Vec<u8>) -> Result<Self> {
            let cursor = std::io::Cursor::new(bytes);
            let archive = zip::ZipArchive::new(cursor)
                .map_err(|e| ImportError::Archive(format!("could not open zip: {e}")))?;
            Ok(Self {
                archive: Arc::new(Mutex::new(archive)),
            })
        }

        /// Read one entry by its archive path (forward-slash separated).
        pub fn read_entry(&self, name: &str) -> Result<Vec<u8>> {
            ZipEntryLoader {
                archive: Arc::clone(&self.archive),
                name: name.to_string(),
            }
            .read()
        }

        /// Whether an entry path exists in the archive.
        pub fn contains(&self, name: &str) -> bool {
            self.lock().by_name(name).is_ok()
        }

        /// All file entry names, sorted and deduplicated, paths normalized.
        pub fn names(&self) -> Vec<String> {
            let mut archive = self.lock();
            let mut names: Vec<String> = (0..archive.len())
                .filter_map(|i| {
                    let f = archive.by_index(i).ok()?;
                    if f.is_dir() {
                        None
                    } else {
                        f.name()
                            .map(|n| super::normalize_entry_name(n.as_ref()))
                            .ok()
                    }
                })
                .collect();
            names.sort();
            names.dedup();
            names
        }

        /// Adapt every file entry into a [`SourceFolder`] snapshot rooted at
        /// `root_name`. Nested paths become nested folders; bytes load lazily.
        pub fn to_source_folder(&self, root_name: &str) -> Result<SourceFolder> {
            let children = build_children(&self.names(), &self.archive, root_name, "");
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
            let names: Vec<String> = self
                .names()
                .into_iter()
                .filter_map(|n| {
                    if prefix.is_empty() {
                        Some(n)
                    } else {
                        n.strip_prefix(prefix)
                            .and_then(|rest| rest.strip_prefix('/'))
                            .filter(|rest| !rest.is_empty())
                            .map(|rest| rest.to_string())
                    }
                })
                .collect();
            let archive_prefix = if prefix.is_empty() {
                String::new()
            } else {
                format!("{prefix}/")
            };
            let children = build_children(&names, &self.archive, root_name, &archive_prefix);
            Ok(SourceFolder::new(root_name, root_name, children))
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, zip::ZipArchive<std::io::Cursor<Vec<u8>>>> {
            self.archive
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }
    }

    fn build_children(
        names: &[String],
        archive: &SharedArchive,
        root_name: &str,
        archive_prefix: &str,
    ) -> Vec<SourceEntry> {
        // Direct child files, plus unique first path components that are
        // folders. `names` are paths relative to `archive_prefix`; archive
        // lookups prepend `archive_prefix`, display paths prepend `root_name`.
        let mut children: Vec<SourceEntry> = names
            .iter()
            .filter(|n| !n.contains('/'))
            .map(|n| {
                let archive_path = format!("{archive_prefix}{n}");
                SourceEntry::File(make_entry(
                    format!("{root_name}/{n}"),
                    &archive_path,
                    archive,
                ))
            })
            .collect();

        let mut folders: Vec<String> = names
            .iter()
            .filter_map(|n| n.split('/').next().map(|f| f.to_string()))
            .filter(|f| !f.is_empty())
            .collect();
        folders.sort();
        folders.dedup();

        for folder in folders {
            let child_prefix = format!("{archive_prefix}{folder}/");
            let sub_names: Vec<String> = names
                .iter()
                .filter_map(|n| n.strip_prefix(&folder).and_then(|r| r.strip_prefix('/')))
                .map(|r| r.to_string())
                .collect();
            let sub_children = build_children(
                &sub_names,
                archive,
                &format!("{root_name}/{folder}"),
                &child_prefix,
            );
            children.push(SourceEntry::Folder(crate::model::SourceFolder::new(
                folder.clone(),
                format!("{root_name}/{folder}"),
                sub_children,
            )));
        }

        children.sort_by(|a, b| a.name().cmp(b.name()));
        children
    }

    fn make_entry(display: String, archive_path: &str, archive: &SharedArchive) -> SourceFile {
        SourceFile::new(
            display,
            Arc::new(ZipEntryLoader {
                archive: Arc::clone(archive),
                name: archive_path.to_string(),
            }),
        )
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
        fn normalizes_entry_names() {
            assert_eq!(normalize_entry_name("./x/y.md"), "x/y.md");
            assert_eq!(normalize_entry_name("/top.md"), "top.md");
            assert_eq!(normalize_entry_name("a\\b.md"), "a/b.md");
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
        pub fn read_entry(&self, _name: &str) -> Result<Vec<u8>> {
            Err(unsupported())
        }
        pub fn contains(&self, _name: &str) -> bool {
            false
        }
        pub fn names(&self) -> Vec<String> {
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

/// Normalize a zip entry path: backslashes to slashes, strip `./` and
/// leading slashes.
pub fn normalize_entry_name(name: &str) -> String {
    let mut out = name.replace('\\', "/");
    while let Some(stripped) = out.strip_prefix("./") {
        out = stripped.to_string();
    }
    let out = out.trim_start_matches('/');
    out.to_string()
}
