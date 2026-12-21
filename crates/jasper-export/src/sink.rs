//! Destination sinks for exported files (folder, single file, zip, memory).

use crate::error::{ExportError, Result};
use jasper_core::security::validate_vault_rel_path;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_tmp_path(parent: &Path) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(
        ".jasper-exp-{}-{}-{}.tmp",
        std::process::id(),
        nanos,
        seq
    ))
}

/// Abstract destination writer for multi-file export formats.
pub trait ExportSink: Send + Sync {
    fn create_dir(&self, rel_path: &str) -> Result<()>;
    fn write_file(&self, rel_path: &str, bytes: &[u8]) -> Result<()>;
    fn finish(&self) -> Result<()> {
        Ok(())
    }
}

fn validate_no_symlinks_below(root: &Path, rel_path: &str) -> Result<PathBuf> {
    validate_vault_rel_path(rel_path)?;
    let mut cur = root.to_path_buf();
    let mut missing = false;
    for seg in rel_path.split('/') {
        cur.push(seg);
        if !missing {
            match cur.symlink_metadata() {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(ExportError::InvalidPath(format!(
                        "refusing to follow symlink at export destination: {rel_path:?}"
                    )));
                }
                Ok(_) => {}
                Err(_) => missing = true,
            }
        }
    }
    Ok(cur)
}

/// Write a single output file safely via a sibling temp file + atomic rename.
pub struct SingleFileSink;

impl SingleFileSink {
    pub fn write(dest_path: &Path, bytes: &[u8]) -> Result<()> {
        if let Ok(meta) = dest_path.symlink_metadata() {
            if meta.file_type().is_symlink() {
                return Err(ExportError::InvalidPath(
                    "refusing to overwrite symlink at export destination".into(),
                ));
            }
        }
        let parent = dest_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)?;
        let tmp = unique_tmp_path(parent);
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        if let Err(err) = f.write_all(bytes).and_then(|_| f.sync_all()) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
        drop(f);
        std::fs::rename(&tmp, dest_path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
        Ok(())
    }
}

/// Directory-rooted [`ExportSink`] validating every relative path and refusing symlinks.
pub struct FsExportSink {
    root: PathBuf,
}

impl FsExportSink {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        if let Ok(meta) = root.symlink_metadata() {
            if meta.file_type().is_symlink() {
                return Err(ExportError::InvalidPath(
                    "refusing to write into symlink destination folder".into(),
                ));
            }
        }
        std::fs::create_dir_all(&root)?;
        Ok(Self { root })
    }
}

impl ExportSink for FsExportSink {
    fn create_dir(&self, rel_path: &str) -> Result<()> {
        if rel_path.is_empty() {
            return Ok(());
        }
        let target = validate_no_symlinks_below(&self.root, rel_path)?;
        std::fs::create_dir_all(target)?;
        Ok(())
    }

    fn write_file(&self, rel_path: &str, bytes: &[u8]) -> Result<()> {
        let target = validate_no_symlinks_below(&self.root, rel_path)?;
        SingleFileSink::write(&target, bytes)
    }
}

/// In-memory [`ExportSink`] for tests.
#[derive(Default)]
pub struct MemoryExportSink {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl MemoryExportSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        self.files.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl ExportSink for MemoryExportSink {
    fn create_dir(&self, _rel_path: &str) -> Result<()> {
        Ok(())
    }

    fn write_file(&self, rel_path: &str, bytes: &[u8]) -> Result<()> {
        validate_vault_rel_path(rel_path)?;
        self.files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(rel_path.to_string(), bytes.to_vec());
        Ok(())
    }
}

#[cfg(feature = "zip")]
mod zip_sink {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    /// Streaming `.zip` / `.textpack` archive sink written via temp file + rename on `finish`.
    pub struct ZipExportSink {
        dest_path: PathBuf,
        tmp_path: PathBuf,
        writer: Mutex<Option<ZipWriter<std::fs::File>>>,
    }

    impl ZipExportSink {
        pub fn new(dest_path: impl Into<PathBuf>) -> Result<Self> {
            let dest_path = dest_path.into();
            if let Ok(meta) = dest_path.symlink_metadata() {
                if meta.file_type().is_symlink() {
                    return Err(ExportError::InvalidPath(
                        "refusing to overwrite symlink archive".into(),
                    ));
                }
            }
            let parent = dest_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            std::fs::create_dir_all(parent)?;
            let tmp_path = unique_tmp_path(parent);
            let file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            let writer = ZipWriter::new(file);
            Ok(Self {
                dest_path,
                tmp_path,
                writer: Mutex::new(Some(writer)),
            })
        }
    }

    impl ExportSink for ZipExportSink {
        fn create_dir(&self, _rel_path: &str) -> Result<()> {
            Ok(())
        }

        fn write_file(&self, rel_path: &str, bytes: &[u8]) -> Result<()> {
            validate_vault_rel_path(rel_path)?;
            let mut guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            let Some(zw) = guard.as_mut() else {
                return Err(ExportError::InvalidData("zip sink already finished".into()));
            };
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            zw.start_file(rel_path, opts)
                .map_err(|e| ExportError::Io(std::io::Error::other(e.to_string())))?;
            zw.write_all(bytes)?;
            Ok(())
        }

        fn finish(&self) -> Result<()> {
            let mut guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            let Some(zw) = guard.take() else {
                return Ok(());
            };
            // The writer is out of the slot, so `drop` no longer cleans up.
            zw.finish()
                .map_err(|e| std::io::Error::other(e.to_string()))
                .and_then(|file| file.sync_all())
                .and_then(|()| std::fs::rename(&self.tmp_path, &self.dest_path))
                .inspect_err(|_| {
                    let _ = std::fs::remove_file(&self.tmp_path);
                })?;
            Ok(())
        }
    }

    impl Drop for ZipExportSink {
        fn drop(&mut self) {
            if let Ok(mut guard) = self.writer.lock() {
                if guard.take().is_some() {
                    let _ = std::fs::remove_file(&self.tmp_path);
                }
            }
        }
    }
}

#[cfg(feature = "zip")]
pub use zip_sink::ZipExportSink;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fs_export_sink_creates_nested_dirs_and_handles_long_filenames() {
        let dir = tempfile::tempdir().unwrap();
        let sink = FsExportSink::new(dir.path()).unwrap();
        sink.create_dir("a/b/c").unwrap();
        assert!(dir.path().join("a/b/c").is_dir());

        let long_name = format!("{}.txt", "a".repeat(220));
        sink.write_file(&long_name, b"ok").unwrap();
        assert_eq!(std::fs::read(dir.path().join(&long_name)).unwrap(), b"ok");
    }
}
