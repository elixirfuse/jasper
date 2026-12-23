//! An in-memory [`ObjectStore`]. Test-only: it lets two engines share one
//! remote with no network, no files and no timing, so every multi-device
//! rule in the engine can be asserted deterministically.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::store::{ensure_key, ensure_prefix, Fetched, ObjectInfo, ObjectStore, StoreError};

/// Key → bytes and the revision number they were written at.
type Objects = BTreeMap<String, (Vec<u8>, u64)>;

/// Something a test makes happen once, in the middle of a cycle.
pub type Hook = Box<dyn FnOnce() + Send>;

#[derive(Clone, Default)]
pub struct MemStore {
    objects: Arc<Mutex<Objects>>,
    next_etag: Arc<AtomicU64>,
    /// Start of every revision token, so two stores never hand out the same one.
    tag: Arc<String>,
    gets: Arc<AtomicU64>,
    /// Flip on to make every `put` fail: exercises mid-cycle error paths.
    pub fail_puts: Arc<AtomicBool>,
    /// Flip on to make every `get` fail with a transport error.
    pub fail_gets: Arc<AtomicBool>,
    /// Runs when the next version object is read: after the scan, before the
    /// cycle touches the file that version belongs to.
    pub on_version: Arc<Mutex<Option<Hook>>>,
    /// Makes the n-th read of a whole version object from now fail, once.
    pub fail_version: Arc<AtomicU64>,
    /// Whole version objects read. A look at a header is not one.
    whole_versions: Arc<AtomicU64>,
}

impl MemStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// A store whose revision tokens can never equal another store's.
    pub fn tagged(tag: &str) -> Self {
        Self {
            tag: Arc::new(tag.to_owned()),
            ..Self::default()
        }
    }

    /// How many objects have been read. Lets a test prove a poll that found
    /// nothing changed downloaded nothing.
    pub fn gets(&self) -> u64 {
        self.gets.load(Ordering::Relaxed)
    }

    pub fn whole_versions(&self) -> u64 {
        self.whole_versions.load(Ordering::Relaxed)
    }

    pub fn keys(&self) -> Vec<String> {
        self.objects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect()
    }
}

impl ObjectStore for MemStore {
    fn get(&self, key: &str) -> Result<Option<Fetched>, StoreError> {
        ensure_key(key)?;
        if self.fail_gets.load(Ordering::Relaxed) {
            return Err(StoreError::Io("injected get failure".into()));
        }
        self.gets.fetch_add(1, Ordering::Relaxed);
        if key.contains("/v/") {
            let hook = self.on_version.lock().unwrap().take();
            if let Some(hook) = hook {
                hook();
            }
            self.whole_versions.fetch_add(1, Ordering::Relaxed);
            let left = self.fail_version.load(Ordering::Relaxed);
            if left > 0 {
                self.fail_version.store(left - 1, Ordering::Relaxed);
                if left == 1 {
                    return Err(StoreError::Io("injected get failure".into()));
                }
            }
        }
        let objects = self.objects.lock().unwrap_or_else(|e| e.into_inner());
        let tag = &self.tag;
        Ok(objects.get(key).map(|(bytes, etag)| Fetched {
            bytes: bytes.clone(),
            etag: Some(format!("{tag}{etag}")),
        }))
    }

    fn get_head(&self, key: &str, len: usize) -> Result<Option<Vec<u8>>, StoreError> {
        ensure_key(key)?;
        if self.fail_gets.load(Ordering::Relaxed) {
            return Err(StoreError::Io("injected get failure".into()));
        }
        self.gets.fetch_add(1, Ordering::Relaxed);
        let objects = self.objects.lock().unwrap_or_else(|e| e.into_inner());
        Ok(objects
            .get(key)
            .map(|(bytes, _)| bytes.iter().copied().take(len).collect()))
    }

    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), StoreError> {
        ensure_key(key)?;
        if self.fail_puts.load(Ordering::Relaxed) {
            return Err(StoreError::Io("injected put failure".into()));
        }
        let etag = self.next_etag.fetch_add(1, Ordering::Relaxed);
        self.objects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.to_owned(), (bytes.to_vec(), etag));
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), StoreError> {
        ensure_key(key)?;
        self.objects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        Ok(())
    }

    fn list(&self, prefix: &str) -> Result<Vec<ObjectInfo>, StoreError> {
        ensure_prefix(prefix)?;
        let objects = self.objects.lock().unwrap_or_else(|e| e.into_inner());
        let tag = &self.tag;
        Ok(objects
            .iter()
            .filter(|(key, _)| key.starts_with(prefix) && !key[prefix.len()..].contains('/'))
            .map(|(key, (bytes, etag))| ObjectInfo {
                key: key.clone(),
                size: bytes.len() as u64,
                etag: Some(format!("{tag}{etag}")),
            })
            .collect())
    }
}
