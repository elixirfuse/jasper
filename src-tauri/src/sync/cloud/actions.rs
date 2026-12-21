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
use super::lineage;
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

    /// Disk and remote already match: only the base has to learn it.
    pub fn agree_as_is(&mut self, path: &str, remote: &RemoteEntry, local: &Local) {
        match self.scanned(path, local) {
            // Planning hashed the file, so its content is what the remote
            // has only while its size and time are still the same.
            Some(scanned) => {
                if self.still(path, &scanned) {
                    self.agree(path, remote, Some(&scanned));
                }
            }
            // Deleted on both sides. A file that appeared since is a change
            // against a deletion, whatever its size and time.
            None => self.agree(path, remote, None),
        }
    }

    pub fn delete_local(&mut self, path: &str, remote: &RemoteEntry, local: &Local) {
        let Some(scanned) = self.scanned(path, local) else {
            return;
        };
        // The object is fetched, not just the table entry that names it:
        // deleting a user's file deserves proof the deletion is real.
        let (header, _) = match self.fetch(path, remote) {
            Ok(fetched) => fetched,
            Err(e) => return self.fail(path, "delete-failed", e),
        };
        match self.outran(path, remote, &header) {
            Ok(false) => {}
            // Deleted on a device that never saw this device's edit.
            Ok(true) => return self.resurrect(path, remote, &scanned),
            Err(e) => return self.fail(path, "delete-failed", e),
        }
        match self.io.delete(path, &scanned) {
            Ok(()) => {
                self.agree(path, remote, None);
                self.mirror_delete(path);
                self.report.deleted += 1;
                self.report.touched.push(path.to_owned());
            }
            Err(e) => self.fail(path, "delete-failed", e),
        }
    }

    pub fn download(&mut self, path: &str, remote: &RemoteEntry, local: &Local) {
        let scanned = self.scanned(path, local);
        let (header, bytes) = match self.fetch(path, remote) {
            Ok(fetched) => fetched,
            Err(e) => return self.fail(path, "download-failed", e),
        };
        if bytes.len() as u64 > self.settings.max_file_bytes() {
            return self.note("too-large", path, None);
        }
        // With no file here there is no edit to lose: it was deleted since,
        // and a deletion never outranks an edit.
        if let Some(scanned) = &scanned {
            match self.outran(path, remote, &header) {
                Ok(false) => {}
                // Changed on a device that never saw this device's edit: the
                // two are merged against what both started from, not
                // overwritten.
                Ok(true) => {
                    let origin = self
                        .state
                        .base
                        .get(path)
                        .and_then(|base| base.origin.clone());
                    return self.contend(path, origin, bytes, remote, scanned);
                }
                Err(e) => return self.fail(path, "download-failed", e),
            }
        }
        self.write_remote(path, bytes, remote, scanned.as_ref());
    }

    /// Whether another device changed a file this device had itself just
    /// uploaded, without having seen that upload. Every upload names the
    /// version it replaced; a version whose chain of those does not lead to
    /// this device's was written by a device working from an earlier state
    /// at the same moment. A sync server would have rejected the second
    /// upload; with none, this is the only sign that two edits never met. A
    /// plain download here would silently drop this device's edit from the
    /// file.
    fn outran(
        &self,
        path: &str,
        remote: &RemoteEntry,
        header: &VersionHeader,
    ) -> Result<bool, String> {
        let Some(base) = self.state.base.get(path) else {
            return Ok(false);
        };
        if base.deleted || base.dev != self.settings.device_id || remote.dev == base.dev {
            return Ok(false);
        }
        lineage::descends(self.store, &self.others, path, remote, header, &base.id)
            .map(|saw_mine| !saw_mine)
            .map_err(|e| e.to_string())
    }

    /// This device's version outlives a deletion that never saw it.
    fn resurrect(&mut self, path: &str, gone: &RemoteEntry, scanned: &LocalStat) {
        let Some(bytes) = self.scanned_bytes(path, scanned) else {
            return;
        };
        match self.stage(path, &bytes, scanned, Some(gone.id.clone()), None, None) {
            Ok(()) => {
                self.mirror_put(path, &bytes);
                self.report.uploaded += 1;
                self.note("kept-local", path, None);
            }
            Err(e) => self.fail(path, "upload-failed", e),
        }
    }

    /// Write a remote version to disk with its own modification time.
    fn write_remote(
        &mut self,
        path: &str,
        bytes: Vec<u8>,
        remote: &RemoteEntry,
        scanned: Option<&LocalStat>,
    ) {
        match self.io.write(path, &bytes, Some(remote.mtime), scanned) {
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
        local_stat: &LocalStat,
    ) {
        let Some(local) = self.scanned_bytes(path, local_stat) else {
            return;
        };
        if remote_bytes.len() as u64 > self.settings.max_file_bytes() {
            return self.note("too-large", path, None);
        }
        if local == remote_bytes {
            // Both sides wrote the same bytes.
            return self.agree(path, remote, Some(local_stat));
        }
        let base_bytes = base.as_ref().and_then(|base| self.fetch_base(path, base));
        let texts = base_bytes
            .as_deref()
            .and_then(|b| Some((utf8(b)?, utf8(&local)?, utf8(&remote_bytes)?)));
        match texts {
            Some((base, local, remote_text)) => self.merge(
                path,
                local_stat,
                base,
                local,
                remote_text,
                &remote_bytes,
                remote,
            ),
            // Not text, no version to merge against, or that version is gone.
            None => self.newer_wins(path, local_stat, &local, &remote_bytes, remote),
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
            if self.settings.conflict == ConflictPolicy::ConflictFile {
                return self.yield_to(path, local_stat, local.as_bytes(), remote_bytes, remote);
            }
            if let Err(e) = self.displace(path, local.as_bytes(), local_stat, remote) {
                return self.fail(path, "upload-failed", e);
            }
        }
        match self.io.write(path, text.as_bytes(), None, Some(local_stat)) {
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
        self.yield_to(path, local_stat, local, remote_bytes, remote);
    }

    /// The remote file takes the place of the local one, whose text is saved
    /// first: beside the file when the user asked for that, else in the
    /// history. When neither works the file stays as it is, and the next
    /// cycle tries again.
    fn yield_to(
        &mut self,
        path: &str,
        local_stat: &LocalStat,
        local: &[u8],
        remote_bytes: &[u8],
        remote: &RemoteEntry,
    ) {
        let wanted_copy = self.settings.conflict == ConflictPolicy::ConflictFile;
        if !(wanted_copy && self.conflict_copy(path, local).is_ok()) {
            if let Err(e) = self.displace(path, local, local_stat, remote) {
                return self.fail(path, "upload-failed", e);
            }
        }
        self.write_remote(path, remote_bytes.to_vec(), remote, Some(local_stat));
    }

    /// Save the local text beside the file, as Obsidian does. Fails only if
    /// the copy cannot be written: once it is on disk the text is safe, and a
    /// copy that was not uploaded goes out later like any new file. Counting
    /// that as a failure would leave one more copy at every retry.
    fn conflict_copy(&mut self, path: &str, local: &[u8]) -> Result<(), ()> {
        let copy = conflict_copy_path(path, &self.settings.device_name, &local_stamp());
        let written = self.io.write(&copy, local, None, None);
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
            }
            Err(e) => self.fail(&copy, "upload-failed", e),
        }
        Ok(())
    }

    // ── local → remote ────────────────────────────────────────────────

    pub fn upload(
        &mut self,
        path: &str,
        prev: Option<&str>,
        prev_path: Option<&str>,
        planned: &Local,
    ) {
        let Some(stat) = self.scanned(path, planned) else {
            return;
        };
        let Some(bytes) = self.scanned_bytes(path, &stat) else {
            return;
        };
        // The version this upload replaces is what a concurrent edit on
        // another device can later be merged against.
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

    /// The local text is about to be overwritten. Keep it, for Markdown, in
    /// File Recovery, and as a version of the path on the remote (in its
    /// history, but not the current version). On an error the caller must
    /// not overwrite the file: for anything but Markdown the remote copy
    /// would have been the only one.
    fn displace(
        &mut self,
        path: &str,
        local: &[u8],
        stat: &LocalStat,
        remote: &RemoteEntry,
    ) -> Result<(), String> {
        // File Recovery holds Markdown only, like the snapshot on save.
        if is_markdown(path) {
            self.io.preserve(path, local);
        }
        let header = VersionHeader {
            path: path.to_owned(),
            prev: Some(remote.id.clone()),
            prev_path: None,
            ts: self.now_ms,
            mtime: stat.mtime_ms,
            size: local.len() as u64,
            hash: hash_hex(local),
            device: self.settings.device_name.clone(),
            deleted: false,
        };
        self.put_object(header, local).map(drop)
    }
}
