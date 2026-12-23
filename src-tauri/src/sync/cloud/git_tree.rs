//! The tree side of the git remote: reading the remote tree, building a new
//! one from the pending writes, and pushing it. See [`super::git`] for the
//! repository and for how commands are run.

use std::collections::BTreeMap;
use std::io::Read;
use std::sync::atomic::Ordering;

use super::super::keys::is_allowed_key;
use super::super::object::MAX_OBJECT_BYTES;
use super::super::store::{
    ensure_key, ensure_prefix, Fetched, ObjectInfo, ObjectStore, StoreError,
};
use super::{
    classify, create_new, decode, io, parse_entries, read_prefix, wait, Finished, GitStore,
    EMPTY_TREE, MAX_CAPTURE, MAX_LISTING, PENDING_REF, PUSH_ATTEMPTS, SCRATCH_IDS, TIMEOUT,
    TOO_SLOW,
};

impl GitStore {
    /// Bring the remote branch's commit up to date.
    fn fetch(&self) -> Result<(), StoreError> {
        // Git unpacks fewer than 100 objects without a word about it, however
        // large they are: over a slow line that looks like a hang. Told to
        // keep them as a pack it does say. Not on every fetch, as each one
        // then leaves a pack, and git tidies those up by repacking them all.
        let slow = self.slow_fetch.load(Ordering::Relaxed);
        let keep: &[&str] = if slow {
            &["-c", "fetch.unpackLimit=1"]
        } else {
            &[]
        };
        let fetched = self.transfer(&[keep, &["fetch", "--progress", "origin"]].concat(), 0);
        if matches!(&fetched, Err(StoreError::Io(why)) if why == TOO_SLOW) {
            self.slow_fetch.store(true, Ordering::Relaxed);
        }
        match fetched {
            Ok(done) if done.ok => {}
            // A repository with nothing pushed to it yet has no such branch.
            Ok(done) if done.stderr.contains("couldn't find remote ref") => {}
            Ok(done) => return Err(classify(&done.stderr)),
            Err(error) => return Err(error),
        }
        self.reload_head()?;
        Ok(())
    }

    fn current_head(&self) -> Result<Option<String>, StoreError> {
        Ok(self.lock().head.clone())
    }

    /// The tree of a commit; the empty tree for a branch that does not exist.
    fn tree(&self, head: Option<&str>) -> Result<String, StoreError> {
        let Some(head) = head else {
            return Ok(EMPTY_TREE.to_owned());
        };
        let spec = format!("{head}^{{tree}}");
        Ok(
            decode(self.git(&["rev-parse", "--verify", "--quiet", &spec], b"", 64)?)
                .trim()
                .to_owned(),
        )
    }

    /// The object stored at `key`. The flag is set when a directory is there.
    /// `cat-file` reads the key as it is written; an `ls-tree` pathspec would
    /// take `*` and `[` in a file name for a pattern.
    fn lookup(&self, tree: &str, key: &str) -> Result<Option<(String, bool)>, StoreError> {
        let out = self.git(
            &["cat-file", "--batch-check"],
            format!("{tree}:{key}\n").as_bytes(),
            // For an object that is not there git repeats the whole name.
            key.len() + 256,
        )?;
        let text = decode(out);
        let mut fields = text.split_whitespace();
        match (fields.next(), fields.next()) {
            (Some(sha), Some(kind)) if is_sha(sha) => Ok(Some((sha.to_owned(), kind != "blob"))),
            _ => Ok(None),
        }
    }

    fn blob_size(&self, sha: &str) -> Result<u64, StoreError> {
        let out = self.git(&["cat-file", "-s", sha], b"", 64)?;
        decode(out)
            .trim()
            .parse()
            .map_err(|_| io("git reported no object size"))
    }

    /// The first `limit` bytes of a blob. The rest is never read, so looking
    /// at a header costs a header's worth of work however large the object is.
    fn blob(&self, sha: &str, limit: usize) -> Result<Vec<u8>, StoreError> {
        // Nothing asked for: the caller already knows the object is there.
        if limit == 0 {
            return Ok(Vec::new());
        }
        let (scratch, id) = self.scratch();
        std::fs::create_dir_all(&scratch).map_err(io)?;
        let errors = scratch.join(format!("{id}.err"));
        let error_file = create_new(&errors)?;
        let mut child = self
            .command()
            .args(["cat-file", "blob", sha])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::from(error_file))
            .spawn()
            .map_err(|e| io(format!("could not start git: {e}")))?;
        let (sender, receiver) = std::sync::mpsc::channel();
        if let Some(out) = child.stdout.take() {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = Read::take(out, limit as u64).read_to_end(&mut bytes);
                let _ = sender.send(bytes);
            });
        }
        // A reader on a pipe cannot be timed out, so the read runs on its own
        // thread and this one gives up on it.
        let read = match receiver.recv_timeout(TIMEOUT) {
            Ok(bytes) => bytes,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&errors);
                return Err(io("git did not finish in time"));
            }
        };
        // Fewer bytes than asked for means git reached the end of the object;
        // otherwise it is still writing a tail nobody needs.
        let _ = child.kill();
        let ok = wait(&mut child, TIMEOUT);
        let stderr = decode(read_prefix(&errors, MAX_CAPTURE));
        let _ = std::fs::remove_file(&errors);
        if !ok? && read.is_empty() {
            return Err(classify(&stderr));
        }
        Ok(read)
    }

    fn write_blob(&self, bytes: &[u8]) -> Result<String, StoreError> {
        let sha = decode(self.git(&["hash-object", "-w", "--stdin"], bytes, 64)?)
            .trim()
            .to_owned();
        if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io("git produced no object id"));
        }
        Ok(sha)
    }

    /// The commit left unpushed by an earlier run, if there is one.
    pub(super) fn pending_commit(&self) -> Result<Option<String>, StoreError> {
        Ok(self
            .git(&["rev-parse", "--verify", "--quiet", PENDING_REF], b"", 64)
            .ok()
            .map(|out| decode(out).trim().to_owned())
            .filter(|commit| commit.len() == 40))
    }

    /// Turn the commit an earlier run left unpushed back into pending
    /// writes. The commit itself stays where it is until a push succeeds,
    /// so a crash in between loses nothing.
    fn recover(&self, commit: &str) -> Result<(), StoreError> {
        let parents = decode(self.git(&["rev-list", "--parents", "-n", "1", commit], b"", 256)?);
        let base = parents
            .split_whitespace()
            .nth(1)
            .map_or_else(|| EMPTY_TREE.to_owned(), str::to_owned);
        let diff = self.git(
            &["diff-tree", "-r", "-z", "--no-renames", &base, commit],
            b"",
            MAX_LISTING,
        )?;
        let mut fields = diff.split(|b| *b == 0).filter(|field| !field.is_empty());
        let mut overlay = BTreeMap::new();
        // `:oldmode mode oldsha sha status NUL path NUL`. The blob id is taken
        // from here: one lookup per path is a process each, minutes for the
        // first push of a large vault and started over at every launch. `T` is
        // a file written where the remote had a link.
        while let (Some(change), Some(path)) = (fields.next(), fields.next()) {
            let Some(path) = std::str::from_utf8(path)
                .ok()
                .filter(|path| is_allowed_key(path))
            else {
                continue;
            };
            let change = String::from_utf8_lossy(change);
            let change: Vec<&str> = change.split(' ').collect();
            match change[..] {
                [_, _, _, _, "D"] => {
                    overlay.insert(path.to_owned(), None);
                }
                [_, "100644", _, sha, "A" | "M" | "T"] if is_sha(sha) => {
                    overlay.insert(path.to_owned(), Some(sha.to_owned()));
                }
                _ => return Err(io("the unpushed commit holds something that is not a file")),
            }
        }
        let mut state = self.lock();
        if state.pending.is_empty() {
            state.pending = overlay;
        }
        state.recovered = Some(commit.to_owned());
        Ok(())
    }

    /// Build the remote tree with the pending writes applied and commit it
    /// on top of `head`. The commit is recorded as pending before it is
    /// pushed anywhere. `None` when the writes leave the tree as it is: the
    /// readable copy of a download is the file the other device pushed.
    fn commit_pending(&self, head: Option<&str>) -> Result<Option<String>, StoreError> {
        let before = self.tree(head)?;
        let scratch = self.dir.join("jasper-scratch");
        std::fs::create_dir_all(&scratch).map_err(io)?;
        let index = scratch.join(format!(
            "index-{}-{}",
            std::process::id(),
            SCRATCH_IDS.fetch_add(1, Ordering::Relaxed)
        ));
        let index_path = index.to_string_lossy().into_owned();
        let index_env = [("GIT_INDEX_FILE", index_path.as_str())];

        // The lock is held only to copy the writes out: building the tree
        // runs commands, and another thread may add writes meanwhile.
        let pending = self.lock().pending.clone();
        let built = (|| {
            self.git_env(&["read-tree", &before], b"", &index_env)?;
            // `mode SP sha TAB path NUL`: the NUL keeps any path intact.
            let mut feed: Vec<u8> = Vec::new();
            for (key, change) in &pending {
                match change {
                    Some(sha) => feed.extend_from_slice(format!("100644 {sha}").as_bytes()),
                    None => feed.extend_from_slice(b"0 0000000000000000000000000000000000000000"),
                }
                feed.push(b'\t');
                feed.extend_from_slice(key.as_bytes());
                feed.push(0);
            }
            self.git_env(&["update-index", "-z", "--index-info"], &feed, &index_env)?;
            self.git_env(&["write-tree"], b"", &index_env)
        })();
        let _ = std::fs::remove_file(&index);
        let tree = decode(built?).trim().to_owned();
        if tree == before {
            return Ok(None);
        }

        let mut args: Vec<String> = vec![
            "-c".into(),
            "user.name=Jasper Sync".into(),
            "-c".into(),
            "user.email=jasper@localhost".into(),
            "commit-tree".into(),
            tree,
        ];
        if let Some(head) = head {
            args.extend(["-p".into(), head.to_owned()]);
        }
        args.extend(["-m".into(), format!("Jasper sync: {}", self.device)]);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let commit = decode(self.git(&args, b"", 64)?).trim().to_owned();
        if commit.len() != 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io("git produced no commit"));
        }
        self.git(&["update-ref", PENDING_REF, &commit], b"", 0)?;
        self.lock().recovered = Some(commit.clone());
        Ok(Some(commit))
    }

    /// Push the pending writes. A rejection means another device pushed in
    /// between: its tree becomes the base and the same writes go on top.
    fn push_pending(&self) -> Result<(), StoreError> {
        let mut refused = None;
        for attempt in 0..PUSH_ATTEMPTS {
            if attempt > 0 {
                self.fetch()?;
            }
            let head = self.current_head()?;
            let Some(commit) = self.commit_pending(head.as_deref())? else {
                return self.pushed(head);
            };
            let target = format!("{commit}:refs/heads/{}", self.branch);
            let pushed: Finished = self.transfer(
                &["push", "--porcelain", "--progress", "origin", &target],
                MAX_CAPTURE,
            )?;
            // A refused push is reported as a line `!\t<refs>\t<why>`.
            let stdout = decode(pushed.stdout);
            let rejected = stdout.lines().rfind(|line| line.starts_with("!\t"));
            match rejected {
                None if pushed.ok => {
                    self.git(&["update-ref", &self.remote_ref, &commit], b"", 0)?;
                    return self.pushed(Some(commit));
                }
                None => return Err(classify(&pushed.stderr)),
                Some(line) => refused = refusal(line, &pushed.stderr),
            }
        }
        Err(refused.unwrap_or_else(|| io("another device keeps pushing first")))
    }

    /// Everything written is on the remote, whose branch is now at `head`.
    fn pushed(&self, head: Option<String>) -> Result<(), StoreError> {
        // Without the check a push would fail over a commit never made.
        if self.pending_commit()?.is_some() {
            self.git(&["update-ref", "-d", PENDING_REF], b"", 0)?;
        }
        let mut state = self.lock();
        state.pending.clear();
        state.recovered = None;
        state.head = head;
        Ok(())
    }

    /// The object at `key`, with the pending writes applied: its first
    /// `limit` bytes and the blob they come from.
    fn read(&self, key: &str, limit: usize) -> Result<Option<(Vec<u8>, String)>, StoreError> {
        let overlay = self.lock().pending.get(key).cloned();
        let sha = match overlay {
            Some(Some(sha)) => sha,
            Some(None) => return Ok(None),
            None => {
                let head = self.current_head()?;
                let tree = self.tree(head.as_deref())?;
                match self.lookup(&tree, key)? {
                    Some((sha, false)) => sha,
                    Some((_, true)) => {
                        return Err(StoreError::InvalidKey(key.chars().take(120).collect()));
                    }
                    None => return Ok(None),
                }
            }
        };
        if self.blob_size(&sha)? as usize > MAX_OBJECT_BYTES {
            return Err(StoreError::TooLarge);
        }
        Ok(Some((self.blob(&sha, limit)?, sha)))
    }
}

impl ObjectStore for GitStore {
    fn get(&self, key: &str) -> Result<Option<Fetched>, StoreError> {
        ensure_key(key)?;
        Ok(self
            .read(key, MAX_OBJECT_BYTES)?
            .map(|(bytes, sha)| Fetched {
                bytes,
                etag: Some(sha),
            }))
    }

    fn get_head(&self, key: &str, len: usize) -> Result<Option<Vec<u8>>, StoreError> {
        ensure_key(key)?;
        Ok(self.read(key, len)?.map(|(bytes, _)| bytes))
    }

    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), StoreError> {
        ensure_key(key)?;
        if bytes.len() > MAX_OBJECT_BYTES {
            return Err(StoreError::TooLarge);
        }
        let sha = self.write_blob(bytes)?;
        self.lock().pending.insert(key.to_owned(), Some(sha));
        Ok(())
    }

    /// Deleting a key that is not there is not a write: nothing is pushed
    /// for it.
    fn delete(&self, key: &str) -> Result<(), StoreError> {
        ensure_key(key)?;
        let staged = self.lock().pending.get(key).cloned();
        let present = match staged {
            Some(change) => change.is_some(),
            None => self.read(key, 0)?.is_some(),
        };
        if present {
            self.lock().pending.insert(key.to_owned(), None);
        }
        Ok(())
    }

    fn list(&self, prefix: &str) -> Result<Vec<ObjectInfo>, StoreError> {
        ensure_prefix(prefix)?;
        let head = self.current_head()?;
        let tree = self.tree(head.as_deref())?;
        let listed = if prefix.is_empty() {
            self.git(&["ls-tree", "--long", "-z", &tree], b"", MAX_LISTING)?
        } else {
            // The trailing slash lists what is inside the folder rather than
            // the folder's own entry, and `:(literal)` keeps a `*` or `[` in
            // a file name from being read as a pattern.
            let spec = format!(":(literal){prefix}");
            self.git(
                &["ls-tree", "--long", "-z", &tree, "--", &spec],
                b"",
                MAX_LISTING,
            )?
        };
        let mut infos: BTreeMap<String, ObjectInfo> = parse_entries(&listed)
            .filter(|entry| entry.is_blob)
            .map(|entry| {
                let size = entry.size.unwrap_or(0);
                (
                    entry.path.clone(),
                    ObjectInfo {
                        key: entry.path,
                        size,
                        etag: Some(entry.sha),
                    },
                )
            })
            .collect();
        // Writes not pushed yet are part of what this process sees.
        let pending: Vec<(String, Option<String>)> = {
            let state = self.lock();
            state
                .pending
                .iter()
                .filter(|(key, _)| is_direct_child(key, prefix))
                .map(|(key, change)| (key.clone(), change.clone()))
                .collect()
        };
        for (key, change) in pending {
            match change {
                Some(sha) => {
                    let size = self.blob_size(&sha)?;
                    infos.insert(
                        key.clone(),
                        ObjectInfo {
                            key,
                            size,
                            etag: Some(sha),
                        },
                    );
                }
                None => {
                    infos.remove(&key);
                }
            }
        }
        Ok(infos.into_values().collect())
    }

    /// Push what an earlier run left behind, then look at the remote. This
    /// is the poll: one network round trip per sync cycle.
    fn refresh(&self) -> Result<(), StoreError> {
        if let Some(commit) = self.pending_commit()? {
            let recovered = self.lock().recovered.clone();
            if recovered.as_deref() != Some(commit.as_str()) {
                self.recover(&commit)?;
            }
        }
        self.flush()?;
        self.fetch()
    }

    fn flush(&self) -> Result<(), StoreError> {
        if self.lock().pending.is_empty() {
            return Ok(());
        }
        self.push_pending()
    }
}

/// The server's own reason for refusing a push, when that is what happened: a
/// hook, a protected branch, a file it does not take. Not told apart from
/// here is a race on the server between two pushes, which it words the same
/// way, so this too is only said once trying again did not help. The text is
/// the server's and never searched for hints as [`classify`] does.
fn refusal(line: &str, stderr: &str) -> Option<StoreError> {
    let why = line.rsplit('\t').next()?;
    if !why.contains("[remote rejected]") {
        return None;
    }
    let said = stderr.lines().filter(|line| line.starts_with("remote:"));
    let all: Vec<&str> = std::iter::once(why)
        .chain(said.map(str::trim_end))
        .collect();
    Some(io(all.join("\n").chars().take(600).collect::<String>()))
}

fn is_sha(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether `key` sits directly inside `prefix`, which ends in `/`.
fn is_direct_child(key: &str, prefix: &str) -> bool {
    key.strip_prefix(prefix)
        .is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
}
