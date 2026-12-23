//! What one sync cycle carries while it runs, and the steps around the
//! per-path actions (which live in [`super::actions`]): joining the remote,
//! repairing an interrupted publish, ordering the actions and publishing.

use std::collections::{BTreeMap, BTreeSet};

use super::engine::CycleReport;
use super::io::{IoError, LocalStat, VaultIo};
use super::keys::{path_key, shard_of};
use super::object::{split, VersionHeader};
use super::plan::{Action, Local, Plan, Planned};
use super::remote::{RemoteEntry, RemoteView};
use super::state::{log_detail, BaseEntry, Origin, RemoteConfig, SyncSettings, SyncState};
use super::store::{ObjectStore, StoreError};
use super::tables::{self, DeviceIndex, Table, TableEntry};
use super::ulid;

const APP: &str = concat!("Jasper ", env!("CARGO_PKG_VERSION"));

/// Base entries that only become true once their table shard is on the
/// remote, keyed by shard.
pub type Pending = BTreeMap<String, Vec<(String, BaseEntry)>>;

pub struct Cycle<'a> {
    pub settings: &'a SyncSettings,
    pub state: &'a mut SyncState,
    pub io: &'a dyn VaultIo,
    pub store: &'a dyn ObjectStore,
    pub now_ms: u64,
    pub report: CycleReport,
    /// Table shards whose content changed and that must reach the remote.
    pub dirty: BTreeSet<String>,
    pub pending: Pending,
    /// The other devices on the remote: where an earlier version may live.
    pub others: Vec<String>,
    /// The vault was closed under this cycle: nothing more is done.
    pub closed: bool,
}

impl<'a> Cycle<'a> {
    pub fn new(
        settings: &'a SyncSettings,
        state: &'a mut SyncState,
        io: &'a dyn VaultIo,
        store: &'a dyn ObjectStore,
        now_ms: u64,
    ) -> Self {
        Self {
            settings,
            state,
            io,
            store,
            now_ms,
            report: CycleReport::default(),
            dirty: BTreeSet::new(),
            pending: BTreeMap::new(),
            others: Vec::new(),
            closed: false,
        }
    }

    /// Make sure this device is known to the others, under its current name.
    pub fn join(&mut self, view: &RemoteView) -> Result<(), StoreError> {
        let id = &self.settings.device_id;
        let created = match view.devices.get(id) {
            Some(index) => index.created.clone(),
            None => ulid::now().map_err(|e| StoreError::Io(e.to_string()))?,
        };
        let index = DeviceIndex {
            device: self.settings.device_name.clone(),
            label: truncate_utf16(self.io.vault_label(), tables::MAX_LABEL),
            created,
            app: APP.into(),
        };
        if view.devices.get(id) != Some(&index) {
            self.store.put(
                &super::keys::device_index(id),
                &tables::encode_index(&index),
            )?;
            self.state.joined = true;
        }
        Ok(())
    }

    /// Reconcile the table this device *meant* to publish with the one the
    /// remote actually holds. They differ only after a failed write or a
    /// crash, and which one is right depends on whether the version object
    /// landed: it is written first, so its presence settles it. Returns the
    /// shards that must be written again, and folds the outcome into `view`
    /// so the plan sees the remote as it will be after this cycle.
    pub fn repair(&mut self, view: &mut RemoteView) -> Result<BTreeSet<String>, StoreError> {
        let me = self.settings.device_id.clone();
        let mut merged = view.mine.clone();
        let mut unlanded = Vec::new();
        let mut repaired = BTreeSet::new();
        for (path, entry) in std::mem::take(&mut self.state.mine) {
            match view.mine.get(&path) {
                // The remote is at least as new: it is what the others see.
                Some(remote) if remote.id >= entry.id => {}
                // Ours is newer, or the remote lost the entry.
                _ => {
                    let key = super::keys::version_key(&me, &path_key(&path), &entry.id);
                    if self.store.get(&key)?.is_some() {
                        let shard = shard_of(&path);
                        repaired.insert(shard.clone());
                        view.mine.insert(path.clone(), entry.clone());
                        let newer = view
                            .entries
                            .get(&path)
                            .is_none_or(|current| current.id < entry.id);
                        if newer {
                            view.entries.insert(
                                path.clone(),
                                RemoteEntry {
                                    id: entry.id.clone(),
                                    hash: entry.hash.clone(),
                                    mtime: entry.mtime,
                                    deleted: entry.deleted,
                                    dev: me.clone(),
                                },
                            );
                        }
                        merged.insert(path, entry);
                    } else {
                        // The upload never completed: forget the base so the
                        // file is uploaded again.
                        unlanded.push(path);
                    }
                }
            }
        }
        self.state.mine = merged;
        self.state.base.retain(|path, _| !unlanded.contains(path));
        Ok(repaired)
    }

    /// Apply a plan: everything the remote changed first, then everything
    /// this device changed.
    pub fn apply(&mut self, view: &RemoteView, plan: Plan) {
        self.report.retry_soon = plan.retry_soon;
        self.others = view.devices.keys().cloned().collect();
        self.others.retain(|id| *id != self.settings.device_id);
        // Deletions go first: on a case-insensitive file system `Note.md`
        // and `note.md` are one file, and a rename across case arrives as a
        // deletion plus a download.
        for item in plan
            .items
            .iter()
            .filter(|i| i.action == Action::DeleteLocal)
        {
            if self.closed {
                return;
            }
            if let Some(remote) = view.entries.get(&item.path) {
                self.delete_local(&item.path, remote, &item.local);
            }
        }
        for item in &plan.items {
            if matches!(item.local, Local::TooLarge { .. }) {
                self.note_once("too-large", &item.path, "");
            }
            match &item.action {
                Action::NameClash { with } => self.note_once("name-clash", &item.path, with),
                // macOS keeps a folder's custom icon in `Icon\r`. Nobody can
                // rename that one, so there is nothing to tell.
                Action::BadName if !item.path.ends_with("Icon\r") => {
                    self.note_once("bad-name", &item.path, "");
                }
                _ => {}
            }
        }
        for item in plan.items.iter().filter(|i| i.action == Action::Agree) {
            if self.closed {
                return;
            }
            if let Some(remote) = view.entries.get(&item.path) {
                self.agree_as_is(&item.path, remote, &item.local);
            }
        }
        for item in plan.items.iter().filter(|i| i.action == Action::Download) {
            if self.closed {
                return;
            }
            if let Some(remote) = view.entries.get(&item.path) {
                self.download(&item.path, remote, &item.local);
            }
        }
        let both = |i: &&Planned| matches!(i.action, Action::Merge { .. } | Action::BothChanged);
        for item in plan.items.iter().filter(both) {
            if self.closed {
                return;
            }
            let (Some(remote), Some(scanned)) = (
                view.entries.get(&item.path),
                self.scanned(&item.path, &item.local),
            ) else {
                continue;
            };
            // The version both sides started from, when there is one.
            let base = match &item.action {
                Action::Merge { base } => Some(base.clone()),
                _ => None,
            };
            self.both_changed(&item.path, base, remote, &scanned);
        }
        // Local changes go out one table shard at a time.
        let mut by_shard: BTreeMap<String, Vec<&Planned>> = BTreeMap::new();
        for item in plan
            .items
            .iter()
            .filter(|i| matches!(i.action, Action::Upload { .. } | Action::Tombstone { .. }))
        {
            by_shard.entry(shard_of(&item.path)).or_default().push(item);
        }
        for (shard, items) in by_shard {
            if self.closed {
                return;
            }
            for item in items {
                if self.closed {
                    break;
                }
                match &item.action {
                    Action::Upload { prev, prev_path } => self.upload(
                        &item.path,
                        prev.as_deref(),
                        prev_path.as_deref(),
                        &item.local,
                    ),
                    Action::Tombstone { prev } => self.tombstone_if_gone(&item.path, prev),
                    _ => {}
                }
            }
            self.publish(&shard);
        }
        // Shards changed only by a merge, a kept local file, a rename, or a
        // repair at the start of the cycle.
        let shards: BTreeSet<String> = self
            .pending
            .keys()
            .cloned()
            .chain(self.dirty.iter().cloned())
            .collect();
        for shard in shards {
            if self.closed {
                return;
            }
            self.publish(&shard);
        }
    }

    /// Write a dirty shard, then let its base entries become true. If the
    /// write fails they stay as they were, so the next cycle tries again.
    pub fn publish(&mut self, shard: &str) {
        if self.dirty.remove(shard) {
            let table: Table = self
                .state
                .mine
                .iter()
                .filter(|(path, _)| shard_of(path) == shard)
                .map(|(path, entry)| (path.clone(), entry.clone()))
                .collect();
            let key = super::keys::table_key(&self.settings.device_id, shard);
            if let Err(e) = self.store.put(&key, &tables::encode_table(&table)) {
                self.dirty.insert(shard.to_owned());
                self.report.failed += self.pending.remove(shard).map_or(0, |p| p.len() as u32);
                self.state
                    .log(self.now_ms, "publish-failed", None, Some(e.to_string()));
                return;
            }
        }
        if let Some(entries) = self.pending.remove(shard) {
            for (path, entry) in entries {
                self.state.base.insert(path, entry);
            }
        }
    }

    pub fn finish(&mut self) {
        self.state.last_sync_ms = self.now_ms;
        self.state.approved = None;
        for (code, count) in [
            ("downloaded", self.report.downloaded),
            ("uploaded", self.report.uploaded),
            ("deleted", self.report.deleted),
            ("merged", self.report.merged),
        ] {
            if count > 0 {
                self.state.log_count(self.now_ms, code, count as usize);
            }
        }
    }

    // ── pieces shared by the actions ──────────────────────────────────

    /// Write one version object under this device's storage. Returns its id.
    pub fn put_object(&mut self, header: VersionHeader, bytes: &[u8]) -> Result<String, String> {
        let id = ulid::now().map_err(|e| e.to_string())?;
        let key = super::keys::version_key(&self.settings.device_id, &path_key(&header.path), &id);
        self.store
            .put(&key, &super::object::encode(&header, bytes))
            .map_err(|e| e.to_string())?;
        Ok(id)
    }

    /// Record a version as this device's newest for the path and queue the
    /// base entry for when the table shard has been published.
    pub fn become_current(
        &mut self,
        path: &str,
        version: TableEntry,
        local: Option<&LocalStat>,
        origin: Option<Origin>,
    ) {
        let base = BaseEntry {
            id: version.id.clone(),
            hash: version.hash.clone(),
            mtime: version.mtime,
            deleted: version.deleted,
            dev: self.settings.device_id.clone(),
            lsize: local.map_or(u64::MAX, |s| s.size),
            lmtime: local.map_or(0, |s| s.mtime_ms),
            synced_ms: self.now_ms,
            origin,
        };
        let shard = shard_of(path);
        self.state.mine.insert(path.to_owned(), version);
        self.dirty.insert(shard.clone());
        self.pending
            .entry(shard)
            .or_default()
            .push((path.to_owned(), base));
    }

    /// The remote state of a path as this device now agrees to it.
    pub fn agree(&mut self, path: &str, remote: &RemoteEntry, local: Option<&LocalStat>) {
        self.report.agreed += 1;
        self.state.base.insert(
            path.to_owned(),
            BaseEntry {
                id: remote.id.clone(),
                hash: remote.hash.clone(),
                mtime: remote.mtime,
                deleted: remote.deleted,
                dev: remote.dev.clone(),
                // A missing file could reappear with any size or time.
                lsize: local.map_or(u64::MAX, |s| s.size),
                lmtime: local.map_or(0, |s| s.mtime_ms),
                synced_ms: self.now_ms,
                origin: None,
            },
        );
    }

    /// A remote version's content, checked against the table entry that
    /// names it: same path, same hash, same deleted flag.
    pub fn fetch(
        &mut self,
        path: &str,
        remote: &RemoteEntry,
    ) -> Result<(VersionHeader, Vec<u8>), String> {
        let key = super::keys::version_key(&remote.dev, &path_key(path), &remote.id);
        let fetched = self
            .store
            .get(&key)
            .map_err(|e| e.to_string())?
            .ok_or("the version is missing from the remote")?;
        let (header, content) = split(&fetched.bytes).map_err(|e| e.to_string())?;
        if header.path != path || header.deleted != remote.deleted || header.hash != remote.hash {
            return Err("the version does not match its table entry".into());
        }
        Ok((header, content.to_vec()))
    }

    /// The content of the version two sides of a conflict both started from.
    /// `None` when there is none to be had, now or later: it was cleaned up,
    /// it is damaged, or it is above every limit. An error is one that may
    /// not be there next time.
    pub fn fetch_base(&self, path: &str, base: &Origin) -> Result<Option<Vec<u8>>, String> {
        let key = super::keys::version_key(&base.dev, &path_key(path), &base.id);
        let fetched = match self.store.get(&key) {
            Ok(fetched) => fetched,
            Err(StoreError::TooLarge | StoreError::InvalidKey(_)) => None,
            Err(e) => return Err(e.to_string()),
        };
        Ok(fetched.and_then(|fetched| {
            let (header, content) = split(&fetched.bytes).ok()?;
            let right = header.path == path && !header.deleted && header.hash == base.hash;
            right.then(|| content.to_vec())
        }))
    }

    /// The local file, or `None` (with a log line) when it cannot be used.
    pub fn local_bytes(&mut self, path: &str) -> Option<Vec<u8>> {
        match self.io.read(path, self.settings.max_file_bytes()) {
            Ok(bytes) => Some(bytes),
            Err(IoError::TooLarge) => {
                self.note_once("too-large", path, "");
                None
            }
            // Gone: the next cycle records the deletion.
            Err(IoError::NotFound) => {
                self.report.retry_soon = true;
                None
            }
            Err(IoError::Io(e)) => {
                self.fail(path, "read-failed", e);
                None
            }
        }
    }

    /// The file as the scan saw it: what an action was decided on, and so
    /// what must still be there when it is carried out.
    pub fn scanned(&self, path: &str, local: &Local) -> Option<LocalStat> {
        match local {
            Local::Changed { stat, .. } => Some(stat.clone()),
            // Unchanged means the scan matched the base.
            Local::Unchanged => self.state.base.get(path).map(|base| LocalStat {
                rel: path.to_owned(),
                size: base.lsize,
                mtime_ms: base.lmtime,
            }),
            _ => None,
        }
    }

    /// [`Cycle::local_bytes`], if the file is still the one the scan saw.
    /// Compared after the read, so a save landing during it is noticed too:
    /// otherwise older bytes would be recorded under the newer file's size
    /// and time, and the save would count as synced.
    pub fn scanned_bytes(&mut self, path: &str, scanned: &LocalStat) -> Option<Vec<u8>> {
        let bytes = self.local_bytes(path)?;
        self.still(path, scanned).then_some(bytes)
    }

    /// Whether the file is still the one the scan saw. When it is not, the
    /// path is left to the next cycle.
    pub fn still(&mut self, path: &str, scanned: &LocalStat) -> bool {
        match self.io.stat(path) {
            Ok(Some(stat)) if stat == *scanned => return true,
            Ok(_) => self.report.retry_soon = true,
            Err(e) => self.fail(path, "read-failed", e),
        }
        false
    }

    /// Publish a deletion, unless the file is there again. A move that was
    /// undone, or an editor that saves by deleting and creating, brings it
    /// back while a long cycle runs, and the deletion would travel.
    fn tombstone_if_gone(&mut self, path: &str, prev: &str) {
        match self.io.listed(path) {
            Ok(true) => self.report.retry_soon = true,
            Ok(false) => self.tombstone(path, prev),
            Err(e) => self.fail(path, "read-failed", e),
        }
    }

    /// Whether the remote keeps a readable copy of the vault at real paths.
    pub fn mirror(&self) -> bool {
        matches!(self.settings.remote, RemoteConfig::Git { mirror: true, .. })
    }

    pub fn mirror_put(&mut self, path: &str, bytes: &[u8]) {
        if self.mirror() {
            if let Err(e) = self.store.put(path, bytes) {
                self.fail(path, "mirror-failed", e.to_string());
            }
        }
    }

    pub fn mirror_delete(&mut self, path: &str) {
        if self.mirror() {
            if let Err(e) = self.store.delete(path) {
                self.fail(path, "mirror-failed", e.to_string());
            }
        }
    }

    pub fn fail(&mut self, path: &str, code: &str, detail: impl Into<String>) {
        let detail = detail.into();
        // Not a failure of the file: the vault went away under the cycle,
        // which ends here. What was done so far stands.
        if detail == super::io::CLOSED {
            self.closed = true;
            return;
        }
        // Nor is this: the user was faster, and the next cycle looks again.
        if detail == super::io::MOVED {
            self.report.retry_soon = true;
            return;
        }
        self.report.failed += 1;
        self.state.log(self.now_ms, code, Some(path), Some(detail));
    }

    pub fn note(&mut self, code: &str, path: &str, detail: Option<String>) {
        self.state.log(self.now_ms, code, Some(path), detail);
    }

    /// A note that would repeat every cycle until the user acts: logged once
    /// while it is still in the log.
    pub fn note_once(&mut self, code: &str, path: &str, detail: &str) {
        let detail = &log_detail(detail);
        let seen = self.state.log.iter().any(|e| {
            e.code == code && e.path.as_deref() == Some(path) && e.detail.as_ref() == Some(detail)
        });
        if !seen {
            self.note(code, path, Some(detail.to_owned()));
        }
    }
}

/// Cut a string to at most `max` UTF-16 units without splitting a character.
/// The device index is validated in those units, so a label at the limit
/// must be measured the same way.
fn truncate_utf16(s: String, max: usize) -> String {
    let mut units = 0;
    s.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= max
        })
        .collect()
}
