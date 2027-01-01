//! Read and parse files for the index without the cache, so a build can do that
//! work on several threads and take the cache lock only to store the results.

use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::types::{FileMeta, FileMetadata, MetadataCache};
use crate::fsio::VaultError;
use crate::metadata::parser::{hex_encode, parse_canvas, parse_one};

/// An accidental 8 GB file in the vault must not take the app down.
const MAX_METADATA_FILE_SIZE: u64 = 10 * 1024 * 1024;
/// A few threads are enough to keep the disk and the page cache busy.
const MAX_WORKERS: usize = 8;
/// Below this many files per thread, starting the thread costs more than it saves.
const MIN_FILES_PER_WORKER: usize = 16;

/// What the index learned about one file on disk.
pub(crate) enum Scanned {
    /// No such file (any more).
    Gone,
    /// Same size and time as the caller already knows.
    Unchanged,
    TooLarge,
    Parsed(FileMeta, Box<FileMetadata>),
}

/// Size and times of a regular file, `None` when there is none.
fn stat(abs: &Path) -> Result<Option<FileMeta>, VaultError> {
    let fs_meta = match std::fs::metadata(abs) {
        Ok(m) if m.is_file() => m,
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(VaultError::Io(e.to_string())),
    };
    let ms = |t: std::io::Result<std::time::SystemTime>| {
        t.ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
    };
    let mtime = ms(fs_meta.modified()).unwrap_or(0);
    Ok(Some(FileMeta {
        mtime,
        ctime: ms(fs_meta.created()).unwrap_or(mtime),
        size: fs_meta.len(),
        hash: String::new(),
    }))
}

fn same_stat(a: &FileMeta, b: &FileMeta) -> bool {
    a.mtime == b.mtime && a.size == b.size
}

/// Read, fingerprint and parse one file.
///
/// Stat first so an unchanged file (`known`) short-circuits before the far more
/// expensive read, hash and parse. `mtime` and `size` are the standard cheap
/// change fingerprint; a collision needs a same-size edit within one mtime tick,
/// which our own writes never produce.
pub(super) fn scan_file(
    root: &Path,
    rel: &str,
    known: Option<&FileMeta>,
) -> Result<Scanned, VaultError> {
    let abs = crate::security::resolve_in_vault(root, rel)?;
    let Some(mut meta) = stat(&abs)? else {
        return Ok(Scanned::Gone);
    };
    if known.is_some_and(|k| same_stat(k, &meta)) {
        return Ok(Scanned::Unchanged);
    }
    if meta.size > MAX_METADATA_FILE_SIZE {
        return Ok(Scanned::TooLarge);
    }
    let content = match jasper_core::vault_io::read_regular_string_capped(
        &abs,
        MAX_METADATA_FILE_SIZE,
        "metadata",
    ) {
        Ok(c) => c,
        Err(VaultError::NotFound) | Err(VaultError::InvalidPath(_)) => return Ok(Scanned::Gone),
        Err(e) => return Err(e),
    };
    meta.hash = hex_encode(&Sha256::digest(content.as_bytes()));
    let parsed = if rel.to_ascii_lowercase().ends_with(".canvas") {
        parse_canvas(&content)
    } else {
        parse_one(&content)
    };
    Ok(Scanned::Parsed(meta, Box::new(parsed)))
}

/// [`scan_file`] for many files on a few threads; results in the order of `rels`.
/// A file that makes the parser panic is an error of that file alone.
pub(crate) fn scan_files(root: &Path, rels: &[String]) -> Vec<Result<Scanned, VaultError>> {
    let scan = |rel: &String| {
        std::panic::catch_unwind(|| scan_file(root, rel, None))
            .unwrap_or_else(|_| Err(VaultError::Io(format!("the parser panicked on {rel}"))))
    };
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_WORKERS)
        .min(rels.len() / MIN_FILES_PER_WORKER);
    if workers < 2 {
        return rels.iter().map(scan).collect();
    }
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        while let Some((at, rel)) = {
            let at = next.fetch_add(1, Ordering::Relaxed);
            rels.get(at).map(|rel| (at, rel))
        } {
            done.push((at, scan(rel)));
        }
        done
    };
    let mut all: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..workers).map(|_| scope.spawn(work)).collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    });
    all.sort_by_key(|(at, _)| *at);
    all.into_iter().map(|(_, scanned)| scanned).collect()
}

impl MetadataCache {
    /// Store what a scan found. Returns `true` when the cache changed.
    pub(super) fn store(&mut self, rel: &str, scanned: Scanned) -> bool {
        match scanned {
            Scanned::Gone => self.files.remove(rel).is_some(),
            Scanned::Unchanged | Scanned::TooLarge => false,
            Scanned::Parsed(meta, parsed) => {
                self.meta.insert(meta.hash.clone(), *parsed);
                self.files.insert(rel.to_owned(), meta);
                true
            }
        }
    }

    /// Store a scan that ran without the cache lock. The file may have been saved,
    /// renamed or deleted since, and the cache may know: then it is read again, so
    /// older text never replaces newer.
    pub(crate) fn store_if_current(
        &mut self,
        root: &Path,
        rel: &str,
        scanned: Scanned,
    ) -> Result<bool, VaultError> {
        if let Scanned::Parsed(meta, _) = &scanned {
            let on_disk = stat(&crate::security::resolve_in_vault(root, rel)?)?;
            if on_disk.is_some_and(|now| same_stat(&now, meta)) {
                return Ok(self.store(rel, scanned));
            }
        }
        self.index_path_no_recompute(root, rel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A build read `old` and is about to store it when something else happens.
    fn store_after(between: impl FnOnce(&Path, &mut MetadataCache)) -> MetadataCache {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("a.md"), "[[Old]]").unwrap();
        let rels = ["a.md".to_owned()];
        let scanned = scan_files(&root, &rels).remove(0).unwrap();
        let mut cache = MetadataCache::default();
        between(&root, &mut cache);
        let _ = cache.store_if_current(&root, "a.md", scanned);
        cache.recompute_links();
        cache
    }

    fn links(cache: &MetadataCache) -> Vec<&str> {
        let of = |f: &FileMeta| cache.meta[&f.hash].links.iter().map(|l| l.link.as_str());
        cache.files.values().flat_map(of).collect()
    }

    #[test]
    fn a_scan_is_stored_when_nothing_changed() {
        assert_eq!(links(&store_after(|_, _| {})), ["Old"]);
    }

    #[test]
    fn a_save_during_the_build_wins() {
        let save = |root: &Path| std::fs::write(root.join("a.md"), "[[Newer]]").unwrap();
        let indexed = store_after(|root, cache| {
            save(root);
            cache.index_path(root, "a.md").unwrap();
        });
        assert_eq!(links(&indexed), ["Newer"]);
        // Saved, but the save has not reached the cache yet.
        assert_eq!(links(&store_after(|root, _| save(root))), ["Newer"]);
    }

    #[test]
    fn a_note_deleted_during_the_build_stays_out() {
        let cache = store_after(|root, _| std::fs::remove_file(root.join("a.md")).unwrap());
        assert!(cache.files.is_empty());
    }

    #[test]
    fn scans_keep_the_order_of_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let rels: Vec<String> = (0..300).map(|i| format!("{i}.md")).collect();
        for rel in &rels {
            std::fs::write(root.join(rel), format!("[[to {rel}]]")).unwrap();
        }
        for (rel, scanned) in rels.iter().zip(scan_files(&root, &rels)) {
            let Ok(Scanned::Parsed(_, parsed)) = scanned else {
                panic!("{rel}");
            };
            assert_eq!(parsed.links[0].link, format!("to {rel}"));
        }
    }
}
