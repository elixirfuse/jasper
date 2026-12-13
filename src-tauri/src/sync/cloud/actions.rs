//! Acting on one path at a time: the half of a cycle between the plan and
//! the vault. Remote-to-local actions come first ([`Cycle::apply`] orders
//! them), then local-to-remote ones.
//!
//! One rule runs through everything here: nothing on disk is overwritten
//! before the text it displaces has been saved somewhere. It becomes a
//! version on the remote and, for Markdown, a File Recovery snapshot.

use super::cycle::Cycle;
use super::io::LocalStat;
use super::keys::{conflict_copy_path, is_markdown, local_stamp};
use super::merge::{merge_text, ConflictPolicy, MergeOutcome};
use super::object::{hash_hex, VersionHeader};
use super::plan::Local;
pub use super::plan::FLUX_WINDOW_MS;
use super::remote::RemoteEntry;
use super::state::Origin;
use super::tables::TableEntry;

fn utf8(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes).ok()
}

impl Cycle<'_> {
    // ── remote → local ────────────────────────────────────────────────

    pub fn delete_local(&mut self, path: &str, remote: &RemoteEntry) {
        // The object is fetched, not just the table entry that names it:
        // deleting a user's file deserves proof the deletion is real.
        let (header, _) = match self.fetch(path, remote) {
            Ok(fetched) => fetched,
            Err(e) => return self.fail(path, "delete-failed", e),
        };
        if self.outran(path, remote, &header) {
            // Deleted on a device that never saw this device's edit.
            return self.resurrect(path, remote);
        }
        match self.io.delete(path) {
            Ok(()) => {
                self.agree(path, remote, None);
                self.mirror_delete(path);
                self.report.deleted += 1;
                self.report.touched.push(path.to_owned());
            }
            Err(e) => self.fail(path, "delete-failed", e),
        }
    }

    pub fn download(&mut self, path: &str, remote: &RemoteEntry) {
        let (header, bytes) = match self.fetch(path, remote) {
            Ok(fetched) => fetched,
            Err(e) => return self.fail(path, "download-failed", e),
        };
        if bytes.len() as u64 > self.settings.max_file_bytes() {
            return self.note("too-large", path, None);
        }
        if self.outran(path, remote, &header) {
            // Changed on a device that never saw this device's edit: the two
            // are merged against what both started from, not overwritten.
            let origin = self
                .state
                .base
                .get(path)
                .and_then(|base| base.origin.clone());
            return self.contend(path, origin, bytes, remote);
        }
        self.write_remote(path, bytes, remote);
    }

    /// Whether another device changed a file this device had itself just
    /// uploaded, without having seen that upload. Every upload names the
    /// version it replaced; a version that names something else was written
    /// by a device working from an earlier state at the same moment. A sync
    /// server would have rejected the second upload; with none, this is the
    /// only sign that two edits never met. A plain download here would
    /// silently drop this device's edit from the file.
    fn outran(&self, path: &str, remote: &RemoteEntry, header: &VersionHeader) -> bool {
        self.state.base.get(path).is_some_and(|base| {
            !base.deleted
                && base.dev == self.settings.device_id
                && remote.dev != base.dev
                && header.prev.as_deref() != Some(base.id.as_str())
        })
    }

    /// This device's version outlives a deletion that never saw it.
    fn resurrect(&mut self, path: &str, gone: &RemoteEntry) {
        let bytes = self.local_bytes(path);
        let stat = self.io.stat(path).ok().flatten();
        let (Some(bytes), Some(stat)) = (bytes, stat) else {
            return;
        };
        match self.stage(path, &bytes, &stat, Some(gone.id.clone()), None, None) {
            Ok(()) => {
                self.mirror_put(path, &bytes);
                self.report.uploaded += 1;
                self.note("kept-local", path, None);
            }
            Err(e) => self.fail(path, "upload-failed", e),
        }
    }

    /// Write a remote version to disk with its own modification time.
    fn write_remote(&mut self, path: &str, bytes: Vec<u8>, remote: &RemoteEntry) {
        match self.io.write(path, &bytes, Some(remote.mtime)) {
            Ok(stat) => {
                self.agree(path, remote, Some(&stat));
                self.mirror_put(path, &bytes);
                self.report.downloaded += 1;
                self.report.touched.push(path.to_owned());
            }
            Err(e) => self.fail(path, "download-failed", e),
        }
    }

    /// Both devices changed the path, with the remote content already in
    /// hand. Markdown with a version both started from merges against it;
    /// anything else is settled by modification time.
    pub fn contend(
        &mut self,
        path: &str,
        base: Option<Origin>,
        remote_bytes: Vec<u8>,
        remote: &RemoteEntry,
    ) {
        let Some(local) = self.local_bytes(path) else {
            return;
        };
        if remote_bytes.len() as u64 > self.settings.max_file_bytes() {
            return self.note("too-large", path, None);
        }
        let local_stat = self.io.stat(path).ok().flatten();
        if local == remote_bytes {
            // Both sides wrote the same bytes.
            if let Some(stat) = local_stat {
                self.agree(path, remote, Some(&stat));
            }
            return;
        }
        let Some(local_stat) = local_stat else { return };
        let base_bytes = base.as_ref().and_then(|base| self.fetch_base(path, base));
        let texts = base_bytes
            .as_deref()
            .and_then(|b| Some((utf8(b)?, utf8(&local)?, utf8(&remote_bytes)?)));
        match texts {
            Some((base, local, remote_text)) => self.merge(
                path,
                &local_stat,
                base,
                local,
                remote_text,
                &remote_bytes,
                remote,
            ),
            // Not text, no version to merge against, or that version is gone.
            None => self.newer_wins(path, &local_stat, &local, &remote_bytes, remote),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn merge(
        &mut self,
        path: &str,
        local_stat: &LocalStat,
        base: &str,
        local: &str,
        remote_text: &str,
        remote_bytes: &[u8],
        remote: &RemoteEntry,
    ) {
        let (text, conflicts) = match merge_text(base, local, remote_text) {
            MergeOutcome::Clean { text } => (text, 0),
            MergeOutcome::Conflicts { text, conflicts } => (text, conflicts),
            MergeOutcome::TooLarge => {
                return self.newer_wins(path, local_stat, local.as_bytes(), remote_bytes, remote);
            }
        };
        // Where both sides changed the same lines the result takes the
        // remote side, so the local text is about to leave the disk.
        if conflicts > 0 {
            match self.settings.conflict {
                ConflictPolicy::ConflictFile => {
                    if self.conflict_copy(path, local.as_bytes()).is_err() {
                        self.displace(path, local.as_bytes(), local_stat, &Origin::of(remote));
                    }
                    return self.write_remote(path, remote_bytes.to_vec(), remote);
                }
                ConflictPolicy::Merge => {
                    self.displace(path, local.as_bytes(), local_stat, &Origin::of(remote))
                }
            }
        }
        match self.io.write(path, text.as_bytes(), None) {
            Ok(stat) => {
                let (prev, origin) = (Some(remote.id.clone()), Some(Origin::of(remote)));
                if let Err(e) = self.stage(path, text.as_bytes(), &stat, prev, origin, None) {
                    return self.fail(path, "upload-failed", e);
                }
                self.mirror_put(path, text.as_bytes());
                self.report.merged += 1;
                self.report.touched.push(path.to_owned());
                self.note(
                    if conflicts > 0 {
                        "merged-conflicts"
                    } else {
                        "merged"
                    },
                    path,
                    None,
                );
            }
            Err(e) => self.fail(path, "merge-failed", e),
        }
    }

    /// No version to merge against, or not text: the file with the newer
    /// modification time wins, so both devices reach the same result. A tie
    /// goes to the remote. The text that loses is never simply lost.
    fn newer_wins(
        &mut self,
        path: &str,
        local_stat: &LocalStat,
        local: &[u8],
        remote_bytes: &[u8],
        remote: &RemoteEntry,
    ) {
        if local_stat.mtime_ms > remote.mtime {
            let (prev, origin) = (Some(remote.id.clone()), Some(Origin::of(remote)));
            return match self.stage(path, local, local_stat, prev, origin, None) {
                Ok(()) => {
                    self.mirror_put(path, local);
                    self.report.uploaded += 1;
                    self.note("kept-local", path, None);
                }
                Err(e) => self.fail(path, "upload-failed", e),
            };
        }
        let wanted_copy = self.settings.conflict == ConflictPolicy::ConflictFile;
        if !(wanted_copy && self.conflict_copy(path, local).is_ok()) {
            self.displace(path, local, local_stat, &Origin::of(remote));
        }
        self.write_remote(path, remote_bytes.to_vec(), remote);
    }

    /// Save the local text beside the file, as Obsidian does. Fails only if
    /// the copy cannot be written or uploaded.
    fn conflict_copy(&mut self, path: &str, local: &[u8]) -> Result<(), ()> {
        let copy = conflict_copy_path(path, &self.settings.device_name, &local_stamp());
        let written = self.io.write(&copy, local, None);
        let stat = match written {
            Ok(stat) => stat,
            Err(e) => {
                self.fail(path, "conflict-copy-failed", e);
                return Err(());
            }
        };
        match self.stage(&copy, local, &stat, None, None, None) {
            Ok(()) => {
                self.mirror_put(&copy, local);
                self.report.uploaded += 1;
                self.report.touched.push(copy.clone());
                self.note("conflict-copy", path, Some(copy));
                Ok(())
            }
            Err(e) => {
                self.fail(&copy, "upload-failed", e);
                Err(())
            }
        }
    }

    // ── local → remote ────────────────────────────────────────────────

    pub fn upload(
        &mut self,
        path: &str,
        prev: Option<&str>,
        prev_path: Option<&str>,
        planned: &Local,
    ) {
        let planned = match planned {
            Local::Changed { stat, .. } => stat.clone(),
            // Untouched here while the remote lost the file: the copy on
            // disk is the one to put back.
            Local::Unchanged => {
                let Some(base) = self.state.base.get(path) else {
                    return;
                };
                LocalStat {
                    rel: path.to_owned(),
                    size: base.lsize,
                    mtime_ms: base.lmtime,
                }
            }
            _ => return,
        };
        let Some(bytes) = self.local_bytes(path) else {
            return;
        };
        // The file may have changed since it was planned.
        match self.io.stat(path) {
            Ok(Some(stat)) if stat.size == planned.size && stat.mtime_ms == planned.mtime_ms => {
                // The version this upload replaces is what a concurrent edit
                // on another device can later be merged against.
                let origin = self
                    .state
                    .base
                    .get(path)
                    .filter(|base| Some(base.id.as_str()) == prev && !base.deleted)
                    .map(|base| Origin {
                        id: base.id.clone(),
                        dev: base.dev.clone(),
                        hash: base.hash.clone(),
                    });
                let (prev, prev_path) = (prev.map(str::to_owned), prev_path.map(str::to_owned));
                if let Err(e) = self.stage(path, &bytes, &stat, prev, origin, prev_path) {
                    return self.fail(path, "upload-failed", e);
                }
                self.mirror_put(path, &bytes);
                self.report.uploaded += 1;
            }
            // Changed or gone under us: the next cycle sees the new state.
            Ok(_) => self.report.retry_soon = true,
            Err(e) => self.fail(path, "read-failed", e),
        }
    }

    pub fn tombstone(&mut self, path: &str, prev: &str) {
        let header = VersionHeader::tombstone(
            path,
            Some(prev),
            self.now_ms,
            self.now_ms,
            &self.settings.device_name,
        );
        let version = self.put_object(header, b"").map(|id| TableEntry {
            id,
            hash: String::new(),
            mtime: self.now_ms,
            deleted: true,
        });
        match version {
            Ok(version) => {
                self.become_current(path, version, None, None);
                self.mirror_delete(path);
                self.report.deleted += 1;
            }
            Err(e) => self.fail(path, "upload-failed", e),
        }
    }

    /// A new current version of the path: the object, then this device's
    /// table entry, and a base entry that waits for the shard.
    fn stage(
        &mut self,
        path: &str,
        bytes: &[u8],
        stat: &LocalStat,
        prev: Option<String>,
        origin: Option<Origin>,
        prev_path: Option<String>,
    ) -> Result<(), String> {
        let header = VersionHeader {
            path: path.to_owned(),
            prev,
            prev_path,
            ts: self.now_ms,
            mtime: stat.mtime_ms,
            size: bytes.len() as u64,
            hash: hash_hex(bytes),
            device: self.settings.device_name.clone(),
            deleted: false,
        };
        let hash = header.hash.clone();
        let id = self.put_object(header, bytes)?;
        self.become_current(
            path,
            TableEntry {
                id,
                hash,
                mtime: stat.mtime_ms,
                deleted: false,
            },
            Some(stat),
            origin,
        );
        Ok(())
    }

    /// The local text is about to be overwritten. Keep it as a version of
    /// the path on the remote (in its history, but not the current version)
    /// and, for Markdown, in File Recovery.
    fn displace(&mut self, path: &str, local: &[u8], stat: &LocalStat, origin: &Origin) {
        let header = VersionHeader {
            path: path.to_owned(),
            prev: Some(origin.id.clone()),
            prev_path: None,
            ts: self.now_ms,
            mtime: stat.mtime_ms,
            size: local.len() as u64,
            hash: hash_hex(local),
            device: self.settings.device_name.clone(),
            deleted: false,
        };
        if let Err(e) = self.put_object(header, local) {
            return self.fail(path, "upload-failed", e);
        }
        // File Recovery holds Markdown only, like the snapshot on save.
        if is_markdown(path) {
            self.io.preserve(path, local);
        }
    }
}
