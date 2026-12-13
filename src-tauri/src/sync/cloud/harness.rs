//! Devices sharing one in-memory remote, with clocks the test moves. Every
//! rule of the engine is asserted on the files each device ends up with.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::UNIX_EPOCH;

use super::engine::{run_cycle, CycleReport, Outcome};
use super::io::direct::DirectIo;
use super::io::VaultIo;
use super::keys::{path_key, versions_prefix};
pub use super::mem::MemStore;
use super::object::{split, VersionHeader};
pub use super::remote::{RemoteCache, RemoteView};
use super::state::{RemoteConfig, SyncSettings, SyncState};
pub use super::store::ObjectStore;

/// One poll between cycles, so nothing is in flux or throttled by accident.
pub const POLL: u64 = 30_000;

static DEVICES: AtomicU32 = AtomicU32::new(1);

pub struct Device {
    pub io: DirectIo,
    pub settings: SyncSettings,
    pub state: SyncState,
    pub cache: RemoteCache,
    pub now: u64,
    _dir: tempfile::TempDir,
}

impl Device {
    pub fn new(name: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let remote = RemoteConfig::WebDav {
            url: "http://127.0.0.1:8080/dav".into(),
            username: String::new(),
        };
        let mut settings = SyncSettings::new(remote).unwrap();
        settings.device_id = format!("{:016x}", DEVICES.fetch_add(1, Ordering::Relaxed));
        settings.device_name = name.to_owned();
        Self {
            io: DirectIo::new(dir.path(), name),
            settings,
            state: SyncState::default(),
            cache: RemoteCache::default(),
            now: 1_700_000_000_000,
            _dir: dir,
        }
    }

    /// Write a file as of now, then leave it alone for a poll.
    pub fn write(&mut self, rel: &str, text: &str) {
        self.write_bytes(rel, text.as_bytes());
    }

    pub fn write_bytes(&mut self, rel: &str, bytes: &[u8]) {
        self.now += POLL;
        self.io.write(rel, bytes, Some(self.now)).unwrap();
    }

    /// Rewrite a file at the current instant, as an editor save does.
    pub fn edit(&mut self, rel: &str, text: &str) {
        self.io.write(rel, text.as_bytes(), Some(self.now)).unwrap();
    }

    pub fn remove(&mut self, rel: &str) {
        self.now += POLL;
        self.io.delete(rel).unwrap();
    }

    pub fn advance(&mut self, ms: u64) {
        self.now += ms;
    }

    pub fn sync(&mut self, store: &dyn ObjectStore) -> Outcome {
        self.advance(POLL);
        self.sync_now(store, false)
    }

    /// A cycle at the current instant.
    pub fn sync_now(&mut self, store: &dyn ObjectStore, forced: bool) -> Outcome {
        run_cycle(
            &mut self.settings,
            &mut self.state,
            &self.io,
            store,
            &mut self.cache,
            self.now,
            forced,
        )
    }

    /// Write, upload, and make sure `other` has it before the test proper.
    pub fn seed(&mut self, other: &mut Device, store: &dyn ObjectStore, rel: &str, text: &str) {
        self.write(rel, text);
        self.sync(store);
        other.sync(store);
    }

    pub fn text(&self, rel: &str) -> String {
        std::fs::read_to_string(self.io.root.join(rel)).unwrap()
    }

    pub fn exists(&self, rel: &str) -> bool {
        self.io.root.join(rel).exists()
    }

    pub fn mtime(&self, rel: &str) -> u64 {
        let time = std::fs::metadata(self.io.root.join(rel))
            .unwrap()
            .modified()
            .unwrap();
        u64::try_from(time.duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap()
    }

    pub fn codes(&self) -> Vec<String> {
        self.state
            .log
            .iter()
            .map(|entry| entry.code.clone())
            .collect()
    }
}

pub fn ran(outcome: Outcome) -> CycleReport {
    match outcome {
        Outcome::Ran(report) => report,
        other => panic!("expected a completed cycle, got {other:?}"),
    }
}

/// The cycle ran and found nothing to do anywhere.
/// The first rules of sync, run over whatever backend is being tested: an
/// edit travels to the other device, a deletion travels back, both settle.
pub fn round_trip(
    a: &mut Device,
    a_store: &dyn ObjectStore,
    b: &mut Device,
    b_store: &dyn ObjectStore,
) {
    const NOTE: &str = "notes/a.md";
    a.write(NOTE, "first line\n");
    let written_at = a.now;
    assert_eq!(ran(a.sync(a_store)).uploaded, 1);
    assert!(!b.exists(NOTE));
    assert_eq!(ran(b.sync(b_store)).downloaded, 1);
    assert_eq!(b.text(NOTE), "first line\n");
    assert_eq!(b.mtime(NOTE), written_at);
    b.write("notes/from-the-phone.md", "hello\n");
    assert_eq!(ran(b.sync(b_store)).uploaded, 1);
    assert_eq!(ran(a.sync(a_store)).downloaded, 1);
    assert_eq!(a.text("notes/from-the-phone.md"), "hello\n");
    a.remove(NOTE);
    assert_eq!(ran(a.sync(a_store)).deleted, 1);
    assert_eq!(ran(b.sync(b_store)).deleted, 1);
    assert!(!b.exists(NOTE));
    idle(a.sync(a_store));
    idle(b.sync(b_store));
    let view = snapshot(a_store);
    assert!(view.entries[NOTE].deleted);
    assert_eq!(view.devices.len(), 2);
    // Version history reads back over the same backend.
    let devices: Vec<String> = view.devices.keys().cloned().collect();
    let page = super::history::list(a_store, &devices, NOTE, None, 10).unwrap();
    assert_eq!(page.versions.len(), 2, "one version and its deletion");
    assert!(page.versions[0].deleted && !page.versions[1].deleted);
}

pub fn idle(outcome: Outcome) {
    let report = ran(outcome.clone());
    assert_eq!((report.changes(), report.failed), (0, 0), "{outcome:?}");
}

/// A second remote that split off from `store` at one instant. A device
/// syncing against it does not see what another device uploads in the
/// meantime, which is what two devices changing a file at the same moment
/// really looks like. [`Forked::merge`] then brings back only what was
/// written to the fork after the split.
pub struct Forked {
    pub side: MemStore,
    at_split: std::collections::BTreeMap<String, Vec<u8>>,
}

impl Forked {
    pub fn new(store: &MemStore) -> Self {
        let side = MemStore::tagged("fork-");
        let mut at_split = std::collections::BTreeMap::new();
        for key in store.keys() {
            let bytes = store.get(&key).unwrap().unwrap().bytes;
            side.put(&key, &bytes).unwrap();
            at_split.insert(key, bytes);
        }
        Self { side, at_split }
    }

    pub fn merge(self, store: &dyn ObjectStore) {
        for key in self.side.keys() {
            let bytes = self.side.get(&key).unwrap().unwrap().bytes;
            if self.at_split.get(&key) != Some(&bytes) {
                store.put(&key, &bytes).unwrap();
            }
        }
    }
}

/// Every version object one device holds for a path, oldest first.
pub fn versions(
    store: &dyn ObjectStore,
    device_id: &str,
    path: &str,
) -> Vec<(String, VersionHeader, Vec<u8>)> {
    let mut infos = store
        .list(&versions_prefix(device_id, &path_key(path)))
        .unwrap();
    infos.sort_by(|a, b| a.key.cmp(&b.key));
    infos
        .into_iter()
        .map(|info| {
            let bytes = store.get(&info.key).unwrap().unwrap().bytes;
            let id = info.key.rsplit('/').next().unwrap().to_owned();
            let (header, content) = split(&bytes).unwrap();
            (id, header, content.to_vec())
        })
        .collect()
}

/// The remote as a device with no memory of it would see it.
pub fn snapshot(store: &dyn ObjectStore) -> RemoteView {
    super::remote::load(store, &mut RemoteCache::default(), "0000000000000000").unwrap()
}

/// The one file in a folder, by file name prefix.
pub fn find(dir: &std::path::Path, starts_with: &str) -> String {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .find(|name| name.starts_with(starts_with))
        .unwrap_or_else(|| panic!("no file starting with {starts_with:?} in {}", dir.display()))
}
