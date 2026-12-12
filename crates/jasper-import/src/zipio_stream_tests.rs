//! On-disk zips are opened as a stream, not read whole, so an export past
//! the in-memory source cap (`MAX_SOURCE_FILE_BYTES`) still imports.

use crate::error::{ImportError, Result};
use crate::model::{ReadSeek, SourceFile, SourceLoader, MAX_SOURCE_FILE_BYTES};
use crate::zipio::{write_zip, ZipSource};
use std::path::PathBuf;
use std::sync::Arc;

fn sample_zip() -> Vec<u8> {
    write_zip(&[
        ("a.md".to_string(), b"alpha".to_vec()),
        ("sub/b.md".to_string(), b"beta".to_vec()),
    ])
    .unwrap()
}

/// A fresh directory per call. Parallel tests can read the same clock
/// tick, so a counter keeps the names apart.
fn temp_dir() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "jasper-import-zipstream-{}-{n}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    dir
}

/// A loader that can only stream: a whole read fails, as it would for a
/// file past the in-memory cap.
struct StreamOnly(Vec<u8>);

impl SourceLoader for StreamOnly {
    fn read(&self) -> Result<Vec<u8>> {
        Err(ImportError::invalid_data("whole read attempted"))
    }
    fn open_seekable(&self) -> Option<Result<Box<dyn ReadSeek>>> {
        Some(Ok(Box::new(std::io::Cursor::new(self.0.clone()))))
    }
}

#[test]
fn a_streamable_source_is_never_read_whole() {
    let file = SourceFile::new("Export.zip", Arc::new(StreamOnly(sample_zip())));
    let zip = ZipSource::from_source(&file).expect("opened from the stream");
    assert_eq!(zip.read_entry("sub/b.md").unwrap(), b"beta");
    let folder = zip.to_source_folder("Export.zip").unwrap();
    let texts: Vec<String> = folder
        .files()
        .iter()
        .map(|f| f.read_text().unwrap())
        .collect();
    assert_eq!(texts, ["alpha", "beta"]);
}

#[test]
fn an_in_memory_source_falls_back_to_its_bytes() {
    let file = SourceFile::from_bytes("Export.zip", sample_zip());
    assert!(file.open_seekable().is_none());
    let zip = ZipSource::from_source(&file).unwrap();
    assert_eq!(zip.read_entry("a.md").unwrap(), b"alpha");
}

#[test]
fn a_disk_zip_opens_through_a_handle() {
    let dir = temp_dir();
    let path = dir.join("Export.zip");
    std::fs::write(&path, sample_zip()).unwrap();
    let file = SourceFile::on_disk(&path).unwrap();
    assert!(file.open_seekable().is_some(), "disk files stream");
    let zip = ZipSource::from_source(&file).unwrap();
    assert_eq!(zip.read_entry("a.md").unwrap(), b"alpha");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_directory_named_like_a_zip_is_refused() {
    let dir = temp_dir();
    let fake = dir.join("Export.zip");
    std::fs::create_dir(&fake).unwrap();
    let file = SourceFile::on_disk(&fake).unwrap();
    let Err(err) = ZipSource::from_source(&file) else {
        panic!("a directory must be refused");
    };
    assert!(err.to_string().contains("not a regular file"), "{err}");
    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(unix)]
#[test]
fn a_fifo_named_like_a_zip_is_refused_without_blocking() {
    let dir = temp_dir();
    let fifo = dir.join("Export.zip");
    let status = std::process::Command::new("mkfifo").arg(&fifo).status();
    if !matches!(status, Ok(s) if s.success()) {
        return; // mkfifo unavailable on this host
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let p = fifo.clone();
    std::thread::spawn(move || {
        let _ = tx.send(SourceFile::on_disk(&p).map(|f| ZipSource::from_source(&f).is_err()));
    });
    let refused = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("opening a FIFO must not block");
    assert!(refused.unwrap(), "FIFO must be refused");
    std::fs::remove_dir_all(&dir).ok();
}

/// A file past the 4 GiB in-memory cap: a sparse prefix (no disk blocks on
/// APFS/ext4/tmpfs) followed by a real zip. Zip readers locate the archive
/// from its end, the way self-extracting archives work. Before streaming,
/// `read_bytes` refused this file outright.
#[cfg(unix)]
#[test]
fn a_zip_past_the_in_memory_cap_imports() {
    use std::io::{Seek, SeekFrom, Write};
    let dir = temp_dir();
    let path = dir.join("Huge.zip");
    let mut out = std::fs::File::create(&path).unwrap();
    let prefix = MAX_SOURCE_FILE_BYTES + (1 << 20);
    out.seek(SeekFrom::Start(prefix)).unwrap();
    out.write_all(&sample_zip()).unwrap();
    drop(out);

    let file = SourceFile::on_disk(&path).unwrap();
    let whole = file.read_bytes().expect_err("whole read is capped");
    assert!(whole.to_string().contains("limit"), "{whole}");
    let zip = ZipSource::from_source(&file).expect("streamed open");
    assert_eq!(zip.read_entry("sub/b.md").unwrap(), b"beta");
    std::fs::remove_dir_all(&dir).ok();
}
